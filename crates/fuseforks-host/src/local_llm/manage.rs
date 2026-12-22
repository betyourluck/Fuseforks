//! ローカルのモデルを画面から扱う口（Spec 86 P2・D6）。
//!
//! - **取得は同時に 1 つ**。モデルを取るとき、推論サーバーがまだ無ければ先にそれを取る（D3 — 取るのは
//!   利用者の操作のときだけ。ここを起動の経路から呼ばない）
//! - **進捗と結末はここが持つ**（[`LocalModels::watch`]）。画面を閉じても取得は続き、開き直せば今の値が読める。
//!   `watch` は最後の値だけを運ぶので、画面が遅れても溜まらない
//! - **結末は閉じた値で運び、文にするのは画面**（契約 14 と同じ規律 — ホストは村の言語を知らない）。
//!   OS やプロバイダの原文だけを `detail` に添える
//! - 使っている個体が居るモデルは消さない。消す前にサーバーを止める（Windows では読み込み中のファイルを
//!   ごみ箱へ送れない）

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use fuseforks_core::{LocalModelRef, Orchestrator};
use serde::Serialize;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::archive::ArchiveError;
use super::fetch::{self, FetchError, HostPolicy, Progress};
use super::runtime::{self, RuntimeAsset, RuntimeError};
use super::server::{LocalServers, Placement};
use super::{download_model, models_in_use, sweep_partials, trash_model, validate_ref, Catalog, LocalLlmPaths, HF_BASE};

/// 終了のときに取得が止まるのを待つ上限。取り消しは塊ごとに見るので普通は一瞬で終わる。
const SHUTDOWN_WAIT: Duration = Duration::from_secs(5);

/// どこから取るか。本番は [`DownloadSource::official`] だけ（結合テストがループバックのスタブへ向ける）。
#[derive(Debug, Clone)]
pub struct DownloadSource {
    /// Hugging Face の基点。
    pub hf_base: String,
    /// モデルの取得で許すホスト。
    pub hf_policy: HostPolicy,
    /// この端末の推論サーバーの配布物。対応していない OS では `None`。
    pub runtime: Option<RuntimeAsset>,
    /// 配布物の取得で許すホスト。
    pub runtime_policy: HostPolicy,
    /// 配布物の URL の差し替え（本番は `None` = GitHub Releases）。
    pub runtime_url: Option<String>,
}

impl DownloadSource {
    /// 本番の取得元。
    pub fn official() -> Self {
        Self {
            hf_base: HF_BASE.to_owned(),
            hf_policy: HostPolicy::HuggingFace,
            runtime: runtime::current(),
            runtime_policy: HostPolicy::LlamaCppRelease,
            runtime_url: None,
        }
    }
}

/// いま取っているもの。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadStep {
    /// 推論サーバー（llama.cpp）。
    Runtime,
    /// モデルのファイル。
    Model,
}

/// 取得の状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadState {
    /// 取っている最中。
    Running,
    /// 終わった。
    Done,
    /// 止まった（取り消しを含む）。
    Failed,
}

/// 取得が止まった理由。**閉じた値で、画面の辞書の鍵になる**（走査テストが 2 つを突き合わせる）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureReason {
    /// 許していないホストへのリダイレクト。
    HostRefused,
    /// リダイレクトの段数の超過。
    TooManyRedirects,
    /// 2xx でない応答。
    Http,
    /// 空き容量の不足。
    NoSpace,
    /// sha256 の不一致。
    ShaMismatch,
    /// 大きさの不一致。
    SizeMismatch,
    /// 利用者が取り消した。
    Cancelled,
    /// 応答の形が期待と違う。
    Unexpected,
    /// repo にそのファイルが無い。
    FileNotFound,
    /// 接続の失敗。
    Network,
    /// 書き込みの失敗。
    Io,
    /// この OS 向けの推論サーバーが無い。
    Unsupported,
    /// 配布物を展開できない。
    BadArchive,
}

