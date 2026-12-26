//! 作業状況の盤の写し（Spec 88 / `activity_contract`）の結合テスト。
//!
//! 見るのは `list_activity` と `ActivityChanged` だけ。1 つの依頼から動いたターンが 1 つの列に入ること、
//! どの抜け方でも「走っている」が残らないこと、起動と会話の削除で列が増減することを確かめる。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use fuseforks_core::activity::{ActivityOrigin, ActivityRequest, ActivityTurn};
use fuseforks_core::causal::TurnVia;
use fuseforks_core::event::CoreEvent;
use fuseforks_core::llm::{
    BackendFactory, BackendResolution, ChatRequest, ChatResponse, Finish, LlmBackend, LlmError, ToolCall, Usage,
};
use fuseforks_core::model::{AgentId, AgentSpec, ModelTemplate};
use fuseforks_core::plan::PlanTaskInput;
use fuseforks_core::session_store::TurnStop;
use fuseforks_core::{
    ConfigStore, FixedBackendFactory, InMemorySecretStore, Orchestrator, OrchestratorConfig,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "fuseforks-activity-{tag}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn response(text: &str, tool_calls: Vec<ToolCall>) -> ChatResponse {
    ChatResponse {
        text: Some(text.to_owned()),
        finish: if tool_calls.is_empty() {
            Finish::Stop
        } else {
            Finish::ToolUse
        },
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

fn call(id: &str, name: &str, args: serde_json::Value) -> ToolCall {
    ToolCall {
        id: id.into(),
        name: name.into(),
        args,
        extra: None,
    }
}

struct MarkerBackend;

#[async_trait::async_trait]
impl LlmBackend for MarkerBackend {
    fn name(&self) -> &str {
        "marker"
    }

    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        let latest = req
            .messages
            .iter()
            .rev()
            .find_map(|m| (!m.content.is_empty()).then(|| m.content.clone()))
            .unwrap_or_default();
        let ask = req.tools.iter().find(|t| t.name.starts_with("ask_"));
        let plan = req.tools.iter().find(|t| t.name == "plan");
        let transfer = req.tools.iter().find(|t| t.name.starts_with("transfer_to_"));

        if latest.contains("オソイ") {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        if latest.contains("シッパイ") {
            return Err(LlmError::Config("だめ".into()));
        }
        if latest.contains("フタツキイテ")
            && let Some(ask) = ask
        {
            return Ok(response(
                "",
                vec![
                    call("c1", &ask.name, serde_json::json!({ "message": "イッコメ" })),
                    call("c2", &ask.name, serde_json::json!({ "message": "ニコメ" })),
                ],
            ));
        }
        if latest.contains("ミンナデ")
            && plan.is_some()
        {
            return Ok(response(
                "",
                vec![call(
                    "p1",
                    "plan",
                    serde_json::json!({ "tasks": [
                        { "to": "cz_b", "message": "サンカ" },
                        { "to": "cz_c", "message": "サンカ" },
                        { "to": "cz_d", "message": "サンカ" },
                    ] }),
                )],
            ));
        }
        if latest.contains("ワタシテ")
            && let Some(transfer) = transfer
        {
            return Ok(response(
                "",
                vec![call("t1", &transfer.name, serde_json::json!({ "message": "ヒキツギ" }))],
            ));
        }
        Ok(response("答えです", Vec::new()))
    }
}

/// `broken` という名前のモデルだけ、バックエンドを組めない（プロンプトの後・呼び出しの前で失敗する）。
struct Factory;

impl BackendFactory for Factory {
    fn create(&self, template: &ModelTemplate) -> Result<BackendResolution, LlmError> {
        if template.model == "broken" {
            return Err(LlmError::Config("組めない".into()));
        }
        FixedBackendFactory::new(Arc::new(MarkerBackend)).create(template)
    }
}

async fn boot(dir: &TempDir) -> Orchestrator {
    Orchestrator::bootstrap(
        ConfigStore::new(&dir.0),
        Arc::new(Factory),
        Arc::new(InMemorySecretStore::new()),
        OrchestratorConfig {
            schedule_interval: Duration::from_secs(3600),
            ..OrchestratorConfig::default()
        },
    )
    .await
    .expect("bootstrap できること")
}

/// `cz_a` が `cz_b` / `cz_c` / `cz_d` へ繋がる。`review` なら `cz_a` は計画の確認 ON。
async fn setup(tag: &str, review: bool) -> (TempDir, Orchestrator) {
    let dir = TempDir::new(tag);
    let orchestrator = boot(&dir).await;
    orchestrator
        .set_language(fuseforks_core::world::Language::Ja)
        .await
        .unwrap();
    orchestrator
        .upsert_template(ModelTemplate::new("tpl", "既定", "mock-model"))
        .await
        .unwrap();
    for id in ["cz_a", "cz_b", "cz_c", "cz_d"] {
        let mut spec = AgentSpec::new(AgentId::from(id), id, "tpl");
        if id == "cz_a" {
            spec.plan_review = review;
        }
        orchestrator.create_agent(spec).await.unwrap();
    }
    orchestrator
        .set_connections(
            &AgentId::from("cz_a"),
            vec![
                AgentId::from("cz_b"),
                AgentId::from("cz_c"),
                AgentId::from("cz_d"),
            ],
        )
        .await
        .unwrap();
    for id in ["cz_a", "cz_b", "cz_c", "cz_d"] {
        orchestrator.start_agent(&AgentId::from(id)).await.unwrap();
    }
    (dir, orchestrator)
}

/// 静かになるまで流れたイベントを集める。
async fn drain(rx: &mut tokio::sync::broadcast::Receiver<CoreEvent>) -> Vec<CoreEvent> {
    let mut events = Vec::new();
    while let Ok(Ok(event)) = tokio::time::timeout(Duration::from_millis(600), rx.recv()).await {
        events.push(event);
    }
    events
}

async fn say(orchestrator: &Orchestrator, to: &str, text: &str) -> Vec<CoreEvent> {
    let mut rx = orchestrator.subscribe();
    orchestrator.send_user_message(&AgentId::from(to), text).await.unwrap();
    drain(&mut rx).await
}

fn turns(events: &[CoreEvent]) -> Vec<&ActivityTurn> {
    events
        .iter()
        .filter_map(|event| match event {
            CoreEvent::ActivityChanged { turn, .. } => Some(turn),
            _ => None,
        })
        .collect()
}

fn only(orchestrator: &Orchestrator) -> ActivityRequest {
    let mut list = orchestrator.list_activity();
    assert_eq!(list.len(), 1, "依頼は 1 件のはず: {list:?}");
    list.remove(0)
}

fn by<'a>(request: &'a ActivityRequest, agent: &str) -> Vec<&'a ActivityTurn> {
    request.turns.iter().filter(|t| t.agent_id.as_str() == agent).collect()
}

