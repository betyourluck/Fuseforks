//! `schedule once:` の計器（Spec 92 P1・`goal_contract` 2）が実際にログへ残ることを見る。
//!
//! 診断ログの宛先はプロセスで 1 つ（`OnceLock`）なので、**このファイルは 1 テストだけ**にする
//! （`budget_stop_log.rs` と同じ理由）。
//!
//! 遅れて発火した 1 回きりの予定でだけ 1 行出て、時刻どおりの発火と繰り返しの予定では出ない。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use fuseforks_core::event::CoreEvent;
use fuseforks_core::model::{AgentId, AgentSpec, ModelTemplate};
use fuseforks_core::schedule::{Recurrence, ScheduleOptions};
use fuseforks_core::{
    ConfigStore, FixedBackendFactory, InMemorySecretStore, Orchestrator, OrchestratorConfig,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("fuseforks-once-log-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn jst_at(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> chrono::DateTime<chrono::FixedOffset> {
    use chrono::TimeZone;
    chrono::FixedOffset::east_opt(9 * 3600)
        .unwrap()
        .with_ymd_and_hms(y, mo, d, h, mi, s)
        .single()
        .unwrap()
}

async fn quiet(rx: &mut tokio::sync::broadcast::Receiver<CoreEvent>) {
    while let Ok(Ok(_)) = tokio::time::timeout(Duration::from_millis(400), rx.recv()).await {}
}

#[tokio::test]
async fn only_a_late_one_time_fire_leaves_the_line() {
    let dir = TempDir::new();
    let log = dir.0.join("fuseforks.log");
    fuseforks_core::open_log(&log).expect("開けること");

    let orchestrator = Orchestrator::bootstrap(
        ConfigStore::new(dir.0.join("village")),
        Arc::new(FixedBackendFactory::echo("[echo]")),
        Arc::new(InMemorySecretStore::new()),
        OrchestratorConfig {
            schedule_interval: Duration::from_secs(3600),
            ..OrchestratorConfig::default()
        },
    )
    .await
    .unwrap();
    orchestrator.set_language(fuseforks_core::world::Language::Ja).await.unwrap();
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

    let on_time = orchestrator
        .create_schedule(
            agent.clone(),
            "時刻どおり".into(),
            Recurrence::Once { at_ms: jst_at(2027, 1, 5, 9, 0, 0).timestamp_millis() as u64 },
            ScheduleOptions::default(),
        )
        .await
        .unwrap();
    let late = orchestrator
        .create_schedule(
            agent.clone(),
            "遅れて".into(),
            Recurrence::Once { at_ms: jst_at(2027, 1, 6, 9, 0, 0).timestamp_millis() as u64 },
            ScheduleOptions::default(),
        )
        .await
        .unwrap();

    // 1 つ目は時刻どおり（tick の 29 秒遅れ）。計器は出ない。
    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(jst_at(2027, 1, 5, 9, 0, 29)).await;
    quiet(&mut rx).await;
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(
        !text.contains("schedule once:"),
        "時刻どおりの発火では出ない（常に出る実装を通さないための対照）: {text}"
    );

    // 2 つ目は 2 時間 5 分遅れ。
    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(jst_at(2027, 1, 6, 11, 5, 0)).await;
    quiet(&mut rx).await;
    let text = std::fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = text.lines().filter(|l| l.contains("schedule once:")).collect();
    assert_eq!(lines.len(), 1, "遅れた発火で 1 行だけ: {text}");
    assert!(
        lines[0].contains(&format!("schedule={}", late.id)) && lines[0].contains("late_by=7500"),
        "どの予定が何秒遅れたかが読める: {}",
        lines[0]
    );
    assert!(!lines[0].contains(&on_time.id));
    assert!(!lines[0].contains("遅れて"), "依頼文はログに書かない: {}", lines[0]);
}
