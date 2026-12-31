//! 予定の発火（Spec 07 / 28）。ticker・前判定・配送・完了後の要約。
//!
//! **前判定つきの予定だけ経路が別。** schedule_tick はティッカーの select! の
//! 中で await されているので、前判定をそこで待つと timeoutSecs（上限 3600 秒）の
//! あいだティッカーごと止まり、同じループが担う AgentTyping の排出まで止まる —
//! 1 件の監視スクリプトが村中の予定を止める形になる（Spec 28 P2a）。

use super::*;

/// 予定の発火判定を回すタスクを起こす（Spec 07）。
///
/// [`spawn_stats_ticker`] と同じく `Weak` を握る。加えてイベント購読を持ち、
/// [`CoreEvent::AgentTyping`] の `active: false` で二重発火ガードの集合から
/// 相手を外す — tick を待たずに処理するので、ガードの解除が最大 30 秒
/// 遅れることはない。
///
/// 最初の tick は 1 間隔ぶん待ってから。`tokio::time::interval` の既定は
/// 即時発火で、起動の瞬間（フロントの覆いがまだ出ている間）に予定が走るのは
/// 誰も見ていない発火になる。
pub(super) fn spawn_schedule_ticker(
    shared: Weak<Shared>,
    runtime: Arc<ScheduleRuntime>,
    mut events: broadcast::Receiver<CoreEvent>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let interval = match shared.upgrade() {
            Some(s) => s.config.schedule_interval,
            None => return,
        };
        let mut ticker =
            tokio::time::interval_at(tokio::time::Instant::now() + interval, interval);
        // 眠っていた PC が起きた直後に溜まった tick を連射しない。
        // 発火規則は「now 以前の直近の予定時刻」を毎回求めるので、
        // tick を密に打ち直しても同じ判定を繰り返すだけになる。
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    let Some(shared) = shared.upgrade() else { break };
                    schedule_tick(&shared, &runtime, chrono::Local::now()).await;
                }
                event = events.recv() => match event {
                    Ok(CoreEvent::AgentTyping { agent_id, active: false, session_id }) => {
                        runtime.in_flight.lock().await.remove(&agent_id);
                        // **根の会話のターンの終わりでだけ後処理する**（Spec 75 凍結 8）。同じ個体が
                        // 別の会話のターンを終えても、予定の後判定と要約は発火しない — 登録は残す。
                        let acceptance_elsewhere = runtime
                            .pending_acceptances
                            .lock()
                            .await
                            .get(&agent_id)
                            .is_some_and(|state| state.session.label() != session_id);
                        let summary_elsewhere = runtime
                            .pending_summaries
                            .lock()
                            .await
                            .get(&agent_id)
                            .is_some_and(|(_, session)| session.label() != session_id);
                        if acceptance_elsewhere || summary_elsewhere {
                            continue;
                        }
                        // 根のターンが終わった = この因果で待った相手は全員
                        // 答え終わっている（`ask` / `plan` は答えを待って初めて
                        // 呼び出し元のターンが進むため）。
                        //
                        // **例外 1 つ（Spec 72 D3）: 根のターンが `run` の承認待ちで止まった
                        // ときは、後判定も要約も見送る。** どちらもこの合図で発火するので、
                        // 承認待ちの停止を「終わった」と読む — 後判定は未承認のまま検収コマンドを
                        // 走らせ、不一致で再依頼し（門は財布の残額だけ）、その入口で印を消す。
                        // 要約は承認を待つ途中の履歴（注記）を畳む。登録は外す（捨てる）—
                        // 承認して続けさせた次のターンの完了は、その予定の次の発火が受ける。
                        if shared
                            .upgrade()
                            .is_some_and(|shared| shared.is_approval_stopped(&agent_id, &session_id))
                        {
                            let acceptance =
                                runtime.pending_acceptances.lock().await.remove(&agent_id);
                            let summary =
                                runtime.pending_summaries.lock().await.remove(&agent_id);
                            if let Some(state) = acceptance {
                                note!(
                                    "acceptance: schedule={} attempt={}/{} outcome=skipped \
                                     reason=approval_pending{}",
                                    state.task_id,
                                    state.attempt,
                                    state.acceptance.max_attempts,
                                    if state.summarize_after { " summarize=skipped" } else { "" },
                                );
                            } else if summary.is_some() {
                                note!(
                                    "schedule summarize: root={agent_id} outcome=skipped \
                                     reason=approval_pending"
                                );
                            }
                            continue;
                        }
                        //
                        // **受け手は 1 本・後判定が先（Spec 46 D2 の直列）。**
                        // 後判定つきの予定は配送時に `pending_acceptances` へだけ
                        // 登録されるので、ここの 2 つの取り出しは構造的に排他 —
                        // 要約は後判定ループが確定させてから走る。
                        let acceptance =
                            runtime.pending_acceptances.lock().await.remove(&agent_id);
                        if let Some(state) = acceptance {
                            if let Some(shared) = shared.upgrade() {
                                // **切り離す。** 検収コマンドは timeoutSecs
                                // （上限 3600 秒）まで走りうる（前判定と同じ理由）。
                                let runtime = Arc::clone(&runtime);
                                tokio::spawn(async move {
                                    acceptance_step(&shared, &runtime, state).await;
                                });
                            }
                            continue;
                        }
                        // ここが自動要約の起点（後判定なしの予定）。
                        let pending = runtime.pending_summaries.lock().await.remove(&agent_id);
                        if let Some((participants, session)) = pending
                            && let Some(shared) = shared.upgrade()
                        {
                            // **切り離す。** ここで待つと、要約の LLM 呼び出しの間
                            // ティッカーが止まる（前判定と同じ理由）。
                            tokio::spawn(async move {
                                summarize_causality(&shared, &agent_id, &participants, &session)
                                    .await;
                            });
                        }
                    }
                    Ok(_) => {}
                    // 取りこぼしたら fail open（集合を空にする）。塞がったままに
                    // すると予定が二度と発火しない静かな停止になり、
                    // 稀な二重発火より悪い（Spec 07 Notes 5）。
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        runtime.in_flight.lock().await.clear();
                        // **要約待ちも一緒に捨てる。** 完了の合図を取りこぼした以上、
                        // 待ち続けても起点は二度と来ない。要約は次の発火でやり直せる。
                        runtime.pending_summaries.lock().await.clear();
                        // **検収待ちも同じ理由で捨てる**（Spec 46 — 検知は 1 実装
                        // 共有なので、取りこぼしの倒し方も揃える）。検収は次の
                        // 発火がやり直す。
                        runtime.pending_acceptances.lock().await.clear();
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                },
            }
        }
    })
}

