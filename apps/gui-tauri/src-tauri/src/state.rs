//! アプリ状態の組み立てと、コアイベントの Tauri への中継。
//!
//! この層の役割は 2 つだけ:
//! 1. Tauri にしか無い 2 つ（データの置き場と版）を [`build_host`] へ渡して
//!    [`Host`] を起こす
//! 2. `broadcast` で流れてくる [`CoreEvent`] をウィンドウへ転送する
//!
//! ここが **fuseforks-host と Tauri の唯一の接点**であり、ホスト側もコア側も
//! Tauri を知らない。組み立ての配線（同梱ツール・扉・前判定の承認・Jev・単価表の
//! 取得元）は `fuseforks-host` の `boot.rs` が 1 実装で持つ（Spec 64 P1）。

use std::sync::Arc;

use fuseforks_core::{CoreEvent, Orchestrator};
use fuseforks_host::{build_host, Host, HostBootOptions, HostError, HostPaths, LockError};
use tauri::{AppHandle, Emitter, Manager};

/// フロントエンドが購読するイベント名。
pub const CORE_EVENT: &str = "core://event";

/// 起動の失敗の印のうち、村を別のプロセスが開いているもの（Spec 64 D3）。
///
/// 画面はこの印で「別のプロセスが開いています」の文言（ja / en）を選ぶ。
/// ホストは村の言語を知らない（言語は `world.json` に住み、ロックはそれを読む前に
/// 取る）ので、文言は画面側の辞書が持つ。
pub const VILLAGE_LOCKED: &str = "VILLAGE_LOCKED";

/// Tauri の管理状態。
pub struct AppState {
    /// 開いた村（組み立て済みの部品の束）。IPC はここを読む。
    pub host: Host,
}

/// バックグラウンド初期化の失敗理由。
///
/// [`AppState`] は初期化が**成功するまで manage されない**ため、失敗を運ぶ器が
/// 別に要る。こちらは起動直後（初期化の開始前）に manage しておき、
/// `boot_status` コマンドが「まだか・失敗したか」を常に答えられるようにする。
#[derive(Default)]
pub struct BootError(pub std::sync::Mutex<Option<BootFailure>>);

/// 失敗の中身。
#[derive(Debug, Clone)]
pub struct BootFailure {
    /// 画面が文言を選ぶための印。今は [`VILLAGE_LOCKED`] だけで、他は `None`
    /// （画面は原文を出す）。
    pub code: Option<&'static str>,
    /// 原文（`to_string()`）。
    pub message: String,
}

impl BootFailure {
    /// 組み立ての失敗を覆いの材料へ。**印を付けるのは村のロックだけ。**
    fn from_host(err: &HostError) -> Self {
        let code = match err {
            HostError::Lock(LockError::Held { .. }) => Some(VILLAGE_LOCKED),
            _ => None,
        };
        Self {
            code,
            message: err.to_string(),
        }
    }
}

/// アプリ起動時に村を組み立てる。
///
/// **GUI が渡すのは Tauri にしか無いものだけ** — データの置き場（`app_data_dir`）と
/// 版（`package_info`。CI がタグから書き換える側）。残りは `build_host` が決める。
///
/// # Errors
/// データの置き場を解決・作成できない場合、別のプロセスが同じ村を開いている場合
/// （[`VILLAGE_LOCKED`] の印つき）、または保存済み `world.json` が壊れている場合。
pub async fn build_state(app: &AppHandle) -> Result<AppState, BootFailure> {
    let data_dir = app.path().app_data_dir().map_err(|err| BootFailure {
        code: None,
        message: err.to_string(),
    })?;
    // GUI は常に keyring・予定を回す・扉を設定どおりに開く（ヘッドレスの `ask` /
    // `check` だけがそれぞれを外す）。
    // 端末に留める大きな棚（Spec 86 D2 — ローカル LLM のモデルと推論サーバー）。Windows は `%LOCALAPPDATA%`
    // （移動プロファイルで同期されない）。macOS / Linux は `app_data_dir` と同じ場所。
    let local_data_dir = app.path().app_local_data_dir().map_err(|err| BootFailure {
        code: None,
        message: err.to_string(),
    })?;
    let host = build_host(
        &HostPaths::new(data_dir).with_local_data_dir(local_data_dir),
        HostBootOptions::gui(app.package_info().version.to_string()),
    )
    .await
    .map_err(|err| BootFailure::from_host(&err))?;
    Ok(AppState { host })
}

/// コアイベントをウィンドウへ中継するタスクを起こす。
///
/// `broadcast` の取りこぼし（`Lagged`）では購読を打ち切らない。UI の描画が
/// 一時的に遅れただけで、以後すべてのイベントが届かなくなるほうが害が大きい。
/// 取りこぼした事実は残さないが、後続のイベントで状態は追いつく
/// （スナップショットは常にコア側が真実なので、UI は次の更新で正しくなる）。
pub fn spawn_event_bridge(app: AppHandle, orchestrator: Arc<Orchestrator>) {
    tauri::async_runtime::spawn(async move {
        let mut rx = orchestrator.subscribe();
        loop {
            match rx.recv().await {
                Ok(event) => {
                    let _ = app.emit(CORE_EVENT, &event);
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

/// ローカルのモデルの取得の進み（Spec 86 P2）。画面が購読する名前（`useLocalModels.ts` と同じ — 走査テストが突き合わせる）。
pub const LOCAL_DOWNLOAD_EVENT: &str = "local-llm://download";

/// 取得の進みと結末をウィンドウへ中継する。**`watch` は最後の値だけを運ぶ**ので、画面が遅れても溜まらず、
/// 結末は必ず届く。画面を閉じても取得は続く（状態はホストが持つ）。
pub fn spawn_local_download_bridge(app: AppHandle, models: &fuseforks_host::local_llm::manage::LocalModels) {
    let mut rx = models.watch();
    tauri::async_runtime::spawn(async move {
        while rx.changed().await.is_ok() {
            let download = rx.borrow_and_update().clone();
            let _ = app.emit(LOCAL_DOWNLOAD_EVENT, &download);
        }
    });
}

/// 型推論のためだけに使う。[`CoreEvent`] が `Serialize` であることをこの層で固定する。
const _: fn() = || {
    fn assert_serialize<T: serde::Serialize>() {}
    assert_serialize::<CoreEvent>();
};
