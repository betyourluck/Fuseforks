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

/// 題の上限（文字数）。
pub const MAX_TITLE_CHARS: usize = 80;
/// 目的の文の上限（文字数）。
pub const MAX_OBJECTIVE_CHARS: usize = 2_000;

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
    /// 作った時刻（epoch ミリ秒）。
    pub created_at_ms: u64,
    /// この版が知らない欄。
    #[serde(flatten)]
    pub unknown: UnknownFields,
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
                       "createdAtMs":1,"pendingProposal":{"message":"m"},"proposalsReplaced":2}"#;
        let g: Goal = serde_json::from_str(text).unwrap();
        assert_eq!(g.status, GoalStatus::Paused);
        assert_eq!(g.spent, 0);
        let back = serde_json::to_value(&g).unwrap();
        assert_eq!(back["pendingProposal"]["message"], "m");
        assert_eq!(back["proposalsReplaced"], 2);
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
}
