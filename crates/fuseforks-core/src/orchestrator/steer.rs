//! 作業中の発話の差し込み口（Spec 84・`steering_contract`）。
//!
//! 処理中のターンへ、利用者が同じ会話で同じ個体へ送った発話を渡すための置き場。**ターンのハンドル
//! （`TurnHandle`）が持ち、受信箱（mpsc）とは別**に在る — mpsc は中身を覗けないので、受信箱から
//! 抜き出して選ぶ形にすると、合わない封筒まで取り出して順番と容量の意味が変わる。
//!
//! 触るのは 3 者で、どれも `await` を跨がない短い区間:
//!
//! - **送る側**（`send_user_message_with_skill`）— [`SteerSlot::offer`]。条件に合えば入れる
//! - **ターン**（`run_turn_inner` の周の頭）— [`SteerSlot::take`]。届いた順に取り出して要求へ足す
//! - **個体のループ**（`agent_loop`）— [`SteerSlot::close`]。ターンが終わったら閉じ、残りを受け取る

use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::model::AgentMessage;

/// 差し込み口。口を持つのは利用者が直接頼んだターンだけ（凍結 1 — 作る側が決める）。
#[derive(Debug)]
pub(super) struct SteerSlot {
    /// このターンの会話（`SessionRef::label`）。
    session: String,
    state: Mutex<SteerState>,
}

#[derive(Debug, Default)]
struct SteerState {
    /// 閉じた口には入らない。ターンの終わり（[`SteerSlot::close`]）と、口に入らなかった利用者の発話が
    /// 受信箱へ行ったとき（[`SteerSlot::offer`] の中。凍結 3）に立つ。
    closed: bool,
    /// まだ取り込んでいない発話（届いた順）。
    pending: Vec<AgentMessage>,
    /// 取り込んだ発話の封筒つきの文字列（届いた順）。失敗したターンの 1 往復に足すために控える。
    taken: Vec<String>,
}

impl SteerSlot {
    pub(super) fn new(session: &str) -> Self {
        Self {
            session: session.to_owned(),
            state: Mutex::new(SteerState::default()),
        }
    }

    /// 利用者の発話を口へ入れる。入れたら `true`（呼び手は受信箱へ送らない）。
    ///
    /// `session` はその発話を**記録した会話**（凍結 2 (b)）。条件は 会話が同じ・添付が無い・口が開いている。
    ///
    /// **会話か添付で落ちた発話は、口を閉じる**（凍結 3）。その発話は受信箱へ行くので、閉じないと
    /// 後から送った本文だけの発話が今のターンに入り、利用者の発話の順が入れ替わる。
    pub(super) fn offer(&self, message: &AgentMessage, session: &str) -> bool {
        let mut state = self.lock();
        if state.closed {
            return false;
        }
        if session != self.session || !message.attachments.is_empty() {
            state.closed = true;
            return false;
        }
        state.pending.push(message.clone());
        true
    }

    /// まだ取り込んでいない発話を全部取り出す（周の頭）。閉じていても、既に入った発話は返す。
    pub(super) fn take(&self) -> Vec<AgentMessage> {
        std::mem::take(&mut self.lock().pending)
    }

    /// 取り込んだ発話の封筒つきの文字列を控える。
    pub(super) fn note_taken(&self, attributed: &str) {
        self.lock().taken.push(attributed.to_owned());
    }

    /// 取り込んだ発話の封筒つきの文字列（届いた順）。
    pub(super) fn taken(&self) -> Vec<String> {
        self.lock().taken.clone()
    }

    /// 口を**封じる**（Spec 91・`hard_stop` 9 —「止めて送る」）。以後の発話は入らない。
    ///
    /// **まだ取り込まれていない発話は抜かない。** [`Self::close`] は中身を抜いて返すので、ここで呼ぶと、
    /// 先にふつうに送って待っていた発話が消える。封じた後の発話は、ターンの終わりに `agent_loop` が
    /// [`Self::close`] で回収し、残りとして先に走る（届いた順を保つ）。冪等。
    pub(super) fn seal(&self) {
        self.lock().closed = true;
    }

    /// 口を閉じ、取り込まれなかった発話を返す（ターンの終わり）。冪等。
    pub(super) fn close(&self) -> Vec<AgentMessage> {
        let mut state = self.lock();
        state.closed = true;
        std::mem::take(&mut state.pending)
    }

