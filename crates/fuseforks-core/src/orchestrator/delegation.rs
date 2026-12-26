//! 委譲と転送（Spec 04 / 20）。`ask_*` / `plan` / `transfer_to_*` の
//! 提示・判定・配送。
//!
//! **1 ファイルに集めたのは、変更履歴がここで繋がっているから** — 95 コミットの
//! ペア集計で handle_message と HandoffTools が 9 回、run_plan が 9 回、
//! ask_agent が 7 回、deliver_and_wait が 5 回、同時に変わっている。
//! 因果が輪になっている（`ask` が `deliver_and_wait` を呼び、それが新しい
//! ターンを起こす）ためで、提示・判定・配送を別ファイルへ分けると
//! 1 つの変更が散る。
//!
//! **答えの行き先が逆**なのがこの層の核心。`ask_*` は依頼主へ戻り（戻り先は
//! `reply_to` が決めておりモデルは触れない）、`transfer_to_*` は会話ごと渡す。
//! 取り違えると 1 つの依頼が 2 本に分裂する（`failures.md` #96）。

use super::*;

use crate::world::Language;

/// `ask` / `plan` が送り出す連鎖 = 依頼元の連鎖 + 自分（Spec 44 凍結 2 —
/// **判定は追加後の連鎖に対して行う**。追加前だと自己委譲だけがすり抜けて
/// 自分の受信箱を永遠に待つ。今のトポロジーは自己ループの辺を拒否する
/// （`world.rs` の `validate_connections`）ので実機では到達不能だが、
/// 判定の規則をトポロジーの検証に寄りかからせない — 検証が緩んだ日に
/// 黙って穴が開く形にしない）。
pub(super) fn chain_with(waiting: &[AgentId], from: &Endpoint) -> Vec<AgentId> {
    let mut chain = waiting.to_vec();
    if let Endpoint::Agent { id } = from {
        chain.push(id.clone());
    }
    chain
}

/// 転送が運ぶ連鎖 = 末尾（直近の依頼主）を除いた残り。**空なら空のまま**
/// （Spec 44 凍結 2 — アンダーフローしない）。末尾を除くのは、転送が
/// `HandedOff` の返信でその待ちを**配送より前に**解くため（`turn.rs` の
/// 返信 → 配送の順）。上流（依頼主の依頼主…）はまだブロック中なので残す。
pub(super) fn trimmed_chain(waiting: &[AgentId]) -> Vec<AgentId> {
    let mut chain = waiting.to_vec();
    chain.pop();
    chain
}

/// 他のエージェントへ質問し、**答えを待って**返す（委譲）。
///
/// 転送との違いは行き先だけ。転送は制御ごと渡してユーザーへ返るが、委譲は
/// 答えが呼び出し元へ戻り、ツール結果として会話が続く。
///
/// **必ず有限時間で戻る。** 相手が応答しない・相互に委譲し合う配置では
/// 待ち合わせが起きうるので、上限で打ち切って理由を文字列で返す
/// （ツールの失敗は会話を止めない、という既存の規律に合わせる）。
#[allow(clippy::too_many_arguments)]
pub(super) async fn ask_agent(
    shared: &Arc<Shared>,
    from: &AgentId,
    to: &AgentId,
    call: &crate::llm::ToolCall,
    hop: u8,
    parent: &tokio_util::sync::CancellationToken,
    budget: Option<&Arc<BudgetPool>>,
    participants: Option<&Participants>,
    waiting: &[AgentId],
    drops_attachment: &[crate::attachment::AttachmentKind],
    auto_approve_plans: bool,
    // この因果の会話（Spec 75 凍結 1）。受け取った値を写すだけで上書きしない。
    session: &super::SessionRef,
    // 送り手のターンの控え（Spec 80 凍結 3）。子の封筒は `via = ask`。
    lineage: &crate::causal::Lineage,
) -> CoreResult<String> {
    // 依頼元のターンに添付が付いていたら、届かないことを本文で断る（D6）。
    // System 行と同じく**記録時の言語**で書く（Spec 35 D6）。
    let language = shared
        .world
        .read()
        .await
        .language()
        .unwrap_or(crate::world::Language::Ja);
    let question = note_dropped_attachment(
        call.args
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or_default(),
        drops_attachment,
        language,
    );

    let next_hop = hop.saturating_add(1);
    if next_hop >= shared.config.max_hops {
        shared.emit(CoreEvent::HopLimitReached {
            agent_id: from.clone(),
            max_hops: shared.config.max_hops,
        });
        return Ok(super::reply_text::hop_limit_ask(language).to_owned());
    }

    // ask は分類を捨てる（.0）。分類は波ペインの素材で、ask の関心ではない。
    Ok(deliver_and_wait(
        shared,
        &Endpoint::Agent { id: from.clone() },
        to,
        &question,
        next_hop,
        parent,
        budget,
        participants,
        waiting,
        &lineage.origin(crate::causal::TurnVia::Ask, None),
        auto_approve_plans,
        session,
    )
    .await
    .0)
}

/// 1 件の依頼を配送し、答えを待つ（`ask` と `plan` の共通部分）。
///
/// **切り出してあるのは、2 つの経路で失敗の文言と境界を揃えるため。**
/// 別々に書くと、同じ配置で ask は通り plan は止まる、という説明できない差が
/// いずれ生まれる。`hop` の判定は呼び出し側に置く — plan では波全体で
/// 一様に決まる制約なので、タスクごとに判定すると同じ文字列が人数分並ぶ。
///
/// 戻り値は**必ず文字列と分類の組**。相手が停止中でも無応答でも例外にしない
/// （ツールの失敗で会話を止めない、という既存の規律）。分類（Spec 08）は
/// 波ペインのセル色の素材で、`ask` 側は捨てるだけ — 計時も同じ理由で
/// ここに入れない（plan の観測の関心を ask に背負わせない）。
#[allow(
    clippy::too_many_arguments,
    reason = "因果の付随物（予算・打ち切り・参加者）は 1 つの構造体へ畳めるが、\
              畳むと『どの配送が何を運ぶか』が呼び出し側から読めなくなる。\
              ask / plan の 2 つのハンドラも同じ理由で許容済み"
)]
pub(super) async fn deliver_and_wait(
    shared: &Arc<Shared>,
    from: &Endpoint,
    to: &AgentId,
    question: &str,
    next_hop: u8,
    parent: &tokio_util::sync::CancellationToken,
    budget: Option<&Arc<BudgetPool>>,
    participants: Option<&Participants>,
    waiting: &[AgentId],
    // 図の由来（Spec 80 凍結 3）。渡り方（ログの `via=`）もここから読む。外部依頼は根、ほかは子。
    origin: &crate::causal::Origin,
    // 計画の確認を開けない印（Spec 53 凍結 11 (a)）。依頼元の封筒の値を**写すだけ**。
    auto_approve_plans: bool,
    // この因果の会話（Spec 75 凍結 1）。**自分では決めない** — 新しい根（外部依頼）も写す経路
    // （ask / plan / 判断役 / 検証）も呼び手が渡す。依頼の発話と封筒はこの会話へ。
    session: &super::SessionRef,
) -> (String, PlanTaskState) {
    // 依頼主が読む結果の文は村の言語で書く（`reply_text`）。どの出口でも同じ値なので先に 1 回。
    let language = shared
        .world
        .read()
        .await
        .language()
        .unwrap_or(crate::world::Language::Ja);

    // 予算が尽きていたら配送そのものを始めない（token_budget の exhaustion —
    // 「新しい配送を始めない」の実装点。波の並列配送でも、兄弟タスクの消費で
    // 先に尽きたらここで止まる）。
    if let Some(pool) = budget
        && !pool.has_remaining()
    {
        return (
            super::reply_text::budget_not_delivered(language).to_owned(),
            PlanTaskState::BudgetExhausted,
        );
    }

    // 輪の検出（Spec 44）。**判定は追加後の連鎖に対して**行い、受信箱へ積まず、
    // 会話にも「尋ねた」を記録しない — 尋ねられていないので、記録すると
    // 広場ログが起きなかった配送を語る。輪 = 待ちの循環はここでしか生まれない
    // （転送は待たない）ので、この 1 箇所で不成立が閉じる（凍結 1・3）。
    let chain = chain_with(waiting, from);
    if chain.contains(to) {
        note!(
            "ask refused: agent={} to={to} via={} reason=circular chain=[{}]",
            match from {
                Endpoint::Agent { id } => id.to_string(),
                other => format!("{other:?}"),
            },
            origin.via().label(),
            chain
                .iter()
                .map(AgentId::as_str)
                .collect::<Vec<_>>()
                .join(","),
        );
        return (
            super::reply_text::circular(to.as_str(), language),
            PlanTaskState::Undeliverable,
        );
    }

    // 送り手は `Endpoint` で受ける（Spec 25）。**ここに `Endpoint::Agent` を
    // 焼き込んでいたので、外部依頼が「サーヴァント発」に化けていた** —
    // 待ち方・失敗の分類・予算の検査は 1 字も変えずに、送り手だけを広げる。
    let mut outgoing =
        AgentMessage::new(from.clone(), Endpoint::Agent { id: to.clone() }, question, next_hop);
    // 質問自体のトークンは呼び出し元のターンに計上済み。二重計上しない。
    outgoing.tokens = 0;
    // 受信箱の枠を記録より先に取る（Spec 77 N10）。停止中・満杯の相手への依頼は記録しない —
    // サーヴァント同士の発話は広場ログに出るので、記録すると配られていない依頼が他の個体の
    // プロンプトに載る（上の輪の拒否が記録を避けるのと同じ理由）。
    let permit = match super::reserve_mailbox(shared, to).await {
        Ok(permit) => permit,
        Err(err) => {
            // 相手が停止中・受信箱が飽和。会話は止めず、モデルに事実を返す。
            return (
                super::reply_text::undeliverable(&err, language),
                PlanTaskState::Undeliverable,
            );
        }
    };
    shared.record(outgoing.clone(), session).await;
    // 図の因果（Spec 80 凍結 1・6）。発話の id が決まったここで確定し、子なら送り手のツールの
    // 区間へ添える器へ id を書く。**記録の後** — 配られない依頼（輪の拒否・停止中の相手）は子にしない。
    let cause = origin.resolve(&outgoing.id);

    let (tx, rx) = tokio::sync::oneshot::channel();
    let envelope = Envelope {
        incoming: outgoing,
        reply_to: Some(tx),
        // 依頼元ターンの子（Spec 10 Phase 2）。依頼元が切られたら、この封筒が
        // 生んだ仕事（未着手の畳み・飛行中の検知）だけが連鎖して止まる。
        // 受信側の別の依頼は別トークンなので巻き添えにならない。
        cancel: Some(parent.child_token()),
        // 依頼元と同じ因果 = 同一の Arc（新しいプールを作らない）。
        budget: budget.cloned(),
        // 参加者も同じ因果を運ぶ。**入れるのは答えが返った後**（下）。
        participants: participants.cloned(),
        // 待ち手の連鎖（Spec 44）。上で判定に使った追加後の形をそのまま運ぶ。
        waiting: chain,
        auto_approve_plans,
        session: session.clone(),
        cause,
    };

    permit.send(envelope);

    // 待ちの上限は村の設定（Spec 44 — `World::ask_timeout()`・None = 600 秒）。
    // 呼び出しごとに読むので、保存すれば次の委譲から効く。
    let ask_timeout = shared.world.read().await.ask_timeout();
    match tokio::time::timeout(ask_timeout, rx).await {
        // 答え（Answered）か転送の事実（HandedOff）。刻み手は handle_message。
        Ok(Ok(reply)) => {
            // **ここが「待って完了した」の唯一の観測点**（Spec 28 D7）。
            // `handoff` はこの関数を通らないので、渡した先は入らない。
            //
            // **転送の事実（HandedOff）では数えない。** 返ってきたのは
            // 「別の人へ回した」という事実であって、この個体が仕事を
            // 終えた証拠ではない — 履歴が伸びていないので要約する物が無い。
            if reply.kind == PlanTaskState::Answered
                && let Some(set) = participants
                && let Ok(mut set) = set.lock()
            {
                set.insert(to.clone());
            }
            (reply.text, reply.kind)
        }
        // 相手が答えずにタスクを終えた（停止・失敗）。転送で応じた場合は
        // handle_message が事実を送るので、ここへは来ない。
        Ok(Err(_)) => (
            super::reply_text::no_answer(language).to_owned(),
            PlanTaskState::NoAnswer,
        ),
        Err(_) => (
            super::reply_text::timed_out(language).to_owned(),
            PlanTaskState::TimedOut,
        ),
    }
}

