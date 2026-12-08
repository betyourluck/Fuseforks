//! 手分け（`plan`）を個体ごとに切る（Spec 81）。
//!
//! 留めるのは 4 つ:
//!
//! 1. `allow_plan = false` の個体には `plan` が提示されず、`ask_*` と `transfer_to_*` は残る
//!    （門を足したことで他の道具が巻き添えにならない）
//! 2. その個体が `plan` を呼んでも波は起きず、既存の「というツールはありません」が返り、
//!    次の周の `ask_*` でターンが終わる
//! 3. 役職を付け替えても値は変わらない
//! 4. 保存 → 再起動で値が残り、欄の無い個体は真で読む
//!
//! ログは読まない（診断の出口はプロセスで 1 つ。`tests/diag.rs` と同じ制約）。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use fuseforks_core::event::CoreEvent;
use fuseforks_core::llm::{ChatRequest, ChatResponse, Finish, LlmBackend, LlmError, ToolCall, Usage};
use fuseforks_core::model::{AgentId, AgentRole, AgentSpec, ModelTemplate};
use fuseforks_core::{
    ConfigStore, FixedBackendFactory, InMemorySecretStore, Orchestrator, OrchestratorConfig,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "fuseforks-allowplan-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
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

fn usage() -> Usage {
    Usage {
        prompt: 1,
        completion: 1,
        cache_read: 0,
        cache_write: 0,
        cache_write_1h: 0,
        reasoning: 0,
    }
}

fn reply(text: &str, tool_calls: Vec<ToolCall>) -> ChatResponse {
    ChatResponse {
        text: Some(text.into()),
        finish: if tool_calls.is_empty() {
            Finish::Stop
        } else {
            Finish::ToolUse
        },
        tool_calls,
        usage: usage(),
        grounding: Default::default(),
        reasoning_summary: Vec::new(),
        replay: None,
    }
}

async fn boot(dir: &TempDir, backend: Arc<dyn LlmBackend>) -> Orchestrator {
    let orchestrator = Orchestrator::bootstrap(
        ConfigStore::new(&dir.0),
        Arc::new(FixedBackendFactory::new(backend)),
        Arc::new(InMemorySecretStore::new()),
        OrchestratorConfig {
            schedule_interval: Duration::from_secs(3600),
            ..OrchestratorConfig::default()
        },
    )
    .await
    .expect("bootstrap できること");
    // ホストの OS ロケールに依存させない（#101）。
    orchestrator
        .set_language(fuseforks_core::world::Language::Ja)
        .await
        .unwrap();
    orchestrator
}

/// ワーカー 2 体を作って起動する。
async fn two_workers(orchestrator: &Orchestrator) -> Vec<AgentId> {
    orchestrator
        .upsert_template(ModelTemplate::new("tpl", "既定", "mock-model"))
        .await
        .unwrap();
    let ids = vec![AgentId::from("agent_02"), AgentId::from("agent_03")];
    for id in &ids {
        orchestrator
            .create_agent(AgentSpec::new(id.clone(), id.as_str(), "tpl"))
            .await
            .unwrap();
        orchestrator.start_agent(id).await.unwrap();
    }
    ids
}

/// 提示されたツール名を覚えるだけのバックエンド。
struct ToolProbe {
    seen: Arc<std::sync::Mutex<Vec<Vec<String>>>>,
}

#[async_trait::async_trait]
impl LlmBackend for ToolProbe {
    fn name(&self) -> &str {
        "tool-probe"
    }
    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        self.seen
            .lock()
            .unwrap()
            .push(req.tools.iter().map(|t| t.name.clone()).collect());
        Ok(reply("了解", Vec::new()))
    }
}

