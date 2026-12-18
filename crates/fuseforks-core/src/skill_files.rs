//! スキルのフォルダの中のファイル — パスの規則・解決・6 つの操作（Spec 85・`skills_contract` の S85）。
//!
//! スキルのダイアログが付属ファイル（`references/` など）を一覧・読む・書く・作る・名前を変える・
//! ごみ箱へ送るための同期の機構。非同期の口は `config_store.rs`、計器は `orchestrator/settings.rs`。
//!
//! **解決は 2 つの形で、どちらもここにある**（2 つ目の検査を別の場所に書くと片方だけ緩む）:
//!
//! - 読み（[`resolve_for_read`]。`skill` ツール）— フォルダの中へ解決されるリンクは辿り、
//!   canonicalize の後に部品単位の前方一致で確かめる
//! - 編集（[`resolve_for_edit`]。この節の 5 つの操作）— スキルのフォルダから最後の部品まで、
//!   どの部品もリンクなら断り、字句から組んだ論理パスを使う（canonicalize しない）
//!
//! どちらも、スキルのフォルダ自体がリンクなら断る（[`check_root`]）。

use std::io::Write as _;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::CoreError;
use crate::skills::SKILL_FILE;
use crate::tools::fs::{MAX_FILE_BYTES, collect_files, looks_binary};

/// 相対パスの部品の上限（深さ）。
pub const MAX_PATH_PARTS: usize = 8;

/// 一覧が返すファイルの上限。超えたら [`SkillFileList::truncated`]。
pub const MAX_LISTED_FILES: usize = 500;

/// 新しく作る名前の上限（バイト）。
pub const FILE_NAME_MAX_BYTES: usize = 255;

/// 新しく作る名前に使えない文字（制御文字のほか）。Windows で使えないものを OS を問わず断る。
pub const FORBIDDEN_NAME_CHARS: [char; 7] = [':', '*', '?', '"', '<', '>', '|'];

/// Windows の予約名（拡張子を除いた名前を小文字にして比べる）。
pub const RESERVED_NAMES: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt1",
    "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// 一覧の 1 行。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillFile {
    /// スキルのフォルダからの相対パス（区切りは `/`）。
    pub path: String,
    /// 大きさ。
    pub bytes: u64,
}

/// スキルのフォルダの中のファイルの一覧。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillFileList {
    /// ルートの `SKILL.md` が先頭、残りは相対パスの文字列順。[`MAX_LISTED_FILES`] 件まで。
    pub files: Vec<SkillFile>,
    /// ルートに `SKILL.md` が無い。
    pub skill_md_missing: bool,
    /// 上限を超えた、または走査の上限に当たった。
    pub truncated: bool,
    /// UTF-8 で表せない名前で落とした数。
    pub skipped: u32,
}

/// 読んだ結果。**開けない理由は型で返す**（画面は文面で分岐しない）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SkillFileContent {
    /// 文字のファイル。
    Text {
        /// 中身。
        text: String,
        /// ディスク上のバイト列の SHA-256（16 進小文字）。
        stamp: String,
    },
    /// ルートの `SKILL.md` が無い（空のエディタで開き、保存で作る）。
    Absent,
    /// 2 MiB を超える。
    TooLarge {
        /// 大きさ。
        bytes: u64,
    },
    /// バイナリか、UTF-8 でない。
    NotText,
}

/// 保存のときに画面が渡す「読んだときの状態」。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SkillFileExpected {
    /// 読んだときの指紋と同じなら書く。
    Stamp {
        /// 読んだときの指紋。
        stamp: String,
    },
    /// 無いはず。在れば書かない。
    Absent,
    /// 比べずに書く（食い違いの確認で「上書きする」を選んだ後だけ）。
    Any,
}

/// 保存の結果。食い違いは失敗ではなく結果として返す。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SkillFileWriteOutcome {
    /// 書いた。
    Saved {
        /// 書いた後の指紋。
        stamp: String,
    },
    /// 書いていない。
    Conflict {
        /// いまのディスクの状態。
        now: ConflictNow,
    },
}

/// 食い違いの中身。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConflictNow {
    /// 中身が読んだときと違う。
    Changed,
    /// 消えている。
    Missing,
    /// 無いはずのファイルが在る。
    Appeared,
}

