//! 推論サーバーの配布物の展開（Spec 86 D3・契約 4）。
//!
//! **呼ぶ前に sha256 が定数と一致していること**（[`super::runtime`] が確かめる）。ここは「一致した配布物で
//! あっても、書く場所を `dest` の外へ出さない」ための 2 つ目の網で、項目を全部読んで検査してから 1 つ目を書く
//! （途中まで書いてから断ると、半端なフォルダが残る）。
//!
//! - 項目名に `..`・絶対パス・ドライブ名（`:`）・`\` があれば全体を断る
//! - zip は平ら（Windows の配布物 — P0 実測 52 項目すべて通常ファイル）。tar は先頭の 1 階層（`llama-<版>/`）を
//!   落とし、残りに `/` を含む項目は断る
//! - tar のシンボリックリンクは「名前も行き先も同じ階層の素のファイル名で、たどると通常ファイルに届く」ものだけ
//!   作る（Linux は RUNPATH `$ORIGIN`、macOS は `@loader_path` で `.so.1` / `.1.dylib` を引くので、リンクを落とすと
//!   起動しない — P0 実測）。Windows でリンクを作るには特権が要るので、リンクの名前へ行き先の中身を写す
//! - ハードリンク・デバイス・その他の種別は全体を断る
//! - 展開後の合計に上限（[`MAX_TOTAL_BYTES`]）。配布物は 46〜73 MB（P0 実測）

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

/// 展開後の合計の上限。配布物の 3 倍強。
pub const MAX_TOTAL_BYTES: u64 = 256 * 1024 * 1024;

/// 項目の数の上限。配布物は 52〜62（P0 実測）。
pub const MAX_ENTRIES: usize = 512;

/// 展開の失敗。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ArchiveError {
    /// 項目名が `dest` の外を指しうる・形が期待と違う。
    #[error("配布物に許していない項目名があります: {0}")]
    BadName(String),
    /// リンクの行き先が同じ階層の通常ファイルに届かない・種別が許していないもの。
    #[error("配布物に許していない種類の項目があります: {0}")]
    BadEntry(String),
    /// 展開後の大きさか項目数が上限を超える。
    #[error("配布物が大きすぎます")]
    TooLarge,
    /// 読み書きの失敗。
    #[error("展開に失敗しました: {0}")]
    Io(String),
}

fn io(err: impl std::fmt::Display) -> ArchiveError {
    ArchiveError::Io(err.to_string())
}

/// 素のファイル名か（区切り・`..`・ドライブ名・空・`.` 始まりの特殊名を含まない）。
fn is_bare_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', ':', '\0'])
}

/// zip を `dest` へ平らに展開する。
///
/// # Errors
/// [`ArchiveError`] のどれか。断ったときは 1 項目も書いていない。
pub fn extract_zip(archive: &Path, dest: &Path) -> Result<(), ArchiveError> {
    let file = std::fs::File::open(archive).map_err(io)?;
    let mut zip = zip::ZipArchive::new(file).map_err(io)?;
    if zip.len() > MAX_ENTRIES {
        return Err(ArchiveError::TooLarge);
    }
    // 1 周目: 名前と種別と大きさを全部検査する。
    let mut total = 0u64;
    let mut files = Vec::new();
    for i in 0..zip.len() {
        let entry = zip.by_index_raw(i).map_err(io)?;
        // 名前は生のバイトを UTF-8 として読む（文字コードの推定はしない — 配布物の名前は ASCII）。
        let name = String::from_utf8(entry.name_raw().to_vec())
            .map_err(|_| ArchiveError::BadName("（UTF-8 でない名前）".to_owned()))?;
        if entry.is_dir() {
            return Err(ArchiveError::BadEntry(name));
        }
        if entry.is_symlink() {
            return Err(ArchiveError::BadEntry(name));
        }
        if !is_bare_name(&name) {
            return Err(ArchiveError::BadName(name));
        }
        total = total.saturating_add(entry.size());
        if total > MAX_TOTAL_BYTES {
            return Err(ArchiveError::TooLarge);
        }
        files.push((i, name));
    }
    std::fs::create_dir_all(dest).map_err(io)?;
    // 2 周目: 書く。宣言の大きさを超えて読まない（宣言を偽った項目で上限を越えない）。
    for (i, name) in files {
        let mut entry = zip.by_index(i).map_err(io)?;
        let declared = entry.size();
        let mut out = std::fs::File::create(dest.join(&name)).map_err(io)?;
        let copied = std::io::copy(&mut (&mut entry).take(declared + 1), &mut out).map_err(io)?;
        if copied > declared {
            return Err(ArchiveError::TooLarge);
        }
    }
    Ok(())
}

/// tar の 1 項目（検査済み）。
enum TarItem {
    File { mode: u32 },
    Link { target: String },
}

