//! ローカルのモデル（Spec 86 P1）— 呼び出しのたびに入口を引くバックエンド（`local_llm_contract` 2 / 14）。
//!
//! # 何を留めるか
//!
//! 1. **呼び出しの直前に、ホストが返した URL と鍵で送る** — 保存された `baseUrl`（必ず失敗する値）も
//!    テンプレートの鍵も使わない。スタブは鍵の無い要求に 401 を返す（`llama-server` と同じ — P0 実測）
//! 2. **入口が変われば（サーバーを起こし直せば）次の呼び出しは新しい入口へ送る**（古いポートへ送り続けない）
//! 3. **接続テスト（`chat_once`）も同じ口を通る** — 差し込まない経路が残ると 401 で止まる（D5）
//! 4. **使えないときは `LlmError::LocalModel` と理由**、`ErrorPayload.localModel` に印が付く（契約 14）
//! 5. **ホストを差し込まない起動では `not_running`**（GUI なし — 契約 16 の前に止まる形）
//! 6. **考えさせるかはテンプレートの思考段階に従い、ローカルへの要求にだけ書く**（契約 25）
//! 7. **system は先頭の 1 本だけ**（契約 26）— Qwen3.5 の会話の雛形は 2 本目を断る。外への要求は変えない
//! 8. **使っている印は答えを受け取るまで持つ**。入口を待つ間は打ち切れる（契約 27）

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use fuseforks_core::llm::local::{
    LocalConnection, LocalEndpoint, LocalModelHost, LocalModelReason, LocalModelUnavailable,
};
use fuseforks_core::llm::{BackendFactory, ChatMessage, ChatRequest, HttpBackendFactory, LlmError};
use fuseforks_core::{CoreError, ErrorPayload, InMemorySecretStore, LocalModelRef, ModelTemplate};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// `Authorization` を記録し、期待する鍵でなければ 401 を返す最小の HTTP/1.1 スタブ。
async fn spawn_stub(expected_key: &'static str, seen: Arc<Mutex<Vec<String>>>) -> u16 {
    spawn_recording_stub(expected_key, seen, Arc::default()).await
}

/// [`spawn_stub`] に加えて、届いた本文も記録する。
async fn spawn_recording_stub(
    expected_key: &'static str,
    seen: Arc<Mutex<Vec<String>>>,
    bodies: Arc<Mutex<Vec<serde_json::Value>>>,
) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else { return };
            let seen = Arc::clone(&seen);
            let bodies = Arc::clone(&bodies);
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                // ヘッダの終わりと本文の長さまで読む。
                loop {
                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(end) = find(&buf, b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..end]).to_string();
                        let len = head
                            .lines()
                            .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
                            .unwrap_or(0);
                        if buf.len() >= end + 4 + len {
                            let auth = head
                                .lines()
                                .find_map(|l| {
                                    let (k, v) = l.split_once(':')?;
                                    k.eq_ignore_ascii_case("authorization").then(|| v.trim().to_owned())
                                })
                                .unwrap_or_default();
                            seen.lock().unwrap().push(auth.clone());
                            bodies.lock().unwrap().push(serde_json::from_slice(&buf[end + 4..end + 4 + len]).unwrap());
                            let ok = auth == format!("Bearer {expected_key}");
                            let (status, body) = if ok {
                                (
                                    "200 OK",
                                    r#"{"id":"x","object":"chat.completion","choices":[{"index":0,"message":{"role":"assistant","content":"ローカルの答え"},"finish_reason":"stop"}],"usage":{"prompt_tokens":5,"completion_tokens":3,"total_tokens":8}}"#,
                                )
                            } else {
                                ("401 Unauthorized", r#"{"error":{"message":"Invalid API Key","type":"authentication_error","code":401}}"#)
                            };
                            let resp = format!(
                                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = socket.write_all(resp.as_bytes()).await;
                            let _ = socket.shutdown().await;
                            return;
                        }
                    }
                }
            });
        }
    });
    port
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// 入口を外から差し替えられる偽のホスト。呼ばれた回数と渡された `-c` を記録する。
struct FakeHost {
    answer: Mutex<Result<LocalEndpoint, LocalModelUnavailable>>,
    calls: Mutex<Vec<(LocalModelRef, u32)>>,
}

