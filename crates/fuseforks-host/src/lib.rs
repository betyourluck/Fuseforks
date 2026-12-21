//! Fuseforks のホスト層 — 村を開いて組み立て、閉じる（Spec 64）。
//!
//! **Tauri を知らない。** GUI（`apps/gui-tauri`）と実行ファイル `fuseforks-cli` の
//! 両方がここを呼ぶ。GUI 層に残るのは Tauri の Builder・IPC の受け口・イベントの
//! 橋だけで、組み立ての配線（同梱ツールの登録・扉・前判定の承認・Jev・単価表の
//! 取得元）は 1 実装をここに置く。
//!
//! 棚（`mcp_server.json` / `pricing.json` / `probe_approvals.json` / `jev.json` / `image_gen.json`）は
//! **workspace の外**（`data_dir` 直下）に住む — 村を配っても扉は開かず、承認も
//! 単価の取得先も付いてこない、を置き場で成立させている。

pub mod bake;
pub mod boot;
pub mod env_file;
pub mod image_gen_settings;
pub mod jev_settings;
pub mod local_llm;
pub mod lock;
// 結合テスト（tests/mcp_server_wire.rs）から合鍵の層を組み立てるため公開する。
// **公開しているのは扉の部品であって、扉そのものではない。**
pub mod mcp_oauth_flow;
pub mod mcp_server;
pub mod paths;
pub mod preflight;
pub mod pricing_source;
pub mod probe_approvals;
mod settings_file;

pub use boot::{build_host, secret_store, Host, HostBootOptions, HostError, SecretSource};
pub use lock::{LockError, VillageLock, LOCK_FILE};
pub use paths::HostPaths;
pub use preflight::{
    preflight, village_mcp_secret_refs, PreflightError, PreflightReport, PreflightRequest, StartSpec,
};