#[tokio::test]
async fn delegated_turns_join_the_request_and_every_turn_is_told_twice() {
    let (_dir, orchestrator) = setup("ask", false).await;
    let events = say(&orchestrator, "cz_a", "フタツキイテ").await;

    let request = only(&orchestrator);
    assert_eq!(request.label.as_deref(), Some("フタツキイテ"));
    assert_eq!(request.origin, Some(ActivityOrigin::User));
    assert_eq!(request.session_id.as_deref(), Some(orchestrator.current_session().as_str()));
    let root = by(&request, "cz_a")[0];
    assert_eq!((root.via, root.turn_id == request.root_id), (TurnVia::Root, true));
    let asked = by(&request, "cz_b");
    assert_eq!(asked.len(), 2);
    for child in asked {
        assert_eq!(child.via, TurnVia::Ask);
        assert_eq!(child.parent_id.as_ref(), Some(&root.turn_id));
    }
    assert!(request.turns.iter().all(|t| t.stop == Some(TurnStop::Completed) && t.elapsed_ms.is_some()));

    // 1 本につき「始まった」「終わった」の 2 通。依頼主は子が終わるまで走っている。
    let told = turns(&events);
    let mut count: HashMap<&str, (u32, u32)> = HashMap::new();
    for turn in &told {
        let entry = count.entry(turn.turn_id.as_str()).or_default();
        if turn.stop.is_none() { entry.0 += 1 } else { entry.1 += 1 }
    }
    assert_eq!(count.len(), 3);
    assert!(count.values().all(|c| *c == (1, 1)), "{count:?}");
    assert_eq!(told.first().unwrap().turn_id, root.turn_id);
    assert_eq!(told.last().unwrap().turn_id, root.turn_id);

    // 終わりの知らせは記録を書いた後（「この依頼の流れ」を開ける）で、入力中の終わりより前。
    let at = |pred: &dyn Fn(&CoreEvent) -> bool| events.iter().rposition(pred).unwrap();
    let recorded = at(&|e| matches!(e, CoreEvent::TurnRecorded { .. }));
    let finished = at(&|e| matches!(e, CoreEvent::ActivityChanged { .. }));
    let typing = at(&|e| matches!(e, CoreEvent::AgentTyping { active: false, .. }));
    assert!(recorded < finished && finished < typing, "{recorded} {finished} {typing}");
}

