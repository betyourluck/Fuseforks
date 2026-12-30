//! **「止めて送る」**（Spec 91 D3・`data_contract` の `hard_stop` 9）。
//!
//! 処理中の相手へ、今のターンを止めてから発話を送る口。順は固定:
//! 送信の検査と受信箱の枠の確保 → 差し込み口を封じる → トークンを立てる → 受信箱へ入れる。
//!
//! # 何を確かめるか
//!
//! 1. 処理中の相手へ送ると、今のターンが打ち切りで閉じ、送った文が**次のターン**として走る（答えは 1 つ・
//!    今のターンへは差し込まれない）
//! 2. 先にふつうに送って差し込み口で待っていた発話は**消えない** — 止まったターンの次に走り、その後に
//!    止めて送った発話が走る（届いた順）
//! 3. 検査に落ちたら（存在しない参照）、**何も止めずに断る**
//! 4. 相手が処理中でなければ、ふつうの送信と同じ

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fuseforks_core::event::CoreEvent;
use fuseforks_core::llm::{ChatRequest, ChatResponse, Finish, LlmBackend, LlmError, Role, Usage};
use fuseforks_core::model::{AgentId, AgentSpec, Endpoint, ModelTemplate};
use fuseforks_core::world::Language;
use fuseforks_core::{
    ConfigStore, CoreError, FixedBackendFactory, InMemorySecretStore, Orchestrator, OrchestratorConfig,
};
use tokio::sync::broadcast::Receiver;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "fuseforks-stop-send-{tag}-{}-{}",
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

struct DropFlag(Arc<AtomicBool>);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// 1 回目の呼び出しは返らない（`hang_first` のとき）。それ以外は、最後の利用者の発話を引用して答える。
struct HangsFirst {
    hang_first: bool,
    calls: AtomicU32,
    started: tokio::sync::mpsc::UnboundedSender<u32>,
    dropped: Arc<AtomicBool>,
    seen: Mutex<Vec<ChatRequest>>,
}

impl HangsFirst {
    fn new(hang_first: bool) -> (Arc<Self>, tokio::sync::mpsc::UnboundedReceiver<u32>) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        (
            Arc::new(Self {
                hang_first,
                calls: AtomicU32::new(0),
                started: tx,
                dropped: Arc::new(AtomicBool::new(false)),
                seen: Mutex::new(Vec::new()),
            }),
            rx,
        )
    }

    /// n 回目（0 始まり）の要求の、最後の利用者の発話。
    fn last_user(&self, index: usize) -> String {
        self.seen.lock().unwrap()[index]
            .messages
            .iter()
            .rev()
            .find(|m| m.role == Role::User)
            .map(|m| m.content.clone())
            .unwrap_or_default()
    }
}

#[async_trait::async_trait]
impl LlmBackend for HangsFirst {
    fn name(&self) -> &str {
        "hangs-first"
    }

    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        self.seen.lock().unwrap().push(req);
        let _ = self.started.send(n);
        if n == 1 && self.hang_first {
            let _flag = DropFlag(Arc::clone(&self.dropped));
            std::future::pending::<()>().await;
        }
        Ok(ChatResponse {
            text: Some(format!("答え{n}")),
            tool_calls: Vec::new(),
            finish: Finish::Stop,
            usage: Usage { prompt: 10, completion: 2, cache_read: 0, cache_write: 0, cache_write_1h: 0, reasoning: 0 },
            grounding: Default::default(),
            reasoning_summary: Vec::new(),
            replay: None,
        })
    }
}

async fn boot(dir: &TempDir, backend: Arc<dyn LlmBackend>, id: &str) -> (Orchestrator, AgentId) {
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
    let agent = AgentId::from(id);
    orchestrator
        .create_agent(AgentSpec::new(agent.clone(), "ザリ", "tpl"))
        .await
        .unwrap();
    orchestrator.start_agent(&agent).await.unwrap();
    (orchestrator, agent)
}

async fn stop_and_send(orchestrator: &Orchestrator, to: &AgentId, content: &str, quotes: &[String]) -> Result<(), CoreError> {
    orchestrator
        .stop_and_send_user_message(to, content, &[], Vec::new(), quotes, &[], None)
        .await
}

/// 静穏窓は統計の周期（1 秒）より短く取る（#86）。
async fn drain(rx: &mut Receiver<CoreEvent>, quiet: Duration) -> Vec<CoreEvent> {
    let mut events = Vec::new();
    while let Ok(Ok(event)) = tokio::time::timeout(quiet, rx.recv()).await {
        events.push(event);
    }
    events
}

fn interruptions(events: &[CoreEvent]) -> usize {
    events.iter().filter(|e| matches!(e, CoreEvent::TurnInterrupted { .. })).count()
}

fn answers(log: &[fuseforks_core::model::AgentMessage]) -> Vec<String> {
    log.iter()
        .filter(|m| m.to == Endpoint::User && matches!(m.from, Endpoint::Agent { .. }))
        .map(|m| m.content.clone())
        .collect()
}

