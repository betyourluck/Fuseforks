//! 1 依頼の因果のタイムライン（Spec 80）の結合テスト。
//!
//! 見るのは**記録に残った因果**（`TurnRecord` の `rootId` / `parentId` / `via` / `planWave` と
//! ツールの区間の `children`）で、読み口は IPC と同じ `causal_timeline` / `causal_roots`。
//! 経路ごとに 1 本:
//!
//! - 利用者の発話 → `ask` を同じ周で 2 回 → 2 つの区間がそれぞれ別の子を 1 つずつ持つ
//! - `plan` で 3 体 → 1 区間が 3 子・子は `via = plan`・`planWave = 1`
//! - 転送 → 子は `via = handoff`・区間は持たない
//! - 外部依頼（MCP の扉）→ 図の根
//! - 計画の確認（Spec 43）→ 提示 → 承認 → 波・検証役・束ねが**提示したターンの根**に入る
//!
//! バックエンドは本文の目印で進路を決める（`ask_cycle.rs` と同じ作法）。最後の空でない
//! 発話を読むので、ツール結果を受けた周は「答えです」で終わる。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use fuseforks_core::causal::{TimelineView, ToolSpanState, TurnVia};
use fuseforks_core::llm::{ChatRequest, ChatResponse, Finish, LlmBackend, LlmError, ToolCall, Usage};
use fuseforks_core::model::{AgentId, AgentSpec, ModelTemplate};
use fuseforks_core::plan::PlanTaskInput;
use fuseforks_core::{
    ConfigStore, FixedBackendFactory, InMemorySecretStore, Orchestrator, OrchestratorConfig,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "fuseforks-causal-{tag}-{}",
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

/// `cz_a` が `cz_b` / `cz_c` / `cz_d` へ繋がる。`review` なら `cz_a` は計画の確認 ON。
async fn setup(tag: &str, review: bool) -> (TempDir, Orchestrator) {
    let dir = TempDir::new(tag);
    let orchestrator = Orchestrator::bootstrap(
        ConfigStore::new(&dir.0),
        Arc::new(FixedBackendFactory::new(Arc::new(MarkerBackend))),
        Arc::new(InMemorySecretStore::new()),
        OrchestratorConfig {
            schedule_interval: Duration::from_secs(3600),
            ..OrchestratorConfig::default()
        },
    )
    .await
    .expect("bootstrap できること");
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

async fn drain(rx: &mut tokio::sync::broadcast::Receiver<fuseforks_core::event::CoreEvent>) {
    while tokio::time::timeout(Duration::from_millis(600), rx.recv())
        .await
        .is_ok()
    {}
}

/// その会話の唯一の図（根が 1 つのとき）。
async fn only_timeline(orchestrator: &Orchestrator) -> TimelineView {
    let session = orchestrator.current_session();
    let roots = orchestrator.causal_roots(&session).expect("根を読めること");
    assert_eq!(roots.len(), 1, "根は 1 つのはず: {roots:?}");
    orchestrator
        .causal_timeline(&session, &roots[0].message_id)
        .await
        .expect("図を組めること")
}

fn row<'a>(view: &'a TimelineView, agent: &str) -> Vec<&'a fuseforks_core::causal::TimelineRowView> {
    view.rows.iter().filter(|r| r.turn.agent_id == agent).collect()
}

#[tokio::test]
async fn two_asks_in_one_round_each_point_at_their_own_child() {
    let (_dir, orchestrator) = setup("ask2", false).await;
    let mut rx = orchestrator.subscribe();
    orchestrator
        .send_user_message(&AgentId::from("cz_a"), "フタツキイテ")
        .await
        .unwrap();
    drain(&mut rx).await;

    let view = only_timeline(&orchestrator).await;
    let root = row(&view, "cz_a");
    assert_eq!(root.len(), 1);
    let root = root[0];
    assert_eq!(root.depth, 0);
    assert_eq!(root.turn.via, Some(TurnVia::Root));
    assert_eq!(root.turn.parent_id, None);
    assert_eq!(root.turn.root_id, root.turn.message_id);

    let children = row(&view, "cz_b");
    assert_eq!(children.len(), 2, "同じ相手への 2 回の ask は 2 本のターン");
    for child in &children {
        assert_eq!(child.depth, 1);
        assert_eq!(child.turn.via, Some(TurnVia::Ask));
        assert_eq!(child.turn.parent_id, root.turn.message_id);
        assert_eq!(child.turn.root_id, root.turn.message_id);
    }

    let asks: Vec<_> = root.turn.tools.iter().filter(|s| s.name.starts_with("ask_")).collect();
    assert_eq!(asks.len(), 2, "区間は 2 本: {:?}", root.turn.tools);
    let mut spawned: Vec<String> = asks.iter().flat_map(|s| s.children.clone()).collect();
    for span in &asks {
        assert_eq!(span.children.len(), 1, "1 区間 = 1 子: {span:?}");
        assert_eq!(span.state, ToolSpanState::Ok);
    }
    spawned.sort();
    let mut child_ids: Vec<String> = children
        .iter()
        .map(|c| c.turn.message_id.clone().unwrap())
        .collect();
    child_ids.sort();
    assert_eq!(spawned, child_ids, "区間の子 = 子のターンの id（時刻の推測なしに結べる）");
}

