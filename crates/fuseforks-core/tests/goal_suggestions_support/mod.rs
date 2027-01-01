//! 目標の案（Spec 93）の結合テストの土台（`goal_suggestions.rs` と `goal_suggestions_log.rs` が共有する）。
#![allow(dead_code)]

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fuseforks_core::event::CoreEvent;
use fuseforks_core::llm::{ChatRequest, ChatResponse, Finish, LlmBackend, LlmError, Role, ToolCall, Usage};
use fuseforks_core::model::{AgentId, AgentSpec, Endpoint, ModelTemplate};
use fuseforks_core::world::Language;
use fuseforks_core::{ConfigStore, FixedBackendFactory, InMemorySecretStore, Orchestrator, OrchestratorConfig};
use serde_json::{Value, json};

pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "fuseforks-suggest-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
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

/// 最後の空でない発話の目印で進路を決めるモデル。「テイアン」を見たら、積んである引数で `suggest_goal` を呼ぶ。
#[derive(Default)]
pub struct Model {
    /// 1 回の応答で呼ぶ引数の束。
    pub steps: Mutex<VecDeque<Vec<Value>>>,
    pub requests: Mutex<Vec<ChatRequest>>,
}

#[async_trait::async_trait]
impl LlmBackend for Model {
    fn name(&self) -> &str {
        "model"
    }

    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        self.requests.lock().unwrap().push(req.clone());
        let latest = req.messages.iter().rev().map(|m| m.content.as_str()).find(|c| !c.is_empty()).unwrap_or("");
        let tool = |prefix: &str| req.tools.iter().find(|t| t.name.starts_with(prefix)).map(|t| t.name.clone());
        let mut calls: Vec<(String, Value)> = Vec::new();
        if latest.contains("キイテ") {
            calls.extend(tool("ask_").map(|name| (name, json!({ "message": "テイアン" }))));
        } else if latest.contains("ワタシテ") {
            calls.extend(tool("transfer_to_").map(|name| (name, json!({ "message": "テイアン" }))));
        } else if latest.contains("ミンナデ") || latest.contains("タバネデ") {
            let message = if latest.contains("ミンナデ") { "テイアン" } else { "オウム" };
            let tasks = json!([{ "to": "b", "message": message }, { "to": "c", "message": "タノム" }]);
            calls.extend(tool("plan").map(|name| (name, json!({ "tasks": tasks }))));
        } else if latest.contains("テイアン") && tool("suggest_goal").is_some() {
            let step = self.steps.lock().unwrap().pop_front().unwrap_or_default();
            calls.extend(step.into_iter().map(|args| ("suggest_goal".to_owned(), args)));
        }
        // 「オウム」を頼まれたら、束ねの中に目印を返す（束ねのターンで提案させるため）。
        let text = if latest.contains("オウム") { "テイアン" } else { "答えです" };
        let tool_calls: Vec<ToolCall> = calls
            .into_iter()
            .enumerate()
            .map(|(i, (name, args))| ToolCall { id: format!("c{i}"), name, args, extra: None })
            .collect();
        Ok(ChatResponse {
            finish: if tool_calls.is_empty() { Finish::Stop } else { Finish::ToolUse },
            text: tool_calls.is_empty().then(|| text.to_owned()),
            tool_calls,
            usage: Usage { prompt: 10, completion: 5, cache_read: 0, cache_write: 0, cache_write_1h: 0, reasoning: 0 },
            grounding: Default::default(),
            reasoning_summary: Vec::new(),
            replay: None,
        })
    }
}

pub struct Village {
    pub dir: TempDir,
    pub orchestrator: Orchestrator,
    pub model: Arc<Model>,
    pub events: tokio::sync::broadcast::Receiver<CoreEvent>,
}

pub async fn boot(dir: &TempDir, model: Arc<Model>, screen: bool) -> Orchestrator {
    Orchestrator::bootstrap(
        ConfigStore::new(dir.0.join("village")),
        Arc::new(FixedBackendFactory::new(model as Arc<dyn LlmBackend>)),
        Arc::new(InMemorySecretStore::new()),
        OrchestratorConfig { run_schedules: false, offer_goal_suggestions: screen, ..OrchestratorConfig::default() },
    )
    .await
    .expect("起動できること")
}

