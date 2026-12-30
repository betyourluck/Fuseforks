//! **■ は、モデルの呼び出しの最中でもターンを止める**（Spec 91・`data_contract` の `hard_stop`）。
//!
//! # 何を確かめるか
//!
//! 1. 返らない呼び出しの最中に打ち切ると、1 秒以内にターンが打ち切りとして閉じる。呼び出しの future は
//!    落とされ、後始末（System 行・履歴の注記・`Record::Turn`・カードの累計）が揃う
//! 2. 切った呼び出しの払いは**入力の見積もり**（メッセージの本文 + 提示したツール定義のバイト数 ÷ 4）で、
//!    記録・カード・予算が同じ数になる。出力は 0。見積もりの印 `estimatedCalls` が付く。
//!    コンテキスト使用率の輪の分子（`lastPromptTokens`）には書かない
//! 3. 委譲された個体を切ると、依頼主へ打ち切りの返事が戻り、依頼主のターンは続く
//! 4. まとめ呼び出しの最中に切っても同じ扱い
//! 5. 切ってよいと申告したツール（MCP 由来）は呼び出しの最中に切れ、申告していないツールは走り終える
//!
//! # スタブの作り
//!
//! `chat` だけを実装する（`chat_cancellable` は trait の既定）。**切るのは既定の実装の側**なので、
//! 結合テストの 50 余りのバックエンドと同じ条件で確かめられる。返らない呼び出しは
//! `std::future::pending` で、落とされたことは Drop の旗で見る。
//!
//! 診断の出口はプロセスで 1 つ（`OnceLock`）なので、このファイルのテストは 1 つのログを共有し、
//! 個体の id で行を引く。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use fuseforks_core::event::CoreEvent;
use fuseforks_core::llm::{
    ChatRequest, ChatResponse, Finish, LlmBackend, LlmError, Role, ToolCall, Usage,
};
use fuseforks_core::model::{AgentId, AgentSpec, Endpoint, ModelTemplate};
use fuseforks_core::world::Language;
use fuseforks_core::{
    AgentTool, ConfigStore, FixedBackendFactory, InMemorySecretStore, Orchestrator,
    OrchestratorConfig, ToolContext,
};
use tokio::sync::broadcast::Receiver;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "fuseforks-hard-stop-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst),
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

/// このファイルのテストが共有するログ（最初に決まった宛先が勝つ）。
fn log_path() -> &'static PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let path = std::env::temp_dir().join(format!("fuseforks-hard-stop-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&path);
        fuseforks_core::open_log(&path).expect("ログを開けること");
        path
    })
}

fn log_lines(needle: &str) -> Vec<String> {
    std::fs::read_to_string(log_path())
        .unwrap_or_default()
        .lines()
        .filter(|line| line.contains(needle))
        .map(str::to_owned)
        .collect()
}

const TINY: Usage = Usage {
    prompt: 10,
    completion: 2,
    cache_read: 0,
    cache_write: 0,
    cache_write_1h: 0,
    reasoning: 0,
};

fn answer(text: &str) -> ChatResponse {
    ChatResponse {
        text: Some(text.to_owned()),
        tool_calls: Vec::new(),
        finish: Finish::Stop,
        usage: TINY,
        grounding: Default::default(),
        reasoning_summary: Vec::new(),
        replay: None,
    }
}

fn tool_call(name: &str, args: serde_json::Value) -> ChatResponse {
    ChatResponse {
        text: Some(String::new()),
        tool_calls: vec![ToolCall {
            id: "call_1".into(),
            name: name.to_owned(),
            args,
            extra: None,
        }],
        finish: Finish::ToolUse,
        usage: TINY,
        grounding: Default::default(),
        reasoning_summary: Vec::new(),
        replay: None,
    }
}

