//! 作業中の発話を今のターンへ渡す（Spec 84・`steering_contract`）の結合テスト。
//!
//! バックエンドは呼び出しごとに**テストが許可するまで応答を返さない**（壁時計に寄りかからない）。
//! 応答は呼ばれた順番（1 始まり）で決め、届いた要求は全部控える — 見るのは「次の周の要求に
//! 何が入ったか」。
//!
//! 送り手の封筒・可変文脈は本物の組み立てを通るので、発話の照合は本文の印（固有の語）で行う。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fuseforks_core::event::CoreEvent;
use fuseforks_core::llm::{
    ChatMessage, ChatRequest, ChatResponse, Finish, LlmBackend, LlmError, Role, ToolCall, Usage,
};
use fuseforks_core::model::{AgentId, AgentSpec, Endpoint, ModelTemplate};
use fuseforks_core::world::Language;
use fuseforks_core::{
    AgentTool, ConfigStore, FixedBackendFactory, InMemorySecretStore, Orchestrator,
    OrchestratorConfig, ToolContext,
};
use tokio::sync::broadcast::Receiver;
use tokio::sync::mpsc::UnboundedReceiver;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "fuseforks-steering-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed),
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

/// 即答ツール。周を進めるための燃料。
struct BusyTool;

#[async_trait::async_trait]
impl AgentTool for BusyTool {
    fn name(&self) -> &str {
        "busy_probe"
    }
    fn description(&self, _language: Language) -> String {
        "test tool".into()
    }
    fn parameters(&self, _language: Language) -> serde_json::Value {
        serde_json::json!({ "type": "object" })
    }
    async fn call(&self, _ctx: &ToolContext, _args: &serde_json::Value) -> fuseforks_core::CoreResult<String> {
        Ok("ok".into())
    }
}

