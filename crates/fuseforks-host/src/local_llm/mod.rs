//! この端末へ取るローカル LLM（Spec 86・`data_contract.yaml` の `local_llm_contract`）。
//!
//! - [`fetch`] — Hugging Face の tree API とファイルの取得（リダイレクトの各段でホストを検査・`.partial` →
//!   sha256 → rename・空き容量・取り消し・進捗）
//! - [`archive`] — 推論サーバーの配布物の展開（項目名とリンクの検査）
//! - [`runtime`] — 版と sha256 を定数で固定した `llama-server` の取得
//! - [`manage`] — 画面から使う口。取得を 1 つずつ走らせて進捗と結末を持ち、一覧と削除を出す
//! - [`settings`] — 端末の設定（GPU を使うか — Spec 87）
//! - [`server`] — モデルごとに 1 つのサーバーを起こし・止め・落ちたら 1 回だけ起こし直す（コアの
//!   [`fuseforks_core::llm::local::LocalModelHost`] の実装）
//!
//! **置き場は端末の棚 `{app_local_data_dir}/local_llm/`**（契約 1）。村（workspace）には参照
//! （`ModelTemplate.localModel`）だけが入り、`bake` も写さない。

pub mod archive;
pub mod fetch;
pub mod manage;
pub mod runtime;
pub mod server;
pub mod settings;

use std::path::{Path, PathBuf};

use fuseforks_core::LocalModelRef;
use serde::{Deserialize, Serialize};

/// `{app_local_data_dir}` の中のフォルダ名。
pub const LOCAL_LLM_DIR: &str = "local_llm";

/// ローカル LLM の棚の置き場。
#[derive(Debug, Clone)]
pub struct LocalLlmPaths {
    root: PathBuf,
}

impl LocalLlmPaths {
    /// `{app_local_data_dir}` から作る（中に `local_llm/` を使う）。
    pub fn new(local_data_dir: impl AsRef<Path>) -> Self {
        Self {
            root: local_data_dir.as_ref().join(LOCAL_LLM_DIR),
        }
    }

    /// `local_llm/` そのもの。
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 入れたモデルの一覧（`models.json`）。一覧はファイルと同じ棚に置く — 片方だけ別の場所にあると、
    /// 一覧とファイルが別々に消える形が生まれる（D2）。
    pub fn catalog(&self) -> PathBuf {
        self.root.join("models.json")
    }

    /// モデルのファイル。`models/<owner>/<name>/<file>`。**名前を検査してから組む**
    /// （`..`・区切り・予約名を通さない — [`validate_ref`]）。
    ///
    /// # Errors
    /// 名前が検査に落ちる場合（理由の文）。
    pub fn model_file(&self, model: &LocalModelRef) -> Result<PathBuf, String> {
        let (owner, name) = validate_ref(model)?;
        Ok(self.root.join("models").join(owner).join(name).join(&model.file))
    }

    /// 推論サーバーの配布物ごとのフォルダ（`runtime/<版>-<種類>/`。[`runtime::RuntimeAsset::dir_name`]）。
    pub fn runtime_dir(&self, name: &str) -> PathBuf {
        self.root.join("runtime").join(name)
    }

    /// 端末の設定（`settings.json`）。
    pub fn settings(&self) -> PathBuf {
        self.root.join("settings.json")
    }

    /// サーバーの標準出力と標準エラー（契約 13 — `fuseforks.log` に流さない）。
    pub fn server_log(&self) -> PathBuf {
        self.root.join("server.log")
    }
}

/// repo（`owner/name`）とファイル名を検査し、`(owner, name)` を返す（契約 1）。
///
/// 通すのは ASCII の英数字と `.` `_` `-` だけ。`.` で始まる部品・Windows の予約名（`CON` など）・分割 GGUF
/// （`-00001-of-00003.gguf`）は断る。名前は外（利用者の入力・推奨リスト）から来るので、パスへ写す前に必ず通す。
///
/// # Errors
/// 検査に落ちた理由の文（入力をそのまま含めない — 長さと種類だけ）。
pub fn validate_ref(model: &LocalModelRef) -> Result<(&str, &str), String> {
    let Some((owner, name)) = model.repo.split_once('/') else {
        return Err("repo は owner/name の形で書く".to_owned());
    };
    for (what, part) in [("owner", owner), ("name", name), ("file", model.file.as_str())] {
        check_part(what, part)?;
    }
    let lower = model.file.to_ascii_lowercase();
    if !lower.ends_with(".gguf") {
        return Err("file は .gguf で終わる".to_owned());
    }
    if is_split_gguf(&lower) {
        return Err("分割された GGUF（-00001-of-0000N）は扱わない".to_owned());
    }
    Ok((owner, name))
}

