//! ローカルのモデルのサーバー（Spec 86 D5・契約 8〜14）。コアの [`LocalModelHost`] を実装する。
//!
//! - **モデル 1 つにサーバー 1 つ**。使う個体の呼び出し（と接続テスト）で起こし、使う個体が 0 になったら
//!   [`LocalServers::retain`] で止め、アプリの終了で [`LocalServers::stop_all`] が必ず止める。Windows では
//!   ジョブオブジェクトの `KILL_ON_JOB_CLOSE` で、アプリが落ちても木ごと止まる（`command-group` の
//!   `kill_on_drop`）。Unix にはこの仕組みが無く、落ちたときはサーバーが残りうる
//! - **子プロセスの環境は閉じる**（契約 8 — `llama-server` は 167 個の環境変数を引数として読み、
//!   `LLAMA_ARG_TOOLS` はシェル実行を含む組み込みツールを有効にする）。渡すのは Windows の `SystemRoot` /
//!   `windir` / `TEMP` / `TMP`（無いと Winsock が bind に失敗する — P0 実測）と鍵の `LLAMA_API_KEY` だけ
//! - **引数は閉じた並び**（契約 9）。`--offline` と `--cors-origins localhost` を必ず付ける
//! - **鍵は起こすたびの乱数**。メモリの表にだけ置き、ディスク・コマンド行・ログに出さない（契約 10）
//! - **ポートは起こす直前に選んで渡し**、bind に失敗して終わったときだけ選び直す（3 回まで — 契約 11）
//! - **起動の待ちは鍵なしの `/health` が 200 を返すまで**、上限 120 秒（契約 12）
//! - **GPU は llama.cpp に任せる**（契約 21〜24）。設定で切ったときだけ `--device none`。GPU で準備の前に終わったら
//!   CPU で 1 回だけ起こし直し、動いたらそのモデルはアプリの終了か設定の切り替えまで GPU を試さない
//! - **答えている途中のサーバーは止めない**（契約 27）。別のコンテキスト長・GPU の設定で起こし直すときと、使う個体が
//!   居なくなって止めるときは、要求が持つ印（[`LocalConnection::lease`]）が全部落ちるのを待つ。**アプリの終了だけは
//!   待たない** — 答えている途中でも、起こしている途中でも止める
//! - 落ちていたら次の呼び出しで 1 回だけ起こし直す。起こせなければその呼び出しは理由つきで失敗する（契約 13）
//! - 標準出力と標準エラーは `server.log` へ（`fuseforks.log` に流さない）。起動できなかった理由はその
//!   ログの末尾から読む（`error while loading shared libraries: X` → `missing_library`）

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use command_group::{AsyncCommandGroup, AsyncGroupChild};
use fuseforks_core::llm::local::{
    LocalConnection, LocalEndpoint, LocalModelHost, LocalModelReason, LocalModelUnavailable,
};
use fuseforks_core::LocalModelRef;
use serde::Serialize;
use tokio_util::sync::CancellationToken;

use super::settings::LocalLlmSettings;
use super::{runtime, LocalLlmPaths};

/// 起動の待ちの上限（契約 12）。P0 実測は 1〜15 秒で、最初の読み込みと遅いディスクを見込んだ値。
pub const READY_TIMEOUT: Duration = Duration::from_secs(120);

/// bind に失敗したときに選び直す回数（契約 11）。
const BIND_ATTEMPTS: usize = 3;

/// `server.log` の上限（`fuseforks.log` と同じ 8 MB）。
const MAX_SERVER_LOG_BYTES: u64 = 8 * 1024 * 1024;

/// 子へ渡す環境変数（Windows）。鍵は別に足す。
#[cfg(windows)]
const BASE_ENV: &[&str] = &["SystemRoot", "windir", "TEMP", "TMP"];
/// 子へ渡す環境変数（Unix）。P0 実測で `env -i` でも起動した。
#[cfg(not(windows))]
const BASE_ENV: &[&str] = &[];

/// 鍵の環境変数名（`llama-server --help` の `(env: LLAMA_API_KEY)`。P0 実測）。
const KEY_ENV: &str = "LLAMA_API_KEY";

/// 何を起こすか。本番は `program = None`（固定した版の `llama-server`）。
#[derive(Debug, Clone)]
pub struct ServerOptions {
    /// 結合テストの偽のサーバー（実行ファイルと、その前に置く引数）。**本番の組み立てはこの値を作らない。**
    pub program: Option<(PathBuf, Vec<OsString>)>,
    /// 起動の待ちの上限。
    pub ready_timeout: Duration,
}

