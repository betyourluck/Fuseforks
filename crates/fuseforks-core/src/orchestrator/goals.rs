//! 目標（Spec 92）の配線 — 一覧の所有・発火の前の門・財布と取り置き・精算・期限・利用者の操作。
//!
//! 純粋な規則（門・天井の表・精算の後の遷移）は [`crate::goal`]。ここは状態と副作用だけを持つ。
//!
//! **ロックの順は `schedules` → `goals`。** 目標のロックを持ったまま予定のロックを取らない
//! （担当の変更と目標の削除が両方を書く）。村（`world`）は、目標のロックの中で短く読んでよい
//! （村のロックを持ったまま目標のロックを待つ経路は作らない）。

use super::*;

use crate::budget::Settlement;
use crate::config_store::{GoalsFile, SuggestionRows};
use crate::goal::{
    self, AchievedBy, Gate, GateReason, Goal, GoalDraft, GoalNotice, GoalStatus, InvalidProposal, MemoRefusal,
    Proposal, StopReason,
};
use crate::model::UnknownFields;
use crate::schedule_probe::SessionMode;

/// 目標の一覧と、取り置き。
///
/// 所有者はメモリで、`goals.json` は投影（`schedules.json` と同じ規律）。取り置きはファイルに書かない —
/// 走っている発火がその目標の残りから取った分で、プロセスが落ちれば発火ごと無くなる。
#[derive(Default)]
pub(super) struct GoalBook {
    pub(super) goals: Vec<Goal>,
    /// 承認を待っている目標の案（Spec 93）。
    pub(super) suggestions: super::suggestions::SuggestionBook,
    /// `goals.json` の、この版が知らない先頭の欄（起動で読み、保存のたびに書き戻す。Spec 93 P1）。
    pub(super) unknown: UnknownFields,
    /// 目標の id → 走っている発火が取り置いている実効トークンの合計。
    reserved: HashMap<String, u64>,
    /// 「メモがいっぱい」を知らせた目標。利用者がメモを直すまで、同じ目標では 2 回目を出さない（メモリだけ）。
    memo_full_notified: std::collections::HashSet<String>,
    /// 目標の id → 完了の検査の直近 1 回の結末（画面用・プロセス寿命）。
    last_check: HashMap<String, crate::schedule_probe::ProbeReport>,
}

impl GoalBook {
    pub(super) fn new(
        goals: Vec<Goal>,
        suggestions: Vec<crate::goal_suggestion::GoalSuggestion>,
        unknown: UnknownFields,
    ) -> Self {
        Self {
            goals,
            suggestions: super::suggestions::SuggestionBook::with_rows(suggestions),
            unknown,
            ..Self::default()
        }
    }

    /// `goals.json` に書く中身。保存は必ずここから組む。
    fn file(&self) -> GoalsFile<'_> {
        GoalsFile {
            goals: &self.goals,
            suggestions: SuggestionRows::Known(&self.suggestions.rows),
            unknown: &self.unknown,
        }
    }

    pub(super) fn reserved_of(&self, id: &str) -> u64 {
        self.reserved.get(id).copied().unwrap_or(0)
    }

    fn find(&self, id: &str) -> Option<&Goal> {
        self.goals.iter().find(|goal| goal.id == id)
    }

    fn find_mut(&mut self, id: &str) -> Option<&mut Goal> {
        self.goals.iter_mut().find(|goal| goal.id == id)
    }

    fn release(&mut self, id: &str, amount: u64) {
        if let Some(reserved) = self.reserved.get_mut(id) {
            *reserved = reserved.saturating_sub(amount);
            if *reserved == 0 {
                self.reserved.remove(id);
            }
        }
    }
}

/// 財布が落ちたときに精算の係へ送るもの。
pub(super) struct GoalSettlement {
    goal_id: String,
    /// この因果が使った実効トークン。
    spent: u64,
    /// この因果が取り置いていた分。検査が終わってから返す。
    reserved: u64,
    /// どの根から来たか（ログの `via=`）。
    via: &'static str,
}

/// 目標に結び付いた因果の根の種類。ログの `via=` と 1 対 1。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GoalRoot {
    /// 予定の発火。門を通る。
    Schedule,
    /// 承認の続行（Spec 56 / 72）。
    Resume,
    /// 計画の承認（Spec 43）。
    PlanApproval,
}

impl GoalRoot {
    fn as_str(self) -> &'static str {
        match self {
            Self::Schedule => "schedule",
            Self::Resume => "resume",
            Self::PlanApproval => "plan_approval",
        }
    }
}

/// 目標が変わったことを画面へ知らせる（Spec 92 P4）。`notice` があれば、画面は OS の通知にする。
pub(super) fn changed(shared: &Shared, goal: &Goal, notice: Option<GoalNotice>) {
    shared.emit(CoreEvent::GoalChanged {
        goal_id: goal.id.clone(),
        title: goal.title.clone(),
        owner: goal.owner.clone(),
        notice,
    });
}