#[async_trait]
impl LocalModelHost for FakeHost {
    async fn endpoint(&self, model: &LocalModelRef, context_length: u32) -> Result<LocalConnection, LocalModelUnavailable> {
        self.calls.lock().unwrap().push((model.clone(), context_length));
        let endpoint = self.answer.lock().unwrap().clone()?;
        Ok(LocalConnection { endpoint, lease: Box::new(()) })
    }
}

fn model() -> LocalModelRef {
    LocalModelRef {
        repo: "unsloth/Qwen3-0.6B-GGUF".to_owned(),
        file: "Qwen3-0.6B-IQ4_XS.gguf".to_owned(),
    }
}

/// 保存された値を全部「使ってはいけないもの」にしたローカルのテンプレート。
fn local_template() -> ModelTemplate {
    let mut t = ModelTemplate::new("local", "ローカル", "qwen3-0.6b");
    t.local_model = Some(model());
    t.base_url = fuseforks_core::LOCAL_MODEL_BASE_URL.to_owned();
    t.context_length = 8_192;
    // 保存された鍵は keyring を指すが、ストアには何も無い — 読みに行けば Config で落ちる。
    t.credential = fuseforks_core::CredentialSource::Keyring;
    t
}

fn request() -> ChatRequest {
    ChatRequest::plain("qwen3-0.6b", vec![ChatMessage::user("こんにちは")], 16)
}

fn endpoint(port: u16, key: &str) -> LocalEndpoint {
    LocalEndpoint {
        base_url: format!("http://127.0.0.1:{port}/v1"),
        api_key: key.to_owned(),
    }
}

#[tokio::test]
async fn each_call_sends_the_key_the_host_returned_and_follows_a_new_endpoint() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let first = spawn_stub("key-one", Arc::clone(&seen)).await;
    let second = spawn_stub("key-two", Arc::clone(&seen)).await;
    let host = Arc::new(FakeHost {
        answer: Mutex::new(Ok(endpoint(first, "key-one"))),
        calls: Mutex::new(Vec::new()),
    });
    let factory = HttpBackendFactory::strict(Arc::new(InMemorySecretStore::new()))
        .with_local_models(Arc::clone(&host) as Arc<dyn LocalModelHost>);
    let backend = factory.create(&local_template()).unwrap().backend;

    let reply = backend.chat(request()).await.unwrap();
    assert_eq!(reply.text.as_deref(), Some("ローカルの答え"));

    // サーバーを起こし直した形 — ポートも鍵も変わる。次の呼び出しは新しい入口へ。
    *host.answer.lock().unwrap() = Ok(endpoint(second, "key-two"));
    backend.chat(request()).await.unwrap();

    // 接続テストの口（再試行の輪を通らない 1 回）も同じ差し込み口を通る。
    backend.chat_once(request()).await.unwrap();

    assert_eq!(
        *seen.lock().unwrap(),
        vec!["Bearer key-one", "Bearer key-two", "Bearer key-two"],
        "呼び出しごとにホストの鍵で送る"
    );
    let calls = host.calls.lock().unwrap();
    assert_eq!(calls.len(), 3, "入口は呼び出しのたびに引く");
    assert!(calls.iter().all(|(m, c)| *m == model() && *c == 8_192), "-c はテンプレートの値");
}

