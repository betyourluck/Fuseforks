//! 目標（Spec 92 P2）の配線の結合テスト。
//!
//! 純粋な規則（門・天井の表・精算の後の遷移）は `src/goal.rs` の単体テストが持つ。ここで確かめるのは
//! 副作用の配線: 保存と再起動・予定との結び付け・tick の門と期限・精算（使った分が累計に入る・
//! 取り置きが戻る）・完了の検査・自動の遷移の知らせ。
//!
//! tick は手動（`Orchestrator::run_schedule_tick`）で時刻を渡す。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use fuseforks_core::event::CoreEvent;
use fuseforks_core::goal::{AchievedBy, Goal, GoalDraft, GoalStatus, StopReason};
use fuseforks_core::model::{AgentId, AgentSpec, Endpoint, ModelTemplate};
use fuseforks_core::orchestrator::ProbeApprovals;
use fuseforks_core::schedule::{Recurrence, ScheduleOptions};
use fuseforks_core::schedule_probe::{PROBE_TIMEOUT_DEFAULT, ScheduleProbe};
use fuseforks_core::{
    AgentMessage, ConfigStore, FixedBackendFactory, InMemorySecretStore, Orchestrator, OrchestratorConfig,
};
use tokio::sync::broadcast::Receiver;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "fuseforks-goals-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct Approvals {
    allowed: std::sync::Mutex<Vec<String>>,
}

impl ProbeApprovals for Approvals {
    fn is_approved(&self, key: &str) -> bool {
        self.allowed.lock().unwrap().iter().any(|k| k == key)
    }
}

fn config() -> OrchestratorConfig {
    OrchestratorConfig {
        schedule_interval: Duration::from_secs(3600),
        ..OrchestratorConfig::default()
    }
}

async fn boot(dir: &TempDir) -> Orchestrator {
    let orchestrator = Orchestrator::bootstrap(
        ConfigStore::new(&dir.0),
        Arc::new(FixedBackendFactory::echo("[echo]")),
        Arc::new(InMemorySecretStore::new()),
        config(),
    )
    .await
    .expect("bootstrap できること");
    orchestrator
        .set_language(fuseforks_core::world::Language::Ja)
        .await
        .unwrap();
    orchestrator
}

fn owner() -> AgentId {
    AgentId::from("agent_01")
}

fn other() -> AgentId {
    AgentId::from("agent_02")
}

/// 2 体の村。どちらも起動している。村のトークン制限は外す（目標の天井だけを見るため）。
async fn setup(dir: &TempDir) -> Orchestrator {
    let orchestrator = boot(dir).await;
    orchestrator
        .upsert_template(ModelTemplate::new("tpl", "既定", "mock-model"))
        .await
        .unwrap();
    for (id, name) in [(owner(), "ロボットくん"), (other(), "ジェミー")] {
        orchestrator
            .create_agent(AgentSpec::new(id.clone(), name, "tpl"))
            .await
            .unwrap();
        orchestrator.start_agent(&id).await.unwrap();
    }
    orchestrator.set_token_budget(None).await.unwrap();
    orchestrator
}

fn draft(ceiling: Option<u64>) -> GoalDraft {
    GoalDraft {
        title: "移行".into(),
        objective: "旧 API の呼び出しを 0 にする".into(),
        owner: owner(),
        token_ceiling: ceiling,
        deadline_ms: None,
        done_check: None,
    }
}

fn bound(goal: &Goal) -> ScheduleOptions {
    ScheduleOptions {
        goal_id: Some(goal.id.clone()),
        ..ScheduleOptions::default()
    }
}

/// 静穏窓は統計の周期（1 秒）より短く取る（failures.md #86）。
async fn drain(rx: &mut Receiver<CoreEvent>) -> Vec<AgentMessage> {
    let mut sent = Vec::new();
    while let Ok(Ok(event)) = tokio::time::timeout(Duration::from_millis(400), rx.recv()).await {
        if let CoreEvent::MessageSent { message } = event {
            sent.push(message);
        }
    }
    sent
}