/// 台本の 1 手。
#[derive(Clone)]
enum Step {
    /// `busy_probe` を呼ぶ。
    Tool,
    /// `busy_probe` を呼び、**保留された検索**の写しを付ける（Anthropic の `server_tool_use` に結果が無い形）。
    ToolWithPendingSearch,
    /// 提示された `ask_*` を呼ぶ。
    Ask,
    /// 本文を返して終える。
    Final(&'static str),
    /// 本文を返して終える。**別の門**（`slow_gate`）を待つ — ほかの呼び出しを先に返したいとき。
    SlowFinal(&'static str),
    /// 失敗する（出力の上限で切れた形。個体は止まらない）。
    Fail,
}

/// 呼ばれた順番で台本を引くバックエンド。台本が尽きたら `Final("了解")`。
struct ScriptedBackend {
    calls: AtomicU32,
    requests: Mutex<Vec<ChatRequest>>,
    started: tokio::sync::mpsc::UnboundedSender<u32>,
    gate: Arc<tokio::sync::Semaphore>,
    slow_gate: Arc<tokio::sync::Semaphore>,
    script: Vec<Step>,
}

impl ScriptedBackend {
    fn request(&self, n: usize) -> ChatRequest {
        self.requests.lock().unwrap()[n - 1].clone()
    }

    fn count(&self) -> u32 {
        self.calls.load(Ordering::SeqCst)
    }
}

fn response(text: &str, tool_calls: Vec<ToolCall>, replay: Option<serde_json::Value>) -> ChatResponse {
    ChatResponse {
        text: Some(text.to_owned()),
        finish: if tool_calls.is_empty() { Finish::Stop } else { Finish::ToolUse },
        tool_calls,
        usage: Usage { prompt: 1, completion: 1, cache_read: 0, cache_write: 0, cache_write_1h: 0, reasoning: 0 },
        grounding: Default::default(),
        reasoning_summary: Vec::new(),
        replay,
    }
}

#[async_trait::async_trait]
impl LlmBackend for ScriptedBackend {
    fn name(&self) -> &str {
        "scripted"
    }

    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        self.requests.lock().unwrap().push(req.clone());
        let _ = self.started.send(n);
        let step = self.script.get(n as usize - 1).cloned().unwrap_or(Step::Final("了解"));
        let gate = if matches!(step, Step::SlowFinal(_)) { &self.slow_gate } else { &self.gate };
        gate.acquire().await.expect("gate は閉じない").forget();
        let busy = || ToolCall {
            id: format!("call_{n}"),
            name: "busy_probe".into(),
            args: serde_json::json!({ "round": n }),
            extra: None,
        };
        Ok(match step {
            Step::Tool => response("", vec![busy()], None),
            Step::ToolWithPendingSearch => response(
                "",
                vec![busy()],
                Some(serde_json::json!([
                    { "type": "server_tool_use", "id": "srvtoolu_1", "name": "web_search", "input": { "query": "q" } },
                    { "type": "tool_use", "id": format!("call_{n}"), "name": "busy_probe", "input": { "round": n } }
                ])),
            ),
            Step::Ask => {
                let ask = req
                    .tools
                    .iter()
                    .find(|t| t.name.starts_with("ask_"))
                    .expect("ask_* が提示されていること");
                response(
                    "",
                    vec![ToolCall {
                        id: format!("call_{n}"),
                        name: ask.name.clone(),
                        args: serde_json::json!({ "message": "DELEGATED-WORK を調べて" }),
                        extra: None,
                    }],
                    None,
                )
            }
            Step::Final(text) | Step::SlowFinal(text) => response(text, Vec::new(), None),
            Step::Fail => {
                return Err(LlmError::OutputTruncated {
                    limit: 64,
                    usage: Usage { prompt: 1, completion: 1, cache_read: 0, cache_write: 0, cache_write_1h: 0, reasoning: 0 },
                });
            }
        })
    }
}

struct Village {
    _dir: TempDir,
    orchestrator: Orchestrator,
    backend: Arc<ScriptedBackend>,
    started: UnboundedReceiver<u32>,
    gate: Arc<tokio::sync::Semaphore>,
}

async fn bootstrap(dir: &TempDir, script: Vec<Step>) -> (Orchestrator, Arc<ScriptedBackend>, UnboundedReceiver<u32>, Arc<tokio::sync::Semaphore>) {
    let (tx, started) = tokio::sync::mpsc::unbounded_channel();
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let backend = Arc::new(ScriptedBackend {
        calls: AtomicU32::new(0),
        requests: Mutex::new(Vec::new()),
        started: tx,
        gate: Arc::clone(&gate),
        slow_gate: Arc::new(tokio::sync::Semaphore::new(0)),
        script,
    });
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
    orchestrator.register_tool(Arc::new(BusyTool)).await;
    (orchestrator, backend, started, gate)
}

/// サーヴァント `agent_01`（Bob）と `agent_02`（Carol）の村。Bob → Carol の線だけ引く。
async fn village(tag: &str, script: Vec<Step>) -> Village {
    let dir = TempDir::new(tag);
    let (orchestrator, backend, started, gate) = bootstrap(&dir, script).await;
    orchestrator
        .upsert_template(ModelTemplate::new("tpl", "default", "mock-model"))
        .await
        .unwrap();
    for (id, name) in [("agent_01", "Bob"), ("agent_02", "Carol")] {
        orchestrator
            .create_agent(AgentSpec::new(AgentId::from(id), name, "tpl"))
            .await
            .unwrap();
    }
    orchestrator
        .set_connections(&bob(), vec![carol()])
        .await
        .unwrap();
    for id in [bob(), carol()] {
        orchestrator.start_agent(&id).await.unwrap();
    }
    Village { _dir: dir, orchestrator, backend, started, gate }
}

fn bob() -> AgentId {
    AgentId::from("agent_01")
}

fn carol() -> AgentId {
    AgentId::from("agent_02")
}

/// 静穏窓は統計の周期（1 秒）より**短く**取る（#86）。
async fn collect_until_quiet(rx: &mut Receiver<CoreEvent>, quiet: Duration) -> Vec<CoreEvent> {
    let mut events = Vec::new();
    while let Ok(Ok(event)) = tokio::time::timeout(quiet, rx.recv()).await {
        events.push(event);
    }
    events
}

async fn wait_call(started: &mut UnboundedReceiver<u32>, n: u32) {
    let got = tokio::time::timeout(Duration::from_secs(10), started.recv())
        .await
        .unwrap_or_else(|_| panic!("{n} 回目の LLM 呼び出しが始まること"))
        .expect("started は閉じない");
    assert_eq!(got, n, "呼び出しの順番");
}

/// 要求の中で `mark` を含む発話の役と位置。
fn positions(req: &ChatRequest, mark: &str) -> Vec<(usize, Role)> {
    req.messages
        .iter()
        .enumerate()
        .filter(|(_, m)| m.content.contains(mark))
        .map(|(i, m)| (i, m.role))
        .collect()
}

fn holds(req: &ChatRequest, mark: &str) -> bool {
    !positions(req, mark).is_empty()
}

/// サーヴァント → 利用者の発話の本文。
fn replies_to_user(events: &[CoreEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            CoreEvent::MessageSent { message }
                if matches!(message.from, Endpoint::Agent { .. }) && message.to == Endpoint::User =>
            {
                Some(message.content.clone())
            }
            _ => None,
        })
        .collect()
}

