//! 目標の案（Spec 93・`goal_suggestion_contract`）の純機構 — 型・引数の検査・名前の比べ方・モデルへ返す文。
//!
//! 状態と副作用（ロック・保存・回数・イベント）は `orchestrator/suggestions.rs`。
//!
//! **説明文と引数の説明は P0 で測った文そのもの。** 変えたら測り直す（契約の文と一致することをテストが留める）。

use serde::{Deserialize, Serialize};

use crate::goal::{
    InvalidProposal, MAX_OBJECTIVE_CHARS, MAX_PROPOSAL_CHARS, MAX_PROPOSAL_MINUTES, MAX_TITLE_CHARS,
    MIN_PROPOSAL_MINUTES, check_proposal_message, proposal_due,
};
use crate::llm::ToolSpec;
use crate::model::{AgentId, UnknownFields};
use crate::world::Language;

/// ツールの名前。
pub const SUGGEST_GOAL: &str = "suggest_goal";
/// 終わりの条件の字数の上限。
pub const MAX_DONE_WHEN_CHARS: usize = 400;
/// 期限は、今からこれ以上先（ミリ秒）。
pub const MIN_DEADLINE_AHEAD_MS: u64 = 3_600_000;
/// 1 ターンで見る呼び出しの数（これを超えた呼び出しは中身を見ずに断る）。
pub const MAX_CALLS_PER_TURN: u32 = 3;
/// 1 つの会話で 1 体が記録できる数（置き換えも数える）。
pub const MAX_RECORDS_PER_SESSION: u32 = 3;
/// 承認で作る目標の累計の天井（画面の初期値と同じ）。
pub const DEFAULT_CEILING: u64 = 2_000_000;

/// 承認を待っている目標の案。**1 体につき 1 件。**
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalSuggestion {
    /// 記録のたびに新しい UUID v4（置き換えでも引き継がない — 利用者が見ていた案への操作を、読んでいない案に当てない）。
    pub id: String,
    /// 提案した個体。
    pub agent_id: AgentId,
    /// 一覧に出す短い名前。
    pub title: String,
    /// 目的の文。
    pub objective: String,
    /// 終わりの条件。
    pub done_when: String,
    /// 期限（UTC の epoch ミリ秒）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_ms: Option<u64>,
    /// 最初の 1 回。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_run: Option<FirstRun>,
    /// 提案した会話（保存先の無い村では `-`）。
    pub session_id: String,
    /// 提案した時刻（epoch ミリ秒）。
    pub suggested_at_ms: u64,
    /// この案が置き換えてきた数。
    #[serde(default)]
    pub replaced: u64,
    /// この版が知らない欄。
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// 最初の 1 回。**時刻ではなく「承認してから何分後か」で持つ**（承認がいつになるかは分からない）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirstRun {
    /// 承認した時刻から数えて何分後か。
    pub after_minutes: u64,
    /// その回の依頼文。
    pub message: String,
}

/// 直して承認するときに、利用者が決めた中身。案の値とは混ぜない。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditedSuggestion {
    /// 作る目標。
    pub draft: crate::goal::GoalDraft,
    /// 最初の 1 回。`None` = 付けない。
    #[serde(default)]
    pub first_run: Option<FirstRun>,
}

/// 検査を通った提案の中身。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggested {
    /// 名前（前後の空白を落とした）。
    pub title: String,
    /// 目的。
    pub objective: String,
    /// 終わりの条件。
    pub done_when: String,
    /// 期限。
    pub deadline_ms: Option<u64>,
    /// 最初の 1 回。
    pub first_run: Option<FirstRun>,
}

/// 目的と終わりの条件をつなぐ。**つなぐのはここだけ**（長さの検査・一覧・承認が共有する）。
#[must_use]
pub fn joined_objective(objective: &str, done_when: &str, language: Language) -> String {
    let heading = language.pick("終わりの条件: ", "Done when: ");
    format!("{}\n{heading}{}", objective.trim(), done_when.trim())
}

/// つないだ字数。**長いほうの見出しで数える** — 提案と承認のあいだに村の言語が変わっても上限を超えない。
#[must_use]
pub fn joined_chars(objective: &str, done_when: &str) -> usize {
    [Language::Ja, Language::En]
        .map(|language| joined_objective(objective, done_when, language).chars().count())
        .into_iter()
        .max()
        .unwrap_or(0)
}