fn fired(sent: &[AgentMessage]) -> Vec<&AgentMessage> {
    sent.iter()
        .filter(|m| m.from == Endpoint::System && matches!(m.to, Endpoint::Agent { .. }))
        .collect()
}

fn notices<'a>(sent: &'a [AgentMessage], needle: &str) -> Vec<&'a AgentMessage> {
    sent.iter()
        .filter(|m| m.from == Endpoint::System && m.to == Endpoint::User && m.content.contains(needle))
        .collect()
}

fn in_minutes(n: i64) -> chrono::DateTime<chrono::Local> {
    chrono::Local::now() + chrono::TimeDelta::minutes(n)
}

async fn goal_of(orchestrator: &Orchestrator, id: &str) -> Goal {
    orchestrator
        .goals()
        .await
        .into_iter()
        .find(|goal| goal.id == id)
        .expect("目標が一覧にあること")
}

/// 精算は財布が落ちた後に別のタスクで走るので、条件が成り立つまで短く待つ。
async fn wait_for(orchestrator: &Orchestrator, id: &str, what: &str, pred: impl Fn(&Goal) -> bool) -> Goal {
    for _ in 0..200 {
        let goal = goal_of(orchestrator, id).await;
        if pred(&goal) {
            return goal;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("待っても成り立たない: {what}: {:?}", goal_of(orchestrator, id).await);
}

fn echo_probe(signal: &str, expect: &str) -> ScheduleProbe {
    let (command, args) = if cfg!(windows) {
        ("cmd".to_owned(), vec!["/C".to_owned(), format!("echo {signal}")])
    } else {
        ("sh".to_owned(), vec!["-c".to_owned(), format!("echo {signal}")])
    };
    ScheduleProbe {
        command,
        args,
        expect: expect.to_owned(),
        timeout_secs: PROBE_TIMEOUT_DEFAULT,
        cwd: None,
    }
}

// ───────────────────────── 保存・操作・結び付け ─────────────────────────

#[tokio::test]
async fn a_goal_is_saved_and_survives_a_restart() {
    let dir = TempDir::new("save");
    let orchestrator = setup(&dir).await;
    let goal = orchestrator.create_goal(draft(Some(2_000_000))).await.unwrap();
    assert_eq!(goal.status, GoalStatus::Active);
    assert_eq!(goal.spent, 0);

    let text = std::fs::read_to_string(dir.0.join("goals.json")).unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["schemaVersion"], 1, "{text}");
    assert_eq!(json["goals"][0]["tokenCeiling"], 2_000_000);
    assert_eq!(json["goals"][0]["status"]["kind"], "active");

    orchestrator.pause_goal(&goal.id).await.unwrap();
    drop(orchestrator);
    let orchestrator = boot(&dir).await;
    let goals = orchestrator.goals().await;
    assert_eq!(goals.len(), 1);
    assert_eq!(goals[0].status, GoalStatus::Paused);
    assert_eq!(goals[0].title, "移行");
}

#[tokio::test]
async fn a_goal_needs_a_known_owner_and_valid_fields() {
    let dir = TempDir::new("invalid");
    let orchestrator = setup(&dir).await;
    let mut unknown = draft(None);
    unknown.owner = AgentId::from("agent_99");
    assert_eq!(orchestrator.create_goal(unknown).await.unwrap_err().code(), "AGENT_NOT_FOUND");
    let mut blank = draft(None);
    blank.title = " ".into();
    assert_eq!(orchestrator.create_goal(blank).await.unwrap_err().code(), "INVALID_GOAL");
    let mut past = draft(None);
    past.deadline_ms = Some(1);
    assert_eq!(
        orchestrator.create_goal(past).await.unwrap_err().code(),
        "INVALID_GOAL",
        "作った瞬間に止まる目標は作らせない"
    );
    assert!(orchestrator.goals().await.is_empty());
    assert!(!dir.0.join("goals.json").exists(), "断ったときは 1 バイトも書かない");
}

#[tokio::test]
async fn the_user_can_pause_resume_achieve_and_stop() {
    let dir = TempDir::new("ops");
    let orchestrator = setup(&dir).await;
    let goal = orchestrator.create_goal(draft(None)).await.unwrap();
    assert_eq!(orchestrator.resume_goal(&goal.id).await.unwrap_err().code(), "INVALID_GOAL");
    assert_eq!(orchestrator.pause_goal(&goal.id).await.unwrap().status, GoalStatus::Paused);
    assert_eq!(orchestrator.pause_goal(&goal.id).await.unwrap_err().code(), "INVALID_GOAL");
    assert_eq!(orchestrator.resume_goal(&goal.id).await.unwrap().status, GoalStatus::Active);
    assert_eq!(
        orchestrator.stop_goal(&goal.id).await.unwrap().status,
        GoalStatus::Stopped { reason: StopReason::User }
    );
    assert_eq!(orchestrator.achieve_goal(&goal.id).await.unwrap_err().code(), "INVALID_GOAL");
    assert_eq!(orchestrator.resume_goal(&goal.id).await.unwrap().status, GoalStatus::Active);
    assert_eq!(
        orchestrator.achieve_goal(&goal.id).await.unwrap().status,
        GoalStatus::Achieved { by: AchievedBy::User }
    );
    assert_eq!(orchestrator.pause_goal("nope").await.unwrap_err().code(), "GOAL_NOT_FOUND");
}

#[tokio::test]
async fn a_bound_schedule_must_go_to_the_owner() {
    let dir = TempDir::new("bind");
    let orchestrator = setup(&dir).await;
    let goal = orchestrator.create_goal(draft(None)).await.unwrap();
    let every = Recurrence::Interval { every_minutes: 10 };

    let err = orchestrator
        .create_schedule(other(), "見て".into(), every, bound(&goal))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "INVALID_SCHEDULE");
    assert!(err.to_string().contains("agent_01"), "担当を名指しする: {err}");
    let missing = ScheduleOptions { goal_id: Some("nope".into()), ..ScheduleOptions::default() };
    assert_eq!(
        orchestrator.create_schedule(owner(), "見て".into(), every, missing).await.unwrap_err().code(),
        "INVALID_SCHEDULE"
    );
    assert!(orchestrator.schedules().await.is_empty());

    let task = orchestrator
        .create_schedule(owner(), "見て".into(), every, bound(&goal))
        .await
        .unwrap();
    assert_eq!(task.goal_id.as_deref(), Some(goal.id.as_str()));
    // 編集でも同じ検査。断ったら既存の予定は変わらない。
    let err = orchestrator
        .update_schedule(&task.id, other(), "見て".into(), every, bound(&goal))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "INVALID_SCHEDULE");
    assert_eq!(orchestrator.schedules().await[0].to, owner());

    // 目標に結び付けた予定がある村のファイルはオブジェクトの形（古い版は goalId を読み捨てる）。
    let text = std::fs::read_to_string(dir.0.join("schedules.json")).unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["schemaVersion"], 2, "{text}");
    assert_eq!(json["tasks"][0]["goalId"], goal.id);
}

