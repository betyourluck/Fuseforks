//! `bake` の結合テスト（Spec 65 P2・`container_contract` 1〜9）。
//!
//! 元の村は**本物の保存の経路で作る** — `Orchestrator::bootstrap` → テンプレート・個体を登録 →
//! `ConfigStore` の書き込み口で個体別のファイル、`save_schedules` で予定、`ApprovalStore::approve` で
//! 承認。`world.json` を手で書くと、欄の名前を写し間違えたときに「読めない村」を作る。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fuseforks_core::command::{CommandPolicy, PendingCommand};
use fuseforks_core::config_store::{GoalsFile, SuggestionRows};
use fuseforks_core::model::{AgentId, AgentSpec, ConfigFileKind, CredentialSource, ModelTemplate, UnknownFields};
use fuseforks_core::orchestrator::ProbeApprovals;
use fuseforks_core::schedule::{Acceptance, Recurrence, ScheduledTask, Weekday};
use fuseforks_core::schedule_probe::{ScheduleProbe, SessionMode};
use fuseforks_core::secret::SecretStore;
use fuseforks_core::{
    ConfigStore, FixedBackendFactory, InMemorySecretStore, Orchestrator, OrchestratorConfig,
};
use fuseforks_host::bake::{bake, BakeError, BakeManifest, BakeRequest, PathMap};
use fuseforks_host::probe_approvals::ApprovalStore;
use fuseforks_host::{HostPaths, VillageLock};

struct TempDir(PathBuf);

/// 一時フォルダの通し番号。**時刻だけで名前を作らない** — 並列に走るテストが同じ札（`src` / `out`）で
/// 同じナノ秒を引くと 1 つのフォルダを共有し、6 回に 1 回ほど落ちた（Windows の時刻の分解能は 100 ns）。
static NEXT_DIR: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl TempDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "fuseforks-bake-{tag}-{}-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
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

const WORK: &str = "D:\\Github\\Outcasts-MathLab";
const RAG: &str = "D:\\ManualeRAG";

fn id(raw: &str) -> AgentId {
    AgentId::from(raw)
}

fn probe(command: &str, cwd: Option<&str>) -> ScheduleProbe {
    ScheduleProbe {
        command: command.to_owned(),
        args: vec!["check.py".to_owned()],
        expect: "ok".to_owned(),
        timeout_secs: 10,
        cwd: cwd.map(str::to_owned),
    }
}

fn task(task_id: &str, probe_cwd: Option<&str>) -> ScheduledTask {
    ScheduledTask {
        id: task_id.to_owned(),
        to: id("agent_1"),
        message: "見張って".to_owned(),
        recurrence: Recurrence::Weekly {
            weekday: Weekday::Tue,
            hour: 16,
            minute: 38,
        },
        created_at_ms: 0,
        last_consumed_due_ms: Some(1_000),
        enabled: true,
        probe: Some(probe("python", probe_cwd)),
        session_mode: SessionMode::Continue,
        summarize_after: false,
        acceptance: Some(Acceptance {
            probe: probe("pytest", probe_cwd),
            max_attempts: 2,
        }),
        auto_approve_plans: false,
        goal_id: None,
    }
}