fn steered(events: &[CoreEvent]) -> Vec<(usize, u8)> {
    events
        .iter()
        .filter_map(|e| match e {
            CoreEvent::MessageSteered { message_ids, round, .. } => Some((message_ids.len(), *round)),
            _ => None,
        })
        .collect()
}

fn last(req: &ChatRequest) -> &ChatMessage {
    req.messages.last().expect("要求は空でない")
}

#[tokio::test]
async fn a_message_sent_mid_turn_enters_the_next_round() {
    let mut v = village("mid-turn", vec![Step::Tool, Step::Final("ANSWER-ONE")]).await;
    let mut rx = v.orchestrator.subscribe();

    v.orchestrator.send_user_message(&bob(), "FIRST-ASK を調べて").await.unwrap();
    wait_call(&mut v.started, 1).await;
    // 1 周目の LLM 呼び出しの最中に、同じ会話で同じ相手へ送る。
    v.orchestrator.send_user_message(&bob(), "STEER-NOTE に変えて").await.unwrap();
    v.gate.add_permits(1);
    wait_call(&mut v.started, 2).await;
    v.gate.add_permits(1);
    let events = collect_until_quiet(&mut rx, Duration::from_millis(400)).await;

    // 2 周目の要求: ツール結果の直後に、差し込んだ発話が利用者の発話として入っている。
    let second = v.backend.request(2);
    let n = second.messages.len();
    assert_eq!(last(&second).role, Role::User, "末尾は利用者の発話: {:?}", second.messages);
    assert!(last(&second).content.contains("STEER-NOTE"));
    assert!(!last(&second).content.contains("FIRST-ASK"), "差し込みは別の発話として足す");
    assert_eq!(second.messages[n - 2].role, Role::Tool, "差し込みはツール結果の直後");
    // それより前は 1 周目の要求と同じ並び（前方一致を崩さない）。
    let first = v.backend.request(1);
    assert_eq!(&second.messages[..first.messages.len()], &first.messages[..]);

    assert_eq!(v.backend.count(), 2, "答えは 1 つ（差し込んだ発話のためのターンは走らない）");
    assert_eq!(replies_to_user(&events), vec!["ANSWER-ONE".to_owned()]);
    assert_eq!(steered(&events), vec![(1, 2)], "取り込んだ周に 1 通: {events:?}");
    // ターンの記録に、取り込んだ発話の id が残る（届いた時点の発話のレコードと同じ id）。
    let note_id = events
        .iter()
        .find_map(|e| match e {
            CoreEvent::MessageSent { message } if message.content.contains("STEER-NOTE") => Some(message.id.clone()),
            _ => None,
        })
        .expect("差し込んだ発話も届いた時点で 1 回だけ記録される");
    let exported = v._dir.0.join("export.jsonl");
    v.orchestrator.export_session(&v.orchestrator.current_session(), &exported).await.unwrap();
    let jsonl = std::fs::read_to_string(&exported).unwrap();
    assert!(jsonl.contains(&format!("\"steered\":[\"{note_id}\"]")), "{jsonl}");
    assert_eq!(jsonl.matches("STEER-NOTE").count(), 2, "発話のレコード 1 件 + 1 往復の sent 1 件: {jsonl}");

    // 履歴: 次のターンでは「最初の依頼 + 途中の指示」が 1 つの発話として入り、答えと対になる。
    v.orchestrator.send_user_message(&bob(), "THIRD-ASK").await.unwrap();
    wait_call(&mut v.started, 3).await;
    v.gate.add_permits(1);
    let third = v.backend.request(3);
    let first_ask = positions(&third, "FIRST-ASK");
    assert_eq!(first_ask.len(), 1, "{:?}", third.messages);
    let (at, role) = first_ask[0];
    assert_eq!(role, Role::User);
    assert!(third.messages[at].content.contains("STEER-NOTE"), "途中の指示は同じ発話の末尾に入る");
    assert_eq!(third.messages[at + 1].role, Role::Assistant);
    assert!(third.messages[at + 1].content.contains("ANSWER-ONE"));
}

