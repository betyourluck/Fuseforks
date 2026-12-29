//! 次の候補（Spec 90）の結合テストの土台（`next_steps.rs` と `next_steps_log.rs` が共有する）。
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fuseforks_core::event::CoreEvent;
use fuseforks_core::llm::{
    BackendFactory, BackendResolution, ChatRequest, ChatResponse, Finish, LlmBackend, LlmError, ToolCall, Usage,
};
use fuseforks_core::model::{AgentId, AgentSpec, ModelTemplate, ModelTemplateId};
use fuseforks_core::next_steps::OFFER_NEXT_STEPS;
use fuseforks_core::{ConfigStore, InMemorySecretStore, Orchestrator, OrchestratorConfig};
use serde_json::{Value, json};

pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "fuseforks-next-{tag}-{}-{}",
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

fn response(text: Option<&str>, calls: Vec<ToolCall>, prompt: u64) -> ChatResponse {
    ChatResponse {
        text: text.map(str::to_owned),
        finish: if calls.is_empty() { Finish::Stop } else { Finish::ToolUse },
        tool_calls: calls,
        usage: Usage { prompt, completion: 5, cache_read: 0, cache_write: 0, cache_write_1h: 0, reasoning: 1 },
        grounding: Default::default(),
        reasoning_summary: Vec::new(),
        replay: None,
    }
}

fn call(name: &str, args: Value) -> ToolCall {
    ToolCall { id: format!("c-{name}"), name: name.into(), args, extra: None }
}

/// 「マッテ」の依頼に答える前の待ち合わせ（答えを書いている最中に次を送る場面を作る）。
pub struct Hold {
    /// 待っているサーヴァントの数。
    pub waiting: AtomicUsize,
    pub gate: tokio::sync::Semaphore,
}

/// サーヴァントの側。最後の空でない発話の目印で進路を決める。
struct Servant(Arc<Hold>);

#[async_trait::async_trait]
impl LlmBackend for Servant {
    fn name(&self) -> &str {
        "servant"
    }

    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        let latest = req.messages.iter().rev().map(|m| m.content.as_str()).find(|c| !c.is_empty()).unwrap_or("");
        let tool = |prefix: &str| req.tools.iter().find(|t| t.name.starts_with(prefix)).map(|t| t.name.clone());
        for (mark, prefix) in [("キイテ", "ask_"), ("ワタシテ", "transfer_to_")] {
            if latest.contains(mark)
                && let Some(name) = tool(prefix)
            {
                return Ok(response(None, vec![call(&name, json!({ "message": "タノム" }))], 10));
            }
        }
        if latest.contains("ミンナデ") && tool("plan").is_some() {
            let tasks = json!([{ "to": "b", "message": "タノム" }, { "to": "c", "message": "タノム" }]);
            return Ok(response(None, vec![call("plan", json!({ "tasks": tasks }))], 10));
        }
        if latest.contains("マッテ") {
            self.0.waiting.fetch_add(1, Ordering::SeqCst);
            self.0.gate.acquire().await.unwrap().forget();
        }
        if latest.contains("カラッポ") {
            return Ok(response(None, Vec::new(), 10));
        }
        Ok(response(Some("答えです"), Vec::new(), 10))
    }
}

/// 候補の側の振る舞い。
pub type Reply = Box<dyn Fn() -> Result<ChatResponse, LlmError> + Send + Sync>;

/// 候補を作るモデル。受けた要求を記録し、`gate` の許可が出るまで返さない。
pub struct Generator {
    pub requests: Mutex<Vec<ChatRequest>>,
    pub retried: AtomicUsize,
    pub gate: tokio::sync::Semaphore,
    pub reply: Reply,
}

#[async_trait::async_trait]
impl LlmBackend for Generator {
    fn name(&self) -> &str {
        "generator"
    }

    /// 再試行つきの口。**ここへ来たら契約違反**（S90-3）なので数える。
    async fn chat(&self, _: ChatRequest) -> Result<ChatResponse, LlmError> {
        self.retried.fetch_add(1, Ordering::SeqCst);
        Err(LlmError::EmptyResponse)
    }

    async fn chat_once(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        self.requests.lock().unwrap().push(req);
        self.gate.acquire().await.unwrap().forget();
        (self.reply)()
    }
}

struct Factory {
    hold: Arc<Hold>,
    generator: Arc<Generator>,
    created: Arc<Mutex<Vec<ModelTemplate>>>,
}

impl BackendFactory for Factory {
    fn create(&self, template: &ModelTemplate) -> Result<BackendResolution, LlmError> {
        if template.id.as_str() == "tpl" {
            return Ok(BackendResolution::healthy(Arc::new(Servant(Arc::clone(&self.hold)))));
        }
        self.created.lock().unwrap().push(template.clone());
        Ok(BackendResolution::healthy(Arc::clone(&self.generator) as Arc<dyn LlmBackend>))
    }
}