/// 元の村（GUI の data_dir）を作る。個体 `agent_1` は Windows の作業フォルダと rag の宣言を持つ。
async fn make_source(dir: &Path) -> String {
    let workspace = HostPaths::new(dir).workspace();
    let store = ConfigStore::new(&workspace);
    let secrets = InMemorySecretStore::new();
    secrets.set("stub", "setup-only").unwrap();
    secrets.set("spare", "setup-only").unwrap();
    let orchestrator = Orchestrator::bootstrap(
        store.clone(),
        Arc::new(FixedBackendFactory::echo("[echo]")),
        Arc::new(secrets),
        OrchestratorConfig {
            run_schedules: false,
            offer_next_steps: false,
            offer_goal_suggestions: false,
            ..OrchestratorConfig::default()
        },
    )
    .await
    .unwrap();
    let mut template = ModelTemplate::new("stub", "スタブ", "stub-model");
    template.credential = CredentialSource::Keyring;
    orchestrator.upsert_template(template).await.unwrap();
    // 個体が使わないテンプレート（--env-out は書き出さない — Spec 66 D3）。
    let mut spare = ModelTemplate::new("spare", "予備", "spare-model");
    spare.credential = CredentialSource::Keyring;
    orchestrator.upsert_template(spare).await.unwrap();
    let mut spec = AgentSpec::new(id("agent_1"), "窓口", "stub");
    spec.work_dir = Some(WORK.to_owned());
    spec.rag_sources = vec![RAG.to_owned()];
    orchestrator.create_agent(spec).await.unwrap();
    drop(orchestrator);

    let agent = id("agent_1");
    store
        .write_config(&agent, ConfigFileKind::Soul, "# 窓口\n作業は D:\\Github\\Outcasts-MathLab で行う")
        .await
        .unwrap();
    store
        .write_config(&agent, ConfigFileKind::Memory, "GUI で覚えたこと")
        .await
        .unwrap();
    store
        .write_config(
            &agent,
            ConfigFileKind::Mcp,
            r#"{ "mcpServers": { "outcasts": { "type": "http", "url": "https://outcasts.example/mcp",
                 "headers": { "Authorization": "Bearer ${secret:OUTCASTS}" } } } }"#,
        )
        .await
        .unwrap();
    let policy = CommandPolicy {
        allow: vec!["git status".to_owned(), "git log *".to_owned()],
        ..CommandPolicy::default()
    };
    store
        .write_config(&agent, ConfigFileKind::Run, &serde_json::to_string(&policy).unwrap())
        .await
        .unwrap();
    store
        .save_schedules(&[task("t-cwd", Some(WORK)), task("t-plain", None)])
        .await
        .unwrap();
    let village_id = store.village_id().await.unwrap();
    // 2 件とも人が承認した（前判定・後判定の 4 本）。
    let approvals = ApprovalStore::load(dir);
    for t in [task("t-cwd", Some(WORK)), task("t-plain", None)] {
        for p in [t.probe.as_ref().unwrap(), &t.acceptance.as_ref().unwrap().probe] {
            approvals.approve(p.approval_key(&village_id)).unwrap();
        }
    }
    // 扉の合鍵（写さない）と、写す棚。
    std::fs::write(dir.join("mcp_server.json"), r#"{"enabled":true,"port":39641,"token":"t"}"#).unwrap();
    std::fs::write(dir.join("jev.json"), r#"{"enabled":false}"#).unwrap();
    village_id
}

fn pending(command: &str, args: &[&str]) -> PendingCommand {
    PendingCommand {
        command: command.to_owned(),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        first_requested_at_ms: 1,
        count: 1,
    }
}

fn maps() -> Vec<PathMap> {
    vec![
        PathMap { from: "D:\\Github".to_owned(), to: "/work".to_owned() },
        PathMap { from: WORK.to_owned(), to: "/work/mathlab".to_owned() },
        PathMap { from: RAG.to_owned(), to: "/work/manuale-rag".to_owned() },
    ]
}

fn request(source: &Path, out: &Path, maps: Vec<PathMap>, update: bool) -> BakeRequest {
    BakeRequest {
        source: source.to_path_buf(),
        out: out.to_path_buf(),
        maps,
        update,
        source_time_zone: Some("Asia/Tokyo".to_owned()),
        allow_plaintext_headers: false,
        app_version: "test".to_owned(),
        env_out: None,
    }
}

/// 初回: パスの欄を最長一致で置き換え、承認を運び、Memory を seed し、扉の合鍵は写さない。
#[tokio::test]
async fn an_initial_bake_maps_paths_carries_approvals_and_skips_the_door() {
    let src = TempDir::new("src");
    let village_id = make_source(&src.0).await;
    let out_dir = TempDir::new("out");
    let out = out_dir.0.join("copy");

    let report = bake(&request(&src.0, &out, maps(), false), &InMemorySecretStore::new()).await.unwrap();
    assert_eq!(report.mapped_fields, 4, "workDir 1 + ragSources 1 + cwd 2（前判定と後判定）");
    assert_eq!(report.carried_approvals, 4);
    assert_eq!(report.seeded_memories, vec!["agent_1".to_owned()]);

    let out_store = ConfigStore::new(HostPaths::new(&out).workspace());
    let world = out_store.load_world().await.unwrap();
    assert_eq!(world.agents[0].work_dir.as_deref(), Some("/work/mathlab"), "最長一致");
    assert_eq!(world.agents[0].rag_sources, vec!["/work/manuale-rag".to_owned()]);
    // 置き換えた欄以外は値として等しい（契約 4）。
    let mut original = ConfigStore::new(HostPaths::new(&src.0).workspace()).load_world().await.unwrap();
    original.agents[0].work_dir = world.agents[0].work_dir.clone();
    original.agents[0].rag_sources = world.agents[0].rag_sources.clone();
    assert_eq!(
        serde_json::to_value(&original).unwrap(),
        serde_json::to_value(&world).unwrap()
    );

    let tasks = out_store.load_schedules().await.unwrap().tasks;
    let cwd_task = tasks.iter().find(|t| t.id == "t-cwd").unwrap();
    assert_eq!(cwd_task.probe.as_ref().unwrap().cwd.as_deref(), Some("/work/mathlab"));
    assert!(tasks.iter().all(|t| t.last_consumed_due_ms.is_none()), "初回は消化の記録を捨てる");

    // 承認は置き換えた後の鍵で運ばれ、同じ村の識別子のまま。
    let carried = ApprovalStore::load(&out);
    for t in &tasks {
        for p in [t.probe.as_ref().unwrap(), &t.acceptance.as_ref().unwrap().probe] {
            assert!(carried.is_approved(&p.approval_key(&village_id)), "{}", t.id);
        }
    }
    assert_eq!(out_store.read_village_id().await.as_deref(), Some(village_id.as_str()));

    assert!(!out.join("mcp_server.json").exists(), "扉の合鍵は写さない");
    assert!(out.join("jev.json").is_file());
    assert!(!HostPaths::new(&out).workspace().join("sessions.redb").exists(), "会話は写さない");
    let manifest: BakeManifest =
        serde_json::from_str(&std::fs::read_to_string(out.join("bake.json")).unwrap()).unwrap();
    assert_eq!(manifest.source_time_zone, "Asia/Tokyo");
    assert_eq!(manifest.source_village_id, village_id);
    assert_eq!(manifest.maps, maps());
    // Soul.md の Windows パスは書き換えず、警告で名指しする。
    let construct = std::fs::read_to_string(
        HostPaths::new(&out).workspace().join("agents/agent_1/Soul.md"),
    )
    .unwrap();
    assert!(construct.contains(WORK));
    assert!(
        report.warnings.iter().any(|w| w.code == "FREE_TEXT_WINDOWS_PATH" && w.message.contains("Soul.md")),
        "{:?}",
        report.warnings
    );
}

/// 置き換えなかったパスが 1 つでもあれば止め、写しを 1 バイトも書かない（契約 3）。
#[tokio::test]
async fn an_unmapped_path_stops_without_writing() {
    let src = TempDir::new("src");
    make_source(&src.0).await;
    let out_dir = TempDir::new("out");
    let out = out_dir.0.join("copy");
    let only_work = vec![PathMap { from: WORK.to_owned(), to: "/work/mathlab".to_owned() }];
    let err = bake(&request(&src.0, &out, only_work, false), &InMemorySecretStore::new()).await.unwrap_err();
    let BakeError::Unmapped(found) = &err else { panic!("{err}") };
    assert_eq!(found, &vec![format!("agents[agent_1].ragSources[0] = {RAG}")]);
    assert!(!out.exists(), "写し先は作らない");
    assert!(
        std::fs::read_dir(&out_dir.0).unwrap().next().is_none(),
        "一時フォルダも残さない"
    );
}

/// 平文の鍵は止める（10 相当）。`--allow-plaintext-headers` なら通して警告する。
#[tokio::test]
async fn plaintext_headers_stop_unless_allowed() {
    let src = TempDir::new("src");
    make_source(&src.0).await;
    let store = ConfigStore::new(HostPaths::new(&src.0).workspace());
    store
        .write_config(
            &id("agent_1"),
            ConfigFileKind::Mcp,
            r#"{ "mcpServers": { "elyth": { "type": "http", "url": "https://elyth.example/mcp", "enabled": false,
                 "headers": { "Authorization": "Bearer plain-token", "Accept": "application/json" } } } }"#,
        )
        .await
        .unwrap();
    let out_dir = TempDir::new("out");
    let out = out_dir.0.join("copy");
    let err = bake(&request(&src.0, &out, maps(), false), &InMemorySecretStore::new()).await.unwrap_err();
    let BakeError::PlaintextHeaders(found) = &err else { panic!("{err}") };
    assert_eq!(found, &vec!["agents/agent_1/mcp.json: elyth / Authorization".to_owned()], "無効なサーバーも数える");
    assert!(!err.to_string().contains("plain-token"), "値は載せない: {err}");
    assert!(!out.exists());

    let mut allowed = request(&src.0, &out, maps(), false);
    allowed.allow_plaintext_headers = true;
    let report = bake(&allowed, &InMemorySecretStore::new()).await.unwrap();
    assert!(report.warnings.iter().any(|w| w.code == "PLAINTEXT_HEADER_COPIED"));
}

