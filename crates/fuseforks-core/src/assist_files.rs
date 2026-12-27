//! スキルを複数ファイルで下書きする道具と検査（Spec 89）— **純機構**。I/O も時計も持たない。
//!
//! 生成役は `write_file` で 1 ファイルずつ全文を出し、書き終えたら `finish_draft` を呼ぶ。
//! ここに置くのは、その 2 本の定義・1 ファイルを受け取るかの判定（[`accept`]）・集合の検査
//! （[`check_set`]）・生成役へ返す定型文。呼び出しの輪は `orchestrator/assist_files.rs`。
//!
//! **引数は平らな文字列だけで、配列を使わない**（`assist_contract` S89-1）— Kataribe の実機で、
//! `files` の配列を頼むと、ツール呼び出しの書式を文字列で書くモデルがあった。
//!
//! 検査の文は村の言語で書く。`skill_files` の `FileError` の文は日本語だけなので、ここでは
//! 使わず、断った事実だけを受け取って自分の文にする（生成役へ届く文なので）。

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::llm::ToolSpec;
use crate::skill_files::{check_new_name, is_root_skill_md, split_relative};
use crate::skills::SKILL_FILE;
use crate::tools::fs::{MAX_FILE_BYTES, MAX_OUTPUT_CHARS};
use crate::world::Language;

/// 1 ファイルを書く道具。
pub const WRITE_FILE: &str = "write_file";
/// 書き終えた合図の道具。
pub const FINISH_DRAFT: &str = "finish_draft";
/// 集合に入るファイルの数の上限。
pub const MAX_DRAFT_FILES: usize = 12;
/// 集合の本文の合計の上限（文字数）。
pub const MAX_DRAFT_CHARS: usize = 200_000;
/// 生成役に見せる既存ファイルの本文の合計の上限（文字数）。
pub const MAX_SHOWN_CHARS: usize = 40_000;
/// 1 回の依頼で LLM を呼ぶ上限。1 応答 1 ファイルのモデルで 12 ファイル + 検査 + 直し 2 回 = 17（P0）。
pub const MAX_ROUNDS: u32 = 20;
/// `finish_draft` の検査を通す回数の上限。
pub const MAX_FINISHES: u32 = 3;

/// 下書きの 1 ファイル。集合は画面が持ち、毎回送り返す（コアは状態を持たない）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftFile {
    /// スキルのフォルダからの相対パス（区切りは `/`）。
    pub path: String,
    /// 全文。
    pub content: String,
    /// この下書きを書いたときに**生成役へ見せたディスクの中身の指紋**。新しいファイルなら `None`。
    /// 保存のときの `SkillFileExpected` の元になる。
    #[serde(default)]
    pub base: Option<String>,
}

/// スキルに今あるファイル（コアがディスクから集める）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExistingFile {
    /// 相対パス。
    pub path: String,
    /// 大きさ。
    pub bytes: u64,
    /// 生成役に見せる本文。`None` = 見せていない（上限を超えた・文字でない・大きすぎる）。
    pub text: Option<String>,
    /// ディスクの中身の指紋。見せていなければ `None`。
    pub stamp: Option<String>,
}

/// 保存を止めない注意。文は画面が辞書から引く。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DraftWarning {
    /// `skill` ツールが 1 度に返せる長さを超える。
    TooLong {
        /// 相対パス。
        path: String,
        /// 文字数。
        chars: u32,
    },
    /// 集合のどこからも名前が出てこない付属ファイル。
    Unreferenced {
        /// 相対パス。
        path: String,
    },
}

/// 下書きがどう終わったか。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DraftEnd {
    /// 検査まで終わった（通ったかは `problems` を見る）。
    Checked,
    /// 呼び出しの上限に届いた。**検査していない。**
    Rounds,
    /// 利用者が中止した。**検査していない。**
    Cancelled,
    /// 呼び出しが失敗した。**検査していない。**
    Failed,
}