/// 落とされたら旗を立てる。
struct DropFlag(Arc<AtomicBool>);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// 1 回の呼び出しの振る舞い。
#[derive(Clone)]
enum Step {
    /// 返らない。
    Hang,
    /// 本文で答える。
    Text(&'static str),
    /// ツールを 1 本呼ぶ。
    Tool(&'static str),
}

/// 呼び出しの番号で振る舞いを決めるスタブ。台本が尽きたら本文で答える。
struct Scripted {
    steps: Vec<Step>,
    calls: AtomicU32,
    started: tokio::sync::mpsc::UnboundedSender<u32>,
    dropped: Arc<AtomicBool>,
    seen: Mutex<Vec<ChatRequest>>,
}

impl Scripted {
    fn new(steps: Vec<Step>) -> (Arc<Self>, tokio::sync::mpsc::UnboundedReceiver<u32>) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        (
            Arc::new(Self {
                steps,
                calls: AtomicU32::new(0),
                started: tx,
                dropped: Arc::new(AtomicBool::new(false)),
                seen: Mutex::new(Vec::new()),
            }),
            rx,
        )
    }

    fn request(&self, index: usize) -> ChatRequest {
        self.seen.lock().unwrap()[index].clone()
    }
}

#[async_trait::async_trait]
impl LlmBackend for Scripted {
    fn name(&self) -> &str {
        "scripted"
    }

    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        self.seen.lock().unwrap().push(req);
        let step = self.steps.get(n as usize - 1).cloned().unwrap_or(Step::Text("台本の外"));
        let _ = self.started.send(n);
        match step {
            Step::Hang => {
                let _flag = DropFlag(Arc::clone(&self.dropped));
                std::future::pending::<()>().await;
                unreachable!("返らない呼び出し")
            }
            Step::Text(text) => Ok(answer(text)),
            Step::Tool(name) => Ok(tool_call(name, serde_json::json!({}))),
        }
    }
}

/// こちらで数える入力の見積もり（契約 `hard_stop` 6）。メッセージの本文 + ツール定義（名前・説明・
/// 引数の JSON）の UTF-8 バイト数を 4 で割って切り上げる。
fn estimated_prompt(req: &ChatRequest) -> (u64, u64) {
    let messages: usize = req.messages.iter().map(|m| m.content.len()).sum();
    let tools: usize = req
        .tools
        .iter()
        .map(|t| t.name.len() + t.description.len() + t.parameters.to_string().len())
        .sum();
    (
        (messages + tools).div_ceil(4) as u64,
        messages.div_ceil(4) as u64,
    )
}

/// 即答する同梱ふうのツール（提示されるツール定義を 1 つ持たせるため）。
struct QuickTool;

#[async_trait::async_trait]
impl AgentTool for QuickTool {
    fn name(&self) -> &str {
        "quick_probe"
    }
    fn description(&self, _language: Language) -> String {
        "すぐ返る試験用のツール。説明文はツール定義のバイト数に数えられる。".into()
    }
    fn parameters(&self, _language: Language) -> serde_json::Value {
        serde_json::json!({ "type": "object", "properties": { "note": { "type": "string" } } })
    }
    async fn call(&self, _ctx: &ToolContext, _args: &serde_json::Value) -> fuseforks_core::CoreResult<String> {
        Ok("ok".into())
    }
}

/// 門が開くまで返らないツール。`cut` が真なら「打ち切りで切ってよい」と申告する（MCP 由来のツールと同じ）。
struct GatedTool {
    name: &'static str,
    cut: bool,
    started: tokio::sync::mpsc::UnboundedSender<()>,
    gate: Arc<tokio::sync::Semaphore>,
    dropped: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
}

#[async_trait::async_trait]
impl AgentTool for GatedTool {
    fn name(&self) -> &str {
        self.name
    }
    fn description(&self, _language: Language) -> String {
        "門が開くまで返らない試験用のツール".into()
    }
    fn parameters(&self, _language: Language) -> serde_json::Value {
        serde_json::json!({ "type": "object" })
    }
    async fn call(&self, _ctx: &ToolContext, _args: &serde_json::Value) -> fuseforks_core::CoreResult<String> {
        let _ = self.started.send(());
        let mut flag = DropFlag(Arc::clone(&self.dropped));
        self.gate.acquire().await.expect("門は閉じない").forget();
        // 走り終えたら「落とされた」とは数えない。
        flag.0 = Arc::new(AtomicBool::new(false));
        self.finished.store(true, Ordering::SeqCst);
        Ok("門が開いた".into())
    }
    fn cut_on_interrupt(&self) -> bool {
        self.cut
    }
}

