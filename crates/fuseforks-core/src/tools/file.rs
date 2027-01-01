//! 作業フォルダ内のファイル・フォルダを操作する同梱ツール（`file`）。
//!
//! 契約は `data_contract.yaml` の `file_tool_contract`（Spec 09 で凍結）。
//!
//! # なぜ 1 ツール + op 列挙なのか
//!
//! 操作ごとにツールを並べると、毎ターン運ぶスキーマの固定費が操作数ぶん増え、
//! モデルの選択肢も散る。`yq` が確立した「1 ツール + 閉じた op 列挙」を踏襲する。
//!
//! # 書き換え系（tools/edit.rs）との役割分担
//!
//! - `sd` / `yq` = **既存ファイルの部分編集**。二段階実行（preview → apply）で
//!   「何が変わったか」を会話に残す
//! - `file` = **存在そのものの操作**（作る・動かす・複製する・消す）と全文の読み書き
//!
//! 起点は実機の空転（2026-07-31）: 新規作成の手段が無いまま `sd` で作成を
//! 試み続けた。**禁止ではなく、その行動を選ぶ理由を消す**のが処方で、
//! 能力（本ツール）と案内（`sd` / `yq` の不在文言）の両方が要る。
//!
//! # 縮退の方向を安全側へ固定する
//!
//! - 削除は**ごみ箱へ移すだけ**。完全削除の経路は無く、ごみ箱が使えない環境では
//!   失敗として返す（黙って完全削除へフォールバックしない）
//! - 上書きは `overwrite: true` の明示が要る（既定は拒否して案内を返す）

use std::path::Path;

use async_trait::async_trait;
use serde_json::Value;

use crate::compute::spawn_rayon;
use crate::error::CoreResult;
use crate::tool::{AgentTool, ToolContext};
use crate::tools::fs::{
    BlackboardFence, MAX_FILE_BYTES, MAX_OUTPUT_CHARS, looks_binary, resolve_creatable,
    resolve_in_work_dir,
    work_dir_missing,
};

/// ファイル・フォルダを操作するツール。
pub struct FileTool;

#[async_trait]
impl AgentTool for FileTool {
    fn name(&self) -> &str {
        "file"
    }

    fn description(&self, language: crate::world::Language) -> String {
        language
            .pick(
                "作業フォルダ内のファイル・フォルダを操作する。\
                 **新しいファイルを作れる唯一のツール**（翻訳・要約・生成物の書き出しはこれを使う）。\
                 op で操作を選ぶ: read（全文を読む）/ write（新規作成・全文置換）/ \
                 append（末尾に continuation を足す）/ mkdir（フォルダ作成）/ \
                 move（移動・改名）/ copy（複製）/ remove（ごみ箱へ移す）。\
                 **長い文章を書くときは write で書き始め、append で継ぎ足すこと。** \
                 1 回の応答で出せる量には上限があり、write は毎回全文を運ぶので、\
                 長い成果物を write だけで作ろうとすると途中で切れる。\
                 既にあるファイルの**一部だけ**を直すなら sd / yq のほうが安く確実。\
                 削除はごみ箱へ移すだけで、完全には消さない。",
                "Work with files and folders in the working folder. \
                 **The only tool that can create new files** (use it to write out \
                 translations, summaries and other deliverables). Pick an operation \
                 with op: read (whole file) / write (create or replace in full) / \
                 append (add a continuation at the end) / mkdir / move (move or \
                 rename) / copy / remove (moves to the recycle bin). \
                 **For long documents, start with write and keep going with \
                 append.** A single response has an output limit and write carries \
                 the full text every time, so building a long file with write alone \
                 gets cut off midway. To change **only part of** an existing file, \
                 sd / yq are cheaper and safer. \
                 Removal only moves to the recycle bin; nothing is deleted for good.",
            )
            .to_owned()
    }

    fn parameters(&self, language: crate::world::Language) -> Value {
        let d = |ja: &str, en: &str| language.pick(ja, en).to_owned();
        serde_json::json!({
            "type": "object",
            "properties": {
                "op": {
                    "type": "string",
                    "enum": ["read", "write", "append", "mkdir", "move", "copy", "remove"],
                    "description": d("操作。read=読む / write=書く（全文置換）/ append=末尾へ追記 / mkdir=フォルダ作成 / move=移動・改名 / copy=複製 / remove=ごみ箱へ",
                                     "Operation: read / write (replace in full) / append / mkdir / move (move or rename) / copy / remove (to recycle bin)")
                },
                "path": {
                    "type": "string",
                    "description": d("対象の相対パス（作業フォルダ起点）",
                                     "Relative path of the target (rooted at the working folder)")
                },
                "content": {
                    "type": "string",
                    "description": d("write で書き込む全文、または append で末尾へ足す続き",
                                     "Full text to write (write), or the continuation to add at the end (append)")
                },
                "to": {
                    "type": "string",
                    "description": d("move / copy の宛先の相対パス",
                                     "Destination relative path for move / copy")
                },
                "overwrite": {
                    "type": "boolean",
                    "description": d("既存を上書きするか。既定 false（既存があれば拒否する）",
                                     "Overwrite an existing file. Defaults to false (refuses if the target exists)")
                }
            },
            "required": ["op", "path"],
            "additionalProperties": false
        })
    }

