//! 目標（Spec 92）の型と、純粋な規則。
//!
//! 目標 = 既にある予定を束ねる入れ物。目的の文・担当 1 体・累計のトークンの天井・期限・完了の検査を持つ。
//! **目標を立てるのも、予定を書くのも人の操作だけ**（契約 `goal_contract`）。
//!
//! このファイルは I/O を持たない。保存は [`crate::config_store`]、配線（門・取り置き・精算）は
//! `orchestrator/goals.rs`。時刻は引数で受ける（内部で時計を読まない — `schedule.rs` と同じ規律）。

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::model::{AgentId, UnknownFields};
use crate::schedule_probe::ScheduleProbe;
use crate::world::Language;

/// 題の上限（文字数）。
pub const MAX_TITLE_CHARS: usize = 80;
/// 目的の文の上限（文字数）。
pub const MAX_OBJECTIVE_CHARS: usize = 2_000;
/// メモ 1 件の上限（文字数）。
pub const MAX_NOTE_CHARS: usize = 1_000;
/// メモのファイル全体の上限（文字数）。書き手（担当・コア・利用者）を問わず 1 つ。
pub const MAX_MEMO_CHARS: usize = 20_000;
/// 依頼文に添えるメモの上限（文字数）。越えたら末尾から件の境目で切る。
pub const MAX_BRIEF_MEMO_CHARS: usize = 4_000;
/// 提案の本文の上限（文字数）。
pub const MAX_PROPOSAL_CHARS: usize = 2_000;
/// 提案できる最も近い時刻（分後）。
pub const MIN_PROPOSAL_MINUTES: u64 = 5;
/// 提案できる最も遠い時刻（分後。30 日）。
pub const MAX_PROPOSAL_MINUTES: u64 = 43_200;

/// 達成にしたのは誰か。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AchievedBy {
    /// 完了の検査が一致した。
    Check,
    /// 利用者が「達成にする」を押した。
    User,
}

impl AchievedBy {
    /// ログの `by=` の語。
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Check => "check",
            Self::User => "user",
        }
    }
}

/// 止まった理由（閉じた 3 つ）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    /// 累計が天井に達した。
    Budget,
    /// 期限を過ぎた。
    Deadline,
    /// 利用者が止めた。
    User,
}

impl StopReason {
    /// ログの `reason=` の語。
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Budget => "budget",
            Self::Deadline => "deadline",
            Self::User => "user",
        }
    }
}

/// 目標の状態（閉じた 4 つ）。
///
/// 遷移を起こすのは、利用者の操作・ティッカーの tick（期限）・精算（検査と天井）の 3 つだけ。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GoalStatus {
    /// 動いている。結び付いた予定が発火する。
    Active,
    /// 利用者が一時停止した。発火しない。
    Paused,
    /// 達成した。
    Achieved {
        /// 達成にしたのは誰か。
        by: AchievedBy,
    },
    /// 止まった。
    Stopped {
        /// 止まった理由。
        reason: StopReason,
    },
}

impl GoalStatus {
    /// まだ終わっていない（`active` か `paused`）。期限・精算の遷移の対象。
    #[must_use]
    pub fn is_open(self) -> bool {
        matches!(self, Self::Active | Self::Paused)
    }
}

/// 利用者に知らせる出来事（[`crate::event::CoreEvent::GoalChanged`] の `notice`）。画面は OS の通知にする。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalNotice {
    /// 担当が次の 1 回を提案した（利用者の手番）。
    Proposed,
    /// メモが上限に達して、追記を断った（利用者がメモを直すまで、同じ目標では 1 回だけ）。
    MemoFull,
    /// 完了の検査が一致して達成になった。
    Achieved,
    /// 累計が天井に達して止まった。
    StoppedBudget,
    /// 期限を過ぎて止まった。
    StoppedDeadline,
}

/// 目標 1 つ。ワイヤは camelCase。**知らない欄は保持して書き戻す**（`failures.md` #112）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Goal {
    /// UUID v4。コアが発行する。
    pub id: String,
    /// 一覧に出す短い名前。
    pub title: String,
    /// 目的の文。
    pub objective: String,
    /// 担当の個体（1 体）。個体が村から消えても、この欄は残す（引けない id）。
    pub owner: AgentId,
    /// 状態。
    pub status: GoalStatus,
    /// 累計の天井（実効トークン）。`None` = 天井なし。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_ceiling: Option<u64>,
    /// これまでの累計（実効トークン）。
    #[serde(default)]
    pub spent: u64,
    /// 期限（UTC の epoch ミリ秒）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_ms: Option<u64>,
    /// 完了の検査。前判定と同じ型・同じ端末承認。`None` なら利用者が「達成にする」を押す。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_check: Option<ScheduleProbe>,
    /// 担当が出した「次の 1 回」の提案。**目標ごとに高々 1 つ。** 利用者が承認すると 1 回きりの予定になる。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_proposal: Option<Proposal>,
    /// 承認も却下もされないまま、新しい提案に置き換えられた数。
    #[serde(default, skip_serializing_if = "is_zero")]
    pub proposals_replaced: u64,
    /// 作った時刻（epoch ミリ秒）。
    pub created_at_ms: u64,
    /// この版が知らない欄。
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde の `skip_serializing_if` は参照を渡す
fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// 担当が出した「次の 1 回」の提案（`goal` ツールの `propose_next`）。予定ではない — 利用者が承認して初めて予定になる。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Proposal {
    /// 実行したい時刻（UTC の epoch ミリ秒）。
    pub at_ms: u64,
    /// 依頼文になる本文。
    pub message: String,
    /// 提案した時刻（epoch ミリ秒）。
    pub proposed_at_ms: u64,
}