async fn boot(dir: &TempDir, backend: Arc<dyn LlmBackend>, budget: Option<u64>) -> Orchestrator {
    let _ = log_path();
    if let Some(ceiling) = budget {
        std::fs::write(dir.0.join("world.json"), format!(r#"{{ "tokenBudget": {ceiling} }}"#)).unwrap();
    }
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
    orchestrator.set_language(Language::Ja).await.unwrap();
    orchestrator
        .upsert_template(ModelTemplate::new("tpl", "既定", "mock-model"))
        .await
        .unwrap();
    orchestrator
}

async fn spawn_agent(orchestrator: &Orchestrator, id: &str, name: &str, connect: &[&AgentId], max_rounds: Option<u8>) -> AgentId {
    let agent = AgentId::from(id);
    let mut spec = AgentSpec::new(agent.clone(), name, "tpl");
    spec.connected_agents = connect.iter().map(|id| (*id).clone()).collect();
    spec.max_tool_iterations = max_rounds;
    orchestrator.create_agent(spec).await.unwrap();
    orchestrator.start_agent(&agent).await.unwrap();
    agent
}

/// `TurnInterrupted` が来るまで待つ。来なければ `None`（切れていない）。
async fn wait_interrupted(rx: &mut Receiver<CoreEvent>, agent: &AgentId, within: Duration) -> Option<Vec<CoreEvent>> {
    let mut events = Vec::new();
    let deadline = tokio::time::Instant::now() + within;
    loop {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Ok(event)) => {
                let hit = matches!(&event, CoreEvent::TurnInterrupted { agent_id, .. } if agent_id == agent);
                events.push(event);
                if hit {
                    return Some(events);
                }
            }
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
            _ => return None,
        }
    }
}

/// 静穏窓は統計の周期（1 秒）より短く取る（#86）。
async fn drain(rx: &mut Receiver<CoreEvent>, quiet: Duration) -> Vec<CoreEvent> {
    let mut events = Vec::new();
    while let Ok(Ok(event)) = tokio::time::timeout(quiet, rx.recv()).await {
        events.push(event);
    }
    events
}

/// 今の会話の `kind: "turn"` の記録。
async fn turn_records(orchestrator: &Orchestrator, dir: &TempDir) -> Vec<serde_json::Value> {
    let out = dir.0.join("export.jsonl");
    let session = orchestrator.current_session();
    orchestrator.export_session(&session, &out).await.expect("書き出せること");
    std::fs::read_to_string(&out)
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|v| v.get("kind").and_then(|k| k.as_str()) == Some("turn"))
        .collect()
}

