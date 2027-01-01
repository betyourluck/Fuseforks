//! 次の候補（Spec 90）— いつ呼ぶか・呼び出し・使用量・画面への知らせ。
//!
//! 純機構（指針・道具・整形・ログ行）は [`crate::next_steps`]。
//!
//! - **答えを記録した後に切り離す**（S90-2）— 個体のターンも受信箱も待たせない
//! - **会話への参照（`SessionRef`）を持たない** — 持つと、返事の遅いモデルを待つ間その会話が
//!   「処理中」になり、消せなくなる。会話が先に消えたら、候補も使用量も捨てる
//! - 使用量は依頼の予算にも個体の累計にも入れない（S90-10）

use std::sync::Arc;
use std::time::Instant;

use crate::causal::TurnVia;
use crate::error::{CoreError, CoreResult, ErrorPayload};
use crate::event::CoreEvent;
use crate::llm::{ChatMessage, ChatRequest, ChatResponse, LlmError, ToolChoice, Usage};
use crate::model::{AgentId, AgentMessage, Endpoint, ModelTemplate, ModelTemplateId};
use crate::next_steps::{
    NextStepsOutcome, NextStepsStatus, OFFER_NEXT_STEPS, guide, log_line, material, offer_spec, offered_for,
    read_items,
};
use crate::note;
use crate::session_store::NextStepsRecord;
use crate::world::Language;

use super::{Orchestrator, SessionRef, Shared};

/// 候補を作る相手の答え（会話への参照は写さず、id だけを持つ）。
struct Answered {
    agent_id: AgentId,
    /// 保存先の無い村では `None`。
    session_id: Option<String>,
    /// 画面へ出す会話 id（保存先の無い村では `-`）。
    session_label: String,
    /// 図の根の発話の id。
    root_id: String,
    message_id: String,
    content: String,
    /// 転送で受け取った文。候補のモデルに見せる依頼は、あればこちら（なければ図の根の発話）。
    handed_over: Option<String>,
    /// 答えた時点の [`Shared::user_turn_mark`]。進んでいたら、利用者の次の依頼がもう走っている。
    user_turns: u64,
}

/// 利用者へ返した答えを記録した直後に呼ぶ。条件（S90-1）が揃えば、切り離して候補を作る。
///
/// 返し先が利用者であること・本文をモデルが書いたことは、呼び出し側が確かめてある。
///
/// `received` はこのターンが受け取った文。**使うのは転送のときだけ** — 図の根は「〜に転送して」で、答えが届くと
/// 用件が済んだと読まれうる。根を見せていた 2026-12-28 の実機では、転送の答えに 5 回中 5 回とも候補が出なかった。
pub(super) async fn offer(
    shared: &Arc<Shared>,
    agent_id: &AgentId,
    session: &SessionRef,
    cause: &crate::causal::Cause,
    received: &str,
    message_id: String,
    content: &str,
) {
    if !shared.config.offer_next_steps || !offered_for(cause.via) {
        return;
    }
    let (template, language) = {
        let world = shared.world.read().await;
        let Some(template) = world.next_steps_template() else {
            return;
        };
        (template.clone(), world.language().unwrap_or(Language::Ja))
    };
    let answered = Answered {
        agent_id: agent_id.clone(),
        session_id: session.id().map(str::to_owned),
        session_label: session.label().to_owned(),
        root_id: cause.root.clone(),
        message_id,
        content: content.to_owned(),
        handed_over: (cause.via == TurnVia::Handoff && !received.trim().is_empty()).then(|| received.to_owned()),
        user_turns: shared.user_turn_mark(agent_id, session.label()),
    };
    let shared = Arc::clone(shared);
    tokio::spawn(async move { run(&shared, &template, language, answered).await });
}