    async fn call(&self, ctx: &ToolContext, args: &Value) -> CoreResult<String> {
        let Some(work_dir) = ctx.work_dir.clone() else {
            return Ok(work_dir_missing());
        };
        let (Some(op), Some(path)) = (
            args.get("op").and_then(Value::as_str),
            args.get("path").and_then(Value::as_str),
        ) else {
            return Ok("引数 `op` と `path` が必要です。".into());
        };
        let (op, path) = (op.to_owned(), path.to_owned());
        let content = args
            .get("content")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let to = args.get("to").and_then(Value::as_str).map(str::to_owned);
        let overwrite = args
            .get("overwrite")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        // `blackboard/` の囲い（Spec 55）。書き込み系の op が、対象を解決した直後に通す。
        let fence = BlackboardFence::new(ctx);

        // ファイル I/O は Tokio ワーカーを塞がない側へ逃がす（既存ツールと同じ規律）。
        spawn_rayon(move || {
            run_file(&work_dir, &fence, &op, &path, content.as_deref(), to.as_deref(), overwrite)
        })
            .await
    }
}

/// `file` 本体。ブロッキングして良い文脈で呼ぶ。
fn run_file(
    work_dir: &Path,
    fence: &BlackboardFence,
    op: &str,
    user_path: &str,
    content: Option<&str>,
    to: Option<&str>,
    overwrite: bool,
) -> String {
    match op {
        "read" => run_read(work_dir, user_path),
        "write" => match content {
            Some(content) => run_write(work_dir, fence, user_path, content, overwrite),
            None => "write には `content`（書き込む全文）が必要です。".to_owned(),
        },
        "append" => match content {
            Some(content) => run_append(work_dir, fence, user_path, content),
            None => "append には `content`（末尾へ足す続き）が必要です。".to_owned(),
        },
        "mkdir" => run_mkdir(work_dir, fence, user_path),
        "move" | "copy" => match to {
            Some(to) => run_transfer(work_dir, fence, user_path, to, overwrite, op == "move"),
            None => format!("{op} には `to`（宛先の相対パス）が必要です。"),
        },
        "remove" => run_remove(work_dir, fence, user_path),
        other => format!(
            "`{other}` は使えない操作です。op は read / write / append / mkdir / move / copy / remove のいずれかです。"
        ),
    }
}

/// 全文を読む。上限とバイナリ拒否は読み取り系と同じ規律。
fn run_read(work_dir: &Path, user_path: &str) -> String {
    let (path, display) = match resolve_in_work_dir(work_dir, user_path) {
        Ok(resolved) => resolved,
        Err(message) => return message,
    };
    if !path.is_file() {
        return format!("`{display}` はファイルではありません。");
    }
    if path.metadata().map(|m| m.len()).unwrap_or(0) > MAX_FILE_BYTES {
        return format!("`{display}` が大きすぎます（上限 {MAX_FILE_BYTES} bytes）。grep で必要な箇所だけを探してください。");
    }

    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) => return format!("`{display}` を読めません: {err}"),
    };
    if looks_binary(&bytes) {
        return format!("`{display}` はバイナリファイルのため読めません。");
    }
    let Ok(text) = String::from_utf8(bytes) else {
        return format!("`{display}` は UTF-8 ではないため読めません。");
    };

    // 出力は必ず有界。打ち切りは黙って行わず、落とした量を書く
    // （silent truncation は「全部読んだ」と誤読される）。
    //
    // **落とした量を書くだけでは足りない。** この op には続きを取る引数が無いので、
    // 「続きは無い」と「代わりに何をするか」を名指ししないと、モデルは同じ引数で
    // 読み直すしかなくなる。実機で発生した — 61,891 字の data_contract.yaml を
    // 読ませたら 2 回同じ結果が返り、3 回目を RepeatGuard が止め、その周のツールが
    // それ 1 本だったのでターンごと落ちた（failures.md #44）。
    if text.chars().count() > MAX_OUTPUT_CHARS {
        let head: String = text.chars().take(MAX_OUTPUT_CHARS).collect();
        let dropped = text.chars().count() - MAX_OUTPUT_CHARS;
        return format!(
            "`{display}`（先頭 {MAX_OUTPUT_CHARS} 字。残り {dropped} 字は省略しました）\n{head}\n\
             （**続きを読む方法はありません。**同じ引数で読み直しても同じ範囲が返ります。\
             残りが要るなら `grep` で必要な箇所を探してください）"
        );
    }
    format!("`{display}`\n{text}")
}

