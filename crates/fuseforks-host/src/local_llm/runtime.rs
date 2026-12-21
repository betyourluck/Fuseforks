//! 推論サーバー（llama.cpp 公式の `llama-server`）の取得（Spec 86 D3・契約 3）。
//!
//! **版・アセット名・sha256 を OS ごとにここへ定数で固定する**（最新を追わない — 1 日に 10 本以上出るうえ、
//! 取ってきた実行ファイルを走らせる以上、何を走らせるかは Fuseforks の版が決める）。版を上げるのはコミット。
//! **sha256 が定数と一致しなければ 1 バイトも展開しない**（[`super::fetch::download_verified`] が rename の前に
//! 確かめる）。値は 2026-12-21 の P0 で、GitHub の API の `digest` と取得物の sha256 の両方で確かめた。

use std::path::{Path, PathBuf};

use tokio_util::sync::CancellationToken;

use super::archive;
use super::fetch::{self, FetchError, HostPolicy, Progress};
use super::LocalLlmPaths;

/// 配布物の形。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    /// zip（Windows）。平ら。
    Zip,
    /// tar.gz（macOS / Linux）。先頭に `llama-<版>/` の 1 階層。
    TarGz,
}

/// 固定した配布物 1 つ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimeAsset {
    /// llama.cpp の版（タグ）。
    pub version: &'static str,
    /// アセット名。
    pub asset: &'static str,
    /// 大きさ（バイト）。
    pub bytes: u64,
    /// sha256（小文字の 16 進）。
    pub sha256: &'static str,
    /// 形。
    pub kind: ArchiveKind,
}

impl RuntimeAsset {
    /// GitHub Releases の URL（302 で `release-assets.githubusercontent.com` へ渡る — P0 実測）。
    pub fn url(&self) -> String {
        format!(
            "https://github.com/ggml-org/llama.cpp/releases/download/{}/{}",
            self.version, self.asset
        )
    }
}

/// Windows x86_64（CPU 版）。
pub const WINDOWS_X64: RuntimeAsset = RuntimeAsset {
    version: "b13557",
    asset: "llama-b13557-bin-win-cpu-x64.zip",
    bytes: 27_733_200,
    sha256: "d23529492f0f2118c29ada13f33ce44ef83ea5d5372cd41331b6ff80fff8d753",
    kind: ArchiveKind::Zip,
};

/// macOS arm64（Metal 込み）。ad-hoc 署名・最低 macOS 13.3（P0 で Mach-O を読んだ）。
pub const MACOS_ARM64: RuntimeAsset = RuntimeAsset {
    version: "b13557",
    asset: "llama-b13557-bin-macos-arm64.tar.gz",
    bytes: 17_873_999,
    sha256: "28f0daf270081767a8d38d2a5ce9baf5615251b7e3188ac7491108ac0e9b148d",
    kind: ArchiveKind::TarGz,
};

/// Linux x86_64（CPU 版）。glibc 2.34 以上・`libgomp.so.1` が要る（P0 実測）。
pub const LINUX_X64: RuntimeAsset = RuntimeAsset {
    version: "b13557",
    asset: "llama-b13557-bin-ubuntu-x64.tar.gz",
    bytes: 24_802_613,
    sha256: "2919d4bd9d67cde5151a9a1b97bc309bd6f3580424ea3e600060693fe1acce00",
    kind: ArchiveKind::TarGz,
};

/// この端末の配布物。対応していない OS / アーキテクチャでは `None`。
pub fn current() -> Option<RuntimeAsset> {
    if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some(WINDOWS_X64)
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some(MACOS_ARM64)
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(LINUX_X64)
    } else {
        None
    }
}

/// 実行ファイルの名前。
pub fn server_file_name() -> &'static str {
    if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    }
}

/// その版の `llama-server` のパス（あるかどうかは見ない）。
pub fn server_exe(paths: &LocalLlmPaths, asset: &RuntimeAsset) -> PathBuf {
    paths.runtime_dir(asset.version).join(server_file_name())
}

/// その版が展開済みか（フォルダと実行ファイルがある）。
pub fn installed(paths: &LocalLlmPaths, asset: &RuntimeAsset) -> bool {
    server_exe(paths, asset).is_file()
}