/// 予定 1 巡ぶんの判定と実行（Spec 07 の配線層 + Spec 28 の前判定）。
///
/// 判定そのものは [`ScheduledTask::decide`]（純関数）に委ね、ここは
/// **副作用の順序**だけを持つ: 配送 → 記録 → 消化 → 保存。
/// 消化の書き込みが配送成功の後にあるので、途中で落ちても
/// 「消化したのに発火していない」は起きない（逆の「発火したのに消化が
/// 残っていない」は再発火として現れ、既知の制限に含まれる）。
///
/// ## 前判定つきの予定だけ経路が別なのはなぜか（Spec 28 P2）
///
/// **この関数はティッカーの `select!` の中で await されている。** 前判定を
/// ここで待つと、`timeoutSecs`（上限 3600 秒）のあいだ**ティッカーごと止まり**、
/// 同じループが担っている [`CoreEvent::AgentTyping`] の排出まで止まる
/// （`in_flight` が掃除されず、受信が lag して fail open を誘発する）。
/// ゆえに前判定つきの予定は**切り離したタスクへ出す**。
///
/// 帰結として:
/// - **前判定つきは、決めた時点で消化する。** どの結末でも消化するので
///   （Spec 28 D1）、結末を待たずに書いてよい
/// - **束ねる配送は前判定なしの予定だけ**。前判定つきは結末が出た順に
///   独立して配送する — 非同期に散る結末を「同じ tick」として束ねられない
pub(super) async fn schedule_tick<Tz: chrono::TimeZone>(
    shared: &Arc<Shared>,
    runtime: &Arc<ScheduleRuntime>,
    now: chrono::DateTime<Tz>,
) {
    // 目標の期限（Spec 92）。発火の判定より前に見る — 期限を過ぎた目標の予定を、この tick で発火させない。
    if let Ok(now_ms) = u64::try_from(now.timestamp_millis()) {
        super::goals::deadline_tick(shared, now_ms).await;
    }
    let tasks: Vec<ScheduledTask> = shared.schedules.read().await.clone();
    let mut consumed: Vec<(String, u64)> = Vec::new();
    // 前判定なしの発火。**判定を全件済ませてから**セッションを 1 回だけ
    // 切り替えて一括配送する（Spec 28 D6）。
    //
    // **消化する予定時刻は判定から運ぶ。** 配送の時点で引き直すと、
    // 判定に使った時刻と消化に書く時刻が別物になる（tick の `now` は
    // 引数で受け取っており、実時計とは限らない）。
    let mut candidates: Vec<(ScheduledTask, u64, Option<u64>)> = Vec::new();

    for task in tasks {
        match task.decide(&now) {
            Tick::Idle => {}
            Tick::Consume { due_ms } => {
                // 猶予超過。debug ログのみ — 「閉じていた」の事後報告は直す手が
                // 無く、数日分まとめて会話ログへ流すと本物の通知が埋まる。
                note!(
                    "schedule: {}（{}）の予定時刻を猶予超過で消化（発火せず）",
                    task.id,
                    task.recurrence.label_ja()
                );
                consumed.push((task.id.clone(), due_ms));
            }
            Tick::Fire { due_ms } => {
                // 目標の門（Spec 92・契約 8）。**宛先の稼働より前に見る** — 止まっている目標の予定で
                // 「停止中なので飛ばした / 保留した」の行を会話へ出さない。
                // 止めたとき: 繰り返しの予定は消化し、1 回きりは残す。取り置きで止めたときはどちらも残す。
                // 予定の `enabled` には触らない。
                if let Some(goal_id) = &task.goal_id
                    && let Some(reason) = super::goals::peek_gate(shared, goal_id).await
                {
                    let one_time = matches!(task.recurrence, crate::schedule::Recurrence::Once { .. });
                    let consumes = reason.consumes(one_time);
                    // 残した予定は次の tick でも同じ門に当たる。行は（予定, 予定時刻, 理由）ごとに 1 回。
                    if runtime
                        .gate_noted
                        .lock()
                        .await
                        .insert((task.id.clone(), due_ms, reason.as_str()))
                    {
                        note!(
                            "goal gate: goal={goal_id} schedule={} reason={} kept={}",
                            task.id,
                            reason.as_str(),
                            if consumes { "no" } else { "yes" },
                        );
                    }
                    if consumes {
                        consumed.push((task.id.clone(), due_ms));
                    }
                    continue;
                }
                let running = shared.mailboxes.read().await.contains_key(&task.to);
                if !running {
                    // 停止中へは撒かない。
                    // - 繰り返しの予定: 消化して、会話ログへ 1 行だけ残す（消化するのでログも 1 回だけ）
                    // - 1 回きりの予定（Spec 92）: **消化しない**。次の回が無いので、消化すると
                    //   走らないまま済みになる。起動した後の tick が遅れて発火する。
                    //   知らせは予定時刻ごとに 1 行だけ（`held_notified`。プロセスの寿命）
                    let hold = matches!(task.recurrence, crate::schedule::Recurrence::Once { .. });
                    if hold
                        && !runtime
                            .held_notified
                            .lock()
                            .await
                            .insert((task.id.clone(), due_ms))
                    {
                        continue;
                    }
                    let name = {
                        let world = shared.world.read().await;
                        world
                            .agent(&task.to)
                            .map(|record| record.spec.name.clone())
                            // 宛先が削除済みでも通知は成立させる（ID で示す）。
                            .unwrap_or_else(|_| task.to.to_string())
                    };
                    // System 行は記録時の言語で書く（Spec 35 D6）。
                    let language = shared
                        .world
                        .read()
                        .await
                        .language()
                        .unwrap_or(crate::world::Language::Ja);
                    let text = match (language, hold) {
                        (crate::world::Language::Ja, false) => format!(
                            "{}（{name}）への予定「{}」を飛ばしました（停止中）",
                            task.to,
                            task.recurrence.label_ja()
                        ),
                        (crate::world::Language::En, false) => format!(
                            "Skipped the schedule \"{}\" for {} ({name}) — the agent is stopped",
                            task.recurrence.label_en(),
                            task.to,
                        ),
                        (crate::world::Language::Ja, true) => format!(
                            "{}（{name}）への予定「{}」を保留しました（停止中。起動すると実行します）",
                            task.to,
                            task.recurrence.label_ja()
                        ),
                        (crate::world::Language::En, true) => format!(
                            "Holding the schedule \"{}\" for {} ({name}) — the agent is stopped; \
                             it runs once the agent starts",
                            task.recurrence.label_en(),
                            task.to,
                        ),
                    };
                    // 村全体の知らせ — 書いた時点で開いている会話へ（Spec 75 凍結 9）。
                    shared
                        .record_open(AgentMessage::new(Endpoint::System, Endpoint::User, text, 0))
                        .await;
                    if !hold {
                        consumed.push((task.id.clone(), due_ms));
                    }
                    continue;
                }

                // まだ働いている相手に積み増さない（二重発火の軽い護り）。
                // 消化しないので次の tick で再判定される — 壁時計系は待つうちに
                // 猶予を超えれば Consume へ倒れる。それで正しい。
                if runtime.in_flight.lock().await.contains(&task.to) {
                    continue;
                }

                // 前判定が走っている予定へ 2 本目を出さない（Spec 28）。
                // **消化しない**のは上と同じ理由 — 走り終われば次の tick が拾う。
                // ここを塞がないと、間隔より長い前判定でプロセスが積み上がる。
                if task.probe.is_some() && runtime.probing.lock().await.contains(&task.id) {
                    continue;
                }

                // 1 回きりの予定が猶予を超えて遅れていたら、その遅れ（秒）。**判定から運ぶ** —
                // 配送の時点で実時計から引き直すと、tick の `now` と別の値になる（消化の時刻と同じ理由）。
                let late = task.late_by_secs(&now);
                match task.probe {
                    // 前判定なし。従来どおり束ねる側へ回す。
                    None => candidates.push((task, due_ms, late)),
                    // 前判定あり。**結末を待たずに消化して**切り離す
                    // （どの結末でも消化するので、待つ理由が無い）。
                    Some(_) => {
                        consumed.push((task.id.clone(), due_ms));
                        runtime.probing.lock().await.insert(task.id.clone());
                        let shared = Arc::clone(shared);
                        let runtime = Arc::clone(runtime);
                        tokio::spawn(async move {
                            probe_and_deliver(&shared, &runtime, task, late).await;
                        });
                    }
                }
            }
        }
    }

    deliver_batch(shared, runtime, candidates, &mut consumed).await;

    if consumed.is_empty() {
        return;
    }

    // 消化をまとめて書き込む。書き込みロックを持ったまま保存するのは
    // CRUD 側（create/delete/set_enabled）と同じ理由 — 書き手が 2 系統ある。
    let mut schedules = shared.schedules.write().await;
    for (id, due_ms) in consumed {
        if let Some(task) = schedules.iter_mut().find(|task| task.id == id) {
            task.last_consumed_due_ms = Some(due_ms);
        }
    }
    if shared.schedules_blocked.is_none()
        && let Err(err) = shared.store.save_schedules(&schedules).await
    {
        // 保存失敗は発火を止める理由にならない。in-memory は既に消化済みで
        // 二重発火は起きず、次の消化で再度保存を試みる。
        note!("schedule: schedules.json の保存に失敗しました: {err}");
    }
}

