//! 取得（Spec 86 D3・D4・契約 5〜7）。
//!
//! - **リダイレクトは各段でホストを検査する**（`redirect::Policy::none()` + ここのループ。Spec 78 と同じ形）。
//!   Hugging Face の `resolve` は CDN（`*.hf.co`）へ、GitHub の配布物は `release-assets.githubusercontent.com` へ
//!   渡る（P0 実測）。許すのはその表だけで、外れたら `host_refused` で止める
//! - **`<dest>.partial` へ書き、終わったら sha256、一致したら rename**。不一致・取り消し・失敗では partial を消す
//! - 取る前に空き容量を確かめる（足りなければ始めない）。途中からの再開は持たない
//! - 進捗は 1 MiB ごと、取り消しは塊ごとに見る

use std::path::Path;

use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

/// リダイレクトの段数の上限。
pub const MAX_REDIRECTS: usize = 5;

/// 進捗を知らせる間隔（バイト）。
const PROGRESS_EVERY: u64 = 1024 * 1024;

/// どのホストへの取得を許すか（契約 6）。
#[derive(Debug, Clone)]
pub enum HostPolicy {
    /// モデル = `huggingface.co` と `*.hf.co`。https だけ。
    HuggingFace,
    /// 推論サーバーの配布物 = `github.com` と `release-assets.githubusercontent.com`。https だけ。
    LlamaCppRelease,
    /// 結合テストのループバックのスタブ用。**本番の組み立てはこの値を作らない。**
    Custom {
        /// 許すホスト名（完全一致）。
        hosts: Vec<String>,
        /// http を許すか。
        allow_http: bool,
    },
}

impl HostPolicy {
    /// その URL へ行ってよいか。
    pub fn allows(&self, url: &reqwest::Url) -> bool {
        let Some(host) = url.host_str() else { return false };
        let host = host.to_ascii_lowercase();
        match self {
            Self::HuggingFace => {
                url.scheme() == "https" && (host == "huggingface.co" || host.ends_with(".hf.co"))
            }
            Self::LlamaCppRelease => {
                url.scheme() == "https"
                    && (host == "github.com" || host == "release-assets.githubusercontent.com")
            }
            Self::Custom { hosts, allow_http } => {
                (url.scheme() == "https" || (*allow_http && url.scheme() == "http"))
                    && hosts.iter().any(|h| h.eq_ignore_ascii_case(&host))
            }
        }
    }
}

/// 進捗。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// 書いたバイト数。
    pub done: u64,
    /// 全体（分かれば）。
    pub total: Option<u64>,
}

/// 取得の失敗（計器の `outcome=` と 1 対 1）。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FetchError {
    /// 許していないホストか、https でない（最初の URL かリダイレクト先）。ホスト名だけを持つ。
    #[error("許していないホストへの取得を止めました: {0}")]
    HostRefused(String),
    /// リダイレクトが上限を超えた。
    #[error("リダイレクトが {MAX_REDIRECTS} 段を超えました")]
    TooManyRedirects,
    /// 2xx でない応答。
    #[error("HTTP {0}")]
    Http(u16),
    /// 空き容量が足りない。
    #[error("空き容量が足りません（要 {need} バイト・空き {available} バイト）")]
    NoSpace {
        /// 要るバイト数。
        need: u64,
        /// 空き。
        available: u64,
    },
    /// sha256 が期待と違う。
    #[error("sha256 が一致しません（期待 {expected}・実際 {actual}）")]
    ShaMismatch {
        /// 期待値。
        expected: String,
        /// 実際。
        actual: String,
    },
    /// 大きさが期待と違う。
    #[error("大きさが一致しません（期待 {expected}・実際 {actual}）")]
    SizeMismatch {
        /// 期待値。
        expected: u64,
        /// 実際。
        actual: u64,
    },
    /// 取り消した。
    #[error("取り消しました")]
    Cancelled,
    /// 応答の形が期待と違う（tree API の応答に sha256 が無い など）。
    #[error("応答の形が期待と違います: {0}")]
    Unexpected(String),
    /// repo にそのファイルが無い。
    #[error("repo にそのファイルがありません")]
    FileNotFound,
    /// 接続の失敗（DNS・TLS・切断）。
    #[error("接続に失敗しました: {0}")]
    Network(String),
    /// 書き込みの失敗。
    #[error("ファイルの書き込みに失敗しました: {0}")]
    Io(String),
}