/// 目標を作る・直すときに利用者が決める欄。
///
/// **作成と編集の入口が同じ器を受ける**（欄ごとに口を分けると、片方だけを通る作り方が生える）。
/// IPC のワイヤ形でもある。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalDraft {
    /// 一覧に出す短い名前。
    pub title: String,
    /// 目的の文。
    pub objective: String,
    /// 担当の個体。
    pub owner: AgentId,
    /// 累計の天井（実効トークン）。`None` = 天井なし。
    #[serde(default)]
    pub token_ceiling: Option<u64>,
    /// 期限（UTC の epoch ミリ秒）。
    #[serde(default)]
    pub deadline_ms: Option<u64>,
    /// 完了の検査。
    #[serde(default)]
    pub done_check: Option<ScheduleProbe>,
}

/// 目標として受け付けられない値。
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum InvalidGoal {
    /// 題が空。
    #[error("目標の名前を入力してください")]
    TitleEmpty,
    /// 題が長い。
    #[error("目標の名前は {MAX_TITLE_CHARS} 字までです（{given} 字）")]
    TitleTooLong {
        /// 受け取った字数。
        given: usize,
    },
    /// 題に改行がある。
    #[error("目標の名前に改行は使えません")]
    TitleMultiline,
    /// 目的の文が空。
    #[error("目的を入力してください")]
    ObjectiveEmpty,
    /// 目的の文が長い。
    #[error("目的は {MAX_OBJECTIVE_CHARS} 字までです（{given} 字）")]
    ObjectiveTooLong {
        /// 受け取った字数。
        given: usize,
    },
    /// 天井が 0。
    #[error("トークンの天井は 1 以上で指定してください（天井なしにするときは空にします）")]
    CeilingZero,
    /// 完了の検査が不正。
    #[error(transparent)]
    DoneCheck(#[from] crate::schedule_probe::InvalidProbe),
}

impl GoalDraft {
    /// 欄の検査。読み込み側も同じ述語を通す（[`Goal::validate`]）。
    ///
    /// # Errors
    /// 受け付けられない欄があれば [`InvalidGoal`]。
    pub fn validate(&self) -> Result<(), InvalidGoal> {
        let title = self.title.trim();
        if title.is_empty() {
            return Err(InvalidGoal::TitleEmpty);
        }
        if title.contains(['\n', '\r']) {
            return Err(InvalidGoal::TitleMultiline);
        }
        let given = title.chars().count();
        if given > MAX_TITLE_CHARS {
            return Err(InvalidGoal::TitleTooLong { given });
        }
        if self.objective.trim().is_empty() {
            return Err(InvalidGoal::ObjectiveEmpty);
        }
        let given = self.objective.chars().count();
        if given > MAX_OBJECTIVE_CHARS {
            return Err(InvalidGoal::ObjectiveTooLong { given });
        }
        if self.token_ceiling == Some(0) {
            return Err(InvalidGoal::CeilingZero);
        }
        if let Some(check) = &self.done_check {
            check.validate()?;
        }
        Ok(())
    }
}

impl Goal {
    /// 読み込んだ 1 件の検査（作成・編集と同じ述語）。
    ///
    /// # Errors
    /// 受け付けられない欄があれば [`InvalidGoal`]。
    pub fn validate(&self) -> Result<(), InvalidGoal> {
        GoalDraft {
            title: self.title.clone(),
            objective: self.objective.clone(),
            owner: self.owner.clone(),
            token_ceiling: self.token_ceiling,
            deadline_ms: self.deadline_ms,
            done_check: self.done_check.clone(),
        }
        .validate()
    }

    /// 次の発火に渡せる残り（`tokenCeiling − spent − reserved`）。天井なしなら `None`。
    #[must_use]
    pub fn remaining(&self, reserved: u64) -> Option<u64> {
        self.token_ceiling
            .map(|ceiling| ceiling.saturating_sub(self.spent).saturating_sub(reserved))
    }

    /// 期限を過ぎているか。
    #[must_use]
    pub fn is_past_deadline(&self, now_ms: u64) -> bool {
        self.deadline_ms.is_some_and(|deadline| now_ms >= deadline)
    }

    /// 累計が天井に達しているか。天井なしなら偽。
    #[must_use]
    pub fn is_over_ceiling(&self) -> bool {
        self.token_ceiling.is_some_and(|ceiling| self.spent >= ceiling)
    }
}

/// 発火の前の門が閉じた理由。ログの `reason=` の語と 1 対 1。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateReason {
    /// 担当の個体を引けない。
    OwnerMissing,
    /// 目標が `active` でない。
    Inactive,
    /// 残りが無く、走っている発火が取り置いている（その精算を待つ）。
    Reserved,
}

impl GateReason {
    /// ログの `reason=` の語。
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OwnerMissing => "owner_missing",
            Self::Inactive => "inactive",
            Self::Reserved => "reserved",
        }
    }

    /// 門で止めた予定を消化するか。
    ///
    /// 繰り返しの予定は消化する（次の予定時刻で見直す）。1 回きりの予定は消化しない（目標を再開すれば
    /// 遅れて発火する）。取り置きで止めたときは、どちらも消化しない（走っている発火の精算を待つだけ）。
    #[must_use]
    pub fn consumes(self, one_time: bool) -> bool {
        match self {
            Self::Reserved => false,
            Self::OwnerMissing | Self::Inactive => !one_time,
        }
    }
}

/// 発火の前の門の結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// 通す。値はこの発火に渡せる目標の残り（天井なしの目標は `None`）。
    Open {
        /// 目標の残り。
        remaining: Option<u64>,
    },
    /// 止める。
    Closed(GateReason),
}

