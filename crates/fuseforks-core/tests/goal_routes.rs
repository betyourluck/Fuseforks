//! 目標の精算が、因果の全部を数えること（Spec 92 P2・契約 10・11）。
//!
//! 精算は「その発火の財布を誰も持たなくなったとき」に走る。根のターンの終わりではない。
//! ここでは経路ごとに、**子のターンが使った分まで目標の累計に入る**ことを数で確かめる
//! （台本のバックエンドは 1 回の呼び出しで必ず実効 18 トークンを使う = 入力 10 + 出力 2 × 4）。
//!
//! 経路: ask / 波 / 転送 / 後判定の再依頼 / 打ち切り / 失敗 / 承認の続行 / 計画の承認 / 取り置き。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use fuseforks_core::goal::{Goal, GoalDraft, GoalStatus};
use fuseforks_core::llm::{
    ChatRequest, ChatResponse, Finish, LlmBackend, LlmError, Role, ToolCall, Usage,
};
use fuseforks_core::model::{AgentId, AgentSpec, ModelTemplate};
use fuseforks_core::orchestrator::ProbeApprovals;
use fuseforks_core::plan::{PlanTaskInput, PlanWaveState};
use fuseforks_core::schedule::{Acceptance, Recurrence, ScheduleOptions};
use fuseforks_core::schedule_probe::{PROBE_TIMEOUT_DEFAULT, ScheduleProbe};
use fuseforks_core::tools::run::RunTool;
use fuseforks_core::{
    ConfigStore, FixedBackendFactory, InMemorySecretStore, Orchestrator, OrchestratorConfig,
};

/// 1 回の呼び出しの実効トークン（入力 10 + 出力 2 × 4）。
const CALL: u64 = 18;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "fuseforks-goal-routes-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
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

struct AllowAll;

impl ProbeApprovals for AllowAll {
    fn is_approved(&self, _key: &str) -> bool {
        true
    }
}

fn response(text: &str, tool_calls: Vec<ToolCall>) -> ChatResponse {
    ChatResponse {
        text: Some(text.to_owned()),
        finish: if tool_calls.is_empty() { Finish::Stop } else { Finish::ToolUse },
        tool_calls,
        usage: Usage {
            prompt: 10,
            completion: 2,
            cache_read: 0,
            cache_write: 0,
            cache_write_1h: 0,
            reasoning: 0,
        },
        grounding: Default::default(),
        reasoning_summary: Vec::new(),
        replay: None,
    }
}

fn call(name: &str, args: serde_json::Value) -> Vec<ToolCall> {
    vec![ToolCall {
        id: "call_1".into(),
        name: name.to_owned(),
        args,
        extra: None,
    }]
}

/// 根のターン（予定の発火を受けた個体）が何をするか。子のターンはどの台本でも本文で答えるだけ。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Script {
    /// 本文で答える。
    Plain,
    /// 提示された `ask_*` を 1 回呼び、結果を受け取ったら終える。
    Ask,
    /// `plan` で接続先の全員へ撒き、束ねを受け取ったら終える。
    Plan,
    /// 提示された `transfer_to_*` を呼ぶ。
    Transfer,
    /// `run` で未承認のコマンドを呼ぶ（承認待ちで止まる）。
    Run,
    /// 必ず失敗する。
    Fail,
}

struct Scripted {
    script: Script,
    /// 立っている間、呼び出しは返らない（走っている最中を作る）。
    hold: AtomicBool,
    entered: tokio::sync::Notify,
}

impl Scripted {
    fn new(script: Script) -> Arc<Self> {
        Arc::new(Self {
            script,
            hold: AtomicBool::new(false),
            entered: tokio::sync::Notify::new(),
        })
    }

    fn holding(script: Script) -> Arc<Self> {
        let backend = Self::new(script);
        backend.hold.store(true, Ordering::SeqCst);
        backend
    }

    fn release(&self) {
        self.hold.store(false, Ordering::SeqCst);
    }
}