/// 道具 2 本の定義。
#[must_use]
pub fn tool_specs(language: Language) -> Vec<ToolSpec> {
    let pick = |ja: &str, en: &str| language.pick(ja, en).to_owned();
    vec![
        ToolSpec {
            name: WRITE_FILE.to_owned(),
            description: pick(
                "スキルのファイルを 1 つ、全文で書く。同じ path をもう一度書くと差し替わる。\
                 利用者が確かめてから保存するので、この時点ではディスクに書かれない。",
                "Write one file of the skill, in full. Writing the same path again replaces it. \
                 Nothing is written to disk yet; the user reviews the files and saves them.",
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": pick(
                        "スキルのフォルダからの相対パス（区切りは /。例: SKILL.md、references/glossary.md）",
                        "Path relative to the skill folder, separated by / (e.g. SKILL.md, references/glossary.md)",
                    ) },
                    "content": { "type": "string", "description": pick("ファイルの全文", "The full text of the file") }
                },
                "required": ["path", "content"]
            }),
        },
        ToolSpec {
            name: FINISH_DRAFT.to_owned(),
            description: pick(
                "必要なファイルを全部書き終えたときに呼ぶ。検査が走り、利用者に見せる。",
                "Call this once every file you need is written. The set is checked and shown to the user.",
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "notes": { "type": "string", "description": pick(
                        "仮定したこと・利用者に確かめたいこと（ファイルには入らない）",
                        "Assumptions you made and points to confirm with the user (not part of any file)",
                    ) }
                }
            }),
        },
    ]
}

/// `write_file` の 1 件を集合へ入れる。断ったときは**生成役へ返す文**を返し、集合は変えない。
///
/// # Errors
/// 使えないパス / 大文字小文字だけ違う兄弟・ファイルとフォルダの重なり / 本文を見せていない既存のファイル /
/// 大きさ・数・合計の上限。
pub fn accept(
    files: &mut Vec<DraftFile>,
    existing: &[ExistingFile],
    path: &str,
    content: &str,
    language: Language,
) -> Result<(), String> {
    check_path(path, language)?;
    let others = files.iter().map(|f| f.path.as_str()).chain(existing.iter().map(|f| f.path.as_str()));
    if let Some(other) = others.into_iter().find(|other| clashes(path, other)) {
        return Err(match language {
            Language::Ja => format!(
                "`{path}` は書けません。`{other}` と重なります（大文字と小文字だけの違い、またはファイルとフォルダの重なり）。別の名前にしてください。"
            ),
            Language::En => format!(
                "`{path}` cannot be written: it clashes with `{other}` (they differ only in letter case, or one is a file where the other needs a folder). Use another name."
            ),
        });
    }
    let on_disk = existing.iter().find(|f| f.path == path);
    if on_disk.is_some_and(|f| f.text.is_none()) {
        return Err(match language {
            Language::Ja => format!(
                "`{path}` は今あるファイルで、本文をあなたに見せていません。中身を知らずに書き換えることはできません。別の名前で書くか、利用者に伝えてください。"
            ),
            Language::En => format!(
                "`{path}` already exists and its text was not shown to you, so it cannot be overwritten blindly. Use another name or tell the user."
            ),
        });
    }
    let too_large = content.len() as u64 > MAX_FILE_BYTES;
    let at = files.iter().position(|f| f.path == path);
    let too_many = at.is_none() && files.len() >= MAX_DRAFT_FILES;
    let total: usize =
        files.iter().filter(|f| f.path != path).map(|f| f.content.chars().count()).sum::<usize>() + content.chars().count();
    if too_large || too_many || total > MAX_DRAFT_CHARS {
        return Err(match language {
            Language::Ja => format!(
                "`{path}` を受け取れません。1 回の下書きは {MAX_DRAFT_FILES} ファイル・合計 {MAX_DRAFT_CHARS} 字までです。ファイルをまとめるか、短くしてください。"
            ),
            Language::En => format!(
                "`{path}` was not accepted: a draft may have at most {MAX_DRAFT_FILES} files and {MAX_DRAFT_CHARS} characters in total. Merge or shorten the files."
            ),
        });
    }
    let file = DraftFile {
        path: path.to_owned(),
        content: content.to_owned(),
        base: on_disk.and_then(|f| f.stamp.clone()),
    };
    match at {
        Some(at) => files[at] = file,
        None => files.push(file),
    }
    Ok(())
}

