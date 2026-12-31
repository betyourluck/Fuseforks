//! 1 依頼の因果のタイムライン（Spec 80 / `causal_timeline_contract`）。
//!
//! ターンの記録（`Record::Turn`）に「誰が誰を生んだか」とツールの区間を持たせ、1 枚の図に組む。
//! ここに住むのは型と純関数だけ — 封筒への配線は `orchestrator`、保存は `session_store`。
//!
//! **図の根は予算の根と別物**（凍結 2）。予算の根（`new_root_budget`）は天井と打ち切りの単位で、
//! 図の根は「利用者から見て 1 つの依頼」の単位。図の根を新しく作るのは利用者の発話・予定の発火・
//! 外部依頼の 3 つだけで、承認の続行・計画の承認・束ね・検収の再依頼は元の依頼の根を引き継ぐ。

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use crate::session_store::TurnRecord;

/// ターンがどう渡ってきたか（閉じた列挙 9 値。凍結 3 の表）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnVia {
    /// 図の根（利用者の発話・予定の発火・外部依頼）。
    Root,
    /// `ask_*` の委譲。
    Ask,
    /// `plan` の波。
    Plan,
    /// 束ねの検証役（Spec 53）。
    Verify,
    /// 判断役の中継（Spec 62）。
    Judge,
    /// 転送（`transfer_to_*`）。
    Handoff,
    /// 計画の承認の後の束ねの配送（Spec 43）。
    Bundle,
    /// 承認の続行（Spec 72）。
    Resume,
    /// 検収の再依頼（Spec 46）。
    Redeliver,
}

impl TurnVia {
    /// ログの `via=` の綴り（serde と同じ）。
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Root => "root",
            Self::Ask => "ask",
            Self::Plan => "plan",
            Self::Verify => "verify",
            Self::Judge => "judge",
            Self::Handoff => "handoff",
            Self::Bundle => "bundle",
            Self::Resume => "resume",
            Self::Redeliver => "redeliver",
        }
    }
}

/// 封筒が運ぶ図の因果（凍結 3）。ターンが終わると `TurnRecord` の 4 欄へ写す。
///
/// **プロセスの中の受信箱の 1 通の欄**で、プロンプトにも MCP の扉の応答にも入らない（凍結 12）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cause {
    /// 図の根のターンの id（= 根の受信の `AgentMessage.id`）。
    pub root: String,
    /// この 1 通を生んだターンの id。根では `None`。
    pub parent: Option<String>,
    /// 渡り方。
    pub via: TurnVia,
    /// `via` が Plan / Verify のとき、生んだターンの中で何番目の波か（1 始まり）。
    pub plan_wave: Option<u32>,
}

impl Cause {
    /// 図の根。`message_id` はその根の受信の `AgentMessage.id`。
    #[must_use]
    pub fn root(message_id: &str) -> Self {
        Self {
            root: message_id.to_owned(),
            parent: None,
            via: TurnVia::Root,
            plan_wave: None,
        }
    }
}

/// 送り手のターンの控え — 子の封筒を組むのに要る 2 つの id。
///
/// 続きの経路（計画の承認・承認の続行・検収の再依頼）は、送り手のターンが終わった後で
/// 子を生むので、これをメモリの状態に持って待つ（凍結 4）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnLink {
    /// 図の根のターンの id。
    pub root: String,
    /// 送り手のターンの id（その受信の `AgentMessage.id`）。
    pub turn: String,
    /// 送り手のターンが数えていた目標（Spec 92）。目標に結び付かない因果は `None`。
    ///
    /// 続きの経路は新しい財布を作るので、同じ目標に数えるにはここで運ぶしかない
    /// （ターンの中では財布 `BudgetPool::goal_id` が持つ。ターンが終わると財布は落ちる）。
    pub goal: Option<String>,
}

/// ツールの呼び出しが生んだ子のターンの id を集める器（凍結 6）。
///
/// 撒く経路（`plan` の波・判断役の撒き）は子を別タスクで配るので `Arc` で共有する。
pub type Spawned = Arc<Mutex<Vec<String>>>;

