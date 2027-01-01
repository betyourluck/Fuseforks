//! 村をコンテナへ持っていく写しを作る（Spec 65 D1 / D2 / D4・`container_contract` 1〜9）。
//!
//! **GUI の端末で動かす。** 元の村のロック（GUI が開いていれば止まる）と、元の端末の時刻帯を
//! 読むため。コンテナの中から元の村をマウントして動かす形は採らない（Spec 65 D2）。
//!
//! ## 2 段に分けて、止まるときは 1 バイトも書かない
//!
//! 1. **計画** — 元の村と（再 `bake` なら）写し先を全部読み、パスの置き換え・置き換え漏れ・平文の鍵・
//!    同居のファイルの合流・承認の運搬をメモリの中で済ませ、**書くもの・消すものの一覧**を作る。
//!    止まる理由（終了コード 2 / 3 / 4 / 5 / 10 / 11）は全部この段で出る
//! 2. **適用** — 一覧を書く。初回は一時フォルダに組んでから入れ替え、再 `bake` は 1 ファイルずつ
//!    原子的に置き換える（実行のファイル — 会話・Memory — には触れないので、途中で止まっても無傷）
//!
//! ## 置き場の表（D1）がすべての規則を決める
//!
//! 設計（GUI が真実を持つ・置き換える）/ 同居（`schedules.json` と `run.json` — 欄ごとに持ち主が違う）/
//! 実行（コンテナが持つ・触らない。`Memory.md` だけは初回の seed）/ 棚（`bake.json` を作る・承認は
//! 変換して写す・`jev.json` と `pricing.json` は写す・`mcp_server.json` は写さない）。**表に無いファイルは
//! 写さない**（会話・添付・ログ・書き出し・ロック）。

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Component, Path, PathBuf};

use fuseforks_core::command::CommandPolicy;
use fuseforks_core::config_store::{
    AGENTS_DIR, EXTERNAL_DIR, GOALS_DIR, GOALS_FILE, ICON_FILE, JUDGES_DIR, JUDGE_FILE, LEGACY_CONSTRUCT_FILE,
    GoalsFile, LEGACY_SKILL_FILE, MCP_FILE, ORDINANCE_FILE,
    SCHEDULES_FILE, SuggestionRows, USER_DIR, VILLAGE_ID_FILE, WORLD_FILE,
};
use fuseforks_core::goal::Goal;
use fuseforks_core::mcp::{mcp_secret_key, McpConfig, McpServerConfig};
use fuseforks_core::model::{AgentId, ConfigFileKind, CredentialSource, UnknownFields};
use fuseforks_core::orchestrator::ProbeApprovals;
use fuseforks_core::schedule::ScheduledTask;
use fuseforks_core::schedule_probe::ScheduleProbe;
use fuseforks_core::secret::{env_secret_name, secret_name_collisions, SecretStore};
use fuseforks_core::skills::{SKILLS_DIR, SKILL_FILE};
use fuseforks_core::world::PersistedWorld;
use fuseforks_core::ConfigStore;
use serde::{Deserialize, Serialize};

use crate::env_file::{self, EnvReport, Kind, Wanted};
use crate::lock::{LockError, VillageLock};
use crate::paths::HostPaths;
use crate::probe_approvals::{carried_file, restrict_permissions, ApprovalStore, APPROVALS_FILE};

/// 写しの目録の名前（`{data_dir}/bake.json`。棚に置く）。
pub const BAKE_FILE: &str = "bake.json";

/// 棚のうち、丸ごと写すもの（D1。秘密を含まない）。`mcp_server.json`（扉の合鍵）は**写さない** —
/// コンテナの扉は `serve --door-port` と秘密の `door_token` で開く（D9）。
///
/// `image_gen.json`（Spec 76 D10）も写す — 村を他の人へ配るのではなく、同じ利用者が自分のコンテナへ
/// 自分の村を写す操作なので、`jev.json` と同じ行に置く。写さないとコンテナでは `image` が提示されない。
const SHELF_COPIED: [&str; 3] = [
    crate::jev_settings::CONFIG_FILE,
    crate::pricing_source::CONFIG_FILE,
    crate::image_gen_settings::CONFIG_FILE,
];

/// 村の直下の設計のファイルのうち、中身を変えずに写すもの（D1）。`world.json` と
/// `schedules.json` は欄を置き換えるので別に組む。
const WORKSPACE_DESIGN: [&str; 3] = [ORDINANCE_FILE, VILLAGE_ID_FILE, MCP_FILE];

/// 個体のフォルダの設計のファイル（D1）。`run.json` は同居、`Memory.md` は実行なので別に組む。
///
/// **Spec 83 以前の旧 2 枚（`Construct.md` / `SKILL.md`）もあれば写す** — 新しい版で一度も開いて
/// いない村を CLI から bake すると、元にはまだ `Soul.md` が無い。旧ファイルを写しておけば、
/// コンテナの起動時の移行（`migrate_soul`）が同じ規則で `Soul.md` を作る。
fn agent_design_files() -> [&'static str; 5] {
    [
        ConfigFileKind::Soul.file_name(),
        LEGACY_CONSTRUCT_FILE,
        LEGACY_SKILL_FILE,
        ConfigFileKind::Mcp.file_name(),
        ICON_FILE,
    ]
}

/// パスの置き換え 1 組（`--map <元>=<先>`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathMap {
    /// 元の端末のパス（Windows 形なら大文字小文字を無視して照合する）。
    pub from: String,
    /// コンテナの中のパス（`/` で始まる）。
    pub to: String,
}

/// 写しの目録（`{data_dir}/bake.json`）。起動前検査は `sourceTimeZone` を読む（D5）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BakeManifest {
    /// 写しを作った時刻（UNIX エポックからのミリ秒）。
    pub baked_at_ms: u64,
    /// 写しを作った `fuseforks-cli` の版。
    pub app_version: String,
    /// 元の村の識別子（`village_id`。承認の鍵がこれに結び付いている）。
    pub source_village_id: String,
    /// 元の端末の時刻帯（IANA 名）。
    pub source_time_zone: String,
    /// 使った置き換え。
    pub maps: Vec<PathMap>,
}

/// `bake` の注文。
#[derive(Debug, Clone)]
pub struct BakeRequest {
    /// GUI の `data_dir`（元の村）。
    pub source: PathBuf,
    /// 写しの `data_dir`。
    pub out: PathBuf,
    /// 置き換え。`--update` で空なら `bake.json` の `maps` を引き継ぐ。
    pub maps: Vec<PathMap>,
    /// 写しを作り直す。
    pub update: bool,
    /// 元の端末の時刻帯（`--source-time-zone`）。`None` なら `iana-time-zone` で読む。
    pub source_time_zone: Option<String>,
    /// `--allow-plaintext-headers`。
    pub allow_plaintext_headers: bool,
    /// `bake.json` の `appVersion`。
    pub app_version: String,
    /// `--env-out <path>`（Spec 66）。渡したときだけ、資格情報ストアの鍵をコンテナの `.env` の形で書く。
    /// 写し（`out`）と同じか下なら引数の誤り。
    pub env_out: Option<PathBuf>,
}

/// 警告 1 件（写しは作る）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BakeWarning {
    /// 閉じた識別子。
    pub code: &'static str,
    /// 何が起きるか（**値は書かない** — 欄の位置とファイルだけ）。
    pub message: String,
}

