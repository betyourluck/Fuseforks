//! ローカル LLM の取得と展開とサーバー（Spec 86 P1・`local_llm_contract`）。
//!
//! 取得は最小の HTTP/1.1 スタブ（ループバック）で、サーバーは Python の偽物
//! （`tests/support/fake_llama_server.py`）で確かめる。本物の配布物とモデルは使わない（P0 で測った）。
//!
//! 留めること:
//! - 取得: tree API の sha256 で確かめて rename・一覧へ記録 / 不一致なら何も残さない / 許していないホストへの
//!   リダイレクトで止まる / 取り消しで何も残さない（契約 5〜7）
//! - 展開: 平らな zip / tar のリンクは同じ階層の通常ファイルに届くものだけ / `..` や外を指すリンクは 1 項目も
//!   書かずに断る / sha256 が定数と違う配布物は展開しない（契約 3・4）
//! - サーバー: 環境を閉じて鍵だけを渡す・鍵なしは 401・引数は閉じた並び・落ちたら次の呼び出しで起こし直す・
//!   bind の失敗は選び直す・共有ライブラリが無ければ `missing_library`・止めたら終わる（契約 8〜14）
//! - GPU（Spec 87）: GPU で落ちたら CPU で 1 回だけ起こし直し、そのモデルだけ印を付ける・CPU でも落ちるなら印を
//!   付けない・設定を変えたら起こし直す・載った層を読む・古い配布物はサーバーが無いときだけ消す（契約 21〜24）

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fuseforks_core::llm::local::{LocalEndpoint, LocalModelHost, LocalModelReason, LocalModelUnavailable};
use fuseforks_core::LocalModelRef;
use fuseforks_host::local_llm::fetch::{self, FetchError, HostPolicy, Progress};
use fuseforks_host::local_llm::manage::{
    DownloadSource, DownloadState, DownloadStep, FailureReason, LocalDownload, LocalModels, StartOutcome, TrashOutcome,
};
use fuseforks_host::local_llm::runtime::{self, ArchiveKind, RuntimeAsset, RuntimeError};
use fuseforks_host::local_llm::server::{LocalServers, Placement, ServerOptions};
use fuseforks_host::local_llm::{archive, download_model, Catalog, LocalLlmPaths};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

// ---------------------------------------------------------------------------
// 道具

static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// テストごとの一時フォルダ（通し番号 — ナノ秒の衝突で共有しない）。
fn temp_dir(tag: &str) -> PathBuf {
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("ff-local-llm-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn sha_hex(bytes: &[u8]) -> String {
    fetch::hex(&Sha256::digest(bytes))
}

#[derive(Clone)]
struct Reply {
    status: &'static str,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn ok(body: impl Into<Vec<u8>>) -> Reply {
    Reply { status: "200 OK", headers: Vec::new(), body: body.into() }
}

fn redirect(to: &str) -> Reply {
    Reply { status: "302 Found", headers: vec![("Location".into(), to.into())], body: Vec::new() }
}

/// パス → 応答 の表を返す最小のスタブ。表に無いパスは 404。
async fn spawn_stub(routes: HashMap<String, Reply>) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let routes = Arc::new(routes);
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else { return };
            let routes = Arc::clone(&routes);
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 2048];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let head = String::from_utf8_lossy(&buf).to_string();
                let path = head.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let reply = routes.get(&path).cloned().unwrap_or(Reply {
                    status: "404 Not Found",
                    headers: Vec::new(),
                    body: b"not found".to_vec(),
                });
                let mut resp = format!(
                    "HTTP/1.1 {}\r\nContent-Length: {}\r\nConnection: close\r\n",
                    reply.status,
                    reply.body.len()
                );
                for (k, v) in &reply.headers {
                    resp.push_str(&format!("{k}: {v}\r\n"));
                }
                resp.push_str("\r\n");
                let _ = socket.write_all(resp.as_bytes()).await;
                let _ = socket.write_all(&reply.body).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    port
}

fn loopback_policy() -> HostPolicy {
    HostPolicy::Custom { hosts: vec!["127.0.0.1".to_owned()], allow_http: true }
}

fn model_ref() -> LocalModelRef {
    LocalModelRef { repo: "owner/name".to_owned(), file: "model.gguf".to_owned() }
}

fn tree_json(file: &str, size: usize, sha: &str) -> Vec<u8> {
    format!(r#"[{{"type":"file","path":"README.md","size":10}},{{"type":"file","path":"{file}","size":{size},"lfs":{{"oid":"{sha}","size":{size}}}}}]"#)
        .into_bytes()
}

fn client() -> reqwest::Client {
    fetch::client("0.0.0-test").unwrap()
}

fn no_progress() -> impl Fn(Progress) + Send + Sync {
    |_| {}
}

/// 1 段のリダイレクトを挟んでモデルを返すスタブ。
async fn model_stub(body: &[u8], tree_sha: &str) -> u16 {
    // ポートを先に知りたいので 2 段で組む: 表は同じポートの /cdn/ を指す相対の Location にする。
    let mut routes = HashMap::new();
    routes.insert("/api/models/owner/name/tree/main".to_owned(), ok(tree_json("model.gguf", body.len(), tree_sha)));
    routes.insert("/owner/name/resolve/main/model.gguf".to_owned(), redirect("/cdn/model.gguf"));
    routes.insert("/cdn/model.gguf".to_owned(), ok(body.to_vec()));
    spawn_stub(routes).await
}

// ---------------------------------------------------------------------------
// 取得

#[tokio::test]
async fn a_model_is_verified_renamed_and_recorded() {
    let body = b"GGUF fake model bytes".repeat(1000);
    let port = model_stub(&body, &sha_hex(&body)).await;
    let dir = temp_dir("dl-ok");
    let paths = LocalLlmPaths::new(&dir);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen2 = Arc::clone(&seen);
    let progress = move |p: Progress| seen2.lock().unwrap().push(p);
    let entry = download_model(
        &paths,
        &client(),
        &format!("http://127.0.0.1:{port}"),
        &loopback_policy(),
        &model_ref(),
        &progress,
        &CancellationToken::new(),
    )
    .await
    .unwrap();

    let file = paths.model_file(&model_ref()).unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), body);
    assert!(!fetch::partial_path(&file).exists(), "partial は残さない");
    assert_eq!(entry.sha256, sha_hex(&body));
    assert_eq!(entry.bytes, body.len() as u64);
    assert_eq!(Catalog::load(&paths).unwrap().models, vec![entry]);
    let last = *seen.lock().unwrap().last().unwrap();
    assert_eq!(last, Progress { done: body.len() as u64, total: Some(body.len() as u64) });
}