/// 並列委譲（`plan`）を 1 波ぶん実行する（Spec 04）。
///
/// # 失敗の 3 分類
///
/// 処方が分かれる根拠は「**その値がいつ確定するか**」の 1 点だけ:
///
/// - **静的な不正**（波の中で不変・事前に確かめられる）→ **何も配送せず差し戻す**
/// - **波全体で一様な制約**（波の中で不変・全タスクが同値）→ **1 つの結果文字列**
/// - **動的な失敗**（配送の瞬間まで確定しない）→ **そのタスクの結果文字列**
///
/// 部分実行を避けるのは、「どこまで走ったか」の追跡を利用者に強いるから。
/// ただし稼働状態は**確かめても配送時には別の値でありうる**ので検証に含めない。
/// 確かめられないものを検証に含めると、嘘の保証になる。
///
/// 戻り値は 3 分類のいずれも `String`。エラーチャネルを使わないのは、
/// `Err` を返すと実行ループが「ツールの実行に失敗しました」で包み、
/// モデルが読むべき「なぜ配送されなかったか」が一段深い所へ埋まるため。
#[allow(clippy::too_many_arguments)]
/// 波のタスク 1 件の欠陥。**判定は `run_plan` と `dispatch_plan_wave` の
/// 2 経路がこの 1 実装を共有する**（Spec 43 凍結 3 — GUI が何でも配送できる
/// 形にしない）。文言は経路ごとに描く（ツール結果と IPC エラーで読み手が違う）。
pub(super) enum WaveTaskDefect {
    /// 宛先が進行役の接続先ではない。
    NotConnected,
    /// 同じ波に同じ宛先が 2 回ある。
    Duplicate,
}

/// 波へ足そうとしている宛先 1 件を検査する。判定順（接続 → 重複）も
/// 両経路で共有する — 順が割れると同じ入力に別の文言が返る。
pub(super) fn check_wave_target<'a>(
    target: &AgentId,
    accepted: impl Iterator<Item = &'a AgentId>,
    is_target: impl Fn(&AgentId) -> bool,
) -> Option<WaveTaskDefect> {
    if !is_target(target) {
        return Some(WaveTaskDefect::NotConnected);
    }
    let mut accepted = accepted;
    if accepted.any(|existing| existing == target) {
        return Some(WaveTaskDefect::Duplicate);
    }
    None
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run_plan(
    shared: &Arc<Shared>,
    from: &AgentId,
    handoffs: &HandoffTools,
    call: &crate::llm::ToolCall,
    hop: u8,
    wave: u32,
    review: bool,
    parent: &tokio_util::sync::CancellationToken,
    budget: Option<&Arc<BudgetPool>>,
    participants: Option<&Participants>,
    waiting: &[AgentId],
    drops_attachment: &[crate::attachment::AttachmentKind],
    auto_approve_plans: bool,
    // この因果の会話（Spec 75 凍結 1）。受け取った値を写すだけで上書きしない。
    session: &super::SessionRef,
    // 送り手のターンの控え（Spec 80 凍結 3）。波は `via = plan`、検証役は `verify`。編集窓を開けるときは
    // 控えを提案と一緒に持ち、承認で撒く波と束ねを提示したターンの根へ入れる（凍結 4）。
    lineage: &crate::causal::Lineage,
) -> String {
    // 断り書きは記録時の言語で書く（Spec 35 D6）。波の全タスクで同じ値なので
    // ループの外で 1 回だけ引く。
    let language = shared
        .world
        .read()
        .await
        .language()
        .unwrap_or(crate::world::Language::Ja);
    // 検証役（Spec 53 plan_verifier_contract 凍結 2）。ターンの中で撒く plan は
    // 村の既定を**撒く時点で**読む（削除済みの個体は `None` に読める）。
    let verifier = shared.world.read().await.default_verifier().cloned();

    // 1. 静的な不正を全件見る。1 件でも不正なら何も配送しない。文は村の言語（`reply_text`）。
    use super::reply_text::{PlanDefect, plan_defect};
    let Some(tasks) = call.args.get("tasks").and_then(serde_json::Value::as_array) else {
        return plan_defect(PlanDefect::MissingTasks, language);
    };
    if tasks.is_empty() {
        return plan_defect(PlanDefect::EmptyTasks, language);
    }

    let mut wave_tasks: Vec<(AgentId, String)> = Vec::with_capacity(tasks.len());
    for (index, task) in tasks.iter().enumerate() {
        let position = index + 1;
        let (Some(to), Some(message)) = (
            task.get("to").and_then(serde_json::Value::as_str),
            task.get("message").and_then(serde_json::Value::as_str),
        ) else {
            return plan_defect(PlanDefect::MissingFields { position }, language);
        };

        let target = AgentId::from(to);
        // 提示はターンの開始時、検証は今。この間に繋ぎ替えは起こりうる。
        // 判定は dispatch_plan_wave と 1 実装を共有する（Spec 43 凍結 3）。
        match check_wave_target(
            &target,
            wave_tasks.iter().map(|(existing, _)| existing),
            |t| handoffs.is_target(t),
        ) {
            Some(WaveTaskDefect::NotConnected) => {
                let roster = handoffs.roster();
                return plan_defect(
                    PlanDefect::NotConnected { position, to, roster: &roster },
                    language,
                );
            }
            Some(WaveTaskDefect::Duplicate) => {
                return plan_defect(PlanDefect::Duplicate { to }, language);
            }
            None => {}
        }
        // 依頼元のターンに添付が付いていたら、届かないことを各依頼の本文で断る（D6）。
        wave_tasks.push((
            target,
            note_dropped_attachment(message, drops_attachment, language),
        ));
    }

    // 編集窓（Spec 43 — 二相の提示側）。静的な検証を通した形だけを提案として
    // 記録する（形の誤りは今この場でモデルへ返すほうが 1 往復安い）。
    // hop の検査より**前**に置く — dispatch は新しい因果の根で next_hop=1 なので、
    // 提示の時点の hop は配送の可否を決めない。
    if review {
        let started_at_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
        let (plan_id, evicted) = {
            let mut waves = shared.plan_waves.write().await;
            let plan_id = waves.begin_pending_wave(from.clone(), wave, &wave_tasks, started_at_ms);
            (plan_id, waves.take_evicted_proposals())
        };
        shared
            .plan_waves
            .write()
            .await
            .set_source(plan_id, session.id().map(str::to_owned), &lineage.link);
        // 提示した会話を控える（Spec 75 凍結 6）。承認で配る波・束ね・破棄の行はこの会話へ書く —
        // 承認を押した時点で開いている会話ではない。参照なので、控えている間その会話は消せない。
        shared
            .plan_sessions_lock()
            .insert(plan_id, (session.clone(), Some(lineage.link.clone())));
        // 上限で押し出された提案の控えを外す（Spec 77 #14）。
        shared.release_evicted_proposals(evicted).await;
        note!(
            "plan pending: agent={from} plan_id={plan_id} wave={wave} tasks={} to=[{}] msg_chars={}",
            wave_tasks.len(),
            wave_tasks
                .iter()
                .map(|(target, _)| target.as_str())
                .collect::<Vec<_>>()
                .join(","),
            wave_tasks
                .iter()
                .map(|(_, message)| message.chars().count())
                .sum::<usize>(),
        );
        shared.emit(CoreEvent::PlanWaveProposed {
            plan_id,
            agent_id: from.clone(),
            wave,
            tasks: wave_tasks
                .iter()
                .map(|(to, message)| crate::plan::PlanTaskInput {
                    to: to.clone(),
                    message: message.clone(),
                })
                .collect(),
            started_at_ms,
            session_id: session.label().to_owned(),
            root_id: Some(lineage.link.root.clone()),
            turn_id: Some(lineage.link.turn.clone()),
        });
        // このターンでは結果を受け取らない（D3 — 嘘を書かない）。
        return super::reply_text::plan_proposed(language).to_owned();
    }

    // 2. 波全体で一様に決まる制約。1 回だけ確かめ、1 つの文字列で返す
    //    （タスク数ぶん同じ文字列を並べない）。判定式は ask_agent と同一。
    let next_hop = hop.saturating_add(1);
    if next_hop >= shared.config.max_hops {
        shared.emit(CoreEvent::HopLimitReached {
            agent_id: from.clone(),
            max_hops: shared.config.max_hops,
        });
        return super::reply_text::hop_limit_plan(language).to_owned();
    }

    // 観測用の波の開始行。宛先と依頼サイズを記録し、後から
    // 「この波は前の波の結果を読まずに書けたか」を追えるようにする
    // （Spec 04 Notes 2 の depends_on トリガー判定の材料）。
    note!(
        "plan wave: agent={from} wave={wave} tasks={} to=[{}] msg_chars={}",
        wave_tasks.len(),
        wave_tasks
            .iter()
            .map(|(target, _)| target.as_str())
            .collect::<Vec<_>>()
            .join(","),
        wave_tasks
            .iter()
            .map(|(_, message)| message.chars().count())
            .sum::<usize>(),
    );
    let dispatched_at = std::time::Instant::now();

    // 波の記録と告知（Spec 08）。配送ゼロの plan はここへ到達しない（上の
    // 早期 return）ので、記録と stderr の数え方は構造的に一致する。
    // 開始時刻だけが壁時計（epoch ms）、所要はすべて単調時計（Instant）。
    let started_at_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
    let announced: Vec<(AgentId, u32)> = wave_tasks
        .iter()
        .map(|(target, message)| (target.clone(), message.chars().count() as u32))
        .collect();
    let (plan_id, evicted) = {
        let mut waves = shared.plan_waves.write().await;
        let plan_id = waves.begin_wave(from.clone(), wave, &announced, started_at_ms);
        (plan_id, waves.take_evicted_proposals())
    };
    shared
        .plan_waves
        .write()
        .await
        .set_source(plan_id, session.id().map(str::to_owned), &lineage.link);
    // 上限で押し出された確認待ちの提案の控えを外す（Spec 77 #14）。
    shared.release_evicted_proposals(evicted).await;
    shared.emit(CoreEvent::PlanWaveStarted {
        plan_id,
        agent_id: from.clone(),
        wave,
        tasks: announced
            .iter()
            .map(|(to, msg_chars)| PlanTaskAnnounced {
                to: to.clone(),
                msg_chars: *msg_chars,
            })
            .collect(),
        started_at_ms,
        session_id: session.label().to_owned(),
        root_id: Some(lineage.link.root.clone()),
        turn_id: Some(lineage.link.turn.clone()),
    });

    // 3.-4. 配送 → 回収 → 束ね。**dispatch 経路（Spec 43）と 1 実装を共有**
    //    する（execute_wave）。表示名はこちらの経路では HandoffTools が持つ。
    let displays: std::collections::HashMap<AgentId, String> = wave_tasks
        .iter()
        .map(|(target, _)| {
            (
                target.clone(),
                handoffs
                    .display_of(target)
                    .unwrap_or_else(|| target.as_str())
                    .to_owned(),
            )
        })
        .collect();
    match execute_wave(
        shared,
        from,
        plan_id,
        wave,
        &wave_tasks,
        next_hop,
        parent,
        budget,
        participants,
        waiting,
        &displays,
        dispatched_at,
        auto_approve_plans,
        session,
        verifier,
        Some(lineage),
    )
    .await
    {
        Some(bundle) => bundle,
        // この文字列は進行役の周回に返るが、直後の周回境界で本人も止まるので
        // モデルは読まない。読まれる前提の文言にしない（人がログで読む行）。
        None => super::reply_text::plan_interrupted(language).to_owned(),
    }
}

/// 並列配送と回収（Spec 62 D6 で `execute_wave` から切り出した純粋な部分）。
///
/// **波の記録・イベント・検証役を持たない。** `plan` はその外側（[`execute_wave`]）で担い、
/// 判断役は持たない（`judge_contract` — 撒きで波ペインに波を出さない・`via` を化けさせない・
/// 村の既定の検証役を同期のツール呼び出しの裏で走らせない）。
///
/// `on_resolved(index, state, elapsed_ms)` は**解決した順に 1 回ずつ**、次の回収の前に
/// 待たれる。戻りは `(打ち切られたか, 入力順の答え)`。打ち切られたら残りの待ちを畳み、
/// 答えの無い宛先は `None` のまま返す（部分的な束ねを作るかは呼び手が決める）。
#[allow(
    clippy::too_many_arguments,
    reason = "deliver_and_wait と同じ因果の付随物を運ぶ（予算・打ち切り・参加者・待ちの連鎖）"
)]
pub(super) async fn fanout_and_wait<F, Fut>(
    shared: &Arc<Shared>,
    from: &Endpoint,
    tasks: &[(AgentId, String)],
    next_hop: u8,
    parent: &tokio_util::sync::CancellationToken,
    budget: Option<&Arc<BudgetPool>>,
    participants: Option<&Participants>,
    waiting: &[AgentId],
    // 図の由来（Spec 80）。宛先ごとの配送へ写す（子の id は宛先ごとに別）。
    origin: &crate::causal::Origin,
    auto_approve_plans: bool,
    // この因果の会話（Spec 75 凍結 1）。受け取った値を写すだけで上書きしない。
    session: &super::SessionRef,
    mut on_resolved: F,
) -> (bool, Vec<Option<String>>)
where
    F: FnMut(usize, PlanTaskState, u64) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    // 並列配送。JoinSet で各タスクを実行時へ載せる — ここが `ask_*` の
    // 直列委譲との唯一の構造的な差で、壁時計が人数倍にならない理由。
    // 並列なのは**配送**であって実行ではない。各エージェントの受信箱は
    // 1 本なので、ワーカーが別の仕事で塞がっていればその分だけ待つ。
    // タスクの所要はここで測る — deliver_and_wait に計時を入れない
    // （ask に plan の観測の関心を背負わせない）。
    let mut set = tokio::task::JoinSet::new();
    for (index, (target, message)) in tasks.iter().enumerate() {
        let shared = Arc::clone(shared);
        let from = from.clone();
        let target = target.clone();
        let message = message.clone();
        let parent = parent.clone();
        // 波の全タスクが**同一の**プールを指す（clone は Arc の複製であって
        // プールの複製ではない）。タスクごとに新しいプールを作ると天井が
        // 人数倍に化ける — delegation-fanout race（token_budget の pool）。
        let budget = budget.cloned();
        // 参加者の集合も波の全タスクが同一の Arc を指す。**答えを返した
        // タスクだけが自分を書き込む**ので、波の中で誰が答えたかがそのまま残る。
        let participants = participants.cloned();
        // 待ち手の連鎖も全タスクで同じ（追加は deliver_and_wait が行う）。
        let waiting = waiting.to_vec();
        // 会話も波の全タスクで同じ参照の複製（Spec 75 凍結 1）。
        let session = session.clone();
        let origin = origin.clone();
        set.spawn(async move {
            let task_started = std::time::Instant::now();
            let (answer, state) = deliver_and_wait(
                &shared,
                &from,
                &target,
                &message,
                next_hop,
                &parent,
                budget.as_ref(),
                participants.as_ref(),
                &waiting,
                &origin,
                auto_approve_plans,
                &session,
            )
            .await;
            (index, answer, state, task_started.elapsed().as_millis() as u64)
        });
    }

    // 進行役のターンが切られたら、波の待ちもここで畳む（Spec 10 — U2）。
    // 周回境界の検査だけでは、最悪 ask_timeout（村の設定・既定 600 秒）が割り込み不能の
    // まま残る。ワーカー側は封筒の子トークンが同じ cancel で連鎖して止まるので、
    // ここで待ち続けても新しい答えは（打ち切りの報告以外）もう来ない。
    let mut wave_interrupted = false;
    let mut answers: Vec<Option<String>> = vec![None; tasks.len()];
    loop {
        tokio::select! {
            biased;

            () = parent.cancelled() => {
                wave_interrupted = true;
                break;
            }
            joined = set.join_next() => {
                let Some(joined) = joined else { break };
                match joined {
                    Ok((index, answer, state, elapsed_ms)) => {
                        on_resolved(index, state, elapsed_ms).await;
                        answers[index] = Some(answer);
                    }
                    // タスク自体が落ちた（パニック）。1 件の異常で波ごと落とさない。
                    // 記録上は finish_wave が Running を NoAnswer に倒す。
                    Err(err) => tracing_note(&err),
                }
            }
        }
    }

    if wave_interrupted {
        // set の drop で残りの待ちを畳む。配送済みの封筒はそのまま — 受け手は
        // 子トークンで自分の周回境界（または着手時）に止まる。
        drop(set);
    }
    (wave_interrupted, answers)
}