/// 前判定なしの発火をまとめて配送する（Spec 28 D6）。
///
/// **セッションの切り替えは全件ぶん 1 回だけ。** 1 件ずつ切り替えると、
/// 同じ時刻に複数の予定が発火した村で画面が続けて 2 回切り替わる。
/// `fresh` が 1 件でもあれば新しい会話を 1 つ作り、**この tick の配送は
/// `continue` のぶんも含めて全部そこへ積む** — セッションは村全体の単位なので、
/// 同時刻の発火が同じ会話に載るほうが一貫している。
async fn deliver_batch(
    shared: &Arc<Shared>,
    runtime: &ScheduleRuntime,
    candidates: Vec<(ScheduledTask, u64, Option<u64>)>,
    consumed: &mut Vec<(String, u64)>,
) {
    if candidates.is_empty() {
        return;
    }
    // `fresh` で村全体を切り替えない（Spec 75 凍結 14）。会話は `deliver_scheduled` が
    // 予定ごとに決める — `fresh` は予定ごとに新しい会話・`continue` は開いている会話。
    for (task, due_ms, late) in candidates {
        // **消化するのは配送できたときだけ**（従来の規律を維持）。
        // 背圧で見送った回は消化せず、次の tick が拾い直す。
        if deliver_scheduled(shared, runtime, &task, String::new(), late).await {
            consumed.push((task.id.clone(), due_ms));
        }
    }
}

/// 発火 1 件を配送する。配送できたら真。
///
/// **配送してから記録する。** 逆にすると、受信箱が飽和していた場合に
/// 「配られていない発話」が会話ペインへ残る。
/// 配送の前に済ませた後処理の登録（Spec 77 #10）。配送できなければ、置き換えた前の登録を戻す。
enum Registered {
    /// 後判定つき。置き換えた前の登録（同じ宛先の前の発火。大きいので箱に入れる）。
    Acceptance(Option<Box<AcceptancePending>>),
    /// 完了後の要約つき。置き換えた前の登録。
    Summary(Option<(Participants, super::SessionRef)>),
    /// どちらも無い。
    Nothing,
}