fn check_part(what: &str, part: &str) -> Result<(), String> {
    if part.is_empty() || part.len() > 128 {
        return Err(format!("{what} の長さは 1〜128 文字"));
    }
    if part.starts_with('.') {
        return Err(format!("{what} は . で始められない"));
    }
    if !part
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(format!("{what} に使えるのは英数字と . _ - だけ"));
    }
    let stem = part.split('.').next().unwrap_or("").to_ascii_uppercase();
    const RESERVED: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];
    let numbered = (stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem.len() == 4
        && stem.as_bytes()[3].is_ascii_digit();
    if RESERVED.contains(&stem.as_str()) || numbered {
        return Err(format!("{what} に Windows の予約名は使えない"));
    }
    Ok(())
}

fn is_split_gguf(lower: &str) -> bool {
    // `-00001-of-00003.gguf`
    let Some(stem) = lower.strip_suffix(".gguf") else { return false };
    let mut parts = stem.rsplitn(4, '-');
    let (Some(total), Some(of), Some(index)) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    of == "of"
        && !total.is_empty()
        && !index.is_empty()
        && total.bytes().all(|b| b.is_ascii_digit())
        && index.bytes().all(|b| b.is_ascii_digit())
}

/// 入れたモデル 1 つ（`models.json` の要素）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    /// repo（`owner/name`）。
    pub repo: String,
    /// ファイル名。
    pub file: String,
    /// 取ったときに確かめた sha256（小文字の 16 進）。
    pub sha256: String,
    /// 大きさ（バイト）。
    pub bytes: u64,
    /// 取り終えた時刻（UNIX ミリ秒）。
    pub fetched_at_ms: u64,
}

impl CatalogEntry {
    /// このモデルへの参照。
    pub fn model_ref(&self) -> LocalModelRef {
        LocalModelRef {
            repo: self.repo.clone(),
            file: self.file.clone(),
        }
    }
}

/// `models.json` の中身。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    /// 入れたモデル。
    #[serde(default)]
    pub models: Vec<CatalogEntry>,
}

impl Catalog {
    /// 読む。無ければ空。**読めなければ `Err`**（書き戻さない — `settings_file` の規律）。
    ///
    /// # Errors
    /// `models.json` が読めない・壊れている場合（理由の文）。
    pub fn load(paths: &LocalLlmPaths) -> Result<Self, String> {
        Ok(crate::settings_file::load(&paths.catalog())?.unwrap_or_default())
    }

    /// 書く（一時ファイル → rename）。
    ///
    /// # Errors
    /// 書けない場合。
    pub fn save(&self, paths: &LocalLlmPaths) -> std::io::Result<()> {
        std::fs::create_dir_all(paths.root())?;
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        crate::settings_file::write_atomic(&paths.catalog(), &bytes)
    }

    /// 1 つを足す（同じモデルは置き換える）。
    pub fn upsert(&mut self, entry: CatalogEntry) {
        self.models
            .retain(|m| !(m.repo == entry.repo && m.file == entry.file));
        self.models.push(entry);
    }

    /// 1 つを外す。外したら `true`。
    pub fn remove(&mut self, model: &LocalModelRef) -> bool {
        let before = self.models.len();
        self.models
            .retain(|m| !(m.repo == model.repo && m.file == model.file));
        before != self.models.len()
    }
}

/// 使われていないサーバーを止めるタスクを起こす（D5 — 使う個体が 0 になったら止める）。
///
/// 個体の状態が変わるたび（と、イベントを取りこぼしたとき）に、起動中・稼働中の個体のテンプレートが指す
/// ローカルのモデルを数え、それ以外のサーバーを止める。接続テストで起こしただけのサーバーも、次に個体の
/// 状態が変わったときに止まる。オーケストレーターは弱い参照で持つ（このタスクが村を生かし続けない）。
pub fn spawn_reconcile(
    orchestrator: &std::sync::Arc<fuseforks_core::Orchestrator>,
    servers: std::sync::Arc<server::LocalServers>,
) {
    /// 答えている途中で止めずに残したサーバーを見直す間隔。
    const RECHECK: std::time::Duration = std::time::Duration::from_secs(2);
    let mut events = orchestrator.subscribe();
    let weak = std::sync::Arc::downgrade(orchestrator);
    tokio::spawn(async move {
        use tokio::sync::broadcast::error::RecvError;
        // 答え終わったら止めるサーバーが残っている（答え終わりはイベントにならない）。
        let mut left = false;
        loop {
            let event = tokio::select! {
                event = events.recv() => event,
                () = tokio::time::sleep(RECHECK), if left => Err(RecvError::Lagged(0)),
            };
            let relevant = match event {
                Ok(fuseforks_core::CoreEvent::AgentStatusChanged { .. }) => true,
                Ok(_) => false,
                Err(RecvError::Lagged(_)) => true,
                Err(RecvError::Closed) => break,
            };
            if !relevant {
                continue;
            }
            let Some(orchestrator) = weak.upgrade() else { break };
            let in_use = models_in_use(&orchestrator).await;
            drop(orchestrator);
            left = !servers.retain(&in_use).await;
        }
    });
}