impl Default for ServerOptions {
    fn default() -> Self {
        Self {
            program: None,
            ready_timeout: READY_TIMEOUT,
        }
    }
}

struct Running {
    child: AsyncGroupChild,
    endpoint: LocalEndpoint,
    context_length: u32,
    port: u16,
    /// `--device none` で起こしたか。
    cpu_only: bool,
    placement: Placement,
    /// 答えている途中の要求が読みの錠を持つ。書きの錠が取れたら、誰も使っていない。
    gate: Arc<tokio::sync::RwLock<()>>,
}

impl Running {
    /// 入口と使っている印。止める側が待っていれば `None`（先に通す）。
    fn connect(&self) -> Option<LocalConnection> {
        let lease = Arc::clone(&self.gate).try_read_owned().ok()?;
        Some(LocalConnection { endpoint: self.endpoint.clone(), lease: Box::new(lease) })
    }
}

/// モデルをどこで動かしているか（契約 24。**表示にだけ使う** — この値で動作を変えない）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "device", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum Placement {
    /// GPU。`layers < total` なら載りきっておらず、残りの層を CPU が受け持つ（出力が大きく遅くなる）。
    /// コンテキスト長が大きすぎると、`layers` が 0 か 1 で記憶もまるごと CPU にある形になる。
    Gpu {
        /// GPU に載った層。
        layers: u32,
        /// 全部の層。
        total: u32,
    },
    /// CPU だけ。
    Cpu {
        /// GPU で起こせなかったので CPU で起こし直した（契約 23）。
        fell_back: bool,
    },
    /// ログから読めなかった。
    Unknown,
}

impl Placement {
    /// 計器の `gpu_layers=`。装置の名前は書かない。
    fn label(self) -> String {
        match self {
            Self::Gpu { layers, total } => format!("{layers}/{total}"),
            Self::Cpu { .. } => "cpu".to_owned(),
            Self::Unknown => "-".to_owned(),
        }
    }
}

/// GPU を使うかの、いまの状態。
struct GpuState {
    settings: LocalLlmSettings,
    /// `settings.json` が読めなかった理由（読めなければ既定で動き、書き戻さない）。
    error: Option<String>,
    /// GPU で起こせなかったモデル（契約 23。アプリの終了か設定の切り替えまで）。
    failed: HashSet<LocalModelRef>,
}

/// モデルごとのサーバー。
pub struct LocalServers {
    paths: LocalLlmPaths,
    opts: ServerOptions,
    /// 起こすのも止めるのもこの 1 本で直列にする（同じモデルを 2 つ起こさない）。**起こしている間は持ち続け、
    /// 答え終わるのを待つ間は持たない**（持つと、ほかのモデルの呼び出しとアプリの終了まで待たされる）。
    servers: tokio::sync::Mutex<HashMap<LocalModelRef, Running>>,
    gpu: std::sync::Mutex<GpuState>,
    /// アプリの終了が始まった。待っている呼び出しを切り上げ、以後は起こさない。
    closed: CancellationToken,
}

/// 起こせなかった理由（内側）。bind の失敗は選び直し、準備の前に終わった形は CPU で起こし直す。
enum StartFailure {
    Bind,
    Crashed(LocalModelUnavailable),
    Unavailable(LocalModelUnavailable),
}

impl LocalServers {
    /// 置き場と起こし方から作る。まだ何も起こさない。
    pub fn new(paths: LocalLlmPaths, opts: ServerOptions) -> Self {
        let (settings, error) = match LocalLlmSettings::load(&paths) {
            Ok(settings) => (settings, None),
            Err(why) => (LocalLlmSettings::default(), Some(why)),
        };
        Self {
            paths,
            opts,
            servers: tokio::sync::Mutex::new(HashMap::new()),
            gpu: std::sync::Mutex::new(GpuState { settings, error, failed: HashSet::new() }),
            closed: CancellationToken::new(),
        }
    }

    fn gpu(&self) -> std::sync::MutexGuard<'_, GpuState> {
        self.gpu.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// GPU を使う設定か。
    pub fn use_gpu(&self) -> bool {
        self.gpu().settings.use_gpu
    }

    /// `settings.json` が読めなかった理由。
    pub fn settings_error(&self) -> Option<String> {
        self.gpu().error.clone()
    }