#[tokio::test]
async fn changing_the_owner_moves_the_bound_schedules_with_it() {
    let dir = TempDir::new("owner");
    let orchestrator = setup(&dir).await;
    let goal = orchestrator.create_goal(draft(None)).await.unwrap();
    let every = Recurrence::Interval { every_minutes: 10 };
    orchestrator.create_schedule(owner(), "a".into(), every, bound(&goal)).await.unwrap();
    orchestrator.create_schedule(owner(), "b".into(), every, bound(&goal)).await.unwrap();
    orchestrator
        .create_schedule(owner(), "目標なし".into(), every, ScheduleOptions::default())
        .await
        .unwrap();

    let mut next = draft(None);
    next.owner = other();
    let (updated, moved) = orchestrator.update_goal(&goal.id, next).await.unwrap();
    assert_eq!(updated.owner, other());
    assert_eq!(moved, 2, "結び付いた 2 件だけ");
    let tasks = orchestrator.schedules().await;
    assert_eq!(tasks.iter().filter(|t| t.to == other()).count(), 2);
    assert_eq!(tasks.iter().find(|t| t.message == "目標なし").unwrap().to, owner());

    // 再起動の後も両方が揃っている。
    drop(orchestrator);
    let orchestrator = boot(&dir).await;
    assert_eq!(orchestrator.goals().await[0].owner, other());
    assert_eq!(orchestrator.schedules().await.iter().filter(|t| t.to == other()).count(), 2);
}