/// 画面から戻った集合の検査（**信用しない** — S89-6）。通れば、パスはすべて [`accept`] と同じ規則を満たす。
///
/// # Errors
/// 使えないパス・重なり・同じパスが 2 つ・上限。
pub fn check_returned(files: &[DraftFile], language: Language) -> Result<(), String> {
    let mut seen: Vec<DraftFile> = Vec::with_capacity(files.len());
    for file in files {
        if seen.iter().any(|f| f.path == file.path) {
            return Err(format!("files: `{}` が 2 つあります", file.path));
        }
        accept(&mut seen, &[], &file.path, &file.content, language)?;
    }
    Ok(())
}

fn check_path(path: &str, language: Language) -> Result<(), String> {
    let usable = split_relative(path).is_ok_and(|parts| {
        parts.iter().all(|part| check_new_name(part).is_ok())
            && (!is_root_skill_md(&parts) || parts == [SKILL_FILE])
    });
    if usable {
        return Ok(());
    }
    Err(match language {
        Language::Ja => format!(
            "`{path}` は使えないパスです。スキルのフォルダからの相対パスを `/` 区切りで書き、`..` や使えない文字（`: * ? \" < > |`）を避けてください。本体は `SKILL.md` の綴りのままにしてください。"
        ),
        Language::En => format!(
            "`{path}` is not a usable path. Write a path relative to the skill folder, separated by `/`, without `..` or the characters `: * ? \" < > |`. The main file must be spelled `SKILL.md`."
        ),
    })
}

/// 2 つのパスが同じフォルダの木に置けないか（大文字小文字だけの違い / 片方のファイルがもう片方のフォルダ）。
/// 同じパスは重なりではない（差し替え）。
fn clashes(a: &str, b: &str) -> bool {
    let (mut left, mut right) = (a.split('/'), b.split('/'));
    loop {
        match (left.next(), right.next()) {
            (None, None) => return false,
            (None, Some(_)) | (Some(_), None) => return true,
            (Some(x), Some(y)) if x == y => {}
            (Some(x), Some(y)) => return x.to_lowercase() == y.to_lowercase(),
        }
    }
}

/// 集合の検査の結果。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SetCheck {
    /// 直させる理由（村の言語）。空なら通った。
    pub problems: Vec<String>,
    /// 保存を止めない注意。
    pub warnings: Vec<DraftWarning>,
}

/// 集合を、今あるファイルに重ねた姿で検査する。
///
/// **`SKILL.md` を書き直していないときは、始める前からあった問題を数えない** — 用語集だけ直してと
/// 頼まれた生成役に、利用者が持ち込んだ問題まで直させると、頼んでいないファイルに手が入る。
/// `SKILL.md` がどこにも無いことだけは、いつも数える。
#[must_use]
pub fn check_set(name: &str, files: &[DraftFile], existing: &[ExistingFile], language: Language) -> SetCheck {
    let mut problems = problems_of(name, files, existing, language);
    let rewritten = files.iter().any(|f| f.path == SKILL_FILE);
    if !rewritten && existing.iter().any(|f| f.path == SKILL_FILE) {
        let before = problems_of(name, &[], existing, language);
        problems.retain(|p| !before.contains(p));
    }
    SetCheck { problems, warnings: warnings_of(files, existing) }
}

/// 重ねた姿での本文（下書きが先）。
fn effective<'a>(files: &'a [DraftFile], existing: &'a [ExistingFile], path: &str) -> Option<&'a str> {
    files
        .iter()
        .find(|f| f.path == path)
        .map(|f| f.content.as_str())
        .or_else(|| existing.iter().find(|f| f.path == path).and_then(|f| f.text.as_deref()))
}

fn problems_of(name: &str, files: &[DraftFile], existing: &[ExistingFile], language: Language) -> Vec<String> {
    let present = |path: &str| files.iter().any(|f| f.path == path) || existing.iter().any(|f| f.path == path);
    if !present(SKILL_FILE) {
        return vec![
            language
                .pick("`SKILL.md` がありません。スキルには必ず要ります。", "`SKILL.md` is missing. Every skill needs one.")
                .to_owned(),
        ];
    }
    // 見せていない SKILL.md（大きすぎる・文字でない）は、中身を知らないので検査しない。
    let Some(skill) = effective(files, existing, SKILL_FILE) else { return Vec::new() };
    let mut out = Vec::new();
    if let Err(problem) = crate::skills::parse(name, skill) {
        out.push(format!("SKILL.md: {}", problem.describe(language)));
    }
    for path in referenced_paths(skill) {
        if !present(&path) {
            out.push(match language {
                Language::Ja => format!("SKILL.md が `{path}` を指していますが、そのファイルがありません。書くか、指すのをやめてください。"),
                Language::En => format!("SKILL.md refers to `{path}`, but there is no such file. Write it or remove the reference."),
            });
        }
    }
    out
}