/// 取得と展開の失敗。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RuntimeError {
    /// この端末向けの配布物を固定していない。
    #[error("この OS / アーキテクチャ向けの推論サーバーはありません")]
    Unsupported,
    /// 取得の失敗（sha256 の不一致を含む — このときは展開しない）。
    #[error(transparent)]
    Fetch(#[from] FetchError),
    /// 展開の失敗。
    #[error(transparent)]
    Archive(#[from] archive::ArchiveError),
}

impl RuntimeError {
    /// 計器の `outcome=`。
    pub fn outcome(&self) -> String {
        match self {
            Self::Unsupported => "unsupported".to_owned(),
            Self::Fetch(err) => err.outcome(),
            Self::Archive(_) => "bad_archive".to_owned(),
        }
    }
}

/// 配布物を取って sha256 を確かめ、`runtime/<版>/` へ展開する。展開済みなら何もしない。
///
/// 書く順は「配布物を `runtime/<版>.<拡張子>` へ（partial → sha256 → rename）→ `runtime/<版>.extracting/` へ
/// 展開 → rename で `runtime/<版>/`」。途中で落ちても半端な `runtime/<版>/` を残さない。`url_override` は
/// 結合テストのループバックのスタブ用（本番は `None` = GitHub）。
///
/// # Errors
/// [`RuntimeError`] のどれか。
pub async fn install(
    paths: &LocalLlmPaths,
    asset: &RuntimeAsset,
    client: &reqwest::Client,
    policy: &HostPolicy,
    url_override: Option<&str>,
    progress: &(dyn Fn(Progress) + Send + Sync),
    cancel: &CancellationToken,
) -> Result<(), RuntimeError> {
    if installed(paths, asset) {
        return Ok(());
    }
    let final_dir = paths.runtime_dir(asset.version);
    let parent = final_dir
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| paths.root().to_path_buf());
    let download = parent.join(asset.asset);
    let url = url_override.map_or_else(|| asset.url(), str::to_owned);
    // 展開の分も見込んで、配布物の大きさの 4 倍の空きを確かめる（展開後は 46〜73 MB — P0 実測）。
    fetch::ensure_space(&parent, asset.bytes.saturating_mul(4)).map_err(RuntimeError::Fetch)?;
    let started = std::time::Instant::now();
    let result = fetch::download_verified(
        client,
        &url,
        policy,
        &download,
        asset.sha256,
        Some(asset.bytes),
        progress,
        cancel,
    )
    .await;
    if let Err(err) = result {
        note_runtime(asset, &err.outcome(), started);
        return Err(err.into());
    }
    let staging = parent.join(format!("{}.extracting", asset.version));
    let _ = std::fs::remove_dir_all(&staging);
    let extracted = {
        let download = download.clone();
        let staging = staging.clone();
        let kind = asset.kind;
        tokio::task::spawn_blocking(move || match kind {
            ArchiveKind::Zip => archive::extract_zip(&download, &staging),
            ArchiveKind::TarGz => archive::extract_tar_gz(&download, &staging),
        })
        .await
        .map_err(|err| archive::ArchiveError::Io(err.to_string()))
        .and_then(|r| r)
    };
    let _ = std::fs::remove_file(&download);
    if let Err(err) = extracted {
        let _ = std::fs::remove_dir_all(&staging);
        note_runtime(asset, "bad_archive", started);
        return Err(err.into());
    }
    let _ = std::fs::remove_dir_all(&final_dir);
    std::fs::rename(&staging, &final_dir)
        .map_err(|err| RuntimeError::Archive(archive::ArchiveError::Io(err.to_string())))?;
    if !installed(paths, asset) {
        note_runtime(asset, "bad_archive", started);
        return Err(RuntimeError::Archive(archive::ArchiveError::BadEntry(
            "配布物に llama-server がありません".to_owned(),
        )));
    }
    note_runtime(asset, "ok", started);
    Ok(())
}

fn note_runtime(asset: &RuntimeAsset, outcome: &str, started: std::time::Instant) {
    fuseforks_core::note!(
        "local llm runtime: version={} outcome={} ms={}",
        asset.version,
        outcome,
        started.elapsed().as_millis()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pinned_assets_are_well_formed() {
        for asset in [WINDOWS_X64, MACOS_ARM64, LINUX_X64] {
            assert_eq!(asset.sha256.len(), 64, "{}", asset.asset);
            assert!(asset.sha256.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
            assert!(asset.asset.contains(asset.version));
            assert!(asset.url().starts_with("https://github.com/ggml-org/llama.cpp/releases/download/"));
            assert!(HostPolicy::LlamaCppRelease.allows(&reqwest::Url::parse(&asset.url()).unwrap()));
        }
    }
}