#[tokio::test]
async fn the_steered_note_survives_a_restart_in_the_history() {
    let dir = TempDir::new("restart");
    {
        let (orchestrator, _backend, mut started, gate) = bootstrap(&dir, vec![Step::Tool, Step::Final("ANSWER-ONE")]).await;
        orchestrator.upsert_template(ModelTemplate::new("tpl", "default", "mock-model")).await.unwrap();
        orchestrator.create_agent(AgentSpec::new(bob(), "Bob", "tpl")).await.unwrap();
        orchestrator.start_agent(&bob()).await.unwrap();
        let mut rx = orchestrator.subscribe();
        orchestrator.send_user_message(&bob(), "FIRST-ASK").await.unwrap();
        wait_call(&mut started, 1).await;
        orchestrator.send_user_message(&bob(), "STEER-NOTE").await.unwrap();
        gate.add_permits(5);
        collect_until_quiet(&mut rx, Duration::from_millis(400)).await;
    }
    let (orchestrator, backend, mut started, gate) = bootstrap(&dir, vec![Step::Final("AFTER")]).await;
    orchestrator.start_agent(&bob()).await.unwrap();
    orchestrator.send_user_message(&bob(), "NEXT-ASK").await.unwrap();
    wait_call(&mut started, 1).await;
    gate.add_permits(1);
    let req = backend.request(1);
    let at = positions(&req, "FIRST-ASK");
    assert_eq!(at.len(), 1, "{:?}", req.messages);
    assert!(req.messages[at[0].0].content.contains("STEER-NOTE"), "保存した 1 往復にも途中の指示が入る");
}

#[tokio::test]
async fn a_delegated_turn_is_not_steered() {
    // 1: Bob が Carol へ ask / 2: Carol 1 周目（ツール）/ 3: Carol 2 周目（答え）/ 4: Bob のまとめ /
    // 5: Carol が利用者の発話に答える別のターン。
    let mut v = village(
        "delegated",
        vec![Step::Ask, Step::Tool, Step::Final("CAROL-WORK"), Step::Final("BOB-SUMMARY"), Step::Final("CAROL-DIRECT")],
    )
    .await;
    let mut rx = v.orchestrator.subscribe();

    v.orchestrator.send_user_message(&bob(), "FIRST-ASK").await.unwrap();
    wait_call(&mut v.started, 1).await;
    v.gate.add_permits(1);
    wait_call(&mut v.started, 2).await;
    // Carol は Bob から頼まれたターンの最中。利用者が Carol へ直接送る。
    v.orchestrator.send_user_message(&carol(), "DIRECT-NOTE").await.unwrap();
    v.gate.add_permits(1);
    wait_call(&mut v.started, 3).await;
    assert!(
        !holds(&v.backend.request(3), "DIRECT-NOTE"),
        "委譲で呼ばれたターンには入れない（答えが依頼主の個体へ戻る）"
    );
    v.gate.add_permits(10);
    let events = collect_until_quiet(&mut rx, Duration::from_millis(400)).await;

    assert!(steered(&events).is_empty(), "{events:?}");
    assert_eq!(v.backend.count(), 5);
    let direct = (1..=5).map(|n| v.backend.request(n)).find(|r| last(r).content.contains("DIRECT-NOTE"));
    assert!(direct.is_some(), "利用者の発話は Carol の次のターンになる");
    let replies = replies_to_user(&events);
    assert!(replies.contains(&"BOB-SUMMARY".to_owned()) && replies.contains(&"CAROL-DIRECT".to_owned()), "{replies:?}");
}