async fn deliver_scheduled(
    shared: &Arc<Shared>,
    runtime: &ScheduleRuntime,
    task: &ScheduledTask,
    appendix: String,
    // 1 回きりの予定が猶予を超えて遅れて発火するときの遅れ（秒）。繰り返しの予定では常に `None`。
    late_by_secs: Option<u64>,
) -> bool {
    // 参加者を数えるのは `summarizeAfter` の予定だけ（Spec 28 D7）。
    // **数えない因果では `None` を運ぶ** — 使わない集合を全因果で作ると、
    // 「この欄は何のためにあるのか」が読めなくなる。
    let participants: Option<Participants> = task
        .summarize_after
        .then(|| Arc::new(std::sync::Mutex::new(std::collections::HashSet::new())));
    // 本文の先頭に由来を書く。封筒（【送り手: Fuseforks】）だけでは
    // モデルが人の発話と区別できない。会話ペインにもそのまま出るので
    // 利用者も定期発火だと分かる。
    let language = shared
        .world
        .read()
        .await
        .language()
        .unwrap_or(crate::world::Language::Ja);
    // 遅れた 1 回きりの予定は、前置きに遅れを書く（Spec 92・`goal_contract` 2）。受け取った個体も、
    // 会話ペインを見る利用者も、予定の時刻どおりではないと分かる。遅れていない発火と繰り返しの予定の
    // 前置きは 1 バイトも変わらない。
    let late_note = |language| {
        late_by_secs.map(|secs| crate::schedule::late_label(secs, language))
    };
    // 目標に結び付いた予定は、由来の前置きの次に目的とメモを添える（Spec 92・`goal_contract` 12）。
    // システムプロンプトには入れない（入力キャッシュの安定部分を動かさない）。目標に結び付かない予定の
    // 依頼文は 1 バイトも変わらない。
    let brief = match task.goal_id.as_deref() {
        Some(goal_id) => super::goals::brief_for(shared, goal_id, language)
            .await
            .map(|brief| format!("{brief}\n\n"))
            .unwrap_or_default(),
        None => String::new(),
    };
    let base = match language {
        crate::world::Language::Ja => format!(
            "【定期実行: {}{}】\n{brief}{}",
            task.recurrence.label_ja(),
            late_note(language).map(|note| format!("（{note}）")).unwrap_or_default(),
            task.message
        ),
        // 【】は封筒と同じく両言語で共通（構造の印。Spec 35 D5 と同じ判断）。
        crate::world::Language::En => format!(
            "【Scheduled run: {}{}】\n{brief}{}",
            task.recurrence.label_en(),
            late_note(language).map(|note| format!(" ({note})")).unwrap_or_default(),
            task.message
        ),
    };
    // 前判定の出力を添える。**添えないとサーヴァントが同じ情報を取りに行く
    // 周回が発生し、トークン節約という目的と逆行する**（Spec 28 D3）。
    let content = compose_body(&base, &appendix);

    // 予定発火はユーザー発話と同格の新しい起点なので hop は 0 —
    // そこから先の転送・委譲に満額の燃料を渡す。
    let message = AgentMessage::new(
        Endpoint::System,
        Endpoint::Agent {
            id: task.to.clone(),
        },
        content.clone(),
        0,
    );

    // 因果の根 — 予定の発火 1 回ごとに独立した予算が付く（Spec 11 S4。
    // 人が見ていない時間の安全の本体）。配送を見送った tick では
    // プールも捨てられ、次の tick が新しく作る（消費ゼロなので等価）。
    //
    // 目標に結び付いた予定（Spec 92）は、目標の残りから天井を決めて取り置く。tick の下見の後で
    // 目標が止まっていたら（前判定が走っている間に止まった等）、ここで配送をやめる。
    let budget = match super::goals::root_budget_for(
        shared,
        task.goal_id.as_deref(),
        &task.id,
        super::goals::GoalRoot::Schedule,
    )
    .await
    {
        Ok(budget) => budget,
        Err(reason) => {
            note!(
                "goal gate: goal={} schedule={} reason={} kept=yes",
                task.goal_id.as_deref().unwrap_or("-"),
                task.id,
                reason.as_str(),
            );
            return false;
        }
    };
    // 後判定の再依頼が継承する財布（Spec 46 凍結 3 —「新しい封筒・同じ財布」）。
    let budget_for_acceptance = budget.clone();
    // 発火の根の会話（Spec 75 凍結 1・14）。`fresh` はこの発火のために新しい会話を作り、
    // **画面は切り替えない**。`continue` は発火の時点で開いている会話。
    let (session, created) = fire_session(shared, task);

    // **配送の前に登録する**（Spec 77 #10）。前判定つき（`probe_and_deliver`）は切り離したタスクで
    // 走るので、配送してから登録すると、ターンが記録と lock より先に終わったときに完了の合図
    // （`AgentTyping { active: false }`）を取り逃す — `in_flight` が残ってその個体宛ての予定が
    // 黙って飛ばされ、残った `pending_*` は無関係な後続のターンで発火する。配送できなければ
    // 下の `Err` の腕で取り消す。
    let newly_in_flight = runtime.in_flight.lock().await.insert(task.to.clone());
    let registered = if let Some(acceptance) = task.acceptance.clone() {
        // 後判定つきは**こちらへだけ**登録する（Spec 46 D2 の直列 —
        // 要約は後判定ループが確定させてから走らせるので、
        // `pending_summaries` には積まない）。
        //
        // 同じ宛先へ次の発火が重なった場合は後勝ち（insert が置き換える）。
        // 隙間は AgentTyping と再依頼の間の一瞬だけで、上書きされた側の
        // 検収は次の発火がやり直す。
        let previous = runtime.pending_acceptances.lock().await.insert(
            task.to.clone(),
            AcceptancePending {
                task_id: task.id.clone(),
                to: task.to.clone(),
                base_content: content,
                acceptance,
                attempt: 1,
                budget: budget_for_acceptance,
                participants_union: std::collections::HashSet::new(),
                current_participants: participants.clone(),
                summarize_after: task.summarize_after,
                auto_approve_plans: task.auto_approve_plans,
                session: session.clone(),
                // 発火の発話が図の根で、最初の試行のターン（Spec 80）。
                link: crate::causal::TurnLink {
                    root: message.id.clone(),
                    turn: message.id.clone(),
                    goal: task.goal_id.clone(),
                },
            },
        );
        Registered::Acceptance(previous.map(Box::new))
    } else if let Some(participants) = participants.clone() {
        // 根のターンが終わったら要約する（Spec 28 D7）。**ここでは待たない** —
        // 待つと予定のループが 1 件の依頼に塞がれる。完了の合図は
        // `AgentTyping { active: false }` で、ティッカーが既に聴いている。
        let previous = runtime
            .pending_summaries
            .lock()
            .await
            .insert(task.to.clone(), (participants, session.clone()));
        Registered::Summary(previous)
    } else {
        Registered::Nothing
    };

    // 新しい因果の根 = 空の連鎖（Spec 44 凍結 2）。
    match deliver(
        shared,
        &task.to,
        message.clone(),
        budget,
        participants,
        Vec::new(),
        // 計画の確認を開けない印を立てる 1 箇所目（Spec 53 凍結 11 (a)）。
        task.auto_approve_plans,
        session.clone(),
        // 図の根（Spec 80 凍結 2）。予定の発火は利用者の発話・外部依頼と並ぶ根。
        crate::causal::Origin::Root,
    )
    .await
    {
        Ok(()) => {
            shared.record(message, &session).await;
            if let Some(secs) = late_by_secs {
                note!("schedule once: schedule={} late_by={secs}", task.id);
            }
            true
        }
        Err(err) => {
            // 登録を配送の前の状態へ戻す（前の発火の登録が置き換わっていたなら、それを戻す）。
            if newly_in_flight {
                runtime.in_flight.lock().await.remove(&task.to);
            }
            match registered {
                Registered::Acceptance(previous) => {
                    let mut pending = runtime.pending_acceptances.lock().await;
                    match previous {
                        Some(previous) => {
                            pending.insert(task.to.clone(), *previous);
                        }
                        None => {
                            pending.remove(&task.to);
                        }
                    }
                }
                Registered::Summary(previous) => {
                    let mut pending = runtime.pending_summaries.lock().await;
                    match previous {
                        Some(previous) => {
                            pending.insert(task.to.clone(), previous);
                        }
                        None => {
                            pending.remove(&task.to);
                        }
                    }
                }
                Registered::Nothing => {}
            }
            // MailboxFull（背圧）: 消化せず次の tick で再試行する。
            // NotRunning: 上の running 判定との間で停止された競合。
            // どちらも次の tick が正しく拾い直す。
            note!("schedule: {} への配送を見送りました: {err}", task.to);
            // この発火のために作った会話は空のまま残さない — 次の tick が再試行するたびに
            // 空の会話が 1 つずつ増える。参照を手放してから消す（誰も持っていないので消せる）。
            if let Some(id) = created {
                drop(session);
                discard_empty_session(shared, &id).await;
            }
            false
        }
    }
}

/// 発火の根の会話を決める（Spec 75 凍結 14）。戻り値の 2 つ目は、この発火のために作った会話の ID。
///
/// `fresh` は新しい会話を作ってその参照を返し、**開いている会話も画面も動かさない**（Spec 28 D6 の
/// 「村全体を切り替える」を覆した）。`continue` と保存先の無い村は開いている会話。
/// **作れなくても発火は止めない** — 開いている会話へ届く。「新しい会話で始められなかったから
/// 今日の監視を落とす」は交換として悪い。
fn fire_session(shared: &Arc<Shared>, task: &ScheduledTask) -> (super::SessionRef, Option<String>) {
    if task.session_mode != SessionMode::Fresh {
        return (shared.open_ref(), None);
    }
    let Some(store) = shared.sessions.as_ref() else {
        // 保存先の無い村では会話の単位そのものが無い。開いている会話（メモリ）へ。
        return (shared.open_ref(), None);
    };
    match store.create_session(None) {
        Ok(session_id) => (shared.ref_to(&session_id), Some(session_id)),
        Err(err) => {
            note!("WARN schedule: 新しい会話を起こせませんでした: {err}");
            (shared.open_ref(), None)
        }
    }
}

/// 配送を見送った発火のために作った会話を消す（中身は空）。参照が残っていれば消さない。
///
/// `delete_session` と同じく、判定から削除まで `switch_gate` の read を握り、開かれていれば
/// 消さない（Spec 77 N6 — 作ってから消すまでの間に人が会話一覧から開いた場合）。
async fn discard_empty_session(shared: &Arc<Shared>, id: &str) {
    let Some(store) = shared.sessions.as_ref() else {
        return;
    };
    let _gate = shared.switch_gate.read().await;
    if id == shared.current_session() {
        note!("schedule: 空の会話 `{id}` は開かれているので消しません");
        return;
    }
    match shared.session_refs.when_unreferenced(id, || store.delete_session(id)) {
        Ok(Ok(())) => {}
        Ok(Err(err)) => note!("WARN schedule: 空の会話 `{id}` を消せませんでした: {err}"),
        Err(refs) => note!("WARN schedule: 空の会話 `{id}` は参照が {refs} 件残っているので消しません"),
    }
}