/// 精算の係を起こす。`Shared` が落ちれば送り手が無くなり、係も終わる。
pub(super) fn spawn_goal_settler(
    shared: Weak<Shared>,
    mut rx: mpsc::UnboundedReceiver<GoalSettlement>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        while let Some(settlement) = rx.recv().await {
            let Some(shared) = shared.upgrade() else {
                break;
            };
            settle(&shared, settlement).await;
        }
    })
}

/// 因果の根の財布を作る。目標に結び付かない根は今までどおり（[`new_root_budget`]）。
///
/// 予定の発火（[`GoalRoot::Schedule`]）は門を通り、閉じていれば `Err`。
/// 続きの根（承認の続行・計画の承認）は**人の操作なので止めない** — 門が閉じていても村の天井だけで走らせ、
/// 使った分は同じ目標に数える。
///
/// 目標に結び付いた根は、天井が無くても必ず財布を作る（数えるだけの `u64::MAX`）。精算も完了の検査も、
/// 財布の最後の参照が落ちたときに走るため。
pub(super) async fn root_budget_for(
    shared: &Shared,
    goal_id: Option<&str>,
    schedule: &str,
    root: GoalRoot,
) -> Result<Option<Arc<BudgetPool>>, GateReason> {
    let Some(goal_id) = goal_id else {
        return Ok(new_root_budget(shared).await);
    };
    let mut book = shared.goals.write().await;
    let Some(goal) = book.find(goal_id) else {
        drop(book);
        // 目標を引けない（消した・`goals.json` が読めなかった）。予定は今までどおり発火させる —
        // 止めると、目標のファイルを 1 つ壊しただけで結び付いた予定が全部黙って止まる。
        note!("goal: 目標 {goal_id} が見つかりません（schedule={schedule}。目標なしで発火します）");
        return Ok(new_root_budget(shared).await);
    };
    let reserved_now = book.reserved_of(goal_id);
    let (village, owner_exists) = {
        let world = shared.world.read().await;
        (world.token_budget(), world.agent(&goal.owner).is_ok())
    };
    let remaining = match goal::gate(goal, owner_exists, reserved_now) {
        Gate::Open { remaining } => remaining,
        Gate::Closed(reason) if root == GoalRoot::Schedule => return Err(reason),
        // 続きの根は止めない。目標の残りでは絞らず、取り置きもしない。
        Gate::Closed(_) => None,
    };
    let ceiling = goal::fire_ceiling(village, remaining);
    let reserve = goal::reservation(remaining, ceiling);
    if reserve > 0 {
        *book.reserved.entry(goal_id.to_owned()).or_insert(0) += reserve;
    }
    drop(book);

    note!(
        "goal fire: goal={goal_id} schedule={schedule} remaining={} reserved={reserve} ceiling={} via={}",
        goal::log_amount(remaining),
        goal::log_amount(ceiling),
        root.as_str(),
    );
    let tx = shared.goal_settle_tx.clone();
    let id = goal_id.to_owned();
    let via = root.as_str();
    Ok(Some(Arc::new(BudgetPool::with_settlement(
        ceiling.unwrap_or(u64::MAX),
        Settlement {
            goal_id: goal_id.to_owned(),
            // `Drop` の中で走る。送るだけ（待たない・ロックを取らない）。
            on_drop: Box::new(move |spent| {
                let _ = tx.send(GoalSettlement {
                    goal_id: id,
                    spent,
                    reserved: reserve,
                    via,
                });
            }),
        },
    ))))
}

/// tick の判定で使う、門の下見（取り置きはしない）。閉じていれば理由。
///
/// 目標を引けない予定は `None`（今までどおり発火する側へ進み、[`root_budget_for`] が 1 行残す）。
pub(super) async fn peek_gate(shared: &Shared, goal_id: &str) -> Option<GateReason> {
    let book = shared.goals.read().await;
    let goal = book.find(goal_id)?;
    let owner_exists = shared.world.read().await.agent(&goal.owner).is_ok();
    match goal::gate(goal, owner_exists, book.reserved_of(goal_id)) {
        Gate::Open { .. } => None,
        Gate::Closed(reason) => Some(reason),
    }
}

/// 期限の見回り（tick ごと。時刻の比較だけ — モデルもコマンドも呼ばない）。
pub(super) async fn deadline_tick(shared: &Shared, now_ms: u64) {
    // 期限つきの開いた目標が無い村では、書き込みロックを取らない。
    let any = shared
        .goals
        .read()
        .await
        .goals
        .iter()
        .any(|goal| goal.status.is_open() && goal.is_past_deadline(now_ms));
    if !any {
        return;
    }
    let mut notices = Vec::new();
    {
        let mut book = shared.goals.write().await;
        for goal in &mut book.goals {
            if goal.status.is_open() && goal.is_past_deadline(now_ms) {
                goal.status = GoalStatus::Stopped {
                    reason: StopReason::Deadline,
                };
                note!("goal stop: goal={} reason=deadline", goal.id);
                changed(shared, goal, Some(GoalNotice::StoppedDeadline));
                notices.push(Notice::Deadline {
                    title: goal.title.clone(),
                });
            }
        }
        save(shared, &book).await;
    }
    for notice in notices {
        announce(shared, notice).await;
    }
}