/// 名前の比べ方: 空白を全部除き、全角の英数字と記号（U+FF01〜FF5E）を半角にし、小文字にする。
#[must_use]
pub fn name_key(title: &str) -> String {
    title
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match u32::from(c) {
            code @ 0xFF01..=0xFF5E => char::from_u32(code - 0xFEE0).unwrap_or(c),
            _ => c,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

/// `scope` が `here` か（記録しない側）。
#[must_use]
pub fn is_here(args: &serde_json::Value) -> bool {
    text_of(args, "scope") == Some("here")
}

/// ログの `chars=`（つないだ後の目的の字数。中身が無ければ 0）。
#[must_use]
pub fn chars_of(args: &serde_json::Value, language: Language) -> usize {
    match (text_of(args, "objective"), text_of(args, "done_when")) {
        (Some(objective), Some(done_when)) => joined_objective(objective, done_when, language).chars().count(),
        _ => 0,
    }
}

/// 空の値（`""`・空白だけ・`null`）は「指定なし」（`failures.md` #170）。
fn text_of<'a>(args: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// 引数の検査。落ちた理由を全部、村の言語で返す。
///
/// # Errors
/// 受け付けられない欄が 1 つでもあれば、その理由の一覧。
pub fn parse(args: &serde_json::Value, now_ms: u64, language: Language) -> Result<Suggested, Vec<String>> {
    let ja = language == Language::Ja;
    let mut bad: Vec<String> = Vec::new();
    let missing = |field: &str| if ja { format!("`{field}` がありません") } else { format!("`{field}` is missing") };
    let too_long = |field: &str, max: usize, given: usize| {
        let max = grouped(max);
        if ja {
            format!("`{field}` は {max} 字までです（{given} 字）")
        } else {
            format!("`{field}` can be at most {max} characters ({given} given)")
        }
    };

    match text_of(args, "scope") {
        Some("multi_run") => {}
        None => bad.push(missing("scope")),
        Some(_) => bad.push(
            language.pick("`scope` は here か multi_run です", "`scope` must be here or multi_run").to_owned(),
        ),
    }
    let mut required = |field: &'static str| {
        let value = text_of(args, field);
        if value.is_none() {
            bad.push(missing(field));
        }
        value.unwrap_or_default()
    };
    let title = required("title");
    let objective = required("objective");
    let done_when = required("done_when");
    if title.contains(['\n', '\r']) {
        bad.push(language.pick("`title` に改行は使えません", "`title` cannot contain line breaks").to_owned());
    }
    let given = title.chars().count();
    if given > MAX_TITLE_CHARS {
        bad.push(too_long("title", MAX_TITLE_CHARS, given));
    }
    let given = done_when.chars().count();
    if given > MAX_DONE_WHEN_CHARS {
        bad.push(too_long("done_when", MAX_DONE_WHEN_CHARS, given));
    }
    let given = joined_chars(objective, done_when);
    if given > MAX_OBJECTIVE_CHARS {
        bad.push(if ja {
            format!("`objective` と `done_when` は合わせて 2,000 字までです（{given} 字）")
        } else {
            format!("`objective` and `done_when` together can be at most 2,000 characters ({given} given)")
        });
    }

    let mut deadline_ms = None;
    if let Some(text) = text_of(args, "deadline") {
        // ミリ秒未満は切り捨ててから比べる（`timestamp_millis`）。
        match chrono::DateTime::parse_from_rfc3339(text) {
            Ok(at) => {
                let at = u64::try_from(at.timestamp_millis()).unwrap_or(0);
                if at < now_ms.saturating_add(MIN_DEADLINE_AHEAD_MS) {
                    bad.push(
                        language
                            .pick("`deadline` は 1 時間以上先にしてください", "`deadline` must be at least one hour ahead")
                            .to_owned(),
                    );
                } else {
                    deadline_ms = Some(at);
                }
            }
            Err(_) => bad.push(if ja {
                format!(
                    "`deadline` の `{text}` は読めません。オフセットつきの日時（例: 2027-03-31T18:00:00+09:00）で書いてください"
                )
            } else {
                format!(
                    "`deadline` value `{text}` cannot be read. Write a date-time with an offset (e.g. 2027-03-31T18:00:00+09:00)"
                )
            }),
        }
    }

    // 最初の 1 回は 2 つで 1 組。両方とも指定なし（分は 0 も）のときだけ「無し」。
    let minutes = args.get("first_run_after_minutes").filter(|value| {
        !value.is_null() && value.as_f64() != Some(0.0) && value.as_str().is_none_or(|text| !text.trim().is_empty())
    });
    let message = text_of(args, "first_run_message");
    let mut first_run = None;
    match (minutes, message) {
        (None, None) => {}
        (Some(minutes), Some(message)) => {
            let run = minutes.as_u64().map(|after_minutes| FirstRun { after_minutes, message: message.to_owned() });
            match run.map(|run| check_first_run(&run, deadline_ms, now_ms).map(|()| run)) {
                Some(Ok(run)) => first_run = Some(run),
                Some(Err(BadFirstRun::TooLong { given })) => {
                    bad.push(too_long("first_run_message", MAX_PROPOSAL_CHARS, given));
                }
                Some(Err(BadFirstRun::AfterDeadline)) => bad.push(
                    language
                        .pick("最初の 1 回が `deadline` より後になります", "The first run would fall after `deadline`")
                        .to_owned(),
                ),
                None | Some(Err(BadFirstRun::OutOfRange | BadFirstRun::Empty)) => bad.push(
                    language
                        .pick(
                            "`first_run_after_minutes` は 5〜43,200 です",
                            "`first_run_after_minutes` must be from 5 to 43,200",
                        )
                        .to_owned(),
                ),
            }
        }
        _ => bad.push(
            language
                .pick(
                    "`first_run_after_minutes` と `first_run_message` は両方書くか、両方省いてください",
                    "Give both `first_run_after_minutes` and `first_run_message`, or neither",
                )
                .to_owned(),
        ),
    }

    if !bad.is_empty() {
        return Err(bad);
    }
    Ok(Suggested {
        title: title.to_owned(),
        objective: objective.to_owned(),
        done_when: done_when.to_owned(),
        deadline_ms,
        first_run,
    })
}

/// 最初の 1 回として受け付けられない理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BadFirstRun {
    /// 5 分より近い・30 日より遠い。
    #[error("最初の 1 回は、承認から {MIN_PROPOSAL_MINUTES}〜{MAX_PROPOSAL_MINUTES} 分後で指定してください")]
    OutOfRange,
    /// 本文が空。
    #[error("最初の 1 回の依頼文を入力してください")]
    Empty,
    /// 本文が長い。
    #[error("最初の 1 回の依頼文は {MAX_PROPOSAL_CHARS} 字までです（{given} 字）")]
    TooLong {
        /// 受け取った字数。
        given: usize,
    },
    /// 期限以後になる。
    #[error("最初の 1 回が期限より後になります")]
    AfterDeadline,
}