/// 前判定を走らせ、一致したら配送する（Spec 28）。**切り離したタスクで動く。**
///
/// 消化は呼び出し元が済ませてある — ここでの結末は「配送するかどうか」だけを
/// 決める。**走り終えたら必ず `probing` から外す**（外し忘れるとその予定は
/// 二度と発火しない静かな停止になる）。
async fn probe_and_deliver(
    shared: &Arc<Shared>,
    runtime: &Arc<ScheduleRuntime>,
    task: ScheduledTask,
    late_by_secs: Option<u64>,
) {
    let Some(probe) = task.probe.clone() else {
        return;
    };
    let (outcome, appendix) = run_probe(shared, runtime, &task.id, &probe).await;
    runtime.probing.lock().await.remove(&task.id);

    if !outcome.delivers() {
        return;
    }
    // `fresh` の会話は `deliver_scheduled` が予定ごとに作る（Spec 75 凍結 14）。
    deliver_scheduled(shared, runtime, &task, appendix, late_by_secs).await;
}

/// 前判定 1 本を走らせて結末と付記を返す。
///
/// **計器は必ず 1 行出す**（`outcome` と字数だけ。stdout の中身は 1 文字も
/// 出さない — `failures.md` #71: 計器は秘密の転送経路になる）。
async fn run_probe(
    shared: &Shared,
    runtime: &ScheduleRuntime,
    task_id: &str,
    probe: &ScheduleProbe,
) -> (ProbeOutcome, String) {
    let ProbeRun {
        outcome,
        appendix,
        exit,
        resolved,
        stdout_chars: chars,
        ..
    } = probe_once(shared, probe).await;
    note!(
        "schedule probe: id={task_id} outcome={} exit={exit} reason={} resolved={resolved} stdout_chars={chars}",
        outcome.as_str(),
        outcome.reason(),
    );
    // 画面へ出す用に直近の結末を残す（Spec 28 D8）。**ログとは別の器**で、
    // 「いま何が起きているか」は画面、「何が起きてきたか」はログが持つ。
    runtime.last_probe.lock().await.insert(
        task_id.to_owned(),
        crate::schedule_probe::ProbeReport {
            outcome: outcome.as_str().to_owned(),
            reason: outcome.reason().to_owned(),
            at_ms: crate::model::now_ms(),
        },
    );
    (outcome, appendix)
}

/// probe 1 本の実行結果（計器へ出す値 + 生の出力）。
///
/// `stdout` / `stderr` は**検収の抜粋の材料**（Spec 46 D4）で、前判定は使わない。
/// 計器へは字数と閉じた列挙だけを出す（#71 — 中身は 1 文字も出さない）。
pub(super) struct ProbeRun {
    pub(super) outcome: ProbeOutcome,
    appendix: String,
    exit: String,
    resolved: String,
    stdout_chars: usize,
    stdout: String,
    stderr: String,
}

impl ProbeRun {
    /// プロセスを起こす前に終わった結末（未承認・cwd 不在・PATH 不在）。
    fn without_process(outcome: ProbeOutcome, resolved: &str) -> Self {
        Self {
            outcome,
            appendix: String::new(),
            exit: "-".to_owned(),
            resolved: resolved.to_owned(),
            stdout_chars: 0,
            stdout: String::new(),
            stderr: String::new(),
        }
    }
}

/// 前判定と後判定が共有する probe 実行の本体（承認 → cwd → PATH → 実行 → 判定）。
pub(super) async fn probe_once(shared: &Shared, probe: &ScheduleProbe) -> ProbeRun {
    // 承認の確認が先。**未承認ならプロセスを 1 つも起こさない** —
    // 起こしてから捨てる形にすると、承認の意味が「結果を使わない」に落ちる。
    let approved = {
        let key = probe.approval_key(&shared.village_id.read().await.clone());
        match shared.probe_approvals.read().await.as_ref() {
            Some(store) => store.is_approved(&key),
            // 注入されていない = 承認を確かめる手段が無い。**走らせない側へ倒す。**
            None => false,
        }
    };
    if !approved {
        return ProbeRun::without_process(ProbeOutcome::Unapproved, "-");
    }

    // 作業フォルダ。**検査は実行時だけ**（読み込みで弾くと、村を配った先で
    // 存在しないパスを指しているだけでスケジュール全体が読めなくなる）。
    let cwd = probe
        .cwd
        .as_ref()
        .map_or_else(|| shared.store.root().to_path_buf(), std::path::PathBuf::from);
    if !cwd.is_dir() {
        return ProbeRun::without_process(ProbeOutcome::Error(ProbeError::CwdMissing), "-");
    }

    // **PATH は実行のたびに引き直す**（直したら次の実行から変わってほしい）。
    let Some(program) = crate::process::resolve_program(&probe.command) else {
        return ProbeRun::without_process(ProbeOutcome::Error(ProbeError::NotFound), "-");
    };
    let resolved = crate::process::display_path(&program);

    // 打ち切りは probe 側のトークンを持たない — 人の「全ターン停止」は
    // サーヴァントのターンを止めるもので、前判定は因果の外にある。
    let ran =
        crate::process::spawn_and_wait(&program, &probe.args, &cwd, probe.timeout_secs, None).await;

    match ran {
        crate::process::Ran::Finished {
            code,
            stdout,
            stderr,
        } => {
            let chars = stdout.chars().count();
            let exit = code.map_or_else(|| "-".to_owned(), |c| c.to_string());
            let (outcome, appendix) = match judge(&stdout, &probe.expect) {
                Judgement::Match { appendix } => (ProbeOutcome::Match, appendix),
                Judgement::NoMatch => (ProbeOutcome::NoMatch, String::new()),
                Judgement::SignalTruncated => (
                    ProbeOutcome::Error(ProbeError::SignalTruncated),
                    String::new(),
                ),
            };
            ProbeRun {
                outcome,
                appendix,
                exit,
                resolved,
                stdout_chars: chars,
                stdout,
                stderr,
            }
        }
        crate::process::Ran::TimedOut => {
            ProbeRun::without_process(ProbeOutcome::Timeout, &resolved)
        }
        crate::process::Ran::SpawnFailed(_) | crate::process::Ran::WaitFailed(_) => {
            ProbeRun::without_process(ProbeOutcome::Error(ProbeError::SpawnFailed), &resolved)
        }
        // probe にトークンを渡していないので、この腕は構造上通らない。
        crate::process::Ran::Cancelled => {
            ProbeRun::without_process(ProbeOutcome::Error(ProbeError::SpawnFailed), &resolved)
        }
    }
}