/// 1 通の封筒を組むときの由来（凍結 3）。封筒を組む 3 箇所はこれを**引数で受ける**。
///
/// 子の封筒では id が配送の中で振られる（`AgentMessage::new`）ので、`Cause` そのものではなく
/// 由来を受け取り、発話を作ったところで [`Origin::resolve`] する。
#[derive(Debug, Clone)]
pub enum Origin {
    /// 図の根。`root` はその発話自身の id になる。
    Root,
    /// 送り手のターンから渡る。
    Child {
        /// 送り手のターン。
        link: TurnLink,
        /// 渡り方。
        via: TurnVia,
        /// 波の番号（Plan / Verify のときだけ）。
        plan_wave: Option<u32>,
        /// 生んだ子の id を書き込む先。ツールの区間へ添える経路だけが持つ。
        spawned: Option<Spawned>,
    },
}

impl Origin {
    /// 送り手のターンから渡る由来（区間へ子を添えない経路）。
    #[must_use]
    pub fn child(link: TurnLink, via: TurnVia) -> Self {
        Self::Child {
            link,
            via,
            plan_wave: None,
            spawned: None,
        }
    }

    /// 渡り方（ログの `via=` の綴り）。
    #[must_use]
    pub fn via(&self) -> TurnVia {
        match self {
            Self::Root => TurnVia::Root,
            Self::Child { via, .. } => *via,
        }
    }

    /// 発話の id が決まったところで `Cause` に確定する。子なら、生んだ子の id を器へ書く。
    #[must_use]
    pub fn resolve(&self, message_id: &str) -> Cause {
        match self {
            Self::Root => Cause::root(message_id),
            Self::Child {
                link,
                via,
                plan_wave,
                spawned,
            } => {
                if let Some(spawned) = spawned {
                    spawned
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(message_id.to_owned());
                }
                Cause {
                    root: link.root.clone(),
                    parent: Some(link.turn.clone()),
                    via: *via,
                    plan_wave: *plan_wave,
                }
            }
        }
    }
}

/// ターンの中で子の由来を作る手元（送り手のターンの控え + 子を集める器）。
#[derive(Debug, Clone)]
pub struct Lineage {
    /// 送り手のターン。
    pub link: TurnLink,
    /// 生んだ子の id を集める器。続きの経路（ターンの外）では `None`。
    pub spawned: Option<Spawned>,
}

impl Lineage {
    /// ターンの外から子を生む経路（計画の承認・承認の続行・検収の再依頼）。子を区間へ添えない。
    #[must_use]
    pub fn detached(link: TurnLink) -> Self {
        Self {
            link,
            spawned: None,
        }
    }

    /// 子の由来。
    #[must_use]
    pub fn origin(&self, via: TurnVia, plan_wave: Option<u32>) -> Origin {
        Origin::Child {
            link: self.link.clone(),
            via,
            plan_wave,
            spawned: self.spawned.clone(),
        }
    }

    /// 器に溜まった子の id を取り出して空にする（ツール 1 本ごとに呼ぶ）。
    #[must_use]
    pub fn take_spawned(&self) -> Vec<String> {
        self.spawned.as_ref().map_or_else(Vec::new, |spawned| {
            std::mem::take(&mut *spawned.lock().unwrap_or_else(PoisonError::into_inner))
        })
    }
}

/// ツール 1 本の終わり方（閉じた列挙 4 値）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolSpanState {
    /// 走って `Ok` を返した。
    Ok,
    /// 走って `Err` を返したか、MCP の `isError` で失敗と申告された。
    Failed,
    /// RepeatGuard が止めた（走っていない）。
    Blocked,
    /// `run` が承認待ちを返した（Spec 72）。
    ApprovalPending,
}