/// `llama-server` は対応モデルで考えさせるのが既定なので、**未指定でも「考えさせない」を書く**（省くと考える）。
/// 外の互換サーバーへは欄ごと送らない（知らない欄は 400 で断られうる）。
#[tokio::test]
async fn thinking_follows_the_effort_and_only_local_requests_say_so() {
    use fuseforks_core::llm::{Effort, Provider};
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let port = spawn_recording_stub("key", Arc::default(), Arc::clone(&bodies)).await;
    let host = Arc::new(FakeHost {
        answer: Mutex::new(Ok(endpoint(port, "key"))),
        calls: Mutex::new(Vec::new()),
    });
    let secrets = Arc::new(InMemorySecretStore::new());
    let factory = HttpBackendFactory::strict(Arc::clone(&secrets) as Arc<dyn fuseforks_core::SecretStore>)
        .with_local_models(host as Arc<dyn LocalModelHost>);
    let local = factory.create(&local_template()).unwrap().backend;
    let mut thinking = request();
    thinking.effort = Some(Effort::Low);
    local.chat(request()).await.unwrap();
    local.chat(thinking.clone()).await.unwrap();
    local.chat_once(request()).await.unwrap();

    let mut remote = ModelTemplate::new("remote", "外", "some-model");
    remote.base_url = format!("http://127.0.0.1:{port}/v1");
    remote.provider = Some(Provider::OpenAiCompat);
    remote.credential = fuseforks_core::CredentialSource::Keyring;
    fuseforks_core::SecretStore::set(secrets.as_ref(), "remote", "key").unwrap();
    factory.create(&remote).unwrap().backend.chat(thinking).await.unwrap();

    let bodies = bodies.lock().unwrap();
    let sent: Vec<_> = bodies.iter().map(|b| b.get("chat_template_kwargs").cloned()).collect();
    let says = |on: bool| Some(serde_json::json!({ "enable_thinking": on }));
    assert_eq!(sent, [says(false), says(true), says(false), None]);
}

/// Qwen3.5 の会話の雛形は、先頭以外の system を断る（`System message must be at the beginning.` = サーバーは 500）。
/// 村は、つながりのある個体の毎ターン（人格 + 手順）と、ツールの上限に達した後のまとめで 2 本目を積む。
#[tokio::test]
async fn a_local_request_has_one_system_message_at_the_head() {
    use fuseforks_core::llm::{Provider, ToolCall};
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let port = spawn_recording_stub("key", Arc::default(), Arc::clone(&bodies)).await;
    let host = Arc::new(FakeHost {
        answer: Mutex::new(Ok(endpoint(port, "key"))),
        calls: Mutex::new(Vec::new()),
    });
    let secrets = Arc::new(InMemorySecretStore::new());
    let factory = HttpBackendFactory::strict(Arc::clone(&secrets) as Arc<dyn fuseforks_core::SecretStore>)
        .with_local_models(host as Arc<dyn LocalModelHost>);
    let mut remote = ModelTemplate::new("remote", "外", "some-model");
    remote.base_url = format!("http://127.0.0.1:{port}/v1");
    remote.provider = Some(Provider::OpenAiCompat);
    remote.credential = fuseforks_core::CredentialSource::Keyring;
    fuseforks_core::SecretStore::set(secrets.as_ref(), "remote", "key").unwrap();

    let call = ToolCall {
        id: "c1".to_owned(),
        name: "fetch".to_owned(),
        args: serde_json::json!({}),
        extra: None,
    };
    let after_tools = vec![
        ChatMessage::system("人格"),
        ChatMessage::system("手順"),
        ChatMessage::user("依頼"),
        ChatMessage::assistant_tool_calls("", vec![call]),
        ChatMessage::tool_result("c1", "fetch", "結果"),
        ChatMessage::system("まとめて"),
    ];
    let after_user = vec![ChatMessage::system("人格"), ChatMessage::user("依頼"), ChatMessage::system("JSON で")];
    let send = |messages: Vec<ChatMessage>| ChatRequest::plain("m", messages, 16);
    let local = factory.create(&local_template()).unwrap().backend;
    local.chat(send(after_tools.clone())).await.unwrap();
    local.chat(send(after_user)).await.unwrap();
    factory.create(&remote).unwrap().backend.chat(send(after_tools)).await.unwrap();

    let bodies = bodies.lock().unwrap();
    let shape = |i: usize| -> Vec<(String, String)> {
        bodies[i]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| {
                (m["role"].as_str().unwrap().to_owned(), m["content"].as_str().unwrap_or_default().to_owned())
            })
            .collect()
    };
    let pair = |role: &str, text: &str| (role.to_owned(), text.to_owned());
    assert_eq!(
        shape(0),
        [
            pair("system", "人格\n\n手順"),
            pair("user", "依頼"),
            pair("assistant", ""),
            pair("tool", "結果"),
            pair("user", "まとめて"),
        ],
        "ツールの結果の後ろの指示は、その場所で利用者の発話にする"
    );
    assert_eq!(shape(1), [pair("system", "人格"), pair("user", "依頼\n\nJSON で")], "利用者の発話の直後なら足す");
    let roles: Vec<String> = shape(2).into_iter().map(|(role, _)| role).collect();
    assert_eq!(roles, ["system", "system", "user", "assistant", "tool", "system"], "外への要求は変えない");
}