/// `a` → `b` / `c`。`allowed` の個体だけ提案を許す。
pub async fn village(tag: &str, allowed: &[&str], screen: bool, language: Language) -> Village {
    let dir = TempDir::new(tag);
    let model = Arc::new(Model::default());
    let orchestrator = boot(&dir, Arc::clone(&model), screen).await;
    orchestrator.set_language(language).await.unwrap();
    orchestrator.upsert_template(ModelTemplate::new("tpl", "既定", "mock-model")).await.unwrap();
    for id in ["a", "b", "c"] {
        let mut spec = AgentSpec::new(AgentId::from(id), id, "tpl");
        spec.allow_goal_suggestions = allowed.contains(&id);
        // 広場ログの抜粋に目印が混ざると、進路が狂う。
        spec.hears_room_log = false;
        orchestrator.create_agent(spec).await.unwrap();
    }
    orchestrator.set_connections(&AgentId::from("a"), vec!["b".into(), "c".into()]).await.unwrap();
    for id in ["a", "b", "c"] {
        orchestrator.start_agent(&AgentId::from(id)).await.unwrap();
    }
    let events = orchestrator.subscribe();
    Village { dir, orchestrator, model, events }
}

pub async fn ja(tag: &str) -> Village {
    village(tag, &["a", "b"], true, Language::Ja).await
}

impl Village {
    /// 閉じて、`change` でファイルを書き換えてから開き直す。`a` だけ起動する。
    pub async fn restart(self, change: impl FnOnce(&std::path::Path)) -> Self {
        let path = self.goals_path();
        let Self { dir, orchestrator, model, events } = self;
        orchestrator.shutdown().await;
        drop((orchestrator, events));
        change(&path);
        // 終わりかけのタスクが会話の保存先を離すまで待つ。
        let db = dir.0.join("village").join("sessions.redb");
        for _ in 0..500 {
            if redb_is_free(&db) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let orchestrator = boot(&dir, Arc::clone(&model), true).await;
        orchestrator.start_agent(&AgentId::from("a")).await.unwrap();
        let events = orchestrator.subscribe();
        Self { dir, orchestrator, model, events }
    }

    /// 利用者宛ての答えが届くまで待つ。途中の知らせを返す。
    pub async fn answered(&mut self) -> Vec<CoreEvent> {
        let mut seen = Vec::new();
        loop {
            let event = tokio::time::timeout(Duration::from_secs(10), self.events.recv())
                .await
                .expect("10 秒待っても答えが届かない")
                .unwrap();
            let done = matches!(&event, CoreEvent::MessageSent { message }
                if matches!(message.from, Endpoint::Agent { .. }) && message.to == Endpoint::User);
            seen.push(event);
            if done {
                return seen;
            }
        }
    }

    /// `a` へ 1 通送り、そのターンで送られた要求を返す。
    pub async fn say(&mut self, text: &str) -> Vec<ChatRequest> {
        let before = self.model.requests.lock().unwrap().len();
        self.orchestrator.send_user_message(&AgentId::from("a"), text).await.unwrap();
        self.answered().await;
        self.model.requests.lock().unwrap().split_off(before)
    }

    /// 1 ターンで `args` を順に呼ばせ、モデルが読んだ結果を返す。
    pub async fn suggest_all(&mut self, args: Vec<Value>) -> Vec<String> {
        let n = args.len();
        self.model.steps.lock().unwrap().push_back(args);
        results(&self.say("テイアン").await, n)
    }

    pub async fn suggest(&mut self, args: Value) -> String {
        self.suggest_all(vec![args]).await.remove(0)
    }

    pub fn goals_path(&self) -> PathBuf {
        self.dir.0.join("village").join("goals.json")
    }

    pub fn saved(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.goals_path()).unwrap()).unwrap()
    }

    /// 以後の保存を失敗させる（置き場をフォルダでふさぐ）。
    pub fn break_store(&self) {
        let _ = std::fs::remove_file(self.goals_path());
        std::fs::create_dir(self.goals_path()).unwrap();
    }
}

fn redb_is_free(path: &std::path::Path) -> bool {
    fuseforks_core::session_store::SessionStore::open(path).is_ok()
}

/// 最後に渡ったツールの結果（新しいほうから `n` 件を、呼んだ順で）。
pub fn results(requests: &[ChatRequest], n: usize) -> Vec<String> {
    let last = requests.last().expect("要求がある");
    let mut out: Vec<String> =
        last.messages.iter().filter(|m| m.role == Role::Tool).map(|m| m.content.clone()).collect();
    out.split_off(out.len().checked_sub(n).expect("`suggest_goal` が呼ばれていない"))
}

pub fn good(title: &str) -> Value {
    json!({
        "scope": "multi_run", "title": title,
        "objective": "旧 API の呼び出しを調べて置き換える", "done_when": "旧 API の呼び出しが 0 件",
    })
}

pub fn with(mut args: Value, extra: Value) -> Value {
    args.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    args
}