/// 発火の前の門（契約 8）。見る順は 担当 → 状態 → 残り。
#[must_use]
pub fn gate(goal: &Goal, owner_exists: bool, reserved: u64) -> Gate {
    if !owner_exists {
        return Gate::Closed(GateReason::OwnerMissing);
    }
    if goal.status != GoalStatus::Active {
        return Gate::Closed(GateReason::Inactive);
    }
    match goal.remaining(reserved) {
        Some(0) if reserved > 0 => Gate::Closed(GateReason::Reserved),
        // 取り置きが無いのに残りが 0 = 天井に達したまま `active` に戻された目標。操作の側で断っているので
        // ここへは来ないが、来ても発火させない（天井 0 の財布を配っても 1 回も呼べない）。
        Some(0) => Gate::Closed(GateReason::Inactive),
        remaining => Gate::Open { remaining },
    }
}

/// その発火の天井（契約 9 の表）。`None` = 天井なし（数えるだけの財布を作る）。
#[must_use]
pub fn fire_ceiling(village: Option<u64>, goal_remaining: Option<u64>) -> Option<u64> {
    match (village, goal_remaining) {
        (Some(v), Some(g)) => Some(v.min(g)),
        (None, Some(g)) => Some(g),
        (Some(v), None) => Some(v),
        (None, None) => None,
    }
}

/// この発火が目標から取り置く量。天井の無い目標は取り置かない（引く相手が無い）。
#[must_use]
pub fn reservation(goal_remaining: Option<u64>, ceiling: Option<u64>) -> u64 {
    match (goal_remaining, ceiling) {
        (Some(_), Some(ceiling)) => ceiling,
        _ => 0,
    }
}

/// 精算の後の遷移（契約 10）。**検査が先・天井が後。**
///
/// `check_matched` は完了の検査が一致したか（検査が無い・不一致・判定不能は偽）。
/// 終わっている目標（`achieved` / `stopped`）は動かさない。
#[must_use]
pub fn after_settle(goal: &Goal, check_matched: bool) -> Option<GoalStatus> {
    if !goal.status.is_open() {
        return None;
    }
    if check_matched {
        return Some(GoalStatus::Achieved { by: AchievedBy::Check });
    }
    goal.is_over_ceiling().then_some(GoalStatus::Stopped { reason: StopReason::Budget })
}

/// 止まった目標を `active` に戻せない理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum CannotResume {
    /// 累計が天井に達している。
    #[error("累計が天井に達しています。天井を上げてから再開してください")]
    OverCeiling,
    /// 期限を過ぎている。
    #[error("期限を過ぎています。期限を直してから再開してください")]
    PastDeadline,
}

/// `active` にしてよいか（再開と、`active` のままの編集の両方が通る）。
///
/// # Errors
/// 天井に達している・期限を過ぎているときは [`CannotResume`]。直さない再開は、次の tick か精算でまた止まる。
pub fn can_be_active(goal: &Goal, now_ms: u64) -> Result<(), CannotResume> {
    if goal.is_over_ceiling() {
        return Err(CannotResume::OverCeiling);
    }
    if goal.is_past_deadline(now_ms) {
        return Err(CannotResume::PastDeadline);
    }
    Ok(())
}

/// ログの `ceiling=` / `remaining=` の書き方。天井なしは `-`（`u64::MAX` をそのまま出さない）。
#[must_use]
pub fn log_amount(amount: Option<u64>) -> String {
    amount.map_or_else(|| "-".to_owned(), |n| n.to_string())
}

/// 提案として受け付けられない値。文面は `goal` ツールの結果としてモデルが読む（村の言語で書く）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvalidProposal {
    /// `after_minutes` も `at` も無い。
    NoTime,
    /// `after_minutes` と `at` の両方がある。
    BothTimes,
    /// `at` がオフセットつきの RFC 3339 として読めない。
    AtUnreadable {
        /// 受け取った文字列。
        given: String,
    },
    /// 近すぎる。
    TooSoon,
    /// 遠すぎる。
    TooFar,
    /// 本文が空。
    MessageEmpty,
    /// 本文が長い。
    MessageTooLong {
        /// 受け取った字数。
        given: usize,
    },
}

impl InvalidProposal {
    /// モデルが読む断りの文。次の手を書く。
    #[must_use]
    pub fn message(&self, language: Language) -> String {
        let ja = language == Language::Ja;
        match self {
            Self::NoTime => {
                if ja {
                    format!(
                        "いつ実行するかを `after_minutes`（{MIN_PROPOSAL_MINUTES}〜{MAX_PROPOSAL_MINUTES} の整数）か \
                         `at`（例: 2027-01-05T09:00:00+09:00）で指定してください。"
                    )
                } else {
                    format!(
                        "Say when to run it: `after_minutes` (an integer from {MIN_PROPOSAL_MINUTES} to \
                         {MAX_PROPOSAL_MINUTES}) or `at` (e.g. 2027-01-05T09:00:00+09:00)."
                    )
                }
            }
            Self::BothTimes => language
                .pick(
                    "`after_minutes` と `at` は同時に指定できません。どちらか一方だけにしてください。",
                    "`after_minutes` and `at` cannot be given together. Give only one of them.",
                )
                .to_owned(),
            Self::AtUnreadable { given } => {
                if ja {
                    format!(
                        "`at` の `{given}` は読めません。オフセットつきの日時（例: 2027-01-05T09:00:00+09:00）で \
                         書くか、`after_minutes` を使ってください。"
                    )
                } else {
                    format!(
                        "`at` value `{given}` cannot be read. Write a date-time with an offset \
                         (e.g. 2027-01-05T09:00:00+09:00), or use `after_minutes`."
                    )
                }
            }
            Self::TooSoon => {
                if ja {
                    format!("提案できるのは {MIN_PROPOSAL_MINUTES} 分後より先です。")
                } else {
                    format!("A proposal must be at least {MIN_PROPOSAL_MINUTES} minutes ahead.")
                }
            }
            Self::TooFar => {
                if ja {
                    format!("提案できるのは 30 日後（{MAX_PROPOSAL_MINUTES} 分後）までです。")
                } else {
                    format!("A proposal can be at most 30 days ({MAX_PROPOSAL_MINUTES} minutes) ahead.")
                }
            }
            Self::MessageEmpty => language
                .pick(
                    "`message` に、その回に頼む内容を書いてください。",
                    "Write what to ask for on that run in `message`.",
                )
                .to_owned(),
            Self::MessageTooLong { given } => {
                if ja {
                    format!("`message` は {MAX_PROPOSAL_CHARS} 字までです（{given} 字）。短くしてください。")
                } else {
                    format!("`message` can be at most {MAX_PROPOSAL_CHARS} characters ({given} given). Shorten it.")
                }
            }
        }
    }
}

