//! 同梱 `goal`（Spec 92・`goal_contract` 13〜15）— 担当が、目標の目的とメモを読み、進み具合を残し、次の 1 回を提案する。
//!
//! 置き場が `tools/` ではなくここなのは、目標の一覧を `Shared` が持つため（他の同梱ツールは world と置き場を
//! 引かずに `ToolContext` で受けるが、このツールは読むだけでなく書くので、状態の持ち主の隣に住む）。
//! 層は `blackboard` / `skill` と同じ [`AgentTool`] で、`enabledTools` の外。登録は `bootstrap`。
//!
//! **目的・完了の検査・天井・期限・状態を書き換える op は持たない**（契約 13）。書けるのはメモと提案だけで、
//! 提案は利用者が承認して初めて予定になる。

use super::goals::{self, NoteOutcome, ProposeOutcome};
use super::*;

use crate::goal::{Goal, GoalStatus, MAX_MEMO_CHARS, MAX_NOTE_CHARS, MemoRefusal};
use crate::world::Language;

/// 同梱 `goal` ツール。
pub(super) struct GoalTool {
    shared: Weak<Shared>,
}

impl GoalTool {
    pub(super) fn new(shared: Weak<Shared>) -> Self {
        Self { shared }
    }
}

#[async_trait::async_trait]
impl AgentTool for GoalTool {
    fn name(&self) -> &str {
        "goal"
    }

    fn description(&self, language: Language) -> String {
        language
            .pick(
                "担当している目標（何回にも分けて進める仕事）の目的・残り・メモを読み、進み具合を残し、次の 1 回を提案する。\
                 目標に結び付いた依頼を受けたら、終える前に `note` で進み具合を 1 件残す（次の回の自分が読む）。\
                 `propose_next` で次の 1 回を提案するのは、続きが要り、次の回の予定がまだ無いときだけ \
                 （繰り返しの予定か、これから発火する 1 回きりの予定があれば、次の回はその予定が運ぶ。`status` の「次の回」に出る）。\
                 提案は、利用者が承認するまで実行されない。\
                 目的・天井・期限・状態は、ここからは変えられない。",
                "Read the objective, remaining budget and notes of a goal you own (work carried out over several \
                 runs), leave a progress note, and propose the next run. When you receive a request tied to a goal, \
                 leave one `note` on your progress before you finish (your next run reads it). Propose the next \
                 run with `propose_next` only when more work is needed and no next run is scheduled yet (a recurring \
                 schedule, or a one-time schedule that has not fired, already carries the next run — see \
                 the \"Next run\" line of `status`). A proposal does not run until the user approves it. \
                 The objective, ceiling, deadline and status cannot be changed from here.",
            )
            .to_owned()
    }

    fn parameters(&self, language: Language) -> serde_json::Value {
        let d = |ja: &str, en: &str| language.pick(ja, en).to_owned();
        serde_json::json!({
            "type": "object",
            "properties": {
                "op": {
                    "type": "string",
                    "enum": ["status", "note", "propose_next"],
                    "description": d(
                        "status = 読む / note = メモに 1 件追記 / propose_next = 次の 1 回を提案",
                        "status = read / note = append one note / propose_next = propose the next run",
                    ),
                },
                "goal_id": {
                    "type": "string",
                    "description": d(
                        "目標の id。担当している目標が 1 つなら省ける",
                        "The goal's id. May be omitted when you own exactly one goal",
                    ),
                },
                "text": {
                    "type": "string",
                    "description": d("note: 追記する 1 件（1,000 字まで）", "note: the entry to append (up to 1,000 characters)"),
                },
                "after_minutes": {
                    "type": "integer",
                    "description": d(
                        "propose_next: 今から何分後か（5〜43,200）。`at` とどちらか一方",
                        "propose_next: minutes from now (5 to 43,200). Give this or `at`, not both",
                    ),
                },
                "at": {
                    "type": "string",
                    "description": d(
                        "propose_next: オフセットつきの日時（例: 2027-01-05T09:00:00+09:00）",
                        "propose_next: a date-time with an offset (e.g. 2027-01-05T09:00:00+09:00)",
                    ),
                },
                "message": {
                    "type": "string",
                    "description": d(
                        "propose_next: その回に頼む内容（2,000 字まで）。その回の依頼文になる",
                        "propose_next: what to ask for on that run (up to 2,000 characters). It becomes that run's request",
                    ),
                },
            },
            "required": ["op"],
        })
    }

