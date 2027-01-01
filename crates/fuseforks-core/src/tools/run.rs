//! 許可されたコマンドを実行するツール（Spec 15 rev4）。
//!
//! # シェルを介さない
//!
//! `cmd /c` / `sh -c` を経由せず、実行ファイル + 引数配列で起動する。
//! シェルへ 1 本の文字列を渡すと allow / deny の照合は文字列のパースでしか効かず、
//! `allowed && rm -rf ..` から実行対象の集合を取り出すには shell の文法を
//! 実装することになる。**パースで守る境界は必ず抜けられる。**
//!
//! **argv 配列で受ければ、照合対象も argv 配列になる** — `&&` も `|` も
//! `$(...)` も構造的に存在しない。登録制から allow / deny へ変えても、
//! この根拠は 1 文字も弱まらない。
//!
//! # PATH は実行時に引く
//!
//! 登録制と違い絶対パスを持たないので、**「構造的に決まる」とは言えない**。
//! 代わりに**解決した結果を毎回、結果本文とログへ出す**。キャッシュしないのは、
//! `PATH` を直したら次の実行から変わってほしいため。
//!
//! # ここは安全機構ではない
//!
//! 囲いは **allow / deny ただ 1 つ**。作業フォルダ境界も、ごみ箱限定も、
//! 環境変数の遮断も境界ではない（`command_tool_contract`）。`env_clear` は
//! 環境変数経路だけを閉じ、`~/.aws/credentials` はファイル経路で読める。
//! **deny も網羅できない** — `rm` を弾いても `python -c` が残る。

use std::path::Path;

use async_trait::async_trait;
use serde_json::Value;

use crate::command::{CommandPolicy, Decision, RunApproval, exact_allow_pattern};
use crate::config_store::ConfigStore;
use crate::error::CoreResult;
use crate::llm::ToolSpec;
use crate::model::AgentId;
use crate::process::{Ran, display_path, resolve_program};
use crate::tool::{AgentTool, ToolContext, ToolOutput};
use crate::tools::fs::MAX_OUTPUT_CHARS;

/// stderr に確保する文字数。**融通しない。**
///
/// 割合や「余りを回す」形にすると、stderr の長さで stdout の打ち切り位置が変わる。
/// RepeatGuard は結果本文の**完全一致**で数えるので、同じコマンドの 2 回目が
/// 1 文字でも違う stderr を出した瞬間に stdout 側の打ち切りごと変わり、一致が壊れる。
const STDERR_CHARS: usize = 4_000;

/// stdout に確保する文字数。`STDERR_CHARS + STDOUT_CHARS == MAX_OUTPUT_CHARS`。
const STDOUT_CHARS: usize = MAX_OUTPUT_CHARS - STDERR_CHARS;

/// 許可されたコマンドを実行するツール。
///
/// **ポリシーは呼び出しの瞬間にファイルから読む。** 保持しないのは、利用者が
/// `run.json` を手で直したら**次のターンから効いてほしい**ため
/// （`ToolContext.work_dir` を「呼び出しの瞬間に world から引く」のと同じ考え方）。
pub struct RunTool {
    store: ConfigStore,
}

impl RunTool {
    /// 設定ファイルの置き場を指定して作る。
    pub fn new(store: ConfigStore) -> Self {
        Self { store }
    }

    /// 照合のために `run.json` を読む。**判定は必ず fail closed 側へ倒す。**
    ///
    /// 未作成・空・壊れた JSON はすべて既定（`allow` も `deny` も空 = 全部
    /// pending）。**読みでは既定へ落としてよい** — 何も実行できなくなるだけで、
    /// 危険側へは倒れない。
    ///
    /// **書き戻す経路では既定へ落とさない**（`update_command_policy`）。
    /// 落とした既定をファイルへ書くと、人が書いた `allow` / `deny` が消える。
    async fn load(&self, id: &AgentId) -> CommandPolicy {
        match self.store.read_command_policy(id).await {
            Ok(policy) => policy,
            Err(err) => {
                crate::note!("command policy broken: agent={id} err={err}");
                CommandPolicy::default()
            }
        }
    }

    /// `pending` を 1 件足して書き戻す。
    ///
    /// **全文上書きにしない。** 読み直し → 差分適用 → 3 回 retry は
    /// `ConfigStore::update_command_policy` が持つ（承認経路と同じ 1 実装）。
    /// 失敗は WARN 1 行で続行する — **保存の失敗で実行の答えを変えない**。
    ///
    /// **壊れた JSON では何も書かない。** 以前はここで既定へ落として書き戻して
    /// おり、実測で人の `allow` / `deny` が両方消えた。
    async fn note_pending(&self, id: &AgentId, command: &str, args: &[String]) {
        let result = self
            .store
            .update_command_policy(id, |policy| {
                policy.note_pending(command, args, crate::command::now_ms())
            })
            .await;
        match result {
            Ok(Some(note)) => crate::note!("command pending evicted: agent={id} {note}"),
            Ok(None) => {}
            Err(err) => {
                crate::note!("command pending save failed: agent={id} command={command} err={err}")
            }
        }
    }