/// 精算（契約 10）。順は固定: `spent` を足す → 完了の検査 → 一致なら達成・でなければ天井 → 取り置きを返す。
async fn settle(shared: &Shared, settlement: GoalSettlement) {
    let GoalSettlement {
        goal_id,
        spent,
        reserved,
        via,
    } = settlement;

    // 1 トークンも使わなかった因果（配送を見送った tick・最初の呼び出しの前に失敗したターン）は、
    // 取り置きを返すだけ。検査も走らせない — 何も起きていないので、目標の状態が変わる理由が無い。
    if spent == 0 {
        shared.goals.write().await.release(&goal_id, reserved);
        return;
    }

    let check = {
        let mut book = shared.goals.write().await;
        let Some(goal) = book.find_mut(&goal_id) else {
            // 走っている間に目標が消された。数える相手が無い。
            book.release(&goal_id, reserved);
            note!("goal settle: goal={goal_id} spent={spent} total=- via={via} (目標が消えています)");
            return;
        };
        goal.spent = goal.spent.saturating_add(spent);
        note!("goal settle: goal={goal_id} spent={spent} total={} via={via}", goal.spent);
        changed(shared, goal, None);
        let check = goal.status.is_open().then(|| goal.done_check.clone()).flatten();
        // 累計を先に保存する。検査のコマンドは `timeoutSecs` まで走りうるので、その間に落ちても数字は残る。
        save(shared, &book).await;
        check
    };

    // 完了の検査。**取り置きはまだ返さない** — 検査の間に、同じ目標の次の発火が門を通らないように。
    let matched = match check {
        Some(probe) => {
            let run = super::schedules::probe_once(shared, &probe).await;
            note!("goal check: goal={goal_id} outcome={}", run.outcome.as_str());
            shared.goals.write().await.last_check.insert(
                goal_id.clone(),
                crate::schedule_probe::ProbeReport {
                    outcome: run.outcome.as_str().to_owned(),
                    reason: run.outcome.reason().to_owned(),
                    at_ms: crate::model::now_ms(),
                },
            );
            run.outcome == ProbeOutcome::Match
        }
        None => false,
    };

    let notice = {
        let mut book = shared.goals.write().await;
        book.release(&goal_id, reserved);
        let Some(goal) = book.find_mut(&goal_id) else {
            return;
        };
        let Some(next) = goal::after_settle(goal, matched) else {
            return;
        };
        goal.status = next;
        let notice = match next {
            GoalStatus::Achieved { by } => {
                note!("goal achieved: goal={goal_id} by={}", by.as_str());
                changed(shared, goal, Some(GoalNotice::Achieved));
                Notice::Achieved {
                    title: goal.title.clone(),
                }
            }
            GoalStatus::Stopped { reason } => {
                note!("goal stop: goal={goal_id} reason={}", reason.as_str());
                changed(shared, goal, Some(GoalNotice::StoppedBudget));
                Notice::Budget {
                    title: goal.title.clone(),
                    ceiling: goal.token_ceiling.unwrap_or(0),
                }
            }
            GoalStatus::Active | GoalStatus::Paused => return,
        };
        save(shared, &book).await;
        notice
    };
    announce(shared, notice).await;
}

/// 自動の遷移の知らせ（利用者の操作による遷移では出さない — 押した本人が知っている）。
enum Notice {
    Achieved { title: String },
    Budget { title: String, ceiling: u64 },
    Deadline { title: String },
}

/// 会話へ 1 行。村全体の知らせなので、書いた時点で開いている会話へ（Spec 75 凍結 9）。
async fn announce(shared: &Shared, notice: Notice) {
    let language = shared
        .world
        .read()
        .await
        .language()
        .unwrap_or(crate::world::Language::Ja);
    let text = match (language, notice) {
        (crate::world::Language::Ja, Notice::Achieved { title }) => {
            format!("目標「{title}」を達成しました（完了の検査が一致しました）")
        }
        (crate::world::Language::Ja, Notice::Budget { title, ceiling }) => {
            format!("目標「{title}」を止めました（累計が天井の {ceiling} トークンに達しました）")
        }
        (crate::world::Language::Ja, Notice::Deadline { title }) => {
            format!("目標「{title}」を止めました（期限を過ぎました）")
        }
        (crate::world::Language::En, Notice::Achieved { title }) => {
            format!("Goal \"{title}\" achieved (the completion check matched)")
        }
        (crate::world::Language::En, Notice::Budget { title, ceiling }) => {
            format!("Goal \"{title}\" stopped (the total reached its ceiling of {ceiling} tokens)")
        }
        (crate::world::Language::En, Notice::Deadline { title }) => {
            format!("Goal \"{title}\" stopped (past its deadline)")
        }
    };
    shared
        .record_open(AgentMessage::new(Endpoint::System, Endpoint::User, text, 0))
        .await;
}