/// 操作の失敗。`Refused` は前提条件・字句・名前の規則で断ったもの、`Io` は I/O とごみ箱の失敗
/// （計器の `outcome=refused|error` の根拠）。文は利用者へそのまま出る。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileError {
    /// 検査で断った。
    Refused(String),
    /// I/O・ごみ箱の失敗。
    Io(String),
}

impl FileError {
    /// 計器の `outcome` の語。
    #[must_use]
    pub fn outcome(&self) -> &'static str {
        match self {
            Self::Refused(_) => "refused",
            Self::Io(_) => "error",
        }
    }

    fn reason(self) -> String {
        match self {
            Self::Refused(reason) | Self::Io(reason) => reason,
        }
    }
}

impl From<FileError> for CoreError {
    fn from(err: FileError) -> Self {
        Self::InvalidSkill { reason: err.reason() }
    }
}

fn refuse<T>(reason: impl Into<String>) -> Result<T, FileError> {
    Err(FileError::Refused(reason.into()))
}

fn io<T>(path: &Path, err: &std::io::Error) -> Result<T, FileError> {
    Err(FileError::Io(format!("{}: {err}", path.display())))
}

/// 本体は成功したが、空のフォルダの後始末に失敗したときの文（呼び手が WARN に出す。画面には出さない）。
pub type CleanupWarning = Option<String>;

// ---- 字句 -------------------------------------------------------------------

/// 相対パスを `/` で部品に割る（**文字列のまま**検査する。OS のパスにするのはこの後）。
///
/// # Errors
/// 空 / 空の部品（先頭・末尾の `/` と `//`）/ `.` と `..` / `\` と NUL / 部品が [`MAX_PATH_PARTS`] を超える。
pub fn split_relative(path: &str) -> Result<Vec<&str>, FileError> {
    if path.is_empty() {
        return refuse("パスが空です");
    }
    if path.contains('\\') {
        return refuse("区切りは `/` を使ってください（`\\` は使えません）");
    }
    if path.contains('\0') {
        return refuse("パスに使えない文字が入っています");
    }
    let parts: Vec<&str> = path.split('/').collect();
    if parts.iter().any(|part| part.is_empty()) {
        return refuse("パスの先頭・末尾の `/` と、続けた `//` は使えません（ファイルの名前まで書いてください）");
    }
    if parts.iter().any(|part| *part == "." || *part == "..") {
        return refuse("パスに `.` と `..` は使えません");
    }
    if parts.len() > MAX_PATH_PARTS {
        return refuse(format!("フォルダが深すぎます（{MAX_PATH_PARTS} 階層まで）"));
    }
    Ok(parts)
}

/// 新しく作る名前の規則（1 部品）。OS を問わず同じ。
///
/// # Errors
/// 長さ / 制御文字と [`FORBIDDEN_NAME_CHARS`] / 先頭と末尾の空白 / 末尾の `.` / [`RESERVED_NAMES`]。
pub fn check_new_name(part: &str) -> Result<(), FileError> {
    if part.is_empty() || part.len() > FILE_NAME_MAX_BYTES {
        return refuse(format!("`{part}`: 名前は 1〜{FILE_NAME_MAX_BYTES} バイトにしてください"));
    }
    if part.chars().any(|c| c.is_control() || FORBIDDEN_NAME_CHARS.contains(&c)) {
        return refuse(format!("`{part}`: 名前に使えない文字が入っています（`: * ? \" < > |` と制御文字）"));
    }
    if part.starts_with(char::is_whitespace) || part.ends_with(char::is_whitespace) {
        return refuse(format!("`{part}`: 名前の先頭と末尾に空白は置けません"));
    }
    if part.ends_with('.') {
        return refuse(format!("`{part}`: 名前の末尾に `.` は置けません"));
    }
    let stem = part.split('.').next().unwrap_or(part).to_ascii_lowercase();
    if RESERVED_NAMES.contains(&stem.as_str()) {
        return refuse(format!("`{part}`: Windows の予約名は使えません"));
    }
    Ok(())
}

/// ルートの `SKILL.md` を指す部品の並びか（部品が 1 個で、ASCII の大文字小文字を無視して `skill.md`）。
#[must_use]
pub fn is_root_skill_md(parts: &[&str]) -> bool {
    matches!(parts, [only] if only.eq_ignore_ascii_case(SKILL_FILE))
}

