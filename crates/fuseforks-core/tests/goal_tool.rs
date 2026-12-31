//! `goal` ツール・提案の承認・メモ・依頼文の添え書き（Spec 92 P3・契約 12〜16）。
//!
//! 台本のバックエンドは、`goal` が提示されていて台本に 1 手あれば、その手を 1 回だけ呼ぶ。
//! ツールの結果を受け取った周と、台本が空の周は本文で終える。送られた要求は全部控える。

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fuseforks_core::goal::{Goal, GoalDraft, GoalStatus, MAX_MEMO_CHARS};
use fuseforks_core::llm::{ChatRequest, ChatResponse, Finish, LlmBackend, LlmError, Role, ToolCall, Usage};
use fuseforks_core::model::{AgentId, AgentSpec, ModelTemplate};
use fuseforks_core::schedule::{Recurrence, ScheduleOptions};
use fuseforks_core::schedule_probe::SessionMode;
use fuseforks_core::{ConfigStore, FixedBackendFactory, InMemorySecretStore, Orchestrator, OrchestratorConfig};
use serde_json::{Value, json};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "fuseforks-goal-tool-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct Recorder {
    steps: Mutex<VecDeque<Value>>,
    requests: Mutex<Vec<ChatRequest>>,
    /// 本文で終えた回数（= 終わったターンの数）。
    finished: AtomicUsize,
}

fn response(text: &str, tool_calls: Vec<ToolCall>) -> ChatResponse {
    ChatResponse {
        text: Some(text.to_owned()),
        finish: if tool_calls.is_empty() { Finish::Stop } else { Finish::ToolUse },
        tool_calls,
        usage: Usage {
            prompt: 10,
            completion: 2,
            cache_read: 0,
            cache_write: 0,
            cache_write_1h: 0,
            reasoning: 0,
        },
        grounding: Default::default(),
        reasoning_summary: Vec::new(),
        replay: None,
    }
}

#[async_trait::async_trait]
impl LlmBackend for Recorder {
    fn name(&self) -> &str {
        "recorder"
    }

    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        self.requests.lock().unwrap().push(req.clone());
        let after_tool = req.messages.last().is_some_and(|m| m.role == Role::Tool);
        let offered = req.tools.iter().any(|t| t.name == "goal");
        if !after_tool
            && offered
            && let Some(args) = self.steps.lock().unwrap().pop_front()
        {
            return Ok(response(
                "",
                vec![ToolCall {
                    id: "call_1".into(),
                    name: "goal".into(),
                    args,
                    extra: None,
                }],
            ));
        }
        self.finished.fetch_add(1, Ordering::SeqCst);
        Ok(response("終わりました", Vec::new()))
    }
}

impl Recorder {
    fn requests(&self) -> Vec<ChatRequest> {
        self.requests.lock().unwrap().clone()
    }