    /// GPU を使うかを変えて保存する。**動いているサーバーは止めない** — 次の呼び出しで起こし直す（答えている途中の
    /// 要求を切らない）。GPU で起こせなかった印もここで消える（もう一度試す唯一の操作 — 契約 23）。
    ///
    /// # Errors
    /// 設定が読めなかった（書き戻さない）・書けない場合（理由の文）。
    pub fn set_use_gpu(&self, use_gpu: bool) -> Result<(), String> {
        let mut gpu = self.gpu();
        if let Some(why) = &gpu.error {
            return Err(why.clone());
        }
        let settings = LocalLlmSettings { use_gpu };
        settings.save(&self.paths).map_err(|err| err.to_string())?;
        gpu.settings = settings;
        gpu.failed.clear();
        Ok(())
    }

    /// このモデルを `--device none` で起こすか。
    fn wants_cpu(&self, model: &LocalModelRef) -> bool {
        let gpu = self.gpu();
        !gpu.settings.use_gpu || gpu.failed.contains(model)
    }

    /// ほかの版の配布物を消す（契約 21）。**サーバーが 1 つでも動いていれば何もしない** — 錠を持ったまま見て消すので、
    /// 消している間に起きることも無い。
    pub async fn sweep_runtimes(&self, asset: &runtime::RuntimeAsset) {
        let servers = self.servers.lock().await;
        if servers.is_empty() {
            runtime::sweep_old(&self.paths, asset);
        }
    }

    /// 置き場。
    pub fn paths(&self) -> &LocalLlmPaths {
        &self.paths
    }

    /// いま動いているモデル。
    pub async fn running(&self) -> Vec<LocalModelRef> {
        let mut servers = self.servers.lock().await;
        let mut out: Vec<_> = servers
            .iter_mut()
            .filter_map(|(m, r)| matches!(r.child.try_wait(), Ok(None)).then_some((m, r)))
            .map(|(m, _)| m.clone())
            .collect();
        out.sort();
        out
    }

    /// いま動いているモデルと、どこで動いているか（待たない）。**起こしている間（最大 120 秒）は錠が塞がるので、
    /// そのときは空を返す** — 画面の一覧がサーバーの起動を待って固まらないようにする。
    pub fn running_now(&self) -> HashMap<LocalModelRef, Placement> {
        let Ok(mut servers) = self.servers.try_lock() else { return HashMap::new() };
        servers
            .iter_mut()
            .filter_map(|(m, r)| matches!(r.child.try_wait(), Ok(None)).then(|| (m.clone(), r.placement)))
            .collect()
    }

    /// そのモデルのサーバーを**今すぐ**止める（モデルを消す前。使っている個体が居ないことは呼び手が見ている）。
    pub async fn stop(&self, model: &LocalModelRef) {
        let running = self.servers.lock().await.remove(model);
        if let Some(running) = running {
            shut(model, running).await;
        }
    }

    /// 使っているモデル以外のサーバーを止める（使う個体が 0 になったら止める — D5）。**答えている途中のもの
    /// （接続テスト・下書きの補助）は止めずに残し、残っていれば `false`** — 呼び手が後でもう一度呼ぶ。ここで
    /// 待たないのは、待つ間にまた使われ始めたら止めてはいけないため。
    #[must_use = "false なら、答え終わった後にもう一度呼ぶ"]
    pub async fn retain(&self, in_use: &HashSet<LocalModelRef>) -> bool {
        let mut servers = self.servers.lock().await;
        let unused: Vec<_> = servers.keys().filter(|m| !in_use.contains(*m)).cloned().collect();
        let mut done = true;
        for model in unused {
            // 新しい要求が印を取るのも `servers` の錠の中なので、いま空いていれば止めるまで空いている。
            if servers.get(&model).is_some_and(|r| r.gate.try_write().is_err()) {
                done = false;
            } else if let Some(running) = servers.remove(&model) {
                shut(&model, running).await;
            }
        }
        done
    }

    /// 印が全部落ちるのを待って、そのサーバーを止める。
    async fn shut_when_idle(&self, model: &LocalModelRef, gate: &Arc<tokio::sync::RwLock<()>>) {
        let _idle = gate.write().await;
        let mut servers = self.servers.lock().await;
        // 待つ間に、ほかの呼び出しが止めて起こし直していることがある。
        if servers.get(model).is_some_and(|r| Arc::ptr_eq(&r.gate, gate))
            && let Some(running) = servers.remove(model)
        {
            shut(model, running).await;
        }
    }

    /// 全部止め、以後は起こさない（アプリの終了 — 契約 13）。**答えている途中の要求も、起こしている途中も待たない。**
    pub async fn stop_all(&self) {
        // 起こしている途中の呼び出しは、錠と子プロセスごと落ちる（`kill_on_drop`）。
        self.closed.cancel();
        let all: Vec<(LocalModelRef, Running)> = self.servers.lock().await.drain().collect();
        for (model, running) in all {
            shut(&model, running).await;
        }
    }

