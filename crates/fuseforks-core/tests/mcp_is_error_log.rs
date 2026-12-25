//! **MCP が `isError` で返した失敗を、`tool:` 行が `ok=false` と記録する**ことを機械で留める。
//!
//! 結果は実物の `render_tool_output` に作らせる（旗を手で立てると、MCP 側が立て忘れても緑になる）。
//! **負の対照を同じログで取る** — 本文が同じ文面で始まるだけの成功は `ok=true` のまま
//! （本文の文面で判定する実装だと、ここが赤くなる）。
//!
//! **診断の出口はプロセスで 1 つ**（`OnceLock`）なので、ログを読むテストはこのファイルに 1 つだけ。

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fuseforks_core::event::CoreEvent;
use fuseforks_core::llm::{
    ChatRequest, ChatResponse, Finish, LlmBackend, LlmError, Role, ToolCall, Usage,
};
use fuseforks_core::mcp::render_tool_output;
use fuseforks_core::model::{AgentId, AgentSpec, ModelTemplate};
use fuseforks_core::tool::{AgentTool, ToolContext, ToolOutput};
use fuseforks_core::world::Language;
use fuseforks_core::{
    ConfigStore, FixedBackendFactory, InMemorySecretStore, Orchestrator, OrchestratorConfig,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("fuseforks-mcp-is-error-log-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// MCP のワイヤの結果をそのまま返すツール。
struct WireTool {
    name: &'static str,
    wire: &'static str,
}

#[async_trait::async_trait]
impl AgentTool for WireTool {
    fn name(&self) -> &str {
        self.name
    }
    fn description(&self, _language: Language) -> String {
        "テスト用".into()
    }
    fn parameters(&self, _language: Language) -> serde_json::Value {
        serde_json::json!({ "type": "object" })
    }
    async fn call(
        &self,
        ctx: &ToolContext,
        args: &serde_json::Value,
    ) -> fuseforks_core::CoreResult<String> {
        self.call_with_media(ctx, args).await.map(|output| output.text)
    }
    async fn call_with_media(
        &self,
        ctx: &ToolContext,
        _args: &serde_json::Value,
    ) -> fuseforks_core::CoreResult<ToolOutput> {
        let result = serde_json::from_str(self.wire).expect("ワイヤの形が読めること");
        Ok(render_tool_output(&result, ctx.language))
    }
}

/// `limited` → `fine` の順に呼んで答える。モデルが読んだツール結果を控える。
#[derive(Default)]
struct CallsBoth {
    seen: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl LlmBackend for CallsBoth {
    fn name(&self) -> &str {
        "calls-both"
    }

    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        let results: Vec<String> = req
            .messages
            .iter()
            .filter(|m| m.role == Role::Tool)
            .map(|m| m.content.clone())
            .collect();
        let done = results.len();
        *self.seen.lock().unwrap() = results;
        let name = ["limited", "fine"].get(done);
        Ok(ChatResponse {
            text: Some(if name.is_some() { "" } else { "終わり" }.to_owned()),
            tool_calls: name
                .map(|name| ToolCall {
                    id: format!("call_{done}"),
                    name: (*name).to_owned(),
                    args: serde_json::json!({}),
                    extra: None,
                })
                .into_iter()
                .collect(),
            finish: if name.is_some() { Finish::ToolUse } else { Finish::Stop },
            usage: Usage::default(),
            grounding: Default::default(),
            reasoning_summary: Vec::new(),
            replay: None,
        })
    }
}

#[tokio::test]
async fn an_mcp_is_error_result_is_logged_as_a_failure() {
    let dir = TempDir::new();
    let log_path = dir.0.join("fuseforks.log");
    fuseforks_core::open_log(&log_path).expect("ログを開けること");

    let backend = Arc::new(CallsBoth::default());
    let orchestrator = Orchestrator::bootstrap(
        ConfigStore::new(&dir.0),
        Arc::new(FixedBackendFactory::new(backend.clone())),
        Arc::new(InMemorySecretStore::new()),
        OrchestratorConfig {
            schedule_interval: Duration::from_secs(3600),
            ..OrchestratorConfig::default()
        },
    )
    .await
    .expect("bootstrap できること");
    orchestrator.set_language(Language::Ja).await.unwrap();
    orchestrator
        .upsert_template(ModelTemplate::new("tpl", "既定", "mock-model"))
        .await
        .unwrap();
    for tool in [
        WireTool {
            name: "limited",
            wire: r#"{"content":[{"type":"text","text":"rate limit"}],"isError":true}"#,
        },
        WireTool {
            name: "fine",
            wire: r#"{"content":[{"type":"text","text":"ツールはエラーを返しました:\nという記事"}],"isError":false}"#,
        },
    ] {
        orchestrator.register_tool(Arc::new(tool)).await;
    }

    let agent = AgentId::from("agent_log");
    orchestrator
        .create_agent(AgentSpec::new(agent.clone(), "調べ係", "tpl"))
        .await
        .unwrap();
    orchestrator.start_agent(&agent).await.unwrap();

    let mut rx = orchestrator.subscribe();
    orchestrator.send_user_message(&agent, "調べて").await.unwrap();
    let events = drain_until_quiet(&mut rx, Duration::from_millis(400)).await;

    let body = std::fs::read_to_string(&log_path).expect("ログが読めること");
    assert!(
        body.contains("tool: agent=agent_log round=1 name=limited ok=false "),
        "isError は ok=false:\n{body}"
    );
    assert!(
        body.contains("tool: agent=agent_log round=2 name=fine ok=true "),
        "文面が同じだけの成功は ok=true:\n{body}"
    );

    // 会話ペインのツール行も同じ値を読む（ログと食い違わない）。
    let invoked: Vec<(String, bool)> = events
        .into_iter()
        .filter_map(|event| match event {
            CoreEvent::ToolInvoked { tool, ok, .. } => Some((tool, ok)),
            _ => None,
        })
        .collect();
    assert_eq!(invoked, [("limited".to_owned(), false), ("fine".to_owned(), true)]);

    // モデルへ返す本文は変えない。会話も止めない。
    assert_eq!(
        *backend.seen.lock().unwrap(),
        [
            "ツールはエラーを返しました:\nrate limit",
            "ツールはエラーを返しました:\nという記事"
        ]
    );
}

async fn drain_until_quiet(
    rx: &mut tokio::sync::broadcast::Receiver<CoreEvent>,
    quiet: Duration,
) -> Vec<CoreEvent> {
    let mut out = Vec::new();
    loop {
        match tokio::time::timeout(quiet, rx.recv()).await {
            Ok(Ok(event)) => out.push(event),
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {}
            _ => break,
        }
    }
    out
}