#[tokio::test]
async fn a_transfer_names_the_receiver() {
    let (_dir, orchestrator) = setup("handoff", false).await;
    say(&orchestrator, "cz_a", "ワタシテ").await;
    let request = only(&orchestrator);
    assert_eq!(by(&request, "cz_a")[0].handed_to, vec![AgentId::from("cz_b")]);
    assert_eq!(by(&request, "cz_b")[0].via, TurnVia::Handoff);
}

#[tokio::test]
async fn a_reviewed_plan_stays_in_one_request_and_the_wave_points_at_it() {
    let (_dir, orchestrator) = setup("review", true).await;
    let events = say(&orchestrator, "cz_a", "ミンナデ").await;
    let request = only(&orchestrator);
    let proposer = by(&request, "cz_a")[0].turn_id.clone();
    let wave = orchestrator.list_plan_waves().await.remove(0);
    assert_eq!(wave.root_id.as_ref(), Some(&request.root_id));
    assert_eq!(wave.turn_id.as_ref(), Some(&proposer));
    assert!(events.iter().any(|e| matches!(e, CoreEvent::PlanWaveProposed { root_id, turn_id, .. }
        if root_id.as_ref() == Some(&request.root_id) && turn_id.as_ref() == Some(&proposer))));

    let mut rx = orchestrator.subscribe();
    let tasks = ["cz_b", "cz_c"].map(|to| PlanTaskInput { to: AgentId::from(to), message: "サンカ".into() });
    orchestrator
        .dispatch_plan_wave(wave.plan_id, tasks.to_vec(), Some(AgentId::from("cz_d")))
        .await
        .unwrap();
    let events = drain(&mut rx).await;
    assert!(events.iter().any(|e| matches!(e, CoreEvent::PlanWaveStarted { root_id, turn_id, .. }
        if root_id.as_ref() == Some(&request.root_id) && turn_id.as_ref() == Some(&proposer))));

    let request = only(&orchestrator);
    for worker in ["cz_b", "cz_c"] {
        let turn = by(&request, worker)[0];
        assert_eq!((turn.via, turn.plan_wave), (TurnVia::Plan, Some(1)));
        assert_eq!(turn.parent_id.as_ref(), Some(&proposer));
    }
    assert_eq!(by(&request, "cz_d")[0].via, TurnVia::Verify);
    assert_eq!(by(&request, "cz_a").last().unwrap().via, TurnVia::Bundle);
}

