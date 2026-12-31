//! 目標の計器（Spec 92 P2・`goal_contract` の instruments）が実際にログへ残ることを見る。
//!
//! 診断ログの宛先はプロセスで 1 つ（`OnceLock`）なので、**このファイルは 1 テストだけ**にする
//! （`budget_stop_log.rs` と同じ理由）。
//!
//! 見るもの: `goal fire:` / `goal settle:` / `goal check:` / `goal stop:` / `goal gate:` の書式・
//! 天井の無い目標で `u64::MAX` をそのまま出さないこと・門の行が tick を重ねても増えないこと・
//! 目的の文と依頼文をログに書かないこと・目標を持たない発火では 1 行も出ないこと。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use fuseforks_core::goal::GoalDraft;
use fuseforks_core::model::{AgentId, AgentSpec, ModelTemplate};
use fuseforks_core::orchestrator::ProbeApprovals;
use fuseforks_core::schedule::{Recurrence, ScheduleOptions};
use fuseforks_core::schedule_probe::{PROBE_TIMEOUT_DEFAULT, ScheduleProbe};
use fuseforks_core::{
    ConfigStore, FixedBackendFactory, InMemorySecretStore, Orchestrator, OrchestratorConfig,
};

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct AllowAll;

impl ProbeApprovals for AllowAll {
    fn is_approved(&self, _key: &str) -> bool {
        true
    }
}

fn in_minutes(n: i64) -> chrono::DateTime<chrono::Local> {
    chrono::Local::now() + chrono::TimeDelta::minutes(n)
}

fn lines<'a>(text: &'a str, needle: &str) -> Vec<&'a str> {
    text.lines().filter(|line| line.contains(needle)).collect()
}

/// `key=value` の値。
fn field<'a>(line: &'a str, key: &str) -> &'a str {
    line.split_whitespace()
        .find_map(|part| part.strip_prefix(&format!("{key}=")))
        .unwrap_or_else(|| panic!("{key}= が無い: {line}"))
}