/// 答えを入力順に束ねる（`plan` と判断役の撒きが共有する 1 実装）。
///
/// 見出しは `agent_id（表示名）` — 表示名だけにしないのは、表示名の一意性がどこも
/// 保証されていないから（同名が 2 体いるとどちらの答えか判別できなくなる）。
/// **配送できなかった宛先も落とさない** — `deliver_and_wait` が返した理由の本文
/// （予算切れ・待ちの輪の拒否）をその見出しの下に置く。答えが無い（タスクが落ちた）
/// 宛先は定型文。
pub(super) fn bundle_answers(
    tasks: &[(AgentId, String)],
    answers: Vec<Option<String>>,
    display_of: &std::collections::HashMap<AgentId, String>,
    // 見出しの枠と定型文は村の言語（`reply_text::bundle_section`）。
    language: Language,
) -> String {
    tasks
        .iter()
        .zip(answers)
        .map(|((target, _), answer)| {
            let display = display_of
                .get(target)
                .map(String::as_str)
                .unwrap_or_else(|| target.as_str());
            super::reply_text::bundle_section(target.as_str(), display, answer, language)
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// 波の実行の 1 実装（配送 → 回収 → 束ね。Spec 43 で二相化した際に
/// `run_plan` から切り出した — ターンの中（ツール結果）とターンの外
/// （dispatch）の 2 経路がここを共有する）。
///
/// 戻りは `Some(束ね)`、親トークンで打ち切られたら `None`
/// （波の記録はどちらでも閉じ済み）。
#[allow(clippy::too_many_arguments)]
async fn execute_wave(
    shared: &Arc<Shared>,
    from: &AgentId,
    plan_id: u64,
    wave: u32,
    wave_tasks: &[(AgentId, String)],
    next_hop: u8,
    parent: &tokio_util::sync::CancellationToken,
    budget: Option<&Arc<BudgetPool>>,
    participants: Option<&Participants>,
    waiting: &[AgentId],
    display_of: &std::collections::HashMap<AgentId, String>,
    dispatched_at: std::time::Instant,
    // 波の全タスクへ写す印（Spec 53 凍結 11 (a)）。ワーカー自身は委譲ターンなので
    // 窓を開けないが、その先で転送された個体の計画にまで効かせるために運ぶ。
    auto_approve_plans: bool,
    // この因果の会話（Spec 75 凍結 1）。受け取った値を写すだけで上書きしない。
    session: &super::SessionRef,
    // 束ねの検証役（Spec 53）。**解決は呼び手が行う**（凍結 2 — ここでは読まない）。
    verifier: Option<AgentId>,
    // 図の由来の手元（Spec 80）。波は `plan`・検証役は `verify`（どちらも波の番号つき）。
    // `None` は控えの無い承認（起こらない形）で、そのときワーカーは図の根になる。
    lineage: Option<&crate::causal::Lineage>,
) -> Option<String> {
    let origin_for = |via: crate::causal::TurnVia| {
        lineage.map_or(crate::causal::Origin::Root, |l| l.origin(via, Some(wave)))
    };
    // 並列配送と回収は `fanout_and_wait` の 1 実装（Spec 62 D6 — 判断役の撒きと共有する）。
    // **波の記録とイベントはこの側の仕事**なので、解決のたびに呼ばれる hook で刻む
    // （解決した順に記録と event を刻む。セルは波の完了を待たず個別に色が変わる —
    // 全滅まで灰色、にしない）。
    let from_endpoint = Endpoint::Agent { id: from.clone() };
    let (wave_interrupted, answers) = fanout_and_wait(
        shared,
        &from_endpoint,
        wave_tasks,
        next_hop,
        parent,
        budget,
        participants,
        waiting,
        &origin_for(crate::causal::TurnVia::Plan),
        auto_approve_plans,
        session,
        |index, state, elapsed_ms| {
            let shared = Arc::clone(shared);
            let to = wave_tasks[index].0.clone();
            async move {
                shared
                    .plan_waves
                    .write()
                    .await
                    .resolve_task(plan_id, &to, state, elapsed_ms);
                shared.emit(CoreEvent::PlanTaskResolved {
                    plan_id,
                    to,
                    state,
                    elapsed_ms,
                });
            }
        },
    )
    .await;

    if wave_interrupted {
        // 残りの待ちは fanout_and_wait が畳んだ。配送済みの封筒はそのまま — ワーカーは
        // 子トークンで自分の周回境界（または着手時）に止まる。答えは受け取らない
        // （部分的な束ねを作らない — 束ねると次のターンの進行役が「全員から
        // 答えが揃った」と誤読する）。

        // 未解決のタスクを interrupted で確定させ、波を閉じる。倒し先が
        // no_answer でないのは、答えなかったのではなく止めさせたから。
        // frontend は planWaveFinished で残った running を no_answer に倒すので、
        // その前に 1 件ずつ resolve を流して running を残さない。
        let folded_at = dispatched_at.elapsed().as_millis() as u64;
        for (index, (to, _)) in wave_tasks.iter().enumerate() {
            if answers[index].is_none() {
                shared
                    .plan_waves
                    .write()
                    .await
                    .resolve_task(plan_id, to, PlanTaskState::Interrupted, folded_at);
                shared.emit(CoreEvent::PlanTaskResolved {
                    plan_id,
                    to: to.clone(),
                    state: PlanTaskState::Interrupted,
                    elapsed_ms: folded_at,
                });
            }
        }
        // 束ねは作らなかったので 0 文字（「何も束ねていない」の正直な大きさ）。
        note!(
            "plan wave interrupted: agent={from} wave={wave} resolved={}/{}",
            answers.iter().filter(|a| a.is_some()).count(),
            wave_tasks.len(),
        );
        shared
            .plan_waves
            .write()
            .await
            .finish_wave(plan_id, 0, folded_at);
        shared.emit(CoreEvent::PlanWaveFinished {
            plan_id,
            bundle_chars: 0,
            elapsed_ms: folded_at,
        });

        // 打ち切りの報告は呼び出し側の仕事（ターンの中ならツール結果、
        // dispatch 経路なら何もしない — 記録はここまでで閉じている）。
        return None;
    }

    // 束ねる。見出しは `agent_id（表示名）` — 表示名だけにしないのは、
    // 表示名の一意性がどこも保証されていないから（同名が 2 体いると
    // どちらの答えか判別できなくなる）。順序は入力順に戻す。
    let language = shared.world.read().await.language().unwrap_or(Language::Ja);
    let bundle = bundle_answers(wave_tasks, answers, display_of, language);

    // 束ねの大きさを記録する（Spec 04 Notes 7 の「実測してから決める」の実測側）。
    // 束ねは進行役の履歴に積まれ、以後の波のたびに入力として運ばれる —
    // 波数 × N 体で膨らむ構造なので、上限や要約を入れるかの判断材料をここで取る。
    // 機構は入れない。測らずに入れると「効いているか分からない機構」が増えるだけ。
    let bundle_chars = bundle.chars().count() as u64;
    let elapsed_ms = dispatched_at.elapsed().as_millis() as u64;
    note!(
        "plan bundle: agent={from} wave={wave} tasks={} chars={bundle_chars} \
         elapsed_ms={elapsed_ms}",
        wave_tasks.len(),
    );

    // 波の完了（Spec 08）。Running のまま残ったタスク（JoinSet パニックの経路
    // のみ）は finish_wave が NoAnswer に倒す — 完了した波に永遠の「実行中」を
    // 残さない。
    shared
        .plan_waves
        .write()
        .await
        .finish_wave(plan_id, bundle_chars, elapsed_ms);
    shared.emit(CoreEvent::PlanWaveFinished {
        plan_id,
        bundle_chars,
        elapsed_ms,
    });

    // 束ねの検証（Spec 53 plan_verifier_contract）。**検証役が `None` なら何もしない**
    // （凍結 1 — 束ねも計器もバイト等価）。`plan bundle:` の字数は検証の前の束ね。
    let Some(verifier) = verifier else {
        return Some(bundle);
    };
    verify_bundle(
        shared,
        from,
        plan_id,
        wave_tasks,
        display_of,
        bundle,
        &verifier,
        next_hop,
        parent,
        budget,
        participants,
        waiting,
        auto_approve_plans,
        session,
        &origin_for(crate::causal::TurnVia::Verify),
    )
    .await
}

/// 検証役が指定されているのに検証しなかった理由（Spec 53 plan_verifier_contract 凍結 4）。
///
/// **閉じた 7 つ。** 契約の起票時は 6 つだったが、P2 で「答えを返さなかった」を足した —
/// 検証役が転送した（`HandedOff`）・答えずに終えた（`NoAnswer`）が 6 つのどれにも
/// 当たらなかった。**分からない結末を他の理由へ寄せない**（寄せると計器が嘘をつく）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum VerifySkip {
    /// 検証役が波の宛先に含まれる（自分の仕事を自分で採点しない）。
    Participant,
    /// 検証役が進行役自身。
    Coordinator,
    /// 停止中・受信箱飽和で届けられなかった。
    Stopped,
    /// 検証役がこの因果の中で答えを待っている（Spec 44 の輪）。
    Circular,
    /// 時間内に答えが返らなかった。
    TimedOut,
    /// トークン予算の上限に達していた。
    Budget,
    /// 答えを返さなかった（転送した・答えずに終えた）。
    NoAnswer,
    /// 検証役自身が `run` の承認待ちで止まった（Spec 72 D4）。
    ///
    /// `Interrupted` と同じ `Err(None)` にしない — あれは `execute_wave` が `None` を返す
    /// 枝で、束ねが丸ごと捨てられ「plan はユーザーの指示で打ち切られました」と嘘が書かれる。
    /// ワーカーが承認待ちで返っても束ねと検証は普通に走る（ここが見るのは検証役の結末だけ）。
    ApprovalPending,
}

impl VerifySkip {
    /// 計器（`plan verify: outcome=skipped:<語>`）の語。
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Participant => "participant",
            Self::Coordinator => "coordinator",
            Self::Stopped => "stopped",
            Self::Circular => "circular",
            Self::TimedOut => "timed_out",
            Self::Budget => "budget",
            Self::NoAnswer => "no_answer",
            Self::ApprovalPending => "approval_pending",
        }
    }

    /// 束ねの末尾に書く 1 行（記録時の言語 — Spec 35 D6）。
    pub(super) fn note(self, language: Language, verifier: &str) -> String {
        match language {
            Language::Ja => {
                let reason = match self {
                    Self::Participant => format!("検証役「{verifier}」が束ねに参加した"),
                    Self::Coordinator => "検証役が進行役自身だった".to_owned(),
                    Self::Stopped => format!("検証役「{verifier}」に届けられなかった（停止中）"),
                    Self::Circular => {
                        format!("検証役「{verifier}」がこの依頼の因果の中で答えを待っている")
                    }
                    Self::TimedOut => format!("検証役「{verifier}」の答えが時間内に返らなかった"),
                    Self::Budget => "トークン予算の上限に達した".to_owned(),
                    Self::NoAnswer => format!("検証役「{verifier}」が答えを返さなかった"),
                    Self::ApprovalPending => {
                        format!("検証役「{verifier}」が承認待ちのコマンドで止まった")
                    }
                };
                format!("（{reason}ため、検証していません）")
            }
            Language::En => {
                let reason = match self {
                    Self::Participant => format!("the verifier \"{verifier}\" took part in the bundle"),
                    Self::Coordinator => "the verifier is the coordinator itself".to_owned(),
                    Self::Stopped => format!("the verifier \"{verifier}\" could not be reached (stopped)"),
                    Self::Circular => format!(
                        "the verifier \"{verifier}\" is waiting for an answer within this request's causality"
                    ),
                    Self::TimedOut => format!("the verifier \"{verifier}\" did not answer in time"),
                    Self::Budget => "the token budget was exhausted".to_owned(),
                    Self::NoAnswer => format!("the verifier \"{verifier}\" returned no answer"),
                    Self::ApprovalPending => format!(
                        "the verifier \"{verifier}\" stopped at a command awaiting approval"
                    ),
                };
                format!("(Not verified: {reason}.)")
            }
        }
    }
}