/// 警告の識別子。
pub mod warning_codes {
    /// 自由記述の中に Windows の絶対パスがある（書き換えていない）。
    pub const FREE_TEXT_WINDOWS_PATH: &str = "FREE_TEXT_WINDOWS_PATH";
    /// `--allow-plaintext-headers` で、平文の鍵を写しに入れた。
    pub const PLAINTEXT_HEADER_COPIED: &str = "PLAINTEXT_HEADER_COPIED";
    /// 再 `bake` で、GUI に無くなった予定の消化の記録を落とした。
    pub const CONSUMED_RECORD_DROPPED: &str = "CONSUMED_RECORD_DROPPED";
    /// 再 `bake` で、GUI に無くなった目標の状態と累計を落とした（Spec 92 D7）。
    pub const GOAL_STATE_DROPPED: &str = "GOAL_STATE_DROPPED";
    /// 再 `bake` で、写し先の `allow` にあって GUI の `allow` に無い行が消えた。
    pub const ALLOW_LINE_DROPPED: &str = "ALLOW_LINE_DROPPED";
    /// `.env` に書けない文字を含む鍵を印つきコメントにした（Spec 66 D4。名前だけ）。
    pub const ENV_VALUE_UNWRITABLE: &str = "ENV_VALUE_UNWRITABLE";
    /// 既にある `.env` の値が資格情報ストアと違う（D6。名前だけ・書き換えない）。
    pub const ENV_VALUE_DIFFERS: &str = "ENV_VALUE_DIFFERS";
    /// 村が要らなくなった `FUSEFORKS_SECRET_*` が `.env` に残っている（D6。消さない）。
    pub const ENV_UNUSED: &str = "ENV_UNUSED";
    /// 印の無いコメントで止められている名前（D6。触らない）。
    pub const ENV_COMMENTED_OUT: &str = "ENV_COMMENTED_OUT";
    /// 既にある `TZ` が `sourceTimeZone` と違う（D6。両方の値を出す — 秘密ではない）。
    pub const ENV_TZ_DIFFERS: &str = "ENV_TZ_DIFFERS";
    /// 資格情報ストアに鍵が無いので印つきコメントにした（D3。名前だけ）。
    pub const ENV_SECRET_MISSING: &str = "ENV_SECRET_MISSING";
    /// 写しに OAuth の MCP のエントリが入る（Spec 67 D8）。コンテナ（`--secrets env`）では
    /// 起動前検査の `MCP_OAUTH_HEADLESS` で止まる — 止めずに名指しだけする。
    pub const MCP_OAUTH_IN_COPY: &str = "MCP_OAUTH_IN_COPY";
}

/// 写しの結果。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BakeReport {
    /// 再 `bake` だったか。
    pub update: bool,
    /// 書いたファイル（写しの `data_dir` からの相対パス・`/` 区切り）。
    pub written: Vec<String>,
    /// 消したファイル（GUI で消えた設計のファイル）。
    pub removed: Vec<String>,
    /// 置き換えたパスの欄の数。
    pub mapped_fields: usize,
    /// 写しへ運んだ承認の数（D4）。
    pub carried_approvals: usize,
    /// 初回の seed として写した `Memory.md` の持ち主。
    pub seeded_memories: Vec<String>,
    /// 使った置き換え。
    pub maps: Vec<PathMap>,
    /// 元の端末の時刻帯。
    pub source_time_zone: String,
    /// 警告。
    pub warnings: Vec<BakeWarning>,
    /// `--env-out` の結果（名前と件数だけ。値は持たない — Spec 66 D7）。
    pub env: Option<EnvReport>,
}

/// 写しを作れなかった理由。終了コードは CLI が写す（D2 の表）。
#[derive(Debug, thiserror::Error)]
pub enum BakeError {
    /// 引数の誤り（2）。
    #[error("{0}")]
    Usage(String),
    /// パスの欄に置き換えなかった絶対パスが残る（3）。値はパスなので名指しする。
    #[error("置き換えなかったパスがあります（--map を足してください）: {}", .0.join("; "))]
    Unmapped(Vec<String>),
    /// 元の村か写し先のロックが取れない（4）。
    #[error(transparent)]
    Lock(#[from] LockError),
    /// 元の村が読めない・写しを書けない（5）。
    #[error("{0}")]
    Io(String),
    /// `headers` か stdio の `env` に平文の鍵がある（10）。**値は載せない**（ファイル・サーバー・欄の名前だけ）。
    #[error(
        "headers / env に平文の鍵があります（headers は ${{secret:NAME}} で書く・env は値を消す・または --allow-plaintext-headers で通す）: {}",
        .0.join("; ")
    )]
    PlaintextHeaders(Vec<String>),
    /// 出力先（`--out` か `--env-out`）の状態が食い違う（11。Spec 66 で `--env-out` へ広げた）。
    #[error("{0}")]
    OutState(String),
}

/// 書くもの（`Some`）・消すもの（`None`）。パスは写しの `data_dir` からの相対。
type Plan = BTreeMap<PathBuf, Option<Vec<u8>>>;

