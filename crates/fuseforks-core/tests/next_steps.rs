//! 次の候補（Spec 90 / `next_steps_contract`）の結合テスト。
//!
//! 見るのは 3 つ — **いつ呼ぶか**（S90-1）・**何を送って何を残すか**（S90-3 / 8 / 10）・
//! **遅れて届いたときに出さないか**（S90-6）。

mod next_steps_support;

use std::sync::atomic::Ordering;

use fuseforks_core::CoreError;
use fuseforks_core::event::CoreEvent;
use fuseforks_core::llm::{LlmError, ToolChoice};
use fuseforks_core::model::{AgentId, AgentStatus, Endpoint, ModelTemplate, ModelTemplateId};
use fuseforks_core::next_steps::{NextStepsOutcome, OFFER_NEXT_STEPS, guide};
use fuseforks_core::plan::PlanTaskInput;
use fuseforks_core::schedule::{Recurrence, ScheduleOptions};
use fuseforks_core::stats::StatsScope;
use fuseforks_core::world::Language;
use next_steps_support::{Setup, offer, until, village};
use serde_json::json;

#[tokio::test]
async fn the_answer_to_the_user_gets_items_and_only_the_material_is_sent() {
    let mut v = village("root", Setup::default()).await;
    v.say("ひとつめの頼み").await;
    assert_eq!(v.settled().await.outcome, NextStepsOutcome::Offered);

    let events = v.offered().await;
    let messages = v.orchestrator.message_log(Some(50)).await;
    let answer = messages.iter().rev().find(|m| m.to == Endpoint::User && m.content == "答えです").unwrap();
    assert_eq!(
        events,
        [CoreEvent::NextStepsOffered {
            session_id: v.orchestrator.current_session(),
            message_id: answer.id.clone(),
            agent_id: AgentId::from("a"),
            items: vec!["例を見せて".into(), "表にして".into()],
        }]
    );

    let requests = v.generator.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 1);
    assert_eq!(v.generator.retried.load(Ordering::SeqCst), 0, "再試行つきの口を通らない");
    let sent: Vec<&str> = requests[0].messages.iter().map(|m| m.content.as_str()).collect();
    assert_eq!(
        sent,
        [guide(Language::Ja), "<request>\nひとつめの頼み\n</request>\n\n<answer>\n答えです\n</answer>"],
        "指針と材料だけ"
    );
    assert_eq!(requests[0].tools.len(), 1);
    assert_eq!(requests[0].tool_choice, ToolChoice::Specific(OFFER_NEXT_STEPS.into()));
    assert!(!v.created.lock().unwrap()[0].google_search, "固有スキルを外した複製で呼ぶ");
}

#[tokio::test]
async fn usage_goes_to_its_own_row_and_nothing_else_moves() {
    let v = village("usage", Setup::default()).await;
    let session = v.orchestrator.current_session();
    v.say("頼み").await;
    v.settled().await;

    let report = v.orchestrator.session_stats(StatsScope::Session { session_id: session.clone() }).await.unwrap();
    assert_eq!(report.next_steps.rows.len(), 1);
    let row = &report.next_steps.rows[0];
    assert_eq!((row.model.as_str(), row.template_id.as_str()), ("gen-model", "gen"));
    assert_eq!((row.slice.turns, row.slice.prompt, row.slice.completion), (1, 700, 5));
    assert_eq!(report.totals.prompt, 10, "ターンの合計には入れない");
    assert!(report.assist.rows.is_empty());
    let cost = report.cost.expect("候補の単価だけでも金額が出る");
    assert!((cost.total_usd - 710.0 / 1_000_000.0).abs() < 1e-12, "{cost:?}");

    let agent = v.orchestrator.snapshot(&AgentId::from("a")).await.unwrap();
    assert_eq!(agent.prompt_tokens, 10, "個体の累計に入れない");
    assert_eq!(agent.last_prompt_tokens, Some(10), "使用率の輪も動かさない");

    // 候補の文は会話のどこにも残らない（書き出しは会話の全レコード）。
    let path = v.dir.0.join("out.jsonl");
    v.orchestrator.export_session(&session, &path).await.unwrap();
    let exported = std::fs::read_to_string(path).unwrap();
    assert!(exported.contains("答えです"));
    assert!(!exported.contains("例を見せて") && !exported.contains("gen-model"), "{exported}");
}

