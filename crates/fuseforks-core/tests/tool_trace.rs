//! 直前のターンで呼んだツールの節（Spec 82・`tool_trace_contract`）の結合テスト。
//!
//! 見るのは**モデルへ実際に渡った要求**（`ChatRequest.messages`）と、利用者・依頼主へ
//! 配られた発話。節の文字列の形は `tool_trace.rs` の単体が留め、ここは置き場と経路を見る:
//!
//! - 次のターンの最後の user 発話（封筒の直前）に節がある / 履歴の assistant の席は変わらない
//! - 会話ペインの発話と依頼主へ返る答えに節が無い / ツールの引数の文字列はどこにも出ない
//! - 直前のターンがツールを呼んでいなければ、送る文字列はバイト等価（日英）
//! - 再起動の後も、失敗で止まったターンの次も節が出る / 別の会話のターンは拾わない
//!
//! バックエンドは本文の目印で進路を決める（`causal_timeline.rs` と同じ作法）。

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fuseforks_core::llm::{
    ChatMessage, ChatRequest, ChatResponse, Finish, LlmBackend, LlmError, Role, ToolCall, Usage,
};
use fuseforks_core::model::{AgentId, AgentSpec, ModelTemplate};
use fuseforks_core::world::Language;
use fuseforks_core::{
    ConfigStore, FixedBackendFactory, InMemorySecretStore, Orchestrator, OrchestratorConfig,
};

const JA_HEADING: &str = "## 直前のターンの記録";
const EN_HEADING: &str = "## Record of your previous turn";
/// ask の引数に入れる文字列。節にも履歴にも出てはいけない。
const SECRET_ARG: &str = "ヒミツノヒキスウ";

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "fuseforks-trace-{tag}-{}",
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

/// 渡された要求を控え、目印で進路を決めるバックエンド。
///
/// - 最後の user 発話に「キイテ」があり `ask_*` が提示されていれば、1 周目で `ask` を 1 回呼ぶ
/// - 同じく「シッパイ」なら、1 周目で `ask` を呼び、ツール結果を受けた 2 周目で設定エラーを返す
/// - 同じく「ワタシテ」で `transfer_to_*` が提示されていれば、会話を転送する
/// - それ以外は「答えです」
#[derive(Default)]
struct ScriptBackend {
    seen: Mutex<Vec<(Vec<ChatMessage>, Vec<String>)>>,
}

impl ScriptBackend {
    /// `ask_*` が提示された要求（= 進行役 `tr_a` のターン）だけを古い順で返す。
    fn requests_of_a(&self) -> Vec<Vec<ChatMessage>> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, tools)| tools.iter().any(|t| t.starts_with("ask_")))
            .map(|(messages, _)| messages.clone())
            .collect()
    }

    fn all(&self) -> Vec<Vec<ChatMessage>> {
        self.seen.lock().unwrap().iter().map(|(m, _)| m.clone()).collect()
    }
}

#[async_trait::async_trait]
impl LlmBackend for ScriptBackend {
    fn name(&self) -> &str {
        "script"
    }

    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        let tools: Vec<String> = req.tools.iter().map(|t| t.name.clone()).collect();
        self.seen.lock().unwrap().push((req.messages.clone(), tools));
        let last_user = req
            .messages
            .iter()
            .rev()
            .find(|m| m.role == Role::User)
            .map(|m| m.content.clone())
            .unwrap_or_default();
        let after_tool = req.messages.last().is_some_and(|m| m.role == Role::Tool);
        let ask = req.tools.iter().find(|t| t.name.starts_with("ask_"));
        if let Some(ask) = ask
            && !after_tool
            && (last_user.contains("キイテ") || last_user.contains("シッパイ"))
        {
            return Ok(response(
                "",
                vec![ToolCall {
                    id: "c1".into(),
                    name: ask.name.clone(),
                    args: serde_json::json!({ "message": SECRET_ARG }),
                    extra: None,
                }],
            ));
        }
        // 履歴に畳まれた過去の発話ではなく、今回の封筒の後ろだけを見る。
        let incoming = last_user.rsplit("【送り手").next().unwrap_or_default();
        if incoming.contains("ワタシテ")
            && let Some(transfer) = req.tools.iter().find(|t| t.name.starts_with("transfer_to_"))
        {
            return Ok(response(
                "",
                vec![ToolCall {
                    id: "t1".into(),
                    name: transfer.name.clone(),
                    args: serde_json::json!({ "message": SECRET_ARG }),
                    extra: None,
                }],
            ));
        }
        if after_tool && last_user.contains("シッパイ") {
            return Err(LlmError::Config("落ちた".into()));
        }
        Ok(response("答えです", Vec::new()))
    }
}