/// 写しを作る（計画 → 適用）。`secrets` は `--env-out` のときだけ読む（Spec 66 — CLI は資格情報ストア）。
///
/// # Errors
/// [`BakeError`] を参照。止まるときは写しへも `.env` へも 1 バイトも書かない。
pub async fn bake(req: &BakeRequest, secrets: &dyn SecretStore) -> Result<BakeReport, BakeError> {
    validate_maps(&req.maps)?;
    if let Some(env_out) = &req.env_out
        && is_same_or_inside(env_out, &req.out)
    {
        return Err(BakeError::Usage(format!(
            "--env-out {} は写し（--out）と同じか、その下です。写しはボリュームやバックアップへ流れるので、.env は写しの外に置いてください（例: deploy/.env）",
            env_out.display()
        )));
    }
    let source = HostPaths::new(&req.source);
    let source_ws = source.workspace();
    if !source_ws.join(WORLD_FILE).is_file() {
        return Err(BakeError::Io(format!(
            "元の村がありません: {}（GUI の data_dir を --data-dir に書いてください）",
            source_ws.display()
        )));
    }
    // 1. 元の村のロック。GUI が開いていれば止まる（書きかけの world.json を読まない）。
    let _source_lock = VillageLock::acquire(&source_ws)?;

    // 2. 写し先の状態（判定は写しの data_dir で）。
    let out = HostPaths::new(&req.out);
    let out_ws = out.workspace();
    let previous: Option<BakeManifest> = if req.update {
        let text = std::fs::read_to_string(req.out.join(BAKE_FILE)).map_err(|_| {
            BakeError::OutState(format!(
                "--update ですが {} がありません（bake が作った写しだけを作り直せます）",
                req.out.join(BAKE_FILE).display()
            ))
        })?;
        Some(serde_json::from_str(&text).map_err(|err| {
            BakeError::OutState(format!("{BAKE_FILE} が読めません: {err}"))
        })?)
    } else {
        if req.out.exists() && !is_empty_dir(&req.out) {
            return Err(BakeError::OutState(format!(
                "{} は空ではありません（作り直すなら --update。上書きはしません）",
                req.out.display()
            )));
        }
        None
    };
    if let Some(env_out) = &req.env_out {
        if env_out.is_dir() {
            return Err(BakeError::OutState(format!(
                "--env-out {} はフォルダです（.env のファイルの道筋を書いてください）",
                env_out.display()
            )));
        }
        if env_out.exists() && !req.update {
            return Err(BakeError::OutState(format!(
                "--env-out {} は既にあります（足りない名前だけ足すなら --update。上書きはしません）",
                env_out.display()
            )));
        }
    }
    let _out_lock = if req.update {
        Some(VillageLock::acquire(&out_ws)?)
    } else {
        None
    };

    // 3. 置き換え（--update で省けば前回のものを引き継ぐ。渡せば集合ごと置き換え）。
    let maps = match (&previous, req.maps.is_empty()) {
        (Some(manifest), true) => manifest.maps.clone(),
        _ => req.maps.clone(),
    };
    if maps.is_empty() {
        return Err(BakeError::Usage(
            "--map がありません（<元>=<先> を 1 つ以上。--update なら前回のものを引き継ぎます）".to_owned(),
        ));
    }
    let source_time_zone = match &req.source_time_zone {
        Some(name) => name.clone(),
        None => iana_time_zone::get_timezone().map_err(|_| {
            BakeError::Usage(
                "この端末の時刻帯が読めません。--source-time-zone <IANA 名>（例: Asia/Tokyo）を書いてください"
                    .to_owned(),
            )
        })?,
    };

    let mut report = BakeReport {
        update: req.update,
        maps: maps.clone(),
        source_time_zone: source_time_zone.clone(),
        ..BakeReport::default()
    };

    // 4. 元の村を読む。
    let store = ConfigStore::new(&source_ws);
    let mut world = store
        .load_world()
        .await
        .map_err(|err| BakeError::Io(format!("{WORLD_FILE} が読めません: {err}")))?;
    let mut tasks = store
        .load_schedules()
        .await
        .map_err(|err| BakeError::Io(format!("{SCHEDULES_FILE} が読めません: {err}")))?
        .tasks;
    // 目標（Spec 92 D7）。`goals.json` は同居のファイル — 設計の欄は GUI、実行の欄は写し先。
    let mut goals = store
        .load_goals()
        .await
        .map_err(|err| BakeError::Io(format!("{GOALS_FILE} が読めません: {err}")))?
        .goals;
    let village_id = store.read_village_id().await.ok_or_else(|| {
        BakeError::Io(format!(
            "{VILLAGE_ID_FILE} がありません（GUI で一度開いた村から bake してください）"
        ))
    })?;
    // **id は名前の規則（英数字・`-`・`_`）の外なら、パスを組む前に止める**（2026-10-30 の監査 9）。
    // 個体の id は `agents/<id>`、判断役の id は `judges/<id>` にそのまま繋ぐ。`..` を含む id は
    // 写しの外を読み書きできた（個体は設定の読み取りが先に拒んでいたが、判断役は何も見ていなかった）。
    let unsafe_ids: Vec<String> = world
        .agents
        .iter()
        .map(|a| &a.id)
        .chain(world.judges.iter().map(|j| &j.id))
        .filter(|id| !id.is_safe())
        .map(ToString::to_string)
        // 目標の id は `goals/<id>.md` にそのまま繋ぐ。
        .chain(
            goals
                .iter()
                .filter(|goal| !fuseforks_core::model::is_safe_identifier(&goal.id))
                .map(|goal| goal.id.clone()),
        )
        .collect();
    if !unsafe_ids.is_empty() {
        return Err(BakeError::Io(format!(
            "{WORLD_FILE} か {GOALS_FILE} の id が名前の規則（英数字・-・_）の外です（GUI で作り直してください）: {}",
            unsafe_ids.join("; ")
        )));
    }
    let agent_ids: Vec<AgentId> = world.agents.iter().map(|a| a.id.clone()).collect();

    // 5. 承認の運搬に使う元の鍵は、置き換える前の予定で数える（D4）。
    let approvals = ApprovalStore::load(source.data_dir());
    // 並びは「予定の前判定・後判定 → 目標の完了の検査」。7 の運搬が同じ並びで突き合わせる。
    let originally_approved: Vec<bool> = tasks
        .iter()
        .flat_map(task_probes)
        .chain(goals.iter().filter_map(|goal| goal.done_check.as_ref()))
        .map(|probe| approvals.is_approved(&probe.approval_key(&village_id)))
        .collect();

    // 6. パスの欄を置き換える。置き換え漏れは集めて 3 で止める。
    let mut unmapped = Vec::new();
    map_world_paths(&mut world, &maps, &mut report.mapped_fields, &mut unmapped);
    map_schedule_paths(&mut tasks, &maps, &mut report.mapped_fields, &mut unmapped);
    map_goal_paths(&mut goals, &maps, &mut report.mapped_fields, &mut unmapped);
    if !unmapped.is_empty() {
        return Err(BakeError::Unmapped(unmapped));
    }

    // 7. 承認の運搬（元で承認済みのものだけ、置き換えた後の鍵で）。
    let carried: Vec<String> = tasks
        .iter()
        .flat_map(task_probes)
        .chain(goals.iter().filter_map(|goal| goal.done_check.as_ref()))
        .zip(&originally_approved)
        .filter(|(_, approved)| **approved)
        .map(|(probe, _)| probe.approval_key(&village_id))
        .collect();
    report.carried_approvals = carried.len();

    // 8. MCP の設定を読む（平文の鍵と、自由記述のパスの検査に）。
    let mut mcp_files: Vec<(String, McpConfig)> = Vec::new();
    mcp_files.push((
        MCP_FILE.to_owned(),
        store
            .read_mcp_config()
            .await
            .map_err(|err| BakeError::Io(format!("{MCP_FILE} が読めません: {err}")))?,
    ));
    for id in &agent_ids {
        let label = format!("{AGENTS_DIR}/{id}/{MCP_FILE}");
        let config = store
            .read_agent_mcp_config(id)
            .await
            .map_err(|err| BakeError::Io(format!("{label} が読めません: {err}")))?;
        mcp_files.push((label, config));
    }
    let plaintext = plaintext_headers(&mcp_files);
    if !plaintext.is_empty() {
        if !req.allow_plaintext_headers {
            return Err(BakeError::PlaintextHeaders(plaintext));
        }
        for found in plaintext {
            report.warnings.push(BakeWarning {
                code: warning_codes::PLAINTEXT_HEADER_COPIED,
                message: format!("平文の鍵を写しに入れました: {found}"),
            });
        }
    }

    // 9. run.json（元）。壊れていれば止める（`run` は壊れた run.json を全部承認待ちにするが、
    //    写しで規則を黙って失わない）。
    let mut source_policies: BTreeMap<AgentId, Option<CommandPolicy>> = BTreeMap::new();
    for id in &agent_ids {
        let path = agent_dir(&source_ws, id).join(ConfigFileKind::Run.file_name());
        let policy = if path.is_file() {
            Some(store.read_command_policy(id).await.map_err(|err| {
                BakeError::Io(format!("{AGENTS_DIR}/{id}/run.json が読めません: {err}"))
            })?)
        } else {
            None
        };
        source_policies.insert(id.clone(), policy);
    }

    // 10. 自由記述の中の Windows パス（警告。書き換えない）。
    free_text_warnings(&source_ws, &agent_ids, &mcp_files, &source_policies, &tasks, &goals, &mut report);
    oauth_warnings(&mcp_files, &mut report);

    // 11. 写し先（再 bake のときだけ）を読み、同居のファイルを合流する。
    let out_store = ConfigStore::new(&out_ws);
    // 目標の案と、`goals.json` の知らない先頭の欄は、写し元のものを写さず、写し先のものを値のまま残す（Spec 93 D9 —
    // 案は利用者が承認していない文なので、配り先へ渡さない）。
    let mut goals_unknown = UnknownFields::default();
    let mut suggestion_rows = Vec::new();
    if req.update {
        let target_tasks = out_store
            .load_schedules()
            .await
            .map_err(|err| BakeError::OutState(format!("写し先の {SCHEDULES_FILE} が読めません: {err}")))?
            .tasks;
        merge_consumed(&mut tasks, &target_tasks, &mut report);
        let target_goals = out_store
            .load_goals()
            .await
            .map_err(|err| BakeError::OutState(format!("写し先の {GOALS_FILE} が読めません: {err}")))?;
        merge_goal_state(&mut goals, &target_goals.goals, &mut report);
        goals_unknown = target_goals.unknown;
        suggestion_rows = target_goals.suggestion_rows;
    } else {
        // 初回は消化の記録を捨てる（コンテナで刻みを始め直す）。**済みの 1 回きりの記録だけは残す** —
        // 捨てると、GUI で走り終えた予定がコンテナで遅れてもう一度発火する（Spec 92）。
        for task in &mut tasks {
            if !task.is_done() {
                task.last_consumed_due_ms = None;
            }
        }
    }

    let mut plan: Plan = BTreeMap::new();
    let ws_rel = Path::new(crate::paths::WORKSPACE_DIR);
    put(&mut plan, ws_rel.join(WORLD_FILE), json_bytes(&world));
    // 形（配列かオブジェクトか）はコアの 1 実装が決める（Spec 92・`goal_contract` 3）。
    put(
        &mut plan,
        ws_rel.join(SCHEDULES_FILE),
        fuseforks_core::config_store::schedules_file_text(&tasks)
            .expect("村の型は必ず直列化できる")
            .into_bytes(),
    );
    // 目標の無い村の写しには作らない。再 `bake` で GUI の目標が 0 になったときは、空の一覧で書き直す
    // （古い一覧を残すと、GUI で消した目標が写し先でだけ生き続ける）。
    if !goals.is_empty() || (req.update && out_ws.join(GOALS_FILE).is_file()) {
        put(
            &mut plan,
            ws_rel.join(GOALS_FILE),
            fuseforks_core::config_store::goals_file_text(GoalsFile {
                goals: &goals,
                suggestions: SuggestionRows::Raw(&suggestion_rows),
                unknown: &goals_unknown,
            })
                .expect("村の型は必ず直列化できる")
                .into_bytes(),
        );
    }
    // 目標のメモ（実行）: 写し先に無いときだけ seed する（`Memory.md` と同じ。コンテナで育ったメモに触れない）。
    for goal in &goals {
        let rel = Path::new(GOALS_DIR).join(format!("{}.md", goal.id));
        let source_memo = source_ws.join(&rel);
        if source_memo.is_file() && !out_ws.join(&rel).exists() {
            put(&mut plan, ws_rel.join(&rel), read(&source_memo)?);
        }
    }
    for name in WORKSPACE_DESIGN {
        mirror(&mut plan, &source_ws.join(name), ws_rel.join(name))?;
    }
    for (dir, file) in [(USER_DIR, ICON_FILE), (EXTERNAL_DIR, ICON_FILE)] {
        mirror(&mut plan, &source_ws.join(dir).join(file), ws_rel.join(dir).join(file))?;
    }
    for judge in &world.judges {
        let rel = Path::new(JUDGES_DIR).join(judge.id.as_str()).join(JUDGE_FILE);
        mirror(&mut plan, &source_ws.join(&rel), ws_rel.join(&rel))?;
    }
    // スキル（Spec 83 D9）: 村で共有する設計なので丸ごと写す。付属ファイルも。
    mirror_tree(&mut plan, &source_ws.join(SKILLS_DIR), &out_ws.join(SKILLS_DIR), &ws_rel.join(SKILLS_DIR))?;
    for id in &agent_ids {
        let rel = Path::new(AGENTS_DIR).join(id.as_str());
        for name in agent_design_files() {
            mirror(&mut plan, &source_ws.join(&rel).join(name), ws_rel.join(&rel).join(name))?;
        }
        // run.json（同居）: 規則は GUI、判断待ちはコンテナ。
        let run_rel = ws_rel.join(&rel).join(ConfigFileKind::Run.file_name());
        let source_policy = source_policies.get(id).cloned().flatten();
        let target_run = out_ws.join(&rel).join(ConfigFileKind::Run.file_name());
        let target_policy = if req.update && target_run.is_file() {
            Some(out_store.read_command_policy(id).await.map_err(|err| {
                BakeError::OutState(format!("写し先の {AGENTS_DIR}/{id}/run.json が読めません: {err}"))
            })?)
        } else {
            None
        };
        match (source_policy, target_policy) {
            (None, None) => {}
            (Some(mut fresh), None) => {
                fresh.pending.clear();
                put(&mut plan, run_rel, json_bytes(&fresh));
            }
            (source_policy, Some(mut kept)) => {
                let rules = source_policy.unwrap_or_default();
                let dropped: Vec<&String> =
                    kept.allow.iter().filter(|line| !rules.allow.contains(line)).collect();
                if !dropped.is_empty() {
                    report.warnings.push(BakeWarning {
                        code: warning_codes::ALLOW_LINE_DROPPED,
                        message: format!(
                            "{AGENTS_DIR}/{id}/run.json の allow から {} 行が消えます（GUI の allow に無い — 残すなら GUI の村へ書き戻す）: {}",
                            dropped.len(),
                            dropped.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" / ")
                        ),
                    });
                }
                kept.adopt_rules_from(&rules);
                put(&mut plan, run_rel, json_bytes(&kept));
            }
        }
        // Memory.md（実行）: 写し先に無いときだけ seed する。
        let memory = ConfigFileKind::Memory.file_name();
        let source_memory = source_ws.join(&rel).join(memory);
        if source_memory.is_file() && !out_ws.join(&rel).join(memory).exists() {
            put(&mut plan, ws_rel.join(&rel).join(memory), read(&source_memory)?);
            report.seeded_memories.push(id.to_string());
        }
    }
    for name in SHELF_COPIED {
        mirror(&mut plan, &source.data_dir().join(name), PathBuf::from(name))?;
    }
    put(&mut plan, PathBuf::from(APPROVALS_FILE), carried_file(carried).into_bytes());
    let manifest = BakeManifest {
        baked_at_ms: now_ms(),
        app_version: req.app_version.clone(),
        source_village_id: village_id,
        source_time_zone,
        maps,
    };
    put(&mut plan, PathBuf::from(BAKE_FILE), json_bytes(&manifest));

    // 12. --env-out（Spec 66）: 鍵の集合とストアの読みと既存の .env の分類も、ここ（計画の段）で済ませる。
    let env_plan = match &req.env_out {
        None => None,
        Some(path) => {
            let wanted = env_wanted(
                &world,
                &source_ws,
                &agent_ids,
                source.data_dir(),
                &manifest.source_time_zone,
                secrets,
            )
            .await?;
            let existing = if path.is_file() {
                Some(std::fs::read_to_string(path).map_err(|err| {
                    BakeError::OutState(format!("--env-out {} が読めません: {err}", path.display()))
                })?)
            } else {
                None
            };
            Some(env_file::plan(
                existing.as_deref(),
                &wanted,
                &mut crate::mcp_server::new_door_token,
            ))
        }
    };

    // ---- ここから適用。上で止まる理由は全部出し終えている。 ----
    apply(&plan, &req.out, req.update, &mut report)?;
    if let (Some(path), Some((text, env_report))) = (&req.env_out, env_plan) {
        write_env(path, &text)?;
        push_env_warnings(&env_report, &mut report);
        report.env = Some(env_report);
    }
    Ok(report)
}