/// 起動中・稼働中の個体のテンプレートが指すローカルのモデル。
pub async fn models_in_use(
    orchestrator: &fuseforks_core::Orchestrator,
) -> std::collections::HashSet<LocalModelRef> {
    let templates = orchestrator.templates().await;
    orchestrator
        .snapshots()
        .await
        .into_iter()
        .filter(|s| s.status.is_active())
        .filter_map(|s| {
            templates
                .iter()
                .find(|t| t.id == s.model_template_id)
                .and_then(|t| t.local_model.clone())
        })
        .collect()
}

/// Hugging Face の取得元（本番）。
pub const HF_BASE: &str = "https://huggingface.co";

/// モデルを取って一覧へ記録する（D4・契約 5〜7）。
///
/// tree API で大きさと sha256 を引き（目録に手で固定しない）、`resolve` の URL から `.partial` へ取り、
/// sha256 が一致したら rename して `models.json` へ足す。同じファイルが同じ sha256 で既にあれば取り直さない。
/// `hf_base` と `policy` は本番では [`HF_BASE`] と [`fetch::HostPolicy::HuggingFace`]（結合テストだけが変える）。
///
/// # Errors
/// [`fetch::FetchError`] のどれか（名前の検査に落ちたら `Unexpected`）。
#[allow(clippy::too_many_arguments)]
pub async fn download_model(
    paths: &LocalLlmPaths,
    client: &reqwest::Client,
    hf_base: &str,
    policy: &fetch::HostPolicy,
    model: &LocalModelRef,
    progress: &(dyn Fn(fetch::Progress) + Send + Sync),
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<CatalogEntry, fetch::FetchError> {
    let started = std::time::Instant::now();
    let result = download_model_inner(paths, client, hf_base, policy, model, progress, cancel).await;
    let (bytes, outcome) = match &result {
        Ok(entry) => (entry.bytes, "ok".to_owned()),
        Err(err) => (0, err.outcome()),
    };
    // 計器 — URL・鍵・本文は書かない（repo と file は名前の検査を通った ASCII）。
    let shown = if validate_ref(model).is_ok() {
        (model.repo.as_str(), model.file.as_str())
    } else {
        ("-", "-")
    };
    fuseforks_core::note!(
        "local llm download: repo={} file={} bytes={bytes} secs={} outcome={outcome}",
        shown.0,
        shown.1,
        started.elapsed().as_secs()
    );
    result
}

async fn download_model_inner(
    paths: &LocalLlmPaths,
    client: &reqwest::Client,
    hf_base: &str,
    policy: &fetch::HostPolicy,
    model: &LocalModelRef,
    progress: &(dyn Fn(fetch::Progress) + Send + Sync),
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<CatalogEntry, fetch::FetchError> {
    let dest = paths.model_file(model).map_err(fetch::FetchError::Unexpected)?;
    let info = tokio::select! {
        info = fetch::hf_file_info(client, hf_base, policy, &model.repo, &model.file) => info?,
        _ = cancel.cancelled() => return Err(fetch::FetchError::Cancelled),
    };
    let catalog = Catalog::load(paths).map_err(fetch::FetchError::Io)?;
    if dest.is_file()
        && let Some(existing) = catalog
            .models
            .iter()
            .find(|m| m.repo == model.repo && m.file == model.file && m.sha256 == info.sha256)
        {
            return Ok(existing.clone());
        }
    let url = format!(
        "{}/{}/resolve/main/{}",
        hf_base.trim_end_matches('/'),
        model.repo,
        model.file
    );
    fetch::download_verified(client, &url, policy, &dest, &info.sha256, Some(info.size), progress, cancel).await?;
    let entry = CatalogEntry {
        repo: model.repo.clone(),
        file: model.file.clone(),
        sha256: info.sha256,
        bytes: info.size,
        fetched_at_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
    };
    // **一覧は取り終えてから読み直す。** 取得は数分かかるので、始める前に読んだ写しを書き戻すと、その間に
    // 画面から消したモデルが一覧に戻る。
    edit_catalog(paths, |catalog| catalog.upsert(entry.clone())).map_err(fetch::FetchError::Io)?;
    Ok(entry)
}

/// 前回のアプリが取得の途中で落ちて残した書きかけ（`.partial`）を消す。GB 単位のファイルが、どの画面にも
/// 出ないまま残るのを防ぐ。**取得を始めるときだけ呼ぶ** — 同時に 1 つしか取らないので、生きている書きかけは無い。
fn sweep_partials(paths: &LocalLlmPaths) {
    fn walk(dir: &Path, depth: usize) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let path = entry.path();
            if kind.is_dir() && depth > 0 {
                walk(&path, depth - 1);
            } else if kind.is_file() && path.extension().is_some_and(|e| e == "partial") {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
    // models/<owner>/<name>/*.partial と runtime/*.partial だけ（リンクは辿らない）。
    walk(&paths.root().join("models"), 2);
    walk(&paths.root().join("runtime"), 0);
}

/// 一覧の読み直し → 変更 → 書き込みを 1 つずつにする錠（取得の完了と削除は別のスレッドで重なりうる）。
static CATALOG_EDIT: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 一覧を読み直して変え、書く。読めなければ書かない。
fn edit_catalog(paths: &LocalLlmPaths, edit: impl FnOnce(&mut Catalog)) -> Result<(), String> {
    let _guard = CATALOG_EDIT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut catalog = Catalog::load(paths)?;
    edit(&mut catalog);
    catalog.save(paths).map_err(|err| err.to_string())
}

/// モデルをごみ箱へ送り、一覧から外す（Fuseforks の規律 = 完全削除の経路を作らない）。
///
/// # Errors
/// 名前の検査に落ちる・一覧が読めない・ごみ箱へ送れない場合（理由の文）。
pub fn trash_model(paths: &LocalLlmPaths, model: &LocalModelRef) -> Result<(), String> {
    let file = paths.model_file(model)?;
    // 一覧が読めないならファイルにも触らない。
    Catalog::load(paths)?;
    if file.exists() {
        trash::delete(&file).map_err(|err| err.to_string())?;
    }
    edit_catalog(paths, |catalog| {
        catalog.remove(model);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(repo: &str, file: &str) -> LocalModelRef {
        LocalModelRef {
            repo: repo.to_owned(),
            file: file.to_owned(),
        }
    }

    #[test]
    fn names_are_checked_before_they_become_paths() {
        assert!(validate_ref(&r("unsloth/Qwen3-0.6B-GGUF", "Qwen3-0.6B-IQ4_XS.gguf")).is_ok());
        for (repo, file) in [
            ("unsloth", "a.gguf"),                       // 区切りなし
            ("unsloth/a/b", "a.gguf"),                   // 3 段
            ("../x", "a.gguf"),
            ("unsloth/..", "a.gguf"),
            ("unsloth/x", "../a.gguf"),
            ("unsloth/x", "a\\b.gguf"),
            ("unsloth/x", "a:b.gguf"),
            ("unsloth/x", ".hidden.gguf"),
            ("unsloth/x", "model.bin"),                  // .gguf でない
            ("unsloth/x", "m-00001-of-00003.gguf"),      // 分割
            ("unsloth/x", "CON.gguf"),                   // 予約名
            ("unsloth/x", "com1.gguf"),
            ("unsloth/x", "あ.gguf"),                    // ASCII の外
            ("unsloth/x", ""),
        ] {
            assert!(validate_ref(&r(repo, file)).is_err(), "{repo} {file}");
        }
    }

    #[test]
    fn the_model_file_is_nested_under_owner_and_name() {
        let paths = LocalLlmPaths::new("/tmp/local");
        let file = paths
            .model_file(&r("unsloth/Qwen3-0.6B-GGUF", "Qwen3-0.6B-IQ4_XS.gguf"))
            .unwrap();
        assert_eq!(
            file,
            Path::new("/tmp/local/local_llm/models/unsloth/Qwen3-0.6B-GGUF/Qwen3-0.6B-IQ4_XS.gguf")
        );
    }

    #[test]
    fn the_catalog_round_trips_and_replaces_the_same_model() {
        let dir = std::env::temp_dir().join(format!("ff-catalog-{}", std::process::id()));
        let paths = LocalLlmPaths::new(&dir);
        assert_eq!(Catalog::load(&paths).unwrap(), Catalog::default(), "無ければ空");
        let entry = |sha: &str| CatalogEntry {
            repo: "o/n".to_owned(),
            file: "m.gguf".to_owned(),
            sha256: sha.to_owned(),
            bytes: 3,
            fetched_at_ms: 1,
        };
        let mut catalog = Catalog::default();
        catalog.upsert(entry("aa"));
        catalog.upsert(entry("bb"));
        assert_eq!(catalog.models.len(), 1);
        catalog.save(&paths).unwrap();
        assert_eq!(Catalog::load(&paths).unwrap().models[0].sha256, "bb");
        assert!(catalog.remove(&r("o/n", "m.gguf")));
        std::fs::write(paths.catalog(), b"{broken").unwrap();
        assert!(Catalog::load(&paths).is_err(), "壊れていれば読めないと返す（既定で上書きしない）");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
