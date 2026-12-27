//! スキルを複数ファイルで下書きする輪（Spec 89）— 既存ファイルを集め、生成役を最大 20 回呼ぶ。
//!
//! 道具・検査・定型文は [`crate::assist_files`]。**ここもディスクへは書かない** — 集合を返すだけで、
//! 保存は人が選んだファイルを既存の `write_skill_file` で行う（`assist_contract` S89-7）。
//!
//! 受け取ったファイルは、終わり方に関わらず返す（S89-8）。上限・中止・失敗で全部を捨てると、
//! 払ったのに何も残らない。

use tokio_util::sync::CancellationToken;

use crate::assist::{AssistKind, AssistOutcome, AssistReply, AssistRequest, compose_skill_files_system};
use crate::assist_files::{
    DraftEnd, ExistingFile, FINISH_DRAFT, MAX_FINISHES, MAX_ROUNDS, MAX_SHOWN_CHARS, SetCheck, WRITE_FILE,
    accept, check_returned, check_set, existing_block, force_files_utterance, missing_args, nothing_written, received,
    rejected, tool_specs, unknown_tool,
};
use crate::error::{CoreError, CoreResult, ErrorPayload};
use crate::event::CoreEvent;
use crate::llm::{ChatMessage, ChatRequest, LlmError, ToolCall, ToolChoice};
use crate::skill_files::SkillFileContent;
use crate::skills::SKILL_FILE;

use super::Orchestrator;
use super::assist::{CallNote, Prepared};

/// 1 回の依頼の間だけ中止の合図を登録する。降りるときに**自分の合図だけ**を外す。
struct CancelSlot<'a> {
    orchestrator: &'a Orchestrator,
    skill: String,
    token: CancellationToken,
}

impl<'a> CancelSlot<'a> {
    /// 同じスキルの下書きがもう走っていれば `None`（2 つ同時に走らせない）。
    fn open(orchestrator: &'a Orchestrator, skill: &str) -> Option<Self> {
        let mut slots = orchestrator.cancels();
        if slots.contains_key(skill) {
            return None;
        }
        let token = CancellationToken::new();
        slots.insert(skill.to_owned(), token.clone());
        Some(Self { orchestrator, skill: skill.to_owned(), token })
    }
}

impl Drop for CancelSlot<'_> {
    fn drop(&mut self) {
        self.orchestrator.cancels().remove(&self.skill);
    }
}

/// 道具なしで終えた・`finish_draft` を呼んだ、のどちらで書き終えたか。
enum Finish<'a> {
    /// `finish_draft`。結果をこの呼び出しに返す。
    Call(&'a ToolCall),
    /// 書いた後に本文だけが返った（呼び忘れを失敗にしない）。
    Implied,
}

impl Orchestrator {
    fn cancels(&self) -> std::sync::MutexGuard<'_, std::collections::HashMap<String, CancellationToken>> {
        self.shared.assist_cancels.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// 走っている複数ファイルの下書きを中止する。**周の境目で効く** — 飛行中の呼び出しは払いの記録が
    /// 要るので待つ（Spec 52 と同じ規律）。走っていなければ何もしない。返りは合図を送ったか。
    pub fn cancel_assist_draft(&self, skill: &str) -> bool {
        match self.cancels().get(skill) {
            Some(token) => {
                token.cancel();
                true
            }
            None => false,
        }
    }