#[tokio::test]
async fn one_plan_span_spawns_three_children_of_the_first_wave() {
    let (_dir, orchestrator) = setup("plan3", false).await;
    let mut rx = orchestrator.subscribe();
    orchestrator
        .send_user_message(&AgentId::from("cz_a"), "ミンナデ")
        .await
        .unwrap();
    drain(&mut rx).await;

    let view = only_timeline(&orchestrator).await;
    let root = row(&view, "cz_a")[0];
    let plan_spans: Vec<_> = root.turn.tools.iter().filter(|s| s.name == "plan").collect();
    assert_eq!(plan_spans.len(), 1);
    assert_eq!(plan_spans[0].children.len(), 3);
    for worker in ["cz_b", "cz_c", "cz_d"] {
        let rows = row(&view, worker);
        assert_eq!(rows.len(), 1, "{worker}");
        let t = &rows[0].turn;
        assert_eq!(t.via, Some(TurnVia::Plan));
        assert_eq!(t.plan_wave, Some(1));
        assert_eq!(t.parent_id, root.turn.message_id);
        assert!(plan_spans[0].children.contains(t.message_id.as_ref().unwrap()));
    }
}

#[tokio::test]
async fn a_handoff_child_points_at_the_turn_that_handed_off() {
    let (_dir, orchestrator) = setup("handoff", false).await;
    let mut rx = orchestrator.subscribe();
    orchestrator
        .send_user_message(&AgentId::from("cz_a"), "ワタシテ")
        .await
        .unwrap();
    drain(&mut rx).await;

    let view = only_timeline(&orchestrator).await;
    let root = row(&view, "cz_a")[0];
    // 転送はループの出口で、ツールの区間を持たない（Spec 80 凍結 6）。
    assert!(root.turn.tools.iter().all(|s| !s.name.starts_with("transfer_to_")));
    let child = row(&view, "cz_b");
    assert_eq!(child.len(), 1);
    assert_eq!(child[0].turn.via, Some(TurnVia::Handoff));
    assert_eq!(child[0].turn.parent_id, root.turn.message_id);
    assert_eq!(child[0].depth, 1);
}

#[tokio::test]
async fn an_external_request_is_a_root() {
    let (_dir, orchestrator) = setup("external", false).await;
    orchestrator
        .set_reception(Some(&AgentId::from("cz_b")))
        .await
        .unwrap();
    let mut rx = orchestrator.subscribe();
    orchestrator
        .ask_external("Claude Code", "外からの依頼")
        .await
        .unwrap();
    drain(&mut rx).await;

    let view = only_timeline(&orchestrator).await;
    assert_eq!(view.rows.len(), 1);
    let turn = &view.rows[0].turn;
    assert_eq!(turn.agent_id, "cz_b");
    assert_eq!(turn.via, Some(TurnVia::Root));
    assert_eq!(turn.root_id, turn.message_id);
}

#[tokio::test]
async fn an_approved_plan_lands_under_the_turn_that_proposed_it() {
    let (_dir, orchestrator) = setup("review", true).await;
    let mut rx = orchestrator.subscribe();
    orchestrator
        .send_user_message(&AgentId::from("cz_a"), "ミンナデ")
        .await
        .unwrap();
    drain(&mut rx).await;

    let waves = orchestrator.list_plan_waves().await;
    assert_eq!(waves.len(), 1);
    orchestrator
        .dispatch_plan_wave(
            waves[0].plan_id,
            vec![
                PlanTaskInput {
                    to: AgentId::from("cz_b"),
                    message: "サンカ".to_owned(),
                },
                PlanTaskInput {
                    to: AgentId::from("cz_c"),
                    message: "サンカ".to_owned(),
                },
            ],
            Some(AgentId::from("cz_d")),
        )
        .await
        .expect("承認できること");
    drain(&mut rx).await;

    // 承認は新しい予算の根を作るが、図の根は提示した依頼のまま（凍結 2・4）— 根は 1 つ。
    let view = only_timeline(&orchestrator).await;
    let proposer = view
        .rows
        .iter()
        .find(|r| r.turn.agent_id == "cz_a" && r.turn.via == Some(TurnVia::Root))
        .expect("提示したターン");
    for worker in ["cz_b", "cz_c"] {
        let t = &row(&view, worker)[0].turn;
        assert_eq!(t.via, Some(TurnVia::Plan), "{worker}");
        assert_eq!(t.plan_wave, Some(1));
        assert_eq!(t.parent_id, proposer.turn.message_id);
    }
    let verifier = &row(&view, "cz_d")[0].turn;
    assert_eq!(verifier.via, Some(TurnVia::Verify));
    assert_eq!(verifier.plan_wave, Some(1));
    assert_eq!(verifier.parent_id, proposer.turn.message_id);
    let bundle = view
        .rows
        .iter()
        .find(|r| r.turn.via == Some(TurnVia::Bundle))
        .expect("束ねのターン");
    assert_eq!(bundle.turn.agent_id, "cz_a");
    assert_eq!(bundle.turn.parent_id, proposer.turn.message_id);
}