/// stdio の `env` の平文の鍵も止める（2026-10-30 の監査 9）。`headers` と同じ門で、同じ `--allow-plaintext-headers` で通す。
/// `env` は `${secret:…}` を展開しない（契約 7）ので、通すには値を消す（stdio のサーバーはコンテナでは動かない）。
#[tokio::test]
async fn plaintext_env_in_stdio_servers_stops_unless_allowed() {
    let src = TempDir::new("src");
    make_source(&src.0).await;
    let store = ConfigStore::new(HostPaths::new(&src.0).workspace());
    store
        .write_config(
            &id("agent_1"),
            ConfigFileKind::Mcp,
            r#"{ "mcpServers": { "local": { "command": "npx", "args": ["-y", "some-server"], "enabled": false,
                 "env": { "OUTCASTS_API_KEY": "plain-key", "NODE_ENV": "production" } } } }"#,
        )
        .await
        .unwrap();
    let out_dir = TempDir::new("out");
    let out = out_dir.0.join("copy");
    let err = bake(&request(&src.0, &out, maps(), false), &InMemorySecretStore::new()).await.unwrap_err();
    let BakeError::PlaintextHeaders(found) = &err else { panic!("{err}") };
    assert_eq!(
        found,
        &vec!["agents/agent_1/mcp.json: local / env OUTCASTS_API_KEY".to_owned()],
        "鍵らしい名前だけを数え、NODE_ENV は数えない"
    );
    assert!(!err.to_string().contains("plain-key"), "値は載せない: {err}");
    assert!(!out.exists());

    let mut allowed = request(&src.0, &out, maps(), false);
    allowed.allow_plaintext_headers = true;
    let report = bake(&allowed, &InMemorySecretStore::new()).await.unwrap();
    assert!(report.warnings.iter().any(|w| w.code == "PLAINTEXT_HEADER_COPIED"));
}

/// `world.json` の id が名前の規則（英数字・`-`・`_`）の外なら、パスを組む前に止める（2026-10-30 の監査 9）。
/// 旧実装は id をそのまま `agents/<id>` / `judges/<id>` に繋いでおり、`..` を含む id は写しの外へ書けた
/// （個体は設定の読み取りが先に拒んでいたが、判断役は何も見ていなかった）。
#[tokio::test]
async fn unsafe_ids_in_world_json_stop_the_bake_before_any_path_is_built() {
    let src = TempDir::new("src");
    make_source(&src.0).await;
    let store = ConfigStore::new(HostPaths::new(&src.0).workspace());
    let mut world = store.load_world().await.unwrap();
    world.judges.push(fuseforks_core::model::JudgeSpec {
        id: id("../../escape"),
        name: "外へ".to_owned(),
        order: 0,
        enabled: true,
        hide_with_group: None,
        unknown: Default::default(),
    });
    store.save_world(&world).await.unwrap();

    let out_dir = TempDir::new("out");
    let out = out_dir.0.join("copy");
    let err = bake(&request(&src.0, &out, maps(), false), &InMemorySecretStore::new()).await.unwrap_err();
    let BakeError::Io(message) = &err else { panic!("{err}") };
    assert!(message.contains("world.json") && message.contains("../../escape"), "{message}");
    assert!(!out.exists(), "1 バイトも書かない");
}

/// Spec 67 D8 — 写しに OAuth のエントリが入るなら名指しの警告（止めない）。無効なエントリは数えない
/// （無効ならコンテナでも接続しないので、止まる理由が無い）。
#[tokio::test]
async fn oauth_entries_in_the_copy_are_named_but_do_not_stop_the_bake() {
    let src = TempDir::new("src");
    make_source(&src.0).await;
    let store = ConfigStore::new(HostPaths::new(&src.0).workspace());
    store
        .write_config(
            &id("agent_1"),
            ConfigFileKind::Mcp,
            r#"{ "mcpServers": {
                 "tv": { "type": "http", "url": "https://mcp.tradingview.com/mcp", "auth": "oauth" },
                 "off": { "type": "http", "url": "https://other.example/mcp", "auth": "oauth", "enabled": false } } }"#,
        )
        .await
        .unwrap();
    let out_dir = TempDir::new("out");
    let out = out_dir.0.join("copy");
    let report = bake(&request(&src.0, &out, maps(), false), &InMemorySecretStore::new())
        .await
        .expect("止めない");
    let named: Vec<&str> = report
        .warnings
        .iter()
        .filter(|w| w.code == "MCP_OAUTH_IN_COPY")
        .map(|w| w.message.as_str())
        .collect();
    assert_eq!(named.len(), 1, "有効な OAuth のエントリだけ: {named:?}");
    assert!(named[0].contains("tv") && named[0].contains("MCP_OAUTH_HEADLESS"), "{}", named[0]);
    // 行継続の `\` が落ちると文面の途中に字下げの空白が並ぶ（実際に起きた形）。
    assert!(!named[0].contains("  "), "文面に空白の連なりがある: {:?}", named[0]);
}