#[tokio::test]
async fn nothing_is_called_without_the_setting_or_without_a_screen() {
    for (tag, setup) in [
        ("unset", Setup { chosen: false, ..Setup::default() }),
        ("cli", Setup { screen: false, ..Setup::default() }),
    ] {
        let mut v = village(tag, setup).await;
        v.say("頼み").await;
        v.drain().await;
        assert_eq!(v.calls(), 0, "{tag}");
        assert_eq!(v.orchestrator.next_steps_status(), None, "{tag}");
    }
}

#[tokio::test]
async fn a_worker_gets_none_and_the_one_the_user_asked_gets_one() {
    let mut v = village("ask", Setup::default()).await;
    v.say("キイテ").await;
    v.settled().await;
    let events = v.offered().await;
    assert_eq!(v.calls(), 1, "ワーカーの答えでは呼ばない");
    assert!(matches!(&events[..], [CoreEvent::NextStepsOffered { agent_id, .. }] if agent_id.as_str() == "a"), "{events:?}");
}

#[tokio::test]
async fn the_servant_that_took_the_transfer_gets_items_for_what_it_was_told() {
    let mut v = village("handoff", Setup::default()).await;
    v.say("ワタシテ").await;
    v.settled().await;
    let events = v.offered().await;
    assert!(matches!(&events[..], [CoreEvent::NextStepsOffered { agent_id, .. }] if agent_id.as_str() == "b"), "{events:?}");
    let requests = v.generator.requests.lock().unwrap();
    let material = &requests[0].messages[1].content;
    assert!(material.contains("<request>\nタノム\n"), "見せるのは転送先に渡った文: {material}");
    assert!(!material.contains("ワタシテ"), "転送を頼んだ文は「済んだ」と読まれうるので見せない: {material}");
}