/// 1・2: 返らない呼び出しの最中に切る。後始末が揃い、払いは入力の見積もりで 3 箇所が同じ数になる。
#[tokio::test]
async fn a_stop_cuts_the_model_call_in_flight_and_settles_an_estimate() {
    let dir = TempDir::new("in-flight");
    let (backend, mut started) = Scripted::new(vec![Step::Hang, Step::Text("二つ目の答え")]);
    let orchestrator = boot(&dir, backend.clone(), None).await;
    orchestrator.register_tool(Arc::new(QuickTool)).await;
    let id = spawn_agent(&orchestrator, "agent_cut1", "ザリ", &[], None).await;

    let mut rx = orchestrator.subscribe();
    orchestrator.send_user_message(&id, "長い調べものをして").await.unwrap();
    assert_eq!(started.recv().await, Some(1), "1 回目の呼び出しが始まった");

    let pressed = std::time::Instant::now();
    orchestrator.interrupt_turn(&id).await;
    let events = wait_interrupted(&mut rx, &id, Duration::from_secs(2))
        .await
        .expect("呼び出しの最中でも 2 秒以内に打ち切りで閉じる");
    assert!(pressed.elapsed() < Duration::from_secs(1), "1 秒以内に切れる: {:?}", pressed.elapsed());
    assert!(backend.dropped.load(Ordering::SeqCst), "呼び出しの future を落としている");
    assert_eq!(backend.calls.load(Ordering::SeqCst), 1, "送り直していない");
    assert!(
        !events.iter().any(|e| matches!(e, CoreEvent::AgentFailed { .. })),
        "打ち切りは失敗ではない: {events:?}"
    );

    // 払い: 入力の見積もり。ツール定義を数える。
    let (expected, messages_only) = estimated_prompt(&backend.request(0));
    assert!(expected > messages_only, "この個体はツールを提示されている（定義のぶん見積もりが増える）");

    let records = turn_records(&orchestrator, &dir).await;
    assert_eq!(records.len(), 1, "打ち切ったターンの記録は 1 件: {records:#?}");
    let r = &records[0];
    assert_eq!(r["stop"]["kind"], "interrupted");
    assert_eq!(r["rounds"], 1, "送った呼び出しは 1 周に数える");
    assert_eq!(r["prompt"], expected, "入力は見積もり（本文 + ツール定義）");
    assert_eq!(r["completion"], 0, "出力は 0（分からないものを作らない）");
    assert_eq!(r["cached"], 0);
    assert_eq!(r["estimatedCalls"], 1, "見積もりの印");

    let snapshot = orchestrator.snapshot(&id).await.unwrap();
    assert_eq!(snapshot.total_tokens, expected, "カードの累計も同じ数");
    assert_eq!(snapshot.last_prompt_tokens, None, "コンテキスト使用率の輪の分子には書かない（実測だけの欄）");

    // System 行（会話ペイン）。
    let log = orchestrator.message_log(None).await;
    assert!(
        log.iter().any(|m| m.from == Endpoint::System && m.content.contains("打ち切りました")),
        "打ち切りの System 行: {log:#?}"
    );

    // 計器。
    let lines = log_lines("turn interrupted: agent=agent_cut1");
    assert_eq!(lines.len(), 1, "行は 1 本: {lines:?}");
    assert!(lines[0].contains("cut=llm"), "{}", lines[0]);
    assert!(lines[0].contains("usage=estimated"), "{}", lines[0]);
    assert!(log_lines("turn failed: agent=agent_cut1").is_empty(), "失敗を名乗らない");

    // 次の依頼はふつうに通り、履歴に打ち切りの注記がある。
    orchestrator.send_user_message(&id, "では短く答えて").await.unwrap();
    assert_eq!(started.recv().await, Some(2));
    let _ = drain(&mut rx, Duration::from_millis(400)).await;
    let second = backend.request(1);
    assert!(
        second.messages.iter().any(|m| m.role == Role::Assistant && m.content.contains("打ち切")),
        "履歴に打ち切りの注記: {:#?}",
        second.messages.iter().map(|m| (&m.role, &m.content)).collect::<Vec<_>>()
    );
    let log = orchestrator.message_log(None).await;
    assert!(log.iter().any(|m| m.content == "二つ目の答え"), "次の依頼に答えている");
    let records = turn_records(&orchestrator, &dir).await;
    assert_eq!(records.len(), 2);
    assert!(records[1].get("estimatedCalls").is_none(), "見積もりの無いターンは欄を書かない: {}", records[1]);
    assert_eq!(
        orchestrator.snapshot(&id).await.unwrap().last_prompt_tokens,
        Some(TINY.prompt),
        "実測の呼び出しは輪の分子に書く"
    );
}

/// 役で振る舞いを分けるスタブ: `ask_*` を持つ側（進行役）は 1 度だけ頼み、結果を引用して終える。
/// 持たない側（ワーカー）は返らない。
struct LeadAsksHangingWorker {
    worker_started: tokio::sync::mpsc::UnboundedSender<()>,
    worker_request: Mutex<Option<ChatRequest>>,
    lead_calls: AtomicU32,
    /// 進行役が頼むときの本文。
    ask_body: String,
}