async fn boot(dir: &TempDir, backend: Arc<ScriptBackend>, language: Language) -> Orchestrator {
    boot_with(dir, backend, language, OrchestratorConfig::default()).await
}

async fn boot_with(
    dir: &TempDir,
    backend: Arc<ScriptBackend>,
    language: Language,
    config: OrchestratorConfig,
) -> Orchestrator {
    let orchestrator = Orchestrator::bootstrap(
        ConfigStore::new(&dir.0),
        Arc::new(FixedBackendFactory::new(backend)),
        Arc::new(InMemorySecretStore::new()),
        OrchestratorConfig {
            schedule_interval: Duration::from_secs(3600),
            ..config
        },
    )
    .await
    .expect("bootstrap できること");
    orchestrator.set_language(language).await.unwrap();
    orchestrator
        .upsert_template(ModelTemplate::new("tpl", "既定", "mock-model"))
        .await
        .unwrap();
    orchestrator
}

/// `tr_a` が `tr_b` へ繋がる。2 体とも広場ログを聞かない（節以外の可変文脈を出さない）。
async fn village(dir: &TempDir, backend: Arc<ScriptBackend>, language: Language) -> Orchestrator {
    populate(boot(dir, backend, language).await).await
}

async fn populate(orchestrator: Orchestrator) -> Orchestrator {
    for id in ["tr_a", "tr_b"] {
        let mut spec = AgentSpec::new(AgentId::from(id), id, "tpl");
        spec.hears_room_log = false;
        orchestrator.create_agent(spec).await.unwrap();
    }
    orchestrator
        .set_connections(&AgentId::from("tr_a"), vec![AgentId::from("tr_b")])
        .await
        .unwrap();
    start(&orchestrator).await;
    orchestrator
}

async fn start(orchestrator: &Orchestrator) {
    for id in ["tr_a", "tr_b"] {
        orchestrator.start_agent(&AgentId::from(id)).await.unwrap();
    }
}

async fn shutdown(orchestrator: Orchestrator) {
    for id in ["tr_a", "tr_b"] {
        let _ = orchestrator.stop_agent(&AgentId::from(id)).await;
    }
    drop(orchestrator);
    tokio::task::yield_now().await;
}

async fn say(orchestrator: &Orchestrator, text: &str) {
    let mut rx = orchestrator.subscribe();
    orchestrator
        .send_user_message(&AgentId::from("tr_a"), text)
        .await
        .unwrap();
    while tokio::time::timeout(Duration::from_millis(500), rx.recv())
        .await
        .is_ok()
    {}
}

/// 要求の最後の user 発話（可変文脈 + 封筒）。
fn last_user(messages: &[ChatMessage]) -> String {
    messages
        .iter()
        .rev()
        .find(|m| m.role == Role::User)
        .expect("user 発話がある")
        .content
        .clone()
}

/// `tr_a` の、そのターンの 1 周目の要求（ツール結果を含まないもの）を古い順で。
fn first_rounds_of_a(backend: &ScriptBackend) -> Vec<Vec<ChatMessage>> {
    backend
        .requests_of_a()
        .into_iter()
        .filter(|messages| !messages.iter().any(|m| m.role == Role::Tool))
        .collect()
}