#[tokio::test]
async fn a_message_from_another_conversation_is_not_steered() {
    let mut v = village("other-session", vec![Step::Tool, Step::Final("ANSWER-ONE"), Step::Final("ANSWER-TWO")]).await;
    let mut rx = v.orchestrator.subscribe();

    v.orchestrator.send_user_message(&bob(), "FIRST-ASK").await.unwrap();
    wait_call(&mut v.started, 1).await;
    // 処理中に新規チャットへ移り、同じ相手へ送る。
    v.orchestrator.reset_conversation().await.unwrap();
    v.orchestrator.send_user_message(&bob(), "OTHER-NOTE").await.unwrap();
    v.gate.add_permits(1);
    wait_call(&mut v.started, 2).await;
    assert!(!holds(&v.backend.request(2), "OTHER-NOTE"), "別の会話の発話は今のターンに入れない");
    v.gate.add_permits(10);
    let events = collect_until_quiet(&mut rx, Duration::from_millis(400)).await;

    assert!(steered(&events).is_empty(), "{events:?}");
    assert_eq!(v.backend.count(), 3, "別の会話の発話は自分のターンになる");
    assert!(last(&v.backend.request(3)).content.contains("OTHER-NOTE"));
}

#[tokio::test]
async fn a_message_that_races_the_final_answer_becomes_the_next_turn() {
    let mut v = village("leftover", vec![Step::Final("ANSWER-ONE"), Step::Final("ANSWER-TWO")]).await;
    let mut rx = v.orchestrator.subscribe();

    v.orchestrator.send_user_message(&bob(), "FIRST-ASK").await.unwrap();
    wait_call(&mut v.started, 1).await;
    // モデルが答えを書いている最中に届く。次の周は無いので、取り込まれずに残る。
    v.orchestrator.send_user_message(&bob(), "LATE-NOTE").await.unwrap();
    v.gate.add_permits(1);
    wait_call(&mut v.started, 2).await;
    v.gate.add_permits(1);
    let events = collect_until_quiet(&mut rx, Duration::from_millis(400)).await;

    assert!(steered(&events).is_empty(), "{events:?}");
    assert_eq!(replies_to_user(&events), vec!["ANSWER-ONE".to_owned(), "ANSWER-TWO".to_owned()]);
    let second = v.backend.request(2);
    assert!(last(&second).content.contains("LATE-NOTE"), "残りは次のターンの依頼になる");
    assert!(!last(&second).content.contains("FIRST-ASK"));
    // 前のターンの 1 往復には混ざらない（取り込んでいない発話を履歴へ足さない）。
    let first_ask = positions(&second, "FIRST-ASK");
    assert_eq!(first_ask.len(), 1);
    assert!(!second.messages[first_ask[0].0].content.contains("LATE-NOTE"));
}

#[tokio::test]
async fn a_note_that_meets_an_exhausted_budget_becomes_the_next_turn() {
    // 取り込みは予算の予約の**後**（`steering_contract` 凍結 4）。予約に落ちて閉じる周は発話を取り込まない —
    // 取り込むと、履歴の `sent` には入るのにモデルは 1 度も読まない。
    let mut v = village("budget", vec![Step::Tool, Step::Final("ANSWER-TWO")]).await;
    // 1 周目の予約は床の 1,000 実効で通り、実費は 5（入力 1 + 出力 1 × 4）。残り 998 に対して
    // 2 周目の予約も床の 1,000 なので落ちる。残りの発話は新しい根 = 新しい財布で走る。
    v.orchestrator.set_token_budget(Some(1_003)).await.unwrap();
    let mut rx = v.orchestrator.subscribe();

    v.orchestrator.send_user_message(&bob(), "FIRST-ASK").await.unwrap();
    wait_call(&mut v.started, 1).await;
    v.orchestrator.send_user_message(&bob(), "BUDGET-NOTE").await.unwrap();
    v.gate.add_permits(1);
    wait_call(&mut v.started, 2).await;
    v.gate.add_permits(1);
    let events = collect_until_quiet(&mut rx, Duration::from_millis(400)).await;

    assert!(steered(&events).is_empty(), "予算で閉じる周は取り込まない: {events:?}");
    let second = v.backend.request(2);
    assert!(last(&second).content.contains("BUDGET-NOTE"), "発話は次のターンの依頼になる");
    assert!(!second.messages.iter().any(|m| m.role == Role::Tool), "新しいターン（前のターンのツールの周は無い）");
    // 予算で閉じたターンの 1 往復には混ざらない（モデルが読んでいない発話を履歴へ足さない）。
    let first_ask = positions(&second, "FIRST-ASK");
    assert_eq!(first_ask.len(), 1, "予算で閉じたターンも履歴に 1 往復を残す");
    assert!(!second.messages[first_ask[0].0].content.contains("BUDGET-NOTE"));
    assert_eq!(replies_to_user(&events).last().map(String::as_str), Some("ANSWER-TWO"));
    assert_eq!(v.backend.count(), 2, "予算で閉じた周は LLM を呼ばない");
}