/// 1. 切った個体の提示から消えるのは `plan` だけ。
#[tokio::test]
async fn disabling_plan_removes_only_the_plan_tool() {
    let dir = TempDir::new("offer");
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let orchestrator = boot(&dir, Arc::new(ToolProbe { seen: Arc::clone(&seen) })).await;
    let workers = two_workers(&orchestrator).await;

    let default = AgentId::from("agent_01");
    let mut spec = AgentSpec::new(default.clone(), "既定", "tpl");
    spec.connected_agents = workers.clone();
    orchestrator.create_agent(spec).await.unwrap();
    orchestrator.start_agent(&default).await.unwrap();

    let restricted = AgentId::from("agent_04");
    let mut spec = AgentSpec::new(restricted.clone(), "手分けなし", "tpl");
    spec.connected_agents = workers.clone();
    spec.allow_plan = false;
    orchestrator.create_agent(spec).await.unwrap();
    orchestrator.start_agent(&restricted).await.unwrap();

    let mut rx = orchestrator.subscribe();
    let mut rounds = Vec::new();
    for target in [&default, &restricted] {
        seen.lock().unwrap().clear();
        orchestrator.send_user_message(target, "やあ").await.unwrap();
        while tokio::time::timeout(Duration::from_millis(400), rx.recv())
            .await
            .is_ok()
        {}
        rounds.push(seen.lock().unwrap().first().cloned().expect("1 回は呼ばれること"));
    }
    let count = |names: &Vec<String>, prefix: &str| names.iter().filter(|n| n.starts_with(prefix)).count();

    // 正の対照: 既定の個体には plan が出る（出ないなら下は何も検査しない）。
    assert!(rounds[0].iter().any(|n| n == "plan"), "既定: {:?}", rounds[0]);

    assert!(
        !rounds[1].iter().any(|n| n == "plan"),
        "手分けを切った個体に plan が提示されている: {:?}",
        rounds[1]
    );
    assert_eq!(count(&rounds[1], "ask_"), 2, "委譲は残る: {:?}", rounds[1]);
    assert_eq!(count(&rounds[1], "transfer_to_"), 2, "転送は別の設定: {:?}", rounds[1]);
}

/// 提示されていなくても 1 周目に `plan` を呼び、結果を見たら `ask_*` を 1 本呼び、その答えで終える。
struct PlanAnywayBackend {
    /// 進行役が受け取ったツール結果の本文。
    results: Arc<std::sync::Mutex<Vec<String>>>,
}

#[async_trait::async_trait]
impl LlmBackend for PlanAnywayBackend {
    fn name(&self) -> &str {
        "plan-anyway"
    }
    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        // ワーカー（頼める相手が居ない）は答えるだけ。
        let Some(ask) = req.tools.iter().find(|t| t.name.starts_with("ask_")) else {
            return Ok(reply("ワーカーの答え", Vec::new()));
        };
        let tool_results: Vec<String> = req
            .messages
            .iter()
            .filter(|m| m.tool_call_id.is_some())
            .map(|m| m.content.clone())
            .collect();
        *self.results.lock().unwrap() = tool_results.clone();
        let calls = match tool_results.len() {
            0 => vec![ToolCall {
                id: "call_plan".into(),
                name: "plan".into(),
                args: serde_json::json!({ "tasks": [
                    { "to": "agent_02", "message": "調べて" },
                    { "to": "agent_03", "message": "調べて" },
                ]}),
                extra: None,
            }],
            1 => vec![ToolCall {
                id: "call_ask".into(),
                name: ask.name.clone(),
                args: serde_json::json!({ "message": "調べて" }),
                extra: None,
            }],
            _ => Vec::new(),
        };
        Ok(reply("まとめ", calls))
    }
}

