//! 目標の案（Spec 93）の配線 — ツール `suggest_goal`・記録・承認・却下・担当へ知らせる 1 行。
//!
//! 型と検査と返す文は [`crate::goal_suggestion`]。ここは状態と副作用だけを持つ。
//!
//! **変える順序は全部同じ**（契約の不変条件 8）: 目標のロック → 検査 → 新しい状態を組む → **保存** → メモリの
//! 差し替え → 回数と却下の名前 → ログ → イベント。保存に失敗したら何も変えない（「記録しました」と返さない）。

use std::collections::HashSet;
use std::sync::atomic::Ordering;

use super::goals::{GoalBook, changed};
use super::*;

use crate::causal::Cause;
use crate::config_store::{GoalsFile, SuggestionRows};
use crate::event::GoalSuggestionNotice;
use crate::goal::{self, Goal, GoalDraft, Proposal};
use crate::goal_suggestion::{
    self, DEFAULT_CEILING, EditedSuggestion, FirstRun, GoalSuggestion, MAX_CALLS_PER_TURN, MAX_RECORDS_PER_SESSION,
    SUGGEST_GOAL, SuggestOutcome, Suggested, joined_objective, name_key,
};
use crate::next_steps::offered_for;
use crate::tool::TurnOrigin;
use crate::world::Language;

/// 案の一覧と、出しすぎを抑えるための覚え書き。
#[derive(Default)]
pub(super) struct SuggestionBook {
    /// 承認を待っている案（1 体につき 1 件）。`goals.json` へ保存する。
    pub(super) rows: Vec<GoalSuggestion>,
    /// （個体, 会話）→ 記録した数。**メモリだけ**（忘れても、出しすぎの目安が 0 に戻るだけ）。
    recorded: HashMap<(AgentId, String), u32>,
    /// 会話 → 却下された名前（[`name_key`]）。どの個体の案かを問わない。メモリだけ。
    dismissed: HashMap<String, HashSet<String>>,
    /// 個体 → 直前の案がどうなったか。次のターンで 1 度だけ知らせて消す。メモリだけ。
    decided: HashMap<AgentId, Decided>,
}

impl SuggestionBook {
    /// 保存してあった案から始める。回数と却下の名前は持ち越さない。
    pub(super) fn with_rows(rows: Vec<GoalSuggestion>) -> Self {
        Self { rows, ..Self::default() }
    }
}

/// 利用者が案をどう決めたか（担当へ知らせる 1 行の材料）。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Decided {
    title: String,
    how: Decision,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Decision {
    Accepted,
    Edited { title: String },
    OtherOwner(AgentId),
    Dismissed,
}

/// 画面へ渡す 1 件（画面はこれだけで描く）。
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalSuggestionView {
    /// 案の全部の欄。
    #[serde(flatten)]
    pub suggestion: GoalSuggestion,
    /// 担当の個体が今も居るか。
    pub owner_exists: bool,
    /// 承認したときの目的（終わりの条件をつないだ後）。
    pub full_objective: String,
}

/// 同梱 `suggest_goal`。提示は個体の設定だけで決まる（場面で出し入れすると入力キャッシュが書き直しになる）。
pub(super) struct SuggestGoalTool {
    shared: Weak<Shared>,
}

impl SuggestGoalTool {
    pub(super) fn new(shared: Weak<Shared>) -> Self {
        Self { shared }
    }
}

#[async_trait::async_trait]
impl AgentTool for SuggestGoalTool {
    fn name(&self) -> &str {
        SUGGEST_GOAL
    }

    fn description(&self, language: Language) -> String {
        goal_suggestion::description(language).to_owned()
    }

    fn parameters(&self, language: Language) -> serde_json::Value {
        goal_suggestion::parameters(language)
    }

    async fn spec_for(&self, ctx: &ToolContext) -> Option<crate::llm::ToolSpec> {
        ctx.allow_goal_suggestions.then(|| self.spec(ctx.language))
    }

    /// 理由欄は付けない — 引数がそのまま案として画面に出る。
    fn wants_reason(&self) -> bool {
        false
    }

    /// 自前のツールなので「外部ツール」とは出さない。
    fn reason_when_unasked(&self) -> crate::tool_reason::ReasonState {
        crate::tool_reason::ReasonState::Excluded
    }