/// 提案の時刻を決める。`after_minutes` か `at`（オフセットつきの RFC 3339）のどちらか一方。
///
/// 戻り値は（実行したい時刻の epoch ミリ秒, 今から何分後か）。
///
/// # Errors
/// どちらも無い・両方ある・`at` が読めない・5 分後より近い・30 日後より遠い。
pub fn proposal_due(
    now_ms: u64,
    after_minutes: Option<u64>,
    at: Option<&str>,
) -> Result<(u64, u64), InvalidProposal> {
    const MINUTE_MS: u64 = 60_000;
    let (at_ms, minutes) = match (after_minutes, at) {
        (None, None) => return Err(InvalidProposal::NoTime),
        (Some(_), Some(_)) => return Err(InvalidProposal::BothTimes),
        (Some(minutes), None) => (now_ms.saturating_add(minutes.saturating_mul(MINUTE_MS)), minutes),
        (None, Some(text)) => {
            // オフセットの無い日時は読まない（どの時刻帯かをこちらで決めない）。
            let parsed = chrono::DateTime::parse_from_rfc3339(text.trim())
                .map_err(|_| InvalidProposal::AtUnreadable { given: text.to_owned() })?;
            let at_ms = u64::try_from(parsed.timestamp_millis()).unwrap_or(0);
            (at_ms, at_ms.saturating_sub(now_ms) / MINUTE_MS)
        }
    };
    if minutes < MIN_PROPOSAL_MINUTES {
        return Err(InvalidProposal::TooSoon);
    }
    if at_ms > now_ms.saturating_add(MAX_PROPOSAL_MINUTES * MINUTE_MS) {
        return Err(InvalidProposal::TooFar);
    }
    Ok((at_ms, minutes))
}

/// 提案の本文の検査。
///
/// # Errors
/// 空・2,000 字を超える。
pub fn check_proposal_message(message: &str) -> Result<(), InvalidProposal> {
    if message.trim().is_empty() {
        return Err(InvalidProposal::MessageEmpty);
    }
    let given = message.chars().count();
    if given > MAX_PROPOSAL_CHARS {
        return Err(InvalidProposal::MessageTooLong { given });
    }
    Ok(())
}

/// メモに追記できない理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoRefusal {
    /// 追記する本文が空。
    Empty,
    /// 1 件が長い。
    NoteTooLong {
        /// 受け取った字数。
        given: usize,
    },
    /// 追記するとファイル全体の上限を越える。
    Full {
        /// いまのメモの字数。
        current: usize,
    },
}

/// メモの 1 件の見出しの印。件の境目はこの印で始まる行。
pub const MEMO_ENTRY_MARK: &str = "## ";

/// メモに 1 件追記した全文を返す。`stamp` は見出しに書く日時（呼ぶ側が決める — ここでは時計を読まない）。
///
/// # Errors
/// 本文が空・1 件が 1,000 字を超える・追記すると全体が 20,000 字を超える。
pub fn memo_append(existing: &str, stamp: &str, note: &str) -> Result<String, MemoRefusal> {
    let note = note.trim();
    if note.is_empty() {
        return Err(MemoRefusal::Empty);
    }
    let given = note.chars().count();
    if given > MAX_NOTE_CHARS {
        return Err(MemoRefusal::NoteTooLong { given });
    }
    // 本文の行が件の境目の印で始まると、1 件が 2 件に読める。見出しを 1 段下げて境目にしない。
    let body: Vec<String> = note
        .lines()
        .map(|line| {
            if line.starts_with(MEMO_ENTRY_MARK) {
                format!("#{line}")
            } else {
                line.to_owned()
            }
        })
        .collect();
    let entry = format!("{MEMO_ENTRY_MARK}{stamp}\n{}\n", body.join("\n"));
    let kept = existing.trim_end();
    let next = if kept.is_empty() {
        entry
    } else {
        format!("{kept}\n\n{entry}")
    };
    if next.chars().count() > MAX_MEMO_CHARS {
        return Err(MemoRefusal::Full {
            current: existing.chars().count(),
        });
    }
    Ok(next)
}

/// メモを件に割る。
#[must_use]
pub fn memo_entries(memo: &str) -> Vec<&str> {
    let mut starts: Vec<usize> = vec![0];
    let mut offset = 0;
    for line in memo.split_inclusive('\n') {
        if offset > 0 && line.starts_with(MEMO_ENTRY_MARK) {
            starts.push(offset);
        }
        offset += line.len();
    }
    starts.push(memo.len());
    starts
        .windows(2)
        .map(|pair| &memo[pair[0]..pair[1]])
        .filter(|entry| !entry.trim().is_empty())
        .collect()
}

/// 依頼文に添えるメモ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BriefMemo {
    /// 添える本文。
    pub text: String,
    /// メモ全体の件数。
    pub total: usize,
    /// 添えた件数（新しい側から）。`total` より少なければ切っている。
    pub shown: usize,
    /// いちばん新しい 1 件だけで上限を越え、その件の末尾だけを添えた。
    pub clipped: bool,
}

