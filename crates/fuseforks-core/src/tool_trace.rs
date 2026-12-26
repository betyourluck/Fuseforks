//! 直前のターンで呼んだツールと、会話を転送した相手の節（Spec 82・`tool_trace_contract`）。
//!
//! 各ターンの履歴に積むのは 1 往復（届いた発話 / 返した文）だけで、ツールを呼んだ事実は
//! 履歴に残らない。2026-12-09 05:01 に進行役が、実際に頼んだ検証を「頼んでいなかった」と
//! 取り消した（P0 の実測で、節なしだと claude-opus-5-5 が 17/20 回取り消した）。
//!
//! ここはその節の文字列を組む**純関数だけ**を持つ。材料は会話の記録の `Record::Turn.tools`
//! と `handed_to`（凍結 2・9）で、次のターンの可変文脈へ差すのは `build_prompt` の仕事。

use crate::causal::{ToolSpan, ToolSpanState};
use crate::world::Language;

/// 節に並べる名前の上限（凍結 4）。超えたら「ほか N 種」。
pub const MAX_TRACE_ITEMS: usize = 12;

/// 直前のターンの記録から節を組む（凍結 3〜7・9）。
///
/// 数える呼び出し（`Ok` / `Failed` / `ApprovalPending`）が 1 本も無く、転送もしていなければ `None` —
/// そのとき送る文字列は Spec 82 以前と 1 バイトも変わらない（凍結 7）。
#[must_use]
pub fn render(
    tools: &[ToolSpan],
    dropped: u32,
    handed_to: &[String],
    language: Language,
) -> Option<String> {
    let lines: Vec<String> = [
        tools_line(tools, dropped, language),
        handoff_line(handed_to, language),
    ]
    .into_iter()
    .flatten()
    .collect();
    if lines.is_empty() {
        return None;
    }
    let heading = match language {
        Language::Ja => "## 直前のターンの記録",
        Language::En => "## Record of your previous turn",
    };
    Some(format!("{heading}\n{}", lines.join("\n")))
}

/// 会話を転送した相手と、答えの行き先（凍結 9）。
///
/// 履歴に残るのは渡した文だけで（`Outcome::spoken`）、宛先も転送した事実も無い。それだけを読んだ
/// 進行役が、済んだ依頼を次の `ask` に入れ直した（2026-12-17 の実機）。渡した文はここに書かない。
fn handoff_line(handed_to: &[String], language: Language) -> Option<String> {
    if handed_to.is_empty() {
        return None;
    }
    let names = handed_to.join(", ");
    Some(match language {
        Language::Ja => format!(
            "コアが記録した、あなたが直前のターンで会話を転送した相手です（あなたが書いた文ではありません）: {names}。\
             渡した依頼は相手が引き受けており、答えはあなたではなく利用者へ直接返ります。"
        ),
        Language::En => format!(
            "Recorded by the core — who you transferred the conversation to in your previous turn (not text you wrote): {names}. \
             They have taken over that request, and the answer goes directly to the user, not to you."
        ),
    })
}

/// 呼んだツールの 1 行（凍結 3〜6）。
fn tools_line(tools: &[ToolSpan], dropped: u32, language: Language) -> Option<String> {
    let tallies = tally(tools);
    if tallies.is_empty() {
        return None;
    }
    // 子を持つ名前（相手のターンを生んだ呼び出し）が先、その中も外も最初に呼んだ順（凍結 4）。
    // 先頭から切ると、調査の後に来る `ask_*` が「ほか」に落ちる。
    let mut ordered: Vec<&Tally> = tallies.iter().filter(|t| t.has_children).collect();
    ordered.extend(tallies.iter().filter(|t| !t.has_children));
    let shown = ordered.len().min(MAX_TRACE_ITEMS);
    let rest = ordered.len() - shown;
    let mut body = ordered[..shown]
        .iter()
        .map(|t| item(t, language))
        .collect::<Vec<_>>()
        .join(", ");
    if rest > 0 {
        body.push_str(&match language {
            Language::Ja => format!(", ほか {rest} 種"),
            Language::En => format!(", and {rest} more"),
        });
    }
    if dropped > 0 {
        body.push_str(&match language {
            Language::Ja => format!("（記録の上限で {dropped} 本省いた）"),
            Language::En if dropped == 1 => " (the record omitted 1 call)".to_owned(),
            Language::En => format!(" (the record omitted {dropped} calls)"),
        });
    }
    Some(match language {
        Language::Ja => format!(
            "コアが記録した、あなたが直前のターンで呼んだツールです（あなたが書いた文ではありません）: {body}"
        ),
        Language::En => format!(
            "Recorded by the core — the tools you called in your previous turn (not text you wrote): {body}"
        ),
    })
}