// ---- 解決 -------------------------------------------------------------------

/// スキルのフォルダが、**リンクでないふつうのフォルダ**として存在するか。
///
/// # Errors
/// 無い・フォルダでない・リンク（symlink / Windows のジャンクション）。
pub fn check_root(dir: &Path) -> Result<(), FileError> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) if meta.file_type().is_symlink() => refuse("スキルのフォルダがリンクです（リンクのスキルは使えません）"),
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(_) => refuse("スキルのフォルダがフォルダではありません"),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => refuse("スキルのフォルダがありません"),
        Err(err) => io(dir, &err),
    }
}

/// 読みの形で解決できなかった理由（`skill` ツールが文を作る）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadRefusal {
    /// スキルのフォルダの外（絶対パス・`..`・外へ出るリンク）。
    Outside,
    /// 無い。
    Missing,
    /// スキルのフォルダ自体が使えない・I/O。
    Io(String),
}

/// 読みの形（`skill` ツールの `path`）。フォルダの中へ解決されるリンクは辿る。戻りは実体のパス。
///
/// # Errors
/// [`ReadRefusal`]。
pub fn resolve_for_read(dir: &Path, relative: &str) -> Result<PathBuf, ReadRefusal> {
    let rel = Path::new(relative);
    if rel.is_absolute() || rel.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir)) {
        return Err(ReadRefusal::Outside);
    }
    check_root(dir).map_err(|err| ReadRefusal::Io(err.reason()))?;
    let root = dir.canonicalize().map_err(|e| ReadRefusal::Io(e.to_string()))?;
    let target = match dir.join(rel).canonicalize() {
        Ok(target) => target,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Err(ReadRefusal::Missing),
        Err(err) => return Err(ReadRefusal::Io(err.to_string())),
    };
    // `Path::starts_with` は部品単位（`skills/foo` と `skills/foo-evil` を混同しない）。
    if !target.starts_with(&root) {
        return Err(ReadRefusal::Outside);
    }
    Ok(target)
}

/// 編集の形で解決した宛先。
#[derive(Debug)]
pub struct EditTarget {
    /// 字句から組んだ論理パス（canonicalize していない）。
    pub path: PathBuf,
    /// 部品。
    pub parts: Vec<String>,
    /// 最後の部品が在ればそのメタデータ（リンクは [`resolve_for_edit`] が先に断っている）。
    pub meta: Option<std::fs::Metadata>,
    /// 実在しない最初の部品の位置。全部在れば `None`。
    pub first_missing: Option<usize>,
}

impl EditTarget {
    fn label(&self) -> String {
        self.parts.join("/")
    }

    fn parts_ref(&self) -> Vec<&str> {
        self.parts.iter().map(String::as_str).collect()
    }

    /// 最後の部品が、ふつうのファイルとして在るか。
    fn is_regular_file(&self) -> bool {
        self.meta.as_ref().is_some_and(std::fs::Metadata::is_file)
    }
}