/// 2. 切った個体が `plan` を呼んでも撒かれない。次の周の `ask_*` でターンが終わる。
#[tokio::test]
async fn an_unoffered_plan_call_spreads_nothing_and_the_turn_goes_on() {
    let dir = TempDir::new("call");
    let results = Arc::new(std::sync::Mutex::new(Vec::new()));
    let orchestrator = boot(&dir, Arc::new(PlanAnywayBackend { results: Arc::clone(&results) })).await;
    let workers = two_workers(&orchestrator).await;

    let coordinator = AgentId::from("agent_01");
    let mut spec = AgentSpec::new(coordinator.clone(), "進行役", "tpl");
    spec.connected_agents = workers;
    spec.allow_plan = false;
    orchestrator.create_agent(spec).await.unwrap();
    orchestrator.start_agent(&coordinator).await.unwrap();

    let mut rx = orchestrator.subscribe();
    orchestrator.send_user_message(&coordinator, "調べて").await.unwrap();
    let mut sent: Vec<(String, String)> = Vec::new();
    let mut waves = 0usize;
    while let Ok(Ok(event)) = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
        match event {
            CoreEvent::MessageSent { message } => {
                sent.push((format!("{:?}", message.from), format!("{:?}", message.to)));
            }
            CoreEvent::PlanWaveStarted { .. } => waves += 1,
            _ => {}
        }
    }

    assert_eq!(waves, 0, "波が始まっている");
    let to_workers = sent
        .iter()
        .filter(|(from, to)| from.contains("agent_01") && to.contains("agent_0"))
        .count();
    assert_eq!(to_workers, 1, "進行役からの配送は ask の 1 通だけ: {sent:?}");
    let seen = results.lock().unwrap().clone();
    assert!(
        seen.first().is_some_and(|body| body.contains("`plan` というツールはありません")),
        "提示外の呼び出しには既存の文が返る: {seen:?}"
    );
    assert_eq!(seen.len(), 2, "plan の結果と ask の答えを受け取って終わる: {seen:?}");
    assert!(
        sent.iter().any(|(from, to)| from.contains("agent_01") && to == "User"),
        "進行役の答えが利用者へ返る: {sent:?}"
    );
}

/// 3. 役職を付け替えても値は変わらない。4. 保存 → 再起動で残る。欄の既定は真。
#[tokio::test]
async fn the_setting_survives_a_role_change_and_a_restart() {
    let dir = TempDir::new("persist");
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let id = AgentId::from("agent_01");
    {
        let orchestrator = boot(&dir, Arc::new(ToolProbe { seen: Arc::clone(&seen) })).await;
        orchestrator
            .upsert_template(ModelTemplate::new("tpl", "既定", "mock-model"))
            .await
            .unwrap();
        orchestrator
            .create_agent(AgentSpec::new(AgentId::from("agent_02"), "既定のまま", "tpl"))
            .await
            .unwrap();
        let mut spec = AgentSpec::new(id.clone(), "進行役", "tpl");
        spec.allow_plan = false;
        orchestrator.create_agent(spec.clone()).await.unwrap();
        assert!(!orchestrator.snapshot(&id).await.unwrap().allow_plan, "投影に写る");

        orchestrator
            .upsert_role(AgentRole {
                id: "role_a".into(),
                name: "調査役".into(),
                description: String::new(),
                color: None,
                // 雛形は Construct だけ。`allow_plan` は雛形に無い欄。
                defaults: fuseforks_core::AgentRoleDefaults::default(),
                unknown: Default::default(),
            })
            .await
            .unwrap();
        spec.role_id = Some("role_a".into());
        let after = orchestrator.update_agent(spec).await.unwrap();
        assert!(!after.allow_plan, "役職を付けても偽のまま");
    }

    let saved = std::fs::read_to_string(dir.0.join("world.json")).unwrap();
    assert!(saved.contains("\"allowPlan\": false"), "ワイヤの名前は allowPlan: {saved}");
    assert!(saved.contains("\"allowPlan\": true"), "既定の個体にも書く（skip しない）: {saved}");

    let orchestrator = boot(&dir, Arc::new(ToolProbe { seen })).await;
    assert!(!orchestrator.snapshot(&id).await.unwrap().allow_plan, "再起動後も偽");
    assert!(
        orchestrator.snapshot(&AgentId::from("agent_02")).await.unwrap().allow_plan,
        "既定は真"
    );

    // 欄の無い個体（旧い world.json の形）は真で読む。
    let legacy: AgentSpec =
        serde_json::from_str(r#"{"id":"x","name":"X","modelTemplateId":"tpl"}"#).unwrap();
    assert!(legacy.allow_plan);
}