    fn program(&self) -> Result<(PathBuf, Vec<OsString>), LocalModelUnavailable> {
        if let Some(program) = &self.opts.program {
            return Ok(program.clone());
        }
        let Some(asset) = runtime::current() else {
            return Err(LocalModelUnavailable::new(
                LocalModelReason::MissingRuntime,
                "この OS / アーキテクチャ向けの推論サーバーはありません",
            ));
        };
        let exe = runtime::server_exe(&self.paths, &asset);
        if !exe.is_file() {
            return Err(LocalModelUnavailable::new(
                LocalModelReason::MissingRuntime,
                format!("推論サーバー（llama.cpp {}）をまだ取得していません", asset.version),
            ));
        }
        Ok((exe, Vec::new()))
    }

    async fn start(&self, model: &LocalModelRef, context_length: u32) -> Result<Running, LocalModelUnavailable> {
        let (program, prefix) = self.program()?;
        let model_path = self
            .paths
            .model_file(model)
            .map_err(|why| LocalModelUnavailable::new(LocalModelReason::MissingModel, why))?;
        if !model_path.is_file() {
            return Err(LocalModelUnavailable::new(
                LocalModelReason::MissingModel,
                "この端末にモデルのファイルがありません",
            ));
        }
        let cpu_only = self.wants_cpu(model);
        let launch = Launch { program: &program, prefix: &prefix, model_path: &model_path, context_length };
        match self.start_on(model, &launch, cpu_only).await {
            Err(StartFailure::Crashed(_)) if !cpu_only => {}
            other => {
                let mut running = other.map_err(StartFailure::into_unavailable)?;
                // 前に GPU で落ちたモデルは、起こし直した 2 回目以降もその印を出し続ける。
                let gpu = self.gpu();
                if cpu_only && gpu.settings.use_gpu && gpu.failed.contains(model) {
                    running.placement = Placement::Cpu { fell_back: true };
                }
                return Ok(running);
            }
        }
        // GPU で準備の前に終わった（ドライバーとの相性・メモリの不足）。CPU で 1 回だけ起こし直す（契約 23）。
        fuseforks_core::note!("local llm server: model={} event=gpu_fallback", model.label());
        let mut running = self
            .start_on(model, &launch, true)
            .await
            .map_err(StartFailure::into_unavailable)?;
        // CPU では動いた = 落ちた理由は GPU の側。印を付けるのはここだけ（モデルのファイルが壊れていれば CPU でも落ちる）。
        self.gpu().failed.insert(model.clone());
        running.placement = Placement::Cpu { fell_back: true };
        Ok(running)
    }

    /// 決めた装置で起こす。bind の失敗だけはポートを選び直す。
    async fn start_on(
        &self,
        model: &LocalModelRef,
        launch: &Launch<'_>,
        cpu_only: bool,
    ) -> Result<Running, StartFailure> {
        for attempt in 1..=BIND_ATTEMPTS {
            match self.start_once(model, launch, cpu_only).await {
                Err(StartFailure::Bind) => {
                    fuseforks_core::note!(
                        "local llm server: model={} event=bind_retry attempt={attempt}",
                        model.label()
                    );
                }
                other => return other,
            }
        }
        Err(unavailable(
            LocalModelReason::StartFailed,
            format!("ポートの確保に {BIND_ATTEMPTS} 回失敗しました"),
        ))
    }

