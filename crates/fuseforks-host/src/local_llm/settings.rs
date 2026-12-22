//! ローカルのモデルの端末の設定（`local_llm/settings.json`。Spec 87・契約 22）。
//!
//! 村には入れない — GPU の有無とドライバーとの相性は端末の性質で、村を配った先では別の端末になる。

use serde::{Deserialize, Serialize};

use super::LocalLlmPaths;

/// 端末の設定。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LocalLlmSettings {
    /// GPU を使うか。偽なら `--device none` で起こす。
    pub use_gpu: bool,
}

impl Default for LocalLlmSettings {
    fn default() -> Self {
        Self { use_gpu: true }
    }
}

impl LocalLlmSettings {
    /// 読む。無ければ既定。**読めなければ `Err`**（書き戻さない — `settings_file` の規律）。
    ///
    /// # Errors
    /// 読めない・壊れている場合（理由の文）。
    pub fn load(paths: &LocalLlmPaths) -> Result<Self, String> {
        Ok(crate::settings_file::load(&paths.settings())?.unwrap_or_default())
    }

    /// 書く（一時ファイル → rename）。
    ///
    /// # Errors
    /// 書けない場合。
    pub fn save(&self, paths: &LocalLlmPaths) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        crate::settings_file::write_atomic(&paths.settings(), &bytes)
    }
}