#[async_trait::async_trait]
impl LlmBackend for LeadAsksHangingWorker {
    fn name(&self) -> &str {
        "lead-asks-hanging-worker"
    }

    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        let tiny = Usage { prompt: 1, completion: 1, ..TINY };
        if let Some(ask) = req.tools.iter().find(|t| t.name.starts_with("ask_")) {
            self.lead_calls.fetch_add(1, Ordering::SeqCst);
            if let Some(result) = req.messages.iter().rev().find(|m| m.role == Role::Tool) {
                let mut response = answer(&format!("結果: {}", result.content));
                response.usage = tiny;
                return Ok(response);
            }
            let mut response = tool_call(&ask.name, serde_json::json!({ "message": self.ask_body }));
            response.usage = tiny;
            return Ok(response);
        }
        *self.worker_request.lock().unwrap() = Some(req);
        let _ = self.worker_started.send(());
        std::future::pending::<()>().await;
        unreachable!("返らない呼び出し")
    }
}

/// 3: 委譲された個体を切ると、依頼主へ打ち切りの返事が戻り、依頼主のターンは続く。
#[tokio::test]
async fn cutting_a_delegated_worker_returns_the_interrupted_reply_to_the_requester() {
    let dir = TempDir::new("delegated");
    let (tx, mut worker_started) = tokio::sync::mpsc::unbounded_channel();
    let backend = Arc::new(LeadAsksHangingWorker {
        worker_started: tx,
        worker_request: Mutex::new(None),
        lead_calls: AtomicU32::new(0),
        ask_body: "調査して".into(),
    });
    let orchestrator = boot(&dir, backend.clone(), None).await;
    let worker = spawn_agent(&orchestrator, "agent_cutw", "ワーカー", &[], None).await;
    let lead = spawn_agent(&orchestrator, "agent_cutl", "進行役", &[&worker], None).await;

    let mut rx = orchestrator.subscribe();
    orchestrator.send_user_message(&lead, "調べて").await.unwrap();
    worker_started.recv().await.expect("ワーカーの呼び出しが始まった");

    orchestrator.interrupt_turn(&worker).await;
    wait_interrupted(&mut rx, &worker, Duration::from_secs(2))
        .await
        .expect("ワーカーの呼び出しの最中でも 2 秒以内に閉じる");
    let _ = drain(&mut rx, Duration::from_millis(500)).await;

    assert_eq!(backend.lead_calls.load(Ordering::SeqCst), 2, "進行役は結果を受けて 2 周目へ進む");
    let log = orchestrator.message_log(None).await;
    let reply = log
        .iter()
        .find(|m| m.to == Endpoint::User && m.content.starts_with("結果: "))
        .unwrap_or_else(|| panic!("進行役は利用者へ答える: {log:#?}"));
    assert!(reply.content.contains("打ち切"), "ask の結果は打ち切りの返事: {}", reply.content);
}