async fn run(shared: &Shared, template: &ModelTemplate, language: Language, answered: Answered) {
    // 出どころ（S90-1）。予定と外部の依頼・根を引けない依頼には出さない。
    let Some(root) = shared.message_in(answered.session_id.as_deref(), &answered.root_id).await else {
        return;
    };
    if root.from != Endpoint::User {
        return;
    }

    let started = Instant::now();
    let started_ms = crate::command::now_ms();
    let request = answered.handed_over.as_deref().unwrap_or(&root.content);
    let result = call(shared, template, language, request, &answered.content).await;
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

    let (outcome, items, usage, error) = match result {
        Ok(response) => {
            let items = read_items(&response.tool_calls);
            let outcome = if items.is_empty() {
                NextStepsOutcome::None
            } else if shared.user_spoke_after(answered.session_id.as_deref(), &answered.message_id).await
                || shared.user_turn_mark(&answered.agent_id, &answered.session_label) != answered.user_turns
            {
                NextStepsOutcome::Stale
            } else {
                NextStepsOutcome::Offered
            };
            (outcome, items, Some(response.usage), None)
        }
        Err(failure) => (NextStepsOutcome::Failed, Vec::new(), failure.usage, Some(failure.error)),
    };
    note!(
        "{}",
        log_line(
            answered.agent_id.as_str(),
            &template.model,
            outcome,
            items.len(),
            usage.as_ref(),
            elapsed_ms,
            error.as_ref().map(|e| e.code.as_str()),
        )
    );
    if let Some(usage) = usage {
        shared.record_next_steps(template, &answered, outcome, &usage, started_ms);
    }
    shared.set_next_steps_status(NextStepsStatus { ts_ms: crate::command::now_ms(), outcome, error });
    if outcome == NextStepsOutcome::Offered {
        shared.emit(CoreEvent::NextStepsOffered {
            session_id: answered.session_label,
            message_id: answered.message_id,
            agent_id: answered.agent_id,
            items,
        });
    }
}

/// 呼び出しの失敗。払ったと分かるときだけ使用量を持つ。
struct Failure {
    error: ErrorPayload,
    usage: Option<Usage>,
}

impl From<LlmError> for Box<Failure> {
    fn from(err: LlmError) -> Self {
        let usage = err.usage().copied();
        Box::new(Failure { error: ErrorPayload::from(&CoreError::Llm(err)), usage })
    }
}

/// 1 回だけ呼ぶ（S90-3）。固有スキルを外した複製はバックエンドのキャッシュへ入れない —
/// id が同じなので、入れると村の個体がスキル無しのバックエンドを掴む。
async fn call(
    shared: &Shared,
    template: &ModelTemplate,
    language: Language,
    request: &str,
    answer: &str,
) -> Result<ChatResponse, Box<Failure>> {
    let template = template.without_provider_skills();
    let resolution = shared.factory.create(&template)?;
    // 設定の不備はエコー応答へ退避される。ここで止めないと「候補なし」に見える。
    if let Some(reason) = resolution.degraded_reason {
        // `reason` はもう完成した表示文なので、`LlmError` に包み直さない（接頭辞が 2 つ付く）。
        let mut failure = Box::<Failure>::from(LlmError::Config(String::new()));
        failure.error.message = reason;
        return Err(failure);
    }
    let tool_choice = if crate::assist::force_supported(template.effective_provider()) {
        ToolChoice::Specific(OFFER_NEXT_STEPS.to_owned())
    } else {
        ToolChoice::Auto
    };
    resolution
        .backend
        .chat_once(ChatRequest {
            model: template.model.clone(),
            messages: vec![
                ChatMessage::system(guide(language)),
                ChatMessage::user(material(request, answer, language)),
            ],
            tools: vec![offer_spec(language)],
            tool_choice,
            temperature: template.temperature,
            max_tokens: template.max_output_tokens,
            effort: template.effort,
            cacheable_prefix_len: 0,
        })
        .await
        .map_err(Box::<Failure>::from)
}

impl Shared {
    /// 会話の中の発話を id で引く。保存先があれば保存先から（開いていない会話でも同じ経路）。
    pub(super) async fn message_in(&self, session_id: Option<&str>, message_id: &str) -> Option<AgentMessage> {
        match (&self.sessions, session_id) {
            (Some(store), Some(session_id)) => store.message(session_id, message_id).ok().flatten(),
            _ => self.log.read().await.iter().rev().find(|m| m.id == message_id).cloned(),
        }
    }