    /// 提示するのは、開いた（`active` か `paused`）目標の担当だけ。目標の無い村では誰にも出ない。
    async fn spec_for(&self, ctx: &ToolContext) -> Option<crate::llm::ToolSpec> {
        let shared = self.shared.upgrade()?;
        if goals::owned_open(&shared, &ctx.agent_id).await.is_empty() {
            return None;
        }
        Some(self.spec(ctx.language))
    }

    /// 理由欄は付けない — メモも提案も目標の一覧にそのまま出る（引数が既に別の形で画面へ出る側）。
    fn wants_reason(&self) -> bool {
        false
    }

    /// 自前のツールなので「外部ツール」とは出さない（理由の行そのものを出さない）。
    fn reason_when_unasked(&self) -> crate::tool_reason::ReasonState {
        crate::tool_reason::ReasonState::Excluded
    }

    async fn call(&self, ctx: &ToolContext, args: &serde_json::Value) -> CoreResult<String> {
        let language = ctx.language;
        let ja = language == Language::Ja;
        let Some(shared) = self.shared.upgrade() else {
            return Ok(language.pick("いまは使えません。", "Not available right now.").to_owned());
        };
        // 省略できる欄の空の値（""・null・0）は「指定なし」として読む（`failures.md` #170）。
        let text_of = |key: &str| {
            args.get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
        };
        let op = text_of("op").unwrap_or_default();
        if !matches!(op, "status" | "note" | "propose_next") {
            return Ok(if ja {
                format!("`op` は `status` / `note` / `propose_next` のどれかです（受け取った値: `{op}`）。")
            } else {
                format!("`op` must be one of `status` / `note` / `propose_next` (got `{op}`).")
            });
        }

        let owned = goals::owned_open(&shared, &ctx.agent_id).await;
        if owned.is_empty() {
            return Ok(language
                .pick("担当している目標はありません。", "You do not own any goal.")
                .to_owned());
        }
        // どの目標か（3 op とも同じ入口で決める）。
        let goal = match text_of("goal_id") {
            Some(id) => match owned.iter().find(|goal| goal.id == id) {
                Some(goal) => goal.clone(),
                None => {
                    return Ok(if ja {
                        format!("`{id}` は担当している目標ではありません。選べるのは次のとおりです。\n{}", list(&owned, language))
                    } else {
                        format!("`{id}` is not a goal you own. You can choose from:\n{}", list(&owned, language))
                    });
                }
            },
            None if owned.len() == 1 => owned[0].clone(),
            None if op == "status" => {
                return Ok(if ja {
                    format!("担当している目標は {} つです。`goal_id` を付けると 1 つの中身を読めます。\n{}", owned.len(), list(&owned, language))
                } else {
                    format!("You own {} goals. Add `goal_id` to read one of them.\n{}", owned.len(), list(&owned, language))
                });
            }
            None => {
                return Ok(if ja {
                    format!("担当している目標が {} つあります。どの目標かを `goal_id` で指定してください。\n{}", owned.len(), list(&owned, language))
                } else {
                    format!("You own {} goals. Say which one with `goal_id`.\n{}", owned.len(), list(&owned, language))
                });
            }
        };

        Ok(match op {
            "status" => {
                let reserved = shared.goals.read().await.reserved_of(&goal.id);
                let memo = goals::memo_of(&shared, &goal.id).await;
                let next = next_run(&shared.schedules.read().await, &goal.id);
                status(&goal, reserved, &memo, &next, language)
            }
            "note" => {
                let text = text_of("text").unwrap_or_default();
                match goals::add_note(&shared, &goal.id, &ctx.agent_id, text).await {
                    NoteOutcome::Written { entries, chars } => {
                        if ja {
                            format!("メモに追記しました（全 {entries} 件・{chars} / {MAX_MEMO_CHARS} 字）。")
                        } else {
                            format!("Note added ({entries} entries, {chars} / {MAX_MEMO_CHARS} characters).")
                        }
                    }
                    NoteOutcome::Refused(MemoRefusal::Empty) => language
                        .pick("`text` に、残す内容を書いてください。", "Write what to record in `text`.")
                        .to_owned(),
                    NoteOutcome::Refused(MemoRefusal::NoteTooLong { given }) => {
                        if ja {
                            format!("`text` は 1 件 {MAX_NOTE_CHARS} 字までです（{given} 字）。短くまとめてください。")
                        } else {
                            format!("`text` can be at most {MAX_NOTE_CHARS} characters per entry ({given} given). Shorten it.")
                        }
                    }
                    NoteOutcome::Refused(MemoRefusal::Full { current }) => {
                        if ja {
                            format!(
                                "メモがいっぱいです（{current} / {MAX_MEMO_CHARS} 字）。追記できません。\
                                 メモを整理できるのは利用者だけなので、返事の中で利用者に整理を頼んでください。"
                            )
                        } else {
                            format!(
                                "The notes are full ({current} / {MAX_MEMO_CHARS} characters), so nothing was added. \
                                 Only the user can tidy the notes — ask them to in your reply."
                            )
                        }
                    }
                    NoteOutcome::Gone => gone(language),
                }
            }
            _ => {
                let after = args
                    .get("after_minutes")
                    .and_then(serde_json::Value::as_u64)
                    .filter(|minutes| *minutes > 0);
                let message = text_of("message").unwrap_or_default();
                match goals::propose(&shared, &goal.id, &ctx.agent_id, after, text_of("at"), message).await {
                    ProposeOutcome::Placed { at_ms, minutes, replaced } => {
                        let when = goals::local(at_ms).format("%Y-%m-%d %H:%M");
                        let mut text = if ja {
                            format!(
                                "次の 1 回を {when}（{minutes} 分後）に提案しました。利用者が承認すると予定になります。\
                                 承認されるまでは実行されません。"
                            )
                        } else {
                            format!(
                                "Proposed the next run for {when} ({minutes} minutes from now). It becomes a schedule \
                                 when the user approves it, and does not run until then."
                            )
                        };
                        if replaced {
                            text.push_str(language.pick(
                                "前の提案は、この提案で置き換えました。",
                                " The earlier proposal was replaced by this one.",
                            ));
                        }
                        text
                    }
                    ProposeOutcome::Invalid(invalid) => invalid.message(language),
                    ProposeOutcome::NotActive => language
                        .pick(
                            "この目標は一時停止中なので、次の 1 回は提案できません（メモは残せます）。再開するのは利用者です。",
                            "This goal is paused, so the next run cannot be proposed (notes can still be left). \
                             Only the user can resume it.",
                        )
                        .to_owned(),
                    ProposeOutcome::Gone => gone(language),
                }
            }
        })
    }
}