#[tokio::test]
async fn a_sha_mismatch_leaves_nothing_behind() {
    let body = b"tampered".to_vec();
    let port = model_stub(&body, &"a".repeat(64)).await;
    let dir = temp_dir("dl-sha");
    let paths = LocalLlmPaths::new(&dir);
    let err = download_model(
        &paths,
        &client(),
        &format!("http://127.0.0.1:{port}"),
        &loopback_policy(),
        &model_ref(),
        &no_progress(),
        &CancellationToken::new(),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, FetchError::ShaMismatch { .. }), "{err:?}");
    let file = paths.model_file(&model_ref()).unwrap();
    assert!(!file.exists());
    assert!(!fetch::partial_path(&file).exists());
    assert!(Catalog::load(&paths).unwrap().models.is_empty());
}

#[tokio::test]
async fn a_redirect_to_a_host_outside_the_table_is_refused() {
    let body = b"x".to_vec();
    let mut routes = HashMap::new();
    routes.insert(
        "/api/models/owner/name/tree/main".to_owned(),
        ok(tree_json("model.gguf", body.len(), &sha_hex(&body))),
    );
    // 許していないホスト（localhost の綴り）へ渡す。
    routes.insert(
        "/owner/name/resolve/main/model.gguf".to_owned(),
        redirect("http://localhost:9/cdn/model.gguf"),
    );
    let port = spawn_stub(routes).await;
    let dir = temp_dir("dl-host");
    let paths = LocalLlmPaths::new(&dir);
    let err = download_model(
        &paths,
        &client(),
        &format!("http://127.0.0.1:{port}"),
        &loopback_policy(),
        &model_ref(),
        &no_progress(),
        &CancellationToken::new(),
    )
    .await
    .unwrap_err();
    assert_eq!(err, FetchError::HostRefused("localhost".to_owned()));
    assert!(!paths.model_file(&model_ref()).unwrap().exists());
}

#[tokio::test]
async fn a_cancelled_download_writes_nothing() {
    let body = b"y".repeat(100);
    let port = model_stub(&body, &sha_hex(&body)).await;
    let dir = temp_dir("dl-cancel");
    let paths = LocalLlmPaths::new(&dir);
    let cancel = CancellationToken::new();
    cancel.cancel();
    let err = download_model(
        &paths,
        &client(),
        &format!("http://127.0.0.1:{port}"),
        &loopback_policy(),
        &model_ref(),
        &no_progress(),
        &cancel,
    )
    .await
    .unwrap_err();
    assert_eq!(err, FetchError::Cancelled);
    let file = paths.model_file(&model_ref()).unwrap();
    assert!(!file.exists() && !fetch::partial_path(&file).exists());
}

#[test]
fn not_enough_space_is_named_before_anything_is_written() {
    let dir = temp_dir("space");
    let err = fetch::ensure_space(&dir, u64::MAX).unwrap_err();
    assert!(matches!(err, FetchError::NoSpace { .. }), "{err:?}");
}

// ---------------------------------------------------------------------------
// 展開

fn make_zip(path: &Path, entries: &[(&str, &[u8])]) {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in entries {
        zip.start_file(*name, opts).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
}

enum T<'a> {
    File(&'a str, &'a [u8], u32),
    Link(&'a str, &'a str),
}