impl FetchError {
    /// 計器の `outcome=` に書く綴り。
    pub fn outcome(&self) -> String {
        match self {
            Self::HostRefused(_) => "host_refused".to_owned(),
            Self::TooManyRedirects => "too_many_redirects".to_owned(),
            Self::Http(code) => format!("http_{code}"),
            Self::NoSpace { .. } => "no_space".to_owned(),
            Self::ShaMismatch { .. } => "sha_mismatch".to_owned(),
            Self::SizeMismatch { .. } => "size_mismatch".to_owned(),
            Self::Cancelled => "cancelled".to_owned(),
            Self::Unexpected(_) => "unexpected".to_owned(),
            Self::FileNotFound => "file_not_found".to_owned(),
            Self::Network(_) => "network".to_owned(),
            Self::Io(_) => "io".to_owned(),
        }
    }
}

/// 取得に使う HTTP クライアント（リダイレクトは自前で追う）。User-Agent は版つきで名乗る（Spec 78 と同じ）。
///
/// # Errors
/// クライアントを組めない場合。
pub fn client(app_version: &str) -> Result<reqwest::Client, FetchError> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(format!("Fuseforks/{app_version}"))
        .connect_timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|err| FetchError::Network(err.to_string()))
}

/// GET してリダイレクトを 1 段ずつ追う。各段でホストを検査する（契約 6）。
///
/// # Errors
/// 許していないホスト・段数の超過・接続の失敗・2xx でない最終応答。
pub async fn get_following(
    client: &reqwest::Client,
    url: &str,
    policy: &HostPolicy,
) -> Result<reqwest::Response, FetchError> {
    let mut current = reqwest::Url::parse(url).map_err(|err| FetchError::Unexpected(err.to_string()))?;
    for _ in 0..=MAX_REDIRECTS {
        if !policy.allows(&current) {
            return Err(FetchError::HostRefused(current.host_str().unwrap_or("").to_owned()));
        }
        let resp = client
            .get(current.clone())
            .send()
            .await
            .map_err(|err| FetchError::Network(flatten(&err)))?;
        let status = resp.status();
        if status.is_redirection() {
            let Some(location) = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
            else {
                return Err(FetchError::Http(status.as_u16()));
            };
            current = current
                .join(location)
                .map_err(|err| FetchError::Unexpected(err.to_string()))?;
            continue;
        }
        if !status.is_success() {
            return Err(FetchError::Http(status.as_u16()));
        }
        return Ok(resp);
    }
    Err(FetchError::TooManyRedirects)
}

/// source 連鎖を 1 行に畳む（URL のクエリは reqwest の文面に載らない）。
fn flatten(err: &reqwest::Error) -> String {
    let mut out = err.to_string();
    let mut cause = std::error::Error::source(err);
    while let Some(inner) = cause {
        out.push_str(": ");
        out.push_str(&inner.to_string());
        cause = inner.source();
    }
    out
}

/// 空き容量を確かめる（`dir` のある区画）。`dir` は作っておく。
///
/// # Errors
/// 足りない場合 [`FetchError::NoSpace`]、測れない場合 [`FetchError::Io`]。
pub fn ensure_space(dir: &Path, need: u64) -> Result<(), FetchError> {
    std::fs::create_dir_all(dir).map_err(|err| FetchError::Io(err.to_string()))?;
    let available = fs4::available_space(dir).map_err(|err| FetchError::Io(err.to_string()))?;
    if available < need {
        return Err(FetchError::NoSpace { need, available });
    }
    Ok(())
}

