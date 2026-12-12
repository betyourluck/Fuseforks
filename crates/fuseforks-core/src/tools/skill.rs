//! 同梱 `skill` — 選んだスキルの本文と付属ファイルを読む（Spec 83・`skills_contract` 8）。
//!
//! **読めるのはその個体が選んだ検査済みのスキルのフォルダの中だけ**（[`ToolContext::skill_dirs`]）。
//! `path` を省くと `SKILL.md` の本文（前付けを除く）、指定するとスキルのフォルダからの相対パス。
//! 囲いは `resolve_in_work_dir` と同じ形（canonicalize + 前方一致）。`scripts/` は読めるが実行はしない —
//! 実行は `run` の許可リストと承認を通ったものだけ（スキルを置くだけで実行が広がる経路を作らない）。
//!
//! 提示は `rag` と同じく `enabledTools` の外で、選んだ検査済みのスキルが 1 つ以上あるときだけ。

use std::path::{Component, Path};

use async_trait::async_trait;
use serde_json::Value;

use super::fs::{MAX_FILE_BYTES, MAX_OUTPUT_CHARS, looks_binary};
use crate::error::CoreResult;
use crate::llm::ToolSpec;
use crate::tool::{AgentTool, ToolContext};
use crate::world::Language;

/// 同梱 `skill` ツール本体。状態を持たない。
pub struct SkillTool;

#[async_trait]
impl AgentTool for SkillTool {
    fn name(&self) -> &str {
        "skill"
    }

    fn description(&self, language: Language) -> String {
        language
            .pick(
                "選んだスキルの手順（SKILL.md の本文）と、スキルのフォルダの付属ファイルを読む。\
                 スキルを使うときは、まず `name` だけで本文を読み、本文が名指しするファイルは `path` で読む。\
                 読めるのはスキルのフォルダの中だけで、ここから何かを実行することはできない。",
                "Read a chosen skill's instructions (the body of its SKILL.md) and the files in the \
                 skill's folder. To use a skill, first read the body with `name` alone, then read any file \
                 it names with `path`. Only files inside the skill's folder can be read, and nothing can be \
                 run from here.",
            )
            .to_owned()
    }

    fn parameters(&self, language: Language) -> Value {
        self.parameters_for(&[], language)
    }

    async fn spec_for(&self, ctx: &ToolContext) -> Option<ToolSpec> {
        if ctx.skill_dirs.is_empty() {
            return None;
        }
        let names: Vec<&str> = ctx.skill_dirs.iter().map(|(name, _)| name.as_str()).collect();
        Some(ToolSpec {
            name: self.name().to_owned(),
            description: self.description(ctx.language),
            parameters: self.parameters_for(&names, ctx.language),
        })
    }

    async fn call(&self, ctx: &ToolContext, args: &Value) -> CoreResult<String> {
        let ja = ctx.language == Language::Ja;
        let Some(name) = args.get("name").and_then(Value::as_str) else {
            return Ok(ctx.language.pick("`name` を指定してください。", "Specify `name`.").to_owned());
        };
        let Some((_, dir)) = ctx.skill_dirs.iter().find(|(selected, _)| selected == name) else {
            let names: Vec<&str> = ctx.skill_dirs.iter().map(|(n, _)| n.as_str()).collect();
            return Ok(if ja {
                format!("`{name}` は使えるスキルではありません。使えるのは {} です。", names.join(" / "))
            } else {
                format!("`{name}` is not an available skill. Available: {}.", names.join(" / "))
            });
        };
        let path = args.get("path").and_then(Value::as_str).map(str::trim).filter(|p| !p.is_empty());
        let (label, text) = match path {
            None => {
                let raw = match std::fs::read_to_string(dir.join(crate::skills::SKILL_FILE)) {
                    Ok(raw) => raw,
                    Err(err) => return Ok(format!("`{name}/SKILL.md`: {err}")),
                };
                match crate::skills::parse(name, &raw) {
                    Ok(parsed) => (format!("{name}/SKILL.md"), parsed.body),
                    Err(problem) => {
                        return Ok(if ja {
                            format!("`{name}` は今は使えない状態です（{problem:?}）。利用者に直してもらってください。")
                        } else {
                            format!("`{name}` cannot be used right now ({problem:?}). Ask the user to fix it.")
                        });
                    }
                }
            }
            Some(relative) => match read_inside(dir, relative) {
                Ok(text) => (format!("{name}/{relative}"), text),
                Err(reason) => return Ok(reason.message(name, relative, ctx.language)),
            },
        };
        Ok(clip(&label, &text, ctx.language))
    }
}