    /// 複数ファイルのスキルの下書き 1 回ぶん。
    pub(super) async fn assist_skill_files(&self, req: AssistRequest) -> CoreResult<AssistReply> {
        let invalid = |reason: String| CoreError::InvalidAssistRequest { reason };
        if req.target.kind != AssistKind::Skill {
            return Err(invalid("複数ファイルの下書きはスキルだけです".to_owned()));
        }
        let Prepared { language, session, utterance, template, backend, force, forced } =
            self.prepare_assist(&req, &[WRITE_FILE, FINISH_DRAFT], force_files_utterance).await?;
        let mut files = req.files.unwrap_or_default();
        check_returned(&files, language).map_err(invalid)?;
        // 村に無いスキルはここで断る（`InvalidAssistRequest`）。
        let context = self.assist_context(&req.target, language).await?;
        let name = req.target.id.to_string();
        let slot = CancelSlot::open(self, &name)
            .ok_or_else(|| invalid(format!("`{name}` の下書きはもう作っている途中です")))?;
        let existing = self.existing_skill_files(&name, &req.current).await?;

        let stable = compose_skill_files_system(language, &context);
        let stable_len = stable.chars().count();
        let mut messages = vec![ChatMessage::system(stable)];
        messages.extend(existing_block(&existing, language).map(ChatMessage::system));
        messages.extend(req.history.iter().cloned());
        let user = ChatMessage::user(utterance);
        messages.push(user.clone());
        let mut appended = vec![user];

        let current_chars = existing.iter().filter_map(|f| f.text.as_ref()).map(|t| t.chars().count()).sum();
        let mut text: Option<String> = None;
        let mut notes: Option<String> = None;
        let mut wrote = 0usize;
        let mut finishes = 0u32;
        let reply = |appended, text, files, notes, end, check: SetCheck, error| AssistReply::SkillDraft {
            appended,
            text,
            files,
            notes,
            end,
            problems: check.problems,
            warnings: check.warnings,
            error,
        };

        for round in 1..=MAX_ROUNDS {
            if slot.token.is_cancelled() {
                return Ok(reply(appended, text, files, notes, DraftEnd::Cancelled, SetCheck::default(), None));
            }
            self.shared.emit(CoreEvent::AssistProgress { skill: name.clone(), round, path: None });
            let started_ms = crate::command::now_ms();
            let tool_choice =
                if force && round == 1 { ToolChoice::Specific(WRITE_FILE.to_owned()) } else { ToolChoice::Auto };
            let mut note = CallNote {
                kind: AssistKind::Skill,
                template: &template,
                attempt: round,
                forced: if round == 1 { forced } else { "no" },
                outcome: AssistOutcome::Failed,
                usage: None,
                current_chars,
                draft_chars: 0,
                files: Some(0),
                started_ms,
                session: &session,
            };
            let request = ChatRequest {
                model: template.model.clone(),
                messages: messages.clone(),
                tools: tool_specs(language),
                tool_choice,
                temperature: template.temperature,
                max_tokens: template.max_output_tokens,
                effort: template.effort,
                cacheable_prefix_len: stable_len,
            };
            let response = match backend.chat(request).await {
                Ok(response) => response,
                Err(err) => {
                    note.usage = err.usage().copied();
                    self.note_assist(&note);
                    let err = CoreError::Llm(err);
                    if wrote == 0 {
                        return Err(err);
                    }
                    let error = Some(ErrorPayload::from(&err));
                    return Ok(reply(appended, text, files, notes, DraftEnd::Failed, SetCheck::default(), error));
                }
            };
            note.usage = Some(response.usage);

            let said = response.text.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
            let calls = response.tool_calls;
            if said.is_some() || !calls.is_empty() {
                let assistant =
                    ChatMessage::assistant_tool_calls(response.text.clone().unwrap_or_default(), calls.clone());
                messages.push(assistant.clone());
                appended.push(assistant);
            }
            if said.is_some() {
                text.clone_from(&said);
            }

            // 同じ応答の write_file を先に受け取り、finish_draft の検査は最後に 1 回（S89-2）。
            let mut results: Vec<String> = Vec::with_capacity(calls.len());
            let before = wrote;
            // 断った write_file。同じ応答で終えようとしたら、検査の理由に入れる（黙って落とさない）。
            let mut refused: Vec<String> = Vec::new();
            for call in &calls {
                results.push(match call.name.as_str() {
                    WRITE_FILE => {
                        let args = (
                            call.args.get("path").and_then(|v| v.as_str()),
                            call.args.get("content").and_then(|v| v.as_str()),
                        );
                        if let (Some(path), Some(content)) = args {
                            match accept(&mut files, &existing, path, content, language) {
                                Ok(()) => {
                                    wrote += 1;
                                    let chars = content.chars().count();
                                    note.draft_chars += chars;
                                    self.shared.emit(CoreEvent::AssistProgress {
                                        skill: name.clone(),
                                        round,
                                        path: Some(path.to_owned()),
                                    });
                                    received(path, chars, language)
                                }
                                Err(refusal) => {
                                    refused.push(refusal.clone());
                                    refusal
                                }
                            }
                        } else {
                            refused.push(missing_args(language).to_owned());
                            missing_args(language).to_owned()
                        }
                    }
                    FINISH_DRAFT => String::new(),
                    _ => unknown_tool(language).to_owned(),
                });
            }
            note.files = Some(wrote - before);

            let finish = match calls.iter().find(|c| c.name == FINISH_DRAFT) {
                Some(call) => Some(Finish::Call(call)),
                None if calls.is_empty() && wrote > 0 => Some(Finish::Implied),
                None => None,
            };
            let Some(finish) = finish else {
                if calls.is_empty() {
                    // 1 つも書いていない本文 = 相談。
                    let Some(question) = said else {
                        note.outcome = AssistOutcome::Empty;
                        self.note_assist(&note);
                        return Err(CoreError::Llm(LlmError::EmptyResponse));
                    };
                    note.outcome = AssistOutcome::Question;
                    self.note_assist(&note);
                    return Ok(AssistReply::Question { appended, text: question });
                }
                note.outcome = AssistOutcome::Draft;
                self.note_assist(&note);
                answer(&calls, results, &mut messages, &mut appended);
                continue;
            };

            finishes += 1;
            if let Finish::Call(call) = finish {
                let said = call.args.get("notes").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
                notes = said.map(str::to_owned);
            }
            let mut check = if files.is_empty() && refused.is_empty() {
                SetCheck { problems: vec![nothing_written(language)], warnings: Vec::new() }
            } else {
                check_set(&name, &files, &existing, language)
            };
            check.problems.splice(0..0, refused);
            let passed = check.problems.is_empty();
            let last = finishes >= MAX_FINISHES;
            let verdict = if passed {
                crate::assist::draft_shown(language).to_owned()
            } else {
                rejected(&check.problems, language)
            };
            for (call, result) in calls.iter().zip(&mut results) {
                if call.name == FINISH_DRAFT {
                    result.clone_from(&verdict);
                }
            }
            answer(&calls, results, &mut messages, &mut appended);
            note.outcome = match (passed, last) {
                (true, _) => AssistOutcome::Draft,
                (false, false) => AssistOutcome::Invalid,
                (false, true) => AssistOutcome::DraftInvalid,
            };
            self.note_assist(&note);
            if passed || last {
                return Ok(reply(appended, text, files, notes, DraftEnd::Checked, check, None));
            }
            if matches!(finish, Finish::Implied) {
                // 道具の呼び出しが無いので、理由は利用者側の発話として返すしかない。
                let correction = ChatMessage::user(verdict);
                messages.push(correction.clone());
                appended.push(correction);
            }
        }
        Ok(reply(appended, text, files, notes, DraftEnd::Rounds, SetCheck::default(), None))
    }