fn gone(language: Language) -> String {
    language
        .pick(
            "この目標は、いまは書き込めません（終わった・消えた・担当が変わった）。",
            "This goal cannot be written to right now (it ended, was deleted, or changed owner).",
        )
        .to_owned()
}

fn status_word(status: GoalStatus, language: Language) -> &'static str {
    match status {
        GoalStatus::Active => language.pick("動いている", "active"),
        GoalStatus::Paused => language.pick("一時停止中", "paused"),
        GoalStatus::Achieved { .. } => language.pick("達成", "achieved"),
        GoalStatus::Stopped { .. } => language.pick("停止", "stopped"),
    }
}

/// 目標の一覧（id・名前・状態）。目的までは出さない。
fn list(owned: &[Goal], language: Language) -> String {
    owned
        .iter()
        .map(|goal| format!("- {}: {}（{}）", goal.id, goal.title, status_word(goal.status, language)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// この目標の次の回を運ぶ予定（有効で、済みでないもの）。
///
/// 担当が「提案が要るか」を決める材料（2026-12-31 実機 — 1 分ごとの予定があるのに、発火のたびに提案を出した）。
/// 目標が止まっているかは見ない（止まっていれば `goal` は提示されない）。
struct NextRun {
    /// 繰り返しの予定のラベル（日本語・英語）。
    recurring: Vec<(String, String)>,
    /// まだ発火していない 1 回きりの予定の時刻（早い順）。
    once_ms: Vec<u64>,
}

fn next_run(schedules: &[crate::schedule::ScheduledTask], goal_id: &str) -> NextRun {
    let mut next = NextRun {
        recurring: Vec::new(),
        once_ms: Vec::new(),
    };
    for task in schedules {
        if task.goal_id.as_deref() != Some(goal_id) || !task.enabled || task.is_done() {
            continue;
        }
        match task.recurrence {
            crate::schedule::Recurrence::Once { at_ms } => next.once_ms.push(at_ms),
            _ => next
                .recurring
                .push((task.recurrence.label_ja(), task.recurrence.label_en())),
        }
    }
    next.once_ms.sort_unstable();
    next
}

/// `status` の「次の回」の 1 行。繰り返しの予定を先に言う（それがある限り、次の回は必ず来る）。
fn next_run_line(next: &NextRun, language: Language) -> String {
    let ja = language == Language::Ja;
    if !next.recurring.is_empty() {
        let labels: Vec<&str> = next
            .recurring
            .iter()
            .map(|(label_ja, label_en)| if ja { label_ja.as_str() } else { label_en.as_str() })
            .collect();
        return if ja {
            format!("次の回: 繰り返しの予定があります（{}）。`propose_next` は要りません", labels.join("・"))
        } else {
            format!("Next run: a recurring schedule exists ({}). `propose_next` is not needed", labels.join(", "))
        };
    }
    if let Some(first) = next.once_ms.first() {
        let at = goals::local(*first).format("%Y-%m-%d %H:%M");
        return if ja {
            format!(
                "次の回: 1 回きりの予定が {} 件あります（いちばん早いのは {at}）。`propose_next` は要りません",
                next.once_ms.len()
            )
        } else {
            format!(
                "Next run: {} one-time schedule(s) waiting (the earliest at {at}). `propose_next` is not needed",
                next.once_ms.len()
            )
        };
    }
    language
        .pick(
            "次の回: 予定はありません。続きが要るなら `propose_next` で提案してください",
            "Next run: nothing is scheduled. If more work is needed, propose it with `propose_next`",
        )
        .to_owned()
}

/// `status` の本文。目的・状態・残り・期限・次の回・提案・メモの全部。
fn status(goal: &Goal, reserved: u64, memo: &str, next: &NextRun, language: Language) -> String {
    let ja = language == Language::Ja;
    let mut lines = Vec::new();
    if ja {
        lines.push(format!("目標「{}」（id: {}）", goal.title, goal.id));
        lines.push(format!("状態: {}", status_word(goal.status, language)));
        lines.push(format!("目的: {}", goal.objective));
        lines.push(match goal.token_ceiling {
            Some(ceiling) => format!(
                "トークン: 累計 {} / 天井 {ceiling}（残り {}）",
                goal.spent,
                goal.remaining(reserved).unwrap_or(0)
            ),
            None => format!("トークン: 累計 {}（天井なし）", goal.spent),
        });
        lines.push(match goal.deadline_ms {
            Some(deadline) => format!("期限: {}", goals::local(deadline).format("%Y-%m-%d %H:%M")),
            None => "期限: なし".to_owned(),
        });
        lines.push(match &goal.pending_proposal {
            Some(proposal) => format!(
                "提案（承認待ち）: {} に「{}」",
                goals::local(proposal.at_ms).format("%Y-%m-%d %H:%M"),
                proposal.message
            ),
            None => "提案: なし".to_owned(),
        });
    } else {
        lines.push(format!("Goal \"{}\" (id: {})", goal.title, goal.id));
        lines.push(format!("Status: {}", status_word(goal.status, language)));
        lines.push(format!("Objective: {}", goal.objective));
        lines.push(match goal.token_ceiling {
            Some(ceiling) => format!(
                "Tokens: {} spent / ceiling {ceiling} ({} left)",
                goal.spent,
                goal.remaining(reserved).unwrap_or(0)
            ),
            None => format!("Tokens: {} spent (no ceiling)", goal.spent),
        });
        lines.push(match goal.deadline_ms {
            Some(deadline) => format!("Deadline: {}", goals::local(deadline).format("%Y-%m-%d %H:%M")),
            None => "Deadline: none".to_owned(),
        });
        lines.push(match &goal.pending_proposal {
            Some(proposal) => format!(
                "Proposal (awaiting approval): \"{}\" at {}",
                proposal.message,
                goals::local(proposal.at_ms).format("%Y-%m-%d %H:%M")
            ),
            None => "Proposal: none".to_owned(),
        });
    }
    // 提案の行の前に置く（次の回があるかを読んでから、提案を出すかを決める）。
    let proposal_at = lines.len() - 1;
    lines.insert(proposal_at, next_run_line(next, language));
    let entries = crate::goal::memo_entries(memo).len();
    if entries == 0 {
        lines.push(language.pick("メモ: まだありません", "Notes: none yet").to_owned());
    } else if ja {
        lines.push(format!("メモ（全 {entries} 件）:\n{}", memo.trim_end()));
    } else {
        lines.push(format!("Notes ({entries} entries):\n{}", memo.trim_end()));
    }
    lines.join("\n")
}