    /// その答えより後に、同じ会話で利用者が話したか（S90-6）。**時刻ではなく記録の順で見る。**
    /// 答えが見つからない（会話が消えた）ときも「話した」に倒す — 出す先が無い。
    async fn user_spoke_after(&self, session_id: Option<&str>, message_id: &str) -> bool {
        match (&self.sessions, session_id) {
            (Some(store), Some(session_id)) => store.user_spoke_after(session_id, message_id).unwrap_or(true),
            _ => {
                let log = self.log.read().await;
                log.iter().position(|m| m.id == message_id).is_none_or(|at| {
                    log[at + 1..].iter().any(|m| m.from == Endpoint::User)
                })
            }
        }
    }

    /// 利用者の依頼が、この個体のこの会話で次のターンになった（なる）。
    ///
    /// **記録の順だけでは足りない** — 答えを書いている最中に送られた依頼は、記録では答えより前に並ぶ。
    /// 今のターンに取り込まれなければ答えの直後に次のターンになり、利用者はもう先へ進んでいる
    /// （2026-12-30 の実機: 次の依頼を処理している最中に、前の答えの候補が出た）。
    pub(super) fn note_user_turn(&self, agent_id: &AgentId, session_label: &str) {
        let mut turns = self.user_turns.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        *turns.entry((agent_id.clone(), session_label.to_owned())).or_default() += 1;
    }

    fn user_turn_mark(&self, agent_id: &AgentId, session_label: &str) -> u64 {
        let turns = self.user_turns.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        turns.get(&(agent_id.clone(), session_label.to_owned())).copied().unwrap_or(0)
    }

    fn record_next_steps(
        &self,
        template: &ModelTemplate,
        answered: &Answered,
        outcome: NextStepsOutcome,
        usage: &Usage,
        ts_ms: u64,
    ) {
        let (Some(store), Some(session_id)) = (&self.sessions, answered.session_id.as_deref()) else {
            return;
        };
        let record = NextStepsRecord {
            ts_ms,
            agent_id: answered.agent_id.as_str().to_owned(),
            model: template.model.clone(),
            template_id: template.id.as_str().to_owned(),
            prompt: usage.prompt,
            cached: usage.cache_read,
            cache_write: usage.cache_write,
            cache_write_1h: usage.cache_write_1h,
            completion: usage.completion,
            reasoning: usage.reasoning,
            outcome,
        };
        if let Err(err) = store.append_next_steps(session_id, &record) {
            note!("WARN next steps: 使用量を保存できなかったため、統計画面に出ません（この行だけが記録です）: {err}");
        }
    }

    fn set_next_steps_status(&self, status: NextStepsStatus) {
        *self.next_steps_status.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(status);
    }
}

impl Orchestrator {
    /// 次の候補を作るテンプレート（Spec 90 S90-9）。`None` = 使わない。
    /// 消えた・ツールを使わなくなったテンプレートを指しているときも `None`。
    pub async fn next_steps_template(&self) -> Option<ModelTemplateId> {
        self.shared.world.read().await.next_steps_template().map(|t| t.id.clone())
    }

    /// 次の候補を作るテンプレートを差し替え、`world.json` へ書き戻す。次の答えから効く。
    ///
    /// # Errors
    /// 登録の無いテンプレートは [`CoreError::ModelTemplateNotFound`]、ツールを使わないテンプレートは
    /// [`CoreError::InvalidNextStepsTemplate`]（拒否したときは何も変わらない）。
    pub async fn set_next_steps_template(&self, id: Option<&ModelTemplateId>) -> CoreResult<()> {
        self.shared.world.write().await.set_next_steps_template(id)?;
        self.persist().await
    }

    /// 直近の 1 回の結末（Spec 90 D8）。起動してから 1 度も呼んでいなければ `None`。
    #[must_use]
    pub fn next_steps_status(&self) -> Option<NextStepsStatus> {
        self.shared.next_steps_status.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }
}