pub fn offer(args: Value) -> Reply {
    Box::new(move || Ok(response(None, vec![call(OFFER_NEXT_STEPS, args.clone())], 700)))
}

pub fn two_items() -> Reply {
    offer(json!({ "state": "open", "language": "ja", "first": "例を見せて", "second": "表にして" }))
}

pub struct Village {
    pub dir: TempDir,
    pub orchestrator: Orchestrator,
    pub generator: Arc<Generator>,
    pub hold: Arc<Hold>,
    pub created: Arc<Mutex<Vec<ModelTemplate>>>,
    pub events: tokio::sync::broadcast::Receiver<CoreEvent>,
}

pub struct Setup {
    pub reply: Reply,
    /// 画面のある起動か（`OrchestratorConfig::offer_next_steps`）。
    pub screen: bool,
    /// 設定でテンプレートを選んでおくか。
    pub chosen: bool,
    /// 候補のモデルを待たせるか。
    pub held: bool,
    /// `a` が計画の確認 ON か。
    pub review: bool,
}

impl Default for Setup {
    fn default() -> Self {
        Self { reply: two_items(), screen: true, chosen: true, held: false, review: false }
    }
}

/// `a` → `b` / `c`。候補のテンプレートは `gen`（固有スキル ON・単価つき）。
pub async fn village(tag: &str, setup: Setup) -> Village {
    let dir = TempDir::new(tag);
    let generator = Arc::new(Generator {
        requests: Mutex::default(),
        retried: AtomicUsize::new(0),
        gate: tokio::sync::Semaphore::new(if setup.held { 0 } else { 100 }),
        reply: setup.reply,
    });
    let created = Arc::new(Mutex::new(Vec::new()));
    let hold = Arc::new(Hold { waiting: AtomicUsize::new(0), gate: tokio::sync::Semaphore::new(0) });
    let orchestrator = Orchestrator::bootstrap(
        ConfigStore::new(&dir.0),
        Arc::new(Factory { hold: Arc::clone(&hold), generator: Arc::clone(&generator), created: Arc::clone(&created) }),
        Arc::new(InMemorySecretStore::new()),
        OrchestratorConfig {
            run_schedules: false,
            offer_next_steps: setup.screen,
            ..OrchestratorConfig::default()
        },
    )
    .await
    .unwrap();
    orchestrator.set_language(fuseforks_core::world::Language::Ja).await.unwrap();
    orchestrator.upsert_template(ModelTemplate::new("tpl", "既定", "mock-model")).await.unwrap();
    let mut generator_template = ModelTemplate::new("gen", "候補役", "gen-model");
    generator_template.google_search = true;
    generator_template.input_per_mtok = Some(1.0);
    generator_template.output_per_mtok = Some(2.0);
    orchestrator.upsert_template(generator_template).await.unwrap();
    if setup.chosen {
        orchestrator.set_next_steps_template(Some(&ModelTemplateId::from("gen"))).await.unwrap();
    }
    for id in ["a", "b", "c"] {
        let mut spec = AgentSpec::new(AgentId::from(id), id, "tpl");
        spec.plan_review = setup.review && id == "a";
        orchestrator.create_agent(spec).await.unwrap();
    }
    orchestrator.set_connections(&AgentId::from("a"), vec!["b".into(), "c".into()]).await.unwrap();
    for id in ["a", "b", "c"] {
        orchestrator.start_agent(&AgentId::from(id)).await.unwrap();
    }
    let events = orchestrator.subscribe();
    Village { dir, orchestrator, generator, hold, created, events }
}

impl Village {
    pub async fn say(&self, text: &str) {
        self.orchestrator.send_user_message(&AgentId::from("a"), text).await.unwrap();
    }

    /// `n` 回目の結末が付くまで待つ。
    pub async fn settled(&self) -> fuseforks_core::next_steps::NextStepsStatus {
        until(|| self.orchestrator.next_steps_status()).await
    }

    /// 候補のモデルが `n` 回呼ばれるまで待つ。
    pub async fn called(&self, n: usize) {
        until(|| (self.generator.requests.lock().unwrap().len() >= n).then_some(())).await;
    }

    pub fn calls(&self) -> usize {
        self.generator.requests.lock().unwrap().len()
    }

    /// 静かになるまで読み、届いた候補の知らせを返す（統計の便が 1 秒ごとに来るので、窓はそれより短く）。
    pub async fn offered(&mut self) -> Vec<CoreEvent> {
        self.drain().await.into_iter().filter(|e| matches!(e, CoreEvent::NextStepsOffered { .. })).collect()
    }

    pub async fn drain(&mut self) -> Vec<CoreEvent> {
        let mut out = Vec::new();
        while let Ok(Ok(event)) = tokio::time::timeout(Duration::from_millis(500), self.events.recv()).await {
            out.push(event);
        }
        out
    }
}

pub async fn until<T>(mut check: impl FnMut() -> Option<T>) -> T {
    for _ in 0..1_000 {
        if let Some(found) = check() {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("10 秒待っても起きなかった");
}