/// 再 bake: 設計は置き換え、実行（Memory・会話）は触らず、同居は欄ごとに合流する（契約 2）。
#[tokio::test]
async fn an_update_replaces_design_and_keeps_what_grew_in_the_container() {
    let src = TempDir::new("src");
    make_source(&src.0).await;
    let out_dir = TempDir::new("out");
    let out = out_dir.0.join("copy");
    bake(&request(&src.0, &out, maps(), false), &InMemorySecretStore::new()).await.unwrap();

    // コンテナの側で育ったもの。
    let out_ws = HostPaths::new(&out).workspace();
    let out_store = ConfigStore::new(&out_ws);
    let agent = id("agent_1");
    out_store.write_config(&agent, ConfigFileKind::Memory, "コンテナで覚えたこと").await.unwrap();
    std::fs::write(out_ws.join("sessions.redb"), b"container sessions").unwrap();
    let mut tasks = out_store.load_schedules().await.unwrap().tasks;
    for t in &mut tasks {
        t.last_consumed_due_ms = Some(42);
    }
    out_store.save_schedules(&tasks).await.unwrap();
    out_store
        .update_command_policy(&agent, |p| {
            p.allow.push("make test".to_owned()); // 自動承認で書き足された行
            p.pending.push(pending("cargo", &["build"]));
            p.pending.push(pending("git", &["log", "-5"]));
        })
        .await
        .unwrap();

    // GUI の側で直したもの: Soul・予定を 1 件消す。
    let src_store = ConfigStore::new(HostPaths::new(&src.0).workspace());
    src_store.write_config(&agent, ConfigFileKind::Soul, "# 窓口 v2").await.unwrap();
    src_store.save_schedules(&[task("t-plain", None)]).await.unwrap();

    let report = bake(&request(&src.0, &out, Vec::new(), true), &InMemorySecretStore::new()).await.unwrap();
    assert!(report.update);
    assert_eq!(report.maps, maps(), "--map を省けば前回のものを引き継ぐ");

    assert_eq!(
        std::fs::read_to_string(out_ws.join("agents/agent_1/Soul.md")).unwrap(),
        "# 窓口 v2",
        "設計は置き換える"
    );
    assert_eq!(
        std::fs::read_to_string(out_ws.join("agents/agent_1/Memory.md")).unwrap(),
        "コンテナで覚えたこと",
        "Memory は触らない"
    );
    assert!(report.seeded_memories.is_empty());
    assert_eq!(std::fs::read(out_ws.join("sessions.redb")).unwrap(), b"container sessions");

    let tasks = out_store.load_schedules().await.unwrap().tasks;
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].last_consumed_due_ms, Some(42), "消化の記録は id ごとに残す");
    assert!(report.warnings.iter().any(|w| w.code == "CONSUMED_RECORD_DROPPED" && w.message.contains("t-cwd")));

    let policy = out_store.read_command_policy(&agent).await.unwrap();
    assert_eq!(policy.allow, vec!["git status".to_owned(), "git log *".to_owned()], "規則は GUI");
    let pending: Vec<&str> = policy.pending.iter().map(|p| p.command.as_str()).collect();
    assert_eq!(pending, vec!["cargo"], "決着した git log -5 は落ち、未決着の cargo は残る");
    assert!(report.warnings.iter().any(|w| w.code == "ALLOW_LINE_DROPPED" && w.message.contains("make test")));
}

/// 写し先の状態（11 相当）と、元の村のロック（4 相当）。
#[tokio::test]
async fn out_state_and_the_source_lock_stop_the_bake() {
    let src = TempDir::new("src");
    make_source(&src.0).await;
    let out_dir = TempDir::new("out");

    // --update なしで空でない写し先。
    std::fs::write(out_dir.0.join("something"), b"x").unwrap();
    let err = bake(&request(&src.0, &out_dir.0, maps(), false), &InMemorySecretStore::new()).await.unwrap_err();
    assert!(matches!(err, BakeError::OutState(_)), "{err}");
    // --update で bake.json が無い写し先。
    let err = bake(&request(&src.0, &out_dir.0, maps(), true), &InMemorySecretStore::new()).await.unwrap_err();
    assert!(matches!(err, BakeError::OutState(_)), "{err}");

    // GUI が元の村を開いている（ロックを持っている）。
    let _held = VillageLock::acquire(&HostPaths::new(&src.0).workspace()).unwrap();
    let err = bake(&request(&src.0, &out_dir.0.join("copy"), maps(), false), &InMemorySecretStore::new()).await.unwrap_err();
    assert!(matches!(err, BakeError::Lock(_)), "{err}");
}


// ---- Spec 66: --env-out ----

fn with_env(source: &Path, out: &Path, env: &Path, update: bool) -> BakeRequest {
    let mut req = request(source, out, if update { Vec::new() } else { maps() }, update);
    req.env_out = Some(env.to_path_buf());
    req
}

fn store_with(pairs: &[(&str, &str)]) -> InMemorySecretStore {
    let store = InMemorySecretStore::new();
    for (key, value) in pairs {
        store.set(key, value).unwrap();
    }
    store
}

fn active_lines(text: &str) -> Vec<String> {
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(str::to_owned)
        .collect()
}

