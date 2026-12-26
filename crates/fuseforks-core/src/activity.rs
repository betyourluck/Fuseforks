//! 作業状況の盤が読む、依頼ごとの進み具合の写し（Spec 88 / `activity_contract`）。
//!
//! 1 つの依頼（Spec 80 の図の根）に、そこから動いた全部のターンをぶら下げる。**走っている間も読める**
//! のがこの写しの役目で、終わったターンの内訳（時間の長さ・トークン・ツール）は
//! [`crate::causal`] の図が記録から組む。数字の置き場を 2 つ作らない。
//!
//! メモリだけに持つ。保存もログもしない。純データで、時刻は呼び出し側が渡す
//! （[`crate::plan::PlanWaveStore`] と同じ判断）。

use std::collections::{HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::causal::TurnVia;
use crate::model::{AgentId, AgentMessage, Endpoint};
use crate::session_store::{Record, TurnStop};

/// 盤が持つ依頼の上限（凍結 4）。
pub const ACTIVITY_CAPACITY: usize = 50;

/// 起動時に開いた会話の記録から埋める依頼の数（凍結 9）。
pub const ACTIVITY_SEED: usize = 20;

/// 依頼文の頭の長さ（文字数。凍結 7）。
const LABEL_CHARS: usize = 40;

/// `settle_turn` を通らずに抜けたターンの終わり方の code（失敗なら実際の code が入る）。
pub const NOT_SETTLED: &str = "TURN_NOT_SETTLED";

/// 依頼の出どころ。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityOrigin {
    /// 利用者の発話。
    User,
    /// 予定の発火（Spec 07）。
    Schedule,
    /// 外部依頼（Spec 25 の扉）。
    External,
}

/// 依頼の中のターン 1 本。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityTurn {
    /// このターンを始めた受信の `AgentMessage.id`。
    pub turn_id: String,
    /// 生んだターン。根では `None`。
    pub parent_id: Option<String>,
    /// ターンの主。
    pub agent_id: AgentId,
    /// 渡り方。
    pub via: TurnVia,
    /// `via` が Plan / Verify のとき、生んだターンの何番目の波か。
    pub plan_wave: Option<u32>,
    /// 始まった時刻（epoch ms）。
    pub started_at_ms: u64,
    /// 所要。走っている間は `None`。
    pub elapsed_ms: Option<u64>,
    /// 終わり方。走っている間は `None`。
    pub stop: Option<TurnStop>,
    /// 転送して終わったときの相手（[`crate::session_store::TurnRecord::handed_to`]）。
    pub handed_to: Vec<AgentId>,
}

/// 1 つの依頼。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityRequest {
    /// 図の根のターンの id。
    pub root_id: String,
    /// 根の会話。保存先の無い村では `None`。
    pub session_id: Option<String>,
    /// 出どころ。根のターンを知らないとき（押し出した後に続きが始まった・根の発話の記録が無い）は `None`。
    pub origin: Option<ActivityOrigin>,
    /// 依頼文の頭。本文の無い依頼（添付だけ）と、根のターンを知らないときは `None`。
    pub label: Option<String>,
    /// 最初のターンが始まった時刻（epoch ms）。
    pub started_at_ms: u64,
    /// 始まった順。
    pub turns: Vec<ActivityTurn>,
}

impl ActivityRequest {
    fn is_running(&self) -> bool {
        self.turns.iter().any(|turn| turn.stop.is_none())
    }

    /// 変わったターンを添えた知らせの形。依頼の欄を毎回添えるのは、受け手が最初の 1 通を
    /// 取りこぼしても列を作れるように。
    fn change(&self, turn: ActivityTurn) -> ActivityChange {
        ActivityChange {
            root_id: self.root_id.clone(),
            session_id: self.session_id.clone(),
            origin: self.origin,
            label: self.label.clone(),
            started_at_ms: self.started_at_ms,
            turn,
        }
    }
}

/// ターンが始まった・終わったときの 1 通（`CoreEvent::ActivityChanged` の中身）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityChange {
    /// 図の根のターンの id。
    pub root_id: String,
    /// 根の会話。
    pub session_id: Option<String>,
    /// 出どころ。
    pub origin: Option<ActivityOrigin>,
    /// 依頼文の頭。
    pub label: Option<String>,
    /// 最初のターンが始まった時刻。
    pub started_at_ms: u64,
    /// 変わったターン。
    pub turn: ActivityTurn,
}