/// 最初の 1 回の検査（`propose_next` と同じ述語を通す）。`now_ms` は承認する時刻（提案のときは今）。
///
/// # Errors
/// 範囲の外・本文が空か長い・期限以後。
pub fn check_first_run(run: &FirstRun, deadline_ms: Option<u64>, now_ms: u64) -> Result<(), BadFirstRun> {
    check_proposal_message(&run.message).map_err(|err| match err {
        InvalidProposal::MessageTooLong { given } => BadFirstRun::TooLong { given },
        _ => BadFirstRun::Empty,
    })?;
    let (at_ms, _) = proposal_due(now_ms, Some(run.after_minutes), None).map_err(|_| BadFirstRun::OutOfRange)?;
    if deadline_ms.is_some_and(|deadline| at_ms >= deadline) {
        return Err(BadFirstRun::AfterDeadline);
    }
    Ok(())
}

/// 読み込んだ案を検査して残す。**期限切れと担当の不在は残す**（時間がたてば普通に起きる。承認のときに断る）。
///
/// 戻り値の 2 つ目は、落とした理由（起動ログへ 1 行ずつ）。
#[must_use]
pub fn load(rows: &[serde_json::Value]) -> (Vec<GoalSuggestion>, Vec<String>) {
    let mut dropped = Vec::new();
    let mut read: Vec<GoalSuggestion> = Vec::new();
    for row in rows {
        match serde_json::from_value::<GoalSuggestion>(row.clone()) {
            Ok(one) => match unreadable(&one) {
                None => read.push(one),
                Some(why) => dropped.push(format!("目標の案を 1 件落としました（{}）: {why}", one.agent_id)),
            },
            Err(err) => dropped.push(format!("読めない目標の案を 1 件落としました: {err}")),
        }
    }
    // 1 体に 1 件・id も 1 つ。新しいほうを残す。
    read.sort_by_key(|one| std::cmp::Reverse(one.suggested_at_ms));
    let mut kept: Vec<GoalSuggestion> = Vec::new();
    for one in read {
        if kept.iter().any(|k| k.agent_id == one.agent_id || k.id == one.id) {
            dropped.push(format!("目標の案を 1 件落としました（{}）: 新しい案があります", one.agent_id));
        } else {
            kept.push(one);
        }
    }
    kept.reverse();
    (kept, dropped)
}