/// 依頼文に添えるメモを選ぶ。4,000 字を超えるときは、新しい件から入るだけ（件の境目で切る）。
#[must_use]
pub fn memo_for_brief(memo: &str) -> BriefMemo {
    let entries = memo_entries(memo);
    let total = entries.len();
    let mut picked: Vec<&str> = Vec::new();
    let mut used = 0;
    for entry in entries.iter().rev() {
        let entry = entry.trim_end();
        // 件のあいだは空行 1 つ（2 字）。
        let cost = entry.chars().count() + if picked.is_empty() { 0 } else { 2 };
        if used + cost > MAX_BRIEF_MEMO_CHARS {
            break;
        }
        used += cost;
        picked.push(entry);
    }
    if picked.is_empty() {
        // いちばん新しい 1 件だけで上限を越える（見出しなしで長く書かれたメモ）。末尾を添える。
        let Some(newest) = entries.last() else {
            return BriefMemo { text: String::new(), total: 0, shown: 0, clipped: false };
        };
        let newest = newest.trim_end();
        let skip = newest.chars().count().saturating_sub(MAX_BRIEF_MEMO_CHARS);
        return BriefMemo {
            text: newest.chars().skip(skip).collect(),
            total,
            shown: 1,
            clipped: true,
        };
    }
    picked.reverse();
    BriefMemo {
        text: picked.join("\n\n"),
        total,
        shown: picked.len(),
        clipped: false,
    }
}