impl FailureReason {
    /// ワイヤの綴り。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HostRefused => "host_refused",
            Self::TooManyRedirects => "too_many_redirects",
            Self::Http => "http",
            Self::NoSpace => "no_space",
            Self::ShaMismatch => "sha_mismatch",
            Self::SizeMismatch => "size_mismatch",
            Self::Cancelled => "cancelled",
            Self::Unexpected => "unexpected",
            Self::FileNotFound => "file_not_found",
            Self::Network => "network",
            Self::Io => "io",
            Self::Unsupported => "unsupported",
            Self::BadArchive => "bad_archive",
        }
    }
}

impl Serialize for FailureReason {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// 取得が止まった理由と、文に要る数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadFailure {
    /// 理由。
    pub reason: FailureReason,
    /// HTTP の状態コード（`http` のときだけ）。
    pub status: Option<u16>,
    /// 要るバイト数（`no_space` のときだけ）。
    pub need: Option<u64>,
    /// 空きのバイト数（`no_space` のときだけ）。
    pub available: Option<u64>,
    /// OS や接続の原文（あれば）。
    pub detail: Option<String>,
}

impl DownloadFailure {
    fn new(reason: FailureReason) -> Self {
        Self {
            reason,
            status: None,
            need: None,
            available: None,
            detail: None,
        }
    }

    fn with_detail(reason: FailureReason, detail: &str) -> Self {
        Self {
            detail: Some(detail.to_owned()),
            ..Self::new(reason)
        }
    }

    fn from_fetch(err: &FetchError) -> Self {
        match err {
            FetchError::HostRefused(host) => Self::with_detail(FailureReason::HostRefused, host),
            FetchError::TooManyRedirects => Self::new(FailureReason::TooManyRedirects),
            FetchError::Http(status) => Self {
                status: Some(*status),
                ..Self::new(FailureReason::Http)
            },
            FetchError::NoSpace { need, available } => Self {
                need: Some(*need),
                available: Some(*available),
                ..Self::new(FailureReason::NoSpace)
            },
            FetchError::ShaMismatch { .. } => Self::new(FailureReason::ShaMismatch),
            FetchError::SizeMismatch { .. } => Self::new(FailureReason::SizeMismatch),
            FetchError::Cancelled => Self::new(FailureReason::Cancelled),
            FetchError::Unexpected(detail) => Self::with_detail(FailureReason::Unexpected, detail),
            FetchError::FileNotFound => Self::new(FailureReason::FileNotFound),
            FetchError::Network(detail) => Self::with_detail(FailureReason::Network, detail),
            FetchError::Io(detail) => Self::with_detail(FailureReason::Io, detail),
        }
    }

    fn from_runtime(err: &RuntimeError) -> Self {
        match err {
            RuntimeError::Unsupported => Self::new(FailureReason::Unsupported),
            RuntimeError::Fetch(err) => Self::from_fetch(err),
            // 展開の書き込みの失敗は「配布物が壊れている」ではない。
            RuntimeError::Archive(ArchiveError::Io(detail)) => Self::with_detail(FailureReason::Io, detail),
            RuntimeError::Archive(err) => Self::with_detail(FailureReason::BadArchive, &err.to_string()),
        }
    }
}

/// 取得 1 回の今の姿（画面へのイベントと同じ形）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalDownload {
    /// 取るモデル。推論サーバーだけを取るときは `None`。
    pub model: Option<LocalModelRef>,
    /// いま取っているもの（止まったときは、どこで止まったか）。
    pub step: DownloadStep,
    /// 状態。
    pub state: DownloadState,
    /// 書いたバイト数。
    pub done: u64,
    /// 全体（分かれば）。
    pub total: Option<u64>,
    /// 止まった理由（`failed` のときだけ）。
    pub failure: Option<DownloadFailure>,
}