    async fn start_once(
        &self,
        model: &LocalModelRef,
        launch: &Launch<'_>,
        cpu_only: bool,
    ) -> Result<Running, StartFailure> {
        let &Launch { program, prefix, model_path, context_length } = launch;
        let port = free_port().map_err(|err| unavailable(LocalModelReason::StartFailed, err))?;
        let key = new_key();
        let log_path = self.paths.server_log();
        if let Some(dir) = log_path.parent() {
            std::fs::create_dir_all(dir).map_err(|err| unavailable(LocalModelReason::StartFailed, err))?;
        }
        let log = open_server_log(&log_path)
            .map_err(|err| unavailable(LocalModelReason::StartFailed, err))?;
        let log_start = log.metadata().map(|m| m.len()).unwrap_or(0);
        let log_err = log
            .try_clone()
            .map_err(|err| unavailable(LocalModelReason::StartFailed, err))?;

        let mut cmd = tokio::process::Command::new(program);
        cmd.args(prefix);
        cmd.args(server_args(model_path, port, context_length, cpu_only));
        cmd.env_clear();
        for name in BASE_ENV {
            if let Some(value) = std::env::var_os(name) {
                cmd.env(name, value);
            }
        }
        cmd.env(KEY_ENV, &key);
        if let Some(dir) = program.parent() {
            cmd.current_dir(dir);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::from(log))
            .stderr(Stdio::from(log_err));
        let mut group = cmd.group();
        group.kill_on_drop(true);
        #[cfg(windows)]
        {
            // GUI から起こすとコンソールの窓が出る（mcp.rs の stdio サーバーと同じ手当て）。
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            group.creation_flags(CREATE_NO_WINDOW);
        }
        let started = Instant::now();
        let mut child = group
            .spawn()
            .map_err(|err| unavailable(LocalModelReason::StartFailed, err))?;
        fuseforks_core::note!(
            "local llm server: model={} event=start port={port} ms=0",
            model.label()
        );

        let health = health_client();
        let root = format!("http://127.0.0.1:{port}");
        loop {
            if let Ok(Some(_)) = child.try_wait() {
                let tail = read_log_tail(&log_path, log_start);
                let failure = classify_exit(&tail);
                fuseforks_core::note!(
                    "local llm server: model={} event=crash port={port} ms={}",
                    model.label(),
                    started.elapsed().as_millis()
                );
                return Err(failure);
            }
            if is_our_server(&health, &root, &key).await {
                let placement = read_placement(&log_path, log_start);
                fuseforks_core::note!(
                    "local llm server: model={} event=ready port={port} ms={} gpu_layers={}",
                    model.label(),
                    started.elapsed().as_millis(),
                    placement.label()
                );
                return Ok(Running {
                    child,
                    endpoint: LocalEndpoint {
                        base_url: format!("http://127.0.0.1:{port}/v1"),
                        api_key: key,
                    },
                    context_length,
                    port,
                    cpu_only,
                    placement,
                    gate: Arc::default(),
                });
            }
            if started.elapsed() >= self.opts.ready_timeout {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err(unavailable(
                    LocalModelReason::StartFailed,
                    format!("{} 秒以内に準備ができませんでした", self.opts.ready_timeout.as_secs()),
                ));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

#[async_trait]
impl LocalModelHost for LocalServers {
    async fn endpoint(
        &self,
        model: &LocalModelRef,
        context_length: u32,
    ) -> Result<LocalConnection, LocalModelUnavailable> {
        tokio::select! {
            biased;
            () = self.closed.cancelled() => Err(LocalModelUnavailable::new(
                LocalModelReason::NotRunning,
                "アプリを終了しています",
            )),
            connection = self.connect(model, context_length) => connection,
        }
    }
}

impl LocalServers {
    /// 動いていれば印を取って返し、違う設定で動いていれば空くのを待って起こし直し、無ければ起こす。
    /// **どの待ちで落とされても安全** — 起こしかけの子は `kill_on_drop` で止まり、錠と印は落ちる。
    async fn connect(
        &self,
        model: &LocalModelRef,
        context_length: u32,
    ) -> Result<LocalConnection, LocalModelUnavailable> {
        loop {
            let mut servers = self.servers.lock().await;
            let cpu_only = self.wants_cpu(model);
            if let Some(running) = servers.get_mut(model) {
                if !matches!(running.child.try_wait(), Ok(None)) {
                    // 落ちていた。この呼び出しで 1 回だけ起こし直す（契約 13）。
                    fuseforks_core::note!(
                        "local llm server: model={} event=crash port={} ms=0",
                        model.label(),
                        running.port
                    );
                    servers.remove(model);
                } else {
                    let gate = Arc::clone(&running.gate);
                    if running.context_length == context_length && running.cpu_only == cpu_only {
                        if let Some(connection) = running.connect() {
                            return Ok(connection);
                        }
                        // 別の設定で使いたい呼び出しが待っている。先に通してから見直す。
                        drop(servers);
                        drop(gate.read().await);
                    } else {
                        // 別のコンテキスト長で使う・GPU の設定が変わった（どちらも起動時にしか決められない）。
                        drop(servers);
                        self.shut_when_idle(model, &gate).await;
                    }
                    continue;
                }
            }
            let running = self.start(model, context_length).await?;
            // 起こしたばかりで、錠もまだ手放していない — 止める側は居ない。
            let connection = running.connect().ok_or_else(|| {
                LocalModelUnavailable::new(LocalModelReason::StartFailed, "起こしたサーバーの印を取れませんでした")
            })?;
            servers.insert(model.clone(), running);
            return Ok(connection);
        }
    }
}

/// 起こし方のうち、起こし直しても変わらないもの。
struct Launch<'a> {
    program: &'a Path,
    prefix: &'a [OsString],
    model_path: &'a Path,
    context_length: u32,
}

/// 閉じた引数の並び（契約 9）。`-lv 4` は GPU に載った層の行を出すため（契約 24）、`-ctk` / `-ctv` は会話の記憶を
/// 約半分にして GPU に載せるため（Spec 87 D4 — 載りきらないと出力が 1/10 になる）。`--tools` / `--ui-mcp-proxy` / `--path` / `-hf` / `-mu` / `--models-dir` /
/// `--api-key` は渡さない（鍵は環境変数で渡す — コマンド行はプロセスの一覧から読める）。
pub fn server_args(model_path: &Path, port: u16, context_length: u32, cpu_only: bool) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec!["-m".into(), model_path.as_os_str().to_owned()];
    for arg in [
        "--host",
        "127.0.0.1",
        "--port",
        &port.to_string(),
        "--offline",
        "-c",
        &context_length.to_string(),
        "-np",
        "1",
        "--jinja",
        "--cors-origins",
        "localhost",
        "-lv",
        "4",
        "-ctk",
        "q8_0",
        "-ctv",
        "q8_0",
    ] {
        args.push(arg.into());
    }
    if cpu_only {
        args.push("--device".into());
        args.push("none".into());
    }
    args
}

async fn shut(model: &LocalModelRef, mut running: Running) {
    let _ = running.child.kill().await;
    let _ = running.child.wait().await;
    fuseforks_core::note!(
        "local llm server: model={} event=stop port={} ms=0",
        model.label(),
        running.port
    );
}

impl StartFailure {
    fn into_unavailable(self) -> LocalModelUnavailable {
        match self {
            Self::Crashed(err) | Self::Unavailable(err) => err,
            // `start_on` が選び直しきって別の値に替えるので、ここへは来ない。
            Self::Bind => LocalModelUnavailable::new(LocalModelReason::StartFailed, "ポートを確保できませんでした"),
        }
    }
}

fn unavailable(reason: LocalModelReason, detail: impl std::fmt::Display) -> StartFailure {
    StartFailure::Unavailable(LocalModelUnavailable::new(reason, detail.to_string()))
}

/// 127.0.0.1 の空きポート。選んだ直後に手放すので、起こすまでの間に取られうる（bind に失敗したら選び直す）。
fn free_port() -> std::io::Result<u16> {
    let socket = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    Ok(socket.local_addr()?.port())
}

/// 起こすたびの鍵。UUID v4 を 2 つ（244 bit の乱数。扉の合鍵と同じ源）。
fn new_key() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// そのポートで答えているのが、いま起こした自分のサーバーで、準備も終わっているか（契約 12）。
///
/// `/health` は鍵なしで誰にでも答えるので、それだけでは**同じポートを取ったほかのプログラム**と見分けられない
/// （`free_port` は選んだポートをすぐ手放す。`failures.md` #166）。取り違えると依頼文が相手へ渡るので、起動ごとの鍵が
/// 通り、**かつ鍵なしは断られる**ことまで見る（何にでも 200 を返す相手は、鍵が通るだけでは落とせない）。
/// 違えば準備中と同じに扱う — ポートを取られた自分の子は bind の失敗で終わり、呼び手がポートを選び直す。
async fn is_our_server(client: &reqwest::Client, root: &str, key: &str) -> bool {
    let ok = |sent: reqwest::Result<reqwest::Response>| sent.is_ok_and(|resp| resp.status().is_success());
    if !ok(client.get(format!("{root}/health")).send().await) {
        return false;
    }
    let models = format!("{root}/v1/models");
    let without_key = client.get(&models).send().await;
    if !without_key.is_ok_and(|resp| resp.status() == reqwest::StatusCode::UNAUTHORIZED) {
        return false;
    }
    ok(client.get(&models).bearer_auth(key).send().await)
}

/// `/health` を叩くクライアント。**プロキシを通さない** — システムのプロキシ設定が 127.0.0.1 へ向かう要求を
/// プロキシへ送ると、要求が端末の外へ出る（契約 15）。
fn health_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap_or_default()
}

/// `server.log` を追記で開く。**上限を超えていたら空にしてから**使う — 追記だけだと、要求 1 本ごとに数百バイトずつ
/// 際限なく増える。見るのは起こすときだけ（書くのは子プロセスで、こちらは途中で切れない）。
fn open_server_log(path: &Path) -> std::io::Result<std::fs::File> {
    if std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_SERVER_LOG_BYTES) {
        std::fs::File::create(path)?;
    }
    std::fs::OpenOptions::new().create(true).append(true).open(path)
}