/// 印を配り、いま持たれているかを外から数えられるホスト。`endpoint` が `None` なら入口を返さず待たせ続ける。
struct LeasingHost {
    endpoint: Option<LocalEndpoint>,
    lease: Arc<()>,
}

#[async_trait]
impl LocalModelHost for LeasingHost {
    async fn endpoint(&self, _: &LocalModelRef, _: u32) -> Result<LocalConnection, LocalModelUnavailable> {
        match &self.endpoint {
            Some(endpoint) => Ok(LocalConnection {
                endpoint: endpoint.clone(),
                lease: Box::new(Arc::clone(&self.lease)),
            }),
            None => std::future::pending().await,
        }
    }
}

fn leasing_backend(host: LeasingHost) -> Arc<dyn fuseforks_core::llm::LlmBackend> {
    HttpBackendFactory::strict(Arc::new(InMemorySecretStore::new()))
        .with_local_models(Arc::new(host))
        .create(&local_template())
        .unwrap()
        .backend
}

#[tokio::test]
async fn the_lease_is_held_until_the_answer_arrives() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let lease = Arc::new(());
    let backend = leasing_backend(LeasingHost { endpoint: Some(endpoint(port, "key")), lease: Arc::clone(&lease) });
    // テストの 1 つ + ホストの 1 つ。答えている間は、呼び出しの 1 つが足される。
    let idle = Arc::strong_count(&lease);
    for which in ["chat", "chat_cancellable", "chat_once"] {
        let call = tokio::spawn({
            let backend = Arc::clone(&backend);
            async move {
                match which {
                    "chat" => backend.chat(request()).await,
                    "chat_once" => backend.chat_once(request()).await,
                    _ => backend.chat_cancellable(request(), Some(Default::default())).await,
                }
            }
        });
        // 要求が届いた = サーバーが答えている途中。
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 8192];
        assert!(socket.read(&mut buf).await.unwrap() > 0);
        assert_eq!(Arc::strong_count(&lease), idle + 1, "{which}: 答えている間は持つ");
        let body = r#"{"choices":[{"index":0,"message":{"role":"assistant","content":"答え"},"finish_reason":"stop"}]}"#;
        let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        socket.write_all(resp.as_bytes()).await.unwrap();
        call.await.unwrap().unwrap();
        assert_eq!(Arc::strong_count(&lease), idle, "{which}: 答えたら落とす");
    }
}

