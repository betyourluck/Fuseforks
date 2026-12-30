//! 1 回きりの予定（Spec 92 P1）の配線層の結合テスト。
//!
//! 発火の規則そのもの（時刻の前後・済み・遅れ）は `src/schedule.rs` の単体テストが持つ。
//! ここで確かめるのは**副作用の配線**: 配送が 1 通だけ起きるか・消化の記録が残るか・
//! `enabled` が書き換わらないか・ファイルの形・再起動をまたいで再発火しないか・遅れの前置き。
//!
//! tick は手動（`Orchestrator::run_schedule_tick`）で固定時刻を渡す。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use fuseforks_core::event::CoreEvent;
use fuseforks_core::model::{AgentId, AgentSpec, Endpoint, ModelTemplate};
use fuseforks_core::schedule::{Recurrence, ScheduleOptions};
use fuseforks_core::{
    ConfigStore, FixedBackendFactory, InMemorySecretStore, Orchestrator, OrchestratorConfig,
};
use tokio::sync::broadcast::Receiver;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "fuseforks-once-{tag}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn config() -> OrchestratorConfig {
    OrchestratorConfig {
        schedule_interval: Duration::from_secs(3600),
        ..OrchestratorConfig::default()
    }
}

async fn boot(dir: &TempDir, language: fuseforks_core::world::Language) -> Orchestrator {
    let orchestrator = Orchestrator::bootstrap(
        ConfigStore::new(&dir.0),
        Arc::new(FixedBackendFactory::echo("[echo]")),
        Arc::new(InMemorySecretStore::new()),
        config(),
    )
    .await
    .expect("bootstrap できること");
    orchestrator.set_language(language).await.unwrap();
    orchestrator
}

async fn setup(dir: &TempDir, language: fuseforks_core::world::Language) -> (Orchestrator, AgentId) {
    let orchestrator = boot(dir, language).await;
    orchestrator
        .upsert_template(ModelTemplate::new("tpl", "既定", "mock-model"))
        .await
        .unwrap();
    let agent = AgentId::from("agent_01");
    orchestrator
        .create_agent(AgentSpec::new(agent.clone(), "ロボットくん", "tpl"))
        .await
        .unwrap();
    orchestrator.start_agent(&agent).await.unwrap();
    (orchestrator, agent)
}

/// 静穏窓は統計の周期（1 秒）より短く取る（failures.md #86）。
async fn drain(rx: &mut Receiver<CoreEvent>) -> Vec<fuseforks_core::AgentMessage> {
    let mut sent = Vec::new();
    while let Ok(Ok(event)) = tokio::time::timeout(Duration::from_millis(400), rx.recv()).await {
        if let CoreEvent::MessageSent { message } = event {
            sent.push(message);
        }
    }
    sent
}