/// 全文を書く。**既存は `overwrite: true` が無い限り拒否**する。
fn run_write(
    work_dir: &Path,
    fence: &BlackboardFence,
    user_path: &str,
    content: &str,
    overwrite: bool,
) -> String {
    let (path, display) = match resolve_creatable(work_dir, user_path) {
        Ok(resolved) => resolved,
        Err(message) => return message,
    };
    if let Some(refusal) = fence.refuse(work_dir, &path, "file", "write") {
        return refusal;
    }

    if path.is_dir() {
        return format!("`{display}` はフォルダです。ファイルとして書き込めません。");
    }
    let existed = path.is_file();
    if existed && !overwrite {
        return format!(
            "`{display}` は既にあります。書き込んでいません。\
             一部だけ直すなら sd / yq を、全文を置き換えるなら overwrite: true を付けて再実行してください。"
        );
    }
    if content.len() as u64 > MAX_FILE_BYTES {
        return format!("内容が大きすぎます（上限 {MAX_FILE_BYTES} bytes）。分割して書いてください。");
    }

    // 親フォルダは自動で作る。深い階層への 1 回の書き込みで mkdir を
    // 強制すると、モデルが 2 呼び出しに割るだけで得るものが無い。
    if let Some(parent) = path.parent()
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        return format!("`{display}` の親フォルダを作れません: {err}");
    }
    if let Err(err) = std::fs::write(&path, content) {
        return format!("`{display}` を書けません: {err}");
    }

    let chars = content.chars().count();
    if existed {
        format!("`{display}` を上書きしました（{chars} 字）。")
    } else {
        format!("`{display}` を作成しました（{chars} 字）。")
    }
}

/// 末尾へ継ぎ足す（Spec 09 rev2 で追加）。
///
/// # なぜ席を作ったか
///
/// 起票時は「`read` → `write(overwrite)` で表現できる」として持たせなかったが、
/// **実測でその表現が成立しないと分かった**（2026-07-31。failures.md #40 の続き）。
/// `write` は毎回全文を運ぶので、800 行のファイルを 100 行ずつ 8 回に分けても
/// 最後の `write` は 800 行を 1 応答で出す必要があり、**出力上限の天井は下がらない**。
/// 加えて累計出力が 100+200+…+800 ≒ 3,600 行分、元ファイルの 4.5 倍になる。
/// 分割は「重くなる」のではなく**成立しない**というのが実測の結論で、
/// 長い成果物を作る経路には追記が構造的に要る。
///
/// # 新規作成も許す
///
/// 不在なら新規作成として扱う。「まず `write`、次から `append`」を強制すると、
/// モデルは 1 件目だけ別の op を選ぶ必要があり、間違えたときの失敗
/// （「ファイルがありません」）が本筋と無関係な所で出る。
/// **`write` と違って上書きゲートは要らない** — 追記は既存の内容を壊さない。
fn run_append(work_dir: &Path, fence: &BlackboardFence, user_path: &str, content: &str) -> String {
    use std::io::Write;

    let (path, display) = match resolve_creatable(work_dir, user_path) {
        Ok(resolved) => resolved,
        Err(message) => return message,
    };
    if let Some(refusal) = fence.refuse(work_dir, &path, "file", "append") {
        return refusal;
    }

    if path.is_dir() {
        return format!("`{display}` はフォルダです。ファイルとして追記できません。");
    }
    // 追記後の大きさで上限を見る。1 回ぶんだけ見ると、小さな追記の繰り返しで
    // 無制限に太らせられる（読めなくなるファイルを作らせない）。
    let existing = path.metadata().map(|m| m.len()).unwrap_or(0);
    if existing.saturating_add(content.len() as u64) > MAX_FILE_BYTES {
        return format!(
            "追記すると `{display}` が大きすぎます（上限 {MAX_FILE_BYTES} bytes）。\
             ファイルを分けてください。"
        );
    }

    if let Some(parent) = path.parent()
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        return format!("`{display}` の親フォルダを作れません: {err}");
    }

    let created = !path.is_file();
    let opened = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path);
    let mut handle = match opened {
        Ok(handle) => handle,
        Err(err) => return format!("`{display}` を開けません: {err}"),
    };
    if let Err(err) = handle.write_all(content.as_bytes()) {
        return format!("`{display}` へ追記できません: {err}");
    }

    let chars = content.chars().count();
    if created {
        format!("`{display}` を作成し、{chars} 字を書きました。")
    } else {
        format!("`{display}` の末尾へ {chars} 字を追記しました（合計 {} bytes）。", existing + content.len() as u64)
    }
}

/// フォルダを作る（中間も含めて）。
fn run_mkdir(work_dir: &Path, fence: &BlackboardFence, user_path: &str) -> String {
    let (path, display) = match resolve_creatable(work_dir, user_path) {
        Ok(resolved) => resolved,
        Err(message) => return message,
    };
    if let Some(refusal) = fence.refuse(work_dir, &path, "file", "mkdir") {
        return refusal;
    }
    if path.is_dir() {
        return format!("`{display}` は既にあります（作成は不要です）。");
    }
    if path.is_file() {
        return format!("`{display}` は同名のファイルが既にあります。");
    }
    match std::fs::create_dir_all(&path) {
        Ok(()) => format!("`{display}` を作成しました。"),
        Err(err) => format!("`{display}` を作れません: {err}"),
    }
}