#[tokio::test]
async fn the_bundle_after_an_approved_plan_gets_items() {
    let mut v = village("bundle", Setup { review: true, ..Setup::default() }).await;
    v.say("ミンナデ").await;
    let plan_id = loop {
        let waves = v.orchestrator.list_plan_waves().await;
        if let Some(wave) = waves.first() {
            break wave.plan_id;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    };
    v.drain().await;
    let before = v.calls();
    let tasks = ["b", "c"].map(|to| PlanTaskInput { to: AgentId::from(to), message: "タノム".into() });
    v.orchestrator.dispatch_plan_wave(plan_id, tasks.to_vec(), None).await.unwrap();
    v.called(before + 1).await;
    v.drain().await;
    assert_eq!(v.calls(), before + 1, "波の 2 体では呼ばず、束ねの答えで 1 回");
    let requests = v.generator.requests.lock().unwrap();
    assert!(requests.last().unwrap().messages[1].content.contains("<request>\nミンナデ\n"));
}

#[tokio::test]
async fn an_outside_request_gets_none() {
    let mut v = village("external", Setup::default()).await;
    v.orchestrator.set_reception(Some(&AgentId::from("b"))).await.unwrap();
    v.orchestrator.ask_external("Claude Code", "外からの依頼").await.unwrap();
    v.drain().await;
    assert_eq!(v.calls(), 0);
}

/// 予定の答えは利用者へ返り、渡り方も `root`。**根の出どころだけが落とす**（外部の依頼は返し先でも落ちる）。
#[tokio::test]
async fn a_scheduled_request_gets_none() {
    let mut v = village("schedule", Setup::default()).await;
    v.orchestrator
        .create_schedule(
            AgentId::from("a"),
            "定時の頼み".into(),
            Recurrence::Interval { every_minutes: 1 },
            ScheduleOptions::default(),
        )
        .await
        .unwrap();
    v.orchestrator.run_schedule_tick(chrono::Local::now() + chrono::Duration::minutes(2)).await;
    v.drain().await;
    let messages = v.orchestrator.message_log(Some(50)).await;
    assert!(messages.iter().any(|m| m.to == Endpoint::User && m.content == "答えです"), "予定は走っている");
    assert_eq!(v.calls(), 0);
}

#[tokio::test]
async fn a_body_written_by_the_core_gets_none() {
    let mut v = village("empty", Setup::default()).await;
    v.say("カラッポ").await;
    v.drain().await;
    assert_eq!(v.calls(), 0);
}

#[tokio::test]
async fn items_that_come_after_the_next_request_are_not_shown_but_are_counted() {
    let mut v = village("stale", Setup { held: true, ..Setup::default() }).await;
    v.say("ひとつめ").await;
    v.called(1).await;
    v.say("ふたつめ").await;
    v.called(2).await;
    // 2 つとも返させる。古い方は落ち、新しい方だけが出る。
    v.generator.gate.add_permits(2);
    let events = v.offered().await;
    assert_eq!(events.len(), 1, "{events:?}");
    let messages = v.orchestrator.message_log(Some(50)).await;
    let last = messages.iter().rev().find(|m| m.to == Endpoint::User && m.content == "答えです").unwrap();
    assert!(matches!(&events[0], CoreEvent::NextStepsOffered { message_id, .. } if *message_id == last.id));

    let session_id = v.orchestrator.current_session();
    let report = v.orchestrator.session_stats(StatsScope::Session { session_id }).await.unwrap();
    assert_eq!(report.next_steps.total.turns, 2, "出さなかった分も払っている");
}

/// 答えを書いている最中に送った依頼は、記録の順では答えより**前**に並ぶ。取り込まれずに次のターンに
/// なったら、利用者はもう次へ進んでいるので、前の答えの候補は出さない（2026-12-30 の実機）。
#[tokio::test]
async fn items_are_not_shown_when_a_request_sent_before_the_answer_runs_next() {
    let mut v = village("leftover", Setup { held: true, ..Setup::default() }).await;
    v.say("マッテ ひとつめ").await;
    until(|| (v.hold.waiting.load(Ordering::SeqCst) >= 1).then_some(())).await;
    v.say("ふたつめ").await;
    v.hold.gate.add_permits(1);
    v.called(2).await;
    v.generator.gate.add_permits(2);
    let events = v.offered().await;

    let messages = v.orchestrator.message_log(Some(50)).await;
    let at = |text: &str| messages.iter().position(|m| m.content == text).unwrap();
    let first_answer = messages.iter().position(|m| m.to == Endpoint::User && m.content == "答えです").unwrap();
    assert!(at("ふたつめ") < first_answer, "この場面では、次の依頼が記録の順で答えより前にある");

    let last = messages.iter().rev().find(|m| m.to == Endpoint::User && m.content == "答えです").unwrap();
    assert_ne!(messages[first_answer].id, last.id, "答えは 2 つ");
    assert!(
        matches!(&events[..], [CoreEvent::NextStepsOffered { message_id, .. }] if *message_id == last.id),
        "出るのは新しい答えの候補だけ: {events:?}"
    );
}

/// 捨てるのは**利用者の**次の依頼が走り出したときだけ。予定の発火が同じ個体で走っても、利用者は先へ進んでいない。
#[tokio::test]
async fn a_scheduled_turn_on_the_same_servant_does_not_drop_the_items() {
    let mut v = village("keep", Setup { held: true, ..Setup::default() }).await;
    v.say("ひとつめ").await;
    v.called(1).await;
    v.orchestrator
        .create_schedule(
            AgentId::from("a"),
            "定時の頼み".into(),
            Recurrence::Interval { every_minutes: 1 },
            ScheduleOptions::default(),
        )
        .await
        .unwrap();
    v.orchestrator.run_schedule_tick(chrono::Local::now() + chrono::Duration::minutes(2)).await;
    let answers = || async {
        let messages = v.orchestrator.message_log(Some(50)).await;
        messages.into_iter().filter(|m| m.to == Endpoint::User && m.content == "答えです").collect::<Vec<_>>()
    };
    let mut seen = answers().await;
    for _ in 0..500 {
        if seen.len() >= 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        seen = answers().await;
    }
    assert_eq!(seen.len(), 2, "予定のターンも答え終わっている");
    v.generator.gate.add_permits(1);
    assert_eq!(v.settled().await.outcome, NextStepsOutcome::Offered);
    let events = v.offered().await;
    assert!(
        matches!(&events[..], [CoreEvent::NextStepsOffered { message_id, .. }] if *message_id == seen[0].id),
        "{events:?}"
    );
}

#[tokio::test]
async fn a_finished_answer_shows_nothing() {
    let reply = offer(json!({ "state": "finished", "language": "ja", "first": "続けて" }));
    let mut v = village("finished", Setup { reply, ..Setup::default() }).await;
    v.say("ありがとう").await;
    assert_eq!(v.settled().await.outcome, NextStepsOutcome::None);
    assert!(v.offered().await.is_empty());
}

#[tokio::test]
async fn a_failure_is_quiet_and_does_not_touch_the_servant() {
    let reply = Box::new(|| Err(LlmError::Config("鍵がありません".into())));
    let mut v = village("failed", Setup { reply, ..Setup::default() }).await;
    v.say("頼み").await;
    let status = v.settled().await;
    assert_eq!(status.outcome, NextStepsOutcome::Failed);
    assert!(status.error.unwrap().message.contains("鍵がありません"));
    let events = v.drain().await;
    assert!(
        !events.iter().any(|e| matches!(e, CoreEvent::NextStepsOffered { .. } | CoreEvent::AgentFailed { .. })),
        "{events:?}"
    );
    assert_eq!(v.orchestrator.snapshot(&AgentId::from("a")).await.unwrap().status, AgentStatus::Running);
    let session_id = v.orchestrator.current_session();
    let report = v.orchestrator.session_stats(StatsScope::Session { session_id }).await.unwrap();
    assert_eq!(report.next_steps.total.turns, 0, "払ったか分からない失敗を数えない");
}

#[tokio::test]
async fn a_slow_model_does_not_keep_the_conversation_busy() {
    let mut v = village("delete", Setup { held: true, ..Setup::default() }).await;
    let session = v.orchestrator.current_session();
    v.say("頼み").await;
    v.called(1).await;
    v.drain().await;
    assert!(v.orchestrator.busy_sessions().is_empty(), "候補を待つ間は「処理中」にしない");
    v.orchestrator.delete_session(&session).await.unwrap();
    v.generator.gate.add_permits(1);
    assert_eq!(v.settled().await.outcome, NextStepsOutcome::Stale, "消えた会話には出さない");
    assert!(v.offered().await.is_empty());
    let report = v.orchestrator.session_stats(StatsScope::All { period: None }).await.unwrap();
    assert_eq!(report.next_steps.total.turns, 0, "消した会話の行を作らない");
}

#[tokio::test]
async fn the_setting_refuses_what_cannot_offer_and_survives_a_missing_template() {
    let v = village("setting", Setup::default()).await;
    let current = || async { v.orchestrator.next_steps_template().await.map(|id| id.to_string()) };

    let mut silent = ModelTemplate::new("silent", "道具なし", "m");
    silent.use_tools = false;
    v.orchestrator.upsert_template(silent).await.unwrap();
    let refused = v.orchestrator.set_next_steps_template(Some(&"silent".into())).await;
    assert!(matches!(refused, Err(CoreError::InvalidNextStepsTemplate { .. })), "{refused:?}");
    let missing = v.orchestrator.set_next_steps_template(Some(&"nobody".into())).await;
    assert!(matches!(missing, Err(CoreError::ModelTemplateNotFound(_))), "{missing:?}");
    assert_eq!(current().await.as_deref(), Some("gen"), "拒否したら変わらない");
    let file = || std::fs::read_to_string(v.dir.0.join("world.json")).unwrap();
    assert!(file().contains(r#""nextStepsTemplate": "gen""#), "{}", file());

    let mut off = ModelTemplate::new("gen", "候補役", "gen-model");
    off.use_tools = false;
    v.orchestrator.upsert_template(off).await.unwrap();
    assert_eq!(current().await, None, "後からツールを切ったら「使わない」と同じ");
    v.orchestrator.remove_template(&ModelTemplateId::from("gen")).await.unwrap();
    assert_eq!(current().await, None);

    v.orchestrator.set_next_steps_template(None).await.unwrap();
    assert!(!file().contains("nextStepsTemplate"), "使わない村のファイルには欄が無い");
}