/// 始められなかった理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StartOutcome {
    /// 始めた。
    Started,
    /// 別の取得の最中。
    Busy,
    /// repo かファイル名の形が違う（分割 GGUF を含む）。
    BadName,
    /// この OS / アーキテクチャ向けの推論サーバーが無い。
    Unsupported,
}

/// 消した結果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum TrashOutcome {
    /// ごみ箱へ送った。
    Trashed,
    /// 使っている個体が動いている。
    InUse,
    /// 送れなかった（OS の原文）。
    Failed {
        /// 原文。
        detail: String,
    },
}

/// 推論サーバーの今の姿。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeView {
    /// llama.cpp の版。
    pub version: String,
    /// 取る大きさ（バイト）。
    pub bytes: u64,
    /// 展開済みか。
    pub installed: bool,
}

/// 入れたモデル 1 つの今の姿。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalModelView {
    /// repo（`owner/name`）。
    pub repo: String,
    /// ファイル名。
    pub file: String,
    /// 確かめた sha256。
    pub sha256: String,
    /// 大きさ（バイト）。
    pub bytes: u64,
    /// ファイルがあるか（一覧にあって手で消された形を名指しする）。
    pub present: bool,
    /// サーバーが動いているか。
    pub running: bool,
    /// どこで動いているか（動いていなければ `None`。Spec 87）。
    pub placement: Option<Placement>,
    /// 起動中・稼働中の個体が使っているか（使っている間は消せない）。
    pub in_use: bool,
}

/// 画面へ渡す全体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalLlmView {
    /// 推論サーバー。この OS 向けが無ければ `None`。
    pub runtime: Option<RuntimeView>,
    /// 入れたモデル（一覧の並び）。
    pub models: Vec<LocalModelView>,
    /// GPU を使う設定か（端末の設定 — Spec 87）。
    pub use_gpu: bool,
    /// 設定（`settings.json`）が読めなかった理由。あれば変えられない。
    pub settings_error: Option<String>,
    /// 一覧（`models.json`）が読めなかった理由。
    pub catalog_error: Option<String>,
    /// 今の取得、または最後の結末。
    pub download: Option<LocalDownload>,
}

#[derive(Default)]
struct Job {
    cancel: Option<CancellationToken>,
    task: Option<tokio::task::JoinHandle<()>>,
}

/// 取得・一覧・削除の口。
pub struct LocalModels {
    servers: Arc<LocalServers>,
    source: DownloadSource,
    app_version: String,
    job: Mutex<Job>,
    state: Arc<watch::Sender<Option<LocalDownload>>>,
}

impl LocalModels {
    /// 作る。まだ何も取らない。
    pub fn new(servers: Arc<LocalServers>, source: DownloadSource, app_version: impl Into<String>) -> Self {
        Self {
            servers,
            source,
            app_version: app_version.into(),
            job: Mutex::new(Job::default()),
            state: Arc::new(watch::channel(None).0),
        }
    }

    fn paths(&self) -> &LocalLlmPaths {
        self.servers.paths()
    }

    /// 取得の今の姿の変化を聴く。
    pub fn watch(&self) -> watch::Receiver<Option<LocalDownload>> {
        self.state.subscribe()
    }

    /// 取得を始める。`model` が `None` なら推論サーバーだけを取る。**終わりは待たない。**
    ///
    /// Tokio のランタイムの中から呼ぶ（取得のタスクを起こす）。
    pub fn start(&self, model: Option<LocalModelRef>) -> StartOutcome {
        if let Some(model) = &model
            && validate_ref(model).is_err() {
                return StartOutcome::BadName;
            }
        let Some(asset) = self.source.runtime else {
            return StartOutcome::Unsupported;
        };
        let mut job = self.job.lock().unwrap_or_else(PoisonError::into_inner);
        if self.is_running() {
            return StartOutcome::Busy;
        }
        let cancel = CancellationToken::new();
        let needs_runtime = !runtime::installed(self.paths(), &asset);
        // **タスクを起こす前に「取っている最中」にする** — 続けて押した 2 回目がここで `Busy` になる。
        self.state.send_replace(Some(LocalDownload {
            step: if needs_runtime || model.is_none() { DownloadStep::Runtime } else { DownloadStep::Model },
            model: model.clone(),
            state: DownloadState::Running,
            done: 0,
            total: None,
            failure: None,
        }));
        let run = Run {
            paths: self.paths().clone(),
            servers: Arc::clone(&self.servers),
            source: self.source.clone(),
            asset,
            app_version: self.app_version.clone(),
            model,
            cancel: cancel.clone(),
            state: Arc::clone(&self.state),
        };
        job.cancel = Some(cancel);
        job.task = Some(tokio::spawn(run.go()));
        StartOutcome::Started
    }