/// この起動で書かれた `server.log` の末尾（最大 16 KiB）。
fn read_log_tail(path: &Path, from: u64) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else { return String::new() };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let start = from.max(len.saturating_sub(16 * 1024));
    if file.seek(SeekFrom::Start(start)).is_err() {
        return String::new();
    }
    let mut buf = Vec::new();
    let _ = file.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

/// この起動のログから、どこで動いているかを読む（契約 24）。準備ができた直後に 1 回だけ呼ぶ。
fn read_placement(path: &Path, from: u64) -> Placement {
    use std::io::{Read, Seek, SeekFrom};
    // 起動 1 回で書くのは 25〜50 KB（実測）。上限は読みすぎの歯止め。
    const MAX: u64 = 1024 * 1024;
    let Ok(mut file) = std::fs::File::open(path) else { return Placement::Unknown };
    if file.seek(SeekFrom::Start(from)).is_err() {
        return Placement::Unknown;
    }
    let mut buf = Vec::new();
    let _ = file.take(MAX).read_to_end(&mut buf);
    parse_placement(&String::from_utf8_lossy(&buf))
}

/// `offloaded 29/37 layers to GPU` と `Vulkan0 KV buffer size = …` を読む。
///
/// **前者だけでは決めない** — GPU が 1 つも無くても `29/29` と書く（Vulkan の無い Linux で実測）。CPU とみなすのは、
/// 会話の記憶が CPU だけにあり、**かつ全部載ったと書いてある**とき。記憶が CPU だけでも層が欠けていれば、GPU はあるのに
/// 載らなかった形（コンテキスト長が大きすぎる。RTX 2080 SUPER で `1/33` を実測）なので、載りきっていないと伝える。
fn parse_placement(log: &str) -> Placement {
    let mut layers = None;
    let mut kv = None;
    for line in log.lines() {
        if let Some((_, rest)) = line.split_once("offloaded ")
            && let Some((count, _)) = rest.split_once(" layers to GPU")
            && let Some((on, total)) = count.split_once('/')
            && let (Ok(on), Ok(total)) = (on.trim().parse::<u32>(), total.trim().parse::<u32>())
        {
            layers = Some((on, total));
        }
        if let Some((head, _)) = line.split_once(" KV buffer size")
            && let Some(device) = head.split_whitespace().last()
        {
            kv = Some(kv.unwrap_or(false) || !device.starts_with("CPU"));
        }
    }
    match (kv, layers) {
        (Some(false), Some((layers, total))) if layers < total => Placement::Gpu { layers, total },
        (Some(false), _) => Placement::Cpu { fell_back: false },
        (Some(true), Some((layers, total))) => Placement::Gpu { layers, total },
        _ => Placement::Unknown,
    }
}