    fn lock(&self) -> MutexGuard<'_, SteerState> {
        // 毒されても使う — 中身は発話の列で、壊れて困る不変条件を持たない。
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// 差し込んだ発話を、そのターンの最初の発話の文字列の末尾へ足す（凍結 8）。空行をはさむ。
///
/// 完走・打ち切り・予算切れ・承認待ちの出口が積む `sent_user_turn` と、失敗したターンの 1 往復の
/// 両方がこの 1 実装を通る — 2 箇所で組むと、失敗したターンだけ区切りが違う履歴になる。
pub(super) fn append_note(sent: &mut String, attributed: &str) {
    sent.push_str("\n\n");
    sent.push_str(attributed);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attachment::Attachment;
    use crate::model::{AgentId, Endpoint};

    fn message(text: &str) -> AgentMessage {
        AgentMessage::new(Endpoint::User, Endpoint::Agent { id: AgentId::from("agent_01") }, text, 0)
    }

    fn texts(messages: &[AgentMessage]) -> Vec<&str> {
        messages.iter().map(|m| m.content.as_str()).collect()
    }

    #[test]
    fn notes_come_out_in_the_order_they_arrived() {
        let slot = SteerSlot::new("s1");
        assert!(slot.offer(&message("one"), "s1"));
        assert!(slot.offer(&message("two"), "s1"));
        assert_eq!(texts(&slot.take()), ["one", "two"]);
        assert!(slot.take().is_empty(), "取り出した発話は 2 度返さない");
        assert!(slot.offer(&message("three"), "s1"), "取り出した後も口は開いている");
        assert_eq!(texts(&slot.take()), ["three"]);
    }

    #[test]
    fn a_closed_slot_takes_nothing_and_returns_the_leftovers_once() {
        let slot = SteerSlot::new("s1");
        assert!(slot.offer(&message("late"), "s1"));
        assert_eq!(texts(&slot.close()), ["late"]);
        assert!(!slot.offer(&message("after"), "s1"), "閉じた後の発話は受信箱へ");
        assert!(slot.close().is_empty(), "閉じるのは冪等");
        assert!(slot.take().is_empty());
    }

    #[test]
    fn sealing_keeps_what_is_waiting_and_takes_nothing_more() {
        let slot = SteerSlot::new("s1");
        assert!(slot.offer(&message("waiting"), "s1"));
        slot.seal();
        assert!(!slot.offer(&message("after"), "s1"), "封じた後の発話は受信箱へ");
        slot.seal();
        assert_eq!(texts(&slot.close()), ["waiting"], "待っていた発話は残り、ターンの終わりに回収される");
    }

    #[test]
    fn a_note_from_another_conversation_closes_the_slot() {
        let slot = SteerSlot::new("s1");
        assert!(slot.offer(&message("first"), "s1"));
        assert!(!slot.offer(&message("elsewhere"), "s2"));
        // 別の会話の発話は受信箱へ行った。後の発話がそれを追い越さないよう、以後は入れない。
        assert!(!slot.offer(&message("later"), "s1"));
        // 既に入っていた発話は、閉じた後も取り込める（届いたのは先）。
        assert_eq!(texts(&slot.take()), ["first"]);
    }

    #[test]
    fn a_note_with_an_attachment_closes_the_slot() {
        let slot = SteerSlot::new("s1");
        let mut with_file = message("see this");
        with_file.attachments = vec![Attachment {
            id: "a1".into(),
            format: crate::attachment::AttachmentFormat::default(),
            width: None,
            height: None,
            file_name: "a.webp".into(),
        }];
        assert!(!slot.offer(&with_file, "s1"), "添付つきは差し込まない");
        assert!(!slot.offer(&message("and this"), "s1"), "後の本文だけの発話も受信箱へ（順を保つ）");
        assert!(slot.close().is_empty());
    }

    #[test]
    fn taken_notes_are_kept_for_the_failed_turn() {
        let slot = SteerSlot::new("s1");
        assert!(slot.taken().is_empty());
        slot.note_taken("【送り手: ユーザー】\none");
        slot.note_taken("【送り手: ユーザー】\ntwo");
        assert_eq!(slot.taken().len(), 2);
        let mut sent = String::from("first");
        for note in slot.taken() {
            append_note(&mut sent, &note);
        }
        assert_eq!(sent, "first\n\n【送り手: ユーザー】\none\n\n【送り手: ユーザー】\ntwo");
    }
}