/// 検証役の答えの結末を、検証の結果へ写す（純関数）。
///
/// `Ok(())` = 答えた / `Err(Some(理由))` = 検証しなかった / `Err(None)` = 打ち切り
/// （束ねを作らない既存の経路へ合流する — 凍結 4 の最後の文）。
pub(super) fn verification_of(state: PlanTaskState) -> Result<(), Option<VerifySkip>> {
    match state {
        PlanTaskState::Answered => Ok(()),
        // 輪は配送の前に自前で判定するので、ここへ来る Undeliverable は停止中・
        // 受信箱飽和（と、判定と配送の間に待ちが生まれた競合の残余）。
        PlanTaskState::Undeliverable => Err(Some(VerifySkip::Stopped)),
        PlanTaskState::TimedOut => Err(Some(VerifySkip::TimedOut)),
        PlanTaskState::BudgetExhausted => Err(Some(VerifySkip::Budget)),
        PlanTaskState::HandedOff | PlanTaskState::NoAnswer | PlanTaskState::Running => {
            Err(Some(VerifySkip::NoAnswer))
        }
        // 検証役自身が承認待ちで止まった（Spec 72 D4）。**`Interrupted` の `Err(None)` へ
        // 寄せない** — 束ねが丸ごと捨てられ「ユーザーの指示で打ち切り」と嘘が書かれる。
        PlanTaskState::ApprovalPending => Err(Some(VerifySkip::ApprovalPending)),
        PlanTaskState::Interrupted => Err(None),
    }
}