/// 予定の因果が終わったので、参加した個体を要約する（Spec 28 の `summarizeAfter`）。
///
/// **対象は「根 + 待って答えを返し終えた個体」。** `handoff` で渡した先は入らない —
/// 渡した側は待っていないので、終わったことを観測する点が無い。
///
/// **人が押す「要約して続ける」との違いは対象だけ**で、要約そのものの規律
/// （本人のモデルが書く / ツールは提示しない / 保存が済んでから畳む / 空なら
/// 畳まない）は 1 つも変えていない。
async fn summarize_causality(
    shared: &Shared,
    root: &AgentId,
    participants: &Participants,
    session: &super::SessionRef,
) {
    let targets = match participants.lock() {
        Ok(set) => set.clone(),
        // 毒されたロックで要約を諦める理由が無い（中身は名前の集合だけ）。
        Err(poisoned) => poisoned.into_inner().clone(),
    };
    summarize_targets(shared, root, targets, session).await;
}

/// 要約の本体（`summarize_causality` と後判定の確定が共有する 1 実装）。
async fn summarize_targets(
    shared: &Shared,
    root: &AgentId,
    mut targets: std::collections::HashSet<AgentId>,
    // 根の会話（Spec 75 凍結 7）。要約はこの会話から読み、この会話へ書く。
    session: &super::SessionRef,
) {
    // **根は必ず対象。** 依頼を受けて答えた本人で、履歴が最も伸びている。
    targets.insert(root.clone());

    match shared.summarize_agents(session, Some(&targets)).await {
        Ok(0) => {}
        Ok(done) => note!("schedule summarize: root={root} agents={done}"),
        // 要約できないことは、次の発火を止める理由にならない。
        Err(err) => note!("WARN schedule summarize: root={root} に失敗しました: {err}"),
    }
}

/// 根のターンの完了を待っている後判定 1 件（Spec 46）。
///
/// 「新しい封筒・同じ財布」（凍結 3）の**財布の側**がここに住む —
/// `budget` は発火時の `Arc` で、再依頼の封筒へそのまま積まれる。
pub(super) struct AcceptancePending {
    /// 予定の ID（計器と直近の結末の鍵）。
    task_id: String,
    /// 発火の宛先（因果の根）。
    to: AgentId,
    /// **初回に配送した本文**（【定期実行】ヘッダ + 依頼文 + 前判定の付記）。
    /// 再依頼はこれをベースに**最新の失敗注記 1 個だけ**を足す（D4 — 累積しない）。
    base_content: String,
    /// 検収の設定。
    acceptance: crate::schedule::Acceptance,
    /// 今回の試行番号（1 始まり）。
    attempt: u8,
    /// 発火時の財布。`None` = 天井の無い村（予算の条件は常に真）。
    budget: Option<Arc<BudgetPool>>,
    /// 全試行の参加者の和（確定後の要約の対象。participants の器そのものは
    /// 試行ごとに新品 — 凍結 3。和を取るのは、continue セッションの因果として
    /// 全試行が地続きだから）。
    participants_union: std::collections::HashSet<AgentId>,
    /// 今回の試行の参加者集合（完了時に和へ畳む）。
    current_participants: Option<Participants>,
    /// 確定後に要約するか。
    summarize_after: bool,
    /// 再依頼の封筒に計画の確認を開けない印を立てるか（Spec 53 — 発火時の
    /// 予定の値を写す。**メモリだけ**の構造体なので再起動後の再依頼は存在しない）。
    auto_approve_plans: bool,
    /// 発火の根の会話（Spec 75 凍結 1・8）。再依頼・確定後の要約はこの会話へ。後判定は
    /// 個体と**この会話**の両方が一致した `AgentTyping { active: false }` でだけ取り出す。
    session: super::SessionRef,
    /// 発火の根と、直前の試行のターン（Spec 80 凍結 3・4）。再依頼は `via = redeliver` の子として
    /// 発火の根へ入り、配送のたびに `turn` を新しい試行の発話の id へ進める。
    link: crate::causal::TurnLink,
}

/// 完了した試行 1 回ぶんの後判定（Spec 46 D2 の「後判定 → 確定 → 要約」の直列）。
///
/// **切り離したタスクで動く**（検収コマンドは `timeoutSecs` まで走りうる）。
async fn acceptance_step(
    shared: &Arc<Shared>,
    runtime: &Arc<ScheduleRuntime>,
    mut state: AcceptancePending,
) {
    // 今回の試行の参加者を和へ畳む（要約は確定後に 1 回 — D2）。
    if let Some(participants) = state.current_participants.take() {
        let set = match participants.lock() {
            Ok(set) => set.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        };
        state.participants_union.extend(set);
    }

    let run = probe_once(shared, &state.acceptance.probe).await;
    // 計器は契約の形そのまま（語彙は schedule probe: 行と同一 — 凍結 7）。
    note!(
        "acceptance: schedule={} attempt={}/{} outcome={}",
        state.task_id,
        state.attempt,
        state.acceptance.max_attempts,
        run.outcome.as_str(),
    );
    runtime.last_acceptance.lock().await.insert(
        state.task_id.clone(),
        crate::schedule_probe::ProbeReport {
            outcome: run.outcome.as_str().to_owned(),
            reason: run.outcome.reason().to_owned(),
            at_ms: crate::model::now_ms(),
        },
    );

    // 予算の条件（D3 の表）。`None` = 天井の無い村では常に真。
    let has_budget = state
        .budget
        .as_ref()
        .is_none_or(|pool| pool.has_remaining());
    if crate::schedule_probe::should_redeliver(
        &run.outcome,
        state.attempt,
        state.acceptance.max_attempts,
        has_budget,
    ) {
        let excerpt = crate::schedule_probe::acceptance_excerpt(&run.stdout, &run.stderr);
        redeliver_for_acceptance(shared, runtime, state, &excerpt).await;
    } else {
        settle_acceptance(shared, &state).await;
    }
}