/// 書き出すのは村が要る鍵だけ（使わないテンプレート・無効な Jev は書かない）。ストアに無い MCP の参照は
/// 印つきコメント。値は単一引用符。扉の合鍵は 32 桁 hex で新しく作る。報告に値は載らない。
#[tokio::test]
async fn env_out_writes_only_what_the_village_needs() {
    let src = TempDir::new("src");
    make_source(&src.0).await;
    let out_dir = TempDir::new("out");
    let out = out_dir.0.join("copy");
    let env = out_dir.0.join("deploy").join(".env");
    let secrets = store_with(&[("stub", "sk-$x#y"), ("spare", "must-not-appear")]);

    let report = bake(&with_env(&src.0, &out, &env, false), &secrets).await.unwrap();
    let text = std::fs::read_to_string(&env).unwrap();
    let active = active_lines(&text);
    assert_eq!(active[0], "TZ='Asia/Tokyo'");
    assert_eq!(active[1], "FUSEFORKS_SECRET_STUB='sk-$x#y'");
    let door = active[2]
        .strip_prefix("FUSEFORKS_SECRET_DOOR_TOKEN='")
        .and_then(|rest| rest.strip_suffix('\''))
        .unwrap();
    assert!(door.len() == 32 && door.chars().all(|c| c.is_ascii_hexdigit()), "{door}");
    assert_eq!(active.len(), 3, "{text}");
    assert!(text.contains("# FUSEFORKS_SECRET_MCP_OUTCASTS=   # bake:"), "{text}");
    assert!(!text.contains("SPARE") && !text.contains("must-not-appear"), "{text}");
    assert!(!text.contains("JEV"), "Jev は無効・判断役なし: {text}");

    let env_report = report.env.clone().unwrap();
    assert_eq!(env_report.written, ["TZ", "FUSEFORKS_SECRET_STUB"]);
    assert_eq!(env_report.missing, ["FUSEFORKS_SECRET_MCP_OUTCASTS"]);
    assert!(env_report.door_token_created);
    let json = serde_json::to_string(&report).unwrap();
    assert!(!json.contains("sk-$x#y") && !json.contains(door), "報告に値が出た: {json}");
    assert!(out.join("bake.json").is_file(), "写しも作る");
}

/// 圧縮が有効なら Jev の鍵も対象（ストアに無ければ印つきコメント）。
#[tokio::test]
async fn env_out_includes_jev_only_when_pruning_or_judges_are_on() {
    let src = TempDir::new("src");
    make_source(&src.0).await;
    std::fs::write(src.0.join("jev.json"), r#"{"enabled":true}"#).unwrap();
    let out_dir = TempDir::new("out");
    let env = out_dir.0.join(".env");
    bake(&with_env(&src.0, &out_dir.0.join("copy"), &env, false), &store_with(&[("stub", "k")]))
        .await
        .unwrap();
    let text = std::fs::read_to_string(&env).unwrap();
    assert!(text.contains("# FUSEFORKS_SECRET_JEV_API_TOKEN=   # bake:"), "{text}");
}

/// 既にある .env は上書きしない — `--update` なしなら 11 で止め、写しも作らない（計画の段）。
#[tokio::test]
async fn an_existing_env_without_update_stops_before_writing_anything() {
    let src = TempDir::new("src");
    make_source(&src.0).await;
    let out_dir = TempDir::new("out");
    let out = out_dir.0.join("copy");
    let env = out_dir.0.join(".env");
    std::fs::write(&env, "FUSEFORKS_DOMAIN=example.com\n").unwrap();
    let err = bake(&with_env(&src.0, &out, &env, false), &store_with(&[("stub", "k")]))
        .await
        .unwrap_err();
    assert!(matches!(err, BakeError::OutState(ref m) if m.contains("--env-out")), "{err}");
    assert!(!out.exists(), "写しも作らない");
    assert_eq!(std::fs::read_to_string(&env).unwrap(), "FUSEFORKS_DOMAIN=example.com\n");
}

/// 写しと同じ・写しの下・`..` を挟んで写しの下 → 引数の誤り（2）。何も書かない。
#[tokio::test]
async fn an_env_inside_the_copy_is_a_usage_error() {
    let src = TempDir::new("src");
    make_source(&src.0).await;
    let out_dir = TempDir::new("out");
    let out = out_dir.0.join("copy");
    for env in [
        out.clone(),
        out.join("workspace").join(".env"),
        out_dir.0.join("deploy").join("..").join("copy").join(".env"),
    ] {
        let err = bake(&with_env(&src.0, &out, &env, false), &store_with(&[("stub", "k")]))
            .await
            .unwrap_err();
        assert!(matches!(err, BakeError::Usage(_)), "{}: {err}", env.display());
        assert!(!out.exists(), "{}", env.display());
    }
}

/// `--update`: 既にある行（運用者の行・扉の合鍵）は残し、印つきコメントは値が揃えば置き換える。
#[tokio::test]
async fn an_update_fills_placeholders_and_keeps_the_operators_lines() {
    let src = TempDir::new("src");
    make_source(&src.0).await;
    let out_dir = TempDir::new("out");
    let out = out_dir.0.join("copy");
    let env = out_dir.0.join(".env");
    bake(&with_env(&src.0, &out, &env, false), &store_with(&[("stub", "k1")]))
        .await
        .unwrap();
    let first = std::fs::read_to_string(&env).unwrap();
    let door = first
        .lines()
        .find(|l| l.starts_with("FUSEFORKS_SECRET_DOOR_TOKEN="))
        .unwrap()
        .to_owned();
    std::fs::write(&env, format!("{first}FUSEFORKS_DOMAIN=fuseforks.example.com\n")).unwrap();

    let report = bake(
        &with_env(&src.0, &out, &env, true),
        &store_with(&[("stub", "k2"), ("mcp:OUTCASTS", "o1")]),
    )
    .await
    .unwrap();
    let text = std::fs::read_to_string(&env).unwrap();
    assert!(text.lines().any(|l| l == "FUSEFORKS_SECRET_MCP_OUTCASTS='o1'"), "{text}");
    assert!(!text.contains("# FUSEFORKS_SECRET_MCP_OUTCASTS="), "{text}");
    assert!(text.lines().any(|l| l == "FUSEFORKS_SECRET_STUB='k1'"), "値は書き換えない: {text}");
    assert!(text.lines().any(|l| l == door), "扉の合鍵は作り直さない");
    assert!(text.lines().any(|l| l == "FUSEFORKS_DOMAIN=fuseforks.example.com"), "{text}");
    let env_report = report.env.clone().unwrap();
    assert_eq!(env_report.written, ["FUSEFORKS_SECRET_MCP_OUTCASTS"]);
    assert_eq!(env_report.differs, ["FUSEFORKS_SECRET_STUB"]);
    assert!(!env_report.door_token_created);
    assert!(report
        .warnings
        .iter()
        .any(|w| w.code == "ENV_VALUE_DIFFERS" && !w.message.contains("k2")));
}

/// 資格情報ストアが読めなければ 5 — 写しも .env も書かない（計画の段）。
#[tokio::test]
async fn an_unreadable_store_stops_before_writing_anything() {
    struct Broken;
    impl SecretStore for Broken {
        fn get(&self, _: &str) -> fuseforks_core::CoreResult<Option<String>> {
            Err(fuseforks_core::CoreError::SecretStore {
                operation: "取得",
                message: "no service".into(),
            })
        }
        fn set(&self, _: &str, _: &str) -> fuseforks_core::CoreResult<()> {
            unreachable!()
        }
        fn delete(&self, _: &str) -> fuseforks_core::CoreResult<()> {
            unreachable!()
        }
    }
    let src = TempDir::new("src");
    make_source(&src.0).await;
    let out_dir = TempDir::new("out");
    let out = out_dir.0.join("copy");
    let env = out_dir.0.join(".env");
    let err = bake(&with_env(&src.0, &out, &env, false), &Broken).await.unwrap_err();
    assert!(matches!(err, BakeError::Io(ref m) if m.contains("資格情報ストア")), "{err}");
    assert!(!out.exists() && !env.exists());
}

/// Spec 83: 新しい版で一度も開いていない村（元に Soul.md が無く旧 2 枚だけ）を bake すると、
/// 旧ファイルも写る — 写しの起動時の移行が同じ規則で Soul.md を作れる。
#[tokio::test]
async fn legacy_soul_files_are_carried_when_the_source_has_no_soul_yet() {
    let src = TempDir::new("src-legacy");
    make_source(&src.0).await;
    let agent_dir = HostPaths::new(&src.0).workspace().join("agents/agent_1");
    std::fs::remove_file(agent_dir.join("Soul.md")).unwrap();
    std::fs::write(agent_dir.join("Construct.md"), "旧い運用").unwrap();
    std::fs::write(agent_dir.join("SKILL.md"), "旧い人格").unwrap();
    let out_dir = TempDir::new("out-legacy");
    let out = out_dir.0.join("copy");

    bake(&request(&src.0, &out, maps(), false), &InMemorySecretStore::new()).await.unwrap();

    let copied = HostPaths::new(&out).workspace().join("agents/agent_1");
    assert_eq!(std::fs::read_to_string(copied.join("Construct.md")).unwrap(), "旧い運用");
    assert_eq!(std::fs::read_to_string(copied.join("SKILL.md")).unwrap(), "旧い人格");
    assert!(!copied.join("Soul.md").exists(), "元に無いものは作らない（作るのは写しの起動時の移行）");
}

/// Spec 83 D9: `skills/` は丸ごと写る（付属ファイルも）。`--update` では直したものが置き換わり、
/// 元で消したものは写しからも消える。SKILL.md の中の Windows のパスは警告で名指しする（書き換えない）。
#[tokio::test]
async fn skills_are_mirrored_whole_and_follow_the_source_on_update() {
    let src = TempDir::new("src-skills");
    make_source(&src.0).await;
    let skills = HostPaths::new(&src.0).workspace().join("skills");
    std::fs::create_dir_all(skills.join("pdf/references")).unwrap();
    std::fs::write(
        skills.join("pdf/SKILL.md"),
        "---\nname: pdf\ndescription: PDF を読むとき\n---\nD:\\Tools\\pdf.exe を使う\n",
    )
    .unwrap();
    std::fs::write(skills.join("pdf/references/a.md"), "付属").unwrap();
    let out_dir = TempDir::new("out-skills");
    let out = out_dir.0.join("copy");

    let report = bake(&request(&src.0, &out, maps(), false), &InMemorySecretStore::new()).await.unwrap();
    let copied = HostPaths::new(&out).workspace().join("skills");
    assert!(std::fs::read_to_string(copied.join("pdf/SKILL.md")).unwrap().contains("name: pdf"));
    assert_eq!(std::fs::read_to_string(copied.join("pdf/references/a.md")).unwrap(), "付属");
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.code == "FREE_TEXT_WINDOWS_PATH" && w.message.contains("skills/pdf/SKILL.md")),
        "{:?}",
        report.warnings
    );

    // GUI の側で: pdf を直し、付属を消し、新しいスキルを足す。
    std::fs::write(skills.join("pdf/SKILL.md"), "---\nname: pdf\ndescription: v2\n---\n本文\n").unwrap();
    std::fs::remove_file(skills.join("pdf/references/a.md")).unwrap();
    std::fs::create_dir_all(skills.join("csv")).unwrap();
    std::fs::write(skills.join("csv/SKILL.md"), "---\nname: csv\ndescription: CSV\n---\n").unwrap();

    bake(&request(&src.0, &out, Vec::new(), true), &InMemorySecretStore::new()).await.unwrap();
    assert!(std::fs::read_to_string(copied.join("pdf/SKILL.md")).unwrap().contains("v2"));
    assert!(!copied.join("pdf/references/a.md").exists(), "元で消したものは写しからも消える");
    assert!(copied.join("csv/SKILL.md").is_file());
}