/// ターンの中のツール 1 本の区間（凍結 6・7）。**引数・本文・理由は持たない。**
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolSpan {
    /// 登録されたツール名（MCP は `{server}__{tool}`。呼び出しの引数を含まない）。
    pub name: String,
    /// 何周目か（1 始まり）。
    pub round: u32,
    /// ターン開始からの経過。
    pub start_ms: u64,
    /// 実行時間（`tool:` 行の `elapsed_ms=` と同じ値）。
    pub elapsed_ms: u64,
    /// 終わり方。
    pub state: ToolSpanState,
    /// この呼び出しが生んだ子のターンの id。
    #[serde(default)]
    pub children: Vec<String>,
}

/// 1 ターンに残す区間の上限（凍結 7）。
pub const MAX_TOOL_SPANS: usize = 256;

/// 区間を上限へ収める（凍結 7）。**子を持つ区間を全部残し**、残りの枠を開始の早い順で埋める。
/// 戻りは（残した区間を開始順に、落とした数）。
#[must_use]
pub fn cap_spans(spans: Vec<ToolSpan>, limit: usize) -> (Vec<ToolSpan>, u32) {
    if spans.len() <= limit {
        return (spans, 0);
    }
    let total = spans.len();
    let mut indexed: Vec<(usize, ToolSpan)> = spans.into_iter().enumerate().collect();
    // 子を持つ区間が先、その中も外も開始の早い順（同じ時刻は元の並び）。
    indexed.sort_by_key(|(i, span)| (span.children.is_empty(), span.start_ms, *i));
    indexed.truncate(limit);
    indexed.sort_by_key(|(i, span)| (span.start_ms, *i));
    let kept: Vec<ToolSpan> = indexed.into_iter().map(|(_, span)| span).collect();
    let dropped = u32::try_from(total - kept.len()).unwrap_or(u32::MAX);
    (kept, dropped)
}

/// 図の 1 行。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineRow {
    /// ターンの記録。
    pub turn: TurnRecord,
    /// 字下げの段（根 = 0）。
    pub depth: u32,
    /// 親が見つからない・輪の中にしか居ないので根の直下に置いた。
    pub orphan: bool,
}

/// 1 つの根の図（純関数の出力）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Timeline {
    /// 図の根のターンの id。
    pub root_id: String,
    /// 深さ優先の並び。
    pub rows: Vec<TimelineRow>,
}

/// 1 つの根のターンを木に組む（凍結 9）。`turns` は `(seq, TurnRecord)` で、1 会話ぶん（凍結 10）。
///
/// - `rootId` が `root` のターンだけを集める（`rootId` の無い旧い記録は載らない）
/// - `parentId` で木を組み、**訪問済みの集合で輪を止める**
/// - 親が見つからない・輪の中にしか居ないターンは根の直下へ `orphan` の印付きで置く
/// - 兄弟は開始の早い順、同じ時刻は seq の順
#[must_use]
pub fn build_timeline(turns: &[(u64, TurnRecord)], root: &str) -> Timeline {
    let mut members: Vec<(u64, &TurnRecord)> = turns
        .iter()
        .filter(|(_, t)| t.root_id.as_deref() == Some(root))
        .map(|(seq, t)| (*seq, t))
        .collect();
    members.sort_by_key(|(seq, t)| (t.ts_ms, *seq));

    // 同じ id のターンが 2 件ある（壊れた記録）なら、先に始まったほうを id の持ち主にする。
    let mut by_id: HashMap<&str, usize> = HashMap::new();
    for (index, (_, t)) in members.iter().enumerate() {
        if let Some(id) = t.message_id.as_deref() {
            by_id.entry(id).or_insert(index);
        }
    }
    let mut children: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut tops: Vec<usize> = Vec::new();
    for (index, (_, t)) in members.iter().enumerate() {
        let parent = t
            .parent_id
            .as_deref()
            .and_then(|p| by_id.get(p).copied())
            .filter(|p| *p != index);
        match parent {
            Some(p) => children.entry(p).or_default().push(index),
            None => tops.push(index),
        }
    }

    let mut rows = Vec::with_capacity(members.len());
    let mut visited: HashSet<usize> = HashSet::new();
    let push_tree = |start: usize,
                         base: u32,
                         orphan: bool,
                         rows: &mut Vec<TimelineRow>,
                         visited: &mut HashSet<usize>| {
        // 明示のスタックで深さ優先（再帰しない — 壊れた記録で深い鎖になってもスタックを食わない）。
        let mut stack: Vec<(usize, u32, bool)> = vec![(start, base, orphan)];
        while let Some((index, depth, orphan)) = stack.pop() {
            if !visited.insert(index) {
                continue;
            }
            rows.push(TimelineRow {
                turn: members[index].1.clone(),
                depth,
                orphan,
            });
            if let Some(kids) = children.get(&index) {
                // 開始の早い子が先に出るよう、逆順に積む。
                for kid in kids.iter().rev() {
                    stack.push((*kid, depth + 1, false));
                }
            }
        }
    };

    // 根（id が `root` のターン）を先頭に、残りの「親なし」は根の直下へ。
    let root_index = by_id.get(root).copied();
    if let Some(root_index) = root_index {
        push_tree(root_index, 0, false, &mut rows, &mut visited);
    }
    for top in tops {
        if Some(top) != root_index {
            push_tree(top, 1, true, &mut rows, &mut visited);
        }
    }
    // 輪の中にしか居ない（どの親なしからも辿れない）ターンを拾う。
    for index in 0..members.len() {
        if !visited.contains(&index) {
            push_tree(index, 1, true, &mut rows, &mut visited);
        }
    }

    Timeline {
        root_id: root.to_owned(),
        rows,
    }
}