#[async_trait::async_trait]
impl LlmBackend for Scripted {
    fn name(&self) -> &str {
        "scripted"
    }

    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        self.entered.notify_one();
        while self.hold.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let answered = req.messages.iter().any(|m| m.role == Role::Tool);
        let last_user = req
            .messages
            .iter()
            .rev()
            .find(|m| m.role == Role::User)
            .map(|m| m.content.clone())
            .unwrap_or_default();
        // 予定の発火を受けたターンだけが台本どおりに動く（子のターン・束ねのターン・続行は本文で終える）。
        let is_fire = last_user.contains("【定期実行");
        let tool = |prefix: &str| req.tools.iter().find(|t| t.name.starts_with(prefix)).map(|t| t.name.clone());
        if !is_fire || answered {
            return Ok(response("終わりました", Vec::new()));
        }
        match self.script {
            Script::Plain => {}
            Script::Fail => return Err(LlmError::Config("台本の失敗".into())),
            Script::Ask => {
                if let Some(name) = tool("ask_") {
                    return Ok(response("", call(&name, serde_json::json!({ "message": "調べてください" }))));
                }
            }
            Script::Transfer => {
                if let Some(name) = tool("transfer_to_") {
                    return Ok(response("", call(&name, serde_json::json!({ "message": "代わりに答えて" }))));
                }
            }
            Script::Plan => {
                if req.tools.iter().any(|t| t.name == "plan") {
                    let tasks: Vec<serde_json::Value> = req
                        .tools
                        .iter()
                        .filter_map(|t| t.name.strip_prefix("ask_"))
                        .map(|to| serde_json::json!({ "to": to, "message": "調べてください" }))
                        .collect();
                    return Ok(response("", call("plan", serde_json::json!({ "tasks": tasks }))));
                }
            }
            Script::Run => {
                if req.tools.iter().any(|t| t.name == "run") {
                    return Ok(response(
                        "",
                        call("run", serde_json::json!({ "command": "git", "args": ["status"] })),
                    ));
                }
            }
        }
        Ok(response("終わりました", Vec::new()))
    }
}

fn owner() -> AgentId {
    AgentId::from("agent_01")
}

async fn boot(dir: &TempDir, backend: Arc<Scripted>) -> Orchestrator {
    let orchestrator = Orchestrator::bootstrap(
        ConfigStore::new(&dir.0),
        Arc::new(FixedBackendFactory::new(backend as Arc<dyn LlmBackend>)),
        Arc::new(InMemorySecretStore::new()),
        OrchestratorConfig {
            schedule_interval: Duration::from_secs(3600),
            ..OrchestratorConfig::default()
        },
    )
    .await
    .expect("bootstrap できること");
    orchestrator
        .set_language(fuseforks_core::world::Language::Ja)
        .await
        .unwrap();
    orchestrator
        .upsert_template(ModelTemplate::new("tpl", "既定", "mock-model"))
        .await
        .unwrap();
    orchestrator
        .register_tool(Arc::new(RunTool::new(ConfigStore::new(&dir.0))))
        .await;
    orchestrator
        .set_probe_approvals(Arc::new(AllowAll) as Arc<dyn ProbeApprovals>)
        .await;
    // 村のトークン制限は外す（目標の側の数え方だけを見る）。
    orchestrator.set_token_budget(None).await.unwrap();
    orchestrator
}

/// 担当（agent_01）と、`workers` 体のワーカー。担当はワーカー全員へ線を持つ。
async fn village(
    dir: &TempDir,
    backend: Arc<Scripted>,
    workers: usize,
    tune: impl FnOnce(&mut AgentSpec),
) -> Orchestrator {
    let orchestrator = boot(dir, backend).await;
    let mut ids = Vec::new();
    for n in 0..workers {
        let id = AgentId::from(format!("agent_{:02}", n + 2));
        orchestrator
            .create_agent(AgentSpec::new(id.clone(), format!("ワーカー{}", n + 1), "tpl"))
            .await
            .unwrap();
        orchestrator.start_agent(&id).await.unwrap();
        ids.push(id);
    }
    let mut spec = AgentSpec::new(owner(), "担当", "tpl");
    spec.connected_agents = ids;
    spec.work_dir = Some(dir.0.to_string_lossy().into_owned());
    tune(&mut spec);
    orchestrator.create_agent(spec).await.unwrap();
    orchestrator.start_agent(&owner()).await.unwrap();
    orchestrator
}