/// 根の発話から、出どころと依頼文の頭を取る（凍結 7）。サーヴァントの発話は根にならないので `None`。
#[must_use]
pub fn describe(message: &AgentMessage) -> (Option<ActivityOrigin>, Option<String>) {
    let origin = match message.from {
        Endpoint::User => ActivityOrigin::User,
        Endpoint::System => ActivityOrigin::Schedule,
        Endpoint::External { .. } => ActivityOrigin::External,
        Endpoint::Agent { .. } => return (None, None),
    };
    // 予定の発話は、コアが前に 1 行（「【定期実行: …】」）を付けている。そのまま頭を取ると、
    // どの列も前置きだけになる。
    let body = match origin {
        ActivityOrigin::Schedule => message
            .content
            .split_once('\n')
            .map_or(message.content.as_str(), |(_, rest)| rest),
        _ => message.content.as_str(),
    };
    let label = body
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.chars().take(LABEL_CHARS).collect());
    (Some(origin), label)
}

/// 盤の写し。
#[derive(Debug, Default)]
pub struct ActivityStore {
    requests: VecDeque<ActivityRequest>,
}

impl ActivityStore {
    /// ターンの始まりを記録する。依頼がまだ無ければ作る。
    ///
    /// `root_message` は根のターンのときだけ渡す（出どころと依頼文の頭を取る）。`pinned` は確認待ちの
    /// 計画を持つ依頼で、上限でも押し出さない（凍結 4）。
    pub fn begin(
        &mut self,
        root_id: &str,
        session_id: Option<&str>,
        root_message: Option<&AgentMessage>,
        turn: ActivityTurn,
        pinned: &HashSet<String>,
    ) -> ActivityChange {
        let index = match self.requests.iter().position(|r| r.root_id == root_id) {
            Some(index) => index,
            None => {
                self.make_room(pinned);
                let (origin, label) = root_message.map_or((None, None), describe);
                self.requests.push_back(ActivityRequest {
                    root_id: root_id.to_owned(),
                    session_id: session_id.map(str::to_owned),
                    origin,
                    label,
                    started_at_ms: turn.started_at_ms,
                    turns: Vec::new(),
                });
                self.requests.len() - 1
            }
        };
        let request = &mut self.requests[index];
        match request.turns.iter_mut().find(|t| t.turn_id == turn.turn_id) {
            Some(existing) => *existing = turn.clone(),
            None => request.turns.push(turn.clone()),
        }
        request.change(turn)
    }

    /// ターンの終わりを記録する。知らないターンと、もう終わっているターンには何もしない
    /// （`settle_turn` が書いた終わり方を、受けの 1 箇所が上書きしない — 凍結 3）。
    pub fn finish(
        &mut self,
        root_id: &str,
        turn_id: &str,
        stop: TurnStop,
        elapsed_ms: u64,
        handed_to: Vec<AgentId>,
    ) -> Option<ActivityChange> {
        let request = self.requests.iter_mut().find(|r| r.root_id == root_id)?;
        let turn = request
            .turns
            .iter_mut()
            .find(|t| t.turn_id == turn_id && t.stop.is_none())?;
        turn.stop = Some(stop);
        turn.elapsed_ms = Some(elapsed_ms);
        turn.handed_to = handed_to;
        let turn = turn.clone();
        Some(request.change(turn))
    }

    /// 消した会話の依頼を外す（凍結 8 — 依頼文の頭を画面に残さない）。
    pub fn remove_session(&mut self, session_id: &str) {
        self.requests
            .retain(|r| r.session_id.as_deref() != Some(session_id));
    }

    /// 全部の依頼（古い順。走っているものも含む）。
    #[must_use]
    pub fn list(&self) -> Vec<ActivityRequest> {
        self.requests.iter().cloned().collect()
    }

    /// 起動時の読み戻しで始める（凍結 9）。
    #[must_use]
    pub fn seeded(requests: Vec<ActivityRequest>) -> Self {
        Self {
            requests: requests.into(),
        }
    }