/// 書き出す鍵（Spec 66 D3）: 村の個体が使う keyring のテンプレート / 村の有効な http の MCP の参照 /
/// 条件つきで Jev / 扉の合鍵 / `TZ`。**数え方は既存の関数から組む**（2 つ目を作らない）。
async fn env_wanted(
    world: &PersistedWorld,
    source_ws: &Path,
    agent_ids: &[AgentId],
    data_dir: &Path,
    time_zone: &str,
    secrets: &dyn SecretStore,
) -> Result<Vec<Wanted>, BakeError> {
    let used: BTreeSet<&str> = world.agents.iter().map(|a| a.model_template_id.as_str()).collect();
    let mut keys: Vec<(String, Kind)> = world
        .model_templates
        .iter()
        .filter(|t| t.credential == CredentialSource::Keyring && used.contains(t.id.as_str()))
        .map(|t| (t.id.as_str().to_owned(), Kind::Template))
        .collect();
    for (name, _) in crate::preflight::village_mcp_secret_refs(source_ws, agent_ids).await {
        keys.push((mcp_secret_key(&name), Kind::Mcp));
    }
    let jev = crate::jev_settings::JevSettingsStore::load(data_dir).config().enabled
        || world.judges.iter().any(|judge| judge.enabled);
    if jev {
        keys.push((crate::jev_settings::TOKEN_KEY.to_owned(), Kind::Jev));
    }
    // 画像生成（Spec 76 D10）。**Jev と同じく設定の意図で決める** — 接続先を選んでいれば、その接続先の
    // 鍵の行を書く（鍵が未登録なら空の行で、利用者が埋める）。読めない設定では書かない。
    let image_gen = crate::image_gen_settings::ImageGenSettingsStore::load(data_dir);
    if image_gen.blocked().is_none()
        && let Some(provider) = image_gen.config().provider
    {
        keys.push((crate::image_gen_settings::key_name(provider).to_owned(), Kind::ImageGen));
    }
    // 2 つの鍵が同じ変数名に写るなら、コンテナは起動しない（Spec 64 の 5）。.env も書かない。
    let mut all: Vec<&str> = keys.iter().map(|(key, _)| key.as_str()).collect();
    all.push(crate::boot::DOOR_TOKEN_KEY);
    let collisions = secret_name_collisions(all);
    if !collisions.is_empty() {
        return Err(BakeError::Io(format!(
            "2 つの鍵が同じ環境変数名になります（コンテナは起動しません。テンプレート ID か ${{secret:NAME}} の名前を変えてください）: {}",
            collisions
                .iter()
                .map(|c| format!("{} ← {}", c.variable, c.keys.join(", ")))
                .collect::<Vec<_>>()
                .join("; ")
        )));
    }
    let mut wanted = vec![Wanted {
        name: "TZ".to_owned(),
        kind: Kind::Tz,
        value: Some(time_zone.to_owned()),
    }];
    for (key, kind) in keys {
        let value = secrets.get(&key).map_err(|err| {
            BakeError::Io(format!("資格情報ストアが読めません（{key}）: {err}"))
        })?;
        wanted.push(Wanted { name: env_secret_name(&key), kind, value });
    }
    wanted.push(Wanted {
        name: env_secret_name(crate::boot::DOOR_TOKEN_KEY),
        kind: Kind::Door,
        value: None,
    });
    Ok(wanted)
}