/// 図の 1 行に表示の値を添えたもの（IPC `causal_timeline` の行）。
///
/// **ターンの事実は記録から、表示に添えるものは今の村と単価表から**（Spec 80 Goal 3）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineRowView {
    /// ターンの記録。
    pub turn: TurnRecord,
    /// 字下げの段（根 = 0）。
    pub depth: u32,
    /// 親が見つからない・輪の中にしか居ないので根の直下に置いた。
    pub orphan: bool,
    /// 個体の表示名（消えた個体は id）。
    pub display_name: String,
    /// 実効トークン（`budget.rs` の重み。統計画面と同じ 1 実装）。
    pub effective: u64,
    /// およその金額（USD。Spec 41）。単価の無いモデルは `None`。
    pub cost_usd: Option<f64>,
}

/// IPC `causal_timeline` の戻り値。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineView {
    /// 図の根のターンの id。
    pub root_id: String,
    /// 深さ優先の並び。
    pub rows: Vec<TimelineRowView>,
}

/// 図に表示の値を添える。`name_of` は個体の表示名、`rates_of` はモデルの単価。
#[must_use]
pub fn decorate<N, R>(timeline: Timeline, name_of: N, rates_of: R) -> TimelineView
where
    N: Fn(&str) -> String,
    R: Fn(&str) -> Option<crate::pricing::Rates>,
{
    let rows = timeline
        .rows
        .into_iter()
        .map(|row| {
            let slice = crate::stats::slice_of(&row.turn);
            let cost_usd = rates_of(&row.turn.model)
                .as_ref()
                .and_then(crate::pricing::resolve)
                .map(|rates| crate::pricing::cost_of(&slice, &rates));
            TimelineRowView {
                display_name: name_of(&row.turn.agent_id),
                effective: slice.effective,
                cost_usd,
                depth: row.depth,
                orphan: row.orphan,
                turn: row.turn,
            }
        })
        .collect();
    TimelineView {
        root_id: timeline.root_id,
        rows,
    }
}

/// 会話の中の図の根 1 つ（IPC `causal_roots` の要素。凍結 11 の入口の材料）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CausalRoot {
    /// 根のターンの id（= 会話ペインの根の発話の id）。
    pub message_id: String,
    /// 根のターンの開始。
    pub ts_ms: u64,
    /// この根に属するターンの数（根を含む）。
    pub turns: u32,
    /// この根に属するターンの実効トークンの合計。
    pub effective: u64,
}