/// 検収の不一致を受けた再依頼（Spec 46 D4 / 凍結 3「新しい封筒・同じ財布」）。
///
/// **前判定は通らない**（凍結 6 — ここが封筒を直接組むので構造で成立する）。
/// **セッションも切り替えない**（凍結 5 — continue 固定。fresh の予定でも
/// 再依頼は初回の試行が作った会話に積む）。
async fn redeliver_for_acceptance(
    shared: &Arc<Shared>,
    runtime: &Arc<ScheduleRuntime>,
    mut state: AcceptancePending,
    excerpt: &str,
) {
    let language = shared
        .world
        .read()
        .await
        .language()
        .unwrap_or(crate::world::Language::Ja);
    // ベースは常に初回の依頼文。注記は最新の 1 個だけ（累積しない —
    // 経緯は continue セッションの履歴の側に全部ある）。
    let content = match language {
        crate::world::Language::Ja => format!(
            "{}\n\n（前回の検収が不一致でした。検収コマンドの出力:\n{excerpt}）",
            state.base_content
        ),
        crate::world::Language::En => format!(
            "{}\n\n(The previous acceptance check did not match. Acceptance command output:\n{excerpt})",
            state.base_content
        ),
    };
    let message = AgentMessage::new(
        Endpoint::System,
        Endpoint::Agent {
            id: state.to.clone(),
        },
        content,
        0,
    );
    // 新しい封筒: cancel と participants は新品（試行ごとに独立した完了検知と
    // 打ち切り）。財布だけが発火時の Arc（`new_root_budget` を呼ばない）。
    let participants: Option<Participants> = state
        .summarize_after
        .then(|| Arc::new(std::sync::Mutex::new(std::collections::HashSet::new())));
    let to = state.to.clone();
    let session = state.session.clone();
    let task_id = state.task_id.clone();
    let auto_approve_plans = state.auto_approve_plans;
    let budget = state.budget.clone();
    // 再依頼は発火の根の子（Spec 80 凍結 3 — `via = redeliver`・親は直前の試行のターン）。
    let origin = crate::causal::Origin::child(state.link.clone(), crate::causal::TurnVia::Redeliver);
    state.link.turn = message.id.clone();
    // **配送の前に登録する**（Spec 77 #10 — この関数は切り離した `acceptance_step` の中で走るので、
    // 配送してから登録すると、再依頼のターンが先に終わったときに完了の合図を取り逃す）。
    let newly_in_flight = runtime.in_flight.lock().await.insert(to.clone());
    state.attempt += 1;
    state.current_participants = participants.clone();
    runtime.pending_acceptances.lock().await.insert(to.clone(), state);
    match deliver(
        shared,
        &to,
        message.clone(),
        budget,
        participants,
        Vec::new(),
        // 印を立てる 2 箇所目（Spec 53 凍結 11 (a) — 発火時の予定の値）。
        auto_approve_plans,
        // 元の発火の会話（Spec 75 凍結 1 — `fresh` で作った会話を含む）。
        session.clone(),
        origin,
    )
    .await
    {
        Ok(()) => {
            shared.record(message, &session).await;
        }
        Err(err) => {
            // 受信箱の飽和・停止の競合。配送を回し続けると確定が永遠に来ない
            // 沈黙になるので、**記録して確定へ倒す**（次の発火がやり直す）。
            note!("acceptance: schedule={task_id} の再依頼を見送りました: {err}");
            if newly_in_flight {
                runtime.in_flight.lock().await.remove(&to);
            }
            // 登録を取り戻して確定する。取り戻せない（配送に失敗したのに、その間に同じ個体の
            // 同じ会話のターンが終わって後判定が持ち出した）なら、持ち出した側が確定させる。
            let state = runtime.pending_acceptances.lock().await.remove(&to);
            if let Some(state) = state {
                settle_acceptance(shared, &state).await;
            }
        }
    }
}

/// 後判定ループの確定（Spec 46 D2）。
///
/// **要約は確定の理由を問わず走る**（match / 試行上限 / 判定不能 / 予算枯渇の
/// どれでも。`summarizeAfter` の既存の意味論を変えない — rev2 で査読の
/// 「予算枯渇時はスキップ」を却下した側）。
async fn settle_acceptance(shared: &Arc<Shared>, state: &AcceptancePending) {
    if state.summarize_after {
        summarize_targets(shared, &state.to, state.participants_union.clone(), &state.session)
            .await;
    }
}

impl Orchestrator {
    /// 登録済みの予定（登録順）。
    pub async fn schedules(&self) -> Vec<ScheduledTask> {
        self.shared.schedules.read().await.clone()
    }

    /// 予定を登録する。
    ///
    /// # Errors
    /// - 再現規則が不正な場合 [`CoreError::InvalidSchedule`]
    /// - 宛先が未登録の場合 [`CoreError::AgentNotFound`]
    /// - `schedules.json` が壊れていて書き込みが保護されている場合
    ///   [`CoreError::ScheduleStoreBlocked`]
    pub async fn create_schedule(
        &self,
        to: AgentId,
        message: String,
        recurrence: Recurrence,
        options: ScheduleOptions,
    ) -> CoreResult<ScheduledTask> {
        self.ensure_schedules_writable()?;
        // 宛先の存在確認。停止中は許す（発火時に飛ばす規則が受け止める）が、
        // 未登録は登録の時点で弾く — 発火するまで誰も気づかない予定を作らせない。
        self.shared.world.read().await.agent(&to)?;

        let task = ScheduledTask {
            id: uuid::Uuid::new_v4().to_string(),
            to,
            message,
            recurrence,
            created_at_ms: crate::model::now_ms(),
            last_consumed_due_ms: None,
            enabled: true,
            probe: options.probe,
            session_mode: options.session_mode,
            summarize_after: options.summarize_after,
            acceptance: options.acceptance,
            auto_approve_plans: options.auto_approve_plans,
            goal_id: options.goal_id,
        };
        // **組み立てた 1 件をまとめて検証する。** 欄ごとに検証を書くと、
        // 欄が増えたときにここを直す仕事が生える（読み込み側と同じ述語を通す）。
        task.validate().map_err(|err| CoreError::InvalidSchedule {
            reason: err.to_string(),
        })?;

        let mut schedules = self.shared.schedules.write().await;
        // 目標に結び付ける予定の宛先は担当に限る（Spec 92。ロックの順は schedules → goals）。
        super::goals::check_binding(&self.shared, task.goal_id.as_deref(), &task.to).await?;
        schedules.push(task.clone());
        // 書き込みロックを持ったまま保存する。保存を外に出すと、並んだ 2 つの
        // 変更が互いの内容を tmp ファイルで踏み合う（world.json には無い事情 —
        // あちらの書き手は UI だけだが、こちらは ticker と UI の 2 系統ある）。
        self.shared.store.save_schedules(&schedules).await?;
        Ok(task)
    }

    /// 前判定の承認を答える口を差し込む（Spec 28）。
    ///
    /// **差し込むまで前判定は 1 本も走らない**（承認を確かめる手段が無いので
    /// `unapproved` へ倒れる）。実体は GUI 層が `{app_data_dir}` に持つ —
    /// workspace に置くと承認ごと配布され、防御にならない。
    pub async fn set_probe_approvals(&self, approvals: Arc<dyn ProbeApprovals>) {
        *self.shared.probe_approvals.write().await = Some(approvals);
    }

    /// 予定ごとの直近 1 回の判定の結末（Spec 28 D8）。プロセス寿命。
    ///
    /// **不一致・失敗は会話ログへ流さない**（監視の頻度で本物の通知が埋まる）
    /// が、画面には出す — `error` / `timeout` は人が直せるので、
    /// どこにも出さないと「動かないが理由が分からない」になる。
    pub async fn probe_reports(&self) -> HashMap<String, crate::schedule_probe::ProbeReport> {
        self.schedule_runtime.last_probe.lock().await.clone()
    }

    /// 予定ごとの直近 1 回の**検収**の結末（Spec 46）。プロセス寿命。
    ///
    /// `probe_reports` と同じ器・同じ理由 — 不一致・失敗は会話ログへ流さないが、
    /// 沈黙にもしない（判定不能 3 値は人が直せる）。
    pub async fn acceptance_reports(&self) -> HashMap<String, crate::schedule_probe::ProbeReport> {
        self.schedule_runtime.last_acceptance.lock().await.clone()
    }

    /// この村の識別子（`{workspace}/village_id`）。承認鍵の salt。
    ///
    /// GUI は承認を書くときにこの値で鍵を組む。**コアが持っている値をそのまま
    /// 使わせる** — 2 箇所で読むと、片方がファイルを読み直して食い違う。
    pub async fn village_id(&self) -> String {
        self.shared.village_id.read().await.clone()
    }