/// tar.gz を `dest` へ展開する。先頭の 1 階層を落とす。
///
/// # Errors
/// [`ArchiveError`] のどれか。断ったときは 1 項目も書いていない。
pub fn extract_tar_gz(archive: &Path, dest: &Path) -> Result<(), ArchiveError> {
    // 1 周目: 検査。
    let items = scan_tar(archive)?;
    // リンクをたどって通常ファイルに届くか（輪は段数で止める）。
    for (name, item) in &items {
        if let TarItem::Link { .. } = item {
            resolve_link(&items, name)?;
        }
    }
    std::fs::create_dir_all(dest).map_err(io)?;
    // 2 周目: 通常ファイルを書く。
    let reader = flate2::read::GzDecoder::new(std::fs::File::open(archive).map_err(io)?);
    let mut tar = tar::Archive::new(reader);
    for entry in tar.entries().map_err(io)? {
        let mut entry = entry.map_err(io)?;
        let Some(name) = stripped_name(&entry)? else { continue };
        let Some(TarItem::File { mode }) = items.get(&name) else { continue };
        let declared = entry.header().size().map_err(io)?;
        let path = dest.join(&name);
        let mut out = std::fs::File::create(&path).map_err(io)?;
        let copied = std::io::copy(&mut (&mut entry).take(declared + 1), &mut out).map_err(io)?;
        if copied > declared {
            return Err(ArchiveError::TooLarge);
        }
        drop(out);
        set_mode(&path, *mode)?;
    }
    // リンクを作る（行き先が書き終わってから）。
    for (name, item) in &items {
        if let TarItem::Link { target } = item {
            make_link(dest, name, target, &items)?;
        }
    }
    Ok(())
}

/// 先頭の 1 階層を落とした名前。ディレクトリの項目（先頭そのもの）は `None`。
fn stripped_name<R: Read>(entry: &tar::Entry<'_, R>) -> Result<Option<String>, ArchiveError> {
    let raw = entry.path_bytes();
    let full = String::from_utf8(raw.to_vec()).map_err(|_| ArchiveError::BadName("（UTF-8 でない名前）".to_owned()))?;
    let trimmed = full.trim_end_matches('/');
    let Some((top, rest)) = trimmed.split_once('/') else {
        // 先頭の階層そのもの（ディレクトリ）か、階層の無い項目。
        return if entry.header().entry_type().is_dir() && is_bare_name(trimmed) {
            Ok(None)
        } else {
            Err(ArchiveError::BadName(full))
        };
    };
    if !is_bare_name(top) || !is_bare_name(rest) {
        return Err(ArchiveError::BadName(full));
    }
    Ok(Some(rest.to_owned()))
}

fn scan_tar(archive: &Path) -> Result<BTreeMap<String, TarItem>, ArchiveError> {
    let reader = flate2::read::GzDecoder::new(std::fs::File::open(archive).map_err(io)?);
    let mut tar = tar::Archive::new(reader);
    let mut items = BTreeMap::new();
    let mut tops: Vec<String> = Vec::new();
    let mut total = 0u64;
    for entry in tar.entries().map_err(io)? {
        let entry = entry.map_err(io)?;
        if items.len() >= MAX_ENTRIES {
            return Err(ArchiveError::TooLarge);
        }
        let raw = String::from_utf8_lossy(&entry.path_bytes()).to_string();
        let top = raw.trim_end_matches('/').split('/').next().unwrap_or("").to_owned();
        if !tops.contains(&top) {
            tops.push(top);
        }
        let Some(name) = stripped_name(&entry)? else { continue };
        let kind = entry.header().entry_type();
        let item = if kind.is_file() {
            total = total.saturating_add(entry.header().size().map_err(io)?);
            if total > MAX_TOTAL_BYTES {
                return Err(ArchiveError::TooLarge);
            }
            TarItem::File {
                mode: entry.header().mode().map_err(io)?,
            }
        } else if kind.is_symlink() {
            let target = entry
                .link_name_bytes()
                .map(|b| String::from_utf8_lossy(&b).to_string())
                .unwrap_or_default();
            if !is_bare_name(&target) {
                return Err(ArchiveError::BadEntry(format!("{name} -> {target}")));
            }
            TarItem::Link { target }
        } else {
            return Err(ArchiveError::BadEntry(name));
        };
        if items.insert(name.clone(), item).is_some() {
            return Err(ArchiveError::BadName(format!("{name}（重複）")));
        }
    }
    if tops.len() > 1 {
        return Err(ArchiveError::BadName("先頭の階層が 1 つではない".to_owned()));
    }
    Ok(items)
}

/// リンクをたどって通常ファイルの名前を返す。
fn resolve_link<'a>(items: &'a BTreeMap<String, TarItem>, start: &'a str) -> Result<&'a str, ArchiveError> {
    let mut current = start;
    for _ in 0..8 {
        match items.get(current) {
            Some(TarItem::File { .. }) => return Ok(current),
            Some(TarItem::Link { target }) => current = target,
            None => return Err(ArchiveError::BadEntry(format!("{start}（行き先が無い）"))),
        }
    }
    Err(ArchiveError::BadEntry(format!("{start}（リンクの輪）")))
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> Result<(), ArchiveError> {
    use std::os::unix::fs::PermissionsExt;
    // 実行の可否だけを写す（setuid などは落とす）。
    let mode = if mode & 0o111 != 0 { 0o755 } else { 0o644 };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).map_err(io)
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> Result<(), ArchiveError> {
    Ok(())
}

#[cfg(unix)]
fn make_link(
    dest: &Path,
    name: &str,
    target: &str,
    _items: &BTreeMap<String, TarItem>,
) -> Result<(), ArchiveError> {
    std::os::unix::fs::symlink(target, dest.join(name)).map_err(io)
}

/// Windows ではリンクの名前へ、たどった先の通常ファイルの中身を写す（特権なしでリンクは作れない）。
#[cfg(not(unix))]
fn make_link(
    dest: &Path,
    name: &str,
    _target: &str,
    items: &BTreeMap<String, TarItem>,
) -> Result<(), ArchiveError> {
    let file = resolve_link(items, name)?;
    std::fs::copy(dest.join(file), dest.join(name)).map_err(io)?;
    Ok(())
}