/// その個体が担当している、開いた（`active` か `paused`）目標。`goal` ツールの提示と実行が同じ列を読む。
pub(super) async fn owned_open(shared: &Shared, agent: &AgentId) -> Vec<Goal> {
    shared
        .goals
        .read()
        .await
        .goals
        .iter()
        .filter(|goal| &goal.owner == agent && goal.status.is_open())
        .cloned()
        .collect()
}

/// 目標のメモを読む（ツールと添え書き用）。読めなければ空として扱い、ログに 1 行残す。
pub(super) async fn memo_of(shared: &Shared, goal_id: &str) -> String {
    match shared.store.read_goal_memo(goal_id).await {
        Ok(memo) => memo,
        Err(err) => {
            note!("goal: メモを読めませんでした（goal={goal_id}）: {err}");
            String::new()
        }
    }
}

/// 発火の依頼文に添える、目的とメモ（契約 12）。目標を引けなければ添えない。
pub(super) async fn brief_for(
    shared: &Shared,
    goal_id: &str,
    language: crate::world::Language,
) -> Option<String> {
    let goal = shared.goals.read().await.find(goal_id)?.clone();
    let memo = memo_of(shared, goal_id).await;
    Some(goal::brief(language, &goal, &memo))
}

/// メモの見出しに書く日時（この端末の時刻帯）。
fn stamp(ms: u64) -> String {
    local(ms).format("%Y-%m-%d %H:%M").to_string()
}

/// epoch ミリ秒を、この端末の時刻帯の日時へ。
pub(super) fn local(ms: u64) -> chrono::DateTime<chrono::Local> {
    chrono::DateTime::from_timestamp_millis(i64::try_from(ms).unwrap_or(i64::MAX))
        .unwrap_or_default()
        .with_timezone(&chrono::Local)
}

/// `note` の結果。
pub(super) enum NoteOutcome {
    /// 書いた。値は（メモ全体の件数, メモ全体の字数）。
    Written { entries: usize, chars: usize },
    /// 断った。
    Refused(MemoRefusal),
    /// 呼んでいる間に、目標が消えた・担当でなくなった・終わった。
    Gone,
}

/// 担当がメモに 1 件追記する（`goal` ツールの `note`）。日時はここで付ける。
pub(super) async fn add_note(shared: &Shared, goal_id: &str, agent: &AgentId, text: &str) -> NoteOutcome {
    // 目標のロックを持ったまま読んで書く（同じメモへの追記を直列にする）。
    let mut book = shared.goals.write().await;
    let Some(goal) = book
        .find(goal_id)
        .filter(|goal| &goal.owner == agent && goal.status.is_open())
        .cloned()
    else {
        return NoteOutcome::Gone;
    };
    let existing = memo_of(shared, goal_id).await;
    let chars = text.trim().chars().count();
    match goal::memo_append(&existing, &stamp(crate::model::now_ms()), text) {
        Ok(next) => {
            if let Err(err) = shared.store.write_goal_memo(goal_id, &next).await {
                note!("goal: メモを書けませんでした（goal={goal_id}）: {err}");
                return NoteOutcome::Gone;
            }
            note!("goal note: goal={goal_id} agent={agent} chars={chars} outcome=ok");
            changed(shared, &goal, None);
            NoteOutcome::Written {
                entries: goal::memo_entries(&next).len(),
                chars: next.chars().count(),
            }
        }
        Err(refusal) => {
            if matches!(refusal, MemoRefusal::Full { .. }) {
                note!("goal note: goal={goal_id} agent={agent} chars={chars} outcome=full");
                // 利用者がメモを直すまで、同じ目標では 1 回だけ知らせる（契約 14）。
                if book.memo_full_notified.insert(goal_id.to_owned()) {
                    changed(shared, &goal, Some(GoalNotice::MemoFull));
                }
            }
            NoteOutcome::Refused(refusal)
        }
    }
}

/// `propose_next` の結果。
pub(super) enum ProposeOutcome {
    /// 提案を置いた。
    Placed {
        /// 実行したい時刻（epoch ミリ秒）。
        at_ms: u64,
        /// 今から何分後か。
        minutes: u64,
        /// 前の提案を置き換えたか。
        replaced: bool,
    },
    /// 値が受け付けられない。
    Invalid(InvalidProposal),
    /// 目標が `active` でない（一時停止中）。
    NotActive,
    /// 呼んでいる間に、目標が消えた・担当でなくなった・終わった。
    Gone,
}