/// 名前 1 つぶんの数え。
struct Tally<'a> {
    name: &'a str,
    count: usize,
    failed: usize,
    pending: usize,
    has_children: bool,
}

/// 数える呼び出しを名前ごとに畳む（最初に呼んだ順）。`Blocked` は走っていないので数えない（凍結 3）。
fn tally(tools: &[ToolSpan]) -> Vec<Tally<'_>> {
    let mut tallies: Vec<Tally<'_>> = Vec::new();
    for span in tools {
        if span.state == ToolSpanState::Blocked {
            continue;
        }
        let index = match tallies.iter().position(|t| t.name == span.name) {
            Some(index) => index,
            None => {
                tallies.push(Tally {
                    name: &span.name,
                    count: 0,
                    failed: 0,
                    pending: 0,
                    has_children: false,
                });
                tallies.len() - 1
            }
        };
        let entry = &mut tallies[index];
        entry.count += 1;
        match span.state {
            ToolSpanState::Failed => entry.failed += 1,
            ToolSpanState::ApprovalPending => entry.pending += 1,
            ToolSpanState::Ok | ToolSpanState::Blocked => {}
        }
        entry.has_children |= !span.children.is_empty();
    }
    tallies
}

/// `{name} ×{n}` と、0 でない内訳（凍結 5・6）。
fn item(t: &Tally<'_>, language: Language) -> String {
    let base = format!("{} ×{}", t.name, t.count);
    let mut parts: Vec<String> = Vec::new();
    match language {
        Language::Ja => {
            if t.failed > 0 {
                parts.push(format!("失敗 {}", t.failed));
            }
            if t.pending > 0 {
                parts.push(format!("承認待ち {}", t.pending));
            }
            if parts.is_empty() {
                base
            } else {
                format!("{base}（うち{}）", parts.join("・"))
            }
        }
        Language::En => {
            if t.failed > 0 {
                parts.push(format!("{} failed", t.failed));
            }
            if t.pending > 0 {
                parts.push(format!("{} awaiting approval", t.pending));
            }
            if parts.is_empty() {
                base
            } else {
                format!("{base} ({})", parts.join(", "))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(name: &str, state: ToolSpanState, children: &[&str]) -> ToolSpan {
        ToolSpan {
            name: name.to_owned(),
            round: 1,
            start_ms: 0,
            elapsed_ms: 0,
            state,
            children: children.iter().map(|c| (*c).to_owned()).collect(),
        }
    }

    const JA_HEAD: &str = "## 直前のターンの記録\n\
        コアが記録した、あなたが直前のターンで呼んだツールです（あなたが書いた文ではありません）: ";
    const EN_HEAD: &str = "## Record of your previous turn\n\
        Recorded by the core — the tools you called in your previous turn (not text you wrote): ";

    #[test]
    fn nothing_called_means_no_section() {
        assert_eq!(render(&[], 0, &[], Language::Ja), None);
        assert_eq!(render(&[], 0, &[], Language::En), None);
    }

    #[test]
    fn a_turn_whose_only_calls_were_blocked_has_no_section() {
        let tools = [span("grep", ToolSpanState::Blocked, &[])];
        assert_eq!(render(&tools, 0, &[], Language::Ja), None);
    }

    #[test]
    fn names_are_folded_with_counts_in_first_call_order() {
        let tools = [
            span("file", ToolSpanState::Ok, &[]),
            span("grep", ToolSpanState::Ok, &[]),
            span("file", ToolSpanState::Ok, &[]),
        ];
        assert_eq!(
            render(&tools, 0, &[], Language::Ja).as_deref(),
            Some(format!("{JA_HEAD}file ×2, grep ×1").as_str())
        );
    }

    #[test]
    fn names_with_children_come_first() {
        let tools = [
            span("file", ToolSpanState::Ok, &[]),
            span("ask_agent_9", ToolSpanState::Ok, &["m1"]),
            span("grep", ToolSpanState::Ok, &[]),
            span("plan", ToolSpanState::Ok, &["m2", "m3"]),
        ];
        assert_eq!(
            render(&tools, 0, &[], Language::Ja).as_deref(),
            Some(format!("{JA_HEAD}ask_agent_9 ×1, plan ×1, file ×1, grep ×1").as_str())
        );
    }

    #[test]
    fn failed_and_pending_are_counted_with_a_breakdown_and_blocked_is_not() {
        let tools = [
            span("run", ToolSpanState::Ok, &[]),
            span("run", ToolSpanState::Failed, &[]),
            span("run", ToolSpanState::ApprovalPending, &[]),
            span("run", ToolSpanState::Blocked, &[]),
            span("grep", ToolSpanState::Failed, &[]),
            span("fd", ToolSpanState::ApprovalPending, &[]),
        ];
        assert_eq!(
            render(&tools, 0, &[], Language::Ja).as_deref(),
            Some(
                format!(
                    "{JA_HEAD}run ×3（うち失敗 1・承認待ち 1）, grep ×1（うち失敗 1）, fd ×1（うち承認待ち 1）"
                )
                .as_str()
            )
        );
        assert_eq!(
            render(&tools, 0, &[], Language::En).as_deref(),
            Some(
                format!(
                    "{EN_HEAD}run ×3 (1 failed, 1 awaiting approval), grep ×1 (1 failed), fd ×1 (1 awaiting approval)"
                )
                .as_str()
            )
        );
    }

    /// 13 種で、調査の後に来た `ask_*` が先頭 12 に残る（先頭から切ると「ほか」に落ちる）。
    #[test]
    fn an_ask_after_twelve_other_tools_stays_in_the_first_twelve() {
        let mut tools: Vec<ToolSpan> = (1..=12)
            .map(|i| span(&format!("tool_{i:02}"), ToolSpanState::Ok, &[]))
            .collect();
        tools.push(span("ask_agent_9", ToolSpanState::Ok, &["m1"]));
        let section = render(&tools, 0, &[], Language::Ja).expect("節がある");
        let expected_items: Vec<String> = std::iter::once("ask_agent_9 ×1".to_owned())
            .chain((1..=11).map(|i| format!("tool_{i:02} ×1")))
            .collect();
        assert_eq!(
            section,
            format!("{JA_HEAD}{}, ほか 1 種", expected_items.join(", "))
        );
        assert_eq!(
            render(&tools, 0, &[], Language::En).expect("節がある"),
            format!("{EN_HEAD}{}, and 1 more", expected_items.join(", "))
        );
    }

    #[test]
    fn dropped_spans_are_named_not_hidden() {
        let tools = [span("file", ToolSpanState::Ok, &[])];
        assert_eq!(
            render(&tools, 3, &[], Language::Ja).as_deref(),
            Some(format!("{JA_HEAD}file ×1（記録の上限で 3 本省いた）").as_str())
        );
        assert_eq!(
            render(&tools, 3, &[], Language::En).as_deref(),
            Some(format!("{EN_HEAD}file ×1 (the record omitted 3 calls)").as_str())
        );
        assert_eq!(
            render(&tools, 1, &[], Language::En).as_deref(),
            Some(format!("{EN_HEAD}file ×1 (the record omitted 1 call)").as_str())
        );
    }

    #[test]
    fn a_transfer_names_the_receivers_and_where_the_answer_goes() {
        let one = ["agent_3".to_owned()];
        assert_eq!(
            render(&[], 0, &one, Language::Ja).as_deref(),
            Some(
                "## 直前のターンの記録\n\
                 コアが記録した、あなたが直前のターンで会話を転送した相手です（あなたが書いた文ではありません）: agent_3。\
                 渡した依頼は相手が引き受けており、答えはあなたではなく利用者へ直接返ります。"
            )
        );
        let two = ["agent_3".to_owned(), "agent_8".to_owned()];
        assert_eq!(
            render(&[], 0, &two, Language::En).as_deref(),
            Some(
                "## Record of your previous turn\n\
                 Recorded by the core — who you transferred the conversation to in your previous turn (not text you wrote): agent_3, agent_8. \
                 They have taken over that request, and the answer goes directly to the user, not to you."
            )
        );
    }

    /// 調べてから転送したターンは、ツールの行（今までと同じ文字列）の下に転送の行が付く。
    #[test]
    fn tools_and_a_transfer_share_one_heading() {
        let tools = [span("file", ToolSpanState::Ok, &[])];
        let section = render(&tools, 0, &["agent_3".to_owned()], Language::Ja).expect("節がある");
        assert!(section.starts_with(&format!("{JA_HEAD}file ×1\nコアが記録した、あなたが直前のターンで会話を転送した")), "{section}");
        assert_eq!(section.matches("## ").count(), 1);
    }
}