/// 移動（改名）と複製。**両端とも境界内であることを検査する。**
fn run_transfer(
    work_dir: &Path,
    fence: &BlackboardFence,
    user_path: &str,
    to: &str,
    overwrite: bool,
    is_move: bool,
) -> String {
    let verb = if is_move { "移動" } else { "複製" };

    // 移動元は実在必須。宛先は実在しなくてよい（片端だけの検査は囲いの穴になる）。
    let (source, source_display) = match resolve_in_work_dir(work_dir, user_path) {
        Ok(resolved) => resolved,
        Err(message) => return message,
    };
    let (dest, dest_display) = match resolve_creatable(work_dir, to) {
        Ok(resolved) => resolved,
        Err(message) => return message,
    };

    // `blackboard/` の囲い。**move は元か宛先のどちらかが下なら塞ぐ**（元の削除を伴う）。
    // **copy は宛先だけで見る** — 外への copy は `blackboard/` を 1 バイトも変えない読み取り。
    let op = if is_move { "move" } else { "copy" };
    let fenced = if is_move { [Some(&source), Some(&dest)] } else { [None, Some(&dest)] };
    for path in fenced.into_iter().flatten() {
        if let Some(refusal) = fence.refuse(work_dir, path, "file", op) {
            return refusal;
        }
    }

    if source == dest {
        return format!("移動元と宛先が同じです（`{source_display}`）。何もしていません。");
    }
    if dest.exists() && !overwrite {
        return format!(
            "`{dest_display}` は既にあります。{verb}していません。\
             置き換えるなら overwrite: true を付けて再実行してください。"
        );
    }
    if !is_move && source.is_dir() {
        return format!(
            "`{source_display}` はフォルダです。フォルダの複製には対応していません\
             （move なら フォルダのまま移動できます）。"
        );
    }
    // **宛先がフォルダなら上書きしない**（2026-10-30 の監査）。上書きはごみ箱を通らないので、
    // フォルダへ掛けると中身ごと戻せない削除になる。`a.txt` を `src` へ置き換えたい依頼は
    // 実在しない（`src/a.txt` を指すつもりの取り違えが大半）ので、名指しで断って次の手を書く。
    if dest.is_dir() {
        return format!(
            "`{dest_display}` はフォルダです。フォルダへの上書きはできません。\
             中へ入れるなら `{dest_display}/<ファイル名>` のように宛先をファイルで指定してください。"
        );
    }
    if let Some(parent) = dest.parent()
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        return format!("`{dest_display}` の親フォルダを作れません: {err}");
    }
    // 上書きの宛先は先に退ける。rename はプラットフォームで挙動が割れ
    // （Windows は既存宛先で失敗しうる）、copy は黙って潰す。
    if dest.exists()
        && overwrite
        && let Err(err) = std::fs::remove_file(&dest)
    {
        return format!("`{dest_display}` を置き換えられません: {err}");
    }

    let result = if is_move {
        std::fs::rename(&source, &dest)
    } else {
        std::fs::copy(&source, &dest).map(|_| ())
    };
    match result {
        Ok(()) => format!("`{source_display}` を `{dest_display}` へ{verb}しました。"),
        Err(err) => format!("`{source_display}` を{verb}できません: {err}"),
    }
}