/// 検証役へ渡す本文（Spec 53 plan_verifier_contract 凍結 3）。
///
/// 区切りは既存の束ねと同じ `## agent_id（表示名）` の見出しで、`---` は使わない
/// （答えは Markdown で `---` が普通に現れる）。
fn verification_request(
    language: Language,
    coordinator: &AgentId,
    coordinator_name: &str,
    wave_tasks: &[(AgentId, String)],
    display_of: &std::collections::HashMap<AgentId, String>,
    bundle: &str,
) -> String {
    let requests = wave_tasks
        .iter()
        .map(|(target, message)| {
            let display = display_of
                .get(target)
                .map(String::as_str)
                .unwrap_or_else(|| target.as_str());
            match language {
                Language::Ja => format!("## {target}（{display}）\n{message}"),
                Language::En => format!("## {target} ({display})\n{message}"),
            }
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    match language {
        Language::Ja => format!(
            "【束ねの検証の依頼】\n\
             進行役 {coordinator}（{coordinator_name}）が plan で配った依頼と、返ってきた答えの束ねです\
             （この依頼はシステムが自動で送っています）。\n\
             次の 4 点だけを確かめてください: 空の答えはないか / 依頼の取り違えはないか / \
             答え同士の矛盾はないか / 欠けている論点はないか。\n\
             結論は「このまま使える」「この相手にだけ聞き直す（相手の名前）」「依頼元に確認する」の\
             どれか 1 つで返してください。\n\n\
             # 配った依頼\n\n{requests}\n\n# 束ね\n\n{bundle}"
        ),
        Language::En => format!(
            "[Bundle verification request]\n\
             These are the requests coordinator {coordinator} ({coordinator_name}) sent with plan and \
             the bundle of answers that came back (this request is sent automatically by the system).\n\
             Check only these 4 points: any empty answer / any misunderstood request / \
             any contradiction between answers / any missing point.\n\
             Reply with exactly one conclusion: \"usable as is\", \"ask only this agent again (name)\", \
             or \"confirm with the requester\".\n\n\
             # Requests sent\n\n{requests}\n\n# Bundle\n\n{bundle}"
        ),
    }
}

/// 束ねを検証役へ渡し、結論（または検証しなかった理由）を束ねの末尾に付ける
/// （Spec 53 plan_verifier_contract 凍結 3〜5）。
///
/// **送り手は進行役**（波のタスクと同じ）。待ちの連鎖も波のタスクと同じ規則で作る
/// ので、検証役が進行役へ ask し返すと Spec 44 で拒否される。本文には
/// 「システムが自動で送っている」と書く（検証役が「進行役に頼まれた」と誤読しない）。
///
/// 戻りは `Some(検証済みの束ね)`、打ち切られたら `None`（束ねを作らない経路へ合流）。
#[allow(clippy::too_many_arguments)]
async fn verify_bundle(
    shared: &Arc<Shared>,
    coordinator: &AgentId,
    plan_id: u64,
    wave_tasks: &[(AgentId, String)],
    display_of: &std::collections::HashMap<AgentId, String>,
    bundle: String,
    verifier: &AgentId,
    next_hop: u8,
    parent: &tokio_util::sync::CancellationToken,
    budget: Option<&Arc<BudgetPool>>,
    participants: Option<&Participants>,
    waiting: &[AgentId],
    auto_approve_plans: bool,
    // この因果の会話（Spec 75 凍結 1）。受け取った値を写すだけで上書きしない。
    session: &super::SessionRef,
    // 図の由来（Spec 80 — `via = verify`・波の番号つき）。
    verify_origin: &crate::causal::Origin,
) -> Option<String> {
    let started = std::time::Instant::now();
    let (language, coordinator_name, verifier_name) = {
        let world = shared.world.read().await;
        let name_of = |id: &AgentId| {
            world
                .agent(id)
                .map(|record| record.spec.name.clone())
                .unwrap_or_else(|_| id.to_string())
        };
        (
            world.language().unwrap_or(Language::Ja),
            name_of(coordinator),
            name_of(verifier),
        )
    };
    let from = Endpoint::Agent {
        id: coordinator.clone(),
    };

    // 配送の前に分かる理由（凍結 4 の順: 参加者 → 進行役 → 輪 → 停止中）。
    let precheck = if wave_tasks.iter().any(|(target, _)| target == verifier) {
        Some(VerifySkip::Participant)
    } else if verifier == coordinator {
        Some(VerifySkip::Coordinator)
    } else if chain_with(waiting, &from).contains(verifier) {
        Some(VerifySkip::Circular)
    } else if !shared.mailboxes.read().await.contains_key(verifier) {
        Some(VerifySkip::Stopped)
    } else {
        None
    };

    let outcome: Result<String, VerifySkip> = match precheck {
        Some(skip) => Err(skip),
        None => {
            let request = verification_request(
                language,
                coordinator,
                &coordinator_name,
                wave_tasks,
                display_of,
                &bundle,
            );
            let asked = deliver_and_wait(
                shared,
                &from,
                verifier,
                &request,
                next_hop,
                parent,
                budget,
                participants,
                waiting,
                verify_origin,
                auto_approve_plans,
                session,
            );
            // 進行役のターン（または承認後の波）が切られたら待ちを畳む — 波の待ちと同じ
            // （`deliver_and_wait` 自身は時間切れしか見ない）。
            let (answer, state) = tokio::select! {
                biased;
                () = parent.cancelled() => return None,
                done = asked => done,
            };
            match verification_of(state) {
                Ok(()) => Ok(answer),
                Err(Some(skip)) => Err(skip),
                Err(None) => return None,
            }
        }
    };

    let elapsed_ms = started.elapsed().as_millis() as u64;
    let (tail, label, chars) = match outcome {
        Ok(answer) => {
            let chars = answer.chars().count();
            let heading = match language {
                Language::Ja => format!("## 検証: {verifier}（{verifier_name}）"),
                Language::En => format!("## Verification: {verifier} ({verifier_name})"),
            };
            (format!("{heading}\n{answer}"), "ok".to_owned(), chars)
        }
        Err(skip) => (
            skip.note(language, &verifier_name),
            format!("skipped:{}", skip.label()),
            0,
        ),
    };
    note!(
        "plan verify: agent={coordinator} plan_id={plan_id} verifier={verifier} outcome={label} \
         chars={chars} elapsed_ms={elapsed_ms}"
    );
    Some(format!("{bundle}\n\n{tail}"))
}

/// 承認済みの波の実行者（Spec 43 D6 — **ターンの外の実行形の 2 つ目**。
/// 1 つ目は手動要約 = `failures.md` #50。3 つ目は凍結 8 を名指しで覆すこと）。
///
/// 配送 → 回収 → 束ねは `execute_wave` の 1 実装で、run_plan との違いは
/// 束ねの行き先だけ — ツール結果として返る席が無いので、`Endpoint::System` の
/// 配送として進行役の新しいターンを起こす（D6）。
///
/// **この関数自身は LLM を 1 回も呼ばない。** 消費が起きるのはワーカーの
/// ターンと進行役の束ねターンで、どちらも普通のターンとして `TurnSpend` で
/// 精算される — #50 の轍（ターンの外の LLM 呼び出しが計器に載らない）を、
/// ここは構造ごと持たない。
#[allow(clippy::too_many_arguments)]
pub(super) async fn run_dispatched_wave(
    shared: Arc<Shared>,
    coordinator: AgentId,
    plan_id: u64,
    wave: u32,
    tasks: Vec<(AgentId, String)>,
    displays: std::collections::HashMap<AgentId, String>,
    budget: Option<Arc<BudgetPool>>,
    cancel: tokio_util::sync::CancellationToken,
    // 計画の確認パネルで選ばれた検証役（Spec 53 凍結 2 — 村の既定は読まない）。
    verifier: Option<AgentId>,
    // 計画を提示した会話（Spec 75 凍結 6）。波・束ね・破棄の行はこの会話へ。
    session: super::SessionRef,
    // 計画を提示したターンの控え（Spec 80 凍結 4）。波・検証役・束ねは提示したターンの根へ入る —
    // 予算の根はここで新しく作られているが、図の上では元の依頼の続き。
    link: Option<crate::causal::TurnLink>,
) {
    let dispatched_at = std::time::Instant::now();
    let lineage = link.map(crate::causal::Lineage::detached);
    let bundle = execute_wave(
        &shared,
        &coordinator,
        plan_id,
        wave,
        &tasks,
        // 新しい因果の根からの配送（凍結 5 — run_plan の「進行役から 1 段」と
        // 同じ位置）。
        1,
        &cancel,
        budget.as_ref(),
        None,
        // 新しい因果の根 — 進行役は提案でターンを終えており待っていない（凍結 2）。
        &[],
        &displays,
        dispatched_at,
        // 承認後の波は新しい根 — 印は立てない（Spec 53 凍結 11 (a)）。
        false,
        &session,
        verifier,
        lineage.as_ref(),
    )
    .await;

    // 実行者の登録簿から降りる（interrupt の対象はここまで）。
    shared.wave_runs.lock().await.remove(&plan_id);

    // 打ち切りなら束ねは無い（波の記録は execute_wave が閉じ済み）。
    let Some(bundle) = bundle else { return };

    let language = shared
        .world
        .read()
        .await
        .language()
        .unwrap_or(crate::world::Language::Ja);
    let body = match language {
        crate::world::Language::Ja => format!(
            "plan（波 {wave}）の束ねが届きました。各担当の答えを読んで、報告をまとめてください。\n\n{bundle}"
        ),
        crate::world::Language::En => format!(
            "The bundled results of plan (wave {wave}) have arrived. Read each assignee's answer and compose your report.\n\n{bundle}"
        ),
    };
    let message = AgentMessage::new(
        Endpoint::System,
        Endpoint::Agent {
            id: coordinator.clone(),
        },
        body,
        0,
    );
    // 束ねの配送は新しい根（Spec 43 凍結 5）— 計画の確認を開けない印は立てない
    // （Spec 53 凍結 11 (a)。人が承認した波の続きで、次の計画は人がまた見る）。
    match super::deliver(
        &shared,
        &coordinator,
        message.clone(),
        budget,
        None,
        Vec::new(),
        false,
        session.clone(),
        // 束ねは提示したターンの子（Spec 80 凍結 3 — `via = bundle`）。
        lineage.as_ref().map_or(crate::causal::Origin::Root, |l| {
            l.origin(crate::causal::TurnVia::Bundle, None)
        }),
    )
    .await
    {
        Ok(()) => {
            shared.record(message, &session).await;
        }
        Err(err) => {
            // 凍結 9 — 黙って捨てない。届け先の居ない束ねは破棄し、事実を
            // ログと会話の両方へ残す（#44 の規律。答えだけ揃って要約されない
            // 波を沈黙のまま作らない）。
            let reason = match err {
                crate::error::CoreError::NotRunning { .. } => "agent_stopped",
                _ => "mailbox_full",
            };
            note!(
                "plan bundle discarded: reason={reason} plan_id={plan_id} agent={coordinator} chars={}",
                bundle.chars().count(),
            );
            let notice = match language {
                crate::world::Language::Ja => format!(
                    "計画（波 {wave}）の束ねは、進行役へ配送できなかったため破棄されました。"
                ),
                crate::world::Language::En => format!(
                    "The bundle of plan (wave {wave}) was discarded because it could not be delivered to the coordinator."
                ),
            };
            shared
                .record(AgentMessage::new(Endpoint::System, Endpoint::User, notice, 0), &session)
                .await;
        }
    }
}

/// `JoinSet` のタスク異常を握り潰さずに記録する。
///
/// このクレートはログ基盤を持たない（GUI 層に一切依存しない制約）ので、
/// 標準エラーへ 1 行出すに留める。**黙って捨てない**ことだけが目的。
fn tracing_note(err: &tokio::task::JoinError) {
    note!("plan のタスクが異常終了しました: {err}");
}


/// 1 回の応答の行き先。
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Outcome {
    /// 会話終了。ユーザーへ返す。
    Finish {
        /// 本文。
        content: String,
    },
    /// 転送して会話を続ける。
    ///
    /// 宛先は複数持てる（fan-out）。かつて単一宛先の型だったときは、
    /// モデルが並列ツール呼び出しで複数へ渡そうとしても 2 本目以降が
    /// 黙って捨てられ、「みんなに挨拶して」が原理的に成立しなかった。
    Handoff {
        /// 宛先と、それぞれへ伝える内容。空にはならない（`decide` が保証）。
        deliveries: Vec<(AgentId, String)>,
    },
}

impl Outcome {
    /// このターンで実際に発した言葉。履歴へ積むのはこちら。
    ///
    /// 複数宛先のときは宛先を添えて結合する。履歴を読むのは本人（モデル）なので、
    /// 「誰に何を言ったか」が残らないと、次のターンで自分の発言を再構成できない。
    pub(super) fn spoken(&self) -> String {
        match self {
            Self::Finish { content } => content.clone(),
            Self::Handoff { deliveries } => match deliveries.as_slice() {
                [(_, message)] => message.clone(),
                many => many
                    .iter()
                    .map(|(to, message)| format!("[→ {to}] {message}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            },
        }
    }
}

/// 関数名の長さの上限（OpenAI 互換の口の制約。ほかのワイヤもこれより長い名前を受けない）。
pub(super) const MAX_TOOL_NAME: usize = 64;

/// 接続先のツール名を決める（転送・委譲・判断役で 1 実装）。
///
/// 自然な名前（`{prefix}{target}`）が 64 文字以内で空いていればそれ、そうでなければ退避名
/// `fallback`。**退避名も既に決めた名前と照合し、空くまで `_2`, `_3`, … を足す**（Spec 77 #16 —
/// 照合しないと、接続先 `[agent_2, agent_3, 53 文字以上の ID]` の 3 つ目の退避名
/// `transfer_to_agent_2` が 1 つ目と重なり、先頭一致の逆引きで長い ID の相手への呼び出しが
/// `agent_2` へ配送される）。`taken` は既に決めた名前を答える。
pub(super) fn unique_tool_name(
    prefix: &str,
    target: &str,
    fallback: &str,
    taken: impl Fn(&str) -> bool,
) -> String {
    let natural = format!("{prefix}{target}");
    if natural.len() <= MAX_TOOL_NAME && !taken(&natural) {
        return natural;
    }
    if !taken(fallback) {
        return fallback.to_owned();
    }
    // 退避名は短い（接頭辞 + 連番）ので、接尾辞を足しても 64 文字を超えない。
    (2usize..)
        .map(|n| format!("{fallback}_{n}"))
        .find(|candidate| !taken(candidate))
        .expect("接尾辞は尽きない")
}

/// 転送先ごとのツール定義と、その逆引き。
pub(super) struct HandoffTools {
    /// `(ツール名, 転送先, 表示名)`。名前からの逆引きと、説明文の生成に使う。
    /// **サーヴァントだけ**（Spec 62 — 判断役は `ask_*` / `transfer_to_*` / `plan` の宛先に入れない）。
    entries: Vec<(String, AgentId, String)>,
    /// 判断役のツール（Spec 62）。**`is_empty` / `offers_plan` / 名簿は数えない** — 判断役は
    /// 会話の相手ではない。ここに載るのは有効な判断役だけ（`judging::judge_entries`）。
    judges: Vec<super::judging::JudgeEntry>,
    /// **そのターンを走らせている個体**の `AgentSpec::allow_plan`（Spec 81）。接続先の設定ではない。
    /// 読むのは [`Self::offers_plan`] の 1 式だけ。
    allow_plan: bool,
}

impl HandoffTools {
    /// 接続先からツール名を導く。
    ///
    /// 名前は OpenAI Agents SDK の慣習に倣って `transfer_to_<agent>`。
    /// 関数名の長さ制限（64 文字）を超える場合と、切り詰めで衝突する場合は
    /// 連番へ退避する。名前が壊れるとモデルが呼べなくなるため、
    /// 「たぶん大丈夫」で通さない。
    ///
    /// **ツール名は ID、説明は表示名**という組み合わせを採る。関数名に使えるのは
    /// `[a-zA-Z0-9_-]` だけで、日本語の表示名は潰れて識別できなくなる。一方で
    /// 会話は表示名で流れるので、説明に名前が無いとモデルは
    /// 「ザリ・ロブステル」と `agent_2` を結び付けられない。実際にそうなっており、
    /// 宛先の取り違えと「自分で全員のセリフを書く」の原因になっていた。
    ///
    /// **`allow_plan` は必須の引数**（Spec 81）。既定値つきの builder にすると、渡し忘れた
    /// 呼び出し元は黙って「`plan` を出す」側へ戻る。渡すのは呼ぶ側の個体の設定。
    pub(super) fn build(targets: &[(AgentId, String)], allow_plan: bool) -> Self {
        const PREFIX: &str = "transfer_to_";

        let mut entries: Vec<(String, AgentId, String)> = Vec::with_capacity(targets.len());
        for (index, (target, display)) in targets.iter().enumerate() {
            let name = unique_tool_name(PREFIX, target.as_str(), &format!("{PREFIX}agent_{index}"), |n| {
                entries.iter().any(|(existing, _, _)| existing == n)
            });
            entries.push((name, target.clone(), display.clone()));
        }
        Self { entries, judges: Vec::new(), allow_plan }
    }

    /// 判断役のツールを添える（Spec 62）。
    pub(super) fn with_judges(mut self, judges: Vec<super::judging::JudgeEntry>) -> Self {
        self.judges = judges;
        self
    }

    /// 判断役のツール定義。
    pub(super) fn judge_specs(&self, language: Language) -> Vec<ToolSpec> {
        self.judges.iter().map(|j| j.spec(language)).collect()
    }

    /// 判断役のツール名から判断役を逆引きする。
    pub(super) fn resolve_judge(&self, name: &str) -> Option<&super::judging::JudgeEntry> {
        self.judges.iter().find(|j| j.tool == name)
    }

    /// 転送先が 1 つも無いか。
    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// この場に居る相手の一覧（表示名）。手順の説明で名簿として出す。
    fn roster(&self) -> Vec<&str> {
        self.entries
            .iter()
            .map(|(_, _, display)| display.as_str())
            .collect()
    }

    /// 委譲ツールの名前。転送ツールの `transfer_to_` を `ask_` に replace した形。
    fn ask_name(transfer_name: &str) -> String {
        transfer_name.replacen("transfer_to_", "ask_", 1)
    }

    /// 委譲（`ask_*`）のツール定義。
    ///
    /// 転送との違いは**答えの行き先**だけ。転送は制御ごと渡してユーザーへ返るが、
    /// 委譲は答えが自分に戻ってきて、自分の話を続けられる。
    pub(super) fn ask_specs(&self, language: Language) -> Vec<ToolSpec> {
        self.entries
            .iter()
            .map(|(name, _, display)| ToolSpec {
                name: Self::ask_name(name),
                description: match language {
                    Language::Ja => format!(
                        "**{display}** に質問し、**その答えを受け取る**。\
                         答えは自分に戻ってくるので、それを踏まえて話を続けられる。\
                         相手に話を引き継いで自分は退く場合は、これではなく \
                         `transfer_to_*` を使うこと。"
                    ),
                    Language::En => format!(
                        "Ask **{display}** a question and **receive their answer**. \
                         The answer comes back to you, so you can continue with it. \
                         To hand the conversation over and step aside, use \
                         `transfer_to_*` instead."
                    ),
                },
                parameters: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "message": {
                            "type": "string",
                            "description": language.pick("相手に尋ねる内容", "What to ask them")
                        }
                    },
                    "required": ["message"],
                    "additionalProperties": false
                }),
            })
            .collect()
    }

    /// 委譲ツール名から相手を逆引きする。
    pub(super) fn resolve_ask(&self, name: &str) -> Option<&AgentId> {
        self.entries
            .iter()
            .find(|(tool, _, _)| Self::ask_name(tool) == name)
            .map(|(_, target, _)| target)
    }

    /// wire へ載せるツール定義。
    pub(super) fn specs(&self, language: Language) -> Vec<ToolSpec> {
        self.entries
            .iter()
            .map(|(name, _, display)| ToolSpec {
                name: name.clone(),
                description: match language {
                    Language::Ja => format!(
                        "**{display}** へメッセージを渡して、会話を続ける。\
                         相手は自分で考えて返事をするので、返事を代筆しないこと。\
                         自分の応答で用が足りるなら、このツールを呼ばずに本文だけを返すこと。"
                    ),
                    Language::En => format!(
                        "Pass the conversation to **{display}** with a message. \
                         They think and reply for themselves — never write their \
                         reply for them. If your own response is enough, return \
                         plain text without calling this tool."
                    ),
                },
                parameters: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "message": {
                            "type": "string",
                            "description": language.pick("相手に伝える内容", "What to tell them")
                        }
                    },
                    "required": ["message"],
                    "additionalProperties": false
                }),
            })
            .collect()
    }

    /// 手順の説明。
    ///
    /// OpenAI Agents SDK が `RECOMMENDED_PROMPT_PREFIX` で同種の説明を
    /// プロンプトへ足すのと同じ意図。ツールを渡すだけでは、
    /// 「呼ばない」という選択が終了を意味することがモデルに伝わらない。
    pub(super) fn protocol_note(
        &self,
        tools_available: bool,
        offer_transfer: bool,
        awaiting_reply: bool,
        language: Language,
    ) -> String {
        // **答えがどこへ返るか。** 委譲（`ask` / `plan`）で来たターンは依頼主へ
        // 戻り、それ以外は利用者へ流れる（`Outcome::Finish` の `destination` が
        // `reply_to` の有無で決まるのと**同じ 1 つの事実**）。
        //
        // 分けるのは、**起きないことを起きると書かない**ため。委譲で呼ばれた
        // ターンに「結果が人間へ返ります」と書くと、この村で実際に起きた
        // 取り違え（答えの行き先）を手順の文の側から助長する。
        //
        // **文言は保証ではない**（#84）。取り違えを構造で塞ぐのは
        // `offer_transfer` の側で、ここは嘘を書かないためだけに分けている。
        //
        // **`tools_available == false` の枝ではこれを使わない。** あちらは
        // ツール非対応モデルの旧経路で、委譲で呼ばれても終了マーカーが無ければ
        // 最初の相手へ渡る — **挙動が違うので同じ文は当てられない**
        // （当てると「頼んだ相手へ戻ります」が新しい嘘になる）。
        let ending = match (awaiting_reply, language) {
            (true, Language::Ja) => {
                "その時点であなたの仕事は終わり、**あなたに頼んだ相手へ答えが戻ります**。"
            }
            (false, Language::Ja) => "その時点で会話は終わり、結果が人間へ返ります。",
            (true, Language::En) => {
                "At that point your job is done and **your answer goes back to whoever asked you**."
            }
            (false, Language::En) => {
                "At that point the conversation ends and the result goes to the human."
            }
        };
        if tools_available {
            // **提示していない道具を手順で名指ししない。** 転送を落とした個体に
            // 「`transfer_to_*` を呼んでください」と書くと、存在しないツールを
            // 探させることになる（提示集合と手順が食い違う）。
            let delegation = match (offer_transfer, language) {
                (true, Language::Ja) => {
                    "他のエージェントの助けが要るときだけ `transfer_to_*` ツールを呼んでください。\
                     **複数の相手へ渡すときは、それぞれの `transfer_to_*` を同じ応答の中で同時に呼んでください**。\
                     全員へ並行して届きます。\n\
                     相手の答えを受け取って自分の話を続けたいときは、`transfer_to_*` ではなく \
                     `ask_*` を使ってください — **答えが自分に戻ります**。"
                }
                (false, Language::Ja) => {
                    "他のエージェントの助けが要るときは `ask_*` ツールを呼んでください。\
                     **答えは自分に戻ってくる**ので、それを踏まえて自分の言葉でまとめてください。\
                     **複数の相手へ同時に訊くときは、それぞれの `ask_*` を同じ応答の中で呼んでください**。\n\
                     **あなたは会話を他のエージェントへ引き渡せません。**\
                     最後にまとめて答えるのはあなたです。"
                }
                (true, Language::En) => {
                    "Call a `transfer_to_*` tool only when you need another agent's help. \
                     **To hand off to several agents, call each `transfer_to_*` in the \
                     same response** — they all receive it in parallel.\n\
                     If you want their answer back so you can continue yourself, use \
                     `ask_*` instead of `transfer_to_*` — **the answer returns to you**."
                }
                (false, Language::En) => {
                    "When you need another agent's help, call an `ask_*` tool. \
                     **The answer comes back to you**; weave it into your own words. \
                     **To ask several agents at once, call each `ask_*` in the same \
                     response.**\n\
                     **You cannot hand the conversation over to another agent.** \
                     The final answer is yours to give."
                }
            };
            let peers = self
                .roster()
                .iter()
                .map(|name| format!("- {name}"))
                .collect::<Vec<_>>()
                .join("\n");
            match language {
                Language::Ja => format!(
                    "## この場に居る相手\n\
                     {peers}\n\
                     いずれも**自分で考えて発言する別のエージェント**です。あなたが\
                     彼らの発言を書くことはありません。\n\n\
                     ## 会話の進め方\n\
                     まず、届いた発話の送り手を見てください。**あなたに話しかけてきた相手へ、\
                     あなた自身の言葉で答えるのが基本です。**\n\
                     {delegation}\n\
                     自分の応答で用が足りる場合、または相手の発言に返すべきことが残っていない場合は、\
                     **ツールを呼ばずに本文だけを返してください**。{ending}\
                     同じ内容を繰り返すくらいなら、会話を終えてください。\n\
                     委譲が失敗したときは、その**理由**（相手が停止中・時間切れ など）が\
                     結果の文字列で返ります。事前の点呼は不要です。"
                ),
                Language::En => format!(
                    "## Who is here\n\
                     {peers}\n\
                     Each of them is **a separate agent who thinks and speaks for \
                     themselves**. You never write their lines.\n\n\
                     ## How the conversation works\n\
                     First, look at who sent the incoming message. **Answering the one \
                     who spoke to you, in your own words, is the default.**\n\
                     {delegation}\n\
                     If your own response is enough, or there is nothing left to answer, \
                     **return plain text without calling any tool**. {ending} \
                     Rather than repeat yourself, end the conversation.\n\
                     When a delegation fails, the **reason** (the agent is stopped, it \
                     timed out, and so on) comes back in the result string. No roll \
                     call is needed beforehand."
                ),
            }
        } else {
            match language {
                Language::Ja => format!(
                    "## 会話の進め方\n\
                     応答は次のエージェントへ渡されます。会話を終えてよいと判断したら、\
                     本文の末尾に {TERMINATION_MARKER} と書いてください。その時点で会話は終わり、\
                     結果が人間へ返ります。同じ内容を繰り返すくらいなら、会話を終えてください。"
                ),
                Language::En => format!(
                    "## How the conversation works\n\
                     Your response is passed to the next agent. When you judge the \
                     conversation can end, write {TERMINATION_MARKER} at the end of \
                     your message. At that point the conversation ends and the result \
                     goes to the human. Rather than repeat yourself, end the \
                     conversation."
                ),
            }
        }
    }

    /// 並列委譲ツールの名前（Spec 04）。
    pub(super) const PLAN: &'static str = "plan";

    /// `plan` を提示するか。
    ///
    /// **個体が手分けを切っておらず、接続先のサーヴァントが 2 体以上のときだけ。**
    /// 「進行役フラグ」は足していない — 既定ではトポロジーがそのまま「進行役かどうか」を
    /// 決める。足したのは**使わせない側**の設定 1 つ（`AgentSpec::allow_plan`・Spec 81）。
    /// 1 体しか繋がっていないエージェントには `ask_*` で足りるので、使えない選択肢の
    /// スキーマを毎ターンの固定費として払わせない。
    ///
    /// **提示・判定・実行の 3 箇所がこの 1 式を読む**（`present_tools` → `plan_specs` /
    /// `CallRunner::is_runnable` / `CallRunner::on_call`）。式を呼び出し側へ写さない —
    /// 1 箇所だけ古い式が残ると「出していないのに実行できる」か「出したのに何も起きない」に
    /// なる（`failures.md` #95 / #96）。
    pub(super) fn offers_plan(&self) -> bool {
        self.allow_plan && self.entries.len() >= 2
    }

    /// 並列委譲（`plan`）のツール定義。
    ///
    /// `ask_*` との違いは**並列性と合流**だけ。`ask_*` は 1 体ずつ待つので
    /// 壁時計が人数倍になり、`transfer_to_*` の fan-out は並列だが答えが
    /// ユーザーへ散って戻ってこない。その中間が無かった。
    ///
    /// **宛先は `enum` で閉じる。** 自由文字列にすると、`build()` が
    /// 「ツール名は ID、説明は表示名」で解いた問題を作り直すことになる。
    /// 表示名の一意性はどこも保証していない（`World::register_agent` が
    /// 拒否するのは ID の重複だけ）ので、名前で指させると同名の 2 体を
    /// 区別できない。
    pub(super) fn plan_specs(&self, language: Language) -> Vec<ToolSpec> {
        if !self.offers_plan() {
            return Vec::new();
        }

        let ids: Vec<&str> = self
            .entries
            .iter()
            .map(|(_, target, _)| target.as_str())
            .collect();
        // ID と表示名の対応表。会話は表示名で流れるので、これが無いと
        // モデルは「ザリ・ロブステル」と `agent_2` を結び付けられない。
        let roster = self
            .entries
            .iter()
            .map(|(_, target, display)| format!("{target} = {display}"))
            .collect::<Vec<_>>()
            .join(" / ");

        vec![ToolSpec {
            name: Self::PLAN.to_owned(),
            description: match language {
                Language::Ja => format!(
                    "複数の相手へ**並列に**頼んで、全員の答えを束ねて受け取る。\
                     相手ごとに依頼内容を変えられる。\
                     1 体ずつ順に尋ねる `ask_*` と違い、全員が同時に動くので速い。\
                     独立した調べもの・作業を配るときはこれを使うこと。\
                     次の波を出す前に、前の束ねは**自分の言葉で要約**してから頼むこと\
                     （束ね全文を引きずると入力が波のたびに膨らむ）。\
                     「会話を渡した」と返ったタスクは**リトライしないこと** — \
                     仕事は別の経路で続いており、頼み直すと同じ仕事が二重に走る。\
                     依頼先: {roster}"
                ),
                Language::En => format!(
                    "Ask several agents **in parallel** and receive all their answers \
                     bundled together. Each agent can get a different request. Unlike \
                     `ask_*`, which waits for one agent at a time, everyone works at \
                     once, so it is fast. Use this to spread independent research or \
                     tasks. Before sending the next wave, **summarize the previous \
                     bundle in your own words** (dragging the full bundle along makes \
                     the input grow with every wave). If a task returns \"the \
                     conversation was handed over\", **do not retry it** — the work \
                     continues on another path, and asking again runs the same job \
                     twice. Recipients: {roster}"
                ),
            },
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "tasks": {
                        "type": "array",
                        "description": language.pick(
                            "同時に頼む依頼の一覧。同じ相手を 2 回入れないこと",
                            "Requests to send at the same time. Never list the same agent twice"),
                        "items": {
                            "type": "object",
                            "properties": {
                                "to": {
                                    "type": "string",
                                    "enum": ids,
                                    "description": match language {
                                        Language::Ja => format!("依頼先。{roster}"),
                                        Language::En => format!("Recipient. {roster}"),
                                    },
                                },
                                "message": {
                                    "type": "string",
                                    "description": language.pick(
                                        "その相手への依頼内容",
                                        "The request for that agent")
                                }
                            },
                            "required": ["to", "message"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["tasks"],
                "additionalProperties": false
            }),
        }]
    }

    /// この波の宛先として妥当か（実行時のトポロジーで見る）。
    ///
    /// 提示はターンの開始時、検証は実行時。`set_connections` は稼働中に
    /// 呼べるので、この 2 点の間に繋ぎ替えが起こりうる。
    fn is_target(&self, id: &AgentId) -> bool {
        self.entries.iter().any(|(_, target, _)| target == id)
    }

    /// 宛先の表示名。束ねの見出しに使う。
    fn display_of(&self, id: &AgentId) -> Option<&str> {
        self.entries
            .iter()
            .find(|(_, target, _)| target == id)
            .map(|(_, _, display)| display.as_str())
    }

    /// 名前からツールを逆引きする。
    fn resolve(&self, name: &str) -> Option<&AgentId> {
        self.entries
            .iter()
            .find(|(tool, _, _)| tool == name)
            .map(|(_, target, _)| target)
    }

    /// 最初の転送先。ツールを使えない経路の退避先。
    fn first(&self) -> Option<&AgentId> {
        self.entries.first().map(|(_, target, _)| target)
    }

    /// 応答から行き先を決める。
    ///
    /// 規則は OpenAI Agents SDK と同じ:
    /// **ツール呼び出しの無いテキスト出力が最終出力**。
    ///
    /// 転送要求は**全部**拾う（fan-out）。Claude / Gemini は 1 応答で複数の
    /// tool call を普通に返すので、最初の 1 本で打ち切ると残りが黙って消える。
    /// 同じ宛先への重複は先勝ちで 1 通に畳む——モデルは同じツールを
    /// 同じ引数で 2 回呼ぶことがあり、素通しにすると受け手の履歴が汚れる。
    /// `tools_available` は**そもそもツールを使える個体か**、
    /// `offer_transfer` は**転送を提示しているか**。**2 つは別の概念**で、
    /// 1 つの引数に畳んではいけない。
    ///
    /// 畳むと、転送を切った**ツール対応の個体**が下の旧経路
    /// （ツール非対応モデル向けの、終了マーカーが無ければ最初の相手へ渡す形）へ
    /// 落ちる。実機では `ask_*` を呼んだ周の空の本文が最初の接続先へ配送され、
    /// **依頼した相手ではない個体が空の依頼を受け取った**（2026-08-11）。
    pub(super) fn decide(&self, response: &ChatResponse, tools_available: bool, offer_transfer: bool) -> Outcome {
        let text = response.text.clone().unwrap_or_default();

        if tools_available {
            // 転送を出していない個体は**転送で抜けない**。委譲（`ask_*`）と
            // `plan` はツール実行の側で回るので、ここは常に終了でよい。
            if !offer_transfer {
                return Outcome::Finish { content: text };
            }
            let mut deliveries: Vec<(AgentId, String)> = Vec::new();
            for call in &response.tool_calls {
                let Some(target) = self.resolve(&call.name) else {
                    continue;
                };
                if deliveries.iter().any(|(to, _)| to == target) {
                    continue;
                }
                // 引数が欠けていても転送自体は成立させる。本文を代わりに渡す。
                let message = call
                    .args
                    .get("message")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned)
                    .unwrap_or_else(|| text.clone());
                deliveries.push((target.clone(), message));
            }
            if !deliveries.is_empty() {
                return Outcome::Handoff { deliveries };
            }
            return Outcome::Finish { content: text };
        }

        // ツールを使えない経路: 終了マーカーが無ければ最初の相手へ渡す。
        // 宛先を選ぶ手段が本文しか無いこの経路では、fan-out は表現できない。
        match (self.first(), text.contains(TERMINATION_MARKER)) {
            (Some(target), false) => Outcome::Handoff {
                deliveries: vec![(target.clone(), text)],
            },
            _ => Outcome::Finish {
                content: text.replace(TERMINATION_MARKER, "").trim_end().to_owned(),
            },
        }
    }
}