fn unreadable(one: &GoalSuggestion) -> Option<&'static str> {
    let title = one.title.trim();
    if title.is_empty() || title.contains(['\n', '\r']) || title.chars().count() > MAX_TITLE_CHARS {
        return Some("名前が範囲の外です");
    }
    let done_when = one.done_when.trim();
    if one.objective.trim().is_empty() || done_when.is_empty() {
        return Some("目的か終わりの条件が空です");
    }
    if done_when.chars().count() > MAX_DONE_WHEN_CHARS
        || joined_chars(&one.objective, done_when) > MAX_OBJECTIVE_CHARS
    {
        return Some("目的か終わりの条件が長すぎます");
    }
    match &one.first_run {
        Some(run) if check_first_run(run, None, 0).is_err() => Some("最初の 1 回が範囲の外です"),
        _ => None,
    }
}

/// 呼び出しの結末。ログの `outcome=` と 1 対 1。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SuggestOutcome {
    /// 記録した。
    Recorded {
        /// 案の名前。
        title: String,
    },
    /// 前の案を置き換えて記録した。
    Replaced {
        /// 案の名前。
        title: String,
        /// 消えた案の名前。
        previous: String,
    },
    /// この依頼の中で終わる、と本人が決めた。
    Here,
    /// 利用者が答えを待っているターンではない。
    Origin,
    /// 検査に落ちた。
    Invalid(Vec<String>),
    /// 同じ名前の開いた目標を担当している。
    DuplicateGoal {
        /// 名前。
        title: String,
    },
    /// この会話で却下された名前。
    DuplicateDismissed {
        /// 名前。
        title: String,
    },
    /// 回数の上限。
    Limit,
    /// `goals.json` が書き込み停止中。
    Blocked,
    /// 保存に失敗した。
    SaveFailed,
}