    /// スキルに今あるファイルを集める（`SKILL.md` → パスの順）。見せる本文は合計 [`MAX_SHOWN_CHARS`] まで。
    ///
    /// `SKILL.md` は必ず見せ、画面の編集中の本文（`current`）があればそちらを使う。指紋はディスクのもの。
    async fn existing_skill_files(&self, name: &str, current: &str) -> CoreResult<Vec<ExistingFile>> {
        let listed = self.shared.store.list_skill_files(name).await?;
        let mut room = MAX_SHOWN_CHARS;
        let mut out = Vec::with_capacity(listed.files.len());
        for file in listed.files {
            let is_skill = file.path == SKILL_FILE;
            // 1 字は最大 4 バイト。残りに入りようのない大きさは読まない。
            let may_fit = is_skill || file.bytes <= (room as u64).saturating_mul(4);
            let content = if may_fit {
                // 一覧と読む間に消えた・リンクに変わったファイルは、見せていない扱いにする。
                self.shared.store.read_skill_file(name, &file.path).await.ok()
            } else {
                None
            };
            let (text, stamp) = match content {
                Some(SkillFileContent::Text { text, stamp }) => {
                    let text = if is_skill && !current.trim().is_empty() { current.to_owned() } else { text };
                    let chars = text.chars().count();
                    if is_skill || chars <= room {
                        room = room.saturating_sub(chars);
                        (Some(text), Some(stamp))
                    } else {
                        (None, None)
                    }
                }
                _ => (None, None),
            };
            out.push(ExistingFile { path: file.path, bytes: file.bytes, text, stamp });
        }
        Ok(out)
    }
}

/// 呼び出しの全部に、結果を対で付ける（対が欠けるとプロバイダが次の要求を拒む）。
fn answer(calls: &[ToolCall], results: Vec<String>, messages: &mut Vec<ChatMessage>, appended: &mut Vec<ChatMessage>) {
    for (call, result) in calls.iter().zip(results) {
        let result = ChatMessage::tool_result(call.id.clone(), call.name.clone(), result);
        messages.push(result.clone());
        appended.push(result);
    }
}