#[cfg(test)]
mod waiting_chain_tests {
    use super::*;

    fn agent(id: &str) -> AgentId {
        AgentId::from(id)
    }

    fn two_peers() -> Vec<(AgentId, String)> {
        vec![(agent("agent_2"), "ジェミー".to_owned()), (agent("agent_3"), "ルナ".to_owned())]
    }

    /// 手分けを切ると `plan` の定義が出ない（Spec 81）。接続 2 体・許可ありが正の対照。
    #[test]
    fn plan_is_offered_only_when_allowed_and_two_peers_are_connected() {
        let peers = two_peers();
        assert!(HandoffTools::build(&peers, true).offers_plan());
        assert_eq!(HandoffTools::build(&peers, true).plan_specs(Language::Ja).len(), 1);

        let off = HandoffTools::build(&peers, false);
        assert!(!off.offers_plan());
        assert!(off.plan_specs(Language::Ja).is_empty());
        assert_eq!(off.ask_specs(Language::Ja).len(), 2, "委譲は残る");
        assert_eq!(off.specs(Language::Ja).len(), 2, "転送の定義は別の設定が決める");

        assert!(!HandoffTools::build(&peers[..1], true).offers_plan(), "1 体では出ない");
    }

    /// 手分けを切った個体に残る文は、`plan` を名指しせず、`plan` でしかできないことも指示しない
    /// （Spec 81 D4）。
    ///
    /// **組み立てた結果を読む。** 字面の grep では、`format!` で差し込まれる文を見落とす。
    /// 見るのは手順の文の全 8 通り（ツールあり × 転送の有無 × 委譲で呼ばれたか × 言語）と、
    /// `ask_*` / `transfer_to_*` の説明文。語は「`plan` のツール名」「束ね」「並列」と英語の
    /// 対応語 — どれも今は `plan` の説明文にしか無い。ここが赤くなったら、足した文が
    /// `plan` を前提にしていないかを読み、前提にしているなら `offers_plan()` で出し分ける。
    #[test]
    fn the_remaining_text_never_points_at_plan() {
        let tools = HandoffTools::build(&two_peers(), false);
        for language in [Language::Ja, Language::En] {
            let mut texts = Vec::new();
            for offer_transfer in [true, false] {
                for awaiting_reply in [true, false] {
                    texts.push(tools.protocol_note(true, offer_transfer, awaiting_reply, language));
                }
            }
            texts.extend(tools.ask_specs(language).into_iter().map(|s| s.description));
            texts.extend(tools.specs(language).into_iter().map(|s| s.description));
            for text in texts {
                let lower = text.to_lowercase();
                for word in ["plan", "bundle", "in parallel", "束ね", "並列", "手分け"] {
                    // 転送の fan-out の説明「they all receive it in parallel」「並行して届きます」は
                    // `transfer_to_*` の話で、`plan` の話ではない。転送を出す枝の英語だけに在る。
                    if word == "in parallel" && lower.contains("call each `transfer_to_*`") {
                        continue;
                    }
                    assert!(!lower.contains(word), "{language:?}: 「{word}」が残っている:\n{text}");
                }
            }
        }
    }