/// `.env` を一時ファイル + rename で書く。親フォルダが無ければ作る。Unix では 0600（Spec 66 D7 —
/// 同じ機械の他のユーザー対策。配布とバックアップへの備えは「写しの外だけ」が持つ）。
fn write_env(path: &Path, text: &str) -> Result<(), BakeError> {
    let io = |what: &str, at: &Path, err: std::io::Error| {
        BakeError::Io(format!(".env を書けませんでした（{what} {}）: {err}", at.display()))
    };
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| io("mkdir", parent, e))?;
    }
    let tmp = path.with_file_name(format!(
        ".{}.bake-tmp",
        path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()
    ));
    std::fs::write(&tmp, text).map_err(|e| io("write", &tmp, e))?;
    restrict_permissions(&tmp);
    std::fs::rename(&tmp, path).map_err(|e| io("rename", path, e))?;
    Ok(())
}

/// `.env` の報告を警告へ写す（名前だけ。`TZ` の違いだけ両方の時刻帯の名前）。
fn push_env_warnings(env: &EnvReport, report: &mut BakeReport) {
    let mut push = |code: &'static str, message: String| {
        report.warnings.push(BakeWarning { code, message });
    };
    for name in &env.missing {
        push(
            warning_codes::ENV_SECRET_MISSING,
            format!("{name} は資格情報ストアに無いので、.env には名前だけをコメントで残しました"),
        );
    }
    for name in &env.unwritable {
        push(
            warning_codes::ENV_VALUE_UNWRITABLE,
            format!("{name} の値は .env に書けない文字（' か \\ か改行）を含むので書いていません。この 1 行だけ手で書いてください"),
        );
    }
    for name in &env.differs {
        push(
            warning_codes::ENV_VALUE_DIFFERS,
            format!("{name} の値が資格情報ストアと違います（書き換えていません）"),
        );
    }
    for name in &env.unused {
        push(
            warning_codes::ENV_UNUSED,
            format!("{name} は村が要らなくなった鍵です（消していません。要らなければ手で消してください）"),
        );
    }
    for name in &env.commented_out {
        push(
            warning_codes::ENV_COMMENTED_OUT,
            format!("{name} はコメントで止められています（触っていません）"),
        );
    }
    if let Some((existing, source)) = &env.tz_differs {
        push(
            warning_codes::ENV_TZ_DIFFERS,
            format!("TZ が {existing} で、村を作った端末の時刻帯 {source} と違います（書き換えていません）"),
        );
    }
}

/// `child` が `parent` と同じか、その下か（Spec 66 D1）。両方とも「存在する最も近い祖先を
/// `canonicalize` + 残りの成分」に直してから成分単位で比べる（`..` もシンボリックリンクも解ける。
/// まだ無い `--out` でも比べられる）。Windows では大文字小文字を無視する。
fn is_same_or_inside(child: &Path, parent: &Path) -> bool {
    let child = resolved(child);
    let parent = resolved(parent);
    let key = |p: &Path| -> Vec<String> {
        p.components()
            .map(|c| {
                let s = c.as_os_str().to_string_lossy().into_owned();
                if cfg!(windows) { s.to_lowercase() } else { s }
            })
            .collect()
    };
    let (child, parent) = (key(&child), key(&parent));
    child.len() >= parent.len() && child[..parent.len()] == parent[..]
}

/// 成分を左から 1 つずつ足し、実在する間は `canonicalize` し直す。`..` は 1 つ戻す — 手前が実在すれば
/// canonicalize 済み（シンボリックリンクが解けている）なので本当の親へ、実在しなければ字面で戻る
/// （無いフォルダはシンボリックリンクになれないので、字面の解決が書き込むときの道筋と一致する）。
/// 後ろから「実在する祖先」を探す形は、末尾が `..` の道筋（`deploy/..`）で `file_name()` が無く止まり、
/// Unix では `deploy` が無いと `..` が解けずに残った（Windows は Win32 が字面で解くので通っていた）。
fn resolved(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut base = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                base.pop();
            }
            // 接頭辞と根は canonicalize しない（Windows の `C:` 単独はドライブの現在のフォルダを指す）。
            Component::Prefix(_) | Component::RootDir => base.push(component),
            Component::Normal(_) => {
                base.push(component);
                if let Ok(real) = std::fs::canonicalize(&base) {
                    base = real;
                }
            }
        }
    }
    base
}