    /// 予定を書き換える（id は不変）。
    ///
    /// **保つのは同一性と履歴、差し替えるのは内容。** `id` / `created_at_ms` /
    /// `last_consumed_due_ms` / `enabled` は据え置く — 消化の記録を捨てると、
    /// 編集した瞬間に過去の予定時刻が「未消化」へ戻って再発火する。
    /// 一時停止も編集で黙って解除しない（再開は人の明示操作）。
    ///
    /// **直近の判定・検収の表示は消す。** 残すと旧いコマンドの結果が新しい
    /// 定義の結果として読まれる（器はプロセス寿命の表示専用 — ログは残る）。
    ///
    /// **飛行中の因果には触らない。** 走っている前判定・検収の輪は旧設定のまま
    /// 完走し、次の発火から新設定が効く（予定はメモリ所有 + ファイル投影）。
    ///
    /// # Errors
    /// - 該当 ID が無い場合 [`CoreError::ScheduleNotFound`]
    /// - 宛先が未登録の場合 [`CoreError::AgentNotFound`]
    /// - 値が不正な場合 [`CoreError::InvalidSchedule`]（既存の予定は変わらない）
    /// - `schedules.json` が保護されている場合 [`CoreError::ScheduleStoreBlocked`]
    pub async fn update_schedule(
        &self,
        id: &str,
        to: AgentId,
        message: String,
        recurrence: Recurrence,
        options: ScheduleOptions,
    ) -> CoreResult<ScheduledTask> {
        self.ensure_schedules_writable()?;
        // 宛先の存在確認は create と同じ規律 — 発火するまで誰も気づかない
        // 宛先を書かせない（停止中は許す）。
        self.shared.world.read().await.agent(&to)?;

        let mut schedules = self.shared.schedules.write().await;
        let task = schedules
            .iter_mut()
            .find(|task| task.id == id)
            .ok_or_else(|| CoreError::ScheduleNotFound(id.to_owned()))?;

        let updated = ScheduledTask {
            id: task.id.clone(),
            to,
            message,
            recurrence,
            created_at_ms: task.created_at_ms,
            last_consumed_due_ms: task.last_consumed_due_ms,
            enabled: task.enabled,
            probe: options.probe,
            session_mode: options.session_mode,
            summarize_after: options.summarize_after,
            acceptance: options.acceptance,
            auto_approve_plans: options.auto_approve_plans,
            goal_id: options.goal_id,
        };
        // 検証は create と同じ 1 述語。**通らなければ既存の予定に指一本触れない。**
        updated.validate().map_err(|err| CoreError::InvalidSchedule {
            reason: err.to_string(),
        })?;
        super::goals::check_binding(&self.shared, updated.goal_id.as_deref(), &updated.to).await?;
        *task = updated.clone();
        self.shared.store.save_schedules(&schedules).await?;
        drop(schedules);

        // 表示専用の直近の結末を消す（doc 冒頭の理由）。ID 単位なので、
        // 他の予定の表示には触れない。
        self.schedule_runtime.last_probe.lock().await.remove(id);
        self.schedule_runtime.last_acceptance.lock().await.remove(id);
        Ok(updated)
    }

    /// 予定を削除する。
    ///
    /// # Errors
    /// - 該当 ID が無い場合 [`CoreError::ScheduleNotFound`]
    pub async fn delete_schedule(&self, id: &str) -> CoreResult<()> {
        self.ensure_schedules_writable()?;
        let mut schedules = self.shared.schedules.write().await;
        let before = schedules.len();
        schedules.retain(|task| task.id != id);
        if schedules.len() == before {
            return Err(CoreError::ScheduleNotFound(id.to_owned()));
        }
        self.shared.store.save_schedules(&schedules).await
    }

    /// 予定の一時停止・再開（Spec 07 の `enabled`）。
    ///
    /// # Errors
    /// - 該当 ID が無い場合 [`CoreError::ScheduleNotFound`]
    pub async fn set_schedule_enabled(&self, id: &str, enabled: bool) -> CoreResult<()> {
        self.ensure_schedules_writable()?;
        let mut schedules = self.shared.schedules.write().await;
        let task = schedules
            .iter_mut()
            .find(|task| task.id == id)
            .ok_or_else(|| CoreError::ScheduleNotFound(id.to_owned()))?;
        task.enabled = enabled;
        self.shared.store.save_schedules(&schedules).await
    }

    /// 予定の発火判定を 1 回実行する。
    ///
    /// 通常はティッカーが `Local::now()` で呼ぶ。**時刻を引数に取るのは
    /// テストのため**（壁時計に依存するテストを書かない — Spec 04 の規律）。
    pub async fn run_schedule_tick<Tz: chrono::TimeZone>(&self, now: chrono::DateTime<Tz>) {
        schedule_tick(&self.shared, &self.schedule_runtime, now).await;
    }

    /// `schedules.json` が読めない状態での書き込みを拒否する。
    fn ensure_schedules_writable(&self) -> CoreResult<()> {
        match &self.shared.schedules_blocked {
            Some(reason) => Err(CoreError::ScheduleStoreBlocked {
                reason: reason.clone(),
            }),
            None => Ok(()),
        }
    }
}

/// 予定の配送と登録の順序（Spec 77 #10）。
///
/// 前判定つき（`probe_and_deliver`）と検収の再依頼（`acceptance_step`）は切り離したタスクで走るので、
/// 配送してから `in_flight` / `pending_*` へ登録すると、ターンがその前に終わったときに完了の合図
/// （`AgentTyping { active: false }`）を取り逃す。外から決定的に割り込めないので、関数の本文の
/// 並び（登録が配送より前にあるか）をソースで留める。
#[cfg(test)]
mod registration_order_tests {
    const SOURCE: &str = include_str!("schedules.rs");

    /// 行コメントを落とした関数の本文（走査テストはコメントも読むので、doc の字面に引っかからないように）。
    fn body_of(name: &str) -> String {
        // Windows の作業コピーは CRLF のことがある（索引は LF）。
        let source = SOURCE.replace("\r\n", "\n");
        let start = source
            .find(&format!("async fn {name}("))
            .unwrap_or_else(|| panic!("{name} が見つからない"));
        let rest = &source[start..];
        let end = rest.find("\n}\n").expect("関数の終わり");
        rest[..end]
            .lines()
            .map(|line| match line.find("//") {
                Some(at) => &line[..at],
                None => line,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn assert_registered_before_delivery(name: &str) {
        let body = body_of(name);
        let delivered = body.find("match deliver(").expect("配送の呼び出し");
        let registered = body
            .find("in_flight.lock().await.insert(")
            .expect("in_flight への登録");
        assert!(
            registered < delivered,
            "{name}: in_flight への登録が配送より後にある（ターンが先に終わると完了の合図を取り逃す）"
        );
        let pending = body
            .find("pending_acceptances")
            .expect("pending_acceptances への登録");
        assert!(
            pending < delivered,
            "{name}: pending_acceptances への登録が配送より後にある"
        );
    }

    #[test]
    fn a_scheduled_fire_registers_before_it_delivers() {
        assert_registered_before_delivery("deliver_scheduled");
        let body = body_of("deliver_scheduled");
        let delivered = body.find("match deliver(").unwrap();
        let summaries = body.find("pending_summaries").expect("pending_summaries への登録");
        assert!(summaries < delivered, "deliver_scheduled: pending_summaries への登録が配送より後にある");
    }

    #[test]
    fn a_redelivery_registers_before_it_delivers() {
        assert_registered_before_delivery("redeliver_for_acceptance");
    }
}