#[tokio::test]
async fn the_next_turn_carries_the_section_and_nothing_else_changes() {
    let dir = TempDir::new("next");
    let backend = Arc::new(ScriptBackend::default());
    let orchestrator = village(&dir, Arc::clone(&backend), Language::Ja).await;

    say(&orchestrator, "キイテ").await;
    say(&orchestrator, "ありがとう").await;

    let turns = first_rounds_of_a(&backend);
    assert_eq!(turns.len(), 2, "tr_a のターンは 2 本: {turns:#?}");
    let first = last_user(&turns[0]);
    let second = last_user(&turns[1]);
    assert!(!first.contains(JA_HEADING), "最初のターンには直前が無い: {first}");

    let ask_name = backend.seen.lock().unwrap()[0].1.iter().find(|t| t.starts_with("ask_")).cloned().unwrap();
    let section = format!(
        "{JA_HEADING}\nコアが記録した、あなたが直前のターンで呼んだツールです（あなたが書いた文ではありません）: {ask_name} ×1"
    );
    assert!(
        second.contains(&section),
        "次のターンの user 発話に節がある: {second}"
    );
    let envelope_at = second.find("【送り手").expect("封筒がある");
    assert!(
        second.find(JA_HEADING).unwrap() < envelope_at,
        "節は封筒の前: {second}"
    );

    // 履歴の assistant の席（replied）は変わらない。
    let replied: Vec<&ChatMessage> = turns[1].iter().filter(|m| m.role == Role::Assistant).collect();
    assert_eq!(replied.len(), 1);
    assert_eq!(replied[0].content, "答えです", "replied に 1 字も足さない");

    // 引数の文字列は tr_a のどの要求にも出ない（ツールの周は除いた 1 周目だけを見る）。
    for messages in &turns {
        assert!(
            messages.iter().all(|m| !m.content.contains(SECRET_ARG)),
            "引数は節にも履歴にも入らない: {messages:#?}"
        );
    }

    // 会話ペインの発話（利用者宛て・依頼主宛て）に節は無い。
    let log = orchestrator.message_log(None).await;
    assert!(!log.is_empty());
    for message in &log {
        assert!(
            !message.content.contains(JA_HEADING) && !message.content.contains("コアが記録した"),
            "配る発話に節は無い: {message:?}"
        );
    }

    shutdown(orchestrator).await;
}

/// 直前のターンがツールを呼んでいなければ、同じ文を送ったターンどうしの user 発話はバイト等価。
#[tokio::test]
async fn without_calls_the_sent_string_is_unchanged() {
    for (language, heading) in [(Language::Ja, JA_HEADING), (Language::En, EN_HEADING)] {
        let dir = TempDir::new("plain");
        let backend = Arc::new(ScriptBackend::default());
        let orchestrator = village(&dir, Arc::clone(&backend), language).await;
        say(&orchestrator, "やあ").await;
        say(&orchestrator, "やあ").await;
        let turns = first_rounds_of_a(&backend);
        assert_eq!(turns.len(), 2);
        let (first, second) = (last_user(&turns[0]), last_user(&turns[1]));
        assert!(!second.contains(heading), "{second}");
        assert_eq!(first, second, "ツールを呼ばないターンの次は今と同じ文字列 ({language:?})");
        shutdown(orchestrator).await;
    }
}

#[tokio::test]
async fn an_english_village_gets_the_english_section() {
    let dir = TempDir::new("en");
    let backend = Arc::new(ScriptBackend::default());
    let orchestrator = village(&dir, Arc::clone(&backend), Language::En).await;
    say(&orchestrator, "キイテ").await;
    say(&orchestrator, "thanks").await;
    let turns = first_rounds_of_a(&backend);
    let second = last_user(&turns[1]);
    assert!(
        second.contains(&format!(
            "{EN_HEADING}\nRecorded by the core — the tools you called in your previous turn (not text you wrote): ask_"
        )),
        "{second}"
    );
    assert!(!second.contains(JA_HEADING));
    shutdown(orchestrator).await;
}