impl SkillTool {
    fn parameters_for(&self, names: &[&str], language: Language) -> Value {
        let d = |ja: &str, en: &str| language.pick(ja, en).to_owned();
        let mut name = serde_json::json!({
            "type": "string",
            "description": d("スキルの名前", "The skill's name"),
        });
        if !names.is_empty() {
            name["enum"] = serde_json::json!(names);
        }
        serde_json::json!({
            "type": "object",
            "properties": {
                "name": name,
                "path": {
                    "type": "string",
                    "description": d(
                        "スキルのフォルダからの相対パス（例: references/forms.md）。省くと SKILL.md の本文",
                        "A path relative to the skill's folder (e.g. references/forms.md). Omit it to read the body of SKILL.md",
                    ),
                },
            },
            "required": ["name"],
            "additionalProperties": false,
        })
    }
}

/// 付属ファイルを読めなかった理由。
enum Refused {
    Outside,
    Missing,
    NotAFile,
    TooLarge,
    Binary,
    Io(String),
}

impl Refused {
    fn message(&self, name: &str, relative: &str, language: Language) -> String {
        let ja = language == Language::Ja;
        match self {
            Self::Outside => if ja {
                format!("`{relative}` はスキル `{name}` のフォルダの外です。読めるのはスキルのフォルダの中だけです。")
            } else {
                format!("`{relative}` is outside the folder of skill `{name}`. Only files inside it can be read.")
            },
            Self::Missing => if ja {
                format!("スキル `{name}` に `{relative}` はありません。")
            } else {
                format!("Skill `{name}` has no `{relative}`.")
            },
            Self::NotAFile => if ja {
                format!("`{relative}` はファイルではありません。")
            } else {
                format!("`{relative}` is not a file.")
            },
            Self::TooLarge => if ja {
                format!("`{relative}` が大きすぎます（上限 {MAX_FILE_BYTES} bytes）。")
            } else {
                format!("`{relative}` is too large (limit {MAX_FILE_BYTES} bytes).")
            },
            Self::Binary => if ja {
                format!("`{relative}` は文字のファイルではありません。")
            } else {
                format!("`{relative}` is not a text file.")
            },
            Self::Io(err) => format!("`{name}/{relative}`: {err}"),
        }
    }
}

/// スキルのフォルダの中のファイルを読む。絶対パス・`..` は入口で断り、canonicalize の後の前方一致で
/// もう一度確かめる（シンボリックリンクで外へ出る形も止める）。
fn read_inside(dir: &Path, relative: &str) -> Result<String, Refused> {
    let rel = Path::new(relative);
    if rel.is_absolute() || rel.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir)) {
        return Err(Refused::Outside);
    }
    let root = dir.canonicalize().map_err(|e| Refused::Io(e.to_string()))?;
    let target = match dir.join(rel).canonicalize() {
        Ok(target) => target,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Err(Refused::Missing),
        Err(err) => return Err(Refused::Io(err.to_string())),
    };
    if !target.starts_with(&root) {
        return Err(Refused::Outside);
    }
    let meta = std::fs::metadata(&target).map_err(|e| Refused::Io(e.to_string()))?;
    if !meta.is_file() {
        return Err(Refused::NotAFile);
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(Refused::TooLarge);
    }
    let bytes = std::fs::read(&target).map_err(|e| Refused::Io(e.to_string()))?;
    if looks_binary(&bytes) {
        return Err(Refused::Binary);
    }
    String::from_utf8(bytes).map_err(|_| Refused::Binary)
}

/// 出力の上限（`file read` と同じ 12,000 字）。切ったら残りの字数と、分け方の案内を書く。
fn clip(label: &str, text: &str, language: Language) -> String {
    let total = text.chars().count();
    if total <= MAX_OUTPUT_CHARS {
        return format!("`{label}`\n{text}");
    }
    let head: String = text.chars().take(MAX_OUTPUT_CHARS).collect();
    let dropped = total - MAX_OUTPUT_CHARS;
    match language {
        Language::Ja => format!(
            "`{label}`（先頭 {MAX_OUTPUT_CHARS} 字。残り {dropped} 字は省略しました。\
             長い手順は references/ のファイルに分けると、必要な部分だけ読めます）\n{head}"
        ),
        Language::En => format!(
            "`{label}` (first {MAX_OUTPUT_CHARS} characters; the remaining {dropped} were omitted. \
             Splitting long instructions into files under references/ lets you read only what you need)\n{head}"
        ),
    }
}