/// `--map` の検査（2）。元は空でない、先は `/` で始まり `\` を含まない、同じ元は 2 度書かない。
fn validate_maps(maps: &[PathMap]) -> Result<(), BakeError> {
    let mut seen = HashSet::new();
    for map in maps {
        if map.from.trim().is_empty() || map.to.trim().is_empty() {
            return Err(BakeError::Usage(format!("--map の元と先は空にできません: {}={}", map.from, map.to)));
        }
        if !map.to.starts_with('/') || map.to.contains('\\') {
            return Err(BakeError::Usage(format!(
                "--map の先はコンテナの中の絶対パス（/ で始まる）です: {}",
                map.to
            )));
        }
        let key = normalized(&map.from);
        if !seen.insert(key.trim_end_matches('/').to_owned()) {
            return Err(BakeError::Usage(format!("--map の元が 2 回あります: {}", map.from)));
        }
    }
    Ok(())
}

/// 元が Windows 形か（ドライブ文字か `\` で始まる）。
fn windows_form(path: &str) -> bool {
    let bytes = path.as_bytes();
    (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
        || path.starts_with('\\')
}

/// 照合用の形。Windows 形は区切りを `/` へ・ASCII を小文字へ（どちらもバイト数を変えない）。
fn normalized(path: &str) -> String {
    if windows_form(path) {
        path.replace('\\', "/").to_ascii_lowercase()
    } else {
        path.to_owned()
    }
}

/// パスを置き換える（D2 の 3）。**最長前方一致・パス成分の境界で切る**。当たらなければ `None`。
pub fn map_path(value: &str, maps: &[PathMap]) -> Option<String> {
    let target = normalized(value);
    let mut best: Option<(&PathMap, usize)> = None;
    for map in maps {
        // 照合は「元の形」で決める（値が Windows 形でも、元が Unix 形なら当たらない）。
        if windows_form(&map.from) != windows_form(value) {
            continue;
        }
        let from = normalized(&map.from);
        let from = from.trim_end_matches('/');
        let hit = target == from
            || (target.starts_with(from) && target[from.len()..].starts_with('/'));
        if hit && best.is_none_or(|(_, len)| from.len() > len) {
            best = Some((map, from.len()));
        }
    }
    let (map, len) = best?;
    let rest = value[len..].replace('\\', "/");
    let mapped = format!("{}{}", map.to.trim_end_matches('/'), rest);
    Some(if mapped.is_empty() { "/".to_owned() } else { mapped })
}

fn map_world_paths(
    world: &mut PersistedWorld,
    maps: &[PathMap],
    mapped: &mut usize,
    unmapped: &mut Vec<String>,
) {
    for agent in &mut world.agents {
        if let Some(dir) = agent.work_dir.as_mut().filter(|d| !d.trim().is_empty()) {
            match map_path(dir, maps) {
                Some(next) => {
                    *dir = next;
                    *mapped += 1;
                }
                None => unmapped.push(format!("agents[{}].workDir = {dir}", agent.id)),
            }
        }
        for (i, source) in agent.rag_sources.iter_mut().enumerate() {
            match map_path(source, maps) {
                Some(next) => {
                    *source = next;
                    *mapped += 1;
                }
                None => unmapped.push(format!("agents[{}].ragSources[{i}] = {source}", agent.id)),
            }
        }
    }
}

/// 予定の前判定と後判定（この順）。承認の数え方（D4）と置き換えで同じ並びを使う。
fn task_probes(task: &ScheduledTask) -> impl Iterator<Item = &ScheduleProbe> {
    task.probe
        .iter()
        .chain(task.acceptance.as_ref().map(|acceptance| &acceptance.probe))
}

fn map_schedule_paths(
    tasks: &mut [ScheduledTask],
    maps: &[PathMap],
    mapped: &mut usize,
    unmapped: &mut Vec<String>,
) {
    for task in tasks {
        let id = task.id.clone();
        let probes = task
            .probe
            .iter_mut()
            .map(|p| ("probe", p))
            .chain(task.acceptance.as_mut().map(|a| ("acceptance", &mut a.probe)));
        for (which, probe) in probes {
            let Some(cwd) = probe.cwd.as_mut().filter(|c| !c.trim().is_empty()) else {
                continue;
            };
            match map_path(cwd, maps) {
                Some(next) => {
                    *cwd = next;
                    *mapped += 1;
                }
                None => unmapped.push(format!("schedules[{id}].{which}.cwd = {cwd}")),
            }
        }
    }
}

/// 目標の完了の検査の `cwd` を置き換える（前判定と同じ規則。置き換え漏れは集めて止める）。
fn map_goal_paths(goals: &mut [Goal], maps: &[PathMap], mapped: &mut usize, unmapped: &mut Vec<String>) {
    for goal in goals {
        let id = goal.id.clone();
        let Some(cwd) = goal
            .done_check
            .as_mut()
            .and_then(|probe| probe.cwd.as_mut())
            .filter(|c| !c.trim().is_empty())
        else {
            continue;
        };
        match map_path(cwd, maps) {
            Some(next) => {
                *cwd = next;
                *mapped += 1;
            }
            None => unmapped.push(format!("goals[{id}].doneCheck.cwd = {cwd}")),
        }
    }
}

/// 写し先の実行の欄（状態・累計・提案・置き換えの数）を目標の id ごとに残す。設計の欄は GUI のまま。
/// GUI に無くなった目標は落として名指しする（`merge_consumed` と同じ組み方）。
fn merge_goal_state(goals: &mut [Goal], target: &[Goal], report: &mut BakeReport) {
    let kept: BTreeMap<&str, &Goal> = target.iter().map(|goal| (goal.id.as_str(), goal)).collect();
    let live: BTreeSet<String> = goals.iter().map(|goal| goal.id.clone()).collect();
    for goal in goals.iter_mut() {
        if let Some(state) = kept.get(goal.id.as_str()) {
            goal.status = state.status;
            goal.spent = state.spent;
            goal.pending_proposal.clone_from(&state.pending_proposal);
            goal.proposals_replaced = state.proposals_replaced;
        }
    }
    for old in target.iter().filter(|goal| !live.contains(&goal.id)) {
        report.warnings.push(BakeWarning {
            code: warning_codes::GOAL_STATE_DROPPED,
            message: format!(
                "目標 {} は GUI に無いので、写し先の状態と累計（{} トークン）を落としました（メモのファイルは残ります）",
                old.id, old.spent
            ),
        });
    }
}

/// 鍵らしいヘッダーの名前（D2 の 4）。**推測の規則で保証ではない**。
fn secret_like_header(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "authorization"
            | "proxy-authorization"
            | "cookie"
            | "x-api-key"
            | "x-auth-token"
            | "api-key"
    ) || ["-key", "-token", "-secret", "-password"]
        .iter()
        .any(|suffix| lower.ends_with(suffix))
}

/// 鍵らしい環境変数の名前（2026-10-30 の監査 9）。`_` を `-` に読み替えて [`secret_like_header`] と
/// 同じ規則（`OUTCASTS_API_KEY` → `outcasts-api-key`）に、変数名でよく使う単語だけの形を足す。
/// **推測の規則で保証ではない**。
fn secret_like_env(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(lower.as_str(), "token" | "secret" | "password" | "apikey" | "api_key")
        || secret_like_header(&lower.replace('_', "-"))
}