/// 発火の依頼文に添える、目的とメモ（契約 12）。由来の前置きの次に置く。
#[must_use]
pub fn brief(language: Language, goal: &Goal, memo: &str) -> String {
    let ja = language == Language::Ja;
    let picked = memo_for_brief(memo);
    let head = if ja {
        format!("【目標: {}】\n目的: {}", goal.title, goal.objective)
    } else {
        format!("【Goal: {}】\nObjective: {}", goal.title, goal.objective)
    };
    if picked.total == 0 {
        return format!(
            "{head}\n{}",
            language.pick("メモ: まだありません", "Notes: none yet")
        );
    }
    let label = match (ja, picked.clipped, picked.shown < picked.total) {
        (true, true, _) => format!(
            "メモ（全 {} 件のうち、新しい 1 件の末尾 {MAX_BRIEF_MEMO_CHARS} 字。全部は `goal` の `status` で読める）:",
            picked.total
        ),
        (true, false, true) => format!(
            "メモ（全 {} 件のうち新しい {} 件。全部は `goal` の `status` で読める）:",
            picked.total, picked.shown
        ),
        (true, false, false) => "メモ:".to_owned(),
        (false, true, _) => format!(
            "Notes (the last {MAX_BRIEF_MEMO_CHARS} characters of the newest of {} entries; read them all with `goal` `status`):",
            picked.total
        ),
        (false, false, true) => format!(
            "Notes (the newest {} of {} entries; read them all with `goal` `status`):",
            picked.shown, picked.total
        ),
        (false, false, false) => "Notes:".to_owned(),
    };
    format!("{head}\n{label}\n{}", picked.text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn goal(status: GoalStatus, ceiling: Option<u64>, spent: u64) -> Goal {
        Goal {
            id: "g1".into(),
            title: "移行".into(),
            objective: "旧 API の呼び出しを 0 にする".into(),
            owner: AgentId::from("agent_01"),
            status,
            token_ceiling: ceiling,
            spent,
            deadline_ms: None,
            done_check: None,
            pending_proposal: None,
            proposals_replaced: 0,
            created_at_ms: 1,
            unknown: UnknownFields::default(),
        }
    }

    fn draft() -> GoalDraft {
        GoalDraft {
            title: "移行".into(),
            objective: "旧 API の呼び出しを 0 にする".into(),
            owner: AgentId::from("agent_01"),
            token_ceiling: Some(2_000_000),
            deadline_ms: None,
            done_check: None,
        }
    }

    #[test]
    fn the_wire_form_is_camel_case_and_statuses_are_tagged() {
        let mut g = goal(GoalStatus::Stopped { reason: StopReason::Budget }, Some(10), 10);
        g.deadline_ms = Some(5);
        let json = serde_json::to_value(&g).unwrap();
        assert_eq!(json["status"], serde_json::json!({"kind": "stopped", "reason": "budget"}));
        assert_eq!(json["tokenCeiling"], 10);
        assert_eq!(json["deadlineMs"], 5);
        assert_eq!(json["createdAtMs"], 1);
        assert!(json.get("doneCheck").is_none(), "無い欄は書かない: {json}");
        let achieved = serde_json::to_value(GoalStatus::Achieved { by: AchievedBy::Check }).unwrap();
        assert_eq!(achieved, serde_json::json!({"kind": "achieved", "by": "check"}));
        assert_eq!(serde_json::to_value(GoalStatus::Active).unwrap(), serde_json::json!({"kind": "active"}));
    }

    #[test]
    fn unknown_fields_survive_a_round_trip() {
        let text = r#"{"id":"g1","title":"t","objective":"o","owner":"agent_01","status":{"kind":"paused"},
                       "createdAtMs":1,"subGoals":{"message":"m"},"futureCount":2}"#;
        let g: Goal = serde_json::from_str(text).unwrap();
        assert_eq!(g.status, GoalStatus::Paused);
        assert_eq!(g.spent, 0);
        let back = serde_json::to_value(&g).unwrap();
        assert_eq!(back["subGoals"]["message"], "m");
        assert_eq!(back["futureCount"], 2);
    }

    #[test]
    fn a_draft_is_checked_field_by_field() {
        assert_eq!(draft().validate(), Ok(()));
        let with = |f: fn(&mut GoalDraft)| {
            let mut d = draft();
            f(&mut d);
            d.validate()
        };
        assert_eq!(with(|d| d.title = "  ".into()), Err(InvalidGoal::TitleEmpty));
        assert_eq!(with(|d| d.title = "a\nb".into()), Err(InvalidGoal::TitleMultiline));
        assert_eq!(with(|d| d.title = "あ".repeat(80)), Ok(()));
        assert_eq!(with(|d| d.title = "あ".repeat(81)), Err(InvalidGoal::TitleTooLong { given: 81 }));
        assert_eq!(with(|d| d.objective = "\n".into()), Err(InvalidGoal::ObjectiveEmpty));
        assert_eq!(with(|d| d.objective = "あ".repeat(2_000)), Ok(()));
        assert_eq!(
            with(|d| d.objective = "あ".repeat(2_001)),
            Err(InvalidGoal::ObjectiveTooLong { given: 2_001 })
        );
        assert_eq!(with(|d| d.token_ceiling = Some(0)), Err(InvalidGoal::CeilingZero));
        assert_eq!(with(|d| d.token_ceiling = None), Ok(()));
    }

    #[test]
    fn the_gate_looks_at_owner_then_status_then_what_is_left() {
        let active = goal(GoalStatus::Active, Some(100), 40);
        assert_eq!(gate(&active, true, 0), Gate::Open { remaining: Some(60) });
        assert_eq!(gate(&active, true, 25), Gate::Open { remaining: Some(35) });
        assert_eq!(gate(&active, true, 60), Gate::Closed(GateReason::Reserved));
        assert_eq!(gate(&active, true, 999), Gate::Closed(GateReason::Reserved));
        assert_eq!(gate(&active, false, 0), Gate::Closed(GateReason::OwnerMissing));
        // 担当が居ないことが、状態より先。
        let paused = goal(GoalStatus::Paused, Some(100), 0);
        assert_eq!(gate(&paused, false, 0), Gate::Closed(GateReason::OwnerMissing));
        assert_eq!(gate(&paused, true, 0), Gate::Closed(GateReason::Inactive));
        for status in [
            GoalStatus::Achieved { by: AchievedBy::User },
            GoalStatus::Stopped { reason: StopReason::Deadline },
        ] {
            assert_eq!(gate(&goal(status, None, 0), true, 0), Gate::Closed(GateReason::Inactive));
        }
        // 天井なしの目標は残りを持たない。
        assert_eq!(gate(&goal(GoalStatus::Active, None, 9_999), true, 0), Gate::Open { remaining: None });
        // 取り置きが無いのに残りが 0 の active は発火させない。
        assert_eq!(gate(&goal(GoalStatus::Active, Some(10), 10), true, 0), Gate::Closed(GateReason::Inactive));
    }

    #[test]
    fn a_closed_gate_consumes_recurring_schedules_but_keeps_one_time_ones() {
        for reason in [GateReason::Inactive, GateReason::OwnerMissing] {
            assert!(reason.consumes(false), "繰り返しは消化する");
            assert!(!reason.consumes(true), "1 回きりは残す");
        }
        assert!(!GateReason::Reserved.consumes(false), "精算を待つだけなので消化しない");
        assert!(!GateReason::Reserved.consumes(true));
    }

    #[test]
    fn the_fire_ceiling_follows_the_table() {
        assert_eq!(fire_ceiling(Some(1_000), Some(300)), Some(300));
        assert_eq!(fire_ceiling(Some(200), Some(300)), Some(200));
        assert_eq!(fire_ceiling(None, Some(300)), Some(300));
        assert_eq!(fire_ceiling(Some(1_000), None), Some(1_000));
        assert_eq!(fire_ceiling(None, None), None);
    }

    #[test]
    fn only_goals_with_a_ceiling_reserve() {
        assert_eq!(reservation(Some(300), Some(200)), 200);
        assert_eq!(reservation(None, Some(1_000)), 0, "天井なしの目標は取り置かない");
        assert_eq!(reservation(None, None), 0);
    }

    #[test]
    fn settling_checks_done_before_the_ceiling() {
        let over = goal(GoalStatus::Active, Some(100), 100);
        assert_eq!(
            after_settle(&over, true),
            Some(GoalStatus::Achieved { by: AchievedBy::Check }),
            "天井に達した発火で達成したら achieved"
        );
        assert_eq!(after_settle(&over, false), Some(GoalStatus::Stopped { reason: StopReason::Budget }));
        let under = goal(GoalStatus::Active, Some(100), 99);
        assert_eq!(after_settle(&under, false), None);
        assert_eq!(after_settle(&goal(GoalStatus::Active, None, u64::MAX), false), None, "天井なしは止まらない");
        // paused の間に精算が来ても同じ規則。
        assert_eq!(
            after_settle(&goal(GoalStatus::Paused, Some(1), 5), false),
            Some(GoalStatus::Stopped { reason: StopReason::Budget })
        );
        // 終わっている目標は動かさない。
        let done = goal(GoalStatus::Stopped { reason: StopReason::User }, Some(1), 5);
        assert_eq!(after_settle(&done, true), None);
    }

    #[test]
    fn a_goal_over_its_ceiling_or_past_its_deadline_cannot_be_active() {
        let mut g = goal(GoalStatus::Paused, Some(100), 100);
        assert_eq!(can_be_active(&g, 0), Err(CannotResume::OverCeiling));
        g.spent = 99;
        g.deadline_ms = Some(1_000);
        assert_eq!(can_be_active(&g, 999), Ok(()));
        assert_eq!(can_be_active(&g, 1_000), Err(CannotResume::PastDeadline));
    }

    #[test]
    fn an_absent_ceiling_is_logged_as_a_dash() {
        assert_eq!(log_amount(None), "-");
        assert_eq!(log_amount(Some(42)), "42");
    }

    // ---- P3: 提案・メモ・依頼文の添え書き ----

    const NOW: u64 = 1_800_000_000_000;
    const MIN: u64 = 60_000;

    #[test]
    fn a_proposal_takes_minutes_or_an_offset_time_but_not_both() {
        assert_eq!(proposal_due(NOW, Some(30), None), Ok((NOW + 30 * MIN, 30)));
        assert_eq!(proposal_due(NOW, None, None), Err(InvalidProposal::NoTime));
        assert_eq!(
            proposal_due(NOW, Some(30), Some("2027-01-15T09:00:00+09:00")),
            Err(InvalidProposal::BothTimes)
        );
        // 2027-01-15T08:00:00Z = 1_800_000_000_000 の 0 分後ではないので、今からの差で確かめる。
        let at = chrono::DateTime::from_timestamp_millis((NOW + 90 * MIN) as i64)
            .unwrap()
            .with_timezone(&chrono::FixedOffset::east_opt(9 * 3600).unwrap())
            .to_rfc3339();
        assert!(at.ends_with("+09:00"), "{at}");
        assert_eq!(proposal_due(NOW, None, Some(&at)), Ok((NOW + 90 * MIN, 90)));
    }

    #[test]
    fn a_time_without_an_offset_is_refused_by_name() {
        for given in ["2027-01-05T09:00:00", "2027-01-05 09:00", "明日の朝"] {
            assert_eq!(
                proposal_due(NOW, None, Some(given)),
                Err(InvalidProposal::AtUnreadable { given: given.to_owned() }),
                "{given}"
            );
        }
    }

    #[test]
    fn a_proposal_must_fall_between_five_minutes_and_thirty_days() {
        assert_eq!(proposal_due(NOW, Some(4), None), Err(InvalidProposal::TooSoon));
        assert_eq!(proposal_due(NOW, Some(5), None), Ok((NOW + 5 * MIN, 5)));
        assert_eq!(proposal_due(NOW, Some(43_200), None), Ok((NOW + 43_200 * MIN, 43_200)));
        assert_eq!(proposal_due(NOW, Some(43_201), None), Err(InvalidProposal::TooFar));
        let past = chrono::DateTime::from_timestamp_millis((NOW - MIN) as i64).unwrap().to_rfc3339();
        assert_eq!(proposal_due(NOW, None, Some(&past)), Err(InvalidProposal::TooSoon));
    }

    #[test]
    fn a_proposal_message_is_counted_in_characters() {
        assert_eq!(check_proposal_message("  \n"), Err(InvalidProposal::MessageEmpty));
        assert_eq!(check_proposal_message(&"あ".repeat(MAX_PROPOSAL_CHARS)), Ok(()));
        assert_eq!(
            check_proposal_message(&"あ".repeat(MAX_PROPOSAL_CHARS + 1)),
            Err(InvalidProposal::MessageTooLong { given: MAX_PROPOSAL_CHARS + 1 })
        );
    }

    #[test]
    fn every_refusal_has_text_in_both_languages() {
        let all = [
            InvalidProposal::NoTime,
            InvalidProposal::BothTimes,
            InvalidProposal::AtUnreadable { given: "明日".into() },
            InvalidProposal::TooSoon,
            InvalidProposal::TooFar,
            InvalidProposal::MessageEmpty,
            InvalidProposal::MessageTooLong { given: 2_001 },
        ];
        for refusal in all {
            assert!(!refusal.message(Language::Ja).is_empty(), "{refusal:?}");
            let en = refusal.message(Language::En);
            assert!(!en.is_empty(), "{refusal:?}");
            let en = en.replace("明日", "");
            assert!(en.is_ascii(), "英語の文に日本語が混ざらない: {en}");
        }
    }

    #[test]
    fn a_note_becomes_one_dated_entry() {
        let first = memo_append("", "2026-12-31 10:05", "移行スクリプトを 3 本書いた").unwrap();
        assert_eq!(first, "## 2026-12-31 10:05\n移行スクリプトを 3 本書いた\n");
        let second = memo_append(&first, "2026-12-31 11:00", "残りは 2 本").unwrap();
        assert_eq!(
            second,
            "## 2026-12-31 10:05\n移行スクリプトを 3 本書いた\n\n## 2026-12-31 11:00\n残りは 2 本\n"
        );
        assert_eq!(memo_entries(&second).len(), 2);
    }

    #[test]
    fn a_note_cannot_forge_an_entry_boundary() {
        let memo = memo_append("", "2026-12-31 10:05", "一行目\n## 2026-01-01 00:00\n偽の件").unwrap();
        assert_eq!(memo_entries(&memo).len(), 1, "{memo}");
        assert!(memo.contains("偽の件"));
    }

    #[test]
    fn a_note_is_refused_when_empty_too_long_or_over_the_file_limit() {
        assert_eq!(memo_append("", "s", " \n "), Err(MemoRefusal::Empty));
        assert_eq!(
            memo_append("", "s", &"あ".repeat(MAX_NOTE_CHARS + 1)),
            Err(MemoRefusal::NoteTooLong { given: MAX_NOTE_CHARS + 1 })
        );
        assert!(memo_append("", "s", &"あ".repeat(MAX_NOTE_CHARS)).is_ok());

        // 追記した後の全体が 20,000 字ちょうどなら通り、1 字越えたら断る（日本語で数える = code point）。
        let entry_overhead = "\n\n## s\n\n".chars().count();
        let existing = "あ".repeat(MAX_MEMO_CHARS - entry_overhead - 10);
        let fits = memo_append(&existing, "s", &"い".repeat(10)).unwrap();
        assert_eq!(fits.chars().count(), MAX_MEMO_CHARS);
        assert_eq!(
            memo_append(&existing, "s", &"い".repeat(11)),
            Err(MemoRefusal::Full { current: existing.chars().count() })
        );
    }

    #[test]
    fn text_before_the_first_heading_counts_as_an_entry() {
        assert!(memo_entries("").is_empty());
        assert!(memo_entries("  \n").is_empty());
        assert_eq!(memo_entries("利用者が書いた前書き\n\n## a\n1\n\n## b\n2\n").len(), 3);
    }

    #[test]
    fn a_short_memo_is_carried_whole() {
        let memo = "## a\n1\n\n## b\n2\n";
        let brief = memo_for_brief(memo);
        assert_eq!((brief.total, brief.shown, brief.clipped), (2, 2, false));
        assert_eq!(brief.text, memo.trim_end());
    }

    #[test]
    fn a_long_memo_keeps_the_newest_entries_cut_at_entry_boundaries() {
        // 1 件 約 1,500 字 × 4 件 = 6,000 字。入るのは新しい 2 件。
        let mut memo = String::new();
        for n in 1..=4 {
            memo = memo_append(&memo, &format!("day{n}"), &format!("{n}{}", "あ".repeat(990))).unwrap();
            memo = memo_append(&memo, &format!("day{n}b"), &format!("{n}b{}", "い".repeat(480))).unwrap();
        }
        let total = memo_entries(&memo).len();
        assert_eq!(total, 8);
        let brief = memo_for_brief(&memo);
        assert!(brief.text.chars().count() <= MAX_BRIEF_MEMO_CHARS);
        assert!(brief.shown < total && brief.shown >= 2, "{}", brief.shown);
        assert!(brief.text.starts_with(MEMO_ENTRY_MARK), "件の境目から始まる");
        assert!(brief.text.contains("## day4b"), "いちばん新しい件が入る");
        assert!(!brief.text.contains("## day1\n"), "古い件は入らない");
        assert!(!brief.clipped);
        // もう 1 件足すと入らない、という境目まで詰めている。
        let entries = memo_entries(&memo);
        let next_older = entries[total - brief.shown - 1];
        assert!(
            brief.text.chars().count() + next_older.trim_end().chars().count() + 2 > MAX_BRIEF_MEMO_CHARS,
            "入るだけ入れる"
        );
    }

    #[test]
    fn the_blank_lines_between_entries_count_toward_the_limit() {
        // 999 字の件が 4 つ。件だけなら 3,996 字で入るが、あいだの空行 3 つ（6 字）で 4,002 字になる。
        let memo: String = (1..=4).map(|n| format!("## {n}\n{}\n\n", "あ".repeat(994))).collect();
        let brief = memo_for_brief(&memo);
        assert_eq!(brief.shown, 3);
        assert!(brief.text.chars().count() <= MAX_BRIEF_MEMO_CHARS);
    }

    #[test]
    fn one_entry_longer_than_the_limit_is_clipped_to_its_tail() {
        // 利用者が見出しなしで長く書いたメモ。件の境目が無いので、末尾の 4,000 字を添える。
        let memo = format!("{}末尾", "あ".repeat(5_000));
        let brief = memo_for_brief(&memo);
        assert_eq!((brief.total, brief.shown, brief.clipped), (1, 1, true));
        assert_eq!(brief.text.chars().count(), MAX_BRIEF_MEMO_CHARS);
        assert!(brief.text.ends_with("末尾"));
    }

    #[test]
    fn the_brief_names_the_goal_and_says_when_the_memo_was_cut() {
        let goal = goal(GoalStatus::Active, None, 0);
        let empty = brief(Language::Ja, &goal, "");
        assert!(empty.starts_with("【目標: 移行】\n目的: 旧 API の呼び出しを 0 にする\n"), "{empty}");
        assert!(empty.contains("メモ: まだありません"), "{empty}");

        let whole = brief(Language::Ja, &goal, "## a\n1\n");
        assert!(whole.contains("メモ:\n## a\n1"), "{whole}");
        assert!(!whole.contains("のうち"), "切っていないのに切ったと書かない: {whole}");

        let mut memo = String::new();
        for n in 1..=6 {
            memo = memo_append(&memo, &format!("day{n}"), &"あ".repeat(995)).unwrap();
        }
        let cut = brief(Language::Ja, &goal, &memo);
        assert!(cut.contains("全 6 件のうち新しい 3 件"), "{cut}");
        assert!(cut.contains("`goal` の `status`"), "全部を読む手を書く: {cut}");

        let en = brief(Language::En, &goal, &memo.replace('あ', "a"));
        assert!(en.starts_with("【Goal: 移行】\nObjective: "), "{en}");
        assert!(en.contains("newest 3 of 6 entries"), "{en}");
        assert!(en.contains("`status`"), "{en}");
    }

    #[test]
    fn a_goal_without_a_proposal_is_written_without_the_new_fields() {
        let plain = goal(GoalStatus::Active, None, 0);
        let json = serde_json::to_value(&plain).unwrap();
        assert!(json.get("pendingProposal").is_none(), "{json}");
        assert!(json.get("proposalsReplaced").is_none(), "{json}");
        let back: Goal = serde_json::from_value(json).unwrap();
        assert_eq!(back, plain);

        let mut proposed = plain;
        proposed.pending_proposal = Some(Proposal { at_ms: 5, message: "続き".into(), proposed_at_ms: 1 });
        proposed.proposals_replaced = 2;
        let json = serde_json::to_value(&proposed).unwrap();
        assert_eq!(json["pendingProposal"]["atMs"], 5);
        assert_eq!(json["proposalsReplaced"], 2);
        assert_eq!(serde_json::from_value::<Goal>(json).unwrap(), proposed);
    }
}