/// 材料は会話の記録なので、再起動の後も同じ節が組める（凍結 2）。
#[tokio::test]
async fn the_section_survives_a_restart() {
    let dir = TempDir::new("restart");
    {
        let backend = Arc::new(ScriptBackend::default());
        let orchestrator = village(&dir, backend, Language::Ja).await;
        say(&orchestrator, "キイテ").await;
        shutdown(orchestrator).await;
    }
    let backend = Arc::new(ScriptBackend::default());
    let orchestrator = boot(&dir, Arc::clone(&backend), Language::Ja).await;
    start(&orchestrator).await;
    say(&orchestrator, "ありがとう").await;
    let turns = first_rounds_of_a(&backend);
    assert_eq!(turns.len(), 1);
    assert!(last_user(&turns[0]).contains(JA_HEADING), "{:#?}", turns[0]);
    shutdown(orchestrator).await;
}

/// 失敗で止まったターンも区間を記録するので、次のターンに節が出る（凍結 3）。
#[tokio::test]
async fn a_turn_that_failed_after_a_call_still_leaves_the_section() {
    let dir = TempDir::new("failed");
    let backend = Arc::new(ScriptBackend::default());
    let orchestrator = village(&dir, Arc::clone(&backend), Language::Ja).await;
    say(&orchestrator, "シッパイ").await;
    // 1 本目のターンが本当に失敗で終わり、区間を記録していること（ここが崩れると下の検査が
    // 完走したターンの検査と同じになる）。
    let session = orchestrator.current_session();
    let roots = orchestrator.causal_roots(&session).expect("根を読めること");
    let view = orchestrator
        .causal_timeline(&session, &roots[0].message_id)
        .await
        .expect("図を組めること");
    let first = view
        .rows
        .iter()
        .find(|r| r.turn.agent_id == "tr_a")
        .expect("tr_a のターン");
    assert!(
        matches!(first.turn.stop, fuseforks_core::session_store::TurnStop::Failed { .. }),
        "1 本目は失敗で止まる: {:?}",
        first.turn.stop
    );
    assert!(first.turn.tools.iter().any(|s| s.name.starts_with("ask_")), "{:?}", first.turn.tools);
    // 設定エラーで個体が落ちていれば起動し直す（落ちていなければ何もしない）。
    let _ = orchestrator.start_agent(&AgentId::from("tr_a")).await;
    say(&orchestrator, "ありがとう").await;
    let turns = first_rounds_of_a(&backend);
    let last = turns.last().expect("2 本目のターンがある");
    let text = last_user(last);
    assert!(text.contains("ありがとう"), "2 本目のターンを見ている: {text}");
    assert!(text.contains(JA_HEADING), "失敗したターンの次にも節: {text}");
    shutdown(orchestrator).await;
}

/// 新しい会話では、前の会話のターンを拾わない（凍結 2 — 材料はその会話の記録）。
#[tokio::test]
async fn a_new_chat_does_not_pick_up_the_previous_conversation() {
    let dir = TempDir::new("newchat");
    let backend = Arc::new(ScriptBackend::default());
    let orchestrator = village(&dir, Arc::clone(&backend), Language::Ja).await;
    say(&orchestrator, "キイテ").await;
    orchestrator.reset_conversation().await.unwrap();
    say(&orchestrator, "ありがとう").await;
    let turns = first_rounds_of_a(&backend);
    let text = last_user(turns.last().unwrap());
    assert!(text.contains("ありがとう"));
    assert!(!text.contains(JA_HEADING), "別の会話の節は出ない: {text}");
    // 念のため、どの要求にも引数は出ていない。
    for messages in backend.all() {
        for m in &messages {
            if m.role != Role::Assistant && m.role != Role::Tool && m.content.contains(SECRET_ARG) {
                // tr_b が受け取る依頼文そのものには引数が入る（それは委譲の本文）。
                assert!(m.content.contains("【送り手"), "{m:?}");
            }
        }
    }
    shutdown(orchestrator).await;
}