/// 担当が次の 1 回を提案する（`goal` ツールの `propose_next`）。**予定にはしない** — 利用者が承認して初めて予定になる。
pub(super) async fn propose(
    shared: &Shared,
    goal_id: &str,
    agent: &AgentId,
    after_minutes: Option<u64>,
    at: Option<&str>,
    message: &str,
) -> ProposeOutcome {
    let language = shared
        .world
        .read()
        .await
        .language()
        .unwrap_or(crate::world::Language::Ja);
    let mut book = shared.goals.write().await;
    let Some(goal) = book
        .find_mut(goal_id)
        .filter(|goal| &goal.owner == agent && goal.status.is_open())
    else {
        return ProposeOutcome::Gone;
    };
    if goal.status != GoalStatus::Active {
        return ProposeOutcome::NotActive;
    }
    let now_ms = crate::model::now_ms();
    let due = goal::check_proposal_message(message).and_then(|()| goal::proposal_due(now_ms, after_minutes, at));
    let (at_ms, minutes) = match due {
        Ok(due) => due,
        Err(invalid) => return ProposeOutcome::Invalid(invalid),
    };
    let previous = goal.pending_proposal.replace(Proposal {
        at_ms,
        message: message.trim().to_owned(),
        proposed_at_ms: now_ms,
    });
    let replaced = previous.is_some();
    if let Some(previous) = previous {
        // 置き換えを黙って行わない: 数とメモとログに残す。メモが上限なら、この 1 行だけ飛ばす
        // （上限は書き手を問わず 1 つ。提案そのものは断らない）。
        goal.proposals_replaced = goal.proposals_replaced.saturating_add(1);
        let when = local(previous.proposed_at_ms).format("%Y-%m-%d %H:%M");
        let line = match language {
            crate::world::Language::Ja => format!("（Fuseforks）前の提案（{when} に出したもの）を、新しい提案で置き換えた"),
            crate::world::Language::En => format!("(Fuseforks) The earlier proposal (made {when}) was replaced by a new one"),
        };
        let existing = memo_of(shared, goal_id).await;
        if let Ok(next) = goal::memo_append(&existing, &stamp(now_ms), &line)
            && let Err(err) = shared.store.write_goal_memo(goal_id, &next).await
        {
            note!("goal: メモを書けませんでした（goal={goal_id}）: {err}");
        }
    }
    note!(
        "goal propose: goal={goal_id} agent={agent} after_minutes={minutes} chars={} replaced={}",
        message.trim().chars().count(),
        if replaced { "yes" } else { "no" },
    );
    if let Some(goal) = book.find(goal_id) {
        changed(shared, goal, Some(GoalNotice::Proposed));
    }
    save(shared, &book).await;
    ProposeOutcome::Placed {
        at_ms,
        minutes,
        replaced,
    }
}

/// 保存。失敗しても状態は巻き戻さない（メモリが所有者。次の保存で書き直す）。
async fn save(shared: &Shared, book: &GoalBook) {
    if shared.goals_blocked.is_some() {
        return;
    }
    if let Err(err) = shared.store.save_goals(book.file()).await {
        note!("goal: goals.json の保存に失敗しました: {err}");
    }
}

/// 予定を目標に結び付けてよいか（保存の検査。契約 7）。
///
/// # Errors
/// 目標が無い・宛先が担当でない場合 [`CoreError::InvalidSchedule`]。
pub(super) async fn check_binding(shared: &Shared, goal_id: Option<&str>, to: &AgentId) -> CoreResult<()> {
    let Some(goal_id) = goal_id else {
        return Ok(());
    };
    let book = shared.goals.read().await;
    let Some(goal) = book.find(goal_id) else {
        return Err(CoreError::InvalidSchedule {
            reason: format!("目標 `{goal_id}` が見つかりません"),
        });
    };
    if &goal.owner != to {
        return Err(CoreError::InvalidSchedule {
            reason: format!(
                "目標に結び付けた予定の宛先は、その目標の担当（{}）に限ります",
                goal.owner
            ),
        });
    }
    Ok(())
}

/// 利用者が決めた欄から、始まったばかりの目標を組む（作成と、案の承認の 1 実装）。
pub(super) fn new_goal(draft: GoalDraft, now_ms: u64) -> Goal {
    Goal {
        id: uuid::Uuid::new_v4().to_string(),
        title: draft.title.trim().to_owned(),
        objective: draft.objective,
        owner: draft.owner,
        status: GoalStatus::Active,
        token_ceiling: draft.token_ceiling,
        spent: 0,
        deadline_ms: draft.deadline_ms,
        done_check: draft.done_check,
        pending_proposal: None,
        proposals_replaced: 0,
        created_at_ms: now_ms,
        unknown: UnknownFields::default(),
    }
}

impl Orchestrator {
    /// 目標の一覧。
    pub async fn goals(&self) -> Vec<Goal> {
        self.shared.goals.read().await.goals.clone()
    }