impl SuggestOutcome {
    /// ログの語。
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Recorded { .. } => "recorded",
            Self::Replaced { .. } => "replaced",
            Self::Here => "here",
            Self::Origin => "origin",
            Self::Invalid(_) => "invalid",
            Self::DuplicateGoal { .. } | Self::DuplicateDismissed { .. } => "duplicate",
            Self::Limit => "limit",
            Self::Blocked => "blocked",
            Self::SaveFailed => "save_failed",
        }
    }

    /// モデルへ返す文。**記録していないときは必ず「記録していません」で始める。**
    #[must_use]
    pub fn reply(&self, language: Language) -> String {
        let ja = language == Language::Ja;
        match self {
            Self::Recorded { title } => if ja {
                format!("目標の案「{title}」を記録しました。まだ目標ではありません（利用者が承認すると目標になります）。承認を前提に先へ進めず、いまの依頼にこのターンで答えてください。案を出したことは返事に書いてください。")
            } else {
                format!("Recorded the suggested goal \"{title}\". It is not a goal yet; it becomes one only if the user approves it. Do not proceed as if it were approved, and answer the current request in this turn. Say in your reply that you suggested it.")
            },
            Self::Replaced { title, previous } => if ja {
                format!("目標の案「{title}」を記録しました。前の案「{previous}」は消えました（持てる案は 1 つです）。まだ目標ではありません。いまの依頼にこのターンで答えてください。")
            } else {
                format!("Recorded the suggested goal \"{title}\". Your earlier suggestion \"{previous}\" has been discarded (you can hold one at a time). It is not a goal yet. Answer the current request in this turn.")
            },
            Self::Here => language.pick(
                "記録していません。この依頼の中で進めてください。",
                "Nothing was recorded. Carry out the work within this request.",
            ).to_owned(),
            Self::Origin => language.pick(
                "記録していません。目標の案を出せるのは、利用者が直接頼んだ依頼の中だけです。この依頼の中でもう一度呼んでも同じです。目標にしたほうがよいと思うなら、返事の文に書いてください。",
                "Nothing was recorded. Goals can be suggested only in requests the user made directly. Calling this again within this request will not change that. If you think the work should become a goal, say so in your reply.",
            ).to_owned(),
            Self::Invalid(reasons) => {
                let why = reasons.join(" / ");
                if ja {
                    format!("記録していません。{why}。直せるなら、もう一度だけ呼んでください。直せなければ、いまの依頼に答えてください。")
                } else {
                    format!("Nothing was recorded. {why}. If you can fix it, call once more. If not, answer the current request.")
                }
            }
            Self::DuplicateGoal { title } => if ja {
                format!("記録していません。同じ名前の目標「{title}」を既に担当しています。続きは `goal` で進めてください。")
            } else {
                format!("Nothing was recorded. You already own a goal named \"{title}\". Continue it with `goal`.")
            },
            Self::DuplicateDismissed { title } => if ja {
                format!("記録していません。「{title}」は、この会話で利用者が却下しました。名前を変えて出し直さないでください。")
            } else {
                format!("Nothing was recorded. The user dismissed \"{title}\" in this conversation. Do not suggest it again under another name.")
            },
            Self::Limit => language.pick(
                "記録していません。これ以上は受け付けません。利用者が望むなら、スケジュールの「目標」のタブから利用者が作れることを伝えてください。",
                "Nothing was recorded. No more suggestions are accepted here. If the user wants one, tell them they can create it themselves in the Goals tab of Schedules.",
            ).to_owned(),
            Self::Blocked | Self::SaveFailed => language.pick(
                "記録していません。目標の保存先に書けませんでした。案を出せなかったことを利用者に伝えてください。",
                "Nothing was recorded. The goal store could not be written. Tell the user the suggestion was not made.",
            ).to_owned(),
        }
    }
}

/// ツールの提示。引数は契約の並びのまま（`scope` を先頭に置き、最初に決めさせる）。
#[must_use]
pub fn spec(language: Language) -> ToolSpec {
    ToolSpec { name: SUGGEST_GOAL.to_owned(), description: description(language).to_owned(), parameters: parameters(language) }
}

/// 説明文。
#[must_use]
pub fn description(language: Language) -> &'static str {
    language.pick(
            concat!(
                "日や回を分けて進める仕事を、目標の案として記録する。案は、利用者が承認して初めて目標になる。\n",
                "使うのは、利用者がいま頼んだ仕事が、この依頼の中では終わらないときだけ。この依頼の中で終わる仕事・利用者が頼んでいない仕事・何がそろえば終わりかを書けない仕事・同じことを繰り返すだけの仕事には使わない。\n",
                "材料が足りず質問を返すときも、回を分けないと終わらないと依頼文から分かるなら、この場で案を記録する。\n",
                "持てる案は 1 つだけで、もう一度記録すると前の案は消える。候補をいくつか求められたら、候補は返事に書き、利用者が選んだ 1 つだけを記録する。断られたときは、名前を変えて出し直さない。案を記録しても、いまの依頼にはこのターンで答える。",
            ),
            concat!(
                "Record work that has to be carried out over several days or runs as a suggested goal. It becomes a goal only when the user approves it.\n",
                "Use it only when the work the user just asked for cannot be finished within this request. Do not use it for work that fits in this request, work the user did not ask for, work whose finish line you cannot state, or work that merely repeats.\n",
                "Even when you reply with a question because something is missing, record the suggestion now if the request itself shows that the work cannot be finished without several runs.\n",
                "You can hold one suggestion at a time; recording another one discards the earlier one. If the user wants several candidates, list them in your reply and record only the one they pick. If a call is refused, do not retry under another name. Even after recording, answer the current request in this turn.",
            ),
    )
}