fn warnings_of(files: &[DraftFile], existing: &[ExistingFile]) -> Vec<DraftWarning> {
    let mut out = Vec::new();
    for file in files {
        let chars = file.content.chars().count();
        if chars > MAX_OUTPUT_CHARS {
            out.push(DraftWarning::TooLong { path: file.path.clone(), chars: u32::try_from(chars).unwrap_or(u32::MAX) });
        }
    }
    for file in files.iter().filter(|f| f.path != SKILL_FILE) {
        let base = file.path.rsplit('/').next().unwrap_or(&file.path);
        let mentioned = files
            .iter()
            .filter(|f| f.path != file.path)
            .map(|f| f.content.as_str())
            .chain(
                existing
                    .iter()
                    .filter(|e| !files.iter().any(|f| f.path == e.path))
                    .filter_map(|e| e.text.as_deref()),
            )
            .any(|text| text.contains(base));
        if !mentioned {
            out.push(DraftWarning::Unreferenced { path: file.path.clone() });
        }
    }
    out
}

/// 本文が指す付属ファイルのパス（出た順・重複なし）。
///
/// 拾うのは `references/` `assets/` `scripts/` で始まり、最後の部品に拡張子があるものだけ。
/// 前が `/` のもの（`data/references/x.md` や URL の途中）は、スキルのファイルとは限らないので拾わない
/// （`./references/x.md` は拾う）。`references/<名前>.md` のような穴あきの書き方も拾わない。
#[must_use]
pub fn referenced_paths(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for folder in ["references/", "assets/", "scripts/"] {
        for (at, _) in text.match_indices(folder) {
            let before = text[..at].strip_suffix("./").map_or(&text[..at], |rest| rest);
            if before.chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric() || "/\\_-.>}".contains(c)) {
                continue;
            }
            let rest = &text[at..];
            let end = rest.find(|c: char| !is_path_char(c)).unwrap_or(rest.len());
            // 穴あき（`references/<名前>.md` / `references/*.md` / `assets/{年}.md`）は実物の名前ではない。
            if rest[end..].starts_with(['<', '*', '{', '$']) {
                continue;
            }
            let path = rest[..end].trim_end_matches(['.', '/', '-']);
            let last = path.rsplit('/').next().unwrap_or("");
            let named = last.rsplit_once('.').is_some_and(|(stem, ext)| {
                !stem.is_empty() && !ext.is_empty() && ext.chars().all(|c| c.is_ascii_alphanumeric())
            });
            if named && !out.iter().any(|p| p == path) {
                out.push(path.to_owned());
            }
        }
    }
    out
}

/// 地の文の中でパスが続いているとみなす字。日本語のファイル名も拾うが、仮名と句読点では切る —
/// 「references/用語集.md を読み」の「を」は空白が無くても（`md` の後の仮名として）名前に入れない。
fn is_path_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "/._-+".contains(c) || (c.is_alphanumeric() && !('\u{3040}'..='\u{309f}').contains(&c))
}

/// 受け取った（まだ終わっていない）ときの道具の結果。
#[must_use]
pub fn received(path: &str, chars: usize, language: Language) -> String {
    match language {
        Language::Ja => {
            format!("`{path}` を受け取りました（{chars} 字）。続けて書くか、全部書き終えたら finish_draft を呼んでください。")
        }
        Language::En => {
            format!("Received `{path}` ({chars} characters). Keep writing, or call finish_draft once everything is written.")
        }
    }
}

/// `path` か `content` が文字列でないときの道具の結果。
#[must_use]
pub fn missing_args(language: Language) -> &'static str {
    language.pick(
        "`path` と `content` の両方を文字列で渡してください。",
        "Pass both `path` and `content` as strings.",
    )
}