    /// 目標ごとの、完了の検査の直近 1 回の結末（プロセス寿命。予定の `probe_reports` と同じ器）。
    pub async fn goal_check_reports(&self) -> HashMap<String, crate::schedule_probe::ProbeReport> {
        self.shared.goals.read().await.last_check.clone()
    }

    /// 「メモがいっぱい」で追記を断ったままの目標（利用者がメモを直すと外れる。メモリだけ）。
    pub async fn goals_with_full_memo(&self) -> Vec<String> {
        self.shared.goals.read().await.memo_full_notified.iter().cloned().collect()
    }

    /// 目標ごとの取り置き（走っている発火が残りから取っている分）。0 の目標は載らない。
    pub async fn goal_reservations(&self) -> HashMap<String, u64> {
        self.shared.goals.read().await.reserved.clone()
    }

    /// 目標を作る。状態は `active` で始まる。
    ///
    /// # Errors
    /// - 欄が不正な場合 [`CoreError::InvalidGoal`]
    /// - 担当が未登録の場合 [`CoreError::AgentNotFound`]
    /// - `goals.json` が保護されている場合 [`CoreError::GoalStoreBlocked`]
    pub async fn create_goal(&self, draft: GoalDraft) -> CoreResult<Goal> {
        self.ensure_goals_writable()?;
        draft.validate().map_err(invalid)?;
        self.shared.world.read().await.agent(&draft.owner)?;
        let now_ms = crate::model::now_ms();
        let created = new_goal(draft, now_ms);
        // 作った瞬間に止まる目標を作らせない（期限が過去）。
        goal::can_be_active(&created, now_ms).map_err(invalid)?;
        let mut book = self.shared.goals.write().await;
        book.goals.push(created.clone());
        self.shared.store.save_goals(book.file()).await?;
        changed(&self.shared, &created, None);
        Ok(created)
    }

    /// 目標を直す。状態・累計・作成時刻は保つ。
    ///
    /// **担当を変えると、結び付いた予定の宛先も同じ操作で新しい担当へ変える**（目標と予定を一緒に書く）。
    /// 戻り値の 2 つ目は、宛先を変えた予定の数。
    ///
    /// # Errors
    /// - 該当 ID が無い場合 [`CoreError::GoalNotFound`]
    /// - 欄が不正・`active` のまま天井か期限を越える値にした場合 [`CoreError::InvalidGoal`]
    /// - 担当が未登録の場合 [`CoreError::AgentNotFound`]
    pub async fn update_goal(&self, id: &str, draft: GoalDraft) -> CoreResult<(Goal, usize)> {
        self.ensure_goals_writable()?;
        draft.validate().map_err(invalid)?;
        self.shared.world.read().await.agent(&draft.owner)?;

        // ロックの順は schedules → goals。
        let mut schedules = self.shared.schedules.write().await;
        let mut book = self.shared.goals.write().await;
        let goal = book
            .find_mut(id)
            .ok_or_else(|| CoreError::GoalNotFound(id.to_owned()))?;
        let updated = Goal {
            title: draft.title.trim().to_owned(),
            objective: draft.objective,
            owner: draft.owner,
            token_ceiling: draft.token_ceiling,
            deadline_ms: draft.deadline_ms,
            done_check: draft.done_check,
            ..goal.clone()
        };
        if updated.status == GoalStatus::Active {
            goal::can_be_active(&updated, crate::model::now_ms()).map_err(invalid)?;
        }
        let owner_changed = goal.owner != updated.owner;
        let rebinds = owner_changed
            && schedules.iter().any(|task| task.goal_id.as_deref() == Some(id));
        if rebinds {
            // 書く前に確かめる（目標だけ変わって予定が古い担当のまま、という状態を作らない）。
            self.ensure_schedules_writable_for_goal()?;
        }
        *goal = updated.clone();

        let mut moved = 0;
        if owner_changed {
            for task in schedules.iter_mut() {
                if task.goal_id.as_deref() == Some(id) && task.to != updated.owner {
                    task.to = updated.owner.clone();
                    moved += 1;
                }
            }
        }
        self.shared.store.save_goals(book.file()).await?;
        if moved > 0 {
            self.shared.store.save_schedules(&schedules).await?;
        }
        // 完了の検査を直したら、旧い検査の結末を新しい定義の結果として見せない。
        book.last_check.remove(id);
        changed(&self.shared, &updated, None);
        Ok((updated, moved))
    }

    /// 一時停止する（`active` のときだけ）。
    ///
    /// # Errors
    /// 該当 ID が無い・`active` でない場合。
    pub async fn pause_goal(&self, id: &str) -> CoreResult<Goal> {
        self.transition(id, |goal, _| match goal.status {
            GoalStatus::Active => Ok(GoalStatus::Paused),
            _ => Err("一時停止できるのは動いている目標だけです".to_owned()),
        })
        .await
    }