/// `headers` と stdio の `env` の平文の鍵（**有効と無効の両方** — ファイルの中身は有効に関わらず写る）。
///
/// `env` は `${secret:…}` を展開しない（契約 7 — 展開は `headers` だけ）ので、値に参照が書かれて
/// いても鍵として数える。通すには値を消すか `--allow-plaintext-headers`（stdio のサーバーは
/// コンテナでは動かないので、写しに鍵を持ち込む理由が無い）。
fn plaintext_headers(files: &[(String, McpConfig)]) -> Vec<String> {
    let mut found = Vec::new();
    for (label, config) in files {
        for (server, entry) in &config.servers {
            match entry {
                McpServerConfig::Http(http) => {
                    for (name, value) in &http.headers {
                        if secret_like_header(name) && !value.contains("${secret:") {
                            found.push(format!("{label}: {server} / {name}"));
                        }
                    }
                }
                McpServerConfig::Stdio(stdio) => {
                    for name in stdio.env.keys() {
                        if secret_like_env(name) {
                            found.push(format!("{label}: {server} / env {name}"));
                        }
                    }
                }
            }
        }
    }
    found
}

/// 文字列に Windows の絶対パスらしい並びがあるか（`X:\` / `X:/` / `\\`）。
fn has_windows_path(text: &str) -> bool {
    let bytes = text.as_bytes();
    if text.contains("\\\\") {
        return true;
    }
    bytes.windows(3).enumerate().any(|(i, w)| {
        w[0].is_ascii_alphabetic()
            && w[1] == b':'
            && (w[2] == b'\\' || w[2] == b'/')
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
    })
}

fn free_text_warnings(
    source_ws: &Path,
    agent_ids: &[AgentId],
    mcp_files: &[(String, McpConfig)],
    policies: &BTreeMap<AgentId, Option<CommandPolicy>>,
    tasks: &[ScheduledTask],
    goals: &[Goal],
    report: &mut BakeReport,
) {
    let mut places: Vec<String> = Vec::new();
    for id in agent_ids {
        for file in [ConfigFileKind::Soul.file_name(), LEGACY_CONSTRUCT_FILE, LEGACY_SKILL_FILE] {
            let path = agent_dir(source_ws, id).join(file);
            if std::fs::read_to_string(&path).is_ok_and(|text| has_windows_path(&text)) {
                places.push(format!("{AGENTS_DIR}/{id}/{file}"));
            }
        }
    }
    // スキルの SKILL.md（Spec 83）。付属ファイルは名指ししない（中身の形を知らない）。
    if let Ok(entries) = std::fs::read_dir(source_ws.join(SKILLS_DIR)) {
        let mut names: Vec<String> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        for name in names {
            let path = source_ws.join(SKILLS_DIR).join(&name).join(SKILL_FILE);
            if std::fs::read_to_string(&path).is_ok_and(|text| has_windows_path(&text)) {
                places.push(format!("{SKILLS_DIR}/{name}/{SKILL_FILE}"));
            }
        }
    }
    for (label, config) in mcp_files {
        for (server, entry) in &config.servers {
            let McpServerConfig::Stdio(stdio) = entry else {
                continue;
            };
            if has_windows_path(&stdio.command) {
                places.push(format!("{label}: {server}.command"));
            }
            if stdio.args.iter().any(|a| has_windows_path(a)) {
                places.push(format!("{label}: {server}.args"));
            }
            for (key, value) in &stdio.env {
                if has_windows_path(value) {
                    places.push(format!("{label}: {server}.env.{key}"));
                }
            }
        }
    }
    for (id, policy) in policies {
        let Some(policy) = policy else { continue };
        if policy.allow.iter().chain(&policy.deny).any(|p| has_windows_path(p)) {
            places.push(format!("{AGENTS_DIR}/{id}/run.json: allow / deny"));
        }
    }
    for task in tasks {
        for probe in task_probes(task) {
            if has_windows_path(&probe.command) || probe.args.iter().any(|a| has_windows_path(a)) {
                places.push(format!("schedules[{}]: command / args", task.id));
            }
        }
    }
    for goal in goals {
        if let Some(probe) = &goal.done_check
            && (has_windows_path(&probe.command) || probe.args.iter().any(|a| has_windows_path(a)))
        {
            places.push(format!("goals[{}].doneCheck: command / args", goal.id));
        }
    }
    for place in places {
        report.warnings.push(BakeWarning {
            code: warning_codes::FREE_TEXT_WINDOWS_PATH,
            message: format!("{place} に Windows の絶対パスがあります（自由記述なので書き換えていません）"),
        });
    }
}

/// 写しに入る OAuth の MCP のエントリを名指す（Spec 67 D8。止めない）。認可の記録（リフレッシュ
/// トークン）は資格情報ストアにあり、`--env-out` でも書き出さない — コンテナでは回ったトークンを
/// 書き戻せないので、写しの起動前検査が `MCP_OAUTH_HEADLESS` で止める。
fn oauth_warnings(mcp_files: &[(String, McpConfig)], report: &mut BakeReport) {
    for (label, config) in mcp_files {
        for (server, entry) in &config.servers {
            if let McpServerConfig::Http(http) = entry
                && http.auth.is_some()
                && http.enabled
            {
                report.warnings.push(BakeWarning {
                    code: warning_codes::MCP_OAUTH_IN_COPY,
                    message: format!(
                        "{label}: {server} は OAuth の認可で繋ぐエントリです。コンテナ（--secrets env）では動きません\
                         （起動前検査が MCP_OAUTH_HEADLESS で止めます）。使わないなら enabled: false にしてください"
                    ),
                });
            }
        }
    }
}

/// 写し先の消化の記録を予定の id ごとに残す。GUI に無くなった予定の記録は落として名指しする。
fn merge_consumed(tasks: &mut [ScheduledTask], target: &[ScheduledTask], report: &mut BakeReport) {
    let kept: BTreeMap<&str, Option<u64>> = target
        .iter()
        .map(|t| (t.id.as_str(), t.last_consumed_due_ms))
        .collect();
    let live: BTreeSet<String> = tasks.iter().map(|t| t.id.clone()).collect();
    for task in tasks.iter_mut() {
        // 繰り返しの予定は写し先の記録を残す。1 回きりは、GUI とコンテナのどちらかで済んでいれば済み
        // （記録の大きいほう）— GUI で走り終えた予定をコンテナでもう一度発火させない。
        let target = kept.get(task.id.as_str()).copied().flatten();
        task.last_consumed_due_ms = if task.is_done() {
            task.last_consumed_due_ms.max(target)
        } else {
            target
        };
    }
    for old in target.iter().filter(|t| !live.contains(&t.id)) {
        if old.last_consumed_due_ms.is_some() {
            report.warnings.push(BakeWarning {
                code: warning_codes::CONSUMED_RECORD_DROPPED,
                message: format!("予定 {} は GUI に無いので、写し先の消化の記録を落としました", old.id),
            });
        }
    }
}

fn agent_dir(workspace: &Path, id: &AgentId) -> PathBuf {
    workspace.join(AGENTS_DIR).join(id.as_str())
}

fn json_bytes<T: Serialize>(value: &T) -> Vec<u8> {
    serde_json::to_string_pretty(value)
        .expect("村の型は必ず直列化できる")
        .into_bytes()
}

fn put(plan: &mut Plan, rel: PathBuf, bytes: Vec<u8>) {
    plan.insert(rel, Some(bytes));
}

fn read(path: &Path) -> Result<Vec<u8>, BakeError> {
    std::fs::read(path).map_err(|err| BakeError::Io(format!("{} が読めません: {err}", path.display())))
}