#[tokio::test]
async fn waiting_for_the_server_can_be_interrupted() {
    let backend = leasing_backend(LeasingHost { endpoint: None, lease: Arc::new(()) });
    let token = tokio_util::sync::CancellationToken::new();
    let call = tokio::spawn({
        let token = token.clone();
        async move { backend.chat_cancellable(request(), Some(token)).await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(!call.is_finished(), "入口を待っている");
    token.cancel();
    let err = tokio::time::timeout(std::time::Duration::from_secs(5), call).await.expect("すぐ戻る").unwrap().unwrap_err();
    assert!(matches!(err, LlmError::LocalModel { reason: LocalModelReason::NotRunning, .. }), "{err:?}");
}

#[tokio::test]
async fn an_unavailable_model_is_a_local_model_error_with_the_reason_on_the_payload() {
    let host = Arc::new(FakeHost {
        answer: Mutex::new(Err(LocalModelUnavailable::new(
            LocalModelReason::MissingLibrary,
            "error while loading shared libraries: libgomp.so.1",
        ))),
        calls: Mutex::new(Vec::new()),
    });
    let factory = HttpBackendFactory::strict(Arc::new(InMemorySecretStore::new()))
        .with_local_models(host as Arc<dyn LocalModelHost>);
    let backend = factory.create(&local_template()).unwrap().backend;

    let err = backend.chat(request()).await.unwrap_err();
    assert!(
        matches!(&err, LlmError::LocalModel { reason: LocalModelReason::MissingLibrary, model, .. } if model == "unsloth/Qwen3-0.6B-GGUF/Qwen3-0.6B-IQ4_XS.gguf"),
        "{err:?}"
    );
    assert_eq!(err.code(), "LLM_LOCAL_MODEL");
    assert!(!err.is_transient(), "同じ状態で送り直しても通らない");

    let payload = ErrorPayload::from(&CoreError::Llm(err));
    let notice = payload.local_model.clone().expect("印が付く");
    assert_eq!(notice.reason, LocalModelReason::MissingLibrary);
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(json["localModel"]["reason"], "missing_library", "ワイヤは camelCase の欄と snake_case の理由");
}

#[tokio::test]
async fn without_a_host_a_local_template_is_not_running() {
    let factory = HttpBackendFactory::strict(Arc::new(InMemorySecretStore::new()));
    let err = match factory.create(&local_template()) {
        Ok(_) => panic!("ホストが無ければ組めない"),
        Err(err) => err,
    };
    assert!(
        matches!(err, LlmError::LocalModel { reason: LocalModelReason::NotRunning, .. }),
        "{err:?}"
    );
}

#[test]
fn a_template_without_a_local_model_does_not_write_the_field() {
    let json = serde_json::to_value(ModelTemplate::new("tpl", "既定", "gpt-4o")).unwrap();
    assert!(json.get("localModel").is_none(), "ローカルを使わない村はバイト等価");
    let json = serde_json::to_value(local_template()).unwrap();
    assert_eq!(json["localModel"]["repo"], "unsloth/Qwen3-0.6B-GGUF");
    assert_eq!(json["localModel"]["file"], "Qwen3-0.6B-IQ4_XS.gguf");
    let back: ModelTemplate = serde_json::from_value(json).unwrap();
    assert_eq!(back.local_model, Some(model()));
}

/// 保存の入口が 3 欄を固定する（契約 2）。画面の下書きがどんな値を送っても、外の接続先と鍵の要求は残らない。
#[tokio::test]
async fn saving_a_local_template_pins_where_it_connects() {
    use fuseforks_core::llm::Provider;
    use fuseforks_core::{ConfigStore, CredentialSource, FixedBackendFactory, Orchestrator, OrchestratorConfig};
    let dir = std::env::temp_dir().join(format!("ff-local-pin-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let orchestrator = Orchestrator::bootstrap(
        ConfigStore::new(&dir),
        Arc::new(FixedBackendFactory::echo("[echo]")),
        Arc::new(InMemorySecretStore::new()),
        OrchestratorConfig { run_schedules: false, ..OrchestratorConfig::default() },
    )
    .await
    .unwrap();
    let mut local = local_template();
    local.base_url = "https://api.openai.com/v1".to_owned();
    local.provider = Some(Provider::Gemini);
    orchestrator.upsert_template(local).await.unwrap();
    let mut remote = ModelTemplate::new("remote", "外", "gpt");
    remote.base_url = "https://example.test/v1".to_owned();
    orchestrator.upsert_template(remote).await.unwrap();

    let saved = orchestrator.templates().await;
    let find = |id: &str| saved.iter().find(|t| t.id.as_str() == id).unwrap();
    let local = find("local");
    assert_eq!(local.base_url, fuseforks_core::LOCAL_MODEL_BASE_URL);
    assert_eq!(local.provider, Some(Provider::OpenAiCompat));
    assert_eq!(local.credential, CredentialSource::NotRequired);
    assert_eq!(find("remote").base_url, "https://example.test/v1", "ローカルでないものには触らない");
    let _ = std::fs::remove_dir_all(&dir);
}