#[tokio::test]
async fn an_interrupt_wins_over_a_pending_note() {
    let mut v = village("interrupt", vec![Step::Tool, Step::Final("ANSWER-TWO")]).await;
    let mut rx = v.orchestrator.subscribe();

    v.orchestrator.send_user_message(&bob(), "FIRST-ASK").await.unwrap();
    wait_call(&mut v.started, 1).await;
    v.orchestrator.send_user_message(&bob(), "REDO-NOTE").await.unwrap();
    v.orchestrator.interrupt_turn(&bob()).await;
    v.gate.add_permits(1);
    wait_call(&mut v.started, 2).await;
    v.gate.add_permits(1);
    let events = collect_until_quiet(&mut rx, Duration::from_millis(400)).await;

    assert!(events.iter().any(|e| matches!(e, CoreEvent::TurnInterrupted { .. })), "{events:?}");
    assert!(steered(&events).is_empty(), "打ち切りが先。発話は取り込まない: {events:?}");
    let second = v.backend.request(2);
    assert!(last(&second).content.contains("REDO-NOTE"), "止めた後の発話は次のターンになる");
    assert!(!second.messages.iter().any(|m| m.role == Role::Tool), "新しいターン（前のターンのツールの周は無い）");
}

#[tokio::test]
async fn the_boundary_after_a_pending_search_is_skipped() {
    let mut v = village("pending-search", vec![Step::ToolWithPendingSearch, Step::Tool, Step::Final("ANSWER-ONE")]).await;
    let mut rx = v.orchestrator.subscribe();

    v.orchestrator.send_user_message(&bob(), "FIRST-ASK").await.unwrap();
    wait_call(&mut v.started, 1).await;
    v.orchestrator.send_user_message(&bob(), "STEER-NOTE").await.unwrap();
    v.gate.add_permits(1);
    wait_call(&mut v.started, 2).await;
    assert!(
        !holds(&v.backend.request(2), "STEER-NOTE"),
        "保留された検索の直後の境目では取り込まない（Anthropic が 400 で断る形）"
    );
    v.gate.add_permits(1);
    wait_call(&mut v.started, 3).await;
    assert!(last(&v.backend.request(3)).content.contains("STEER-NOTE"), "次の境目で取り込む");
    v.gate.add_permits(1);
    let events = collect_until_quiet(&mut rx, Duration::from_millis(400)).await;

    assert_eq!(steered(&events), vec![(1, 3)], "{events:?}");
    assert_eq!(replies_to_user(&events), vec!["ANSWER-ONE".to_owned()]);
}

#[tokio::test]
async fn two_notes_enter_in_the_order_they_arrived() {
    let mut v = village("two-notes", vec![Step::Tool, Step::Final("ANSWER-ONE")]).await;
    let mut rx = v.orchestrator.subscribe();

    v.orchestrator.send_user_message(&bob(), "FIRST-ASK").await.unwrap();
    wait_call(&mut v.started, 1).await;
    v.orchestrator.send_user_message(&bob(), "NOTE-ALPHA").await.unwrap();
    v.orchestrator.send_user_message(&bob(), "NOTE-BRAVO").await.unwrap();
    v.gate.add_permits(1);
    wait_call(&mut v.started, 2).await;
    v.gate.add_permits(1);
    let events = collect_until_quiet(&mut rx, Duration::from_millis(400)).await;

    let second = v.backend.request(2);
    let alpha = positions(&second, "NOTE-ALPHA");
    let bravo = positions(&second, "NOTE-BRAVO");
    assert_eq!((alpha.len(), bravo.len()), (1, 1), "{:?}", second.messages);
    assert!(alpha[0].0 < bravo[0].0, "届いた順");
    assert_eq!(steered(&events), vec![(2, 2)]);
    assert_eq!(v.backend.count(), 2);
}