/// 1 回きりの予定（Spec 92）: 写しのファイルはオブジェクトの形で書き、済みの記録を落とさない。
///
/// 初回の bake は繰り返しの予定の消化の記録を捨てる（コンテナで刻みを始め直す）が、済みの 1 回きりの
/// 記録まで捨てると、GUI で走り終えた予定がコンテナで遅れてもう一度発火する。
#[tokio::test]
async fn one_time_schedules_stay_done_across_bakes() {
    let src = TempDir::new("once-src");
    make_source(&src.0).await;
    let src_store = ConfigStore::new(HostPaths::new(&src.0).workspace());
    let mut tasks = src_store.load_schedules().await.unwrap().tasks;
    let once = |task_id: &str, at_ms: u64, consumed: Option<u64>| {
        let mut t = task(task_id, None);
        t.recurrence = Recurrence::Once { at_ms };
        t.last_consumed_due_ms = consumed;
        t.probe = None;
        t.acceptance = None;
        t
    };
    tasks.push(once("t-once-done", 5_000, Some(5_000)));
    tasks.push(once("t-once-waiting", 9_000_000_000_000, None));
    src_store.save_schedules(&tasks).await.unwrap();

    let out_dir = TempDir::new("once-out");
    let out = out_dir.0.join("copy");
    bake(&request(&src.0, &out, maps(), false), &InMemorySecretStore::new()).await.unwrap();

    let out_ws = HostPaths::new(&out).workspace();
    let raw = std::fs::read_to_string(out_ws.join("schedules.json")).unwrap();
    let json: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(json["schemaVersion"], 2, "1 回きりの予定がある写しはオブジェクトの形: {raw}");

    let out_store = ConfigStore::new(&out_ws);
    let baked = out_store.load_schedules().await.unwrap().tasks;
    let by = |list: &[ScheduledTask], task_id: &str| list.iter().find(|t| t.id == task_id).cloned().unwrap();
    assert!(by(&baked, "t-once-done").is_done(), "GUI で済んだ 1 回きりは、写しでも済みのまま");
    assert_eq!(by(&baked, "t-once-waiting").last_consumed_due_ms, None);
    assert_eq!(by(&baked, "t-plain").last_consumed_due_ms, None, "繰り返しの予定は今までどおり記録を捨てる");

    // コンテナの側で、待っていた 1 回きりが発火した。
    let mut grown = baked.clone();
    for t in &mut grown {
        if t.id == "t-once-waiting" {
            t.last_consumed_due_ms = Some(9_000_000_000_000);
        }
    }
    // 写し先の記録が欠けていても（Spec 92 より前に作った写し）、GUI で済んだ予定は済みのまま。
    for t in &mut grown {
        if t.id == "t-once-done" {
            t.last_consumed_due_ms = None;
        }
    }
    out_store.save_schedules(&grown).await.unwrap();

    bake(&request(&src.0, &out, Vec::new(), true), &InMemorySecretStore::new()).await.unwrap();
    let rebaked = out_store.load_schedules().await.unwrap().tasks;
    assert!(by(&rebaked, "t-once-waiting").is_done(), "コンテナで済んだ記録は作り直しでも残る");
    assert!(by(&rebaked, "t-once-done").is_done(), "GUI で済んだ記録も残る");
    assert!(by(&rebaked, "t-once-waiting").enabled, "enabled は GUI の値のまま");
}