    async fn call(&self, ctx: &ToolContext, args: &serde_json::Value) -> CoreResult<String> {
        let language = ctx.language;
        // 提示と同じ値を見る（設定を切った直後の周に残った呼び出し）。
        let (Some(shared), Some(origin), true) =
            (self.shared.upgrade(), ctx.turn_origin.as_deref(), ctx.allow_goal_suggestions)
        else {
            return Ok(SuggestOutcome::Origin.reply(language));
        };
        let (outcome, id) = suggest(&shared, &ctx.agent_id, origin, args, language).await;
        note!(
            "goal suggest: agent={} suggestion={} outcome={} chars={}",
            ctx.agent_id,
            id.as_deref().unwrap_or("-"),
            outcome.as_str(),
            goal_suggestion::chars_of(args, language),
        );
        Ok(outcome.reply(language))
    }
}

/// 利用者が答えを待っているターンか（D0）。次の候補（Spec 90）と同じ問いなので、同じ 2 つの判定を使う。
async fn user_is_waiting(shared: &Shared, via: crate::causal::TurnVia, session: Option<&str>, root: &str) -> bool {
    offered_for(via)
        && shared
            .message_in(session, root)
            .await
            .is_some_and(|message| message.from == Endpoint::User)
}

/// 1 回の呼び出し。**上から順に見て断る**（契約の不変条件 2）。2 つ目の値は、記録した案の id。
async fn suggest(
    shared: &Shared,
    agent: &AgentId,
    origin: &TurnOrigin,
    args: &serde_json::Value,
    language: Language,
) -> (SuggestOutcome, Option<String>) {
    // 結果を問わず数える（`here` や `invalid` を繰り返す形もここで止まる）。
    if origin.suggest_calls.fetch_add(1, Ordering::Relaxed) >= MAX_CALLS_PER_TURN {
        return (SuggestOutcome::Limit, None);
    }
    if goal_suggestion::is_here(args) {
        return (SuggestOutcome::Here, None);
    }
    if !user_is_waiting(shared, origin.via, origin.session_id.as_deref(), &origin.root).await {
        return (SuggestOutcome::Origin, None);
    }
    if shared.goals_blocked.is_some() {
        return (SuggestOutcome::Blocked, None);
    }
    let now_ms = crate::model::now_ms();
    let Suggested { title, objective, done_when, deadline_ms, first_run } =
        match goal_suggestion::parse(args, now_ms, language) {
            Ok(parsed) => parsed,
            Err(reasons) => return (SuggestOutcome::Invalid(reasons), None),
        };

    let session = origin.session_id.clone().unwrap_or_else(|| "-".to_owned());
    let key = name_key(&title);
    let mut book = shared.goals.write().await;
    if book
        .goals
        .iter()
        .any(|goal| &goal.owner == agent && goal.status.is_open() && name_key(&goal.title) == key)
    {
        return (SuggestOutcome::DuplicateGoal { title }, None);
    }
    if book.suggestions.dismissed.get(&session).is_some_and(|names| names.contains(&key)) {
        return (SuggestOutcome::DuplicateDismissed { title }, None);
    }
    let counter = (agent.clone(), session.clone());
    let recorded = book.suggestions.recorded.get(&counter).copied().unwrap_or(0);
    if recorded >= MAX_RECORDS_PER_SESSION {
        return (SuggestOutcome::Limit, None);
    }

    let previous = book.suggestions.rows.iter().find(|one| &one.agent_id == agent).cloned();
    let next = GoalSuggestion {
        id: uuid::Uuid::new_v4().to_string(),
        agent_id: agent.clone(),
        title: title.clone(),
        objective,
        done_when,
        deadline_ms,
        first_run,
        session_id: session,
        suggested_at_ms: now_ms,
        replaced: previous.as_ref().map_or(0, |one| one.replaced.saturating_add(1)),
        unknown: crate::model::UnknownFields::default(),
    };
    let id = next.id.clone();
    let mut rows: Vec<GoalSuggestion> =
        book.suggestions.rows.iter().filter(|one| &one.agent_id != agent).cloned().collect();
    rows.push(next);
    if let Err(err) = commit(shared, &mut book, None, rows).await {
        note!("goal: 目標の案を保存できませんでした（agent={agent}）: {err}");
        return (SuggestOutcome::SaveFailed, None);
    }
    book.suggestions.recorded.insert(counter, recorded + 1);
    // 置き換えでは鳴らさない（1 つの案につき通知は 1 回）。
    let notice = previous.is_none().then_some(GoalSuggestionNotice::Suggested);
    emit(shared, agent, &title, notice);
    let outcome = match previous {
        Some(previous) => SuggestOutcome::Replaced { title, previous: previous.title },
        None => SuggestOutcome::Recorded { title },
    };
    (outcome, Some(id))
}