/// 提示していない道具の結果。
#[must_use]
pub fn unknown_tool(language: Language) -> &'static str {
    language.pick(
        "その道具はここでは使えません。write_file と finish_draft を使ってください。",
        "That tool is not available here. Use write_file and finish_draft.",
    )
}

/// 検査に落ちたときの結果（道具の結果にも、道具なしで終えたときの利用者側の発話にも使う）。
#[must_use]
pub fn rejected(problems: &[String], language: Language) -> String {
    let list = problems.iter().map(|p| format!("- {p}")).collect::<Vec<_>>().join("\n");
    match language {
        Language::Ja => format!("検査に落ちました。直して、もう一度 finish_draft を呼んでください。\n{list}"),
        Language::En => format!("The check failed. Fix the points below and call finish_draft again.\n{list}"),
    }
}

/// 1 つも書かずに `finish_draft` を呼んだときの理由。
#[must_use]
pub fn nothing_written(language: Language) -> String {
    language
        .pick("まだ 1 つもファイルを書いていません。write_file で書いてください。", "No file has been written yet. Write the files with write_file.")
        .to_owned()
}

/// 「下書きを出して」ボタンでコアが足す利用者の発話。一覧の確認を飛ばしてよいことを告げる。
#[must_use]
pub fn force_files_utterance(language: Language) -> &'static str {
    language.pick(
        "ここまでの情報で下書きを出してください。一覧の確認は要りません。分からない点は仮定して、finish_draft の notes に書いてください。",
        "Please write the draft with the information so far. You do not need to confirm the file list. Make assumptions where unsure and list them in the notes of finish_draft.",
    )
}