    /// `active` に戻す（一時停止・停止・達成のどれからでも）。
    ///
    /// 天井か期限で止まった目標は、天井か期限を直してから（直さない再開は、次の tick か精算でまた止まる）。
    ///
    /// # Errors
    /// 該当 ID が無い・既に動いている・天井に達している・期限を過ぎている場合。
    pub async fn resume_goal(&self, id: &str) -> CoreResult<Goal> {
        self.transition(id, |goal, now_ms| {
            if goal.status == GoalStatus::Active {
                return Err("この目標は既に動いています".to_owned());
            }
            goal::can_be_active(goal, now_ms).map_err(|err| err.to_string())?;
            Ok(GoalStatus::Active)
        })
        .await
    }

    /// 利用者が「達成にする」。
    ///
    /// # Errors
    /// 該当 ID が無い・既に終わっている場合。
    pub async fn achieve_goal(&self, id: &str) -> CoreResult<Goal> {
        let goal = self
            .transition(id, |goal, _| {
                if goal.status.is_open() {
                    Ok(GoalStatus::Achieved { by: AchievedBy::User })
                } else {
                    Err("この目標は既に終わっています".to_owned())
                }
            })
            .await?;
        note!("goal achieved: goal={id} by=user");
        Ok(goal)
    }

    /// 利用者が止める。
    ///
    /// # Errors
    /// 該当 ID が無い・既に終わっている場合。
    pub async fn stop_goal(&self, id: &str) -> CoreResult<Goal> {
        let goal = self
            .transition(id, |goal, _| {
                if goal.status.is_open() {
                    Ok(GoalStatus::Stopped { reason: StopReason::User })
                } else {
                    Err("この目標は既に終わっています".to_owned())
                }
            })
            .await?;
        note!("goal stop: goal={id} reason=user");
        Ok(goal)
    }

    /// 目標を消す。**結び付いた予定は無効にして `goalId` を外す**（予定そのものは残す）。
    /// 戻り値は無効にした予定の数。
    ///
    /// # Errors
    /// 該当 ID が無い場合 [`CoreError::GoalNotFound`]。
    pub async fn delete_goal(&self, id: &str) -> CoreResult<usize> {
        self.ensure_goals_writable()?;
        let mut schedules = self.shared.schedules.write().await;
        let mut book = self.shared.goals.write().await;
        let Some(removed) = book.find(id).cloned() else {
            return Err(CoreError::GoalNotFound(id.to_owned()));
        };
        let bound = schedules.iter().any(|task| task.goal_id.as_deref() == Some(id));
        if bound {
            self.ensure_schedules_writable_for_goal()?;
        }
        book.goals.retain(|goal| goal.id != id);
        book.reserved.remove(id);
        book.memo_full_notified.remove(id);
        book.last_check.remove(id);
        let mut unbound = 0;
        for task in schedules.iter_mut() {
            if task.goal_id.as_deref() == Some(id) {
                task.goal_id = None;
                task.enabled = false;
                unbound += 1;
            }
        }
        self.shared.store.save_goals(book.file()).await?;
        if unbound > 0 {
            self.shared.store.save_schedules(&schedules).await?;
        }
        // メモは OS のごみ箱へ（契約 16）。送れなくても目標の削除は取り消さない — ファイルが残るだけで、
        // 同じ id の目標は二度と作られない（UUID）。
        if let Err(err) = self.shared.store.trash_goal_memo(id).await {
            note!("goal: メモをごみ箱へ送れませんでした（goal={id}）: {err}");
        }
        changed(&self.shared, &removed, None);
        Ok(unbound)
    }

    /// 状態を変える共通の口（利用者の操作）。
    async fn transition(
        &self,
        id: &str,
        decide: impl FnOnce(&Goal, u64) -> Result<GoalStatus, String>,
    ) -> CoreResult<Goal> {
        self.ensure_goals_writable()?;
        let mut book = self.shared.goals.write().await;
        let goal = book
            .find_mut(id)
            .ok_or_else(|| CoreError::GoalNotFound(id.to_owned()))?;
        let next = decide(goal, crate::model::now_ms()).map_err(|reason| CoreError::InvalidGoal { reason })?;
        goal.status = next;
        let after = goal.clone();
        self.shared.store.save_goals(book.file()).await?;
        changed(&self.shared, &after, None);
        Ok(after)
    }

    /// 目標のメモ（`goals/<id>.md`）を読む。無ければ空。
    ///
    /// # Errors
    /// 該当 ID が無い場合 [`CoreError::GoalNotFound`]。
    pub async fn goal_memo(&self, id: &str) -> CoreResult<String> {
        if self.shared.goals.read().await.find(id).is_none() {
            return Err(CoreError::GoalNotFound(id.to_owned()));
        }
        self.shared.store.read_goal_memo(id).await
    }