#[tokio::test]
async fn deleting_a_goal_disables_and_unbinds_its_schedules() {
    let dir = TempDir::new("delete");
    let orchestrator = setup(&dir).await;
    let goal = orchestrator.create_goal(draft(None)).await.unwrap();
    let every = Recurrence::Interval { every_minutes: 10 };
    orchestrator.create_schedule(owner(), "a".into(), every, bound(&goal)).await.unwrap();
    orchestrator
        .create_schedule(owner(), "目標なし".into(), every, ScheduleOptions::default())
        .await
        .unwrap();

    assert_eq!(orchestrator.delete_goal(&goal.id).await.unwrap(), 1);
    assert!(orchestrator.goals().await.is_empty());
    let tasks = orchestrator.schedules().await;
    assert_eq!(tasks.len(), 2, "予定は残す");
    let was_bound = tasks.iter().find(|t| t.message == "a").unwrap();
    assert!(!was_bound.enabled, "目的の無くなった予定は走らせない");
    assert_eq!(was_bound.goal_id, None);
    assert!(tasks.iter().find(|t| t.message == "目標なし").unwrap().enabled);
    assert_eq!(orchestrator.delete_goal(&goal.id).await.unwrap_err().code(), "GOAL_NOT_FOUND");
}

// ───────────────────────── 発火・精算 ─────────────────────────