fn goal_json(title: &str, ceiling: u64, cwd: &str) -> serde_json::Value {
    serde_json::json!({
        "id": "goal-1",
        "title": title,
        "objective": "旧 API の呼び出しを 0 にする",
        "owner": "agent_1",
        "status": { "kind": "active" },
        "tokenCeiling": ceiling,
        "spent": 100,
        "doneCheck": { "command": "python", "args": ["done.py"], "expect": "ok", "timeoutSecs": 10, "cwd": cwd },
        "createdAtMs": 1,
    })
}

async fn save_goals(store: &ConfigStore, goals: &[fuseforks_core::goal::Goal]) -> fuseforks_core::CoreResult<()> {
    let unknown = UnknownFields::default();
    store.save_goals(GoalsFile { goals, suggestions: SuggestionRows::Known(&[]), unknown: &unknown }).await
}

fn goal_from(value: serde_json::Value) -> fuseforks_core::goal::Goal {
    serde_json::from_value(value).unwrap()
}

/// 目標（Spec 92 D7）: `goals.json` は同居（設計の欄は GUI・実行の欄は写し先）、メモは実行（初回だけ seed）。
/// 完了の検査の `cwd` は置き換えを通り、承認は置き換えた後の鍵で運ばれる。
#[tokio::test]
async fn goals_follow_the_gui_in_design_and_the_copy_in_state() {
    let src = TempDir::new("src");
    let village_id = make_source(&src.0).await;
    let src_store = ConfigStore::new(HostPaths::new(&src.0).workspace());
    let source_goal = goal_from(goal_json("移行", 2_000_000, WORK));
    save_goals(&src_store, std::slice::from_ref(&source_goal)).await.unwrap();
    src_store.write_goal_memo("goal-1", "GUI のメモ\n").await.unwrap();
    ApprovalStore::load(&src.0)
        .approve(source_goal.done_check.as_ref().unwrap().approval_key(&village_id))
        .unwrap();
    let out_dir = TempDir::new("out");
    let out = out_dir.0.join("copy");
    let out_store = ConfigStore::new(HostPaths::new(&out).workspace());

    // 初回: 写し先に状態が無いので、GUI の値で始める。
    let report = bake(&request(&src.0, &out, maps(), false), &InMemorySecretStore::new()).await.unwrap();
    assert_eq!(report.mapped_fields, 5, "今までの 4 + 完了の検査の cwd");
    assert_eq!(report.carried_approvals, 5, "今までの 4 + 完了の検査");
    let goals = out_store.load_goals().await.unwrap().goals;
    assert_eq!(goals.len(), 1);
    let check = goals[0].done_check.as_ref().unwrap();
    assert_eq!(check.cwd.as_deref(), Some("/work/mathlab"));
    assert!(ApprovalStore::load(&out).is_approved(&check.approval_key(&village_id)), "置き換えた後の鍵で運ぶ");
    assert_eq!(goals[0].spent, 100);
    assert_eq!(out_store.read_goal_memo("goal-1").await.unwrap(), "GUI のメモ\n", "メモは初回だけ seed");

    // コンテナで進む: 累計が増え、天井で止まり、提案が出て、メモが育つ。
    let mut grown = goals[0].clone();
    grown.spent = 500;
    grown.status = fuseforks_core::goal::GoalStatus::Stopped {
        reason: fuseforks_core::goal::StopReason::Budget,
    };
    grown.pending_proposal = Some(fuseforks_core::goal::Proposal {
        at_ms: 9,
        message: "続き".into(),
        proposed_at_ms: 1,
    });
    grown.proposals_replaced = 3;
    save_goals(&out_store, &[grown]).await.unwrap();
    out_store.write_goal_memo("goal-1", "コンテナのメモ\n").await.unwrap();
    // GUI で設計を直す: 名前と天井とメモ。
    save_goals(&src_store, &[goal_from(goal_json("移行（改）", 3_000_000, WORK))]).await.unwrap();
    src_store.write_goal_memo("goal-1", "GUI で書き直したメモ\n").await.unwrap();

    bake(&request(&src.0, &out, maps(), true), &InMemorySecretStore::new()).await.unwrap();
    let goals = out_store.load_goals().await.unwrap().goals;
    assert_eq!(goals[0].title, "移行（改）", "設計の欄は GUI");
    assert_eq!(goals[0].token_ceiling, Some(3_000_000));
    assert_eq!(goals[0].done_check.as_ref().unwrap().cwd.as_deref(), Some("/work/mathlab"));
    assert_eq!(goals[0].spent, 500, "実行の欄は写し先");
    assert!(matches!(goals[0].status, fuseforks_core::goal::GoalStatus::Stopped { .. }));
    assert_eq!(goals[0].pending_proposal.as_ref().unwrap().message, "続き");
    assert_eq!(goals[0].proposals_replaced, 3);
    assert_eq!(out_store.read_goal_memo("goal-1").await.unwrap(), "コンテナのメモ\n", "育ったメモに触れない");

    // GUI で目標を消す → 写し先の一覧からも消える（ファイルは空の一覧で書き直す）。
    save_goals(&src_store, &[]).await.unwrap();
    bake(&request(&src.0, &out, maps(), true), &InMemorySecretStore::new()).await.unwrap();
    assert!(out_store.load_goals().await.unwrap().goals.is_empty());
}