    fn is_running(&self) -> bool {
        matches!(&*self.state.borrow(), Some(d) if d.state == DownloadState::Running)
    }

    /// 取得を取り消す。取っていなければ何もしない。
    pub fn cancel(&self) {
        let job = self.job.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(cancel) = &job.cancel {
            cancel.cancel();
        }
    }

    /// 終わった取得の結末を片付ける（画面の ✕）。取っている最中なら何もしない。
    pub fn dismiss(&self) {
        self.state.send_if_modified(|state| {
            let finished = matches!(state, Some(d) if d.state != DownloadState::Running);
            if finished {
                *state = None;
            }
            finished
        });
    }

    /// 取り消して、書きかけを消し終えるのを待つ（アプリの終了）。
    pub async fn shutdown(&self) {
        let task = {
            let mut job = self.job.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(cancel) = job.cancel.take() {
                cancel.cancel();
            }
            job.task.take()
        };
        if let Some(task) = task {
            let _ = tokio::time::timeout(SHUTDOWN_WAIT, task).await;
        }
    }

    /// 今の姿。**手元のファイルだけを見る**（ネットワークへ出ない）。
    pub async fn view(&self, orchestrator: &Orchestrator) -> LocalLlmView {
        let running = self.servers.running_now();
        let in_use = models_in_use(orchestrator).await;
        let (catalog, catalog_error) = match Catalog::load(self.paths()) {
            Ok(catalog) => (catalog, None),
            Err(why) => (Catalog::default(), Some(why)),
        };
        let models = catalog
            .models
            .into_iter()
            .map(|entry| {
                let model = entry.model_ref();
                LocalModelView {
                    present: self.paths().model_file(&model).is_ok_and(|f| f.is_file()),
                    running: running.contains_key(&model),
                    placement: running.get(&model).copied(),
                    in_use: in_use.contains(&model),
                    repo: entry.repo,
                    file: entry.file,
                    sha256: entry.sha256,
                    bytes: entry.bytes,
                }
            })
            .collect();
        LocalLlmView {
            runtime: self.source.runtime.map(|asset| RuntimeView {
                version: asset.version.to_owned(),
                bytes: asset.bytes,
                installed: runtime::installed(self.paths(), &asset),
            }),
            models,
            use_gpu: self.servers.use_gpu(),
            settings_error: self.servers.settings_error(),
            catalog_error,
            download: self.state.borrow().clone(),
        }
    }

    /// GPU を使うかを変える（端末の設定）。動いているサーバーは次の呼び出しで起こし直す。
    ///
    /// # Errors
    /// 設定が読めない・書けない場合（理由の文）。
    pub fn set_use_gpu(&self, use_gpu: bool) -> Result<(), String> {
        self.servers.set_use_gpu(use_gpu)
    }

    /// モデルをごみ箱へ送る。使っている個体が動いていれば断る。
    pub async fn trash(&self, orchestrator: &Orchestrator, model: &LocalModelRef) -> TrashOutcome {
        if models_in_use(orchestrator).await.contains(model) {
            return TrashOutcome::InUse;
        }
        // 接続テストで起こしただけのサーバーが残っていることがある。
        self.servers.stop(model).await;
        let paths = self.paths().clone();
        let model = model.clone();
        match tokio::task::spawn_blocking(move || trash_model(&paths, &model)).await {
            Ok(Ok(())) => TrashOutcome::Trashed,
            Ok(Err(detail)) => TrashOutcome::Failed { detail },
            Err(err) => TrashOutcome::Failed { detail: err.to_string() },
        }
    }
}