fn make_tar_gz(path: &Path, top: &str, entries: &[T<'_>]) {
    let gz = flate2::write::GzEncoder::new(std::fs::File::create(path).unwrap(), flate2::Compression::fast());
    let mut tar = tar::Builder::new(gz);
    let mut dir = tar::Header::new_gnu();
    dir.set_entry_type(tar::EntryType::Directory);
    dir.set_mode(0o755);
    dir.set_size(0);
    tar.append_data(&mut dir, format!("{top}/"), std::io::empty()).unwrap();
    for entry in entries {
        match entry {
            T::File(name, data, mode) => {
                let mut h = tar::Header::new_gnu();
                h.set_size(data.len() as u64);
                h.set_mode(*mode);
                h.set_entry_type(tar::EntryType::Regular);
                tar.append_data(&mut h, format!("{top}/{name}"), *data).unwrap();
            }
            T::Link(name, target) => {
                let mut h = tar::Header::new_gnu();
                h.set_entry_type(tar::EntryType::Symlink);
                h.set_size(0);
                h.set_mode(0o777);
                tar.append_link(&mut h, format!("{top}/{name}"), target).unwrap();
            }
        }
    }
    tar.into_inner().unwrap().finish().unwrap();
}

#[test]
fn a_flat_zip_is_extracted_and_a_climbing_name_is_refused_without_writing() {
    let dir = temp_dir("zip");
    let good = dir.join("good.zip");
    make_zip(&good, &[("llama-server.exe", b"exe"), ("ggml.dll", b"dll")]);
    let out = dir.join("out");
    archive::extract_zip(&good, &out).unwrap();
    assert_eq!(std::fs::read(out.join("llama-server.exe")).unwrap(), b"exe");

    let bad = dir.join("bad.zip");
    make_zip(&bad, &[("ok.dll", b"ok"), ("../evil.dll", b"evil")]);
    let out2 = dir.join("out2");
    let err = archive::extract_zip(&bad, &out2).unwrap_err();
    assert!(matches!(err, archive::ArchiveError::BadName(_)), "{err:?}");
    assert!(!out2.join("ok.dll").exists(), "1 項目も書かない");
    assert!(!dir.join("evil.dll").exists());
}

#[test]
fn tar_links_must_reach_a_regular_file_in_the_same_level() {
    let dir = temp_dir("tar");
    let good = dir.join("good.tar.gz");
    make_tar_gz(
        &good,
        "llama-b1",
        &[
            T::File("llama-server", b"#!/bin/sh\n", 0o755),
            T::File("libllama.so.1.2.0", b"lib", 0o644),
            T::Link("libllama.so.1", "libllama.so.1.2.0"),
            T::Link("libllama.so", "libllama.so.1"),
        ],
    );
    let out = dir.join("out");
    archive::extract_tar_gz(&good, &out).unwrap();
    assert_eq!(std::fs::read(out.join("libllama.so")).unwrap(), b"lib", "リンクをたどって読める");
    assert!(out.join("llama-server").is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(out.join("llama-server")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        assert!(std::fs::symlink_metadata(out.join("libllama.so.1")).unwrap().file_type().is_symlink());
    }

    for (tag, entries) in [
        ("outside", vec![T::File("a", b"a", 0o644), T::Link("b", "../../etc/passwd")]),
        ("dangling", vec![T::File("a", b"a", 0o644), T::Link("b", "missing.so")]),
        ("loop", vec![T::Link("a", "b"), T::Link("b", "a")]),
    ] {
        let bad = dir.join(format!("{tag}.tar.gz"));
        make_tar_gz(&bad, "llama-b1", &entries);
        let out = dir.join(format!("out-{tag}"));
        let err = archive::extract_tar_gz(&bad, &out).unwrap_err();
        assert!(matches!(err, archive::ArchiveError::BadEntry(_)), "{tag}: {err:?}");
        assert!(!out.exists(), "{tag}: 1 項目も書かない");
    }
}

#[tokio::test]
async fn a_runtime_whose_sha_differs_from_the_constant_is_not_extracted() {
    let dir = temp_dir("rt");
    let zip_path = dir.join("rt.zip");
    make_zip(&zip_path, &[(runtime::server_file_name(), b"exe")]);
    let bytes = std::fs::read(&zip_path).unwrap();
    let mut routes = HashMap::new();
    routes.insert("/rt.zip".to_owned(), ok(bytes.clone()));
    let port = spawn_stub(routes).await;
    let paths = LocalLlmPaths::new(dir.join("shelf"));
    let url = format!("http://127.0.0.1:{port}/rt.zip");

    let wrong = RuntimeAsset {
        version: "b-test-wrong",
        build: "test",
        asset: "rt.zip",
        bytes: bytes.len() as u64,
        sha256: Box::leak("0".repeat(64).into_boxed_str()),
        kind: ArchiveKind::Zip,
    };
    let err = runtime::install(&paths, &wrong, &client(), &loopback_policy(), Some(&url), &no_progress(), &CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(err, RuntimeError::Fetch(FetchError::ShaMismatch { .. })), "{err:?}");
    assert!(!paths.runtime_dir("b-test-wrong").exists(), "展開しない");

    let right = RuntimeAsset {
        version: "b-test",
        build: "test",
        sha256: Box::leak(sha_hex(&bytes).into_boxed_str()),
        ..wrong
    };
    runtime::install(&paths, &right, &client(), &loopback_policy(), Some(&url), &no_progress(), &CancellationToken::new())
        .await
        .unwrap();
    assert!(runtime::installed(&paths, &right));
}

// ---------------------------------------------------------------------------
// サーバー（偽物は Python）

fn python() -> Option<PathBuf> {
    for name in ["python3", "python"] {
        if let Some(path) = fuseforks_core::process::resolve_program(name) {
            // Windows の WindowsApps の python.exe（ストアへの誘導）を避ける。
            if !path.to_string_lossy().contains("WindowsApps") {
                return Some(path);
            }
        }
    }
    None
}

fn fake_servers(dir: &Path, ready_timeout: Duration) -> Option<LocalServers> {
    let Some(python) = python() else {
        eprintln!("python が見つからないのでサーバーのテストを飛ばす");
        return None;
    };
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/fake_llama_server.py");
    Some(LocalServers::new(
        LocalLlmPaths::new(dir),
        ServerOptions {
            program: Some((python, vec!["-I".into(), script.into_os_string()])),
            ready_timeout,
        },
    ))
}

/// 入口だけを取り、使っている印はすぐ落とす（1 回の呼び出しが終わった形）。
async fn open(servers: &LocalServers, model: &LocalModelRef, ctx: u32) -> Result<LocalEndpoint, LocalModelUnavailable> {
    servers.endpoint(model, ctx).await.map(|connection| connection.endpoint)
}

/// 偽物の振る舞いをモデルのファイルの中身で選ぶ。
fn place_model(dir: &Path, mode: &str) -> (LocalModelRef, PathBuf) {
    let model = LocalModelRef { repo: "owner/name".to_owned(), file: format!("{mode}.gguf") };
    let file = LocalLlmPaths::new(dir).model_file(&model).unwrap();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, mode).unwrap();
    (model, file)
}

fn sidecar(file: &Path, ext: &str) -> serde_json::Value {
    let mut name = file.file_name().unwrap().to_os_string();
    name.push(ext);
    serde_json::from_str(&std::fs::read_to_string(file.with_file_name(name)).unwrap()).unwrap()
}

async fn get(url: &str, key: Option<&str>) -> u16 {
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let mut req = client.get(url);
    if let Some(key) = key {
        req = req.bearer_auth(key);
    }
    req.send().await.unwrap().status().as_u16()
}

#[tokio::test]
async fn a_server_starts_with_a_closed_environment_and_a_key_and_restarts_after_a_crash() {
    let dir = temp_dir("srv");
    let Some(servers) = fake_servers(&dir, Duration::from_secs(30)) else { return };
    let (model, file) = place_model(&dir, "ok");

    let first = open(&servers, &model, 4096).await.unwrap();
    assert!(first.base_url.starts_with("http://127.0.0.1:") && first.base_url.ends_with("/v1"));
    assert_eq!(first.api_key.len(), 64);
    let root = first.base_url.trim_end_matches("/v1").to_owned();
    assert_eq!(get(&format!("{root}/health"), None).await, 200, "/health だけ鍵なしで答える");
    assert_eq!(get(&format!("{root}/v1/models"), None).await, 401, "鍵なしは 401");
    assert_eq!(get(&format!("{root}/v1/models"), Some(&first.api_key)).await, 200);

    // 環境は閉じている（鍵と Windows の 4 つだけ。Python が足す名前は除く）。
    let env: Vec<String> = serde_json::from_value(sidecar(&file, ".env.json")).unwrap();
    let allowed = ["LLAMA_API_KEY", "SYSTEMROOT", "WINDIR", "TEMP", "TMP"];
    // `__CF_USER_TEXT_ENCODING` は macOS の CoreFoundation、`__PYVENV_LAUNCHER__` は macOS の Python の起動役が足す。
    let python_added = [
        "__CFBUNDLEIDENTIFIER",
        "__CF_USER_TEXT_ENCODING",
        "__PYVENV_LAUNCHER__",
        "LC_CTYPE",
        "PYTHONIOENCODING",
    ];
    for name in &env {
        let upper = name.to_ascii_uppercase();
        assert!(
            allowed.contains(&upper.as_str()) || python_added.contains(&upper.as_str()),
            "渡していない環境変数: {name}"
        );
    }
    assert!(env.iter().any(|n| n == "LLAMA_API_KEY"));
    let args: Vec<String> = serde_json::from_value(sidecar(&file, ".args.json")).unwrap();
    assert!(args.contains(&"--offline".to_owned()) && args.contains(&"--cors-origins".to_owned()));
    assert!(!args.iter().any(|a| a.contains(&first.api_key)), "鍵はコマンド行に出さない");

    // 2 回目は同じ入口（起こし直さない）。
    assert_eq!(open(&servers, &model, 4096).await.unwrap(), first);

    // プロセスが外で落ちる → 次の呼び出しで 1 回だけ起こし直す（ポートと鍵が変わる）。
    let _ = get_status_or_refused_with_key(&format!("{root}/quit"), &first.api_key).await;
    for _ in 0..50 {
        if get_status_or_refused(&format!("{root}/health")).await.is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(get_status_or_refused(&format!("{root}/health")).await, None, "落ちた");
    // 接続を断り始めてから、プロセスとして終わったと読めるまでに短い間がある（Linux の CI でここを踏んだ）。
    for _ in 0..50 {
        if servers.running().await.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(servers.running().await.is_empty(), "終わったと読める");
    let second = open(&servers, &model, 4096).await.unwrap();
    assert_ne!(second.api_key, first.api_key, "起こし直した");
    let root2 = second.base_url.trim_end_matches("/v1").to_owned();
    assert_eq!(get(&format!("{root2}/v1/models"), Some(&second.api_key)).await, 200);

    // 止める → 答えない。
    servers.stop(&model).await;
    assert_eq!(get_status_or_refused(&format!("{root2}/health")).await, None, "止めたら答えない");

    servers.stop_all().await;
    assert!(servers.running().await.is_empty());
}

async fn get_status_or_refused_with_key(url: &str, key: &str) -> Option<u16> {
    let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
    client.get(url).bearer_auth(key).send().await.ok().map(|r| r.status().as_u16())
}

async fn get_status_or_refused(url: &str) -> Option<u16> {
    let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
    client.get(url).send().await.ok().map(|r| r.status().as_u16())
}

#[tokio::test]
async fn a_bind_failure_is_retried_on_another_port() {
    let dir = temp_dir("srv-bind");
    let Some(servers) = fake_servers(&dir, Duration::from_secs(30)) else { return };
    let (model, _) = place_model(&dir, "bind-once");
    let endpoint = open(&servers, &model, 4096).await.unwrap();
    assert!(endpoint.base_url.starts_with("http://127.0.0.1:"));
    servers.stop_all().await;
}

/// 同じポートをほかのプログラムに取られ、その相手が `/health` に 200 を返しても、自分のサーバーと取り違えない
/// （`failures.md` #166）。取り違えると、依頼文がその相手へ渡る。
#[tokio::test]
async fn a_stranger_on_the_same_port_is_not_mistaken_for_our_server() {
    for mode in ["port-taken", "port-taken-open"] {
        let dir = temp_dir("srv-taken");
        let Some(servers) = fake_servers(&dir, Duration::from_secs(30)) else { return };
        let (model, file) = place_model(&dir, mode);

        let endpoint = open(&servers, &model, 4096).await.unwrap();
        let mut starts = file.file_name().unwrap().to_os_string();
        starts.push(".starts");
        let starts = std::fs::read_to_string(file.with_file_name(starts)).unwrap();
        assert_eq!(starts.lines().count(), 2, "{mode}: 相手を断って、別のポートで起こし直す");
        let root = endpoint.base_url.trim_end_matches("/v1").to_owned();
        assert_eq!(get(&format!("{root}/v1/models"), Some(&endpoint.api_key)).await, 200, "{mode}: 自分の鍵が通る");
        assert_eq!(get(&format!("{root}/v1/models"), None).await, 401, "{mode}: 鍵なしは断る");
        servers.stop_all().await;
    }
}

/// アプリの終了は、起こしている途中のサーバーを待たない（本番の待ちの上限は 120 秒）。終了の後は起こさない。
#[tokio::test]
async fn quitting_does_not_wait_for_a_server_that_is_still_starting() {
    let dir = temp_dir("srv-quit");
    let Some(servers) = fake_servers(&dir, Duration::from_secs(20)) else { return };
    let servers = Arc::new(servers);
    let (model, file) = place_model(&dir, "never-ready");
    let starting = tokio::spawn({
        let (servers, model) = (Arc::clone(&servers), model.clone());
        async move { open(&servers, &model, 4096).await.map(|_| ()) }
    });
    let mut log = file.file_name().unwrap().to_os_string();
    log.push(".starts");
    let log = file.with_file_name(log);
    for _ in 0..100 {
        if log.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(log.exists(), "起こし始めた");

    let asked = std::time::Instant::now();
    servers.stop_all().await;
    assert!(asked.elapsed() < Duration::from_secs(5), "{:?} 待った", asked.elapsed());
    let err = starting.await.unwrap().unwrap_err();
    assert_eq!(err.reason, LocalModelReason::NotRunning, "起動の失敗ではない");
    let err = open(&servers, &model, 4096).await.map(|_| ()).unwrap_err();
    assert_eq!(err.reason, LocalModelReason::NotRunning);
    assert_eq!(cpu_starts(&file).len(), 1, "終了の後は起こさない");
}

/// 同じモデルを違うコンテキスト長で 2 体が使っても、答えている途中のサーバーは止めない（契約 27）。
#[tokio::test]
async fn a_server_that_is_answering_is_not_replaced_until_it_is_done() {
    let dir = temp_dir("srv-lease");
    let Some(servers) = fake_servers(&dir, Duration::from_secs(30)) else { return };
    let servers = Arc::new(servers);
    let (model, file) = place_model(&dir, "ok");
    let (other, _) = place_model(&dir, "no-gpu");
    let answering = servers.endpoint(&model, 4096).await.unwrap();
    let root = answering.endpoint.base_url.trim_end_matches("/v1").to_owned();

    let wants = |ctx: u32| {
        let (servers, model) = (Arc::clone(&servers), model.clone());
        tokio::spawn(async move { open(&servers, &model, ctx).await })
    };
    let longer = wants(8192);
    tokio::time::sleep(Duration::from_millis(300)).await;
    // 待っている呼び出しの後から来た、今の設定のままの呼び出し（追い越さず、固まりもしない）。
    let same = wants(4096);
    // 待つ間、ほかのモデルは動かせる。
    tokio::time::timeout(Duration::from_secs(20), open(&servers, &other, 4096)).await.expect("塞がない").unwrap();
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(!longer.is_finished() && !same.is_finished(), "答え終わるのを待つ");
    assert_eq!(get_status_or_refused(&format!("{root}/health")).await, Some(200), "答えている途中のサーバーは生きている");
    assert_eq!(cpu_starts(&file).len(), 1);

    drop(answering);
    let wait = Duration::from_secs(30);
    let longer = tokio::time::timeout(wait, longer).await.expect("空いたら起こし直す").unwrap().unwrap();
    assert_ne!(longer.base_url.trim_end_matches("/v1"), root);
    tokio::time::timeout(wait, same).await.expect("その後で通る").unwrap().unwrap();
    assert_eq!(cpu_starts(&file).len(), 3, "4096 → 8192 → 4096");
    servers.stop_all().await;
}

/// 使う個体が居なくなっても、答えている途中（接続テスト・下書きの補助）は止めない。終わったら止める。
/// アプリの終了だけは待たない。
#[tokio::test]
async fn an_unused_server_is_stopped_after_its_answer_but_quitting_does_not_wait() {
    let dir = temp_dir("srv-retain");
    let Some(servers) = fake_servers(&dir, Duration::from_secs(30)) else { return };
    let (model, _) = place_model(&dir, "ok");
    let (idle, _) = place_model(&dir, "no-gpu");
    let answering = servers.endpoint(&model, 4096).await.unwrap();
    open(&servers, &idle, 4096).await.unwrap();

    let nobody = std::collections::HashSet::new();
    assert!(!servers.retain(&nobody).await, "残したことを返す");
    assert_eq!(servers.running().await, std::slice::from_ref(&model), "空いているほうだけ止める");
    drop(answering);
    assert!(servers.retain(&nobody).await);
    assert!(servers.running().await.is_empty());

    let answering = servers.endpoint(&model, 4096).await.unwrap();
    let root = answering.endpoint.base_url.trim_end_matches("/v1").to_owned();
    tokio::time::timeout(Duration::from_secs(5), servers.stop_all()).await.expect("終了は待たない");
    assert_eq!(get_status_or_refused(&format!("{root}/health")).await, None, "止めた");
}

#[tokio::test]
async fn missing_pieces_are_named() {
    let dir = temp_dir("srv-missing");
    let Some(servers) = fake_servers(&dir, Duration::from_secs(5)) else { return };

    let (lib, _) = place_model(&dir, "libgomp");
    let err = open(&servers, &lib, 4096).await.unwrap_err();
    assert_eq!(err.reason, LocalModelReason::MissingLibrary);
    assert_eq!(err.detail, "libgomp.so.1");

    let absent = LocalModelRef { repo: "owner/name".to_owned(), file: "absent.gguf".to_owned() };
    assert_eq!(open(&servers, &absent, 4096).await.unwrap_err().reason, LocalModelReason::MissingModel);

    let (slow, _) = place_model(&dir, "never-ready");
    let err = open(&servers, &slow, 4096).await.unwrap_err();
    assert_eq!(err.reason, LocalModelReason::StartFailed);
    assert!(servers.running().await.is_empty(), "待ちの上限で止めたサーバーは残さない");

    // 推論サーバーを取っていない棚（本番の起こし方）では missing_runtime。
    let shelf = LocalServers::new(LocalLlmPaths::new(temp_dir("srv-rt")), ServerOptions::default());
    let err = open(&shelf, &model_ref(), 4096).await.unwrap_err();
    assert!(
        matches!(err.reason, LocalModelReason::MissingRuntime),
        "{err:?}"
    );
}

// ---------------------------------------------------------------------------
// GPU（Spec 87）

/// 起動のたびに `--device none` が付いていたか（起こした順）。
fn cpu_starts(file: &Path) -> Vec<bool> {
    let mut name = file.file_name().unwrap().to_os_string();
    name.push(".starts");
    std::fs::read_to_string(file.with_file_name(name))
        .unwrap()
        .lines()
        .map(|line| {
            let args: Vec<String> = serde_json::from_str(line).unwrap();
            args.windows(2).any(|w| w == ["--device", "none"])
        })
        .collect()
}

#[tokio::test]
async fn a_gpu_crash_falls_back_to_cpu_once_and_only_for_that_model() {
    let dir = temp_dir("srv-gpu");
    let Some(servers) = fake_servers(&dir, Duration::from_secs(30)) else { return };
    let (bad, bad_file) = place_model(&dir, "gpu-crash");
    let (good, good_file) = place_model(&dir, "partial");
    let fell_back = Placement::Cpu { fell_back: true };

    open(&servers, &good, 4096).await.unwrap();
    open(&servers, &bad, 4096).await.expect("CPU で起こし直して動く");
    assert_eq!(cpu_starts(&bad_file), [false, true], "GPU で 1 回、CPU で 1 回");
    let now = servers.running_now();
    assert_eq!(now[&bad], fell_back);
    assert_eq!(now[&good], Placement::Gpu { layers: 28, total: 37 }, "載りきらない形は数が読める");

    // 起こし直しても GPU は試さない（呼び出しのたびに落ちて待たせない）。印も消えない。
    open(&servers, &bad, 8192).await.unwrap();
    assert_eq!(cpu_starts(&bad_file), [false, true, true]);
    assert_eq!(servers.running_now()[&bad], fell_back);
    // もう 1 つのモデルは GPU のまま（端末全体を CPU へ移さない）。
    open(&servers, &good, 4096).await.unwrap();
    assert_eq!(cpu_starts(&good_file), [false], "起こし直していない");

    // 設定を触ると、もう一度 GPU を試す。
    servers.set_use_gpu(true).unwrap();
    open(&servers, &bad, 8192).await.unwrap();
    assert_eq!(cpu_starts(&bad_file), [false, true, true, false, true]);
    servers.stop_all().await;
}

#[tokio::test]
async fn a_model_that_fails_everywhere_is_not_blamed_on_the_gpu() {
    let dir = temp_dir("srv-broken");
    let Some(servers) = fake_servers(&dir, Duration::from_secs(30)) else { return };
    let (model, file) = place_model(&dir, "broken");
    let err = open(&servers, &model, 4096).await.unwrap_err();
    assert_eq!(err.reason, LocalModelReason::StartFailed);
    assert!(servers.running_now().is_empty());
    // CPU でも落ちた = GPU のせいとは言えない。次の呼び出しはまた GPU から試す。
    open(&servers, &model, 4096).await.unwrap_err();
    assert_eq!(cpu_starts(&file), [false, true, false, true]);
}

#[tokio::test]
async fn the_gpu_switch_is_kept_on_this_device_and_restarts_on_the_next_call() {
    let dir = temp_dir("srv-switch");
    let Some(servers) = fake_servers(&dir, Duration::from_secs(30)) else { return };
    let (model, file) = place_model(&dir, "no-gpu");
    assert!(servers.use_gpu(), "既定は使う");

    let first = open(&servers, &model, 4096).await.unwrap();
    assert_eq!(
        servers.running_now()[&model],
        Placement::Cpu { fell_back: false },
        "GPU が無い端末でも層の行は出る — CPU と読む"
    );
    servers.set_use_gpu(false).unwrap();
    assert_eq!(servers.running().await, std::slice::from_ref(&model), "答えている途中かもしれないので、その場では止めない");
    let second = open(&servers, &model, 4096).await.unwrap();
    assert_ne!(first.api_key, second.api_key, "次の呼び出しで起こし直す");
    assert_eq!(cpu_starts(&file), [false, true]);
    assert_eq!(open(&servers, &model, 4096).await.unwrap(), second, "以後は同じ入口");
    assert_eq!(servers.running_now()[&model], Placement::Cpu { fell_back: false }, "切ったのは利用者 — 落ちた印は出さない");
    servers.stop_all().await;

    let paths = LocalLlmPaths::new(&dir);
    assert!(!LocalServers::new(paths.clone(), ServerOptions::default()).use_gpu(), "アプリを開き直しても残る");
    // 読めない設定は既定で動き、書き戻さない。
    std::fs::write(paths.settings(), b"{broken").unwrap();
    let broken = LocalServers::new(paths.clone(), ServerOptions::default());
    assert!(broken.use_gpu() && broken.settings_error().is_some());
    broken.set_use_gpu(false).unwrap_err();
    assert_eq!(std::fs::read(paths.settings()).unwrap(), b"{broken");
}

#[tokio::test]
async fn old_runtimes_are_swept_only_when_nothing_is_running() {
    let dir = temp_dir("rt-sweep");
    let Some(servers) = fake_servers(&dir, Duration::from_secs(30)) else { return };
    let paths = LocalLlmPaths::new(&dir);
    let asset = RuntimeAsset {
        version: "b2",
        build: "vulkan",
        asset: "x.zip",
        bytes: 1,
        sha256: "",
        kind: ArchiveKind::Zip,
    };
    let make = |name: &str| {
        std::fs::create_dir_all(paths.runtime_dir(name)).unwrap();
        std::fs::write(paths.runtime_dir(name).join(runtime::server_file_name()), b"x").unwrap();
    };
    let left = || {
        let mut names: Vec<String> = std::fs::read_dir(paths.runtime_dir(""))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };
    for name in ["b1", "b2", "b1-vulkan", "backup", "notes"] {
        make(name);
    }
    servers.sweep_runtimes(&asset).await;
    assert_eq!(left().len(), 5, "新しい版が展開できていないうちは消さない");
    assert!(!runtime::installed(&paths, &asset), "種類の無い同じ版は展開済みと読まない");

    make("b2-vulkan");
    let (model, _) = place_model(&dir, "ok");
    open(&servers, &model, 4096).await.unwrap();
    servers.sweep_runtimes(&asset).await;
    assert_eq!(left().len(), 6, "動いている間は消さない");
    servers.stop_all().await;
    servers.sweep_runtimes(&asset).await;
    assert_eq!(left(), ["b2-vulkan", "backup", "notes"], "自分が作る形の名前だけ");
}

// ---------------------------------------------------------------------------
// 画面から使う口（P2 — `local_llm::manage`）

/// 配布物とモデルの両方を返すスタブを指す取得元。`hang` のときはモデルの本文を返さない（接続を握ったまま）。
async fn source_stub(dir: &Path, body: &[u8], hang: bool) -> DownloadSource {
    let zip_path = dir.join("stub-rt.zip");
    make_zip(&zip_path, &[(runtime::server_file_name(), b"exe")]);
    let zip = std::fs::read(&zip_path).unwrap();
    let mut routes = HashMap::new();
    routes.insert("/rt.zip".to_owned(), ok(zip.clone()));
    routes.insert(
        "/api/models/owner/name/tree/main".to_owned(),
        ok(tree_json("model.gguf", body.len(), &sha_hex(body))),
    );
    if hang {
        // 受けたまま何も返さないポートへ渡す。
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((socket, _)) = listener.accept().await {
                held.push(socket);
            }
        });
        routes.insert(
            "/owner/name/resolve/main/model.gguf".to_owned(),
            redirect(&format!("http://127.0.0.1:{port}/slow")),
        );
    } else {
        routes.insert("/owner/name/resolve/main/model.gguf".to_owned(), ok(body.to_vec()));
    }
    let port = spawn_stub(routes).await;
    DownloadSource {
        hf_base: format!("http://127.0.0.1:{port}"),
        hf_policy: loopback_policy(),
        runtime: Some(RuntimeAsset {
            version: "b-stub",
            build: "test",
            asset: "rt.zip",
            bytes: zip.len() as u64,
            sha256: Box::leak(sha_hex(&zip).into_boxed_str()),
            kind: ArchiveKind::Zip,
        }),
        runtime_policy: loopback_policy(),
        runtime_url: Some(format!("http://127.0.0.1:{port}/rt.zip")),
    }
}

fn local_models(dir: &Path, source: DownloadSource) -> LocalModels {
    let servers = LocalServers::new(LocalLlmPaths::new(dir), ServerOptions::default());
    LocalModels::new(Arc::new(servers), source, "0.0.0-test")
}

/// 条件を満たす姿になるまで待つ（10 秒）。
async fn wait_for(models: &LocalModels, what: &str, pred: impl Fn(&LocalDownload) -> bool) -> LocalDownload {
    let mut rx = models.watch();
    let found = tokio::time::timeout(
        Duration::from_secs(10),
        rx.wait_for(|d| d.as_ref().is_some_and(&pred)),
    )
    .await
    .unwrap_or_else(|_| panic!("{what} にならない"));
    found.unwrap().clone().unwrap()
}

async fn village(dir: &Path) -> Arc<fuseforks_core::Orchestrator> {
    use fuseforks_core::{AgentId, AgentSpec, ConfigStore, FixedBackendFactory, InMemorySecretStore, ModelTemplate, OrchestratorConfig};
    let orchestrator = fuseforks_core::Orchestrator::bootstrap(
        ConfigStore::new(dir.join("workspace")),
        Arc::new(FixedBackendFactory::echo("[echo]")),
        Arc::new(InMemorySecretStore::new()),
        OrchestratorConfig { run_schedules: false, ..OrchestratorConfig::default() },
    )
    .await
    .unwrap();
    let mut template = ModelTemplate::new("local", "ローカル", "model");
    template.local_model = Some(model_ref());
    orchestrator.upsert_template(template).await.unwrap();
    orchestrator
        .create_agent(AgentSpec::new(AgentId::new("agent_1"), "ザリ", "local"))
        .await
        .unwrap();
    Arc::new(orchestrator)
}

#[tokio::test]
async fn the_first_model_brings_the_runtime_with_it() {
    let dir = temp_dir("mg-ok");
    let body = b"GGUF bytes".repeat(500);
    let models = local_models(&dir, source_stub(&dir, &body, false).await);
    let village = village(&dir).await;

    let before = models.view(&village).await;
    assert!(!before.runtime.unwrap().installed);
    assert!(before.models.is_empty() && before.download.is_none(), "見るだけでは何も取らない");

    assert_eq!(models.start(Some(model_ref())), StartOutcome::Started);
    let end = wait_for(&models, "完了", |d| d.state != DownloadState::Running).await;
    assert_eq!((end.state, end.step), (DownloadState::Done, DownloadStep::Model), "{:?}", end.failure);

    let after = models.view(&village).await;
    assert!(after.runtime.unwrap().installed, "推論サーバーも取った");
    assert_eq!(after.models.len(), 1);
    let model = &after.models[0];
    assert_eq!((model.present, model.running, model.in_use), (true, false, false));
    assert_eq!(model.sha256, sha_hex(&body));

    models.dismiss();
    assert!(models.view(&village).await.download.is_none(), "結末は片付けられる");
}

#[tokio::test]
async fn only_one_download_runs_and_cancelling_leaves_no_partial() {
    let dir = temp_dir("mg-cancel");
    let models = local_models(&dir, source_stub(&dir, b"never sent", true).await);
    assert_eq!(models.start(Some(model_ref())), StartOutcome::Started);
    assert_eq!(models.start(None), StartOutcome::Busy, "続けて押した 2 回目は始めない");
    wait_for(&models, "モデルの段", |d| d.step == DownloadStep::Model).await;
    models.dismiss();
    assert!(models.watch().borrow().is_some(), "取っている最中は片付けない");

    models.cancel();
    let end = wait_for(&models, "取り消し", |d| d.state == DownloadState::Failed).await;
    assert_eq!(end.failure.unwrap().reason, FailureReason::Cancelled);
    let file = LocalLlmPaths::new(&dir).model_file(&model_ref()).unwrap();
    assert!(!file.exists() && !fetch::partial_path(&file).exists());
    // 終わっていれば、また始められる。
    assert_eq!(models.start(Some(model_ref())), StartOutcome::Started);
    // アプリの終了は取り消して待つ。
    models.shutdown().await;
    assert_eq!(models.watch().borrow().as_ref().unwrap().state, DownloadState::Failed);
}

#[tokio::test]
async fn a_download_that_cannot_start_says_why() {
    let dir = temp_dir("mg-names");
    let mut source = source_stub(&dir, b"x", false).await;
    let models = local_models(&dir, source.clone());
    let split = LocalModelRef { repo: "owner/name".into(), file: "m-00001-of-00002.gguf".into() };
    assert_eq!(models.start(Some(split)), StartOutcome::BadName);
    let climbing = LocalModelRef { repo: "../x".into(), file: "m.gguf".into() };
    assert_eq!(models.start(Some(climbing)), StartOutcome::BadName);
    let absent = LocalModelRef { repo: "owner/name".into(), file: "other.gguf".into() };
    assert_eq!(models.start(Some(absent)), StartOutcome::Started);
    let end = wait_for(&models, "失敗", |d| d.state == DownloadState::Failed).await;
    assert_eq!(end.failure.unwrap().reason, FailureReason::FileNotFound);

    source.runtime = None;
    assert_eq!(local_models(&dir, source).start(None), StartOutcome::Unsupported);
}

/// 前回の書きかけは次の取得で消える。ほかのファイルには触らない。
#[tokio::test]
async fn leftover_partials_are_swept_when_a_download_starts() {
    let dir = temp_dir("mg-sweep");
    let paths = LocalLlmPaths::new(&dir);
    let other = LocalModelRef { repo: "a/b".into(), file: "old.gguf".into() };
    let kept = paths.model_file(&other).unwrap();
    let stale = fetch::partial_path(&kept);
    std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
    std::fs::write(&stale, b"half").unwrap();
    std::fs::write(&kept, b"whole").unwrap();
    let models = local_models(&dir, source_stub(&dir, b"x", false).await);
    models.start(None);
    wait_for(&models, "完了", |d| d.state == DownloadState::Done).await;
    assert!(!stale.exists());
    assert!(kept.exists());
}

/// 取得の間に消したモデルが、取得の完了で一覧へ戻らない。
#[tokio::test]
async fn a_model_removed_during_a_download_stays_removed() {
    let dir = temp_dir("mg-race");
    let paths = LocalLlmPaths::new(&dir);
    let other = LocalModelRef { repo: "a/b".into(), file: "old.gguf".into() };
    let mut catalog = Catalog::default();
    catalog.upsert(fuseforks_host::local_llm::CatalogEntry {
        repo: other.repo.clone(),
        file: other.file.clone(),
        sha256: "aa".into(),
        bytes: 1,
        fetched_at_ms: 1,
    });
    catalog.save(&paths).unwrap();

    let body = b"GGUF".to_vec();
    let port = model_stub(&body, &sha_hex(&body)).await;
    let during = {
        let (paths, other) = (paths.clone(), other.clone());
        move |_: Progress| {
            let mut catalog = Catalog::load(&paths).unwrap();
            catalog.remove(&other);
            catalog.save(&paths).unwrap();
        }
    };
    download_model(
        &paths,
        &client(),
        &format!("http://127.0.0.1:{port}"),
        &loopback_policy(),
        &model_ref(),
        &during,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    let left: Vec<_> = Catalog::load(&paths).unwrap().models.iter().map(|m| m.file.clone()).collect();
    assert_eq!(left, vec!["model.gguf".to_owned()]);
}

#[tokio::test]
async fn a_model_in_use_by_a_running_agent_is_not_trashed() {
    let dir = temp_dir("mg-inuse");
    let models = local_models(&dir, source_stub(&dir, b"x", false).await);
    let village = village(&dir).await;
    let agent = fuseforks_core::AgentId::new("agent_1");
    let file = LocalLlmPaths::new(&dir).model_file(&model_ref()).unwrap();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, b"x").unwrap();

    village.start_agent(&agent).await.unwrap();
    assert_eq!(models.trash(&village, &model_ref()).await, TrashOutcome::InUse);
    assert!(file.exists());
}