#[tokio::test]
async fn the_goal_lines_are_written_in_the_frozen_form() {
    let dir = TempDir(std::env::temp_dir().join(format!("fuseforks-goals-log-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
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
    orchestrator
        .set_probe_approvals(Arc::new(AllowAll) as Arc<dyn ProbeApprovals>)
        .await;
    orchestrator.set_token_budget(None).await.unwrap();
    let agents = [AgentId::from("agent_01"), AgentId::from("agent_02"), AgentId::from("agent_03")];
    for (n, id) in agents.iter().enumerate() {
        orchestrator
            .create_agent(AgentSpec::new(id.clone(), format!("ロボット{n}"), "tpl"))
            .await
            .unwrap();
        orchestrator.start_agent(id).await.unwrap();
    }
    let every = Recurrence::Interval { every_minutes: 10 };
    let bound = |id: &str| ScheduleOptions { goal_id: Some(id.to_owned()), ..ScheduleOptions::default() };
    let (command, args) = if cfg!(windows) {
        ("cmd".to_owned(), vec!["/C".to_owned(), "echo NOT-YET".to_owned()])
    } else {
        ("sh".to_owned(), vec!["-c".to_owned(), "echo NOT-YET".to_owned()])
    };

    // 目標を持たない発火: 1 行も出ない。
    orchestrator
        .create_schedule(agents[2].clone(), "目標なしの依頼".into(), every, ScheduleOptions::default())
        .await
        .unwrap();
    // A: 天井なし・完了の検査つき（一致しない）。
    let a = orchestrator
        .create_goal(GoalDraft {
            title: "天井なし".into(),
            objective: "秘密の目的ALPHA".into(),
            owner: agents[0].clone(),
            token_ceiling: None,
            deadline_ms: None,
            done_check: Some(ScheduleProbe {
                command,
                args,
                expect: "DONE".into(),
                timeout_secs: PROBE_TIMEOUT_DEFAULT,
                cwd: None,
            }),
        })
        .await
        .unwrap();
    orchestrator
        .create_schedule(agents[0].clone(), "依頼の本文BRAVO".into(), every, bound(&a.id))
        .await
        .unwrap();
    // B: 天井 1（最初の発火で止まる）。
    let b = orchestrator
        .create_goal(GoalDraft {
            title: "天井つき".into(),
            objective: "目的".into(),
            owner: agents[1].clone(),
            token_ceiling: Some(1),
            deadline_ms: None,
            done_check: None,
        })
        .await
        .unwrap();
    let b_task = orchestrator
        .create_schedule(agents[1].clone(), "続き".into(), every, bound(&b.id))
        .await
        .unwrap();
    // B に 1 回きりの予定も結び付ける（止まった後は残され、tick のたびに門に当たる）。
    let b_once = orchestrator
        .create_schedule(
            agents[1].clone(),
            "1 回だけ".into(),
            Recurrence::Once { at_ms: in_minutes(15).timestamp_millis() as u64 },
            bound(&b.id),
        )
        .await
        .unwrap();

    orchestrator.run_schedule_tick(in_minutes(11)).await;
    for _ in 0..300 {
        let goals = orchestrator.goals().await;
        let a_done = goals.iter().any(|g| g.id == a.id && g.spent > 0);
        let b_done = goals.iter().any(|g| g.id == b.id && !g.status.is_open());
        if a_done && b_done && orchestrator.goal_reservations().await.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // 止まった後の tick を 3 回（繰り返しは 1 回だけ消化・1 回きりは残り続ける）。
    orchestrator.run_schedule_tick(in_minutes(22)).await;
    orchestrator.run_schedule_tick(in_minutes(23)).await;
    orchestrator.run_schedule_tick(in_minutes(24)).await;
    tokio::time::sleep(Duration::from_millis(600)).await;

    let text = std::fs::read_to_string(&log).unwrap();

    // goal fire: 天井の無い目標は - と書く。
    let fire_a = lines(&text, &format!("goal fire: goal={}", a.id));
    assert_eq!(fire_a.len(), 2, "A は 2 回発火する（止まらない）: {fire_a:?}");
    assert_eq!(field(fire_a[0], "remaining"), "-");
    assert_eq!(field(fire_a[0], "ceiling"), "-");
    assert_eq!(field(fire_a[0], "reserved"), "0");
    assert_eq!(field(fire_a[0], "via"), "schedule");
    let fire_b = lines(&text, &format!("goal fire: goal={}", b.id));
    assert_eq!(fire_b.len(), 1, "B は 1 回だけ発火する: {fire_b:?}");
    assert_eq!(field(fire_b[0], "schedule"), b_task.id);
    assert_eq!(field(fire_b[0], "remaining"), "1");
    assert_eq!(field(fire_b[0], "ceiling"), "1");
    assert_eq!(field(fire_b[0], "reserved"), "1");
    assert!(!text.contains(&u64::MAX.to_string()), "u64::MAX をそのまま出さない");

    // goal settle: 使った分と、足した後の累計。
    let settle_b = lines(&text, &format!("goal settle: goal={}", b.id));
    assert_eq!(settle_b.len(), 1, "{settle_b:?}");
    assert_eq!(field(settle_b[0], "spent"), "1");
    assert_eq!(field(settle_b[0], "total"), "1");
    assert_eq!(field(settle_b[0], "via"), "schedule");
    assert_eq!(lines(&text, &format!("goal settle: goal={}", a.id)).len(), 2);

    // goal check: 検査のある目標だけ・精算のたびに 1 行。
    let check = lines(&text, "goal check:");
    assert_eq!(check.len(), 2, "{check:?}");
    assert!(check.iter().all(|l| field(l, "goal") == a.id && field(l, "outcome") == "no_match"));

    // goal stop: 天井で止まった B だけ。
    let stop = lines(&text, "goal stop:");
    assert_eq!(stop.len(), 1, "{stop:?}");
    assert_eq!(field(stop[0], "goal"), b.id);
    assert_eq!(field(stop[0], "reason"), "budget");
    assert!(lines(&text, "goal achieved:").is_empty());

    // goal gate: 止まった B の予定。繰り返しは予定時刻ごとに 1 行（消化する）・1 回きりは残して 1 行だけ。
    let gate = lines(&text, "goal gate:");
    let recurring: Vec<_> = gate.iter().filter(|l| field(l, "schedule") == b_task.id).collect();
    let once: Vec<_> = gate.iter().filter(|l| field(l, "schedule") == b_once.id).collect();
    assert_eq!(recurring.len(), 1, "tick を重ねても、消化した予定時刻につき 1 行: {gate:?}");
    assert_eq!(field(recurring[0], "reason"), "inactive");
    assert_eq!(field(recurring[0], "kept"), "no");
    assert_eq!(once.len(), 1, "残した予定は tick のたびに門に当たるが、行は 1 回: {gate:?}");
    assert_eq!(field(once[0], "kept"), "yes");
    assert_eq!(gate.len(), 2, "A の予定は門で止まらない: {gate:?}");

    // 目的の文・依頼文は、目標の行に書かない。
    for line in lines(&text, "goal ") {
        assert!(!line.contains("ALPHA") && !line.contains("BRAVO"), "本文を書かない: {line}");
    }
    // 目標を持たない発火は、目標の行を 1 つも出さない。
    assert!(
        !lines(&text, "goal ").iter().any(|l| l.contains("schedule=-")),
        "続きの根は無い"
    );
}