    /// 自動承認（Spec 61）: 完全一致のパターンを `allow` へ書き足す。戻りはログの `recorded=`。
    ///
    /// **書き足せなくても実行の答えは変えない**（`note_pending` と同じ規律）— モードが
    /// 「許可」なので、記録の失敗で呼び出しを拒否すると利用者の選んだモードと食い違う。
    /// 完全一致で表せない呼び出し（空白入りの引数・末尾の `*`）は書かない —
    /// 死んだ行や、「以降は自由」へ広がる行を `allow` に残さない。
    async fn auto_record(&self, id: &AgentId, command: &str, args: &[String]) -> &'static str {
        let Some(pattern) = exact_allow_pattern(command, args) else {
            return "unrepresentable";
        };
        match self
            .store
            .update_command_policy(id, |policy| policy.auto_approve(&pattern))
            .await
        {
            Ok(true) => "yes",
            Ok(false) => "already",
            Err(err) => {
                crate::note!("command auto approve save failed: agent={id} command={command} err={err}");
                "save_failed"
            }
        }
    }
}

/// 承認を省いているモードの説明（Spec 61）。`Required` では `None` —
/// **既定のモードの提示文は 1 バイトも変えない**（golden が留める）。
fn bypass_note(mode: RunApproval, language: crate::world::Language) -> Option<&'static str> {
    match mode {
        RunApproval::Required => None,
        RunApproval::AutoApprove => Some(language.pick(
            "**いまは利用者が承認を省いている（自動承認）。** 一覧に一致しない呼び出しも実行され、             その呼び出しがそのまま許可の一覧へ加えられる。利用者が禁止したコマンドは実行されない。
",
            "**The user has currently waived approval (auto-approve).** Calls that match none of              the patterns also run, and the exact call is added to the allowed list. Commands the              user has denied still do not run.
",
        )),
        RunApproval::NoApproval => Some(language.pick(
            "**いまは利用者が承認を省いている。** 一覧に一致しない呼び出しも実行される             （許可の一覧には加えない）。利用者が禁止したコマンドは実行されない。
",
            "**The user has currently waived approval.** Calls that match none of the patterns              also run (they are not added to the allowed list). Commands the user has denied              still do not run.
",
        )),
    }
}

#[async_trait]
impl AgentTool for RunTool {
    fn name(&self) -> &str {
        "run"
    }

    fn description(&self, language: crate::world::Language) -> String {
        // 個体を知らない既定の説明。実際に提示されるのは `spec_for` の側で、
        // そこで**その個体の allow だけ**を列挙する。
        language
            .pick(
                "利用者が許可したコマンドを実行する。",
                "Run a command the user has allowed.",
            )
            .to_owned()
    }