/// 設計のファイルを写す。元に無ければ写し先から消す（GUI で消えたものは写しでも消える）。
fn mirror(plan: &mut Plan, source: &Path, rel: PathBuf) -> Result<(), BakeError> {
    if source.is_file() {
        plan.insert(rel, Some(read(source)?));
    } else {
        plan.insert(rel, None);
    }
    Ok(())
}

/// フォルダを丸ごと写す（Spec 83 D9 の `skills/`）。元のふつうのファイルはすべて写し、写し先にだけ
/// あるファイルは消す（[`mirror`] と同じく、GUI で消えたものは写しでも消える）。**リンクは辿らず写さない**
/// — 元の村の外を写しへ持ち込まない（黒板がリンクを断るのと同じ規律）。空になったフォルダは残る。
fn mirror_tree(plan: &mut Plan, source_root: &Path, out_root: &Path, rel_root: &Path) -> Result<(), BakeError> {
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    for rel in regular_files(source_root)? {
        plan.insert(rel_root.join(&rel), Some(read(&source_root.join(&rel))?));
        seen.insert(rel);
    }
    if out_root.is_dir() {
        for rel in regular_files(out_root)? {
            if !seen.contains(&rel) {
                plan.insert(rel_root.join(rel), None);
            }
        }
    }
    Ok(())
}

/// `root` の下のふつうのファイルを、`root` からの相対パスで並べる（無ければ空）。リンクは数えない。
fn regular_files(root: &Path) -> Result<Vec<PathBuf>, BakeError> {
    let mut out = Vec::new();
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        let dir = root.join(&rel);
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound && rel.as_os_str().is_empty() => return Ok(out),
            Err(err) => return Err(BakeError::Io(format!("{} が読めません: {err}", dir.display()))),
        };
        for entry in entries {
            let entry = entry.map_err(|err| BakeError::Io(format!("{} が読めません: {err}", dir.display())))?;
            let kind = entry
                .file_type()
                .map_err(|err| BakeError::Io(format!("{} が読めません: {err}", entry.path().display())))?;
            let child = rel.join(entry.file_name());
            if kind.is_dir() {
                stack.push(child);
            } else if kind.is_file() {
                out.push(child);
            }
        }
    }
    out.sort();
    Ok(out)
}

fn is_empty_dir(path: &Path) -> bool {
    std::fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none())
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// 計画を書く。初回は一時フォルダに組んでから入れ替える（途中で止まっても写し先に半端な村を
/// 残さない）。再 `bake` は 1 ファイルずつ一時ファイル + rename。
fn apply(plan: &Plan, out: &Path, update: bool, report: &mut BakeReport) -> Result<(), BakeError> {
    let io = |what: &str, path: &Path, err: std::io::Error| {
        BakeError::Io(format!("写しを書けませんでした（{what} {}）: {err}", path.display()))
    };
    let root = if update {
        out.to_path_buf()
    } else {
        let name = out
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "bake".to_owned());
        let staging = out.with_file_name(format!(".{name}.baking-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&staging);
        staging
    };
    for (rel, bytes) in plan {
        let path = root.join(rel);
        let shown = rel.to_string_lossy().replace('\\', "/");
        match bytes {
            Some(bytes) => {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| io("mkdir", parent, e))?;
                }
                let tmp = path.with_file_name(format!(
                    ".{}.bake-tmp",
                    path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()
                ));
                std::fs::write(&tmp, bytes).map_err(|e| io("write", &tmp, e))?;
                std::fs::rename(&tmp, &path).map_err(|e| io("rename", &path, e))?;
                if rel == Path::new(APPROVALS_FILE) {
                    restrict_permissions(&path);
                }
                report.written.push(shown);
            }
            None => {
                if path.is_file() {
                    std::fs::remove_file(&path).map_err(|e| io("remove", &path, e))?;
                    report.removed.push(shown);
                }
            }
        }
    }
    if !update {
        if out.exists() {
            // 空のフォルダだけがここへ来る（空でなければ計画の段で 11）。
            std::fs::remove_dir(out).map_err(|e| io("rmdir", out, e))?;
        }
        std::fs::rename(&root, out).map_err(|e| io("rename", out, e))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn maps(pairs: &[(&str, &str)]) -> Vec<PathMap> {
        pairs
            .iter()
            .map(|(from, to)| PathMap { from: (*from).to_owned(), to: (*to).to_owned() })
            .collect()
    }

    /// 最長前方一致・成分の境界・Windows 形は大文字小文字と区切りを無視する。
    #[test]
    fn paths_map_by_the_longest_prefix_on_component_boundaries() {
        let m = maps(&[
            ("D:\\Github", "/work"),
            ("D:\\Github\\Outcasts-MathLab", "/work/mathlab"),
            ("D:\\ManualeRAG", "/work/manuale-rag/"),
        ]);
        assert_eq!(map_path("D:\\Github\\Outcasts-MathLab", &m).as_deref(), Some("/work/mathlab"));
        assert_eq!(
            map_path("d:\\github\\outcasts-mathlab\\sub\\x", &m).as_deref(),
            Some("/work/mathlab/sub/x")
        );
        assert_eq!(map_path("D:/Github/Other", &m).as_deref(), Some("/work/Other"));
        assert_eq!(map_path("D:\\ManualeRAG", &m).as_deref(), Some("/work/manuale-rag"));
        assert_eq!(map_path("D:\\GithubX", &m), None, "成分の途中では当てない");
        assert_eq!(map_path("E:\\Github", &m), None);
        // Unix 形は大文字小文字を区別し、Windows 形の元には当たらない。
        let unix = maps(&[("/home/me/work", "/work")]);
        assert_eq!(map_path("/home/me/work/a", &unix).as_deref(), Some("/work/a"));
        assert_eq!(map_path("/home/me/Work/a", &unix), None);
        assert_eq!(map_path("/home/me/work", &maps(&[("D:\\x", "/x")])), None);
        // 先が / なら値そのものは / になる。
        assert_eq!(map_path("D:\\root", &maps(&[("D:\\root", "/")])).as_deref(), Some("/"));
    }

    /// `--map` の検査: 空・先が絶対パスでない・同じ元の重複は 2。
    #[test]
    fn maps_are_validated() {
        assert!(validate_maps(&maps(&[("D:\\a", "/a"), ("D:\\b", "/b")])).is_ok());
        for bad in [
            maps(&[("", "/a")]),
            maps(&[("D:\\a", "a")]),
            maps(&[("D:\\a", "/a\\b")]),
            maps(&[("D:\\a", "/a"), ("d:/A/", "/b")]),
        ] {
            assert!(matches!(validate_maps(&bad), Err(BakeError::Usage(_))), "{bad:?}");
        }
    }

    /// 鍵らしいヘッダーの名前（推測の規則）。
    #[test]
    fn secret_like_header_names() {
        for name in [
            "Authorization",
            "COOKIE",
            "X-Api-Key",
            "x-auth-token",
            "Api-Key",
            "X-Service-Token",
            "my-secret",
            "db-password",
        ] {
            assert!(secret_like_header(name), "{name}");
        }
        for name in ["Accept", "Content-Type", "X-Request-Id", "User-Agent"] {
            assert!(!secret_like_header(name), "{name}");
        }
    }

    /// Windows の絶対パスらしい並び。URL のスキームや時刻は当てない。
    #[test]
    fn windows_paths_in_free_text() {
        for text in ["D:\\Github\\x", "see C:/Users/me", "(E:\\a)", "\\\\server\\share"] {
            assert!(has_windows_path(text), "{text}");
        }
        for text in ["https://example.com/a", "12:30", "/work/mathlab", "ab:\\x", "Note: done"] {
            assert!(!has_windows_path(text), "{text}");
        }
    }
}