/// 引数の schema。
#[must_use]
pub fn parameters(language: Language) -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "scope": { "type": "string", "enum": ["here", "multi_run"], "description": language.pick(
                "先に決める。here = この依頼の中で終わる（何も記録しない）/ multi_run = 日や回を分けないと終わらない",
                "Decide this first. here = it fits in this request (nothing is recorded) / multi_run = it cannot be finished without several days or runs",
            ) },
            "title": { "type": "string", "description": language.pick(
                "multi_run で必須。一覧に出す短い名前（80 字まで）",
                "Required for multi_run. A short name for the list (up to 80 characters)",
            ) },
            "objective": { "type": "string", "description": language.pick(
                "multi_run で必須。目的。この会話を読まない人にも分かるように書く。このターンで済ませた分は、済んだこととして書く",
                "Required for multi_run. The objective, written so that someone who has not read this conversation understands it. State what you already finished in this turn as done",
            ) },
            "done_when": { "type": "string", "description": language.pick(
                "multi_run で必須。何がそろえば終わりか（400 字まで）",
                "Required for multi_run. What has to be in place for it to be finished (up to 400 characters)",
            ) },
            "deadline": { "type": "string", "description": language.pick(
                "利用者が期限を言ったときだけ。オフセットつきの日時（例: 2027-03-31T18:00:00+09:00）",
                "Only when the user gave a deadline. A date-time with an offset (e.g. 2027-03-31T18:00:00+09:00)",
            ) },
            "first_run_after_minutes": { "type": "integer", "description": language.pick(
                "最初の 1 回を、利用者が承認してから何分後に行うか（5〜43,200）。first_run_message と一緒に書く",
                "How many minutes after the user approves to do the first run (5 to 43,200). Give it together with first_run_message",
            ) },
            "first_run_message": { "type": "string", "description": language.pick(
                "最初の 1 回に頼む内容（2,000 字まで）。その回の依頼文になる",
                "What to ask for on the first run (up to 2,000 characters). It becomes that run's request",
            ) },
        },
        "required": ["scope"],
    })
}