/// 取得 1 回分（タスクが持つもの）。
struct Run {
    paths: LocalLlmPaths,
    servers: Arc<LocalServers>,
    source: DownloadSource,
    asset: RuntimeAsset,
    app_version: String,
    model: Option<LocalModelRef>,
    cancel: CancellationToken,
    state: Arc<watch::Sender<Option<LocalDownload>>>,
}

impl Run {
    async fn go(self) {
        let result = self.run().await;
        self.state.send_modify(|state| {
            if let Some(download) = state {
                match result {
                    Ok(()) => download.state = DownloadState::Done,
                    Err(failure) => {
                        download.state = DownloadState::Failed;
                        download.failure = Some(failure);
                    }
                }
            }
        });
    }

    async fn run(&self) -> Result<(), DownloadFailure> {
        sweep_partials(&self.paths);
        let client = fetch::client(&self.app_version).map_err(|err| DownloadFailure::from_fetch(&err))?;
        self.enter(DownloadStep::Runtime);
        let progress = |p: Progress| self.progress(p);
        runtime::install(
            &self.paths,
            &self.asset,
            &client,
            &self.source.runtime_policy,
            self.source.runtime_url.as_deref(),
            &progress,
            &self.cancel,
        )
        .await
        .map_err(|err| DownloadFailure::from_runtime(&err))?;
        self.servers.sweep_runtimes(&self.asset).await;
        let Some(model) = &self.model else { return Ok(()) };
        self.enter(DownloadStep::Model);
        download_model(
            &self.paths,
            &client,
            &self.source.hf_base,
            &self.source.hf_policy,
            model,
            &progress,
            &self.cancel,
        )
        .await
        .map_err(|err| DownloadFailure::from_fetch(&err))?;
        Ok(())
    }

    fn enter(&self, step: DownloadStep) {
        self.state.send_modify(|state| {
            if let Some(download) = state {
                download.step = step;
                download.done = 0;
                download.total = None;
            }
        });
    }

    fn progress(&self, p: Progress) {
        self.state.send_modify(|state| {
            if let Some(download) = state {
                download.done = p.done;
                download.total = p.total;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 画面が読むワイヤの形（`types.ts` の `LocalDownload` / `LocalModelTrash` / `LocalDownloadStart`）。
    #[test]
    fn the_wire_shape_the_screen_reads_is_frozen() {
        let download = LocalDownload {
            model: Some(LocalModelRef { repo: "o/n".into(), file: "m.gguf".into() }),
            step: DownloadStep::Model,
            state: DownloadState::Failed,
            done: 1,
            total: Some(2),
            failure: Some(DownloadFailure::from_fetch(&FetchError::NoSpace { need: 9, available: 3 })),
        };
        assert_eq!(
            serde_json::to_value(&download).unwrap(),
            serde_json::json!({
                "model": { "repo": "o/n", "file": "m.gguf" },
                "step": "model", "state": "failed", "done": 1, "total": 2,
                "failure": { "reason": "no_space", "status": null, "need": 9, "available": 3, "detail": null }
            })
        );
        assert_eq!(serde_json::to_value(StartOutcome::BadName).unwrap(), "bad_name");
        assert_eq!(
            serde_json::to_value(TrashOutcome::Failed { detail: "x".into() }).unwrap(),
            serde_json::json!({ "outcome": "failed", "detail": "x" })
        );
        assert_eq!(
            serde_json::to_value(TrashOutcome::InUse).unwrap(),
            serde_json::json!({ "outcome": "in_use" })
        );
    }
}