/// 1 会話の記録から図の根を並べる（開始の早い順）。根は `via = root` のターン。
#[must_use]
pub fn roots(turns: &[(u64, TurnRecord)]) -> Vec<CausalRoot> {
    let mut totals: HashMap<&str, (u32, u64)> = HashMap::new();
    for (_, turn) in turns {
        if let Some(root) = turn.root_id.as_deref() {
            let entry = totals.entry(root).or_default();
            entry.0 = entry.0.saturating_add(1);
            entry.1 = entry.1.saturating_add(crate::stats::slice_of(turn).effective);
        }
    }
    let mut out: Vec<(u64, CausalRoot)> = turns
        .iter()
        .filter(|(_, turn)| turn.via == Some(TurnVia::Root))
        .filter_map(|(seq, turn)| {
            let id = turn.message_id.as_deref()?;
            let (count, effective) = totals.get(id).copied().unwrap_or((1, 0));
            Some((
                *seq,
                CausalRoot {
                    message_id: id.to_owned(),
                    ts_ms: turn.ts_ms,
                    turns: count,
                    effective,
                },
            ))
        })
        .collect();
    out.sort_by_key(|(seq, root)| (root.ts_ms, *seq));
    out.into_iter().map(|(_, root)| root).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_store::TurnStop;

    fn turn(id: &str, parent: Option<&str>, ts: u64) -> TurnRecord {
        TurnRecord {
            agent_id: "agent".to_owned(),
            ts_ms: ts,
            hop: 0,
            rounds: 1,
            waves: 0,
            stop: TurnStop::Completed,
            prompt: 0,
            cached: 0,
            completion: 0,
            reasoning: 0,
            cache_write: 0,
            cache_write_1h: 0,
            model: "m".to_owned(),
            backend: "b".to_owned(),
            elapsed_ms: 10,
            message_id: Some(id.to_owned()),
            root_id: Some("r".to_owned()),
            parent_id: parent.map(str::to_owned),
            via: Some(if parent.is_some() { TurnVia::Ask } else { TurnVia::Root }),
            plan_wave: None,
            tools: Vec::new(),
            tools_dropped: 0,
            steered: Vec::new(),
            handed_to: Vec::new(),
            estimated_calls: 0,
        }
    }

    fn ids(timeline: &Timeline) -> Vec<(String, u32, bool)> {
        timeline
            .rows
            .iter()
            .map(|row| (row.turn.message_id.clone().unwrap(), row.depth, row.orphan))
            .collect()
    }

    fn span(start: u64, children: &[&str]) -> ToolSpan {
        ToolSpan {
            name: "t".to_owned(),
            round: 1,
            start_ms: start,
            elapsed_ms: 1,
            state: ToolSpanState::Ok,
            children: children.iter().map(|c| (*c).to_owned()).collect(),
        }
    }

    #[test]
    fn a_tree_is_depth_first_with_siblings_by_start() {
        let turns = vec![
            (1, turn("r", None, 0)),
            (2, turn("b", Some("r"), 20)),
            (3, turn("a", Some("r"), 10)),
            (4, turn("a1", Some("a"), 15)),
        ];
        let t = build_timeline(&turns, "r");
        assert_eq!(
            ids(&t),
            vec![
                ("r".into(), 0, false),
                ("a".into(), 1, false),
                ("a1".into(), 2, false),
                ("b".into(), 1, false),
            ]
        );
    }

    #[test]
    fn siblings_that_start_together_follow_the_record_order() {
        let turns = vec![
            (1, turn("r", None, 0)),
            (5, turn("y", Some("r"), 10)),
            (4, turn("x", Some("r"), 10)),
        ];
        let t = build_timeline(&turns, "r");
        assert_eq!(ids(&t)[1].0, "x");
        assert_eq!(ids(&t)[2].0, "y");
    }

    #[test]
    fn a_turn_whose_parent_is_missing_sits_under_the_root_as_an_orphan() {
        let turns = vec![(1, turn("r", None, 0)), (2, turn("lost", Some("gone"), 5))];
        let t = build_timeline(&turns, "r");
        assert_eq!(ids(&t), vec![("r".into(), 0, false), ("lost".into(), 1, true)]);
    }

    #[test]
    fn a_self_parent_and_a_two_cycle_terminate() {
        let turns = vec![
            (1, turn("r", None, 0)),
            (2, turn("self", Some("self"), 5)),
            (3, turn("p", Some("q"), 6)),
            (4, turn("q", Some("p"), 7)),
        ];
        let t = build_timeline(&turns, "r");
        let got = ids(&t);
        assert_eq!(got.len(), 4);
        assert_eq!(got[0], ("r".into(), 0, false));
        // 自分を親に持つ記録は親なし扱い、輪の 2 件は拾われて orphan の印が付く。
        assert!(got.iter().any(|(id, _, orphan)| id == "self" && *orphan));
        assert!(got.iter().filter(|(id, _, _)| id == "p" || id == "q").count() == 2);
    }

    #[test]
    fn records_of_other_roots_and_old_records_are_left_out() {
        let mut other = turn("o", None, 1);
        other.root_id = Some("other".to_owned());
        let mut old = turn("old", None, 2);
        old.root_id = None;
        let turns = vec![(1, turn("r", None, 0)), (2, other), (3, old)];
        assert_eq!(ids(&build_timeline(&turns, "r")), vec![("r".into(), 0, false)]);
    }

    #[test]
    fn capping_keeps_every_span_that_spawned_children() {
        let mut spans: Vec<ToolSpan> = (0..5).map(|i| span(i, &[])).collect();
        spans.push(span(100, &["child"]));
        let (kept, dropped) = cap_spans(spans, 3);
        assert_eq!(dropped, 3);
        assert_eq!(kept.len(), 3);
        assert_eq!(kept.last().unwrap().children, vec!["child".to_owned()]);
        assert_eq!(kept[0].start_ms, 0);
        assert_eq!(kept[1].start_ms, 1);
    }

    #[test]
    fn capping_under_the_limit_drops_nothing() {
        let spans = vec![span(0, &[]), span(1, &[])];
        let (kept, dropped) = cap_spans(spans.clone(), 256);
        assert_eq!((kept, dropped), (spans, 0));
    }

    #[test]
    fn roots_count_every_turn_under_them() {
        let mut other_root = turn("o", None, 50);
        other_root.root_id = Some("o".to_owned());
        let turns = vec![
            (1, turn("r", None, 0)),
            (2, turn("a", Some("r"), 10)),
            (3, other_root),
        ];
        let got = roots(&turns);
        assert_eq!(got.iter().map(|r| (r.message_id.as_str(), r.turns)).collect::<Vec<_>>(), vec![("r", 2), ("o", 1)]);
    }

    #[test]
    fn decorate_adds_names_and_leaves_cost_empty_without_rates() {
        let turns = vec![(1, turn("r", None, 0))];
        let view = decorate(build_timeline(&turns, "r"), |id| format!("name-{id}"), |_| None);
        assert_eq!(view.rows[0].display_name, "name-agent");
        assert_eq!(view.rows[0].cost_usd, None);
    }

    #[test]
    fn an_origin_writes_the_spawned_child_and_copies_the_link() {
        let lineage = Lineage {
            link: TurnLink {
                root: "r".to_owned(),
                turn: "t".to_owned(),
                goal: None,
            },
            spawned: Some(Arc::new(Mutex::new(Vec::new()))),
        };
        let cause = lineage.origin(TurnVia::Plan, Some(2)).resolve("c1");
        assert_eq!(
            cause,
            Cause {
                root: "r".to_owned(),
                parent: Some("t".to_owned()),
                via: TurnVia::Plan,
                plan_wave: Some(2),
            }
        );
        assert_eq!(lineage.take_spawned(), vec!["c1".to_owned()]);
        assert!(lineage.take_spawned().is_empty());
        assert_eq!(Origin::Root.resolve("m"), Cause::root("m"));
    }
}