/// 3 桁ごとの区切り（上限を文に書くとき）。
fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: u64 = 1_800_000_000_000;

    fn good() -> serde_json::Value {
        json!({ "scope": "multi_run", "title": " 移行 ", "objective": "目的", "done_when": "条件" })
    }

    fn with(key: &str, value: serde_json::Value) -> serde_json::Value {
        let mut args = good();
        args[key] = value;
        args
    }

    fn at(ms: u64) -> String {
        chrono::DateTime::from_timestamp_millis(i64::try_from(ms).unwrap()).unwrap().to_rfc3339()
    }

    fn refused(args: &serde_json::Value) -> String {
        parse(args, NOW, Language::Ja).expect_err("断ること").join(" / ")
    }

    /// 説明文と引数の説明は P0 で測った文。返す文も契約の凍結どおり。**変えたら測り直す。**
    #[test]
    fn the_words_are_the_frozen_ones() {
        let contract = include_str!("../../../data_contract.yaml").replace("\r\n", "\n");
        let start = contract.find("\n  goal_suggestion_contract:").unwrap();
        let end = contract.find("\n  next_steps_contract:").unwrap();
        let contract = &contract[start..end];
        for language in [Language::Ja, Language::En] {
            for line in description(language).lines() {
                assert!(contract.contains(line.trim()), "説明文: {line}");
            }
            for (name, property) in parameters(language)["properties"].as_object().unwrap() {
                let text = property["description"].as_str().unwrap();
                assert!(contract.contains(text), "引数 {name}: {text}");
            }
            let (title, previous, why) = match language {
                Language::Ja => ("{名前}", "{前の名前}", "{どの欄がなぜ駄目か}"),
                Language::En => ("{title}", "{previous}", "{which field, and why}"),
            };
            let title = title.to_owned();
            for outcome in [
                SuggestOutcome::Recorded { title: title.clone() },
                SuggestOutcome::Replaced { title: title.clone(), previous: previous.into() },
                SuggestOutcome::Here,
                SuggestOutcome::Origin,
                SuggestOutcome::Invalid(vec![why.into()]),
                SuggestOutcome::DuplicateGoal { title: title.clone() },
                SuggestOutcome::DuplicateDismissed { title },
                SuggestOutcome::Limit,
                SuggestOutcome::Blocked,
                SuggestOutcome::SaveFailed,
            ] {
                let reply = outcome.reply(language);
                assert!(contract.contains(&reply), "{}: {reply}", outcome.as_str());
                let recorded = matches!(outcome, SuggestOutcome::Recorded { .. } | SuggestOutcome::Replaced { .. });
                let head = language.pick("記録していません。", "Nothing was recorded.");
                assert_eq!(reply.starts_with(head), !recorded);
            }
        }
    }

    #[test]
    fn a_good_call_is_read_and_empty_values_mean_not_given() {
        let args = json!({
            "scope": "multi_run", "title": " 移行 ", "objective": "目的", "done_when": "条件",
            "deadline": "", "first_run_after_minutes": 0, "first_run_message": null,
        });
        let got = parse(&args, NOW, Language::Ja).unwrap();
        assert_eq!((got.title.as_str(), got.deadline_ms, got.first_run), ("移行", None, None));
    }

    #[test]
    fn every_reason_is_named() {
        let long = |n: usize| serde_json::Value::from("あ".repeat(n));
        assert!(parse(&with("title", long(80)), NOW, Language::Ja).is_ok());
        assert_eq!(refused(&with("title", long(81))), "`title` は 80 字までです（81 字）");
        assert_eq!(refused(&with("title", "a\nb".into())), "`title` に改行は使えません");
        assert_eq!(refused(&with("title", " ".into())), "`title` がありません");
        assert_eq!(refused(&with("done_when", long(401))), "`done_when` は 400 字までです（401 字）");
        // 「条件」2 字 + 改行 + 長いほうの見出し（英語の 11 字）= 14 字。
        assert!(parse(&with("objective", long(1_986)), NOW, Language::Ja).is_ok());
        assert_eq!(
            refused(&with("objective", long(1_987))),
            "`objective` と `done_when` は合わせて 2,000 字までです（2001 字）"
        );
        assert_eq!(refused(&with("scope", "maybe".into())), "`scope` は here か multi_run です");

        assert!(parse(&with("deadline", at(NOW + 3_600_000).into()), NOW, Language::Ja).is_ok());
        assert_eq!(
            refused(&with("deadline", at(NOW + 3_599_999).into())),
            "`deadline` は 1 時間以上先にしてください"
        );
        // ミリ秒未満は切り捨ててから比べる。
        let text = at(NOW + 3_600_000).replace("+00:00", ".000900+00:00");
        assert_eq!(
            parse(&with("deadline", text.into()), NOW, Language::Ja).unwrap().deadline_ms,
            Some(NOW + 3_600_000)
        );
        assert!(refused(&with("deadline", "2027-03-31T18:00:00".into())).contains("は読めません"));

        let run = |minutes: serde_json::Value, message: serde_json::Value| {
            let mut args = with("first_run_after_minutes", minutes);
            args["first_run_message"] = message;
            args
        };
        let both = "`first_run_after_minutes` と `first_run_message` は両方書くか、両方省いてください";
        assert_eq!(refused(&run(10.into(), "".into())), both);
        assert_eq!(refused(&run(0.into(), "やる".into())), both);
        let range = "`first_run_after_minutes` は 5〜43,200 です";
        for minutes in [json!(4), json!(43_201), json!(-5), json!(7.5), json!("10")] {
            assert_eq!(refused(&run(minutes, "やる".into())), range);
        }
        assert!(parse(&run(5.into(), "やる".into()), NOW, Language::Ja).is_ok());
        assert_eq!(refused(&run(5.into(), long(2_001))), "`first_run_message` は 2,000 字までです（2001 字）");
        let mut args = run(60.into(), "やる".into());
        args["deadline"] = at(NOW + 3_600_000).into();
        assert_eq!(refused(&args), "最初の 1 回が `deadline` より後になります");
    }

    #[test]
    fn names_are_compared_without_spaces_width_and_case() {
        assert_eq!(name_key("ＡＰＩ　の 移行！"), name_key("api の移行!"));
        assert_ne!(name_key("移行"), name_key("移行2"));
    }
}