    fn parameters(&self, language: crate::world::Language) -> Value {
        let d = |ja: &str, en: &str| language.pick(ja, en).to_owned();
        serde_json::json!({
            "type": "object",
            "properties": {
                "command": {
                    "type": "string",
                    "description": d("実行ファイル名を 1 語。空白とパス区切り（/ \\ :）を含めてはいけない。\
                                      `git status` のような 2 語は command: \"git\" / args: [\"status\"] と分ける",
                                     "A single executable name. Must not contain whitespace or path \
                                      separators (/ \\ :). Two words like `git status` go as \
                                      command: \"git\" / args: [\"status\"]")
                },
                "args": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": d("引数。シェルは介さないので、パイプやリダイレクトは使えない",
                                     "Arguments. No shell is involved, so pipes and redirection do not work")
                }
            },
            "required": ["command"],
            "additionalProperties": false
        })
    }

    /// **その個体の `allow` だけ**を列挙する。1 件も無ければ提示しない。
    ///
    /// `deny` は見せない — 見せると「やってはいけないこと」の一覧を毎ターン積む
    /// ことになり、**トークンを払って禁止の方法を教える**形になる。
    async fn spec_for(&self, ctx: &ToolContext) -> Option<ToolSpec> {
        // **提示も判定も同じ経路でファイルを読む。** 写しを持つと、
        // 「利用者が今さっき許可したのに提示されない」が生まれる。
        let policy = self.load(&ctx.agent_id).await;
        let bypass = bypass_note(ctx.run_approval, ctx.language);

        // 承認を省いているモード（Spec 61）で `allow` が空なら、「何も実行できない」は嘘になる。
        if !policy.allows_anything()
            && let Some(note) = bypass
        {
            let mut text = String::from(ctx.language.pick(
                "コマンドを実行する。**シェルは介さない**（パイプ・                 リダイレクト・変数展開は使えない）。
",
                "Run a command. **No shell is involved** (pipes,                  redirection and variable expansion do not work).
",
            ));
            text.push_str(note);
            return Some(ToolSpec {
                name: self.name().to_owned(),
                description: text,
                parameters: self.parameters(ctx.language),
            });
        }

        // **`allow` が空でも提示する**（2026-08-06 利用者裁定）。提示しないと
        // 呼び出しがフィルタで弾かれ、`pending` へ 1 件も積めない —
        // 承認画面に何も出ず、**1 件目だけは人が JSON を手で書くしかない**
        // 閉じた輪になっていた。**fail closed は実行についての性質**で、
        // `decide` が単独で守る（提示しても `allow` に無いものは 1 つも走らない）。
        if !policy.allows_anything() {
            return Some(ToolSpec {
                name: self.name().to_owned(),
                description: String::from(ctx.language.pick(
                    "利用者が許可したコマンドを実行する。**シェルは介さない**（パイプ・\
                     リダイレクト・変数展開は使えない）。\n\
                     **いま許可されているコマンドは 1 つも無いので、この道具では\
                     何も実行できない。** 呼ぶと利用者への要求として記録され、\
                     利用者が承認すれば次のターンから実行できるようになる。\
                     急ぐなら利用者へ依頼するか、別の手段で進めること。\n",
                    "Run a command the user has allowed. **No shell is involved** \
                     (pipes, redirection and variable expansion do not work).\n\
                     **No commands are currently allowed, so this tool cannot run \
                     anything yet.** Calling it records a request to the user; once \
                     they approve, the command becomes runnable from the next turn. \
                     If it is urgent, ask the user or find another way.\n",
                )),
                parameters: self.parameters(ctx.language),
            });
        }

        let mut text = String::from(ctx.language.pick(
            "利用者が許可したコマンドを実行する。**シェルは介さない**（パイプ・\
             リダイレクト・変数展開は使えない）。実行できるのは次のパターンに\
             一致する呼び出しだけ:\n",
            "Run a command the user has allowed. **No shell is involved** (pipes, \
             redirection and variable expansion do not work). Only calls matching \
             these patterns can run:\n",
        ));
        for pattern in &policy.allow {
            text.push_str(&format!("- `{pattern}`\n"));
        }
        if let Some(note) = bypass {
            // 最後の一文（「一致しない呼び出しは実行されず…」）だけがモードで変わる。
            text.push_str(ctx.language.pick(
                "パターン末尾の `*` は「以降の引数は自由」で、**引数なしの呼び出しにも当たる**                 （`git status *` は `git status` も覆う）。`*` が無いパターンは                 **引数なしの呼び出しにしか一致しない**。
",
                "A trailing `*` in a pattern means \"any further arguments\", and it                  **also matches a call with no arguments** (`git status *` covers                  `git status` too). A pattern without `*` **matches only a call with                  no arguments**.
",
            ));
            text.push_str(note);
            return Some(ToolSpec {
                name: self.name().to_owned(),
                description: text,
                parameters: self.parameters(ctx.language),
            });
        }
        text.push_str(ctx.language.pick(
            "パターン末尾の `*` は「以降の引数は自由」で、**引数なしの呼び出しにも当たる**\
             （`git status *` は `git status` も覆う）。`*` が無いパターンは\
             **引数なしの呼び出しにしか一致しない**。\
             一致しない呼び出しは実行されず、利用者への要求として記録される。\n",
            "A trailing `*` in a pattern means \"any further arguments\", and it \
             **also matches a call with no arguments** (`git status *` covers \
             `git status` too). A pattern without `*` **matches only a call with \
             no arguments**. Calls that match nothing are not run; they are \
             recorded as requests to the user.\n",
        ));

        Some(ToolSpec {
            name: self.name().to_owned(),
            description: text,
            parameters: self.parameters(ctx.language),
        })
    }

    /// 本文だけが要る呼び出し側のための形。ターンの層は [`Self::call_with_media`] を呼ぶ。
    async fn call(&self, ctx: &ToolContext, args: &Value) -> CoreResult<String> {
        self.call_with_media(ctx, args).await.map(|output| output.text)
    }

    /// 承認待ちの旗を運ぶ唯一の実装（Spec 72 D2）。`Unknown` × `required` の腕でだけ
    /// `approval_pending` を立てる — ターンループが周の終わりに数え、1 本でも立っていれば
    /// その周でターンを閉じる。本文は `call` と同じ。
    async fn call_with_media(&self, ctx: &ToolContext, args: &Value) -> CoreResult<ToolOutput> {
        let Some(command) = args.get("command").and_then(Value::as_str) else {
            return Ok(ToolOutput::text("引数 `command` が必要です。"));
        };
        let argv: Vec<String> = args
            .get("args")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();

        // **判定は必ずファイルを読み直す。** 利用者が今さっき許可したものが
        // その周で通ってほしい。
        let policy = self.load(&ctx.agent_id).await;

        // **判断は必ず 1 行残す。** 通ったときだけログに出す形にしていたので、
        // 「deny が効いたのか、deny を書く前に積まれた行が残っているのか」を
        // 実機のログから区別できなかった（2026-08-04 の利用者報告）。
        // 機構が動いているかどうかは、動いた記録が無ければ確かめられない（#58 の同型）。
        let decision = policy.decide(command, &argv);
        crate::note!(
            "run decision: agent={} command={command} args={} decision={decision:?} \
             allow={} deny={} pending={}",
            ctx.agent_id,
            argv.len(),
            policy.allow.len(),
            policy.deny.len(),
            policy.pending.len(),
        );

        // 文面は 3 つとも別にする（#44。理由が違えば次の手も違う）。
        match decision {
            Decision::Malformed => {
                return Ok(ToolOutput::text(format!(
                    "`{command}` は実行ファイル名として受け付けられません\
                     （空白とパス区切り `/` `\\` `:` を含めないでください）。\n\
                     **2 語以上を 1 つの `command` に書かないでください** — \
                     `command: \"git\", args: [\"status\"]` のように分けます。\n\
                     名前だけで呼び直してください（探索は PATH に任せます）。"
                )));
            }
            Decision::Denied => {
                return Ok(ToolOutput::text(format!(
                    "`{command}` は利用者が禁止しています。\n\
                     **この呼び出しは何度試しても通りません。** 別の手段で進めてください。"
                )));
            }
            Decision::Unknown => match ctx.run_approval {
                RunApproval::Required => {
                    self.note_pending(&ctx.agent_id, command, &argv).await;
                    // 承認待ちの旗（Spec 72 D2）。**ここだけが立てる。** `deny` / `Malformed` は
                    // 承認しても通らないので人の手番が生まれず、立てない。
                    return Ok(ToolOutput {
                        text: unknown_refusal(command, &argv, &ctx.agent_id),
                        approval_pending: true,
                        ..ToolOutput::default()
                    });
                }
                // 承認を省いているモード（Spec 61）。**1 呼び出しごとに 1 行残す** —
                // 人の承認を経ずに走ったものが、後からログで数えられるように。
                // 引数は数だけ（`run decision:` と同じ。秘密を運びうるので中身は書かない）。
                mode @ (RunApproval::AutoApprove | RunApproval::NoApproval) => {
                    let recorded = if mode == RunApproval::AutoApprove {
                        self.auto_record(&ctx.agent_id, command, &argv).await
                    } else {
                        "-"
                    };
                    crate::note!(
                        "run bypass: agent={} command={command} args={} mode={} recorded={recorded}",
                        ctx.agent_id,
                        argv.len(),
                        mode.label(),
                    );
                }
            },
            Decision::Allowed => {}
        }

        let Some(cwd) = ctx.work_dir.clone() else {
            return Ok(ToolOutput::text(
                "作業フォルダが設定されていないため実行できません。\
                 利用者にエージェント設定の「作業フォルダ」欄を設定してもらってください。",
            ));
        };

        // **実行時に PATH で解決する。** 登録制と違い絶対パスを持っていないので、
        // 「構造的に決まる」とは言えない — 代わりに**決まった結果を毎回見せる**。
        // キャッシュしないのは、PATH を直したら次の実行から変わってほしいため。
        let Some(program) = resolve_program(command) else {
            return Ok(ToolOutput::text(format!(
                "`{command}` が PATH に見つかりません。\n\
                 利用者に、そのコマンドがこの端末へ入っているか確かめてもらってください。"
            )));
        };

        crate::note!(
            "run: agent={} command={command} resolved={} args={}",
            ctx.agent_id,
            display_path(&program),
            argv.len()
        );

        run_program(
            command,
            &program,
            &argv,
            &cwd,
            policy.timeout_secs(),
            ctx.cancel.clone(),
        )
        .await
        .map(ToolOutput::text)
    }
}