/// 2（予算）: 切った呼び出しの見積もりが財布から引かれ、同じ因果の次の呼び出しが予約できない。
///
/// 天井 4,000（実効）。進行役 1 周目 = 1 + 1×4 = 5。ワーカーは床 1,000 を予約して切られ、入力の見積もりは
/// 頼んだ本文（ASCII 12,000 字 = 3,000 トークン）を含むので 3,000 を超える → 残りは 995 未満で、進行役の
/// 2 周目は床 1,000 を予約できない。**予約を返す実装では残りが 3,995 で、2 周目が通って利用者へ答える。**
#[tokio::test]
async fn the_estimate_of_a_cut_call_is_debited_from_the_budget() {
    let dir = TempDir::new("budget");
    let (tx, mut worker_started) = tokio::sync::mpsc::unbounded_channel();
    let backend = Arc::new(LeadAsksHangingWorker {
        worker_started: tx,
        worker_request: Mutex::new(None),
        lead_calls: AtomicU32::new(0),
        ask_body: "x".repeat(12_000),
    });
    let orchestrator = boot(&dir, backend.clone(), Some(4_000)).await;
    let worker = spawn_agent(&orchestrator, "agent_bdgw", "ワーカー", &[], None).await;
    let lead = spawn_agent(&orchestrator, "agent_bdgl", "進行役", &[&worker], None).await;

    let mut rx = orchestrator.subscribe();
    orchestrator.send_user_message(&lead, "調べて").await.unwrap();
    worker_started.recv().await.expect("ワーカーの呼び出しが始まった");
    orchestrator.interrupt_turn(&worker).await;
    wait_interrupted(&mut rx, &worker, Duration::from_secs(2))
        .await
        .expect("ワーカーの呼び出しの最中でも 2 秒以内に閉じる");
    let _ = drain(&mut rx, Duration::from_millis(500)).await;

    let request = backend.worker_request.lock().unwrap().clone().expect("ワーカーの要求");
    let (expected, _) = estimated_prompt(&request);
    assert!(expected > 3_000, "見積もりは頼んだ本文を含む: {expected}");
    assert_eq!(
        orchestrator.snapshot(&worker).await.unwrap().total_tokens,
        expected,
        "ワーカーのカードの累計は見積もり"
    );

    assert_eq!(backend.lead_calls.load(Ordering::SeqCst), 1, "進行役の 2 周目は予約できずに始まらない");
    let log = orchestrator.message_log(None).await;
    assert!(
        !log.iter().any(|m| m.to == Endpoint::User && m.content.starts_with("結果: ")),
        "予算で止まった進行役は答えない: {log:#?}"
    );
    assert!(
        !log_lines("budget stop: agent=agent_bdgl").is_empty(),
        "進行役は予算で止まる（見積もりが財布から引かれている）"
    );
}

/// 4: まとめ呼び出し（周回の上限の後の 1 回）の最中に切っても、打ち切りとして閉じる。
#[tokio::test]
async fn a_stop_during_the_summary_call_ends_the_turn_as_interrupted() {
    let dir = TempDir::new("summary");
    // 上限 1 周: 1 回目 = ツールを呼ぶ → 2 回目 = まとめ呼び出し（返らない）。
    let (backend, mut started) = Scripted::new(vec![Step::Tool("quick_probe"), Step::Hang]);
    let orchestrator = boot(&dir, backend.clone(), None).await;
    orchestrator.register_tool(Arc::new(QuickTool)).await;
    let id = spawn_agent(&orchestrator, "agent_cuts", "ザリ", &[], Some(1)).await;

    let mut rx = orchestrator.subscribe();
    orchestrator.send_user_message(&id, "調べて").await.unwrap();
    assert_eq!(started.recv().await, Some(1));
    assert_eq!(started.recv().await, Some(2), "まとめ呼び出しが始まった");

    orchestrator.interrupt_turn(&id).await;
    wait_interrupted(&mut rx, &id, Duration::from_secs(2))
        .await
        .expect("まとめ呼び出しの最中でも 2 秒以内に閉じる");
    assert!(backend.dropped.load(Ordering::SeqCst), "まとめ呼び出しの future を落としている");

    let (expected, _) = estimated_prompt(&backend.request(1));
    let records = turn_records(&orchestrator, &dir).await;
    assert_eq!(records.len(), 1, "{records:#?}");
    let r = &records[0];
    assert_eq!(r["stop"]["kind"], "interrupted");
    assert_eq!(r["rounds"], 1, "まとめ呼び出しは周に数えない");
    assert_eq!(r["prompt"], TINY.prompt + expected, "1 周目の実測 + まとめ呼び出しの見積もり");
    assert_eq!(r["completion"], TINY.completion, "出力は 1 周目の実測だけ");
    assert_eq!(r["estimatedCalls"], 1);
    let lines = log_lines("turn interrupted: agent=agent_cuts");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("cut=llm") && lines[0].contains("usage=estimated"), "{}", lines[0]);
    assert_eq!(
        orchestrator.snapshot(&id).await.unwrap().last_prompt_tokens,
        Some(TINY.prompt),
        "輪の分子は 1 周目の実測のまま"
    );
}