fn jst_at(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> chrono::DateTime<chrono::FixedOffset> {
    use chrono::TimeZone;
    chrono::FixedOffset::east_opt(9 * 3600)
        .unwrap()
        .with_ymd_and_hms(y, mo, d, h, mi, s)
        .single()
        .unwrap()
}

fn fired(sent: &[fuseforks_core::AgentMessage]) -> Vec<&fuseforks_core::AgentMessage> {
    sent.iter()
        .filter(|m| m.from == Endpoint::System && matches!(m.to, Endpoint::Agent { .. }))
        .collect()
}

#[tokio::test]
async fn it_fires_once_and_stays_listed_as_done() {
    let dir = TempDir::new("fire");
    let (orchestrator, agent) = setup(&dir, fuseforks_core::world::Language::Ja).await;
    let when = jst_at(2027, 1, 5, 9, 0, 0);
    let at_ms = when.timestamp_millis() as u64;
    orchestrator
        .create_schedule(
            agent.clone(),
            "続きを進めて".into(),
            Recurrence::Once { at_ms },
            ScheduleOptions::default(),
        )
        .await
        .unwrap();

    // 時刻の前は何も起きない。
    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(jst_at(2027, 1, 5, 8, 59, 30)).await;
    assert!(fired(&drain(&mut rx).await).is_empty(), "時刻の前は発火しない");

    // 時刻を跨いだ最初の tick で 1 通。
    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(jst_at(2027, 1, 5, 9, 0, 29)).await;
    let sent = drain(&mut rx).await;
    let deliveries = fired(&sent);
    assert_eq!(deliveries.len(), 1, "1 通だけ配送する: {sent:?}");
    assert_eq!(
        deliveries[0].content, "【定期実行: 1 回きり】\n続きを進めて",
        "遅れていない発火の前置きに遅れは書かない"
    );
    assert!(
        sent.iter().any(|m| m.to == Endpoint::User && m.content.contains("[echo]")),
        "答えが利用者へ返る: {sent:?}"
    );

    // 予定は消えず、消化の記録が予定時刻に届き、enabled は真のまま。
    let tasks = orchestrator.schedules().await;
    assert_eq!(tasks.len(), 1, "発火した予定は残す");
    assert_eq!(tasks[0].last_consumed_due_ms, Some(at_ms));
    assert!(tasks[0].is_done());
    assert!(tasks[0].enabled, "済みを enabled で表さない");

    // その後の tick では二度と発火しない。
    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(jst_at(2027, 1, 5, 9, 1, 0)).await;
    orchestrator.run_schedule_tick(jst_at(2027, 2, 1, 0, 0, 0)).await;
    assert!(fired(&drain(&mut rx).await).is_empty(), "済みの予定は発火しない");

    // ファイルはオブジェクトの形で、古い版の読み方（配列）では読めない。
    let text = std::fs::read_to_string(dir.0.join("schedules.json")).unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["schemaVersion"], 2, "{text}");
    assert_eq!(json["tasks"][0]["lastConsumedDueMs"], at_ms);
    assert_eq!(json["tasks"][0]["enabled"], true);

    // 再起動をまたいでも再発火しない。
    drop(orchestrator);
    let orchestrator = boot(&dir, fuseforks_core::world::Language::Ja).await;
    orchestrator.start_agent(&agent).await.unwrap();
    assert_eq!(orchestrator.schedules().await.len(), 1, "再起動の後も一覧に残る");
    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(jst_at(2027, 1, 5, 12, 0, 0)).await;
    assert!(fired(&drain(&mut rx).await).is_empty(), "再起動の後も済みのまま");
}

/// 予定の時刻を過ぎてから起動しても 1 回だけ発火し、遅れたことが依頼文の前置きに出る。
#[tokio::test]
async fn an_overdue_one_fires_once_and_says_how_late_it_is() {
    let dir = TempDir::new("late");
    let (orchestrator, agent) = setup(&dir, fuseforks_core::world::Language::Ja).await;
    let when = jst_at(2027, 1, 5, 9, 0, 0);
    orchestrator
        .create_schedule(
            agent.clone(),
            "続きを進めて".into(),
            Recurrence::Once { at_ms: when.timestamp_millis() as u64 },
            ScheduleOptions::default(),
        )
        .await
        .unwrap();

    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(jst_at(2027, 1, 5, 11, 5, 0)).await;
    let sent = drain(&mut rx).await;
    let deliveries = fired(&sent);
    assert_eq!(deliveries.len(), 1, "過ぎていても 1 回は発火する: {sent:?}");
    assert_eq!(
        deliveries[0].content,
        "【定期実行: 1 回きり（予定から 2 時間 5 分遅れ）】\n続きを進めて"
    );

    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(jst_at(2027, 1, 5, 11, 6, 0)).await;
    assert!(fired(&drain(&mut rx).await).is_empty(), "2 回目は無い");
}