    /// 終わったターンが `n` 本になるまで待つ。
    async fn finished(&self, n: usize) {
        for _ in 0..500 {
            if self.finished.load(Ordering::SeqCst) >= n {
                // ターンの後始末（履歴・記録）が済むのを少し待つ。
                tokio::time::sleep(Duration::from_millis(120)).await;
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("ターンが終わりません（終わった数 {}）", self.finished.load(Ordering::SeqCst));
    }
}

fn owner() -> AgentId {
    AgentId::from("agent_01")
}

fn other() -> AgentId {
    AgentId::from("agent_02")
}

async fn boot(dir: &TempDir, backend: Arc<Recorder>) -> Orchestrator {
    Orchestrator::bootstrap(
        ConfigStore::new(&dir.0),
        Arc::new(FixedBackendFactory::new(backend as Arc<dyn LlmBackend>)),
        Arc::new(InMemorySecretStore::new()),
        OrchestratorConfig {
            schedule_interval: Duration::from_secs(3600),
            ..OrchestratorConfig::default()
        },
    )
    .await
    .expect("bootstrap できること")
}

/// 担当（agent_01）と、もう 1 体（agent_02）。
async fn village(dir: &TempDir, backend: Arc<Recorder>) -> Orchestrator {
    let orchestrator = boot(dir, backend).await;
    orchestrator.set_language(fuseforks_core::world::Language::Ja).await.unwrap();
    orchestrator
        .upsert_template(ModelTemplate::new("tpl", "既定", "mock-model"))
        .await
        .unwrap();
    orchestrator.set_token_budget(None).await.unwrap();
    for (id, name) in [(owner(), "担当"), (other(), "ほか")] {
        orchestrator.create_agent(AgentSpec::new(id.clone(), name, "tpl")).await.unwrap();
        orchestrator.start_agent(&id).await.unwrap();
    }
    orchestrator
}

async fn new_goal(orchestrator: &Orchestrator, title: &str) -> Goal {
    orchestrator
        .create_goal(GoalDraft {
            title: title.into(),
            objective: "旧 API の呼び出しを 0 にする".into(),
            owner: owner(),
            token_ceiling: Some(2_000_000),
            deadline_ms: None,
            done_check: None,
        })
        .await
        .unwrap()
}

async fn find(orchestrator: &Orchestrator, id: &str) -> Goal {
    orchestrator.goals().await.into_iter().find(|g| g.id == id).unwrap()
}

/// `to` へ 1 通送り、そのターンが終わるまで待つ。そのターンで送られた要求を返す。
async fn turn(orchestrator: &Orchestrator, backend: &Recorder, to: &AgentId) -> Vec<ChatRequest> {
    let before = backend.requests().len();
    let done = backend.finished.load(Ordering::SeqCst);
    orchestrator.send_user_message(to, "進めて").await.unwrap();
    backend.finished(done + 1).await;
    backend.requests().split_off(before)
}

/// 担当に `goal` を 1 回呼ばせ、ツールの結果（モデルが読む本文）を返す。
async fn goal_call(orchestrator: &Orchestrator, backend: &Recorder, args: Value) -> String {
    backend.steps.lock().unwrap().push_back(args);
    let requests = turn(orchestrator, backend, &owner()).await;
    assert!(
        backend.steps.lock().unwrap().is_empty(),
        "`goal` が提示されていないので呼べませんでした"
    );
    requests
        .iter()
        .flat_map(|r| r.messages.iter())
        .rev()
        .find(|m| m.role == Role::Tool)
        .map(|m| m.content.clone())
        .expect("ツールの結果が次の周に渡る")
}

/// `minutes` 分後の時刻で tick を回し、発火したターンが終わるまで待つ。そのターンで送られた要求を返す。
async fn fire(orchestrator: &Orchestrator, backend: &Recorder, minutes: i64) -> Vec<ChatRequest> {
    let done = backend.finished.load(Ordering::SeqCst);
    let seen = backend.requests().len();
    orchestrator
        .run_schedule_tick(chrono::Local::now() + chrono::TimeDelta::minutes(minutes))
        .await;
    backend.finished(done + 1).await;
    backend.requests().split_off(seen)
}

fn offers_goal(requests: &[ChatRequest]) -> bool {
    requests.iter().any(|r| r.tools.iter().any(|t| t.name == "goal"))
}

#[tokio::test]
async fn the_tool_is_offered_only_to_the_owner_of_an_open_goal() {
    let dir = TempDir::new("offer");
    let backend = Arc::new(Recorder::default());
    let orchestrator = village(&dir, Arc::clone(&backend)).await;

    // 目標が無い村では、誰にも出ない。
    assert!(!offers_goal(&turn(&orchestrator, &backend, &owner()).await));

    let goal = new_goal(&orchestrator, "移行").await;
    let requests = turn(&orchestrator, &backend, &owner()).await;
    assert!(offers_goal(&requests), "担当には出る");
    let spec = requests[0].tools.iter().find(|t| t.name == "goal").unwrap();
    assert!(spec.description.contains("propose_next"), "いつ呼ぶかを書く: {}", spec.description);
    assert!(
        spec.parameters["properties"].get("reason").is_none(),
        "理由欄は付けない: {}",
        spec.parameters
    );
    assert_eq!(spec.parameters["properties"]["op"]["enum"], json!(["status", "note", "propose_next"]));
    assert!(!offers_goal(&turn(&orchestrator, &backend, &other()).await), "担当でない個体には出ない");

    // 一時停止中は出る。終わった目標だけの個体には出ない。
    orchestrator.pause_goal(&goal.id).await.unwrap();
    assert!(offers_goal(&turn(&orchestrator, &backend, &owner()).await));
    orchestrator.achieve_goal(&goal.id).await.unwrap();
    assert!(!offers_goal(&turn(&orchestrator, &backend, &owner()).await));
}

#[tokio::test]
async fn status_reads_the_objective_the_numbers_and_the_whole_memo() {
    let dir = TempDir::new("status");
    let backend = Arc::new(Recorder::default());
    let orchestrator = village(&dir, Arc::clone(&backend)).await;
    let goal = new_goal(&orchestrator, "移行").await;
    orchestrator
        .set_goal_memo(&goal.id, "## 2026-12-30 09:00\nスクリプトを 3 本書いた\n".into())
        .await
        .unwrap();
    assert_eq!(
        orchestrator.goal_memo(&goal.id).await.unwrap(),
        "## 2026-12-30 09:00\nスクリプトを 3 本書いた\n"
    );

    let text = goal_call(&orchestrator, &backend, json!({ "op": "status" })).await;
    for needle in ["移行", &goal.id, "旧 API の呼び出しを 0 にする", "2000000", "スクリプトを 3 本書いた"] {
        assert!(text.contains(needle), "`{needle}` が無い: {text}");
    }
}

#[tokio::test]
async fn with_two_goals_status_lists_them_and_writing_asks_which() {
    let dir = TempDir::new("two");
    let backend = Arc::new(Recorder::default());
    let orchestrator = village(&dir, Arc::clone(&backend)).await;
    let first = new_goal(&orchestrator, "移行").await;
    let second = new_goal(&orchestrator, "監視").await;

    let list = goal_call(&orchestrator, &backend, json!({ "op": "status" })).await;
    assert!(list.contains(&first.id) && list.contains(&second.id), "{list}");
    assert!(list.contains("移行") && list.contains("監視"), "{list}");
    assert!(!list.contains("旧 API"), "一覧では目的まで出さない: {list}");

    let refused = goal_call(&orchestrator, &backend, json!({ "op": "note", "text": "進んだ" })).await;
    assert!(refused.contains("goal_id") && refused.contains(&second.id), "{refused}");
    assert_eq!(orchestrator.goal_memo(&first.id).await.unwrap(), "");
    assert_eq!(orchestrator.goal_memo(&second.id).await.unwrap(), "");

    let refused = goal_call(
        &orchestrator,
        &backend,
        json!({ "op": "propose_next", "after_minutes": 30, "message": "続き" }),
    )
    .await;
    assert!(refused.contains("goal_id"), "{refused}");
    assert!(find(&orchestrator, &first.id).await.pending_proposal.is_none());

    goal_call(&orchestrator, &backend, json!({ "op": "note", "goal_id": second.id, "text": "監視を足した" })).await;
    assert_eq!(orchestrator.goal_memo(&first.id).await.unwrap(), "");
    assert!(orchestrator.goal_memo(&second.id).await.unwrap().contains("監視を足した"));

    // 担当していない目標の id は断る。
    let foreign = goal_call(&orchestrator, &backend, json!({ "op": "status", "goal_id": "no-such-goal" })).await;
    assert!(foreign.contains("no-such-goal") && foreign.contains(&first.id), "選べる目標を添える: {foreign}");
    assert!(!foreign.contains("旧 API"), "別の目標の中身を返さない: {foreign}");
}

#[tokio::test]
async fn note_appends_an_entry_and_stops_at_the_file_limit() {
    let dir = TempDir::new("note");
    let backend = Arc::new(Recorder::default());
    let orchestrator = village(&dir, Arc::clone(&backend)).await;
    let goal = new_goal(&orchestrator, "移行").await;

    let ok = goal_call(&orchestrator, &backend, json!({ "op": "note", "text": "スクリプトを 3 本書いた" })).await;
    assert!(ok.contains("1 件"), "{ok}");
    goal_call(&orchestrator, &backend, json!({ "op": "note", "text": "残りは 2 本" })).await;
    let memo = orchestrator.goal_memo(&goal.id).await.unwrap();
    assert_eq!(memo.matches("\n## ").count() + usize::from(memo.starts_with("## ")), 2, "{memo}");
    assert!(memo.find("スクリプトを 3 本書いた").unwrap() < memo.find("残りは 2 本").unwrap());
    assert_eq!(
        std::fs::read_to_string(dir.0.join("goals").join(format!("{}.md", goal.id))).unwrap(),
        memo,
        "置き場は goals/<id>.md"
    );

    // 上限の手前まで利用者が埋める → 追記は断られ、メモは変わらない。
    let full = "あ".repeat(MAX_MEMO_CHARS - 5);
    orchestrator.set_goal_memo(&goal.id, full.clone()).await.unwrap();
    let refused = goal_call(&orchestrator, &backend, json!({ "op": "note", "text": "入らない 1 件" })).await;
    assert!(refused.contains("いっぱい"), "{refused}");
    assert!(refused.contains("利用者"), "次の手を書く: {refused}");
    assert_eq!(orchestrator.goal_memo(&goal.id).await.unwrap(), full);

    // 利用者の編集も同じ上限。
    let too_long = orchestrator.set_goal_memo(&goal.id, "あ".repeat(MAX_MEMO_CHARS + 1)).await;
    assert!(too_long.is_err());
    assert_eq!(orchestrator.goal_memo(&goal.id).await.unwrap(), full);
}

#[tokio::test]
async fn a_proposal_becomes_a_one_time_schedule_only_after_approval() {
    let dir = TempDir::new("approve");
    let backend = Arc::new(Recorder::default());
    let orchestrator = village(&dir, Arc::clone(&backend)).await;
    let goal = new_goal(&orchestrator, "移行").await;

    let before = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap();
    let text = goal_call(
        &orchestrator,
        &backend,
        json!({ "op": "propose_next", "after_minutes": 30, "message": "残りの 2 本を移す" }),
    )
    .await;
    assert!(text.contains("承認"), "承認されるまで予定にならないと書く: {text}");
    let proposal = find(&orchestrator, &goal.id).await.pending_proposal.expect("提案が残る");
    assert_eq!(proposal.message, "残りの 2 本を移す");
    assert!(proposal.at_ms >= before + 30 * 60_000 && proposal.at_ms <= before + 31 * 60_000);
    assert!(orchestrator.schedules().await.is_empty(), "承認の前は予定にならない");

    let task = orchestrator.approve_goal_proposal(&goal.id, false).await.unwrap();
    assert_eq!(task.recurrence, Recurrence::Once { at_ms: proposal.at_ms });
    assert_eq!(task.to, owner());
    assert_eq!(task.message, "残りの 2 本を移す");
    assert_eq!(task.goal_id.as_deref(), Some(goal.id.as_str()));
    assert_eq!(task.session_mode, SessionMode::Fresh);
    assert!(task.enabled && !task.auto_approve_plans && !task.summarize_after);
    assert!(task.probe.is_none() && task.acceptance.is_none());
    assert_eq!(orchestrator.schedules().await, vec![task]);
    assert!(find(&orchestrator, &goal.id).await.pending_proposal.is_none(), "承認で提案は消える");
    assert!(orchestrator.approve_goal_proposal(&goal.id, false).await.is_err(), "提案が無ければ断る");

    // その時刻に発火し、提案の文が依頼文になる。
    let fired = fire(&orchestrator, &backend, 31).await;
    let body = &fired[0].messages.iter().rev().find(|m| m.role == Role::User).unwrap().content;
    assert!(body.contains("【定期実行: 1 回きり") && body.contains("残りの 2 本を移す"), "{body}");
}

#[tokio::test]
async fn approving_can_keep_the_run_in_the_open_conversation() {
    let dir = TempDir::new("approve-continue");
    let backend = Arc::new(Recorder::default());
    let orchestrator = village(&dir, Arc::clone(&backend)).await;
    let goal = new_goal(&orchestrator, "移行").await;

    goal_call(&orchestrator, &backend, json!({ "op": "propose_next", "after_minutes": 30, "message": "続き" })).await;
    let task = orchestrator.approve_goal_proposal(&goal.id, true).await.unwrap();
    assert_eq!(task.session_mode, SessionMode::Continue, "承認で選んだときだけ、開いている会話に続ける");
    assert_eq!(task.goal_id.as_deref(), Some(goal.id.as_str()));
    assert!(matches!(task.recurrence, Recurrence::Once { .. }));
}

#[tokio::test]
async fn a_rejected_proposal_makes_nothing() {
    let dir = TempDir::new("reject");
    let backend = Arc::new(Recorder::default());
    let orchestrator = village(&dir, Arc::clone(&backend)).await;
    let goal = new_goal(&orchestrator, "移行").await;
    assert!(orchestrator.reject_goal_proposal(&goal.id).await.is_err(), "提案が無ければ断る");

    goal_call(&orchestrator, &backend, json!({ "op": "propose_next", "after_minutes": 30, "message": "続き" })).await;
    let after = orchestrator.reject_goal_proposal(&goal.id).await.unwrap();
    assert!(after.pending_proposal.is_none());
    assert_eq!(after.proposals_replaced, 0, "却下は置き換えに数えない");
    assert!(orchestrator.schedules().await.is_empty());
}

#[tokio::test]
async fn a_second_proposal_replaces_the_first_and_leaves_a_trace() {
    let dir = TempDir::new("replace");
    let backend = Arc::new(Recorder::default());
    let orchestrator = village(&dir, Arc::clone(&backend)).await;
    let goal = new_goal(&orchestrator, "移行").await;

    goal_call(&orchestrator, &backend, json!({ "op": "propose_next", "after_minutes": 30, "message": "一つ目" })).await;
    assert_eq!(orchestrator.goal_memo(&goal.id).await.unwrap(), "", "最初の提案ではメモに書かない");
    let text = goal_call(&orchestrator, &backend, json!({ "op": "propose_next", "after_minutes": 60, "message": "二つ目" })).await;
    assert!(text.contains("置き換え"), "{text}");

    let now = find(&orchestrator, &goal.id).await;
    assert_eq!(now.pending_proposal.unwrap().message, "二つ目");
    assert_eq!(now.proposals_replaced, 1);
    let memo = orchestrator.goal_memo(&goal.id).await.unwrap();
    assert!(memo.contains("置き換え"), "メモにコアが 1 行書く: {memo}");
    assert!(!memo.contains("一つ目"), "提案の本文はメモに写さない: {memo}");

    // メモが上限のときは、その 1 行だけ飛ばす（提案は断らない）。
    let full = "あ".repeat(MAX_MEMO_CHARS);
    orchestrator.set_goal_memo(&goal.id, full.clone()).await.unwrap();
    goal_call(&orchestrator, &backend, json!({ "op": "propose_next", "after_minutes": 90, "message": "三つ目" })).await;
    let now = find(&orchestrator, &goal.id).await;
    assert_eq!(now.pending_proposal.unwrap().message, "三つ目");
    assert_eq!(now.proposals_replaced, 2);
    assert_eq!(orchestrator.goal_memo(&goal.id).await.unwrap(), full);
}

#[tokio::test]
async fn a_paused_goal_takes_notes_but_not_proposals() {
    let dir = TempDir::new("paused");
    let backend = Arc::new(Recorder::default());
    let orchestrator = village(&dir, Arc::clone(&backend)).await;
    let goal = new_goal(&orchestrator, "移行").await;
    orchestrator.pause_goal(&goal.id).await.unwrap();

    goal_call(&orchestrator, &backend, json!({ "op": "note", "text": "止まっている間の覚え書き" })).await;
    assert!(orchestrator.goal_memo(&goal.id).await.unwrap().contains("止まっている間の覚え書き"));

    let refused = goal_call(&orchestrator, &backend, json!({ "op": "propose_next", "after_minutes": 30, "message": "続き" })).await;
    assert!(refused.contains("一時停止"), "{refused}");
    assert!(find(&orchestrator, &goal.id).await.pending_proposal.is_none());
    assert_eq!(find(&orchestrator, &goal.id).await.status, GoalStatus::Paused, "ツールからは状態が変わらない");
}

#[tokio::test]
async fn a_bad_proposal_is_refused_by_name_and_empty_fields_mean_not_given() {
    let dir = TempDir::new("bad");
    let backend = Arc::new(Recorder::default());
    let orchestrator = village(&dir, Arc::clone(&backend)).await;
    let goal = new_goal(&orchestrator, "移行").await;

    for (args, needle) in [
        (json!({ "op": "propose_next", "message": "続き" }), "after_minutes"),
        (json!({ "op": "propose_next", "after_minutes": 2, "message": "続き" }), "5 分"),
        (json!({ "op": "propose_next", "at": "2027-01-05T09:00:00", "message": "続き" }), "+09:00"),
        (json!({ "op": "propose_next", "after_minutes": 30, "message": "  " }), "message"),
        (json!({ "op": "sweep" }), "status"),
        (json!({ "op": "note", "text": "" }), "text"),
    ] {
        let refused = goal_call(&orchestrator, &backend, args.clone()).await;
        assert!(refused.contains(needle), "{args}: {refused}");
        assert!(find(&orchestrator, &goal.id).await.pending_proposal.is_none(), "{args}");
    }

    // 省略できる欄の空の値（""・null・0）は「指定なし」。
    goal_call(
        &orchestrator,
        &backend,
        json!({ "op": "propose_next", "goal_id": "", "after_minutes": 30, "at": "", "message": "続き" }),
    )
    .await;
    assert_eq!(find(&orchestrator, &goal.id).await.pending_proposal.unwrap().message, "続き");
    goal_call(&orchestrator, &backend, json!({ "op": "note", "goal_id": null, "text": "書けた" })).await;
    assert!(orchestrator.goal_memo(&goal.id).await.unwrap().contains("書けた"));
}

/// 発火の依頼文に、目的とメモが添えられる。システムプロンプトは変わらない。
#[tokio::test]
async fn a_fire_carries_the_objective_and_the_memo() {
    let dir = TempDir::new("brief");
    let backend = Arc::new(Recorder::default());
    let orchestrator = village(&dir, Arc::clone(&backend)).await;
    let goal = new_goal(&orchestrator, "移行").await;
    orchestrator
        .create_schedule(
            owner(),
            "続きを進めて".to_owned(),
            Recurrence::Interval { every_minutes: 10 },
            ScheduleOptions {
                goal_id: Some(goal.id.clone()),
                ..ScheduleOptions::default()
            },
        )
        .await
        .unwrap();
    let body_of = |requests: &[ChatRequest]| {
        requests[0].messages.iter().rev().find(|m| m.role == Role::User).unwrap().content.clone()
    };
    let system_of = |requests: &[ChatRequest]| {
        requests[0]
            .messages
            .iter()
            .filter(|m| m.role == Role::System)
            .map(|m| m.content.clone())
            .collect::<Vec<_>>()
            .join("\n")
    };

    // メモが無いとき。
    let first = fire(&orchestrator, &backend, 11).await;
    let body = body_of(&first);
    let head = body.find("【定期実行").expect("由来の前置き");
    let brief = body.find("【目標: 移行】").expect("目標の添え書き");
    let message = body.find("続きを進めて").expect("依頼文");
    assert!(head < brief && brief < message, "前置き → 添え書き → 依頼文 の順: {body}");
    assert!(body.contains("目的: 旧 API の呼び出しを 0 にする"), "{body}");
    assert!(!system_of(&first).contains("旧 API の呼び出しを 0 にする"), "システムプロンプトには入れない");

    // メモがあるとき。長いメモは新しい件だけ添え、切ったと書く。
    let mut memo = String::new();
    for n in 1..=6 {
        memo.push_str(&format!("## day{n}\n{}\n\n", "あ".repeat(995)));
    }
    orchestrator.set_goal_memo(&goal.id, memo).await.unwrap();
    let second = fire(&orchestrator, &backend, 22).await;
    let body = body_of(&second);
    assert!(body.contains("全 6 件のうち新しい 3 件"), "{}", &body[..body.len().min(400)]);
    assert!(body.contains("## day6") && !body.contains("## day1\n"));
    assert_eq!(system_of(&first), system_of(&second), "メモが変わってもシステムプロンプトは同じ");
}

/// 目標に結び付かない予定の依頼文は、1 バイトも変わらない。
#[tokio::test]
async fn a_fire_without_a_goal_is_unchanged() {
    let dir = TempDir::new("plain");
    let backend = Arc::new(Recorder::default());
    let orchestrator = village(&dir, Arc::clone(&backend)).await;
    new_goal(&orchestrator, "移行").await;
    orchestrator
        .create_schedule(
            other(),
            "見回って".into(),
            Recurrence::Interval { every_minutes: 10 },
            ScheduleOptions::default(),
        )
        .await
        .unwrap();
    let requests = fire(&orchestrator, &backend, 11).await;
    let body = &requests[0].messages.iter().rev().find(|m| m.role == Role::User).unwrap().content;
    assert!(body.ends_with("【定期実行: 10 分ごと】\n見回って"), "{body}");
    assert!(!body.contains("目標"));
}

#[tokio::test]
async fn proposals_and_memos_survive_a_restart() {
    let dir = TempDir::new("restart");
    let goal_id = {
        let backend = Arc::new(Recorder::default());
        let orchestrator = village(&dir, Arc::clone(&backend)).await;
        let goal = new_goal(&orchestrator, "移行").await;
        goal_call(&orchestrator, &backend, json!({ "op": "note", "text": "再起動の前に書いた" })).await;
        goal_call(&orchestrator, &backend, json!({ "op": "propose_next", "after_minutes": 30, "message": "一つ目" })).await;
        goal_call(&orchestrator, &backend, json!({ "op": "propose_next", "after_minutes": 60, "message": "二つ目" })).await;
        goal.id
    };
    let orchestrator = boot(&dir, Arc::new(Recorder::default())).await;
    let goal = find(&orchestrator, &goal_id).await;
    assert_eq!(goal.pending_proposal.unwrap().message, "二つ目");
    assert_eq!(goal.proposals_replaced, 1);
    assert!(orchestrator.goal_memo(&goal_id).await.unwrap().contains("再起動の前に書いた"));
}

/// 目標を消すと、メモは OS のごみ箱へ行く（完全削除の経路は無い）。
#[tokio::test]
async fn deleting_a_goal_sends_its_memo_to_the_trash() {
    let dir = TempDir::new("trash");
    let backend = Arc::new(Recorder::default());
    let orchestrator = village(&dir, Arc::clone(&backend)).await;
    let goal = new_goal(&orchestrator, "移行").await;
    orchestrator.set_goal_memo(&goal.id, "消える前のメモ\n".into()).await.unwrap();
    let path = dir.0.join("goals").join(format!("{}.md", goal.id));
    assert!(path.exists());

    orchestrator.delete_goal(&goal.id).await.unwrap();
    assert!(!path.exists(), "メモのファイルが残らない");
    assert!(orchestrator.goal_memo(&goal.id).await.is_err(), "消した目標のメモは読めない");
}

#[tokio::test]
async fn the_memo_of_an_unknown_goal_is_refused() {
    let dir = TempDir::new("unknown");
    let orchestrator = village(&dir, Arc::new(Recorder::default())).await;
    assert!(orchestrator.goal_memo("no-such-goal").await.is_err());
    assert!(orchestrator.set_goal_memo("../world", "x".into()).await.is_err());
    assert!(!dir.0.join("world.md").exists());
}

/// `goal` は理由欄を持たない自前のツール。画面へは「対象外」として届く — 「外部ツール」（MCP 由来）とは出さない。
#[tokio::test]
async fn the_goal_tool_reports_no_reason_as_excluded_not_as_an_external_tool() {
    use fuseforks_core::event::CoreEvent;
    use fuseforks_core::tool_reason::ReasonState;

    let dir = TempDir::new("reason");
    let backend = Arc::new(Recorder::default());
    let orchestrator = village(&dir, Arc::clone(&backend)).await;
    new_goal(&orchestrator, "移行").await;
    let mut events = orchestrator.subscribe();
    goal_call(&orchestrator, &backend, json!({ "op": "status", "reason": "書いても読まれない" })).await;

    let mut seen = None;
    while let Ok(event) = events.try_recv() {
        if let CoreEvent::ToolInvoked { tool, reason, .. } = event
            && tool == "goal"
        {
            seen = Some(reason);
        }
    }
    assert_eq!(seen, Some(ReasonState::Excluded));
}

/// 目標が変わると画面へ知らせが出る（Spec 92 P4）。OS の通知にするのは `notice` のある出来事だけ。
#[tokio::test]
async fn goal_events_carry_a_notice_only_for_what_the_user_must_know() {
    use fuseforks_core::event::CoreEvent;
    use fuseforks_core::goal::GoalNotice;

    let dir = TempDir::new("events");
    let backend = Arc::new(Recorder::default());
    let orchestrator = village(&dir, Arc::clone(&backend)).await;
    let mut events = orchestrator.subscribe();
    let mut drain = move || {
        let mut seen = Vec::new();
        while let Ok(event) = events.try_recv() {
            if let CoreEvent::GoalChanged { goal_id, title, owner, notice } = event {
                seen.push((goal_id, title, owner, notice));
            }
        }
        seen
    };

    // 利用者の操作は、知らせなしの「変わった」だけ。
    let goal = new_goal(&orchestrator, "移行").await;
    orchestrator.pause_goal(&goal.id).await.unwrap();
    orchestrator.resume_goal(&goal.id).await.unwrap();
    let seen = drain();
    assert_eq!(seen.len(), 3, "作成・一時停止・再開: {seen:?}");
    assert!(seen.iter().all(|(id, title, who, notice)| {
        id == &goal.id && title == "移行" && who == &owner() && notice.is_none()
    }));

    // 提案は利用者の手番。
    goal_call(&orchestrator, &backend, json!({ "op": "propose_next", "after_minutes": 30, "message": "続き" })).await;
    let notices: Vec<_> = drain().into_iter().filter_map(|(_, _, _, notice)| notice).collect();
    assert_eq!(notices, vec![GoalNotice::Proposed]);

    // メモがいっぱい: 同じ目標では、利用者がメモを直すまで 1 回だけ。
    orchestrator.set_goal_memo(&goal.id, "あ".repeat(MAX_MEMO_CHARS)).await.unwrap();
    drain();
    goal_call(&orchestrator, &backend, json!({ "op": "note", "text": "入らない" })).await;
    goal_call(&orchestrator, &backend, json!({ "op": "note", "text": "まだ入らない" })).await;
    let notices: Vec<_> = drain().into_iter().filter_map(|(_, _, _, notice)| notice).collect();
    assert_eq!(notices, vec![GoalNotice::MemoFull], "2 回目は出さない");
    orchestrator.set_goal_memo(&goal.id, "あ".repeat(MAX_MEMO_CHARS)).await.unwrap();
    drain();
    goal_call(&orchestrator, &backend, json!({ "op": "note", "text": "直した後も入らない" })).await;
    let notices: Vec<_> = drain().into_iter().filter_map(|(_, _, _, notice)| notice).collect();
    assert_eq!(notices, vec![GoalNotice::MemoFull], "利用者が直した後は、もう一度出す");

    // 書けた追記も一覧を変える（知らせなし）。
    orchestrator.set_goal_memo(&goal.id, String::new()).await.unwrap();
    drain();
    goal_call(&orchestrator, &backend, json!({ "op": "note", "text": "書けた" })).await;
    let seen = drain();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert!(seen[0].3.is_none());

    // 期限で止まると知らせる。
    let soon = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap() + 60_000;
    let dated = orchestrator
        .create_goal(GoalDraft {
            title: "締切つき".into(),
            objective: "間に合わせる".into(),
            owner: owner(),
            token_ceiling: None,
            deadline_ms: Some(soon),
            done_check: None,
        })
        .await
        .unwrap();
    drain();
    orchestrator
        .run_schedule_tick(chrono::Local::now() + chrono::TimeDelta::minutes(5))
        .await;
    let seen = drain();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!((seen[0].0.as_str(), seen[0].3), (dated.id.as_str(), Some(GoalNotice::StoppedDeadline)));

    // 消したことも知らせる（一覧から外すため）。
    orchestrator.delete_goal(&dated.id).await.unwrap();
    assert_eq!(drain().len(), 1);
}

/// 繰り返しの予定が結び付いた目標では、次の回はその予定が運ぶ。`status` がそれを言い、説明文が
/// 「次の回の予定が無いときだけ提案する」と言う（2026-12-31 実機 — 1 分ごとの予定があるのに、担当が発火のたびに提案を出した）。
#[tokio::test]
async fn status_says_whether_a_next_run_is_already_scheduled() {
    let dir = TempDir::new("nextrun");
    let backend = Arc::new(Recorder::default());
    let orchestrator = village(&dir, Arc::clone(&backend)).await;
    let goal = new_goal(&orchestrator, "移行").await;
    // 別の目標の予定は数えない（同じ担当が 2 つの目標を持つ村）。
    let other_goal = new_goal(&orchestrator, "監視").await;
    orchestrator
        .create_schedule(
            owner(),
            "見回って".to_owned(),
            Recurrence::Interval { every_minutes: 30 },
            ScheduleOptions {
                goal_id: Some(other_goal.id.clone()),
                ..ScheduleOptions::default()
            },
        )
        .await
        .unwrap();

    // 予定が 1 つも無い: 続きが要るなら提案する。
    let none = goal_call(&orchestrator, &backend, json!({ "op": "status", "goal_id": goal.id })).await;
    assert!(none.contains("次の回: 予定はありません"), "{none}");
    assert!(none.contains("propose_next"), "{none}");

    // 繰り返しの予定がある: 提案は要らない。
    let bound = |recurrence| {
        orchestrator.create_schedule(
            owner(),
            "続きを進めて".to_owned(),
            recurrence,
            ScheduleOptions {
                goal_id: Some(goal.id.clone()),
                ..ScheduleOptions::default()
            },
        )
    };
    let interval = bound(Recurrence::Interval { every_minutes: 10 }).await.unwrap();
    let recurring = goal_call(&orchestrator, &backend, json!({ "op": "status", "goal_id": goal.id })).await;
    assert!(
        recurring.contains("次の回: 繰り返しの予定があります（10 分ごと）。`propose_next` は要りません"),
        "{recurring}"
    );

    // 無効にした予定は数えない（発火しないので、次の回を運ばない）。
    orchestrator.set_schedule_enabled(&interval.id, false).await.unwrap();
    let disabled = goal_call(&orchestrator, &backend, json!({ "op": "status", "goal_id": goal.id })).await;
    assert!(disabled.contains("次の回: 予定はありません"), "{disabled}");

    // まだ発火していない 1 回きりの予定がある: その時刻を言う。
    let at_ms = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap() + 3_600_000;
    bound(Recurrence::Once { at_ms }).await.unwrap();
    let once = goal_call(&orchestrator, &backend, json!({ "op": "status", "goal_id": goal.id })).await;
    assert!(once.contains("次の回: 1 回きりの予定が 1 件あります"), "{once}");
    assert!(once.contains("`propose_next` は要りません"), "{once}");

    // 説明文は、予定が無いときだけ提案すると言う。
    let requests = backend.requests();
    let tool = requests
        .iter()
        .flat_map(|r| r.tools.iter())
        .find(|t| t.name == "goal")
        .expect("goal が提示されている");
    assert!(tool.description.contains("次の回の予定がまだ無いときだけ"), "{}", tool.description);
    assert!(tool.description.contains("`status`"), "{}", tool.description);
}