/// 1 本のコマンドを実際に走らせる。**モデルへ返す文字列を組み立てるところまで。**
///
/// 単体テストから直接呼べるよう、ツールから切り離してある。
/// **rev4 で解決の側だけを差し替え、この関数の中身は触っていない。**
pub(crate) async fn run_program(
    label: &str,
    program: &Path,
    argv: &[String],
    cwd: &Path,
    timeout_secs: u64,
    cancel: Option<tokio_util::sync::CancellationToken>,
) -> CoreResult<String> {
    // 起動と待ちは crate::process が持つ（Spec 28 で予定の前判定と共有した）。
    // **ここに残っているのはモデルへ返す本文の組み立てだけ。**
    let (code, stdout, stderr) =
        match crate::process::spawn_and_wait(program, argv, cwd, timeout_secs, cancel).await {
            Ran::Finished {
                code,
                stdout,
                stderr,
            } => (
                code.map_or_else(|| "シグナルで終了".to_owned(), |c| c.to_string()),
                stdout,
                stderr,
            ),
            Ran::SpawnFailed(err) => {
                return Ok(format!("`{label}` を起動できませんでした: {err}"));
            }
            Ran::WaitFailed(err) => {
                return Ok(format!("`{label}` の実行に失敗しました: {err}"));
            }
            Ran::TimedOut => {
                return Ok(format!(
                    "`{label}` は {timeout_secs} 秒で終わらなかったため中断しました\
                     （プロセスは停止済み）。\n\
                     時間のかかる処理なら、利用者に `run.json` の `timeoutSecs` を\
                     延ばしてもらってください。"
                ));
            }
            Ran::Cancelled => {
                return Ok(format!("`{label}` は利用者の打ち切りにより停止しました。"));
            }
        };

    // **どのバイナリが走ったかを毎回見せる**（PATH で変わるため）。
    let mut body = format!("実行: {}\n終了コード: {code}\n", display_path(program));
    body.push_str(&section("stdout", &stdout, STDOUT_CHARS));
    body.push_str(&section("stderr", &stderr, STDERR_CHARS));
    Ok(body)
}