/// 完了の検査の `cwd` が置き換えられなければ止める。目標の無い村の写しに `goals.json` は作らない。
#[tokio::test]
async fn an_unmapped_done_check_stops_and_a_village_without_goals_gets_no_file() {
    let src = TempDir::new("src");
    make_source(&src.0).await;
    let out_dir = TempDir::new("out");
    let out = out_dir.0.join("copy");
    bake(&request(&src.0, &out, maps(), false), &InMemorySecretStore::new()).await.unwrap();
    assert!(!HostPaths::new(&out).workspace().join("goals.json").exists());
    assert!(!HostPaths::new(&out).workspace().join("goals").exists());

    let src_store = ConfigStore::new(HostPaths::new(&src.0).workspace());
    save_goals(&src_store, &[goal_from(goal_json("移行", 2_000_000, "E:\\Elsewhere"))])
        .await
        .unwrap();
    let out2 = out_dir.0.join("copy2");
    match bake(&request(&src.0, &out2, maps(), false), &InMemorySecretStore::new()).await {
        Err(BakeError::Unmapped(places)) => {
            assert!(places.iter().any(|p| p.contains("goals[goal-1].doneCheck.cwd")), "{places:?}");
        }
        other => panic!("置き換え漏れで止まること: {other:?}"),
    }
    assert!(!out2.exists(), "1 バイトも書かない");
}

/// 起動前検査は `goals.json` を読む（Spec 92 D7）: 予定が指す目標が無い・完了の検査が未承認を名指しする。
#[tokio::test]
async fn preflight_reads_goals_json() {
    use fuseforks_core::command::RunApproval;
    use fuseforks_core::headless::HeadlessMode;
    use fuseforks_host::{preflight, PreflightRequest, SecretSource, StartSpec};

    let src = TempDir::new("src");
    make_source(&src.0).await;
    let store = ConfigStore::new(HostPaths::new(&src.0).workspace());
    save_goals(&store, &[goal_from(goal_json("移行", 2_000_000, WORK))]).await.unwrap();
    let mut dangling = task("t-goal", None);
    dangling.probe = None;
    dangling.acceptance = None;
    dangling.goal_id = Some("goal-gone".to_owned());
    store.save_schedules(&[dangling]).await.unwrap();

    let report = preflight(
        &HostPaths::new(&src.0),
        &PreflightRequest {
            mode: HeadlessMode::Serve,
            start: StartSpec::Ids(vec!["agent_1".to_owned()]),
            secrets: SecretSource::Env,
            bypass_plan_review: false,
            run_approval: RunApproval::NoApproval,
            door_port: None,
        },
    )
    .await
    .unwrap();
    let said = |code: &str, needle: &str| {
        report.findings.iter().any(|f| f.code == code && f.message.contains(needle))
    };
    assert!(said("GOAL_MISSING", "goal-gone"), "{:?}", report.findings);
    assert!(said("PROBE_UNAPPROVED", "goal-1"), "{:?}", report.findings);
}

/// `goals.json` の先頭の知らない欄（Spec 93 P1）: 写し元のものは写さず、作り直しでは写し先のものを値のまま残す。
#[tokio::test]
async fn unknown_top_level_goal_fields_stay_with_the_copy() {
    let src = TempDir::new("src");
    make_source(&src.0).await;
    let src_ws = HostPaths::new(&src.0).workspace();
    let goal = goal_json("移行", 2_000_000, WORK);
    let file = |goals: serde_json::Value, from: &str| {
        serde_json::json!({ "schemaVersion": 1, "goals": goals, "suggestions": [{ "title": from, "broken": null }], "later": from }).to_string()
    };
    std::fs::write(src_ws.join("goals.json"), file(serde_json::json!([goal]), "GUI の案")).unwrap();
    let out_dir = TempDir::new("out");
    let out = out_dir.0.join("copy");
    let out_file = HostPaths::new(&out).workspace().join("goals.json");
    let read = || -> serde_json::Value { serde_json::from_str(&std::fs::read_to_string(&out_file).unwrap()).unwrap() };

    bake(&request(&src.0, &out, maps(), false), &InMemorySecretStore::new()).await.unwrap();
    assert!(read().get("suggestions").is_none(), "GUI の案は配り先へ渡さない: {}", read());

    // 写し先で育った欄は、作り直しでも残る（目標が 0 件になっても）。
    std::fs::write(&out_file, file(read()["goals"].clone(), "写し先の案")).unwrap();
    bake(&request(&src.0, &out, maps(), true), &InMemorySecretStore::new()).await.unwrap();
    assert_eq!(read()["suggestions"], serde_json::json!([{ "title": "写し先の案", "broken": null }]));
    assert_eq!(read()["goals"][0]["title"], "移行");

    std::fs::write(src_ws.join("goals.json"), file(serde_json::json!([]), "GUI の案")).unwrap();
    bake(&request(&src.0, &out, maps(), true), &InMemorySecretStore::new()).await.unwrap();
    assert_eq!(read()["goals"], serde_json::json!([]));
    assert_eq!(read()["suggestions"][0]["title"], "写し先の案");
    assert_eq!(read()["later"], "写し先の案", "知らない欄も写し先のものが残る");
}