#[tokio::test]
async fn failures_never_leave_a_turn_running() {
    let (_dir, orchestrator) = setup("fail", false).await;
    // 呼び出しの失敗 = settle_turn が書く。
    say(&orchestrator, "cz_a", "シッパイ").await;
    assert_eq!(only(&orchestrator).turns[0].stop, Some(TurnStop::Failed { code: "LLM_CONFIG".into() }));

    // settle_turn の前の失敗（バックエンドを組めない）= agent_loop の受けが書く。
    orchestrator.upsert_template(ModelTemplate::new("tpl", "既定", "broken")).await.unwrap();
    let events = say(&orchestrator, "cz_b", "コンニチハ").await;
    assert!(!events.iter().any(|e| matches!(e, CoreEvent::TurnRecorded { .. })), "記録を書かない経路のはず");
    let list = orchestrator.list_activity();
    assert_eq!(list.len(), 2);
    let turn = &list[1].turns[0];
    assert!(matches!(&turn.stop, Some(TurnStop::Failed { code }) if code != "TURN_NOT_SETTLED"), "{turn:?}");
    assert_eq!(turns(&events).len(), 2);
}

#[tokio::test]
async fn an_interrupted_request_stops_running() {
    let (_dir, orchestrator) = setup("interrupt", false).await;
    let mut rx = orchestrator.subscribe();
    orchestrator.send_user_message(&AgentId::from("cz_a"), "オソイ フタツキイテ").await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(only(&orchestrator).turns[0].stop.is_none(), "走っている間も読めること");
    orchestrator.interrupt_all().await;
    drain(&mut rx).await;
    let request = only(&orchestrator);
    assert_eq!(by(&request, "cz_a")[0].stop, Some(TurnStop::Interrupted));
    assert!(request.turns.iter().all(|t| t.stop.is_some()));
}

#[tokio::test]
async fn a_restart_brings_back_the_open_session_and_deleting_it_clears_the_board() {
    let (dir, orchestrator) = setup("restart", false).await;
    say(&orchestrator, "cz_a", "ワタシテ").await;
    say(&orchestrator, "cz_b", "ニツメ").await;
    let before = orchestrator.list_activity();
    for id in ["cz_a", "cz_b", "cz_c", "cz_d"] {
        orchestrator.stop_agent(&AgentId::from(id)).await.unwrap();
    }
    drop(orchestrator);

    let orchestrator = boot(&dir).await;
    let after = orchestrator.list_activity();
    assert_eq!(after.len(), 2);
    for (a, b) in after.iter().zip(&before) {
        assert_eq!((&a.root_id, &a.label, a.origin, &a.session_id), (&b.root_id, &b.label, b.origin, &b.session_id));
        let key = |r: &ActivityRequest| -> Vec<_> {
            r.turns.iter().map(|t| (t.turn_id.clone(), t.via, t.stop.clone(), t.handed_to.clone())).collect()
        };
        assert_eq!(key(a), key(b));
    }

    let session = orchestrator.current_session();
    orchestrator.delete_session(&session).await.unwrap();
    assert!(orchestrator.list_activity().is_empty());
}

#[tokio::test]
async fn only_the_newest_twenty_requests_come_back() {
    let (dir, orchestrator) = setup("seed", false).await;
    for i in 0..22 {
        let mut rx = orchestrator.subscribe();
        orchestrator.send_user_message(&AgentId::from("cz_a"), &format!("{i} 番")).await.unwrap();
        while !matches!(rx.recv().await.unwrap(), CoreEvent::AgentTyping { active: false, .. }) {}
    }
    drop(orchestrator);
    let list = boot(&dir).await.list_activity();
    let labels: Vec<_> = list.iter().filter_map(|r| r.label.as_deref()).collect();
    assert_eq!((labels.len(), labels[0], labels[19]), (20, "2 番", "21 番"));
}