/// 出力を 1 節に整える。**打ち切りは母数と「続きが取れない」ことまで書く**
/// （failures.md #55 / #58 と `bundled_tools_contract` の規律）。
fn section(label: &str, text: &str, limit: usize) -> String {
    let trimmed = text.trim_end();
    if trimmed.is_empty() {
        return format!("{label}: (なし)\n");
    }
    let total = trimmed.chars().count();
    if total <= limit {
        return format!("{label}:\n{trimmed}\n");
    }
    let head: String = trimmed.chars().take(limit).collect();
    format!(
        "{label}（全 {total} 字のうち先頭 {limit} 字）:\n{head}\n\
         （表示上限に達したため打ち切りました。**続きを読む方法はありません** — \
         再実行しても同じ出力とは限りません。出力を絞る引数があるなら使ってください）\n"
    )
}

/// `Unknown` の拒否文（Spec 20 の承認画面へ積んだ後にモデルへ返す文）。
///
/// **引数のどれかに空白が入っているときは 1 行足す** — `allow` のパターンは空白で
/// 割って 1 語ずつ照合するので（`command::pattern_matches`）、`["-Command", "lake build"]`
/// のような呼び出しは `pwsh -NoProfile -Command lake build` と書いても**永久に一致しない**
/// （パターンは 5 語・argv は 4 要素）。その事実を書かないと「`allow` へ追加すると次から
/// 実行できます」が嘘になり、利用者が追加しても通らない形で止まる
/// （`failures.md` #128 の引数側の対。2026-09-24 の実機）。
fn unknown_refusal(command: &str, argv: &[String], agent_id: &AgentId) -> String {
    let mut out = format!(
        "`{command}` は許可されていないため実行しませんでした。\
         利用者への要求として記録しました。\n\
         利用者が `agents/{agent_id}/run.json` の `allow` へ追加すると、\
         次から実行できます。\n"
    );
    if argv.iter().any(|a| a.chars().any(char::is_whitespace)) {
        out.push_str(
            "**空白を含む引数は `allow` の完全一致では書けません** — パターンは空白で割って \
             1 語ずつ照合するので、`\"lake build\"` のような引数は一致しません。\
             利用者は末尾 `*` のパターンで許可するか、あなたが引数を語ごとに割って\
             呼び直してください。\n",
        );
    }
    out.push_str(
        "**このターンはここで止まります。** 利用者が承認すると、次のターンで実行できます。",
    );
    out
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::command::DEFAULT_TIMEOUT_SECS;

    /// テスト用に「必ず在る」実行ファイルを 1 つ選ぶ。
    fn shell_program() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(r"C:\Windows\System32\cmd.exe")
        } else {
            PathBuf::from("/bin/sh")
        }
    }

    /// 標準出力へ 1 行出すだけの引数列。**`run` 自身がシェルを介しているわけでは
    /// ない** — シェルを引数として起動しているだけ（テストの都合）。
    fn echo_args(text: &str) -> Vec<String> {
        if cfg!(windows) {
            vec!["/C".to_string(), format!("echo {text}")]
        } else {
            vec!["-c".to_string(), format!("echo {text}")]
        }
    }

    fn sleep_args(secs: u32) -> Vec<String> {
        if cfg!(windows) {
            vec!["/C".to_string(), format!("ping -n {} 127.0.0.1 > NUL", secs + 1)]
        } else {
            vec!["-c".to_string(), format!("sleep {secs}")]
        }
    }

    /// **壊れた `run.json` を、既定で上書きしない。**
    ///
    /// 旧実装は読みで既定へ落とし、その既定を書き戻していた。実測で人が書いた
    /// `allow: ["git log *"]` と `deny: ["rm *"]` が**両方消えた**。
    /// 読みの寛容さ（fail closed）と書きの寛容さ（データ損失）は別物。
    #[tokio::test]
    async fn a_broken_policy_is_never_overwritten_with_the_default() {
        let dir = std::env::temp_dir().join(format!(
            "fuseforks-broken-policy-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(dir.join("agents").join("agent_01")).unwrap();
        let path = dir.join("agents").join("agent_01").join("run.json");
        let broken = r#"{"allow":["git log *"],"deny":["rm *"]} oops"#;
        std::fs::write(&path, broken).unwrap();

        let tool = RunTool::new(ConfigStore::new(&dir));
        let id = AgentId::from("agent_01");
        tool.note_pending(&id, "cargo", &["test".to_string()]).await;

        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            broken,
            "壊れたファイルは 1 バイトも変えない（人が直せる状態のまま残す）"
        );
        // 照合側は既定へ落ちるので、実行は許されない（fail closed は保つ）。
        assert_eq!(tool.load(&id).await.decide("git", &["log".to_string()]), Decision::Unknown);

        let _ = std::fs::remove_dir_all(&dir);
    }
    /// 空白を含む引数の呼び出しは、`allow` へ書き写しても一致しないことを拒否文が言う。
    ///
    /// 実機（2026-09-24）: ルナが `pwsh -NoProfile -Command "lake build"` を呼び、利用者が
    /// `"pwsh -NoProfile -Command lake build"` を `allow` へ書いたが、パターンは 5 語・
    /// argv は 4 要素で永久に `Unknown` だった。旧文面は「追加すると次から実行できます」と
    /// 書いており、追加しても通らない形で止まった。
    #[test]
    fn the_refusal_names_whitespace_in_an_argument() {
        let id = AgentId::from("agent_8");
        let spaced = ["-NoProfile", "-Command", "lake build"].map(String::from);
        let text = unknown_refusal("pwsh", &spaced, &id);
        assert!(text.contains("空白を含む引数"), "{text}");
        assert!(text.contains("末尾 `*`"), "{text}");
        assert!(text.contains("agents/agent_8/run.json"));

        let plain = ["status".to_string()];
        let text = unknown_refusal("git", &plain, &id);
        assert!(!text.contains("空白を含む引数"), "空白が無ければ 1 行足さない: {text}");
        // Spec 72 — ターンはここで閉じるので「別の手段で進めて」とは書かない（嘘になる）。
        assert!(text.contains("このターンはここで止まります"), "{text}");
        assert!(!text.contains("別の手段で進めて"), "{text}");
    }

    /// 承認モード（Spec 61）のテスト用の土台。PATH で必ず見つかるシェルを名前で呼ぶ。
    fn bypass_fixture(tag: &str, mode: RunApproval) -> (std::path::PathBuf, RunTool, ToolContext) {
        let dir = std::env::temp_dir().join(format!(
            "fuseforks-bypass-{tag}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let tool = RunTool::new(ConfigStore::new(&dir));
        let ctx = ToolContext {
            agent_id: AgentId::from("agent_01"),
            work_dir: Some(dir.clone()),
            cancel: None,
            rag_roots: Vec::new(),
            skill_dirs: Vec::new(),
            agent_names: Vec::new(),
            uses_blackboard: true,
            language: crate::world::Language::Ja,
            run_approval: mode,
            judges_dir: None,
            turn_images: None,
            allow_goal_suggestions: false,
            turn_origin: None,
        };
        (dir, tool, ctx)
    }

    /// 空白を含まない引数で、何か 1 行を出す呼び出し（完全一致で書ける形）。
    fn plain_call() -> Value {
        if cfg!(windows) {
            serde_json::json!({ "command": "cmd", "args": ["/C", "ver"] })
        } else {
            serde_json::json!({ "command": "sh", "args": ["-c", "pwd"] })
        }
    }

    fn plain_pattern() -> &'static str {
        if cfg!(windows) { "cmd /C ver" } else { "sh -c pwd" }
    }

    const REFUSED: &str = "このターンはここで止まります";

    /// **承認が必要（既定）は Spec 15 以来の挙動のまま** — 実行せず `pending` へ積む。
    /// Spec 72 で足したのは旗 1 つ: `call_with_media` が `approval_pending` を立てる
    /// （ターンループはこれを数えて周の終わりで閉じる。本文の字面では判定しない）。
    #[tokio::test]
    async fn required_mode_refuses_and_queues_the_request() {
        let (dir, tool, ctx) = bypass_fixture("required", RunApproval::Required);
        let out = tool.call_with_media(&ctx, &plain_call()).await.unwrap();
        assert!(out.text.contains(REFUSED), "{}", out.text);
        assert!(out.approval_pending, "required の Unknown は承認待ちの旗を立てる");
        let policy = tool.load(&ctx.agent_id).await;
        assert!(policy.allow.is_empty());
        assert_eq!(policy.pending.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 旗を立てるのは `Unknown` × `required` だけ（Spec 72 D2）。禁止・形の誤り・
    /// 承認を省いたモードでは立たない — 承認しても通らない呼び出しに人の手番は無い。
    #[tokio::test]
    async fn only_a_required_unknown_raises_the_approval_flag() {
        let (dir, tool, ctx) = bypass_fixture("flag", RunApproval::NoApproval);
        let out = tool.call_with_media(&ctx, &plain_call()).await.unwrap();
        assert!(!out.approval_pending, "no_approval は走らせるだけ: {}", out.text);

        let auto = ToolContext { run_approval: RunApproval::AutoApprove, ..ctx };
        let out = tool.call_with_media(&auto, &plain_call()).await.unwrap();
        assert!(!out.approval_pending, "auto_approve は書き足して走らせる: {}", out.text);

        let required = ToolContext { run_approval: RunApproval::Required, ..auto };
        let malformed = tool
            .call_with_media(&required, &serde_json::json!({ "command": "git status", "args": [] }))
            .await
            .unwrap();
        assert!(!malformed.approval_pending, "Malformed は pending へ積まないので旗も無い");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **承認せずに許可は、その場で走らせるだけで何も記録しない**（Spec 61）。
    /// スイッチを戻せば同じ呼び出しは元どおり拒否される。
    #[tokio::test]
    async fn no_approval_runs_without_recording_anything() {
        let (dir, tool, ctx) = bypass_fixture("none", RunApproval::NoApproval);
        let out = tool.call(&ctx, &plain_call()).await.unwrap();
        assert!(!out.contains(REFUSED), "{out}");
        let policy = tool.load(&ctx.agent_id).await;
        assert!(policy.allow.is_empty(), "allow は増えない: {:?}", policy.allow);
        assert!(policy.pending.is_empty(), "要求も積まない: {:?}", policy.pending);

        let back = ToolContext { run_approval: RunApproval::Required, ..ctx };
        let out = tool.call(&back, &plain_call()).await.unwrap();
        assert!(out.contains(REFUSED), "戻せば拒否される: {out}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **自動承認は完全一致を `allow` へ書き足してから走らせる**（Spec 61）。
    /// 記録が残るので、スイッチを戻しても同じ呼び出しは通り続ける。
    #[tokio::test]
    async fn auto_approve_records_the_exact_call_then_runs_it() {
        let (dir, tool, ctx) = bypass_fixture("auto", RunApproval::AutoApprove);
        let out = tool.call(&ctx, &plain_call()).await.unwrap();
        assert!(!out.contains(REFUSED), "{out}");
        let policy = tool.load(&ctx.agent_id).await;
        assert_eq!(policy.allow, vec![plain_pattern().to_string()]);

        let back = ToolContext { run_approval: RunApproval::Required, ..ctx };
        let out = tool.call(&back, &plain_call()).await.unwrap();
        assert!(!out.contains(REFUSED), "記録が残るので戻しても通る: {out}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **禁止はどのモードでも禁止。** 承認を省いても `deny` は越えない。
    #[tokio::test]
    async fn denied_stays_denied_in_every_mode() {
        for mode in [RunApproval::AutoApprove, RunApproval::NoApproval] {
            let (dir, tool, ctx) = bypass_fixture(mode.label(), mode);
            let head = if cfg!(windows) { "cmd *" } else { "sh *" };
            tool.store
                .update_command_policy(&ctx.agent_id, |p| p.deny.push(head.to_string()))
                .await
                .unwrap();
            let out = tool.call(&ctx, &plain_call()).await.unwrap();
            assert!(out.contains("禁止しています"), "{mode:?}: {out}");
            assert!(tool.load(&ctx.agent_id).await.allow.is_empty(), "{mode:?}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// 承認を省いているモードでは、提示文が「何も実行できない」「実行されず」と言わない
    /// （言うと、モデルは使える道具を使わずに諦める）。既定のモードの文面は golden が留める。
    #[tokio::test]
    async fn the_description_tells_the_truth_about_the_mode() {
        for mode in [RunApproval::AutoApprove, RunApproval::NoApproval] {
            let (dir, tool, ctx) = bypass_fixture("desc", mode);
            let empty = tool.spec_for(&ctx).await.unwrap().description;
            assert!(!empty.contains("何も実行できない"), "{mode:?}: {empty}");
            assert!(empty.contains("承認を省いている"), "{mode:?}: {empty}");

            tool.store
                .update_command_policy(&ctx.agent_id, |p| p.allow.push("git status *".into()))
                .await
                .unwrap();
            let listed = tool.spec_for(&ctx).await.unwrap().description;
            assert!(listed.contains("`git status *`"), "{listed}");
            assert!(!listed.contains("実行されず"), "{mode:?}: {listed}");
            assert!(listed.contains("承認を省いている"), "{mode:?}: {listed}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// **`allow` が空でも `run` を提示する。**（2026-08-06 利用者裁定）
    ///
    /// 提示しないと呼び出しがフィルタで弾かれ、`pending` へ 1 件も積めない。
    /// 承認画面に何も出ないので、**1 件目だけは人が JSON を手で書くしかない**
    /// 閉じた輪になっていた（allow 空 → 非提示 → 呼べない → pending 空 →
    /// 承認できない → allow 空のまま）。
    ///
    /// **このテストが留めているのは「親切心で 2 段目のゲートを戻さない」こと。**
    /// 決定を文章だけで残すと、次に読む人が fail closed のつもりで足す
    /// （Spec 18 D13 と同じ形）。**fail closed は `decide` が単独で守る。**
    #[tokio::test]
    async fn it_is_offered_even_when_nothing_is_allowed_yet() {
        let dir = std::env::temp_dir().join(format!(
            "fuseforks-empty-allow-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let tool = RunTool::new(ConfigStore::new(&dir));
        let ctx = ToolContext {
            agent_id: AgentId::from("agent_01"),
            work_dir: Some(dir.clone()),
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
        };

        let spec = tool
            .spec_for(&ctx)
            .await
            .expect("allow が空でも提示する（要求を積む経路がここにしか無い）");
        assert!(
            spec.description.contains("何も実行できない"),
            "提示する以上、いま何もできないことを本文で言い切る: {}",
            spec.description
        );

        // 提示しても実行はされない。fail closed は decide が守る。
        let policy = tool.load(&ctx.agent_id).await;
        assert_eq!(policy.decide("cargo", &["test".to_string()]), Decision::Unknown);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn it_returns_the_resolved_path_exit_code_and_stdout() {
        let program = shell_program();
        let out = run_program(
            "echo",
            &program,
            &echo_args("hello-fuseforks"),
            Path::new("."),
            DEFAULT_TIMEOUT_SECS,
            None,
        )
        .await
        .unwrap();

        assert!(out.contains("終了コード: 0"), "{out}");
        assert!(out.contains("hello-fuseforks"), "{out}");
        assert!(
            out.contains(&program.display().to_string()),
            "どのバイナリが走ったかを毎回見せること（PATH で変わるため）: {out}"
        );
    }

    /// **実機の ssh でしか判別できない**ので `#[ignore]`。
    ///
    /// `cargo test -p fuseforks-core --lib runs_ssh -- --ignored --nocapture` で走る。
    /// **`sort` を読ませる合成テストでは判別できなかった** — 普通のプログラムは
    /// `Stdio::null()` でも EOF を受け取るので、`drop` を外しても 0.14 秒で緑。
    /// **判別するのは Windows OpenSSH だけ**（NUL から EOF を受け取らない）。
    ///
    /// 接続先 `outcasts` は開発者の ssh_config に依存するので CI では走らない。
    #[tokio::test]
    #[ignore = "実接続が要る。ssh_config に outcasts が要る"]
    async fn runs_ssh_without_hanging_on_stdin() {
        let started = std::time::Instant::now();
        let out = run_program(
            "ssh",
            Path::new(r"C:\Windows\System32\OpenSSH\ssh.exe"),
            &["-o".into(), "BatchMode=yes".into(), "outcasts".into()],
            Path::new("."),
            60,
            None,
        )
        .await
        .unwrap();

        eprintln!("elapsed={:?}\n{out}", started.elapsed());
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "stdin が閉じていなければ 107 秒ぶら下がる（実測 {:?}）",
            started.elapsed()
        );
    }

    /// **名前どおり「止める」ところまで見る。**
    ///
    /// 経過時間の assertion が**プロセス木を落としたことの証拠**になっている。
    /// `spawn_and_wait` は kill のあとパイプの汲み取りを待つので、
    /// **落とせていなければ 30 秒の子が終わるまで返らない**（実測 30.4 秒）。
    /// 落とせていれば上限の 1 秒 + 余裕で返る。
    ///
    /// 2026-08-12 まで kill の呼び出しが 1 つも無く、この形は
    /// **実機で ssh が打ち切り後も生き残る**として出た。
    #[tokio::test]
    async fn a_timeout_stops_the_process_and_says_how_to_fix_it() {
        let started = std::time::Instant::now();
        let out = run_program("sleep", &shell_program(), &sleep_args(30), Path::new("."), 1, None)
            .await
            .unwrap();
        assert!(out.contains("秒で終わらなかった"), "{out}");
        assert!(
            out.contains("timeoutSecs"),
            "次の手を書くこと（#44。直す場所の名前まで出す）: {out}"
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "上限で**プロセス木ごと**落とすこと。落とせていないと、汲み取りが             子の自然終了まで返らない（実測 {:?}）",
            started.elapsed()
        );
    }

    /// 打ち切りは**プロセス木を落とすところまで**。
    ///
    /// 経過時間がその証拠（上の timeout のテストと同じ理屈）。
    /// **kill を外すと 30.36 秒かかって落ちる**ことをミューテーションで確認済み
    /// （2026-08-12。修正前は 0.2 秒で通っていた — 汲み取りを待たずに
    /// 返していたので、殺さなくても速かった）。
    #[tokio::test]
    async fn a_cancelled_run_stops_without_waiting_for_the_timeout() {
        let token = tokio_util::sync::CancellationToken::new();
        let handle = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            handle.cancel();
        });

        let started = std::time::Instant::now();
        let out = run_program(
            "sleep",
            &shell_program(),
            &sleep_args(30),
            Path::new("."),
            3600,
            Some(token),
        )
        .await
        .unwrap();

        assert!(out.contains("打ち切り"), "{out}");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "周回境界まで待たずに止まること（実測 {:?}）",
            started.elapsed()
        );
    }

    #[test]
    fn the_output_split_is_fixed_and_never_borrows_from_the_other_side() {
        // stderr が短くても stdout の枠は広がらない（RepeatGuard の完全一致を守る）。
        let long = "あ".repeat(STDOUT_CHARS + 500);
        let body = section("stdout", &long, STDOUT_CHARS);
        assert!(body.contains(&format!("全 {} 字のうち先頭 {STDOUT_CHARS} 字", STDOUT_CHARS + 500)));
        assert!(
            body.contains("続きを読む方法はありません"),
            "続きが取れないことまで書くこと: {body}"
        );
        assert_eq!(STDERR_CHARS + STDOUT_CHARS, MAX_OUTPUT_CHARS);
    }

    #[test]
    fn an_empty_stream_is_stated_not_omitted() {
        assert_eq!(section("stderr", "   ", STDERR_CHARS), "stderr: (なし)\n");
    }

    #[test]
    fn the_verbatim_prefix_never_reaches_the_model() {
        // canonicalize が返す Windows の冗長形。モデルの読む本文へ漏らさない。
        assert_eq!(display_path(Path::new(r"\\?\C:\bin\x.exe")), r"C:\bin\x.exe");
        // UNC は剥がさない（剥がすと別のホストを指す）。
        assert_eq!(
            display_path(Path::new(r"\\?\UNC\host\share\x")),
            r"\\?\UNC\host\share\x"
        );
        assert_eq!(display_path(Path::new("/usr/bin/x")), "/usr/bin/x");
    }

    #[test]
    fn resolving_an_absolute_program_requires_it_to_exist() {
        assert!(resolve_program("/definitely/not/here/xyzzy").is_none());
        let real = shell_program();
        assert_eq!(
            resolve_program(real.to_str().unwrap()).as_deref(),
            Some(real.as_path())
        );
    }
}
