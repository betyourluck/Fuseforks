//! `goal` ツールと提案の計器の書式（Spec 92 P3・契約の instruments）。
//!
//! ログの出力先はプロセスに 1 つなので、このファイルはテストを 1 本だけ持つ（`goals_log.rs` と同じ理由）。
//! 土台は `goal_tool.rs` と同じ台本のバックエンド。

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fuseforks_core::goal::{Goal, GoalDraft, MAX_MEMO_CHARS};
use fuseforks_core::llm::{ChatRequest, ChatResponse, Finish, LlmBackend, LlmError, Role, ToolCall, Usage};
use fuseforks_core::model::{AgentId, AgentSpec, ModelTemplate};
use fuseforks_core::{ConfigStore, FixedBackendFactory, InMemorySecretStore, Orchestrator, OrchestratorConfig};
use serde_json::{Value, json};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "fuseforks-goal-tool-log-{tag}-{}-{}",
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

fn lines<'a>(text: &'a str, needle: &str) -> Vec<&'a str> {
    text.lines().filter(|line| line.contains(needle)).collect()
}

fn field<'a>(line: &'a str, key: &str) -> &'a str {
    let start = line.find(&format!("{key}=")).unwrap_or_else(|| panic!("{key}= が無い: {line}")) + key.len() + 1;
    line[start..].split_whitespace().next().unwrap_or("")
}

#[tokio::test]
async fn the_tool_lines_are_written_in_the_frozen_form() {
    let dir = TempDir::new("log");
    let log = dir.0.join("fuseforks.log");
    fuseforks_core::open_log(&log).expect("開けること");
    let backend = Arc::new(Recorder::default());
    let orchestrator = village(&dir, Arc::clone(&backend)).await;
    let goal = new_goal(&orchestrator, "移行").await;

    goal_call(&orchestrator, &backend, json!({ "op": "note", "text": "秘密の進み具合" })).await;
    goal_call(&orchestrator, &backend, json!({ "op": "propose_next", "after_minutes": 30, "message": "秘密の一つ目" })).await;
    goal_call(&orchestrator, &backend, json!({ "op": "propose_next", "after_minutes": 45, "message": "秘密の二つ目です" })).await;
    orchestrator.reject_goal_proposal(&goal.id).await.unwrap();
    goal_call(&orchestrator, &backend, json!({ "op": "propose_next", "after_minutes": 60, "message": "秘密の三つ目" })).await;
    orchestrator.approve_goal_proposal(&goal.id, false).await.unwrap();
    // 断りのうち、行を出すのは「いっぱい」だけ（空・長すぎは出さない）。
    goal_call(&orchestrator, &backend, json!({ "op": "note", "text": "" })).await;
    orchestrator.set_goal_memo(&goal.id, "あ".repeat(MAX_MEMO_CHARS)).await.unwrap();
    goal_call(&orchestrator, &backend, json!({ "op": "note", "text": "入らない" })).await;

    let text = std::fs::read_to_string(&log).unwrap();
    let notes = lines(&text, "goal note:");
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert_eq!(field(notes[0], "goal"), goal.id);
    assert_eq!(field(notes[0], "agent"), "agent_01");
    assert_eq!(field(notes[0], "chars"), "7");
    assert_eq!(field(notes[0], "outcome"), "ok");
    assert_eq!(field(notes[1], "outcome"), "full");
    assert_eq!(field(notes[1], "chars"), "4");

    let proposes = lines(&text, "goal propose:");
    assert_eq!(proposes.len(), 3, "{proposes:?}");
    assert_eq!(
        (field(proposes[0], "after_minutes"), field(proposes[0], "chars"), field(proposes[0], "replaced")),
        ("30", "6", "no")
    );
    assert_eq!(
        (field(proposes[1], "after_minutes"), field(proposes[1], "chars"), field(proposes[1], "replaced")),
        ("45", "8", "yes")
    );
    assert_eq!(field(proposes[2], "replaced"), "no", "却下の後の提案は置き換えではない");
    assert_eq!(field(proposes[2], "agent"), "agent_01");

    let decisions = lines(&text, "goal proposal:");
    assert_eq!(decisions.len(), 2, "{decisions:?}");
    assert_eq!(field(decisions[0], "decision"), "rejected");
    assert_eq!(field(decisions[1], "decision"), "approved");
    assert_eq!(field(decisions[1], "goal"), goal.id);

    for secret in ["秘密", "入らない", "旧 API"] {
        assert!(!text.contains(secret), "本文（目的・メモ・提案の文）をログに書かない: {secret}");
    }
}
