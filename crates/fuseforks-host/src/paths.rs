//! 村とその棚の置き場（Spec 64 D2）。
//!
//! **村の場所は `data_dir` から導く 1 通りだけ。** 欄を 2 つ持つと、将来どちらかを
//! 別に指したくなったときに 2 つが食い違う形が生まれる。GUI は Tauri の
//! `app_data_dir()` を渡し（Windows は `%APPDATA%\jp.outcasts.fuseforks`）、
//! `fuseforks-cli` は `--data-dir` を必須で受ける（既定値を持たない）。
//!
//! 棚（`mcp_server.json` / `pricing.json` / `probe_approvals.json` / `jev.json`）は
//! `data_dir` 直下、村（`world.json` / `sessions.redb` / `agents/` / …）は
//! `data_dir/workspace`。**村を配っても扉は開かず・承認は付いてこず・単価の取得先も
//! 付いてこない**のは、この 2 層の置き場で成立している。

use std::path::{Path, PathBuf};

/// 村とその棚の置き場。
#[derive(Debug, Clone)]
pub struct HostPaths {
    data_dir: PathBuf,
    /// 端末に留める大きな棚（Spec 86 D2 — ローカル LLM のモデルと推論サーバー）。GUI は Tauri の
    /// `app_local_data_dir()`（Windows は `%LOCALAPPDATA%`。移動プロファイルで同期されない）を渡す。
    /// **`None` の起動ではローカルのモデルを使えない**（`fuseforks-cli` — 起動前検査が先に拒む）。
    local_data_dir: Option<PathBuf>,
}

impl HostPaths {
    /// `data_dir`（端末ごとの棚のルート）から作る。
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            local_data_dir: None,
        }
    }

    /// 端末に留める大きな棚の置き場を足す（Spec 86。GUI だけが呼ぶ）。
    pub fn with_local_data_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.local_data_dir = Some(dir.into());
        self
    }

    /// 端末に留める大きな棚（無ければ `None`）。
    pub fn local_data_dir(&self) -> Option<&Path> {
        self.local_data_dir.as_deref()
    }

    /// 端末ごとの棚のルート。
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// 村のルート。**常に `data_dir/workspace`**。
    pub fn workspace(&self) -> PathBuf {
        self.data_dir.join(WORKSPACE_DIR)
    }
}

/// `data_dir` の中の村のフォルダ名。Spec 65 の `bake` が写しを組むときに同じ綴りを読む。
pub const WORKSPACE_DIR: &str = "workspace";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_workspace_is_always_under_the_data_dir() {
        let paths = HostPaths::new("/tmp/fuseforks-data");
        assert_eq!(paths.data_dir(), Path::new("/tmp/fuseforks-data"));
        assert_eq!(
            paths.workspace(),
            Path::new("/tmp/fuseforks-data").join("workspace")
        );
    }
}