    /// 利用者がメモを直す（全文の置き換え）。
    ///
    /// # Errors
    /// 該当 ID が無い・20,000 字を超える場合。
    pub async fn set_goal_memo(&self, id: &str, text: String) -> CoreResult<()> {
        // 目標のロックを持ったまま書く（担当の追記と直列にする）。
        let mut book = self.shared.goals.write().await;
        let Some(goal) = book.find(id).cloned() else {
            return Err(CoreError::GoalNotFound(id.to_owned()));
        };
        let given = text.chars().count();
        if given > goal::MAX_MEMO_CHARS {
            return Err(CoreError::InvalidGoal {
                reason: format!("メモは {} 字までです（{given} 字）", goal::MAX_MEMO_CHARS),
            });
        }
        self.shared.store.write_goal_memo(id, &text).await?;
        // 利用者がメモを直した。次に上限で断ったら、もう一度知らせる。
        book.memo_full_notified.remove(id);
        changed(&self.shared, &goal, None);
        Ok(())
    }

    /// 提案を承認する。**ここで初めて予定になる**（1 回きり・宛先は担当）。
    ///
    /// `continue_session` が偽なら新しい会話（既定。発火のたびに目的とメモを添えるので、前の会話に頼らない）。
    /// 真なら、発火した時点で開いている会話に続ける（予定の `continue` と同じ意味。提案を出した会話を
    /// 覚えているわけではない）。選ぶのは承認する人で、担当の提案はこれを指定できない。
    ///
    /// # Errors
    /// 該当 ID が無い・提案が無い・担当が未登録の場合。
    pub async fn approve_goal_proposal(
        &self,
        id: &str,
        continue_session: bool,
    ) -> CoreResult<ScheduledTask> {
        self.ensure_goals_writable()?;
        self.ensure_schedules_writable_for_goal()?;
        // ロックの順は schedules → goals。
        let mut schedules = self.shared.schedules.write().await;
        let mut book = self.shared.goals.write().await;
        let goal = book
            .find_mut(id)
            .ok_or_else(|| CoreError::GoalNotFound(id.to_owned()))?;
        let proposal = goal.pending_proposal.clone().ok_or_else(|| CoreError::InvalidGoal {
            reason: "この目標に提案はありません".to_owned(),
        })?;
        // 宛先は、承認した時点の担当（提案の後に担当が変わっていれば新しい担当）。
        self.shared.world.read().await.agent(&goal.owner)?;
        let task = ScheduledTask {
            id: uuid::Uuid::new_v4().to_string(),
            to: goal.owner.clone(),
            message: proposal.message,
            recurrence: Recurrence::Once { at_ms: proposal.at_ms },
            created_at_ms: crate::model::now_ms(),
            last_consumed_due_ms: None,
            enabled: true,
            probe: None,
            session_mode: if continue_session { SessionMode::Continue } else { SessionMode::Fresh },
            summarize_after: false,
            acceptance: None,
            auto_approve_plans: false,
            goal_id: Some(id.to_owned()),
        };
        task.validate().map_err(|err| CoreError::InvalidSchedule {
            reason: err.to_string(),
        })?;
        goal.pending_proposal = None;
        let after = goal.clone();
        schedules.push(task.clone());
        self.shared.store.save_goals(book.file()).await?;
        self.shared.store.save_schedules(&schedules).await?;
        note!("goal proposal: goal={id} decision=approved");
        changed(&self.shared, &after, None);
        Ok(task)
    }

    /// 提案を却下する。予定は作らない。
    ///
    /// # Errors
    /// 該当 ID が無い・提案が無い場合。
    pub async fn reject_goal_proposal(&self, id: &str) -> CoreResult<Goal> {
        self.ensure_goals_writable()?;
        let mut book = self.shared.goals.write().await;
        let goal = book
            .find_mut(id)
            .ok_or_else(|| CoreError::GoalNotFound(id.to_owned()))?;
        if goal.pending_proposal.take().is_none() {
            return Err(CoreError::InvalidGoal {
                reason: "この目標に提案はありません".to_owned(),
            });
        }
        let after = goal.clone();
        self.shared.store.save_goals(book.file()).await?;
        note!("goal proposal: goal={id} decision=rejected");
        changed(&self.shared, &after, None);
        Ok(after)
    }

    pub(super) fn ensure_goals_writable(&self) -> CoreResult<()> {
        match &self.shared.goals_blocked {
            Some(reason) => Err(CoreError::GoalStoreBlocked {
                reason: reason.clone(),
            }),
            None => Ok(()),
        }
    }

    /// 目標の操作が予定も書くとき、`schedules.json` が保護されていれば断る（片方だけ書いた状態を作らない）。
    fn ensure_schedules_writable_for_goal(&self) -> CoreResult<()> {
        match &self.shared.schedules_blocked {
            Some(reason) => Err(CoreError::ScheduleStoreBlocked {
                reason: reason.clone(),
            }),
            None => Ok(()),
        }
    }
}

fn invalid(err: impl std::fmt::Display) -> CoreError {
    CoreError::InvalidGoal {
        reason: err.to_string(),
    }
}