/// 保存してから、メモリを差し替える。失敗したら何も変わらない。
async fn commit(
    shared: &Shared,
    book: &mut GoalBook,
    added: Option<Goal>,
    rows: Vec<GoalSuggestion>,
) -> CoreResult<()> {
    let goals = added.map(|goal| {
        let mut goals = book.goals.clone();
        goals.push(goal);
        goals
    });
    shared
        .store
        .save_goals(GoalsFile {
            goals: goals.as_deref().unwrap_or(&book.goals),
            suggestions: SuggestionRows::Known(&rows),
            unknown: &book.unknown,
        })
        .await?;
    if let Some(goals) = goals {
        book.goals = goals;
    }
    book.suggestions.rows = rows;
    Ok(())
}

fn emit(shared: &Shared, agent: &AgentId, title: &str, notice: Option<GoalSuggestionNotice>) {
    shared.emit(CoreEvent::GoalSuggestionsChanged {
        agent_id: agent.clone(),
        title: title.to_owned(),
        notice,
    });
}

/// 担当へ知らせる文（契約の `context_line`）。ツールの結果は次のターンに残らないので、これが無いと担当は
/// 承認待ちの案を忘れ、別の会話で新しい案を出して前の案を消す。
///
/// 許した個体の、利用者が答えを待っているターンにだけ出る。決まったことは 1 度だけ知らせる。
pub(super) async fn context_line(
    shared: &Shared,
    agent: &AgentId,
    allowed: bool,
    session: &SessionRef,
    cause: &Cause,
    language: Language,
) -> Option<String> {
    if !allowed || !shared.config.offer_goal_suggestions {
        return None;
    }
    {
        let book = shared.goals.read().await;
        if !book.suggestions.decided.contains_key(agent)
            && !book.suggestions.rows.iter().any(|one| &one.agent_id == agent)
        {
            return None;
        }
    }
    if !user_is_waiting(shared, cause.via, session.id(), &cause.root).await {
        return None;
    }
    let mut book = shared.goals.write().await;
    let decided = book.suggestions.decided.remove(agent).map(|decided| decided.line(language));
    let waiting = book.suggestions.rows.iter().find(|one| &one.agent_id == agent).map(|one| {
        let title = safe(&one.title);
        match language {
            Language::Ja => format!(
                "承認待ちの目標の案: 『{title}』（利用者はまだ決めていない。新しい案を記録すると、これは消える）"
            ),
            Language::En => format!(
                "Suggested goal awaiting approval: \"{title}\" (the user has not decided yet; recording a new \
                 suggestion discards this one)"
            ),
        }
    });
    let lines: Vec<String> = decided.into_iter().chain(waiting).collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// 名前は封筒の無害化（Spec 26）を通す。
fn safe(title: &str) -> String {
    crate::sender_envelope::defuse(title).0
}

impl Decided {
    fn line(&self, language: Language) -> String {
        let title = safe(&self.title);
        match (language, &self.how) {
            (Language::Ja, how) => {
                let how = match how {
                    Decision::Accepted => "承認された".to_owned(),
                    Decision::Edited { title } => format!("直して承認された（名前は『{}』）", safe(title)),
                    Decision::OtherOwner(id) => format!("別の担当（{id}）で承認された"),
                    Decision::Dismissed => "却下された".to_owned(),
                };
                format!("あなたの目標の案『{title}』は、{how}")
            }
            (Language::En, how) => {
                let how = match how {
                    Decision::Accepted => "approved".to_owned(),
                    Decision::Edited { title } => format!("approved with edits (it is now named \"{}\")", safe(title)),
                    Decision::OtherOwner(id) => format!("approved with a different owner ({id})"),
                    Decision::Dismissed => "dismissed".to_owned(),
                };
                format!("Your suggested goal \"{title}\" was {how}")
            }
        }
    }
}

fn refuse(reason: impl ToString) -> CoreError {
    CoreError::InvalidGoal { reason: reason.to_string() }
}

impl Orchestrator {
    /// 承認を待っている目標の案（古い順）。
    pub async fn goal_suggestions(&self) -> Vec<GoalSuggestionView> {
        let rows = self.shared.goals.read().await.suggestions.rows.clone();
        let world = self.shared.world.read().await;
        let language = world.language().unwrap_or(Language::Ja);
        let mut views: Vec<GoalSuggestionView> = rows
            .into_iter()
            .map(|one| GoalSuggestionView {
                owner_exists: world.agent(&one.agent_id).is_ok(),
                full_objective: joined_objective(&one.objective, &one.done_when, language),
                suggestion: one,
            })
            .collect();
        views.sort_by_key(|view| view.suggestion.suggested_at_ms);
        views
    }

    /// 案を承認して目標を作る。**承認だけでは何も発火しない** — 最初の 1 回は「次の回の提案」に入り、もう一度承認を通る。
    ///
    /// `edited` があれば、その中身だけで作る（案の値とは混ぜない）。
    ///
    /// # Errors
    /// - `id` が今の案と違う場合 [`CoreError::GoalSuggestionChanged`]
    /// - 担当が居ない・欄が不正・期限切れ・最初の 1 回が範囲の外・（素の承認で）同じ名前の開いた目標がある場合。
    ///   どれも案は残る
    /// - `goals.json` が保護されている場合 [`CoreError::GoalStoreBlocked`]
    pub async fn accept_goal_suggestion(&self, id: &str, edited: Option<EditedSuggestion>) -> CoreResult<Goal> {
        self.ensure_goals_writable()?;
        let mut book = self.shared.goals.write().await;
        let one = find(&book, id)?;
        let is_edited = edited.is_some();
        let (draft, first_run) = match edited {
            Some(EditedSuggestion { draft, first_run }) => (draft, first_run),
            None => {
                let language = self.shared.world.read().await.language().unwrap_or(Language::Ja);
                let draft = GoalDraft {
                    title: one.title.clone(),
                    objective: joined_objective(&one.objective, &one.done_when, language),
                    owner: one.agent_id.clone(),
                    token_ceiling: Some(DEFAULT_CEILING),
                    deadline_ms: one.deadline_ms,
                    done_check: None,
                };
                (draft, one.first_run.clone())
            }
        };
        draft.validate().map_err(refuse)?;
        self.shared.world.read().await.agent(&draft.owner)?;
        // 直して承認では断らない（手で目標を作るときも見ていない。注意は画面が出す）。
        let key = name_key(&draft.title);
        if !is_edited
            && book
                .goals
                .iter()
                .any(|goal| goal.owner == draft.owner && goal.status.is_open() && name_key(&goal.title) == key)
        {
            return Err(refuse("同じ名前の目標を、この担当が既に持っています"));
        }
        let now_ms = crate::model::now_ms();
        let mut created = super::goals::new_goal(draft, now_ms);
        goal::can_be_active(&created, now_ms).map_err(refuse)?;
        if let Some(run) = first_run {
            // 承認した時刻から数える。
            goal_suggestion::check_first_run(&run, created.deadline_ms, now_ms).map_err(refuse)?;
            let FirstRun { after_minutes, message } = run;
            let (at_ms, _) = goal::proposal_due(now_ms, Some(after_minutes), None)
                .map_err(|_| refuse(goal_suggestion::BadFirstRun::OutOfRange))?;
            created.pending_proposal =
                Some(Proposal { at_ms, message: message.trim().to_owned(), proposed_at_ms: now_ms });
        }

        let rows = without(&book, id);
        commit(&self.shared, &mut book, Some(created.clone()), rows).await?;
        // 通ったので、その個体の回数は 0 に戻す。
        book.suggestions.recorded.retain(|(agent, _), _| agent != &one.agent_id);
        let how = if created.owner != one.agent_id {
            Decision::OtherOwner(created.owner.clone())
        } else if is_edited {
            Decision::Edited { title: created.title.clone() }
        } else {
            Decision::Accepted
        };
        book.suggestions.decided.insert(one.agent_id.clone(), Decided { title: one.title.clone(), how });
        note!(
            "goal suggestion: suggestion={id} decision={} goal={}",
            if is_edited { "edited" } else { "accepted" },
            created.id,
        );
        changed(&self.shared, &created, None);
        emit(&self.shared, &one.agent_id, &one.title, None);
        Ok(created)
    }

    /// 案を却下する。同じ会話で同じ名前の案は、もう記録されない。
    ///
    /// # Errors
    /// `id` が今の案と違う場合 [`CoreError::GoalSuggestionChanged`]・`goals.json` が保護されている場合。
    pub async fn dismiss_goal_suggestion(&self, id: &str) -> CoreResult<()> {
        self.ensure_goals_writable()?;
        let mut book = self.shared.goals.write().await;
        let one = find(&book, id)?;
        let rows = without(&book, id);
        commit(&self.shared, &mut book, None, rows).await?;
        book.suggestions.dismissed.entry(one.session_id.clone()).or_default().insert(name_key(&one.title));
        book.suggestions
            .decided
            .insert(one.agent_id.clone(), Decided { title: one.title.clone(), how: Decision::Dismissed });
        note!("goal suggestion: suggestion={id} decision=dismissed goal=-");
        emit(&self.shared, &one.agent_id, &one.title, None);
        Ok(())
    }
}

fn find(book: &GoalBook, id: &str) -> CoreResult<GoalSuggestion> {
    book.suggestions.rows.iter().find(|one| one.id == id).cloned().ok_or(CoreError::GoalSuggestionChanged)
}

fn without(book: &GoalBook, id: &str) -> Vec<GoalSuggestion> {
    book.suggestions.rows.iter().filter(|one| one.id != id).cloned().collect()
}
