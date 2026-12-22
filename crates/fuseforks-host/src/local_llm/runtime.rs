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
    /// 種類（`vulkan` / `metal`）。置き場の名前に入る — 版が同じで中身だけ替わったときに「展開済み」と読まない。
    pub build: &'static str,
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

    /// `runtime/` の中のフォルダ名（`b13557-vulkan`）。
    pub fn dir_name(&self) -> String {
        format!("{}-{}", self.version, self.build)
    }
}

/// Windows x86_64（Vulkan 版）。**CPU 用の部品も全部入っている**ので、GPU の無い端末でもこれ 1 つで動く
/// （契約 21。CPU 版と選び分けない）。
pub const WINDOWS_X64: RuntimeAsset = RuntimeAsset {
    version: "b13557",
    build: "vulkan",
    asset: "llama-b13557-bin-win-vulkan-x64.zip",
    bytes: 31_114_113,
    sha256: "38233f6ca3dba54dca4e5151cb79adb58ac019f90b302d10f1670c0ba47cd867",
    kind: ArchiveKind::Zip,
};

/// macOS arm64（Metal 込み）。ad-hoc 署名・最低 macOS 13.3（P0 で Mach-O を読んだ）。
pub const MACOS_ARM64: RuntimeAsset = RuntimeAsset {
    version: "b13557",
    build: "metal",
    asset: "llama-b13557-bin-macos-arm64.tar.gz",
    bytes: 17_873_999,
    sha256: "28f0daf270081767a8d38d2a5ce9baf5615251b7e3188ac7491108ac0e9b148d",
    kind: ArchiveKind::TarGz,
};

/// Linux x86_64（Vulkan 版。Windows と同じく CPU も兼ねる）。glibc 2.34 以上・`libgomp.so.1` が要る（P0 実測）。
/// `libvulkan.so.1` は無くてもよい — CPU で動く（Spec 87 で応答まで確かめた）。
pub const LINUX_X64: RuntimeAsset = RuntimeAsset {
    version: "b13557",
    build: "vulkan",
    asset: "llama-b13557-bin-ubuntu-vulkan-x64.tar.gz",
    bytes: 29_470_052,
    sha256: "897f6d9f6758925fb43a5e06aeee30806a5c2dbd2931d2ec6e12a172fc74525b",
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
    paths.runtime_dir(&asset.dir_name()).join(server_file_name())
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

/// 配布物を取って sha256 を確かめ、`runtime/<版>-<種類>/` へ展開する。展開済みなら何もしない。
///
/// 書く順は「配布物を `runtime/<アセット名>` へ（partial → sha256 → rename）→ `runtime/<版>-<種類>.extracting/` へ
/// 展開 → rename で `runtime/<版>-<種類>/`」。途中で落ちても半端なフォルダを残さない。`url_override` は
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
    let final_dir = paths.runtime_dir(&asset.dir_name());
    let parent = final_dir
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| paths.root().to_path_buf());
    let download = parent.join(asset.asset);
    let url = url_override.map_or_else(|| asset.url(), str::to_owned);
    // 展開の分も見込んで、配布物の大きさの 4 倍の空きを確かめる（展開後は 46〜78 MB — P0 実測）。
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
    let staging = parent.join(format!("{}.extracting", asset.dir_name()));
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

/// ほかの版・種類のフォルダを消す（契約 21）。版を上げるたびに 50〜80 MB ずつ残るのを防ぐ。
///
/// **消すのは自分が作る形の名前（`b<数字>…`）のフォルダだけ**で、今の配布物が展開済みのときに限る。
/// サーバーが動いていないことは呼ぶ側（[`super::server::LocalServers::sweep_runtimes`]）が確かめる。
pub(super) fn sweep_old(paths: &LocalLlmPaths, asset: &RuntimeAsset) {
    if !installed(paths, asset) {
        return;
    }
    let keep = asset.dir_name();
    let Ok(entries) = std::fs::read_dir(paths.runtime_dir("")) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // `file_type` はリンクを辿らない — リンクの先には触らない。
        let ours = name.strip_prefix('b').is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
        if ours && name != keep && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            let removed = std::fs::remove_dir_all(entry.path()).is_ok();
            fuseforks_core::note!(
                "local llm runtime: version={name} outcome={} ms=0",
                if removed { "swept" } else { "sweep_failed" }
            );
        }
    }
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
            assert!(asset.dir_name().starts_with(asset.version) && asset.dir_name() != asset.version, "種類まで含む");
            assert!(asset.url().starts_with("https://github.com/ggml-org/llama.cpp/releases/download/"));
            assert!(HostPolicy::LlamaCppRelease.allows(&reqwest::Url::parse(&asset.url()).unwrap()));
        }
    }
}