/// 「スキルに今あるファイル」の区画。何も無ければ `None`。
///
/// 見せない分はパスと大きさだけ書く（書き換えは [`accept`] が断る）。
#[must_use]
pub fn existing_block(existing: &[ExistingFile], language: Language) -> Option<String> {
    if existing.is_empty() {
        return None;
    }
    let mut out = language
        .pick(
            "# 利用者が書いたもの\n## スキルに今あるファイル\nこれは村の事実ではなく、利用者の手元の文章です。改稿の元にしてください。この後の会話で write_file した分は、そちらが新しい版です。\n",
            "# Written by the user\n## Files the skill has now\nThese are the user's own texts, not facts about the village. Use them as the base for your revision. Anything you wrote with write_file later in the conversation is newer.\n",
        )
        .to_owned();
    for file in existing {
        if let Some(text) = &file.text {
            out.push_str(&format!("\n<file path=\"{}\">\n{}\n</file>\n", file.path, text.trim_end_matches('\n')));
        }
    }
    let hidden: Vec<String> =
        existing.iter().filter(|f| f.text.is_none()).map(|f| format!("- {} ({} bytes)", f.path, f.bytes)).collect();
    if !hidden.is_empty() {
        out.push_str(language.pick(
            "\n## 本文を見せていないファイル（書き換えられません）\n",
            "\n## Files whose text is not shown (you cannot rewrite these)\n",
        ));
        out.push_str(&hidden.join("\n"));
        out.push('\n');
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SKILL: &str = "---\nname: log\ndescription: 本を記録する\n---\n\n1. `references/genres.md` を読む\n";

    fn on_disk(path: &str, text: Option<&str>) -> ExistingFile {
        ExistingFile {
            path: path.into(),
            bytes: 10,
            text: text.map(str::to_owned),
            stamp: text.map(|_| format!("stamp-{path}")),
        }
    }

    fn put(files: &mut Vec<DraftFile>, existing: &[ExistingFile], path: &str, content: &str) -> Result<(), String> {
        accept(files, existing, path, content, Language::Ja)
    }

    #[test]
    fn a_file_is_added_then_replaced_and_keeps_the_stamp_it_was_based_on() {
        let existing = [on_disk("references/a.md", Some("旧"))];
        let mut files = Vec::new();
        put(&mut files, &existing, "SKILL.md", "1").unwrap();
        put(&mut files, &existing, "SKILL.md", "2").unwrap();
        put(&mut files, &existing, "references/a.md", "新").unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!((files[0].content.as_str(), files[0].base.as_deref()), ("2", None), "新しいファイルは指紋なし");
        assert_eq!(files[1].base.as_deref(), Some("stamp-references/a.md"));
    }

    #[test]
    fn unusable_paths_are_refused_and_leave_the_set_alone() {
        let mut files = Vec::new();
        for path in ["../x.md", "/x.md", "a\\b.md", "a//b.md", "", "references/", "con.md", "a?.md", "skill.md", "Skill.MD"] {
            assert!(put(&mut files, &[], path, "x").is_err(), "{path}");
        }
        assert!(files.is_empty());
        put(&mut files, &[], "references/SKILL.md", "x").expect("ルート以外の SKILL.md はふつうのファイル");
    }

    #[test]
    fn case_only_siblings_and_file_folder_overlaps_are_refused() {
        let existing = [on_disk("references/Terms.md", Some("x"))];
        let mut files = Vec::new();
        assert!(put(&mut files, &existing, "references/terms.md", "x").is_err(), "ディスクと大小だけ違う");
        assert!(put(&mut files, &existing, "References/other.md", "x").is_err(), "フォルダの大小だけ違う");
        assert!(put(&mut files, &existing, "references", "x").is_err(), "フォルダをファイルに");
        put(&mut files, &existing, "assets/a.md", "x").unwrap();
        assert!(put(&mut files, &existing, "assets/a.md/b.md", "x").is_err(), "ファイルをフォルダに");
        put(&mut files, &existing, "references/terms2.md", "x").unwrap();
    }

    /// 中身を知らずに上書きさせない（S89-5）。
    #[test]
    fn a_file_whose_text_was_not_shown_cannot_be_overwritten() {
        let existing = [on_disk("references/big.md", None)];
        let mut files = Vec::new();
        let refused = put(&mut files, &existing, "references/big.md", "x").unwrap_err();
        assert!(refused.contains("見せていません"), "{refused}");
        assert!(files.is_empty());
    }

    #[test]
    fn the_count_and_the_total_are_capped_but_a_replacement_is_not_a_new_file() {
        let mut files = Vec::new();
        for i in 0..MAX_DRAFT_FILES {
            put(&mut files, &[], &format!("references/{i}.md"), "x").unwrap();
        }
        assert!(put(&mut files, &[], "references/more.md", "x").is_err());
        put(&mut files, &[], "references/0.md", "y").expect("差し替えは数を増やさない");
        assert!(put(&mut files, &[], "references/0.md", &"あ".repeat(MAX_DRAFT_CHARS)).is_err(), "合計");
        assert_eq!(files[0].content, "y", "断ったら前のまま");
    }

    #[test]
    fn the_set_is_checked_over_the_files_on_disk() {
        let mut files = Vec::new();
        put(&mut files, &[], "SKILL.md", SKILL).unwrap();
        let check = check_set("log", &files, &[], Language::Ja);
        assert_eq!(check.problems.len(), 1, "{check:?}");
        assert!(check.problems[0].contains("references/genres.md"));
        let existing = [on_disk("references/genres.md", None)];
        assert!(check_set("log", &files, &existing, Language::Ja).problems.is_empty(), "ディスクにあればよい（見せていなくても）");
        put(&mut files, &[], "references/genres.md", "SF").unwrap();
        assert_eq!(check_set("log", &files, &[], Language::Ja), SetCheck::default());
        assert!(!check_set("other", &files, &[], Language::Ja).problems.is_empty(), "名前がフォルダと違う");
    }

    #[test]
    fn a_missing_skill_md_is_a_problem() {
        let mut files = Vec::new();
        put(&mut files, &[], "references/a.md", "x").unwrap();
        assert!(check_set("log", &files, &[], Language::Ja).problems[0].contains("SKILL.md"));
    }

    /// 頼んでいないファイルの古い問題を、生成役に直させない。
    #[test]
    fn problems_that_were_already_there_are_not_counted_unless_skill_md_is_rewritten() {
        let existing = [on_disk("SKILL.md", Some(SKILL)), on_disk("references/terms.md", Some("x"))];
        let mut files = Vec::new();
        put(&mut files, &existing, "references/terms.md", "y").unwrap();
        assert!(check_set("log", &files, &existing, Language::Ja).problems.is_empty());
        put(&mut files, &existing, "SKILL.md", SKILL).unwrap();
        assert_eq!(check_set("log", &files, &existing, Language::Ja).problems.len(), 1, "書き直したなら数える");
    }

    #[test]
    fn long_and_unmentioned_files_are_only_warned_about() {
        let mut files = Vec::new();
        put(&mut files, &[], "SKILL.md", SKILL).unwrap();
        put(&mut files, &[], "references/genres.md", &"あ".repeat(MAX_OUTPUT_CHARS + 1)).unwrap();
        put(&mut files, &[], "assets/lost.md", "x").unwrap();
        let check = check_set("log", &files, &[], Language::Ja);
        assert!(check.problems.is_empty());
        assert_eq!(
            check.warnings,
            vec![
                DraftWarning::TooLong { path: "references/genres.md".into(), chars: 12_001 },
                DraftWarning::Unreferenced { path: "assets/lost.md".into() },
            ]
        );
    }

    #[test]
    fn references_are_read_from_prose_code_and_links_but_not_from_other_trees() {
        let found = |text: &str| referenced_paths(text);
        assert_eq!(found("`references/a.md` と [表](assets/b-1.csv)、scripts/run.py。"), ["references/a.md", "assets/b-1.csv", "scripts/run.py"]);
        assert_eq!(found("./references/a.md を読む。references/a.md."), ["references/a.md"], "重複なし・文末の点を含めない");
        assert_eq!(found("references/用語集.mdを読み"), ["references/用語集.md"]);
        for other in [
            "references/ に置く",
            "<自分のフォルダ>/assets/log.md",
            "data/references/x.md",
            "https://example.com/assets/x.png",
            "references/<名前>.md",
            "references/*.md",
            "assets/{年}.md",
            "my-assets/x.md",
        ] {
            assert!(found(other).is_empty(), "{other}: {:?}", found(other));
        }
    }

    #[test]
    fn a_returned_set_is_checked_again() {
        let file = |path: &str| DraftFile { path: path.into(), content: "x".into(), base: None };
        assert!(check_returned(&[file("SKILL.md"), file("references/a.md")], Language::Ja).is_ok());
        assert!(check_returned(&[file("../../world.json")], Language::Ja).is_err());
        assert!(check_returned(&[file("a.md"), file("a.md")], Language::Ja).is_err());
    }

    #[test]
    fn the_existing_block_shows_text_and_only_names_the_hidden_ones() {
        assert_eq!(existing_block(&[], Language::Ja), None);
        let block = existing_block(&[on_disk("SKILL.md", Some("本文\n")), on_disk("assets/x.png", None)], Language::Ja).unwrap();
        assert!(block.contains("<file path=\"SKILL.md\">\n本文\n</file>"));
        assert!(block.contains("- assets/x.png (10 bytes)"));
    }

    /// 英語の村へ返す文に日本語を混ぜない。
    #[test]
    fn english_texts_have_no_japanese() {
        let en = Language::En;
        let japanese = |s: &str| s.chars().any(|c| ('\u{3040}'..='\u{30ff}').contains(&c) || ('\u{4e00}'..='\u{9fff}').contains(&c));
        let mut files = Vec::new();
        let mut texts = vec![
            accept(&mut files, &[], "../x", "x", en).unwrap_err(),
            accept(&mut files, &[on_disk("a.md", None)], "a.md", "x", en).unwrap_err(),
            accept(&mut files, &[on_disk("A.md", Some("x"))], "a.md", "x", en).unwrap_err(),
            accept(&mut files, &[], "a.md", &"x".repeat(MAX_DRAFT_CHARS + 1), en).unwrap_err(),
            received("a.md", 1, en),
            missing_args(en).to_owned(),
            unknown_tool(en).to_owned(),
            rejected(&["x".into()], en),
            nothing_written(en),
            force_files_utterance(en).to_owned(),
            existing_block(&[on_disk("a.md", None), on_disk("b.md", Some("x"))], en).unwrap(),
        ];
        texts.extend(check_set("log", &[], &[], en).problems);
        accept(&mut files, &[], "SKILL.md", "references/a.md", en).unwrap();
        texts.extend(check_set("log", &files, &[], en).problems);
        for spec in tool_specs(en) {
            texts.push(spec.description);
            texts.push(spec.parameters.to_string());
        }
        for text in texts {
            assert!(!japanese(&text), "{text}");
        }
    }
}