#[tokio::test]
async fn the_late_prefix_follows_the_village_language() {
    let dir = TempDir::new("late-en");
    let (orchestrator, agent) = setup(&dir, fuseforks_core::world::Language::En).await;
    let when = jst_at(2027, 1, 5, 9, 0, 0);
    orchestrator
        .create_schedule(
            agent.clone(),
            "carry on".into(),
            Recurrence::Once { at_ms: when.timestamp_millis() as u64 },
            ScheduleOptions::default(),
        )
        .await
        .unwrap();

    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(jst_at(2027, 1, 5, 9, 10, 0)).await;
    let sent = drain(&mut rx).await;
    let deliveries = fired(&sent);
    assert_eq!(deliveries.len(), 1, "{sent:?}");
    assert_eq!(deliveries[0].content, "【Scheduled run: one-time (10 min late)】\ncarry on");
}

/// 繰り返しの予定の前置きは 1 バイトも変わらない（遅れは 1 回きりにだけ書く）。
#[tokio::test]
async fn a_recurring_schedule_keeps_its_prefix_even_when_it_resumes_late() {
    let dir = TempDir::new("interval");
    let (orchestrator, agent) = setup(&dir, fuseforks_core::world::Language::Ja).await;
    orchestrator
        .create_schedule(
            agent.clone(),
            "見回って".into(),
            Recurrence::Interval { every_minutes: 10 },
            ScheduleOptions::default(),
        )
        .await
        .unwrap();

    // 作成から 3 日後に初めて tick が来た（閉じていた）。
    let mut rx = orchestrator.subscribe();
    orchestrator
        .run_schedule_tick(chrono::Local::now() + chrono::TimeDelta::days(3))
        .await;
    let sent = drain(&mut rx).await;
    let deliveries = fired(&sent);
    assert_eq!(deliveries.len(), 1, "{sent:?}");
    assert_eq!(deliveries[0].content, "【定期実行: 10 分ごと】\n見回って");

    // 1 回きりを持たない村のファイルは配列のまま。
    let text = std::fs::read_to_string(dir.0.join("schedules.json")).unwrap();
    assert!(serde_json::from_str::<Vec<serde_json::Value>>(&text).is_ok(), "{text}");
}

fn notices<'a>(sent: &'a [fuseforks_core::AgentMessage], needle: &str) -> Vec<&'a fuseforks_core::AgentMessage> {
    sent.iter()
        .filter(|m| m.from == Endpoint::System && m.to == Endpoint::User && m.content.contains(needle))
        .collect()
}