/// 1: 処理中の相手へ止めて送ると、今のターンが止まり、送った文が次のターンとして走る。
#[tokio::test]
async fn it_stops_the_turn_in_flight_and_runs_the_message_as_the_next_turn() {
    let dir = TempDir::new("basic");
    let (backend, mut started) = HangsFirst::new(true);
    let (orchestrator, id) = boot(&dir, backend.clone(), "agent_ss1").await;

    let mut rx = orchestrator.subscribe();
    orchestrator.send_user_message(&id, "長い調べものをして").await.unwrap();
    assert_eq!(started.recv().await, Some(1));

    stop_and_send(&orchestrator, &id, "やめて、要点だけ教えて", &[]).await.unwrap();
    let events = drain(&mut rx, Duration::from_millis(500)).await;

    assert_eq!(interruptions(&events), 1, "今のターンは打ち切りで閉じる: {events:?}");
    assert!(backend.dropped.load(Ordering::SeqCst), "止めたターンの呼び出しを落としている");
    assert!(
        !events.iter().any(|e| matches!(e, CoreEvent::MessageSteered { .. })),
        "止めて送った発話は今のターンへ差し込まれない: {events:?}"
    );
    assert_eq!(backend.calls.load(Ordering::SeqCst), 2, "送った文は次のターンとして走る");
    assert!(
        backend.last_user(1).contains("やめて、要点だけ教えて"),
        "次のターンの依頼は止めて送った文: {}",
        backend.last_user(1)
    );
    let log = orchestrator.message_log(None).await;
    assert_eq!(answers(&log), vec!["答え2".to_owned()], "答えは 1 つ: {log:#?}");
}

/// 2: 先にふつうに送って差し込み口で待っていた発話は消えない。届いた順に走る。
#[tokio::test]
async fn a_message_waiting_in_the_steer_slot_is_not_lost() {
    let dir = TempDir::new("order");
    let (backend, mut started) = HangsFirst::new(true);
    let (orchestrator, id) = boot(&dir, backend.clone(), "agent_ss2").await;

    let mut rx = orchestrator.subscribe();
    orchestrator.send_user_message(&id, "長い調べものをして").await.unwrap();
    assert_eq!(started.recv().await, Some(1));
    // ふつうの送信: 今のターンの差し込み口で待つ（呼び出しが返らないので取り込まれない）。
    orchestrator.send_user_message(&id, "先に送った追伸").await.unwrap();

    stop_and_send(&orchestrator, &id, "止めて送った依頼", &[]).await.unwrap();
    let events = drain(&mut rx, Duration::from_millis(600)).await;

    assert_eq!(interruptions(&events), 1, "{events:?}");
    assert_eq!(backend.calls.load(Ordering::SeqCst), 3, "止まったターンの後に 2 本のターンが走る");
    assert!(
        backend.last_user(1).contains("先に送った追伸"),
        "先に送った発話が先に走る: {}",
        backend.last_user(1)
    );
    assert!(
        backend.last_user(2).contains("止めて送った依頼"),
        "その後に止めて送った発話: {}",
        backend.last_user(2)
    );
    let log = orchestrator.message_log(None).await;
    assert_eq!(answers(&log), vec!["答え2".to_owned(), "答え3".to_owned()], "{log:#?}");
}

/// 3: 検査に落ちたら、何も止めずに断る。
#[tokio::test]
async fn a_refused_message_stops_nothing() {
    let dir = TempDir::new("refused");
    let (backend, mut started) = HangsFirst::new(true);
    let (orchestrator, id) = boot(&dir, backend.clone(), "agent_ss3").await;

    let mut rx = orchestrator.subscribe();
    orchestrator.send_user_message(&id, "長い調べものをして").await.unwrap();
    assert_eq!(started.recv().await, Some(1));

    let refused = stop_and_send(&orchestrator, &id, "これを見て", &["no-such-message".to_owned()]).await;
    assert!(
        matches!(refused, Err(CoreError::InvalidQuote { .. })),
        "存在しない参照は断る: {refused:?}"
    );
    let events = drain(&mut rx, Duration::from_millis(400)).await;
    assert_eq!(interruptions(&events), 0, "送れなかったのにターンだけ失わない: {events:?}");
    assert!(!backend.dropped.load(Ordering::SeqCst), "呼び出しは走り続けている");
}

/// 4: 相手が処理中でなければ、ふつうの送信と同じ。
#[tokio::test]
async fn with_no_turn_in_flight_it_is_an_ordinary_send() {
    let dir = TempDir::new("idle");
    let (backend, _started) = HangsFirst::new(false);
    let (orchestrator, id) = boot(&dir, backend.clone(), "agent_ss4").await;

    let mut rx = orchestrator.subscribe();
    stop_and_send(&orchestrator, &id, "こんにちは", &[]).await.unwrap();
    let events = drain(&mut rx, Duration::from_millis(400)).await;

    assert_eq!(interruptions(&events), 0, "{events:?}");
    assert_eq!(backend.calls.load(Ordering::SeqCst), 1);
    let log = orchestrator.message_log(None).await;
    assert_eq!(answers(&log), vec!["答え1".to_owned()], "{log:#?}");
}