/// `url` を `dest` へ取る。`<dest>.partial` へ書いて sha256 と大きさを確かめ、一致したら rename する（契約 5）。
///
/// `expected_size` が分かれば先に空き容量を確かめる。
///
/// # Errors
/// [`FetchError`] のどれか。失敗したら partial は残さない。
#[allow(clippy::too_many_arguments)]
pub async fn download_verified(
    client: &reqwest::Client,
    url: &str,
    policy: &HostPolicy,
    dest: &Path,
    expected_sha256: &str,
    expected_size: Option<u64>,
    progress: &(dyn Fn(Progress) + Send + Sync),
    cancel: &CancellationToken,
) -> Result<(), FetchError> {
    let dir = dest
        .parent()
        .ok_or_else(|| FetchError::Io("保存先のフォルダがありません".to_owned()))?;
    if let Some(need) = expected_size {
        ensure_space(dir, need)?;
    } else {
        std::fs::create_dir_all(dir).map_err(|err| FetchError::Io(err.to_string()))?;
    }
    let partial = partial_path(dest);
    let result = download_inner(client, url, policy, &partial, expected_size, progress, cancel).await;
    let outcome = match result {
        Ok(actual) if !actual.eq_ignore_ascii_case(expected_sha256) => Err(FetchError::ShaMismatch {
            expected: expected_sha256.to_ascii_lowercase(),
            actual,
        }),
        Ok(_) => tokio::fs::rename(&partial, dest)
            .await
            .map_err(|err| FetchError::Io(err.to_string())),
        Err(err) => Err(err),
    };
    if outcome.is_err() {
        let _ = tokio::fs::remove_file(&partial).await;
    }
    outcome
}

/// `<dest>.partial`。
pub fn partial_path(dest: &Path) -> std::path::PathBuf {
    let mut name = dest.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".partial");
    dest.with_file_name(name)
}

/// 取り終えたら sha256（小文字の 16 進）を返す。
async fn download_inner(
    client: &reqwest::Client,
    url: &str,
    policy: &HostPolicy,
    partial: &Path,
    expected_size: Option<u64>,
    progress: &(dyn Fn(Progress) + Send + Sync),
    cancel: &CancellationToken,
) -> Result<String, FetchError> {
    if cancel.is_cancelled() {
        return Err(FetchError::Cancelled);
    }
    let mut resp = tokio::select! {
        r = get_following(client, url, policy) => r?,
        _ = cancel.cancelled() => return Err(FetchError::Cancelled),
    };
    let total = expected_size.or(resp.content_length());
    let mut file = tokio::fs::File::create(partial)
        .await
        .map_err(|err| FetchError::Io(err.to_string()))?;
    let mut hasher = Sha256::new();
    let mut done = 0u64;
    let mut next_report = 0u64;
    progress(Progress { done, total });
    loop {
        let chunk = tokio::select! {
            c = resp.chunk() => c.map_err(|err| FetchError::Network(flatten(&err)))?,
            _ = cancel.cancelled() => return Err(FetchError::Cancelled),
        };
        let Some(chunk) = chunk else { break };
        hasher.update(&chunk);
        file.write_all(&chunk)
            .await
            .map_err(|err| FetchError::Io(err.to_string()))?;
        done += chunk.len() as u64;
        if let Some(limit) = expected_size
            && done > limit {
                return Err(FetchError::SizeMismatch { expected: limit, actual: done });
            }
        if done >= next_report {
            progress(Progress { done, total });
            next_report = done + PROGRESS_EVERY;
        }
    }
    file.flush().await.map_err(|err| FetchError::Io(err.to_string()))?;
    file.sync_all().await.map_err(|err| FetchError::Io(err.to_string()))?;
    drop(file);
    if let Some(expected) = expected_size
        && done != expected {
            return Err(FetchError::SizeMismatch { expected, actual: done });
        }
    progress(Progress { done, total });
    Ok(hex(&hasher.finalize()))
}