/// 宛先が停止中の 1 回きりの予定は消化しない。起動したら遅れて 1 回だけ発火する。
/// 繰り返しの予定には次の回があるが、1 回きりには無い — 消化すると走らないまま済みになる。
#[tokio::test]
async fn a_stopped_destination_holds_it_until_the_agent_starts() {
    let dir = TempDir::new("held");
    let (orchestrator, agent) = setup(&dir, fuseforks_core::world::Language::Ja).await;
    orchestrator.stop_agent(&agent).await.unwrap();
    let when = jst_at(2027, 1, 5, 9, 0, 0);
    let at_ms = when.timestamp_millis() as u64;
    orchestrator
        .create_schedule(
            agent.clone(),
            "続きを進めて".into(),
            Recurrence::Once { at_ms },
            ScheduleOptions::default(),
        )
        .await
        .unwrap();

    // 停止中に時刻が来た。配送せず、消化もせず、知らせを 1 行。
    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(jst_at(2027, 1, 5, 9, 0, 10)).await;
    let sent = drain(&mut rx).await;
    assert!(fired(&sent).is_empty(), "停止中へは配送しない: {sent:?}");
    let held = notices(&sent, "保留");
    assert_eq!(held.len(), 1, "保留の知らせは 1 行: {sent:?}");
    assert_eq!(
        held[0].content,
        "agent_01（ロボットくん）への予定「1 回きり」を保留しました（停止中。起動すると実行します）"
    );
    assert!(notices(&sent, "飛ばしました").is_empty(), "飛ばしたとは書かない: {sent:?}");
    let tasks = orchestrator.schedules().await;
    assert_eq!(tasks[0].last_consumed_due_ms, None, "消化しない");
    assert!(!tasks[0].is_done());

    // 止まっている間の tick では、知らせを重ねない。
    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(jst_at(2027, 1, 5, 9, 1, 0)).await;
    orchestrator.run_schedule_tick(jst_at(2027, 1, 5, 10, 0, 0)).await;
    let sent = drain(&mut rx).await;
    assert!(fired(&sent).is_empty(), "{sent:?}");
    assert!(notices(&sent, "保留").is_empty(), "知らせは 1 回だけ: {sent:?}");
    assert_eq!(orchestrator.schedules().await[0].last_consumed_due_ms, None);

    // 起動した後の tick で、遅れて 1 回だけ発火する。
    orchestrator.start_agent(&agent).await.unwrap();
    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(jst_at(2027, 1, 5, 11, 5, 0)).await;
    let sent = drain(&mut rx).await;
    let deliveries = fired(&sent);
    assert_eq!(deliveries.len(), 1, "起動したら 1 回発火する: {sent:?}");
    assert_eq!(
        deliveries[0].content,
        "【定期実行: 1 回きり（予定から 2 時間 5 分遅れ）】\n続きを進めて"
    );
    let tasks = orchestrator.schedules().await;
    assert_eq!(tasks[0].last_consumed_due_ms, Some(at_ms));
    assert!(tasks[0].is_done());

    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(jst_at(2027, 1, 5, 11, 6, 0)).await;
    assert!(fired(&drain(&mut rx).await).is_empty(), "2 回目は無い");
}

/// 保留の知らせも村の言語で書く。
#[tokio::test]
async fn the_held_notice_follows_the_village_language() {
    let dir = TempDir::new("held-en");
    let (orchestrator, agent) = setup(&dir, fuseforks_core::world::Language::En).await;
    orchestrator.stop_agent(&agent).await.unwrap();
    orchestrator
        .create_schedule(
            agent.clone(),
            "carry on".into(),
            Recurrence::Once { at_ms: jst_at(2027, 1, 5, 9, 0, 0).timestamp_millis() as u64 },
            ScheduleOptions::default(),
        )
        .await
        .unwrap();

    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(jst_at(2027, 1, 5, 9, 0, 10)).await;
    let sent = drain(&mut rx).await;
    let held = notices(&sent, "Holding");
    assert_eq!(held.len(), 1, "{sent:?}");
    assert_eq!(
        held[0].content,
        "Holding the schedule \"one-time\" for agent_01 (ロボットくん) — the agent is stopped; it runs once the agent starts"
    );
}

/// 繰り返しの予定は今までどおり: 停止中は飛ばして消化する（次の回がある）。
#[tokio::test]
async fn a_recurring_schedule_is_still_skipped_while_the_agent_is_stopped() {
    let dir = TempDir::new("skip");
    let (orchestrator, agent) = setup(&dir, fuseforks_core::world::Language::Ja).await;
    orchestrator.stop_agent(&agent).await.unwrap();
    orchestrator
        .create_schedule(
            agent.clone(),
            "見回って".into(),
            Recurrence::Interval { every_minutes: 10 },
            ScheduleOptions::default(),
        )
        .await
        .unwrap();

    let mut rx = orchestrator.subscribe();
    orchestrator
        .run_schedule_tick(chrono::Local::now() + chrono::TimeDelta::minutes(11))
        .await;
    let sent = drain(&mut rx).await;
    assert!(fired(&sent).is_empty(), "{sent:?}");
    assert_eq!(notices(&sent, "飛ばしました（停止中）").len(), 1, "{sent:?}");
    assert!(notices(&sent, "保留").is_empty(), "{sent:?}");
    assert!(orchestrator.schedules().await[0].last_consumed_due_ms.is_some(), "消化する");
}