/// 転送で終えたターンの次に、誰へ渡したかと答えの行き先が載る（凍結 9）。履歴に残るのは渡した文だけで、
/// それだけだと済んだ件か分からず、次の `ask` に同じ依頼を入れ直した（2026-12-17 の実機）。
#[tokio::test]
async fn the_turn_after_a_transfer_says_who_took_it_over() {
    for (language, heading, line) in [
        (
            Language::Ja,
            JA_HEADING,
            "コアが記録した、あなたが直前のターンで会話を転送した相手です（あなたが書いた文ではありません）: tr_b。\
             渡した依頼は相手が引き受けており、答えはあなたではなく利用者へ直接返ります。",
        ),
        (
            Language::En,
            EN_HEADING,
            "Recorded by the core — who you transferred the conversation to in your previous turn (not text you wrote): tr_b. \
             They have taken over that request, and the answer goes directly to the user, not to you.",
        ),
    ] {
        let dir = TempDir::new("handoff");
        let backend = Arc::new(ScriptBackend::default());
        let orchestrator = village(&dir, Arc::clone(&backend), language).await;
        say(&orchestrator, "ワタシテ").await;
        say(&orchestrator, "ありがとう").await;
        let turns = first_rounds_of_a(&backend);
        assert_eq!(turns.len(), 2, "{turns:#?}");
        let second = last_user(&turns[1]);
        assert!(second.contains(&format!("{heading}\n{line}")), "{second}");
        // 渡した文は節に入れない（履歴の assistant の席にだけ、今までどおり残る）。
        assert!(!second.contains(SECRET_ARG), "{second}");
        // 2 ターン目は転送していないので、3 ターン目には残らない。
        say(&orchestrator, "次の件").await;
        let turns = first_rounds_of_a(&backend);
        assert!(!last_user(&turns[2]).contains(heading), "直前のターンだけ: {:#?}", turns[2]);
        shutdown(orchestrator).await;
    }
}

/// 相手が止まっていて届かなかった転送は「引き受けた」と書かない（凍結 9）。
#[tokio::test]
async fn a_transfer_that_was_not_delivered_is_not_recorded_as_taken_over() {
    let dir = TempDir::new("undelivered");
    let backend = Arc::new(ScriptBackend::default());
    let orchestrator = village(&dir, Arc::clone(&backend), Language::Ja).await;
    orchestrator.stop_agent(&AgentId::from("tr_b")).await.unwrap();
    say(&orchestrator, "ワタシテ").await;
    say(&orchestrator, "ありがとう").await;
    let turns = first_rounds_of_a(&backend);
    assert_eq!(turns.len(), 2);
    // 本当に転送を選んだこと（ここが崩れると、下の検査は普通の答えの検査と同じになる）。
    assert!(
        turns[1].iter().any(|m| m.role == Role::Assistant && m.content == SECRET_ARG),
        "1 本目は転送で終わる: {:#?}",
        turns[1]
    );
    let second = last_user(&turns[1]);
    assert!(!second.contains(JA_HEADING), "{second}");
    shutdown(orchestrator).await;
}

/// hop の上限で配送されなかった転送も「引き受けた」と書かない（凍結 9）。
#[tokio::test]
async fn a_transfer_stopped_by_the_hop_limit_is_not_recorded_as_taken_over() {
    let dir = TempDir::new("hop");
    let backend = Arc::new(ScriptBackend::default());
    let config = OrchestratorConfig { max_hops: 1, ..OrchestratorConfig::default() };
    let orchestrator = populate(boot_with(&dir, Arc::clone(&backend), Language::Ja, config).await).await;
    say(&orchestrator, "ワタシテ").await;
    say(&orchestrator, "ありがとう").await;
    let turns = first_rounds_of_a(&backend);
    assert_eq!(turns.len(), 2);
    assert!(
        turns[1].iter().any(|m| m.role == Role::Assistant && m.content == SECRET_ARG),
        "1 本目は転送で終わる: {:#?}",
        turns[1]
    );
    assert!(!last_user(&turns[1]).contains(JA_HEADING), "{}", last_user(&turns[1]));
    shutdown(orchestrator).await;
}