/// 編集の形。**スキルのフォルダから最後の部品まで、どの部品もリンクなら断る**
/// （`symlink_metadata` で 1 段ずつ。切れたリンクも「在る」と読む）。
///
/// # Errors
/// 字句 / スキルのフォルダが使えない / 途中か最後がリンク / 途中がフォルダでない / I/O。
pub fn resolve_for_edit(dir: &Path, relative: &str) -> Result<EditTarget, FileError> {
    let parts = split_relative(relative)?;
    check_root(dir)?;
    let mut path = dir.to_path_buf();
    let mut meta = None;
    let mut first_missing = None;
    for (index, part) in parts.iter().enumerate() {
        // OS が 1 つのふつうの名前として読む部品だけを繋ぐ（Windows の `C:` は `join` で基準を置き換える）。
        let mut components = Path::new(part).components();
        if !matches!((components.next(), components.next()), (Some(Component::Normal(name)), None) if name == *part) {
            return refuse(format!("`{part}`: パスの部品として使えません"));
        }
        path.push(part);
        if first_missing.is_some() {
            continue;
        }
        let shown = parts[..=index].join("/");
        match std::fs::symlink_metadata(&path) {
            Ok(found) if found.file_type().is_symlink() => {
                return refuse(format!("`{shown}` はリンクです（リンクを通るファイルはここでは扱えません）"));
            }
            Ok(found) => {
                let last = index + 1 == parts.len();
                if !last && !found.is_dir() {
                    return refuse(format!("`{shown}` はフォルダではありません"));
                }
                if last {
                    meta = Some(found);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => first_missing = Some(index),
            Err(err) => return io(&path, &err),
        }
    }
    Ok(EditTarget { path, parts: parts.iter().map(|p| (*p).to_owned()).collect(), meta, first_missing })
}

/// 無い宛先を作ってよいか — 名前の規則（**まだ実在しない部品にだけ**）と、大文字小文字だけ違う兄弟。
fn check_destination(dir: &Path, target: &EditTarget) -> Result<(), FileError> {
    let Some(first_missing) = target.first_missing else {
        return refuse(format!("`{}` は既にあります", target.label()));
    };
    for part in &target.parts[first_missing..] {
        check_new_name(part)?;
    }
    let parts = target.parts_ref();
    if is_root_skill_md(&parts) && parts[0] != SKILL_FILE {
        return refuse(format!("ルートの `{SKILL_FILE}` は正確な綴りで書いてください"));
    }
    // 実在しない最初の部品を、その親（実在する）の中の名前と小文字で比べる。
    // Windows と macOS で同じファイルになる 2 つを、Linux で作らせない。
    let mut parent = dir.to_path_buf();
    parent.extend(&target.parts[..first_missing]);
    let wanted = target.parts[first_missing].to_lowercase();
    let entries = match std::fs::read_dir(&parent) {
        Ok(entries) => entries,
        Err(err) => return io(&parent, &err),
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.to_lowercase() == wanted {
            return refuse(format!(
                "`{}` は既にあります（大文字と小文字だけが違う `{name}` があります）",
                target.parts[..=first_missing].join("/")
            ));
        }
    }
    Ok(())
}

/// 宛先の、まだ無い親フォルダを作る。戻りは**この呼び出しが作ったフォルダ**（浅い順）。
fn create_parents(dir: &Path, target: &EditTarget) -> Result<Vec<PathBuf>, FileError> {
    let mut created = Vec::new();
    let Some(first_missing) = target.first_missing else {
        return Ok(created);
    };
    let mut path = dir.to_path_buf();
    path.extend(&target.parts[..first_missing]);
    for part in &target.parts[first_missing..target.parts.len() - 1] {
        path.push(part);
        if let Err(err) = std::fs::create_dir(&path) {
            let _ = remove_created(&created);
            return io(&path, &err);
        }
        created.push(path.clone());
    }
    Ok(created)
}

/// この呼び出しが作ったフォルダを、深い順に消す（途中で失敗したときの後始末）。
fn remove_created(created: &[PathBuf]) -> CleanupWarning {
    let mut warning = None;
    for path in created.iter().rev() {
        if let Err(err) = std::fs::remove_dir(path) {
            warning.get_or_insert_with(|| format!("{}: {err}", path.display()));
        }
    }
    warning
}

/// `from` から上へ、空のフォルダをスキルのルートの手前まで消す。空でないフォルダで止まる。
fn remove_empty_dirs(dir: &Path, from: &Path) -> CleanupWarning {
    let mut current = from.to_path_buf();
    while current != dir && current.starts_with(dir) {
        match std::fs::remove_dir(&current) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::DirectoryNotEmpty => return None,
            Err(err) => return Some(format!("{}: {err}", current.display())),
        }
        if !current.pop() {
            break;
        }
    }
    None
}

fn stamp_of(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

// ---- 操作 -------------------------------------------------------------------

/// 一覧。走査は `collect_files`（リンク・隠しフォルダの中・`SKIP_DIRS` の中は出ない）。
///
/// # Errors
/// スキルのフォルダが使えない。
pub fn list(dir: &Path) -> Result<SkillFileList, FileError> {
    check_root(dir)?;
    let (paths, walk_truncated) = collect_files(dir);
    let mut skipped = 0u32;
    let mut relative: Vec<String> = Vec::with_capacity(paths.len());
    for path in &paths {
        let Ok(rel) = path.strip_prefix(dir) else { continue };
        let mut parts = Vec::new();
        let mut representable = true;
        for component in rel.components() {
            match component.as_os_str().to_str() {
                Some(part) => parts.push(part),
                None => representable = false,
            }
        }
        if representable {
            relative.push(parts.join("/"));
        } else {
            skipped = skipped.saturating_add(1);
        }
    }
    relative.sort();
    let skill_md_missing = !std::fs::symlink_metadata(dir.join(SKILL_FILE)).is_ok_and(|meta| meta.is_file());
    // ルートの `SKILL.md` を先頭へ。正確な綴りを優先し、無ければ大文字小文字だけ違う名前
    //（Windows でディスク上の名前が `skill.md` のとき）。
    if !skill_md_missing {
        let at = relative
            .iter()
            .position(|path| path == SKILL_FILE)
            .or_else(|| relative.iter().position(|path| is_root_skill_md(&[path.as_str()])));
        if let Some(at) = at {
            let head = relative.remove(at);
            relative.insert(0, head);
        }
    }
    let truncated = walk_truncated || relative.len() > MAX_LISTED_FILES;
    relative.truncate(MAX_LISTED_FILES);
    let files = relative
        .into_iter()
        .map(|path| {
            let mut full = dir.to_path_buf();
            full.extend(path.split('/'));
            let bytes = std::fs::symlink_metadata(&full).map(|meta| meta.len()).unwrap_or(0);
            SkillFile { path, bytes }
        })
        .collect();
    Ok(SkillFileList { files, skill_md_missing, truncated, skipped })
}

/// 読む。ルートの `SKILL.md` が無いときだけ [`SkillFileContent::Absent`]。
///
/// # Errors
/// 無い（ルートの `SKILL.md` 以外）/ ふつうのファイルでない / 解決の拒否 / I/O。
pub fn read(dir: &Path, relative: &str) -> Result<SkillFileContent, FileError> {
    let target = resolve_for_edit(dir, relative)?;
    if target.first_missing.is_some() {
        if target.parts == [SKILL_FILE] {
            return Ok(SkillFileContent::Absent);
        }
        return refuse(format!("`{}` はありません", target.label()));
    }
    if !target.is_regular_file() {
        return refuse(format!("`{}` はファイルではありません", target.label()));
    }
    let bytes = target.meta.as_ref().map_or(0, std::fs::Metadata::len);
    if bytes > MAX_FILE_BYTES {
        return Ok(SkillFileContent::TooLarge { bytes });
    }
    let raw = match std::fs::read(&target.path) {
        Ok(raw) => raw,
        Err(err) => return io(&target.path, &err),
    };
    if looks_binary(&raw) {
        return Ok(SkillFileContent::NotText);
    }
    let stamp = stamp_of(&raw);
    match String::from_utf8(raw) {
        Ok(text) => Ok(SkillFileContent::Text { text, stamp }),
        Err(_) => Ok(SkillFileContent::NotText),
    }
}

/// 書く。宛先が無ければ作る（親フォルダも）。**在るファイルは、読んだときの指紋と比べてから**書く。
/// 宛先へ直接書く（一時ファイルを経由しない — 実行可能ビットと ACL を保つ）。
///
/// # Errors
/// 本文が 2 MiB を超える / 在る宛先がふつうのファイルでない・文字でない・2 MiB を超える /
/// 無い宛先が名前の規則に合わない / 解決の拒否 / I/O。
pub fn write(
    dir: &Path,
    relative: &str,
    text: &str,
    expected: &SkillFileExpected,
) -> Result<SkillFileWriteOutcome, FileError> {
    if text.len() as u64 > MAX_FILE_BYTES {
        return refuse(format!("本文が大きすぎます（上限 {MAX_FILE_BYTES} バイト）"));
    }
    let target = resolve_for_edit(dir, relative)?;
    if target.first_missing.is_none() {
        if !target.is_regular_file() {
            return refuse(format!("`{}` はファイルではありません", target.label()));
        }
        if target.meta.as_ref().map_or(0, std::fs::Metadata::len) > MAX_FILE_BYTES {
            return refuse(format!("`{}` は大きすぎるので、ここでは書き換えられません", target.label()));
        }
        let current = match std::fs::read(&target.path) {
            Ok(current) => current,
            Err(err) => return io(&target.path, &err),
        };
        if looks_binary(&current) || std::str::from_utf8(&current).is_err() {
            return refuse(format!("`{}` は文字のファイルではないので、ここでは書き換えられません", target.label()));
        }
        match expected {
            SkillFileExpected::Stamp { stamp } if *stamp == stamp_of(&current) => {}
            SkillFileExpected::Stamp { .. } => {
                return Ok(SkillFileWriteOutcome::Conflict { now: ConflictNow::Changed });
            }
            SkillFileExpected::Absent => {
                return Ok(SkillFileWriteOutcome::Conflict { now: ConflictNow::Appeared });
            }
            SkillFileExpected::Any => {}
        }
        if let Err(err) = std::fs::write(&target.path, text) {
            return io(&target.path, &err);
        }
        return Ok(SkillFileWriteOutcome::Saved { stamp: stamp_of(text.as_bytes()) });
    }
    if matches!(expected, SkillFileExpected::Stamp { .. }) {
        return Ok(SkillFileWriteOutcome::Conflict { now: ConflictNow::Missing });
    }
    create_new(dir, &target, text.as_bytes())?;
    Ok(SkillFileWriteOutcome::Saved { stamp: stamp_of(text.as_bytes()) })
}

/// 無い宛先を作る（検査 → 親フォルダ → `create_new`）。失敗したら、作った親フォルダを消す。
fn create_new(dir: &Path, target: &EditTarget, bytes: &[u8]) -> Result<(), FileError> {
    check_destination(dir, target)?;
    let created = create_parents(dir, target)?;
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target.path)
        .and_then(|mut file| file.write_all(bytes));
    if let Err(err) = written {
        if let Some(warning) = remove_created(&created) {
            crate::note!("WARN skill file cleanup: {warning}");
        }
        return io(&target.path, &err);
    }
    Ok(())
}

/// 空のファイルを作る。
///
/// # Errors
/// 既にある / 名前の規則 / 解決の拒否 / I/O。
pub fn create(dir: &Path, relative: &str) -> Result<(), FileError> {
    let target = resolve_for_edit(dir, relative)?;
    create_new(dir, &target, b"")
}

/// 名前を変える（移す）。元の親フォルダが空になったら消す。
///
/// # Errors
/// 元がふつうのファイルでない・ルートの `SKILL.md` / 宛先が既にある・名前の規則 / 解決の拒否 / I/O。
pub fn rename(dir: &Path, from: &str, to: &str) -> Result<CleanupWarning, FileError> {
    let source = resolve_source(dir, from)?;
    let target = resolve_for_edit(dir, to)?;
    check_destination(dir, &target)?;
    let created = create_parents(dir, &target)?;
    if let Err(err) = std::fs::rename(&source.path, &target.path) {
        if let Some(warning) = remove_created(&created) {
            crate::note!("WARN skill file cleanup: {warning}");
        }
        return io(&source.path, &err);
    }
    Ok(source.path.parent().and_then(|parent| remove_empty_dirs(dir, parent)))
}

/// ごみ箱へ送る。`trash` は実際に送る関数（本番は `trash::delete`）。親フォルダが空になったら消す。
///
/// # Errors
/// ふつうのファイルでない・ルートの `SKILL.md` / 解決の拒否 / ごみ箱の失敗。
pub fn delete(
    dir: &Path,
    relative: &str,
    trash: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<CleanupWarning, FileError> {
    let source = resolve_source(dir, relative)?;
    trash(&source.path).map_err(|err| FileError::Io(format!("ごみ箱へ送れませんでした: {err}")))?;
    Ok(source.path.parent().and_then(|parent| remove_empty_dirs(dir, parent)))
}

/// 改名の元・ごみ箱の対象 — 在る、ふつうのファイルで、ルートの `SKILL.md` でない。
fn resolve_source(dir: &Path, relative: &str) -> Result<EditTarget, FileError> {
    let source = resolve_for_edit(dir, relative)?;
    if source.first_missing.is_some() {
        return refuse(format!("`{}` はありません", source.label()));
    }
    if !source.is_regular_file() {
        return refuse(format!("`{}` はファイルではありません（フォルダはここでは扱えません）", source.label()));
    }
    if is_root_skill_md(&source.parts_ref()) {
        return refuse(format!(
            "ルートの `{SKILL_FILE}` は名前を変えたり消したりできません（スキルごと消すなら「削除」を使ってください）"
        ));
    }
    Ok(source)
}

#[cfg(test)]
#[path = "skill_files_test.rs"]
mod tests;