/// **ごみ箱へ移す。** 完全削除の経路は無い。
fn run_remove(work_dir: &Path, fence: &BlackboardFence, user_path: &str) -> String {
    let (path, display) = match resolve_in_work_dir(work_dir, user_path) {
        Ok(resolved) => resolved,
        Err(message) => return message,
    };
    if let Some(refusal) = fence.refuse(work_dir, &path, "file", "remove") {
        return refusal;
    }

    // 作業フォルダそのものを消させない。囲いの中で最も壊れるのがここ。
    if work_dir.canonicalize().map(|root| root == path).unwrap_or(false) {
        return "作業フォルダそのものは削除できません。".to_owned();
    }

    match trash::delete(&path) {
        Ok(()) => format!("`{display}` をごみ箱へ移しました（完全には削除していません）。"),
        // ごみ箱が使えない環境（一部の Linux 構成・ネットワークドライブ）。
        // 黙って完全削除へ倒さない — 取り消せない操作へ勝手に格上げしない。
        Err(err) => format!(
            "`{display}` をごみ箱へ移せません: {err}\n\
             この環境ではごみ箱が使えないようです。完全削除は行わないので、利用者に削除を頼んでください。"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AgentId;

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "fuseforks-file-{tag}-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn write(&self, rel: &str, content: &str) {
            let path = self.0.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }

        fn read(&self, rel: &str) -> String {
            std::fs::read_to_string(self.0.join(rel)).unwrap()
        }

        fn exists(&self, rel: &str) -> bool {
            self.0.join(rel).exists()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn ctx_with(work_dir: Option<&Path>) -> ToolContext {
        ToolContext {
            agent_id: AgentId::from("agent_01"),
            work_dir: work_dir.map(Path::to_path_buf),
            cancel: None,
            rag_roots: Vec::new(),
            skill_dirs: Vec::new(),
            agent_names: Vec::new(),
            uses_blackboard: true,
            language: crate::world::Language::Ja,
            run_approval: crate::command::RunApproval::Required,
            judges_dir: None,
            turn_images: None,
            allow_goal_suggestions: false,
            turn_origin: None,
        }
    }

    async fn call(dir: &TempDir, args: Value) -> String {
        FileTool.call(&ctx_with(Some(&dir.0)), &args).await.unwrap()
    }

    #[tokio::test]
    async fn without_a_work_dir_it_explains_how_to_enable_it() {
        let reply = FileTool
            .call(&ctx_with(None), &serde_json::json!({ "op": "read", "path": "a.txt" }))
            .await
            .unwrap();
        assert!(reply.contains("作業フォルダ"), "有効化の道筋を案内すること: {reply}");
    }

    #[tokio::test]
    async fn write_creates_a_new_file_including_parent_folders() {
        let dir = TempDir::new("write-new");
        let reply = call(
            &dir,
            serde_json::json!({ "op": "write", "path": "docs/en/README.md", "content": "# Title\n" }),
        )
        .await;

        assert!(reply.contains("作成しました"), "{reply}");
        assert_eq!(dir.read("docs/en/README.md"), "# Title\n");
    }

    #[tokio::test]
    async fn write_refuses_an_existing_file_and_points_at_the_alternatives() {
        let dir = TempDir::new("write-existing");
        dir.write("a.txt", "元の内容");

        let reply = call(
            &dir,
            serde_json::json!({ "op": "write", "path": "a.txt", "content": "新しい内容" }),
        )
        .await;

        assert!(reply.contains("既にあります"), "{reply}");
        // 次の一手を必ず示す（拒否だけだと同じ呼び出しを繰り返す）。
        assert!(reply.contains("sd") && reply.contains("overwrite"), "{reply}");
        assert_eq!(dir.read("a.txt"), "元の内容", "拒否経路では書かない");
    }

    #[tokio::test]
    async fn write_with_overwrite_replaces_the_file() {
        let dir = TempDir::new("write-overwrite");
        dir.write("a.txt", "元の内容");

        let reply = call(
            &dir,
            serde_json::json!({ "op": "write", "path": "a.txt", "content": "新しい内容", "overwrite": true }),
        )
        .await;

        assert!(reply.contains("上書きしました"), "{reply}");
        assert_eq!(dir.read("a.txt"), "新しい内容");
    }

    #[tokio::test]
    async fn read_returns_the_whole_text() {
        let dir = TempDir::new("read");
        dir.write("a.txt", "本文\n2 行目\n");

        let reply = call(&dir, serde_json::json!({ "op": "read", "path": "a.txt" })).await;
        assert!(reply.contains("本文") && reply.contains("2 行目"), "{reply}");
    }

    #[tokio::test]
    async fn read_announces_the_cut_instead_of_truncating_silently() {
        let dir = TempDir::new("read-long");
        dir.write("big.txt", &"あ".repeat(MAX_OUTPUT_CHARS + 500));

        let reply = call(&dir, serde_json::json!({ "op": "read", "path": "big.txt" })).await;
        assert!(reply.contains("省略しました"), "落とした量を明示すること: 先頭 80 字 = {}", &reply[..80.min(reply.len())]);
    }

    /// 打ち切りは**次の手まで名指しする**こと。
    ///
    /// 落とした量を書くだけでは、続きを取る引数が無いこの op では出口が無い。
    /// 出口の無い打ち切りに当たったモデルは同じ引数で読み直すしかなく、
    /// RepeatGuard に止められてターンごと落ちる（実機で発生。failures.md #44）。
    /// 同梱の他の打ち切り（grep / diff / sd / yq）は 4 つとも名指ししており、
    /// **`file read` だけが漏れていた**。
    #[tokio::test]
    async fn a_cut_read_names_what_to_do_instead() {
        let dir = TempDir::new("read-long-exit");
        dir.write("big.txt", &"あ".repeat(MAX_OUTPUT_CHARS + 500));

        let reply = call(&dir, serde_json::json!({ "op": "read", "path": "big.txt" })).await;

        assert!(
            reply.contains("続きを読む方法はありません"),
            "読み直しても同じだと明示すること（これが無いと同じ引数で呼び直す）"
        );
        assert!(
            reply.contains("grep"),
            "代わりに使う道具を名指しすること"
        );
    }

    /// **長い成果物は write で始めて append で継ぎ足せること。**
    ///
    /// これができないと、分割しても最後の write が全文を運ぶことになり、
    /// 出力上限の天井が下がらない（Spec 09 Notes 3 の発火根拠）。
    #[tokio::test]
    async fn append_builds_a_long_document_in_chunks() {
        let dir = TempDir::new("append-chunks");

        let first = call(
            &dir,
            serde_json::json!({ "op": "write", "path": "out/README_en.md", "content": "# Title\n" }),
        )
        .await;
        assert!(first.contains("作成しました"), "{first}");

        for chunk in ["## A\nbody a\n", "## B\nbody b\n"] {
            let reply = call(
                &dir,
                serde_json::json!({ "op": "append", "path": "out/README_en.md", "content": chunk }),
            )
            .await;
            assert!(reply.contains("追記しました"), "{reply}");
        }

        // 継ぎ目が壊れず、順序どおりに積まれること。
        assert_eq!(
            dir.read("out/README_en.md"),
            "# Title\n## A\nbody a\n## B\nbody b\n"
        );
    }

    #[tokio::test]
    async fn append_creates_the_file_when_missing() {
        // 「1 件目だけ write」を強制すると、間違えたときの失敗が本筋と
        // 無関係な所（ファイルがありません）で出る。不在は新規作成として扱う。
        let dir = TempDir::new("append-new");
        let reply = call(
            &dir,
            serde_json::json!({ "op": "append", "path": "new.md", "content": "始まり\n" }),
        )
        .await;

        assert!(reply.contains("作成し"), "{reply}");
        assert_eq!(dir.read("new.md"), "始まり\n");
    }

    #[tokio::test]
    async fn append_refuses_to_escape_the_work_dir() {
        let dir = TempDir::new("append-escape");
        let reply = call(
            &dir,
            serde_json::json!({ "op": "append", "path": "../escape.txt", "content": "x" }),
        )
        .await;
        assert!(reply.contains("作業フォルダの外"), "{reply}");
    }

    #[tokio::test]
    async fn mkdir_creates_intermediate_folders() {
        let dir = TempDir::new("mkdir");
        let reply = call(&dir, serde_json::json!({ "op": "mkdir", "path": "a/b/c" })).await;

        assert!(reply.contains("作成しました"), "{reply}");
        assert!(dir.0.join("a/b/c").is_dir());
    }

    #[tokio::test]
    async fn move_relocates_and_copy_duplicates() {
        let dir = TempDir::new("transfer");
        dir.write("src/a.txt", "中身");

        let moved = call(
            &dir,
            serde_json::json!({ "op": "move", "path": "src/a.txt", "to": "dst/b.txt" }),
        )
        .await;
        assert!(moved.contains("移動しました"), "{moved}");
        assert!(!dir.exists("src/a.txt"), "move は元を残さない");
        assert_eq!(dir.read("dst/b.txt"), "中身");

        let copied = call(
            &dir,
            serde_json::json!({ "op": "copy", "path": "dst/b.txt", "to": "dst/c.txt" }),
        )
        .await;
        assert!(copied.contains("複製しました"), "{copied}");
        assert_eq!(dir.read("dst/b.txt"), "中身", "copy は元を残す");
        assert_eq!(dir.read("dst/c.txt"), "中身");
    }

    #[tokio::test]
    async fn transfer_refuses_an_existing_destination_without_overwrite() {
        let dir = TempDir::new("transfer-existing");
        dir.write("a.txt", "A");
        dir.write("b.txt", "B");

        let reply = call(
            &dir,
            serde_json::json!({ "op": "move", "path": "a.txt", "to": "b.txt" }),
        )
        .await;

        assert!(reply.contains("既にあります"), "{reply}");
        assert_eq!(dir.read("a.txt"), "A", "拒否経路では動かさない");
        assert_eq!(dir.read("b.txt"), "B");

        let forced = call(
            &dir,
            serde_json::json!({ "op": "move", "path": "a.txt", "to": "b.txt", "overwrite": true }),
        )
        .await;
        assert!(forced.contains("移動しました"), "{forced}");
        assert_eq!(dir.read("b.txt"), "A");
    }

    #[tokio::test]
    async fn remove_moves_to_the_trash_and_says_so() {
        let dir = TempDir::new("remove");
        dir.write("a.txt", "消す対象");

        let reply = call(&dir, serde_json::json!({ "op": "remove", "path": "a.txt" })).await;

        if reply.contains("ごみ箱へ移せません") {
            // ごみ箱が無い環境。**完全削除へ倒していない**ことがここの契約。
            assert!(dir.exists("a.txt"), "失敗時にファイルを消してしまわないこと");
            assert!(reply.contains("完全削除は行わない"), "{reply}");
            return;
        }
        assert!(reply.contains("ごみ箱"), "{reply}");
        assert!(!dir.exists("a.txt"), "場所からは消えること");
    }

    #[tokio::test]
    async fn the_work_dir_itself_cannot_be_removed() {
        let dir = TempDir::new("remove-root");
        let reply = call(&dir, serde_json::json!({ "op": "remove", "path": "." })).await;

        assert!(reply.contains("作業フォルダそのもの"), "{reply}");
        assert!(dir.0.is_dir());
    }

    /// 2026-10-30 の監査。`to: "./"` は `"."` の字面の検査を抜けて作業フォルダに解決し、
    /// `overwrite: true` が宛先を先に退ける = `remove_dir_all(作業フォルダ)` だった。
    #[tokio::test]
    async fn the_work_dir_itself_cannot_be_a_transfer_destination() {
        let dir = TempDir::new("transfer-root");
        dir.write("a.txt", "A");
        dir.write("blackboard/doing/agent_1 - 仕事.md", "付箋");

        for to in ["./", "./.", "a/.."] {
            for op in ["move", "copy"] {
                let reply = call(
                    &dir,
                    serde_json::json!({ "op": op, "path": "a.txt", "to": to, "overwrite": true }),
                )
                .await;
                assert!(
                    reply.contains("作業フォルダそのもの") || reply.contains("作業フォルダの外"),
                    "{op} to `{to}`: {reply}"
                );
            }
        }
        assert_eq!(dir.read("a.txt"), "A", "元も宛先も 1 バイトも動かない");
        assert!(dir.exists("blackboard/doing/agent_1 - 仕事.md"), "作業フォルダの中身が残る");
    }

    /// 同じ監査。宛先が既存のフォルダでも、上書きは木ごとの永久削除になっていた。
    #[tokio::test]
    async fn overwrite_never_removes_a_directory() {
        let dir = TempDir::new("transfer-dir-dest");
        dir.write("a.txt", "A");
        dir.write("src/keep.txt", "残る");

        for op in ["move", "copy"] {
            let reply = call(
                &dir,
                serde_json::json!({ "op": op, "path": "a.txt", "to": "src", "overwrite": true }),
            )
            .await;
            assert!(reply.contains("フォルダへの上書きはできません"), "{op}: {reply}");
            assert!(reply.contains("src/<ファイル名>"), "次の手を書く: {reply}");
        }
        assert_eq!(dir.read("src/keep.txt"), "残る");
        assert_eq!(dir.read("a.txt"), "A");

        // 元ファイルが宛先フォルダの中にある形（`src/a.txt` → `src`）も同じ門で止まる。
        let reply = call(
            &dir,
            serde_json::json!({ "op": "move", "path": "src/keep.txt", "to": "src", "overwrite": true }),
        )
        .await;
        assert!(reply.contains("フォルダへの上書きはできません"), "{reply}");
        assert_eq!(dir.read("src/keep.txt"), "残る");
    }

    #[tokio::test]
    async fn every_op_refuses_paths_that_escape_the_work_dir() {
        let dir = TempDir::new("escape");
        dir.write("src/a.txt", "中身");

        for args in [
            serde_json::json!({ "op": "write", "path": "../escape.txt", "content": "x" }),
            serde_json::json!({ "op": "write", "path": "src/../../escape.txt", "content": "x" }),
            serde_json::json!({ "op": "mkdir", "path": "../escape" }),
            serde_json::json!({ "op": "move", "path": "src/a.txt", "to": "../escape.txt" }),
            serde_json::json!({ "op": "copy", "path": "src/a.txt", "to": "../escape.txt" }),
            serde_json::json!({ "op": "remove", "path": "../" }),
        ] {
            let reply = call(&dir, args.clone()).await;
            assert!(
                reply.contains("作業フォルダの外") || reply.contains("見つかりません"),
                "{args} が拒否されること: {reply}"
            );
        }
        assert_eq!(dir.read("src/a.txt"), "中身", "どの経路でも元は無傷");
    }

    #[tokio::test]
    async fn an_unknown_op_lists_the_available_ones() {
        // 例に使う op は「実装していないもの」であること。append は rev2 で
        // 実装されたので、ここが落ちて例の差し替えが必要になった（正しい挙動）。
        let dir = TempDir::new("unknown-op");
        let reply = call(&dir, serde_json::json!({ "op": "chmod", "path": "a.txt" })).await;
        assert!(reply.contains("read") && reply.contains("append"), "{reply}");
    }

    #[tokio::test]
    async fn binary_files_are_refused_on_read() {
        let dir = TempDir::new("binary");
        std::fs::write(dir.0.join("bin.dat"), [0u8, 1, 2, 0, 3]).unwrap();

        let reply = call(&dir, serde_json::json!({ "op": "read", "path": "bin.dat" })).await;
        assert!(reply.contains("バイナリ"), "{reply}");
    }

    /// 判断役の `judges/`（Spec 62 の囲い）。**作業フォルダがワークスペースそのものの村**で、書き込み系は
    /// 断り、読み取りと囲いの外は通す。片方だけだと「全部断る」も「全部通す」も緑になる。
    #[tokio::test]
    async fn writes_under_the_judges_dir_are_refused_when_the_work_dir_is_the_workspace() {
        let dir = TempDir::new("judges-fence");
        dir.write("judges/router/judge.toml", "元の規則");
        let mut ctx = ctx_with(Some(&dir.0));
        ctx.judges_dir = Some(dir.0.join("judges"));

        let over = FileTool
            .call(&ctx, &serde_json::json!({ "op": "write", "path": "judges/router/judge.toml", "content": "x", "overwrite": true }))
            .await
            .unwrap();
        assert!(over.contains("`judges/`"), "{over}");
        assert_eq!(dir.read("judges/router/judge.toml"), "元の規則", "書き換わっていない");
        // まだ無い判断役の置き場を作る書き込みも断る。
        let fresh = FileTool
            .call(&ctx, &serde_json::json!({ "op": "write", "path": "judges/new/judge.toml", "content": "x" }))
            .await
            .unwrap();
        assert!(fresh.contains("`judges/`"), "{fresh}");
        assert!(!dir.0.join("judges/new").exists());
        let removed = FileTool
            .call(&ctx, &serde_json::json!({ "op": "remove", "path": "judges/router/judge.toml" }))
            .await
            .unwrap();
        assert!(removed.contains("`judges/`"), "{removed}");
        assert!(dir.0.join("judges/router/judge.toml").exists());
        // 読み取りは通る・囲いの外は書ける。
        let read = FileTool
            .call(&ctx, &serde_json::json!({ "op": "read", "path": "judges/router/judge.toml" }))
            .await
            .unwrap();
        assert!(read.ends_with("元の規則"), "{read}");
        let plain = FileTool
            .call(&ctx, &serde_json::json!({ "op": "write", "path": "notes.md", "content": "x" }))
            .await
            .unwrap();
        assert!(plain.contains("作成しました"), "{plain}");
    }

    /// `blackboard/` の囲い（Spec 55）。**書き込み系は断り、読み取りは通す** — 対で見る。
    /// 片方だけだと「全部断る実装」も「全部通す実装」も緑になる。
    #[tokio::test]
    async fn writes_under_the_blackboard_are_refused_and_reads_pass() {
        let dir = TempDir::new("bb-fence");
        dir.write("blackboard/doing/agent_01 - 調査.md", "付箋");
        dir.write("outside.md", "外");

        for args in [
            serde_json::json!({ "op": "write", "path": "blackboard/doing/x.md", "content": "x" }),
            serde_json::json!({ "op": "write", "path": "blackboard/doing/agent_01 - 調査.md", "content": "x", "overwrite": true }),
            serde_json::json!({ "op": "append", "path": "blackboard/doing/agent_01 - 調査.md", "content": "x" }),
            serde_json::json!({ "op": "mkdir", "path": "blackboard/archive" }),
            serde_json::json!({ "op": "remove", "path": "blackboard/doing/agent_01 - 調査.md" }),
            serde_json::json!({ "op": "remove", "path": "blackboard" }),
            serde_json::json!({ "op": "move", "path": "blackboard/doing/agent_01 - 調査.md", "to": "blackboard/done/agent_01 - 調査.md" }),
            // move は元の削除を伴うので、外へ出すのも塞ぐ。
            serde_json::json!({ "op": "move", "path": "blackboard/doing/agent_01 - 調査.md", "to": "kept.md" }),
            serde_json::json!({ "op": "move", "path": "blackboard", "to": "old-board" }),
            serde_json::json!({ "op": "move", "path": "outside.md", "to": "blackboard/doing/in.md" }),
            serde_json::json!({ "op": "copy", "path": "outside.md", "to": "blackboard/doing/in.md" }),
        ] {
            let reply = call(&dir, args.clone()).await;
            assert!(reply.contains("`blackboard` ツール"), "{args}: {reply}");
        }
        // `..` を含むパスは OS で断られ方が違う。Windows は `\?\` の root へ join した時点で
        // `..` を字面で畳むので、囲いが解決後のパスを見て断る。Unix は `..` が残り、
        // `resolve_creatable` の残り成分の検査が「作業フォルダの外」として先に断る。
        // どちらも書き込みは起きない — 検査するのは「断られる」ことと、Windows では囲いの文言。
        let dotted = call(&dir, serde_json::json!({ "op": "write", "path": "./x/../blackboard/doing/y.md", "content": "x" })).await;
        if cfg!(windows) {
            assert!(dotted.contains("`blackboard` ツール"), "{dotted}");
        } else {
            assert!(dotted.contains("作業フォルダの外"), "{dotted}");
        }
        assert!(!dir.exists("blackboard/doing/y.md"), "{dotted}");
        assert_eq!(dir.read("blackboard/doing/agent_01 - 調査.md"), "付箋", "1 バイトも変わらない");
        assert!(!dir.exists("blackboard/doing/x.md") && !dir.exists("blackboard/doing/in.md"));
        assert!(!dir.exists("blackboard/archive") && !dir.exists("kept.md") && dir.exists("outside.md"));

        // 読み取りは通る。**外への copy も読み取り**（`blackboard/` を 1 バイトも変えない）。
        let read = call(&dir, serde_json::json!({ "op": "read", "path": "blackboard/doing/agent_01 - 調査.md" })).await;
        assert!(read.ends_with("付箋"), "{read}");
        let copied = call(&dir, serde_json::json!({ "op": "copy", "path": "blackboard/doing/agent_01 - 調査.md", "to": "copy.md" })).await;
        assert!(copied.contains("複製しました"), "{copied}");
        assert_eq!(dir.read("copy.md"), "付箋");
        // 囲いの外は今までどおり書ける。
        let plain = call(&dir, serde_json::json!({ "op": "write", "path": "briefs/依頼.md", "content": "x" })).await;
        assert!(plain.contains("作成しました"), "{plain}");
    }

    /// ツールを持たない個体（オプトアウト）に、無いツールを案内しない。
    #[tokio::test]
    async fn the_fence_does_not_point_an_opted_out_servant_at_the_tool() {
        let dir = TempDir::new("bb-fence-optout");
        let mut ctx = ctx_with(Some(&dir.0));
        ctx.uses_blackboard = false;
        let reply = FileTool
            .call(&ctx, &serde_json::json!({ "op": "write", "path": "blackboard/doing/x.md", "content": "x" }))
            .await
            .unwrap();
        assert!(reply.contains("黒板を使わない設定"), "{reply}");
        assert!(!reply.contains("`blackboard` ツール"), "{reply}");
        assert!(!dir.exists("blackboard"));
    }
}