    /// 退避名も既存の名前と照合する（Spec 77 #16）。3 つ目の長い ID の退避名 `transfer_to_agent_2` は
    /// 1 つ目の自然な名前と同じになり、先頭一致の逆引きで長い ID の相手を呼ぶつもりの呼び出しが
    /// `agent_2` へ配送されていた。
    #[test]
    fn a_fallback_name_never_takes_an_existing_name() {
        let long = "x".repeat(60);
        let tools = HandoffTools::build(
            &[
                (agent("agent_2"), "ジェミー".to_owned()),
                (agent("agent_3"), "ルナ".to_owned()),
                (agent(&long), "長い名前".to_owned()),
            ],
            true,
        );
        let names: Vec<&str> = tools.entries.iter().map(|(name, _, _)| name.as_str()).collect();
        let mut unique = names.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), names.len(), "ツール名が重なる: {names:?}");
        let long_tool = &tools.entries[2].0;
        assert!(long_tool.len() <= 64, "退避名も 64 文字以内: {long_tool}");
        assert_eq!(tools.resolve(long_tool), Some(&agent(&long)), "長い ID の相手へ届く");
        assert_eq!(
            tools.resolve_ask(&HandoffTools::ask_name(long_tool)),
            Some(&agent(&long)),
            "ask_* も同じ名前を引き継ぐ"
        );
        assert_eq!(tools.resolve("transfer_to_agent_2"), Some(&agent("agent_2")));
    }

    /// 退避名の照合は、退避名どうしの重なりも避ける（連番が既に使われていれば接尾辞を足す）。
    #[test]
    fn unique_tool_name_adds_a_suffix_until_free() {
        let taken = ["transfer_to_agent_1", "transfer_to_agent_1_2"];
        let name = unique_tool_name("transfer_to_", &"y".repeat(60), "transfer_to_agent_1", |n| {
            taken.contains(&n)
        });
        assert_eq!(name, "transfer_to_agent_1_3");
        let natural = unique_tool_name("transfer_to_", "agent_9", "transfer_to_agent_0", |_| false);
        assert_eq!(natural, "transfer_to_agent_9", "空いていれば自然な名前");
    }

    /// ask / plan の連鎖は自分を末尾に足す。**判定は追加後**なので、
    /// 自分宛（自己委譲）も `contains` の同じ網に掛かる（Spec 44 凍結 2 —
    /// 今のトポロジーでは自己ループの辺が拒否されるため実機では到達不能だが、
    /// 規則をトポロジーの検証に寄りかからせない）。
    #[test]
    fn chain_with_appends_the_asker_and_catches_self_delegation() {
        let from = Endpoint::Agent { id: agent("a") };
        let chain = chain_with(&[agent("root")], &from);
        assert_eq!(chain, vec![agent("root"), agent("a")]);
        // 自己委譲は追加後の連鎖でだけ捕まる（追加前 = [root] には a が居ない）。
        assert!(chain.contains(&agent("a")));

        // エージェント以外の送り手（外部の扉など）は連鎖に足さない。
        let external = chain_with(&[], &Endpoint::User);
        assert!(external.is_empty());
    }

    /// 転送は末尾（直近の依頼主 — HandedOff で待ちが解ける側）だけを除き、
    /// **空なら空のまま**（アンダーフローしない。Spec 44 凍結 2）。
    #[test]
    fn trimmed_chain_pops_the_tail_and_keeps_empty_empty() {
        assert_eq!(
            trimmed_chain(&[agent("x"), agent("a"), agent("b")]),
            vec![agent("x"), agent("a")],
            "上流（依頼主の依頼主）はまだブロック中なので残す"
        );
        assert!(trimmed_chain(&[]).is_empty(), "空なら空のまま");
    }

    /// 検証役の答えの結末 → 検証の結果（Spec 53 plan_verifier_contract 凍結 4）。
    /// **全 8 値を並べる** — 値が増えたら match の網羅で落ちるが、ここでも写し先を
    /// 読んで確かめる（結合テストで作りにくい時間切れ・予算切れ・無応答・打ち切り）。
    #[test]
    fn verification_of_maps_every_task_state() {
        use crate::plan::PlanTaskState as S;
        assert_eq!(verification_of(S::Answered), Ok(()));
        assert_eq!(verification_of(S::Undeliverable), Err(Some(VerifySkip::Stopped)));
        assert_eq!(verification_of(S::TimedOut), Err(Some(VerifySkip::TimedOut)));
        assert_eq!(verification_of(S::BudgetExhausted), Err(Some(VerifySkip::Budget)));
        assert_eq!(verification_of(S::HandedOff), Err(Some(VerifySkip::NoAnswer)));
        assert_eq!(verification_of(S::NoAnswer), Err(Some(VerifySkip::NoAnswer)));
        assert_eq!(verification_of(S::Running), Err(Some(VerifySkip::NoAnswer)));
        // Spec 72 — 検証役自身の承認待ちは理由つきの見送りで、打ち切り（None）ではない。
        // None にすると束ねが丸ごと捨てられる。
        assert_eq!(
            verification_of(S::ApprovalPending),
            Err(Some(VerifySkip::ApprovalPending))
        );
        assert_eq!(
            verification_of(S::Interrupted),
            Err(None),
            "打ち切りは理由を書かず、束ねを作らない経路へ合流する"
        );
    }

    /// 理由の 1 行は「〜ため、検証していません」の形で、計器の語は閉じた 8 つ（Spec 72 で 8 つ目）。
    #[test]
    fn verify_skip_notes_and_labels_are_closed() {
        let all = [
            VerifySkip::Participant,
            VerifySkip::Coordinator,
            VerifySkip::Stopped,
            VerifySkip::Circular,
            VerifySkip::TimedOut,
            VerifySkip::Budget,
            VerifySkip::NoAnswer,
            VerifySkip::ApprovalPending,
        ];
        let labels: std::collections::HashSet<_> = all.iter().map(|s| s.label()).collect();
        assert_eq!(labels.len(), 8, "計器の語は 8 つとも別の語");
        for skip in all {
            let ja = skip.note(Language::Ja, "検証くん");
            assert!(
                ja.starts_with('（') && ja.ends_with("ため、検証していません）"),
                "日本語の 1 行の形: {ja}"
            );
            let en = skip.note(Language::En, "verifier");
            assert!(en.starts_with("(Not verified: "), "英語の 1 行の形: {en}");
        }
    }
}