/// 目標に結び付いた発火は、使ったトークンを目標の累計に足し、取り置きを返す。
#[tokio::test]
async fn a_bound_fire_adds_what_it_spent_to_the_goal() {
    let dir = TempDir::new("settle");
    let orchestrator = setup(&dir).await;
    let goal = orchestrator.create_goal(draft(Some(2_000_000))).await.unwrap();
    orchestrator
        .create_schedule(owner(), "続きを進めて".into(), Recurrence::Interval { every_minutes: 10 }, bound(&goal))
        .await
        .unwrap();

    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(in_minutes(11)).await;
    let sent = drain(&mut rx).await;
    assert_eq!(fired(&sent).len(), 1, "{sent:?}");

    let settled = wait_for(&orchestrator, &goal.id, "累計が増える", |g| g.spent > 0).await;
    assert_eq!(settled.status, GoalStatus::Active);
    assert!(settled.spent < 2_000_000);
    for _ in 0..100 {
        if orchestrator.goal_reservations().await.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(orchestrator.goal_reservations().await.is_empty(), "取り置きが戻る");

    // 累計はファイルにも書かれ、再起動の後も残る。
    let first = settled.spent;
    drop(orchestrator);
    let orchestrator = boot(&dir).await;
    assert_eq!(orchestrator.goals().await[0].spent, first);

    // 2 回目の発火は累計に足される（置き換えない）。
    orchestrator.start_agent(&owner()).await.unwrap();
    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(in_minutes(22)).await;
    assert_eq!(fired(&drain(&mut rx).await).len(), 1);
    wait_for(&orchestrator, &goal.id, "2 回目が足される", |g| g.spent > first).await;
}

/// 目標を持たない予定は、目標の累計に何も足さない。
#[tokio::test]
async fn an_unbound_fire_does_not_touch_any_goal() {
    let dir = TempDir::new("unbound");
    let orchestrator = setup(&dir).await;
    let goal = orchestrator.create_goal(draft(Some(1_000))).await.unwrap();
    orchestrator
        .create_schedule(
            owner(),
            "見回って".into(),
            Recurrence::Interval { every_minutes: 10 },
            ScheduleOptions::default(),
        )
        .await
        .unwrap();
    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(in_minutes(11)).await;
    assert_eq!(fired(&drain(&mut rx).await).len(), 1);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(goal_of(&orchestrator, &goal.id).await.spent, 0);
}

/// 累計が天井に達した精算で、目標は止まる。止まった目標の予定は発火しない（`enabled` には触らない）。
#[tokio::test]
async fn reaching_the_ceiling_stops_the_goal_and_its_schedules() {
    let dir = TempDir::new("ceiling");
    let orchestrator = setup(&dir).await;
    // 天井 1 トークン: 最初の発火で必ず達する。
    let goal = orchestrator.create_goal(draft(Some(1))).await.unwrap();
    let task = orchestrator
        .create_schedule(owner(), "続きを進めて".into(), Recurrence::Interval { every_minutes: 10 }, bound(&goal))
        .await
        .unwrap();

    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(in_minutes(11)).await;
    let stopped = wait_for(&orchestrator, &goal.id, "天井で止まる", |g| !g.status.is_open()).await;
    assert_eq!(stopped.status, GoalStatus::Stopped { reason: StopReason::Budget });
    assert_eq!(stopped.spent, 1, "財布は天井で頭打ちになる");
    let sent = drain(&mut rx).await;
    let told = notices(&sent, "目標「移行」を止めました");
    assert_eq!(told.len(), 1, "止まった知らせは 1 行: {sent:?}");
    assert_eq!(told[0].content, "目標「移行」を止めました（累計が天井の 1 トークンに達しました）");

    // 次の予定時刻: 発火しない。繰り返しの予定は消化する。予定の enabled は真のまま。
    let before = orchestrator.schedules().await[0].last_consumed_due_ms;
    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(in_minutes(22)).await;
    let sent = drain(&mut rx).await;
    assert!(fired(&sent).is_empty(), "止まった目標の予定は発火しない: {sent:?}");
    let after = orchestrator.schedules().await;
    assert_eq!(after[0].id, task.id);
    assert!(after[0].enabled, "予定の enabled には触らない");
    assert!(after[0].last_consumed_due_ms > before, "繰り返しの予定は消化する");

    // 天井を直さない再開は断る。直せば再開でき、また発火する。
    assert_eq!(orchestrator.resume_goal(&goal.id).await.unwrap_err().code(), "INVALID_GOAL");
    orchestrator.update_goal(&goal.id, draft(Some(1_000_000))).await.unwrap();
    orchestrator.resume_goal(&goal.id).await.unwrap();
    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(in_minutes(33)).await;
    assert_eq!(fired(&drain(&mut rx).await).len(), 1, "再開したら発火する");
}

/// 一時停止した目標: 繰り返しの予定は消化して飛ばし、1 回きりの予定は残す。再開すると 1 回きりが発火する。
#[tokio::test]
async fn a_paused_goal_holds_one_time_schedules_and_skips_recurring_ones() {
    let dir = TempDir::new("paused");
    let orchestrator = setup(&dir).await;
    let goal = orchestrator.create_goal(draft(None)).await.unwrap();
    let at = in_minutes(5);
    let at_ms = at.timestamp_millis() as u64;
    orchestrator
        .create_schedule(owner(), "1 回だけ".into(), Recurrence::Once { at_ms }, bound(&goal))
        .await
        .unwrap();
    orchestrator
        .create_schedule(owner(), "繰り返し".into(), Recurrence::Interval { every_minutes: 10 }, bound(&goal))
        .await
        .unwrap();
    orchestrator.pause_goal(&goal.id).await.unwrap();

    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(in_minutes(11)).await;
    orchestrator.run_schedule_tick(in_minutes(12)).await;
    let sent = drain(&mut rx).await;
    assert!(fired(&sent).is_empty(), "一時停止の間は発火しない: {sent:?}");
    assert!(notices(&sent, "飛ばしました").is_empty(), "目標の門は会話に行を出さない: {sent:?}");
    let tasks = orchestrator.schedules().await;
    let once = tasks.iter().find(|t| t.message == "1 回だけ").unwrap();
    let every = tasks.iter().find(|t| t.message == "繰り返し").unwrap();
    assert_eq!(once.last_consumed_due_ms, None, "1 回きりは残す");
    assert!(every.last_consumed_due_ms.is_some(), "繰り返しは消化する");
    assert!(once.enabled && every.enabled);

    orchestrator.resume_goal(&goal.id).await.unwrap();
    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(in_minutes(13)).await;
    let sent = drain(&mut rx).await;
    let deliveries = fired(&sent);
    assert_eq!(deliveries.len(), 1, "再開すると 1 回きりが発火する: {sent:?}");
    assert!(deliveries[0].content.contains("1 回だけ"));
}

/// 担当の個体を消すと、その個体宛ての予定は今までどおり一緒に消える。目標は残り、owner は引けない id のまま。
/// 担当を選び直すまで、その目標に予定は結び付けられない。
#[tokio::test]
async fn a_goal_outlives_its_owner_and_keeps_the_dangling_id() {
    let dir = TempDir::new("gone");
    let orchestrator = setup(&dir).await;
    let goal = orchestrator.create_goal(draft(None)).await.unwrap();
    let once = Recurrence::Once { at_ms: in_minutes(1).timestamp_millis() as u64 };
    orchestrator
        .create_schedule(owner(), "続き".into(), once, bound(&goal))
        .await
        .unwrap();
    orchestrator.stop_agent(&owner()).await.unwrap();
    orchestrator.delete_agent(&owner()).await.unwrap();

    assert!(orchestrator.schedules().await.is_empty(), "宛先の消えた予定は残さない（Spec 07 から）");
    assert_eq!(goal_of(&orchestrator, &goal.id).await.owner, owner(), "owner は残す");
    assert_eq!(goal_of(&orchestrator, &goal.id).await.status, GoalStatus::Active, "状態も変えない");
    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(in_minutes(2)).await;
    assert!(fired(&drain(&mut rx).await).is_empty());
    // 担当が居ない間は結び付けられない。
    assert_eq!(
        orchestrator.create_schedule(owner(), "続き".into(), once, bound(&goal)).await.unwrap_err().code(),
        "AGENT_NOT_FOUND"
    );
    assert_eq!(
        orchestrator.create_schedule(other(), "続き".into(), once, bound(&goal)).await.unwrap_err().code(),
        "INVALID_SCHEDULE"
    );
    // 担当を選び直せば結び付けられる。
    let mut next = draft(None);
    next.owner = other();
    orchestrator.update_goal(&goal.id, next).await.unwrap();
    orchestrator.create_schedule(other(), "続き".into(), once, bound(&goal)).await.unwrap();
}

// ───────────────────────── 期限 ─────────────────────────

/// 期限は tick ごとに見る。発火を待たずに止まり、知らせを 1 行出す。
#[tokio::test]
async fn the_deadline_stops_the_goal_on_the_next_tick() {
    let dir = TempDir::new("deadline");
    let orchestrator = setup(&dir).await;
    let mut with_deadline = draft(None);
    with_deadline.deadline_ms = Some(in_minutes(30).timestamp_millis() as u64);
    let goal = orchestrator.create_goal(with_deadline).await.unwrap();
    let paused = {
        let mut d = draft(None);
        d.title = "保留中".into();
        d.deadline_ms = Some(in_minutes(30).timestamp_millis() as u64);
        orchestrator.create_goal(d).await.unwrap()
    };
    orchestrator.pause_goal(&paused.id).await.unwrap();
    // 予定は 1 つも無い。

    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(in_minutes(29)).await;
    assert!(notices(&drain(&mut rx).await, "止めました").is_empty(), "期限の前は何も起きない");
    assert_eq!(goal_of(&orchestrator, &goal.id).await.status, GoalStatus::Active);

    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(in_minutes(31)).await;
    orchestrator.run_schedule_tick(in_minutes(32)).await;
    let sent = drain(&mut rx).await;
    let deadline = GoalStatus::Stopped { reason: StopReason::Deadline };
    assert_eq!(goal_of(&orchestrator, &goal.id).await.status, deadline);
    assert_eq!(goal_of(&orchestrator, &paused.id).await.status, deadline, "一時停止中でも期限は来る");
    let told = notices(&sent, "期限を過ぎました");
    assert_eq!(told.len(), 2, "目標ごとに 1 行・tick を重ねても増えない: {sent:?}");
    assert!(told.iter().any(|m| m.content == "目標「移行」を止めました（期限を過ぎました）"));

    // （期限を直さない再開を断ることは `src/goal.rs` の単体が持つ — ここの tick は先の時刻を渡しているので、
    // 実時計を読む再開の検査とは時刻が合わない。）
    // 再起動の後も止まったまま。
    drop(orchestrator);
    let orchestrator = boot(&dir).await;
    assert!(orchestrator.goals().await.iter().all(|g| g.status == deadline));
}

// ───────────────────────── 完了の検査 ─────────────────────────

async fn approve(orchestrator: &Orchestrator, probe: &ScheduleProbe) {
    let approvals = Arc::new(Approvals::default());
    let key = probe.approval_key(&orchestrator.village_id().await);
    approvals.allowed.lock().unwrap().push(key);
    orchestrator
        .set_probe_approvals(approvals as Arc<dyn ProbeApprovals>)
        .await;
}

/// 完了の検査が一致したら達成。**天井に達した発火でも、検査が先**。
#[tokio::test]
async fn a_matching_done_check_achieves_the_goal_even_at_the_ceiling() {
    let dir = TempDir::new("check");
    let orchestrator = setup(&dir).await;
    let check = echo_probe("DONE", "DONE");
    approve(&orchestrator, &check).await;
    let mut d = draft(Some(1));
    d.done_check = Some(check);
    let goal = orchestrator.create_goal(d).await.unwrap();
    orchestrator
        .create_schedule(owner(), "続き".into(), Recurrence::Interval { every_minutes: 10 }, bound(&goal))
        .await
        .unwrap();

    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(in_minutes(11)).await;
    let done = wait_for(&orchestrator, &goal.id, "達成になる", |g| !g.status.is_open()).await;
    assert_eq!(done.status, GoalStatus::Achieved { by: AchievedBy::Check });
    assert_eq!(done.spent, 1);
    let sent = drain(&mut rx).await;
    assert_eq!(
        notices(&sent, "目標「移行」").iter().map(|m| m.content.as_str()).collect::<Vec<_>>(),
        vec!["目標「移行」を達成しました（完了の検査が一致しました）"],
        "{sent:?}"
    );
    // 直近の検査の結末が、画面の一覧のために残る（プロセス寿命）。
    let reports = orchestrator.goal_check_reports().await;
    assert_eq!(reports.get(&goal.id).map(|r| r.outcome.as_str()), Some("match"), "{reports:?}");
}

/// 一致しない検査・承認の無い検査では達成にならない（承認が無ければコマンドは走らない）。
#[tokio::test]
async fn a_done_check_that_does_not_match_or_is_unapproved_changes_nothing() {
    let dir = TempDir::new("nocheck");
    let orchestrator = setup(&dir).await;
    let no_match = echo_probe("NOT-YET", "DONE");
    approve(&orchestrator, &no_match).await;
    let mut a = draft(Some(2_000_000));
    a.title = "不一致".into();
    a.done_check = Some(no_match);
    let a = orchestrator.create_goal(a).await.unwrap();
    // 承認していない検査（合図は一致する）。
    let mut b = draft(Some(2_000_000));
    b.title = "未承認".into();
    b.owner = other();
    b.done_check = Some(echo_probe("DONE", "DONE"));
    let b = orchestrator.create_goal(b).await.unwrap();
    let every = Recurrence::Interval { every_minutes: 10 };
    orchestrator.create_schedule(owner(), "続き".into(), every, bound(&a)).await.unwrap();
    orchestrator.create_schedule(other(), "続き".into(), every, bound(&b)).await.unwrap();

    let mut rx = orchestrator.subscribe();
    orchestrator.run_schedule_tick(in_minutes(11)).await;
    assert_eq!(fired(&drain(&mut rx).await).len(), 2);
    let a = wait_for(&orchestrator, &a.id, "A の精算", |g| g.spent > 0).await;
    let b = wait_for(&orchestrator, &b.id, "B の精算", |g| g.spent > 0).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(goal_of(&orchestrator, &a.id).await.status, GoalStatus::Active, "{a:?}");
    assert_eq!(goal_of(&orchestrator, &b.id).await.status, GoalStatus::Active, "{b:?}");
}

/// この版が知らない先頭の欄と、目標の案の中の知らない欄は、目標を保存しても消えない
/// （Spec 93 P1。所有者はメモリなので、起動で読んで保存のたびに書き戻す）。
#[tokio::test]
async fn top_level_fields_this_version_does_not_know_survive_every_save() {
    let dir = TempDir::new("unknown-top");
    let path = dir.0.join("goals.json");
    let read = || -> serde_json::Value { serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap() };
    let suggestions = serde_json::json!([{
        "id": "s-1", "agentId": "agent_01", "title": "連載", "objective": "目的", "doneWhen": "条件",
        "sessionId": "s", "suggestedAtMs": 1, "replaced": 0, "later": { "x": [1, null] },
    }]);
    std::fs::write(
        &path,
        serde_json::json!({ "schemaVersion": 1, "suggestions": suggestions, "goals": [], "future": true }).to_string(),
    )
    .unwrap();
    let orchestrator = setup(&dir).await;

    let goal = orchestrator.create_goal(draft(None)).await.unwrap();
    for step in ["作成", "一時停止", "削除"] {
        match step {
            "一時停止" => drop(orchestrator.pause_goal(&goal.id).await.unwrap()),
            "削除" => assert_eq!(orchestrator.delete_goal(&goal.id).await.unwrap(), 0),
            _ => {}
        }
        let json = read();
        assert_eq!(json["suggestions"], suggestions, "{step}の後");
        assert_eq!(json["future"], true, "{step}の後");
        assert_eq!(json["schemaVersion"], 1, "{step}の後");
    }
    assert_eq!(read()["goals"], serde_json::json!([]));

    // 再起動をまたいでも残る。
    drop(orchestrator);
    let orchestrator = boot(&dir).await;
    orchestrator.create_goal(draft(None)).await.unwrap();
    assert_eq!(read()["suggestions"], suggestions, "再起動の後の保存");
}

/// 知らない欄が無い村の `goals.json` は、今までと同じ 2 欄だけ。
#[tokio::test]
async fn a_goals_file_without_unknown_fields_keeps_its_shape() {
    let dir = TempDir::new("known-top");
    let orchestrator = setup(&dir).await;
    orchestrator.create_goal(draft(None)).await.unwrap();
    let text = std::fs::read_to_string(dir.0.join("goals.json")).unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json.as_object().unwrap().keys().collect::<Vec<_>>(), ["schemaVersion", "goals"]);
    assert!(text.starts_with("{\n  \"schemaVersion\": 1,\n  \"goals\": [\n"), "{text}");
}