/// 終わった理由をログの末尾から読む。
fn classify_exit(tail: &str) -> StartFailure {
    if tail.contains("couldn't bind HTTP server socket") {
        return StartFailure::Bind;
    }
    if let Some(line) = tail
        .lines()
        .find(|l| l.contains("error while loading shared libraries"))
    {
        // `…: error while loading shared libraries: libgomp.so.1: cannot open shared object file: …`
        let name = line
            .split("error while loading shared libraries:")
            .nth(1)
            .and_then(|rest| rest.split(':').next())
            .map(str::trim)
            .unwrap_or("");
        return unavailable(LocalModelReason::MissingLibrary, name);
    }
    let last = tail
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("サーバーが準備の前に終わりました");
    StartFailure::Crashed(LocalModelUnavailable::new(
        LocalModelReason::StartFailed,
        last.chars().take(300).collect::<String>(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_log_starts_over_only_past_the_limit() {
        use std::io::Write;
        let path = std::env::temp_dir().join(format!("ff-server-log-{}", std::process::id()));
        std::fs::write(&path, b"old\n").unwrap();
        writeln!(open_server_log(&path).unwrap(), "new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"old\nnew\n", "上限までは追記");
        std::fs::File::create(&path).unwrap().set_len(MAX_SERVER_LOG_BYTES + 1).unwrap();
        writeln!(open_server_log(&path).unwrap(), "new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new\n", "超えたら空から");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_arguments_are_a_closed_list() {
        let args = |cpu_only| -> Vec<String> {
            server_args(Path::new("m.gguf"), 4321, 8192, cpu_only)
                .into_iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };
        let mut expected = vec![
            "-m", "m.gguf", "--host", "127.0.0.1", "--port", "4321", "--offline", "-c", "8192", "-np", "1", "--jinja",
            "--cors-origins", "localhost", "-lv", "4", "-ctk", "q8_0", "-ctv", "q8_0",
        ];
        assert_eq!(args(false), expected, "装置は指定しない（llama.cpp が見つけたものを使う）");
        expected.extend(["--device", "none"]);
        assert_eq!(args(true), expected);
        let args = args(true);
        for forbidden in ["--tools", "--ui-mcp-proxy", "--path", "-hf", "-mu", "--models-dir", "--api-key"] {
            assert!(!args.iter().any(|a| a == forbidden), "{forbidden}");
        }
    }

    #[test]
    fn exits_are_classified_from_the_log_tail() {
        assert!(matches!(
            classify_exit("0.00.1 E srv start: couldn't bind HTTP server socket, hostname: 127.0.0.1, port: 1"),
            StartFailure::Bind
        ));
        let StartFailure::Unavailable(err) = classify_exit(
            "./llama-server: error while loading shared libraries: libgomp.so.1: cannot open shared object file: No such file or directory\n",
        ) else {
            panic!("bind ではない")
        };
        assert_eq!(err.reason, LocalModelReason::MissingLibrary);
        assert_eq!(err.detail, "libgomp.so.1");
        let StartFailure::Crashed(err) = classify_exit("a\nllama_model_load: error loading model\n\n") else {
            panic!("CPU で起こし直す対象")
        };
        assert_eq!(err.reason, LocalModelReason::StartFailed);
        assert_eq!(err.detail, "llama_model_load: error loading model");
    }

    /// 行は本物の `server.log` から写した（b13557。GPU = 内蔵 GPU と RTX 2080 SUPER、CPU = Vulkan の無い Linux）。
    #[test]
    fn the_layer_line_alone_does_not_mean_gpu() {
        let offloaded = "0.00.848.363 I load_tensors: offloaded 28/37 layers to GPU\n";
        let on_gpu = "0.01.939.858 I llama_kv_cache:    Vulkan0 KV buffer size =  1792.00 MiB\n";
        let on_cpu = "0.05.844.110 I llama_kv_cache:        CPU KV buffer size =   238.00 MiB\n";
        let gpu = Placement::Gpu { layers: 28, total: 37 };
        assert_eq!(parse_placement(&format!("{offloaded}{on_gpu}")), gpu);
        assert_eq!(parse_placement(&format!("{offloaded}{on_cpu}{on_gpu}")), gpu, "一部だけ載ると両方の行が出る");
        assert_eq!(parse_placement(&format!("{offloaded}{on_gpu}{on_cpu}")), gpu, "順序に寄りかからない");
        let all = "0.00.900.091 I load_tensors: offloaded 33/33 layers to GPU\n";
        assert_eq!(
            parse_placement(&format!("{all}{on_cpu}")),
            Placement::Cpu { fell_back: false },
            "GPU が無くても、全部載ったと書く"
        );
        assert_eq!(parse_placement(offloaded), Placement::Unknown);
        assert_eq!(parse_placement(on_gpu), Placement::Unknown);
        assert_eq!(parse_placement(""), Placement::Unknown);
    }

    /// GPU があるのに、記憶がまるごと CPU へ回った形。RTX 2080 SUPER・9B・コンテキスト長 1,048,576 の実物の行
    /// （2026-12-22）。「CPU で動いています」では、コンテキスト長が原因だと分からない。
    #[test]
    fn a_context_too_large_for_the_gpu_is_not_reported_as_cpu() {
        let log = "0.02.958.895 I load_tensors: offloaded 1/33 layers to GPU\n\
                   0.02.958.899 I load_tensors:   CPU_Mapped model buffer size =  4123.03 MiB\n\
                   0.02.958.901 I load_tensors:      Vulkan0 model buffer size =   795.72 MiB\n\
                   0.05.781.944 I llama_kv_cache:        CPU KV buffer size = 17408.00 MiB\n";
        assert_eq!(parse_placement(log), Placement::Gpu { layers: 1, total: 33 });
    }

    /// 画面が読むワイヤの形。
    #[test]
    fn the_placement_wire_shape_is_frozen() {
        let json = |p: Placement| serde_json::to_value(p).unwrap();
        assert_eq!(json(Placement::Gpu { layers: 3, total: 4 }), serde_json::json!({ "device": "gpu", "layers": 3, "total": 4 }));
        assert_eq!(json(Placement::Cpu { fell_back: true }), serde_json::json!({ "device": "cpu", "fellBack": true }));
        assert_eq!(json(Placement::Unknown), serde_json::json!({ "device": "unknown" }));
    }

    #[test]
    fn keys_are_long_and_fresh() {
        let (a, b) = (new_key(), new_key());
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
    }
}