    /// 1 件ぶん空ける。押し出すのは終わった依頼の古い方からで、走っている依頼と `pinned` は残す。
    /// 全部がそうなら上限を超えて持つ（凍結 4）。
    fn make_room(&mut self, pinned: &HashSet<String>) {
        while self.requests.len() >= ACTIVITY_CAPACITY {
            let Some(index) = self
                .requests
                .iter()
                .position(|r| !r.is_running() && !pinned.contains(&r.root_id))
            else {
                return;
            };
            self.requests.remove(index);
        }
    }
}

/// 1 会話の記録から、新しい順に `limit` 件の依頼を組む（凍結 9）。戻りは古い順。
///
/// `rootId` を持たない旧い記録は載らない。ターンの順は開始の早い順、同じ時刻は seq の順。
#[must_use]
pub fn from_records(session_id: &str, records: &[(u64, Record)], limit: usize) -> Vec<ActivityRequest> {
    let messages: HashMap<&str, &AgentMessage> = records
        .iter()
        .filter_map(|(_, record)| match record {
            Record::Message(message) => Some((message.id.as_str(), message.as_ref())),
            _ => None,
        })
        .collect();
    let mut turns: Vec<_> = records
        .iter()
        .filter_map(|(seq, record)| match record {
            Record::Turn(turn) => Some((turn.ts_ms, *seq, turn)),
            _ => None,
        })
        .collect();
    turns.sort_by_key(|(ts_ms, seq, _)| (*ts_ms, *seq));

    let mut requests: Vec<ActivityRequest> = Vec::new();
    let mut index_of: HashMap<&str, usize> = HashMap::new();
    for (_, _, record) in turns {
        let (Some(root_id), Some(turn_id), Some(via)) =
            (record.root_id.as_deref(), record.message_id.as_deref(), record.via)
        else {
            continue;
        };
        let index = *index_of.entry(root_id).or_insert_with(|| {
            let (origin, label) = messages.get(root_id).map_or((None, None), |m| describe(m));
            requests.push(ActivityRequest {
                root_id: root_id.to_owned(),
                session_id: Some(session_id.to_owned()),
                origin,
                label,
                started_at_ms: record.ts_ms,
                turns: Vec::new(),
            });
            requests.len() - 1
        });
        requests[index].turns.push(ActivityTurn {
            turn_id: turn_id.to_owned(),
            parent_id: record.parent_id.clone(),
            agent_id: AgentId::from(record.agent_id.as_str()),
            via,
            plan_wave: record.plan_wave,
            started_at_ms: record.ts_ms,
            elapsed_ms: Some(record.elapsed_ms),
            stop: Some(record.stop.clone()),
            handed_to: record.handed_to.iter().map(|id| AgentId::from(id.as_str())).collect(),
        });
    }
    let skip = requests.len().saturating_sub(limit);
    requests.split_off(skip)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(id: &str, at: u64) -> ActivityTurn {
        ActivityTurn {
            turn_id: id.to_owned(),
            parent_id: None,
            agent_id: AgentId::from("a"),
            via: TurnVia::Root,
            plan_wave: None,
            started_at_ms: at,
            elapsed_ms: None,
            stop: None,
            handed_to: Vec::new(),
        }
    }

    fn message(from: Endpoint, content: &str) -> AgentMessage {
        AgentMessage::new(from, Endpoint::Agent { id: AgentId::from("a") }, content.to_owned(), 0)
    }

    fn begin(store: &mut ActivityStore, id: &str, at: u64, pinned: &HashSet<String>) {
        store.begin(id, Some("s"), None, turn(id, at), pinned);
    }

    fn done(store: &mut ActivityStore, id: &str) {
        assert!(store.finish(id, id, TurnStop::Completed, 1, Vec::new()).is_some());
    }

    fn roots(store: &ActivityStore) -> Vec<String> {
        store.list().into_iter().map(|r| r.root_id).collect()
    }

    #[test]
    fn eviction_skips_running_and_pinned_requests() {
        let mut store = ActivityStore::default();
        let pinned = HashSet::from(["r1".to_owned()]);
        for i in 0..ACTIVITY_CAPACITY {
            begin(&mut store, &format!("r{i}"), i as u64, &pinned);
            // r0 は走ったまま、r1 は確認待ちの計画を持つ。
            if i != 0 {
                done(&mut store, &format!("r{i}"));
            }
        }
        begin(&mut store, "new", 100, &pinned);
        let left = roots(&store);
        assert_eq!(left.len(), ACTIVITY_CAPACITY);
        assert_eq!(&left[..3], ["r0", "r1", "r3"], "押し出されたのは終わった中で最も古い r2");
    }

    #[test]
    fn the_board_grows_past_the_limit_when_everything_is_running() {
        let mut store = ActivityStore::default();
        for i in 0..=ACTIVITY_CAPACITY {
            begin(&mut store, &format!("r{i}"), i as u64, &HashSet::new());
        }
        assert_eq!(store.list().len(), ACTIVITY_CAPACITY + 1);
    }

    #[test]
    fn the_first_ending_wins() {
        let mut store = ActivityStore::default();
        begin(&mut store, "r", 0, &HashSet::new());
        let change = store
            .finish("r", "r", TurnStop::Interrupted, 7, vec![AgentId::from("b")])
            .unwrap();
        assert_eq!(change.turn.stop, Some(TurnStop::Interrupted));
        // 受けの 1 箇所が後から来ても、書き換えも知らせもしない。
        let late = TurnStop::Failed { code: NOT_SETTLED.to_owned() };
        assert!(store.finish("r", "r", late, 9, Vec::new()).is_none());
        let kept = &store.list()[0].turns[0];
        assert_eq!((kept.elapsed_ms, kept.stop.clone()), (Some(7), Some(TurnStop::Interrupted)));
        assert_eq!(kept.handed_to, vec![AgentId::from("b")]);
        assert!(store.finish("none", "none", TurnStop::Completed, 1, Vec::new()).is_none());
    }

    #[test]
    fn a_child_turn_joins_its_request_and_keeps_the_start() {
        let mut store = ActivityStore::default();
        let root = message(Endpoint::User, "調べて");
        store.begin("r", Some("s"), Some(&root), turn("r", 10), &HashSet::new());
        let child = ActivityTurn {
            parent_id: Some("r".to_owned()),
            via: TurnVia::Ask,
            ..turn("c", 20)
        };
        let change = store.begin("r", Some("s"), None, child, &HashSet::new());
        assert_eq!((change.started_at_ms, change.label.as_deref()), (10, Some("調べて")));
        assert_eq!(change.turn.turn_id, "c");
        let list = store.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].turns.len(), 2);
    }

    #[test]
    fn the_label_is_forty_characters_of_what_the_person_wrote() {
        let long = "あ".repeat(50);
        let (origin, label) = describe(&message(Endpoint::User, &format!("\n  {long}\n二行目")));
        assert_eq!(origin, Some(ActivityOrigin::User));
        assert_eq!(label, Some("あ".repeat(40)));
        // 予定はコアが付けた 1 行を飛ばす。
        let (origin, label) = describe(&message(Endpoint::System, "【定期実行: 毎日 9:00】\n鐘を鳴らして"));
        assert_eq!(origin, Some(ActivityOrigin::Schedule));
        assert_eq!(label.as_deref(), Some("鐘を鳴らして"));
        // 利用者が【】で書き始めた文は飛ばさない。
        let (_, label) = describe(&message(Endpoint::User, "【至急】\n見て"));
        assert_eq!(label.as_deref(), Some("【至急】"));
        assert_eq!(describe(&message(Endpoint::User, "")).1, None);
        let agent = Endpoint::Agent { id: AgentId::from("b") };
        assert_eq!(describe(&message(agent, "x")), (None, None));
    }

    #[test]
    fn deleting_a_session_removes_its_requests() {
        let mut store = ActivityStore::default();
        store.begin("r1", Some("s1"), None, turn("r1", 0), &HashSet::new());
        store.begin("r2", Some("s2"), None, turn("r2", 1), &HashSet::new());
        store.begin("r3", None, None, turn("r3", 2), &HashSet::new());
        store.remove_session("s1");
        assert_eq!(roots(&store), ["r2", "r3"]);
    }
}