struct ToolProbe {
    started: tokio::sync::mpsc::UnboundedReceiver<()>,
    gate: Arc<tokio::sync::Semaphore>,
    dropped: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
}

fn gated_tool(name: &'static str, cut: bool) -> (Arc<GatedTool>, ToolProbe) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let dropped = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    (
        Arc::new(GatedTool {
            name,
            cut,
            started: tx,
            gate: Arc::clone(&gate),
            dropped: Arc::clone(&dropped),
            finished: Arc::clone(&finished),
        }),
        ToolProbe { started: rx, gate, dropped, finished },
    )
}

/// 5a: 「切ってよい」と申告したツール（MCP 由来）は、呼び出しの最中に切れる。払いは実測だけ。
#[tokio::test]
async fn a_stop_cuts_a_tool_call_that_declares_it_can_be_cut() {
    let dir = TempDir::new("tool-cut");
    let (backend, _started) = Scripted::new(vec![Step::Tool("remote_probe")]);
    let (tool, mut probe) = gated_tool("remote_probe", true);
    let orchestrator = boot(&dir, backend.clone(), None).await;
    orchestrator.register_tool(tool).await;
    let id = spawn_agent(&orchestrator, "agent_cutt", "ザリ", &[], None).await;

    let mut rx = orchestrator.subscribe();
    orchestrator.send_user_message(&id, "外の道具で調べて").await.unwrap();
    probe.started.recv().await.expect("ツールの呼び出しが始まった");

    orchestrator.interrupt_turn(&id).await;
    wait_interrupted(&mut rx, &id, Duration::from_secs(2))
        .await
        .expect("切ってよいツールの最中なら 2 秒以内に閉じる");
    assert!(probe.dropped.load(Ordering::SeqCst), "ツールの呼び出しを落としている");
    assert!(!probe.finished.load(Ordering::SeqCst));
    assert_eq!(backend.calls.load(Ordering::SeqCst), 1, "次の周の呼び出しを始めていない");

    let records = turn_records(&orchestrator, &dir).await;
    assert_eq!(records.len(), 1, "{records:#?}");
    assert_eq!(records[0]["stop"]["kind"], "interrupted");
    assert_eq!(records[0]["prompt"], TINY.prompt, "払いは 1 周目の実測だけ");
    assert!(records[0].get("estimatedCalls").is_none(), "見積もりは無い: {}", records[0]);
    let lines = log_lines("turn interrupted: agent=agent_cutt");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("cut=boundary") && lines[0].contains("usage=measured"), "{}", lines[0]);
}

/// 5b（対照）: 申告していないツール（同梱ツール）は走り終える。ファイルを書いている最中の呼び出しを落とさない。
#[tokio::test]
async fn a_tool_that_does_not_declare_it_runs_to_completion() {
    let dir = TempDir::new("tool-keep");
    let (backend, _started) = Scripted::new(vec![Step::Tool("local_probe")]);
    let (tool, mut probe) = gated_tool("local_probe", false);
    let orchestrator = boot(&dir, backend.clone(), None).await;
    orchestrator.register_tool(tool).await;
    let id = spawn_agent(&orchestrator, "agent_keep", "ザリ", &[], None).await;

    let mut rx = orchestrator.subscribe();
    orchestrator.send_user_message(&id, "手元の道具で調べて").await.unwrap();
    probe.started.recv().await.expect("ツールの呼び出しが始まった");

    orchestrator.interrupt_turn(&id).await;
    assert!(
        wait_interrupted(&mut rx, &id, Duration::from_millis(400)).await.is_none(),
        "ツールが走り終えるまでターンは閉じない"
    );
    assert!(!probe.dropped.load(Ordering::SeqCst), "呼び出しを落としていない");

    probe.gate.add_permits(1);
    wait_interrupted(&mut rx, &id, Duration::from_secs(2))
        .await
        .expect("ツールが返った後の周の境目で閉じる");
    assert!(probe.finished.load(Ordering::SeqCst), "ツールは走り終えた");
    assert_eq!(backend.calls.load(Ordering::SeqCst), 1, "次の周の呼び出しを始めていない");
}