/// 小文字の 16 進。
pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Hugging Face の tree API が返すファイル 1 つ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFile {
    /// 大きさ。
    pub size: u64,
    /// sha256（`lfs.oid`。小文字の 16 進 64 桁）。
    pub sha256: String,
}

/// `{hf_base}/api/models/<repo>/tree/main` から、そのファイルの大きさと sha256 を引く（契約 5 — 目録に手で
/// 固定しない）。`hf_base` は本番では `https://huggingface.co`。
///
/// # Errors
/// 取得の失敗、またはファイルが無い・LFS でない（sha256 が無い）場合。
pub async fn hf_file_info(
    client: &reqwest::Client,
    hf_base: &str,
    policy: &HostPolicy,
    repo: &str,
    file: &str,
) -> Result<RemoteFile, FetchError> {
    let url = format!("{}/api/models/{repo}/tree/main", hf_base.trim_end_matches('/'));
    let mut resp = get_following(client, &url, policy).await?;
    // tree の応答は数十 KB。上限を決めて読む（応答本文を際限なく読まない）。
    let body = match fuseforks_core::http_body::read_capped(&mut resp, 4 * 1024 * 1024)
        .await
        .map_err(|err| FetchError::Network(flatten(&err)))?
    {
        fuseforks_core::http_body::CappedBody::Complete(body) => body,
        fuseforks_core::http_body::CappedBody::Exceeded => {
            return Err(FetchError::Unexpected("tree の応答が大きすぎます".to_owned()));
        }
    };
    let items: Vec<serde_json::Value> =
        serde_json::from_slice(&body).map_err(|err| FetchError::Unexpected(err.to_string()))?;
    let item = items
        .iter()
        .find(|it| it.get("path").and_then(|p| p.as_str()) == Some(file))
        .ok_or(FetchError::FileNotFound)?;
    let size = item
        .get("size")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| FetchError::Unexpected("size がありません".to_owned()))?;
    let sha256 = item
        .get("lfs")
        .and_then(|l| l.get("oid"))
        .and_then(|o| o.as_str())
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| FetchError::Unexpected("LFS の sha256 がありません".to_owned()))?
        .to_ascii_lowercase();
    Ok(RemoteFile { size, sha256 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> reqwest::Url {
        reqwest::Url::parse(s).unwrap()
    }

    #[test]
    fn the_host_tables_are_closed() {
        let hf = HostPolicy::HuggingFace;
        assert!(hf.allows(&url("https://huggingface.co/a/b/resolve/main/m.gguf")));
        assert!(hf.allows(&url("https://us.aws.cdn.hf.co/x")));
        assert!(hf.allows(&url("https://cas-bridge.xethub.hf.co/x")));
        assert!(!hf.allows(&url("http://huggingface.co/a")), "http は通さない");
        assert!(!hf.allows(&url("https://huggingface.co.evil.example/a")));
        assert!(!hf.allows(&url("https://evilhf.co/a")), "*.hf.co の前は . が要る");
        assert!(!hf.allows(&url("https://github.com/a")));

        let gh = HostPolicy::LlamaCppRelease;
        assert!(gh.allows(&url("https://github.com/ggml-org/llama.cpp/releases/download/b1/x.zip")));
        assert!(gh.allows(&url("https://release-assets.githubusercontent.com/x")));
        assert!(!gh.allows(&url("https://objects.githubusercontent.com/x")));
        assert!(!gh.allows(&url("https://huggingface.co/x")));
    }

    #[test]
    fn split_outcomes_are_stable() {
        assert_eq!(FetchError::Http(404).outcome(), "http_404");
        assert_eq!(FetchError::HostRefused("x".into()).outcome(), "host_refused");
        assert_eq!(
            FetchError::NoSpace { need: 2, available: 1 }.outcome(),
            "no_space"
        );
    }

    #[test]
    fn partial_is_next_to_the_destination() {
        assert_eq!(
            partial_path(Path::new("/a/b/m.gguf")),
            Path::new("/a/b/m.gguf.partial")
        );
    }
}