#[tokio::test]
async fn a_turn_without_a_mid_turn_message_is_unchanged() {
    let mut v = village("unchanged", vec![Step::Tool, Step::Final("ANSWER-ONE")]).await;
    let mut rx = v.orchestrator.subscribe();

    v.orchestrator.send_user_message(&bob(), "FIRST-ASK").await.unwrap();
    wait_call(&mut v.started, 1).await;
    v.gate.add_permits(1);
    wait_call(&mut v.started, 2).await;
    v.gate.add_permits(1);
    let events = collect_until_quiet(&mut rx, Duration::from_millis(400)).await;

    let (first, second) = (v.backend.request(1), v.backend.request(2));
    // 2 周目 = 1 周目 + 呼び出し + ツール結果。利用者の発話は増えない。
    assert_eq!(second.messages.len(), first.messages.len() + 2);
    assert_eq!(last(&second).role, Role::Tool);
    assert!(steered(&events).is_empty());
}

#[tokio::test]
async fn leftovers_run_before_what_waited_in_the_mailbox() {
    // 1: Bob の答え（別の門で待たせる）/ 2: Carol が Bob へ ask / 3: Bob が残りの発話に答える /
    // 4: Bob が Carol の依頼に答える / 5: Carol のまとめ。
    let mut v = village(
        "leftover-first",
        vec![Step::SlowFinal("ANSWER-ONE"), Step::Ask, Step::Final("LATE-ANSWER"), Step::Final("FOR-CAROL"), Step::Final("CAROL-SUMMARY")],
    )
    .await;
    v.orchestrator.set_connections(&carol(), vec![bob()]).await.unwrap();
    let mut rx = v.orchestrator.subscribe();

    v.orchestrator.send_user_message(&bob(), "FIRST-ASK").await.unwrap();
    wait_call(&mut v.started, 1).await;
    // Bob が答えを書いている最中: 先に Carol からの依頼を Bob の受信箱へ入れ、その後で利用者が Bob へ送る。
    v.orchestrator.send_user_message(&carol(), "CAROL-ASK").await.unwrap();
    wait_call(&mut v.started, 2).await;
    v.gate.add_permits(1);
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.expect("Carol の依頼が配送されること").unwrap();
        if matches!(&event, CoreEvent::MessageSent { message } if message.content.contains("DELEGATED-WORK")) {
            break;
        }
    }
    v.orchestrator.send_user_message(&bob(), "LATE-NOTE").await.unwrap();
    v.backend.slow_gate.add_permits(1);
    wait_call(&mut v.started, 3).await;
    assert!(
        last(&v.backend.request(3)).content.contains("LATE-NOTE"),
        "残りの発話は、受信箱で待っていた他の送り手の封筒より先に走る: {:?}",
        last(&v.backend.request(3))
    );
    v.gate.add_permits(1);
    wait_call(&mut v.started, 4).await;
    assert!(last(&v.backend.request(4)).content.contains("DELEGATED-WORK"));
    v.gate.add_permits(10);
    collect_until_quiet(&mut rx, Duration::from_millis(400)).await;
    assert_eq!(v.backend.count(), 5);
}

#[tokio::test]
async fn a_failed_turn_keeps_the_note_it_took() {
    let mut v = village("failed", vec![Step::Tool, Step::Fail, Step::Final("AFTER")]).await;
    let mut rx = v.orchestrator.subscribe();

    v.orchestrator.send_user_message(&bob(), "FIRST-ASK").await.unwrap();
    wait_call(&mut v.started, 1).await;
    v.orchestrator.send_user_message(&bob(), "STEER-NOTE").await.unwrap();
    v.gate.add_permits(1);
    wait_call(&mut v.started, 2).await;
    assert!(holds(&v.backend.request(2), "STEER-NOTE"));
    v.gate.add_permits(1);
    let events = collect_until_quiet(&mut rx, Duration::from_millis(400)).await;
    assert!(events.iter().any(|e| matches!(e, CoreEvent::AgentFailed { .. })), "{events:?}");

    v.orchestrator.send_user_message(&bob(), "THIRD-ASK").await.unwrap();
    wait_call(&mut v.started, 3).await;
    v.gate.add_permits(1);
    let third = v.backend.request(3);
    let first_ask = positions(&third, "FIRST-ASK");
    assert_eq!(first_ask.len(), 1, "{:?}", third.messages);
    assert!(
        third.messages[first_ask[0].0].content.contains("STEER-NOTE"),
        "失敗したターンの 1 往復にも、モデルが読んだ途中の指示を残す: {:?}",
        third.messages[first_ask[0].0]
    );
}