async fn goal(orchestrator: &Orchestrator, ceiling: Option<u64>) -> Goal {
    orchestrator
        .create_goal(GoalDraft {
            title: "移行".into(),
            objective: "旧 API の呼び出しを 0 にする".into(),
            owner: owner(),
            token_ceiling: ceiling,
            deadline_ms: None,
            done_check: None,
        })
        .await
        .unwrap()
}

async fn bind(orchestrator: &Orchestrator, goal: &Goal, options: ScheduleOptions) {
    orchestrator
        .create_schedule(
            owner(),
            "続きを進めて".into(),
            Recurrence::Interval { every_minutes: 10 },
            ScheduleOptions {
                goal_id: Some(goal.id.clone()),
                ..options
            },
        )
        .await
        .unwrap();
}

async fn fire(orchestrator: &Orchestrator) {
    orchestrator
        .run_schedule_tick(chrono::Local::now() + chrono::TimeDelta::minutes(11))
        .await;
}

async fn spent(orchestrator: &Orchestrator, id: &str) -> u64 {
    orchestrator.goals().await.into_iter().find(|g| g.id == id).unwrap().spent
}

/// 累計が `expected` になり、取り置きが戻るまで待つ。その後もう少し待って、増えも減りもしないことを見る。
async fn settles_at(orchestrator: &Orchestrator, id: &str, expected: u64) {
    for _ in 0..300 {
        if spent(orchestrator, id).await == expected && orchestrator.goal_reservations().await.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(spent(orchestrator, id).await, expected, "目標の累計");
    assert!(
        orchestrator.goal_reservations().await.is_empty(),
        "取り置きが戻る: {:?}",
        orchestrator.goal_reservations().await
    );
}

#[tokio::test]
async fn a_plain_fire_counts_its_one_call() {
    let dir = TempDir::new("plain");
    let orchestrator = village(&dir, Scripted::new(Script::Plain), 0, |_| {}).await;
    let goal = goal(&orchestrator, None).await;
    bind(&orchestrator, &goal, ScheduleOptions::default()).await;
    fire(&orchestrator).await;
    settles_at(&orchestrator, &goal.id, CALL).await;
}

/// ask: 担当 2 回（依頼・受け取り）+ 相手 1 回。
#[tokio::test]
async fn an_ask_counts_the_callee_too() {
    let dir = TempDir::new("ask");
    let orchestrator = village(&dir, Scripted::new(Script::Ask), 1, |_| {}).await;
    let goal = goal(&orchestrator, None).await;
    bind(&orchestrator, &goal, ScheduleOptions::default()).await;
    fire(&orchestrator).await;
    settles_at(&orchestrator, &goal.id, CALL * 3).await;
}

/// 波: 担当 2 回 + ワーカー 2 体。
#[tokio::test]
async fn a_wave_counts_every_worker() {
    let dir = TempDir::new("wave");
    let orchestrator = village(&dir, Scripted::new(Script::Plan), 2, |_| {}).await;
    let goal = goal(&orchestrator, None).await;
    bind(&orchestrator, &goal, ScheduleOptions::default()).await;
    fire(&orchestrator).await;
    settles_at(&orchestrator, &goal.id, CALL * 4).await;
}

/// 転送: 根のターンは転送した時点で終わる。転送先が終わるまで精算しない。
#[tokio::test]
async fn a_transfer_is_settled_after_the_receiver_finishes() {
    let dir = TempDir::new("transfer");
    let orchestrator = village(&dir, Scripted::new(Script::Transfer), 1, |_| {}).await;
    let goal = goal(&orchestrator, None).await;
    bind(&orchestrator, &goal, ScheduleOptions::default()).await;
    fire(&orchestrator).await;
    settles_at(&orchestrator, &goal.id, CALL * 2).await;
}

/// 後判定の再依頼: 2 回の試行が同じ財布を使い、最後の試行の後に 1 回だけ精算する。
#[tokio::test]
async fn acceptance_retries_are_settled_once_after_the_last_attempt() {
    let dir = TempDir::new("acceptance");
    let orchestrator = village(&dir, Scripted::new(Script::Plain), 0, |_| {}).await;
    let goal = goal(&orchestrator, None).await;
    let (command, args) = if cfg!(windows) {
        ("cmd".to_owned(), vec!["/C".to_owned(), "echo NOT-YET".to_owned()])
    } else {
        ("sh".to_owned(), vec!["-c".to_owned(), "echo NOT-YET".to_owned()])
    };
    bind(
        &orchestrator,
        &goal,
        ScheduleOptions {
            acceptance: Some(Acceptance {
                probe: ScheduleProbe {
                    command,
                    args,
                    expect: "DONE".into(),
                    timeout_secs: PROBE_TIMEOUT_DEFAULT,
                    cwd: None,
                },
                max_attempts: 2,
            }),
            ..ScheduleOptions::default()
        },
    )
    .await;
    fire(&orchestrator).await;
    settles_at(&orchestrator, &goal.id, CALL * 2).await;
}

/// 失敗で終わったターン: 1 トークンも使っていないので累計は増えないが、取り置きは戻る。
#[tokio::test]
async fn a_failed_turn_gives_the_reservation_back() {
    let dir = TempDir::new("fail");
    let orchestrator = village(&dir, Scripted::new(Script::Fail), 0, |_| {}).await;
    let goal = goal(&orchestrator, Some(1_000)).await;
    bind(&orchestrator, &goal, ScheduleOptions::default()).await;
    fire(&orchestrator).await;
    settles_at(&orchestrator, &goal.id, 0).await;
    assert_eq!(orchestrator.goals().await[0].status, GoalStatus::Active);
}

/// 走っている間は、決めた天井の分を目標から取り置く。その間、同じ目標の別の予定は発火せず消化もしない。
/// 打ち切りで終わったターンでも、取り置きは戻る。
#[tokio::test]
async fn a_running_fire_reserves_what_is_left_and_an_interrupt_gives_it_back() {
    let dir = TempDir::new("reserve");
    let backend = Scripted::holding(Script::Plain);
    let orchestrator = village(&dir, backend.clone(), 0, |_| {}).await;
    let goal = goal(&orchestrator, Some(1_000)).await;
    bind(&orchestrator, &goal, ScheduleOptions::default()).await;

    fire(&orchestrator).await;
    backend.entered.notified().await;
    assert_eq!(
        orchestrator.goal_reservations().await.get(&goal.id).copied(),
        Some(1_000),
        "残りの全部を取り置く（村の天井なし・目標の残り 1,000）"
    );
    // 同じ目標の 2 つ目の予定。残りが無いので門で止まり、**消化しない**（精算を待つ）。
    orchestrator
        .create_schedule(
            owner(),
            "2 つ目".into(),
            Recurrence::Interval { every_minutes: 10 },
            ScheduleOptions { goal_id: Some(goal.id.clone()), ..ScheduleOptions::default() },
        )
        .await
        .unwrap();
    fire(&orchestrator).await;
    let second = orchestrator
        .schedules()
        .await
        .into_iter()
        .find(|t| t.message == "2 つ目")
        .unwrap();
    assert_eq!(second.last_consumed_due_ms, None, "取り置きで止めた予定は消化しない");

    orchestrator.interrupt_turn(&owner()).await;
    backend.release();
    for _ in 0..300 {
        if orchestrator.goal_reservations().await.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(orchestrator.goal_reservations().await.is_empty(), "打ち切りの後に取り置きが戻る");
    let after = orchestrator.goals().await.remove(0);
    assert_eq!(after.status, GoalStatus::Active);
    assert!(after.spent < 1_000, "{after:?}");
}

/// 承認の続行（Spec 56 / 72）は新しい財布を作る。止まったターンが数えていた目標に、続きも数える。
#[tokio::test]
async fn resuming_after_an_approval_counts_toward_the_same_goal() {
    let dir = TempDir::new("resume");
    let orchestrator = village(&dir, Scripted::new(Script::Run), 0, |spec| {
        spec.enabled_tools = Some(vec!["run".into()]);
    })
    .await;
    let goal = goal(&orchestrator, None).await;
    bind(&orchestrator, &goal, ScheduleOptions::default()).await;

    fire(&orchestrator).await;
    // 承認待ちで止まったターン（1 回）。
    settles_at(&orchestrator, &goal.id, CALL).await;

    orchestrator.resume_after_approval(&owner()).await.unwrap();
    // 続行のターン（1 回）も同じ目標へ。
    settles_at(&orchestrator, &goal.id, CALL * 2).await;
}

/// 続きの根は目標の門で止めない（人が押した操作）。目標を一時停止した後でも続行は走り、同じ目標に数える。
#[tokio::test]
async fn resuming_is_not_gated_by_a_paused_goal() {
    let dir = TempDir::new("resume-paused");
    let orchestrator = village(&dir, Scripted::new(Script::Run), 0, |spec| {
        spec.enabled_tools = Some(vec!["run".into()]);
    })
    .await;
    let goal = goal(&orchestrator, Some(1_000)).await;
    bind(&orchestrator, &goal, ScheduleOptions::default()).await;
    fire(&orchestrator).await;
    settles_at(&orchestrator, &goal.id, CALL).await;

    orchestrator.pause_goal(&goal.id).await.unwrap();
    orchestrator.resume_after_approval(&owner()).await.unwrap();
    settles_at(&orchestrator, &goal.id, CALL * 2).await;
    assert_eq!(orchestrator.goals().await[0].status, GoalStatus::Paused, "続行は目標の状態を変えない");
}

/// 計画の承認（Spec 43）も新しい財布を作る。提示したターンが数えていた目標に、波と束ねのターンも数える。
#[tokio::test]
async fn an_approved_plan_counts_toward_the_same_goal() {
    let dir = TempDir::new("plan-approval");
    let orchestrator = village(&dir, Scripted::new(Script::Plan), 2, |spec| {
        spec.plan_review = true;
    })
    .await;
    let goal = goal(&orchestrator, None).await;
    bind(&orchestrator, &goal, ScheduleOptions::default()).await;

    fire(&orchestrator).await;
    // 提示で終わったターン（`plan` を呼ぶ 1 回 + 「提案した」を受けて終える 1 回）。
    settles_at(&orchestrator, &goal.id, CALL * 2).await;
    let waves = orchestrator.list_plan_waves().await;
    assert_eq!(waves.len(), 1);
    assert_eq!(waves[0].state, PlanWaveState::Pending);

    orchestrator
        .dispatch_plan_wave(
            waves[0].plan_id,
            waves[0]
                .tasks
                .iter()
                .map(|task| PlanTaskInput {
                    to: task.to.clone(),
                    message: "調べてください".into(),
                })
                .collect(),
            None,
        )
        .await
        .expect("承認できること");
    // 承認の後: ワーカー 2 体 + 束ねを受けた担当のターン 1 回。提示の 2 回に足される。
    settles_at(&orchestrator, &goal.id, CALL * 5).await;
}

/// 目標の残りが村の天井より小さければ、その発火の財布は目標の残りで頭打ちになる。
/// 1 回目の発火は、残りが次の 1 回ぶんの予約に満たなくなった所で止まる（Spec 38 の `reserve_short`）。
/// 2 回目の発火で残りを使い切り、精算で目標が止まる。
#[tokio::test]
async fn the_goal_ceiling_bounds_each_fire_and_stops_the_goal_when_used_up() {
    let dir = TempDir::new("bound");
    let orchestrator = village(&dir, Scripted::new(Script::Ask), 1, |_| {}).await;
    orchestrator.set_token_budget(Some(1_000_000)).await.unwrap();
    let goal = goal(&orchestrator, Some(CALL * 2)).await;
    bind(&orchestrator, &goal, ScheduleOptions::default()).await;

    fire(&orchestrator).await;
    // 村の天井（100 万）ではなく目標の残り（36）が財布になる。担当の 1 回で 18 を使い、
    // 相手の呼び出しは予約が取れずに走らない。
    settles_at(&orchestrator, &goal.id, CALL).await;
    assert_eq!(orchestrator.goals().await[0].status, GoalStatus::Active);

    orchestrator
        .run_schedule_tick(chrono::Local::now() + chrono::TimeDelta::minutes(22))
        .await;
    for _ in 0..300 {
        if !orchestrator.goals().await[0].status.is_open() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let after = orchestrator.goals().await.remove(0);
    assert_eq!(
        after.status,
        GoalStatus::Stopped { reason: fuseforks_core::goal::StopReason::Budget },
        "{after:?}"
    );
    assert_eq!(after.spent, CALL * 2, "累計は天井を越えない");
}
