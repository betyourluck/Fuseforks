//! Tauri IPC コマンド。
//!
//! この層は**薄い転送層**に徹する。判断はすべて [`fuseforks_core::Orchestrator`] 側にあり、
//! ここでやるのは引数の受け取りと戻り値の受け渡しだけ。
//! ロジックがこちらへ滲むと、GUI を起動しないと検証できない挙動が生まれる。
//!
//! エラーは [`CoreError`] のまま返す。`Serialize` 実装が
//! `{ code, message, detail, agentId, retryable }` へ落とすので、
//! フロントは `code` で分岐し `message` を表示できる。

use std::collections::{BTreeMap, HashMap};

use fuseforks_core::model::{
    AgentGroup, AgentGroupId, AgentId, AgentMessage, AgentRole, AgentRoleId, AgentSnapshot,
    AgentSpec, ConfigFileKind, ModelTemplate, ModelTemplateId, TopologyEdge,
};
use fuseforks_core::world::TopologyPosition;
use fuseforks_core::{CoreError, CoreResult};
use tauri::State;

use crate::state::AppState;

// ---- 起動ハンドシェイク -------------------------------------------------------

/// 起動の進み具合。フロントの「初期起動中…」の覆いが判断に使う。
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BootStatus {
    /// 初期化が完了し、全コマンドが使える状態か。
    pub ready: bool,
    /// 初期化の失敗理由。`null` なら失敗していない（進行中か完了）。
    pub error: Option<String>,
    /// 失敗の印（Spec 64 D3）。村を別のプロセスが開いているときだけ
    /// `VILLAGE_LOCKED`。画面はこれで文言（ja / en）を選び、他は `error` の原文を出す。
    pub error_code: Option<&'static str>,
}

/// 初期化が終わったかを答える。
///
/// **このコマンドだけは `State<AppState>` を要求しない。** 初期化はバックグラウンド
/// で走っており、完了までは `AppState` が manage されていない — その間に
/// `State<AppState>` を引くコマンドを呼ぶと抽出の段階で失敗する。フロントは
/// これで `ready` を確認してから他のコマンドを呼び始める契約。
#[tauri::command]
pub fn boot_status(app: tauri::AppHandle) -> BootStatus {
    use tauri::Manager;
    let ready = app.try_state::<AppState>().is_some();
    let failure = app
        .try_state::<crate::state::BootError>()
        .and_then(|slot| slot.0.lock().ok().and_then(|guard| guard.clone()));
    BootStatus {
        ready,
        error: failure.as_ref().map(|f| f.message.clone()),
        error_code: failure.and_then(|f| f.code),
    }
}

// ---- 参照系 -----------------------------------------------------------------

/// 登録済みエージェントを表示順で返す。
#[tauri::command]
pub async fn list_agents(state: State<'_, AppState>) -> CoreResult<Vec<AgentSnapshot>> {
    Ok(state.host.orchestrator.snapshots().await)
}

/// トポロジーの全辺を返す。
#[tauri::command]
pub async fn list_topology(state: State<'_, AppState>) -> CoreResult<Vec<TopologyEdge>> {
    Ok(state.host.orchestrator.edges().await)
}

/// 接続マップの保存済みノード座標を返す。
#[tauri::command]
pub async fn list_topology_positions(
    state: State<'_, AppState>,
) -> CoreResult<HashMap<AgentId, TopologyPosition>> {
    Ok(state.host.orchestrator.topology_positions().await.into_iter().collect())
}

/// メッセージログを返す。`limit` 指定時は末尾からその件数。
#[tauri::command]
pub async fn list_messages(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> CoreResult<Vec<AgentMessage>> {
    Ok(state.host.orchestrator.message_log(limit).await)
}

/// plan 波の記録を返す（Spec 08 — 波ペイン。古い順・実行中の波も含む）。
#[tauri::command]
pub async fn list_plan_waves(
    state: State<'_, AppState>,
) -> CoreResult<Vec<fuseforks_core::plan::PlanWaveRecord>> {
    Ok(state.host.orchestrator.list_plan_waves().await)
}

/// 作業状況の盤の写しを返す（Spec 88。古い順・走っている依頼も含む）。
#[tauri::command]
pub async fn list_activity(
    state: State<'_, AppState>,
) -> CoreResult<Vec<fuseforks_core::activity::ActivityRequest>> {
    Ok(state.host.orchestrator.list_activity())
}

/// ツール呼び出し 1 件の中身を返す（Spec 57 — 会話ペインの行を開いたとき）。
///
/// **`None` は「押し出された / 会話を切り替えた」でエラーではない。**
/// 引数と出力はここでしか外へ出ない — イベントにもログにも保存先にも載らない。
#[tauri::command]
pub async fn get_tool_call(
    state: State<'_, AppState>,
    call_id: u64,
) -> CoreResult<Option<fuseforks_core::tool_calls::ToolCallDetail>> {
    Ok(state.host.orchestrator.tool_call(call_id))
}

/// エージェント別のトークン消費量を返す（Rayon で集計）。
#[tauri::command]
pub async fn token_usage(state: State<'_, AppState>) -> CoreResult<HashMap<AgentId, u64>> {
    state.host.orchestrator.token_usage_by_agent().await
}

/// 登録済みモデルテンプレートを返す。
#[tauri::command]
pub async fn list_model_templates(state: State<'_, AppState>) -> CoreResult<Vec<ModelTemplate>> {
    Ok(state.host.orchestrator.templates().await)
}

// ---- 定義の編集 -------------------------------------------------------------

/// エージェントを登録する。
#[tauri::command]
pub async fn create_agent(
    state: State<'_, AppState>,
    spec: AgentSpec,
) -> CoreResult<AgentSnapshot> {
    state.host.orchestrator.create_agent(spec).await
}

/// エージェント定義を差し替える。
#[tauri::command]
pub async fn update_agent(
    state: State<'_, AppState>,
    spec: AgentSpec,
) -> CoreResult<AgentSnapshot> {
    state.host.orchestrator.update_agent(spec).await
}

/// エージェントを削除する。稼働中なら停止してから消す。
#[tauri::command]
pub async fn delete_agent(state: State<'_, AppState>, agent_id: AgentId) -> CoreResult<()> {
    state.host.orchestrator.delete_agent(&agent_id).await
}

/// 接続先を差し替える（グラフ上の辺の付け替え）。
#[tauri::command]
pub async fn set_connections(
    state: State<'_, AppState>,
    agent_id: AgentId,
    targets: Vec<AgentId>,
) -> CoreResult<()> {
    state.host.orchestrator.set_connections(&agent_id, targets).await
}

/// 左ペインの並び順を確定する。
#[tauri::command]
pub async fn reorder_agents(state: State<'_, AppState>, order: Vec<AgentId>) -> CoreResult<()> {
    state.host.orchestrator.reorder_agents(&order).await
}

/// 接続マップ上で移動したノードの座標を保存する。
#[tauri::command]
pub async fn set_topology_position(
    state: State<'_, AppState>,
    agent_id: AgentId,
    position: TopologyPosition,
) -> CoreResult<()> {
    state
        .host.orchestrator
        .set_topology_position(&agent_id, position)
        .await
}

/// 接続マップの複数ノードの座標をまとめて保存する（「重なりをほどく」）。
#[tauri::command]
pub async fn set_topology_positions(
    state: State<'_, AppState>,
    positions: BTreeMap<AgentId, TopologyPosition>,
) -> CoreResult<()> {
    state
        .host.orchestrator
        .set_topology_positions(&positions)
        .await
}

/// モデルテンプレートを登録または更新する。
#[tauri::command]
pub async fn upsert_model_template(
    state: State<'_, AppState>,
    template: ModelTemplate,
) -> CoreResult<()> {
    state.host.orchestrator.upsert_template(template).await
}

/// モデルテンプレートを削除する。参照中のエージェントが居れば拒否される。
#[tauri::command]
pub async fn delete_model_template(
    state: State<'_, AppState>,
    template_id: ModelTemplateId,
) -> CoreResult<()> {
    state.host.orchestrator.remove_template(&template_id).await
}

// ---- 役職 (Spec 14) ---------------------------------------------------------

/// 登録済みの役職一覧。
#[tauri::command]
pub async fn list_roles(state: State<'_, AppState>) -> CoreResult<Vec<AgentRole>> {
    Ok(state.host.orchestrator.list_roles().await)
}

/// 役職を登録または更新する。
///
/// **既存のサーヴァントには何も起きない**（role_contract 凍結 4 — 流し込みの
/// 発火点は新規作成ただ 1 つ）。中身はコピー済みなので、変わるのは表示名を
/// 参照しているバッジと顔ぶれだけ。
#[tauri::command]
pub async fn upsert_role(state: State<'_, AppState>, role: AgentRole) -> CoreResult<()> {
    state.host.orchestrator.upsert_role(role).await
}

/// 役職を削除する。**参照中でも拒まない**（モデルテンプレートとの決定的な差）。
///
/// 役職はコピー済みなので、消してもサーヴァントの動作は変わらない —
/// バッジと顔ぶれの `[...]` が消えるだけ（role_contract 凍結 5）。
#[tauri::command]
pub async fn delete_role(state: State<'_, AppState>, role_id: AgentRoleId) -> CoreResult<()> {
    state.host.orchestrator.remove_role(&role_id).await
}

// ---- グループ（Spec 51） ----------------------------------------------------

/// グループの一覧（配列順 = 見出しの並び）。
#[tauri::command]
pub async fn list_groups(state: State<'_, AppState>) -> CoreResult<Vec<AgentGroup>> {
    Ok(state.host.orchestrator.list_groups().await)
}

/// グループを新設する。**id はコアが発行する**（UUID v4・再発行しない）。
#[tauri::command]
pub async fn create_group(state: State<'_, AppState>, name: String) -> CoreResult<AgentGroup> {
    state.host.orchestrator.create_group(&name).await
}

/// 改名 / 全体 ▶ のスイッチ。既存のサーヴァントには何も起きない。
#[tauri::command]
pub async fn upsert_group(state: State<'_, AppState>, group: AgentGroup) -> CoreResult<()> {
    state.host.orchestrator.upsert_group(group).await
}

/// グループの並び（見出しの並び）を振り直す。送られなかったグループは元の順で後ろへ残る。
#[tauri::command]
pub async fn reorder_groups(state: State<'_, AppState>, order: Vec<AgentGroupId>) -> CoreResult<()> {
    state.host.orchestrator.reorder_groups(&order).await
}

/// グループを削除する。**個体の `groupId` には触らない**（`group_contract` 凍結 3 —
/// 引けない id は無所属として描かれ、次に所属を書く操作で `null` へ正規化される）。
#[tauri::command]
pub async fn delete_group(state: State<'_, AppState>, group_id: AgentGroupId) -> CoreResult<()> {
    state.host.orchestrator.remove_group(&group_id).await
}

/// 判断役の一覧と有効かどうか（Spec 62。有効の述語は読むたびにコアが求める）。
#[tauri::command]
pub async fn list_judges(state: State<'_, AppState>) -> CoreResult<Vec<fuseforks_core::judge::JudgeView>> {
    Ok(state.host.orchestrator.judges().await)
}

/// 判断役を作る。**ID は画面が導く**（サーヴァントと同じ `deriveId`。衝突はコアも拒否する）。
/// `judge.toml` が無ければ雛形を書く。
#[tauri::command]
pub async fn create_judge(state: State<'_, AppState>, spec: fuseforks_core::model::JudgeSpec) -> CoreResult<()> {
    state.host.orchestrator.create_judge(spec).await
}

/// 判断役の表示名と並びを差し替える。
#[tauri::command]
pub async fn update_judge(state: State<'_, AppState>, spec: fuseforks_core::model::JudgeSpec) -> CoreResult<()> {
    state.host.orchestrator.update_judge(spec).await
}

/// 判断役を消す（線・座標・`judges/<id>/` も）。
#[tauri::command]
pub async fn delete_judge(state: State<'_, AppState>, judge_id: AgentId) -> CoreResult<()> {
    state.host.orchestrator.delete_judge(&judge_id).await
}

/// `judge.toml` の本文。**ID で受けてパスは受けない**（`ConfigFileKind` と同じ規律）。
#[tauri::command]
pub async fn read_judge_file(state: State<'_, AppState>, judge_id: AgentId) -> CoreResult<String> {
    state.host.orchestrator.read_judge_file(&judge_id).await
}

/// `judge.toml` を保存する。検査に落ちたら `INVALID_JUDGE_FILE` で拒否し、書かない。
#[tauri::command]
pub async fn save_judge_file(state: State<'_, AppState>, judge_id: AgentId, text: String) -> CoreResult<()> {
    state.host.orchestrator.save_judge_file(&judge_id, &text).await
}

/// 「試す」— 編集中の本文とサンプルの文で判定だけを行う。**配送しない。押したときだけ外へ出る。**
#[tauri::command]
pub async fn try_judge(
    state: State<'_, AppState>,
    text: String,
    message: String,
) -> CoreResult<fuseforks_core::orchestrator::JudgeTrial> {
    state.host.orchestrator.try_judge(&text, &message).await
}

/// AI 下書き補助の 1 往復（Spec 63）。**押したときだけ外へ出る**（選んだテンプレートの接続先へ）。
/// 返るのは下書きまでで、保存は既存の `write_agent_config` / `save_judge_file` を人が押す。
#[tauri::command]
pub async fn assist_draft(
    state: State<'_, AppState>,
    req: fuseforks_core::assist::AssistRequest,
) -> CoreResult<fuseforks_core::assist::AssistReply> {
    state.host.orchestrator.assist_draft(req).await
}

/// 走っているスキルの下書きを中止する（Spec 89）。**いまの応答が返ったところで止まり**、書けた分は
/// `assist_draft` の返りに残る。返りは「止める相手がいたか」。
#[tauri::command]
pub async fn cancel_assist_draft(state: State<'_, AppState>, skill: String) -> CoreResult<bool> {
    Ok(state.host.orchestrator.cancel_assist_draft(&skill))
}

/// 動かしたカードの所属（`commit_agent_drop` の `regroup`）。
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DropRegroup {
    pub id: AgentId,
    /// `None` = 無所属の箱へ落ちた（引けない id の正規化もここ）。
    pub group_id: Option<AgentGroupId>,
}

/// drop の確定（`group_contract` 凍結 8）。並びと所属を 1 回で永続化する —
/// `reorder_agents` + `update_agent` の 2 本に割ると片方だけ通った状態が `world.json` に残る。
#[tauri::command]
pub async fn commit_agent_drop(
    state: State<'_, AppState>,
    order: Vec<AgentId>,
    regroup: Option<DropRegroup>,
) -> CoreResult<()> {
    state
        .host.orchestrator
        .commit_agent_drop(
            &order,
            regroup.as_ref().map(|r| (&r.id, r.group_id.clone())),
        )
        .await
}

// ---- 設定ファイル -----------------------------------------------------------

/// 設定ファイル（`Soul.md` など）を読む。未作成なら空文字。
#[tauri::command]
pub async fn read_agent_config(
    state: State<'_, AppState>,
    agent_id: AgentId,
    kind: ConfigFileKind,
) -> CoreResult<String> {
    state.host.orchestrator.read_config(&agent_id, kind).await
}

/// 個体のフォルダに残っている旧 2 枚（`Construct.md` / `SKILL.md`）の名前（Spec 83 追補。移行の案内）。
#[tauri::command]
pub async fn list_legacy_soul_files(
    state: State<'_, AppState>,
    agent_id: AgentId,
) -> CoreResult<Vec<String>> {
    state.host.orchestrator.legacy_soul_files(&agent_id).await
}

/// 設定ファイルを書く。
#[tauri::command]
pub async fn write_agent_config(
    state: State<'_, AppState>,
    agent_id: AgentId,
    kind: ConfigFileKind,
    content: String,
) -> CoreResult<()> {
    state
        .host.orchestrator
        .write_config(&agent_id, kind, &content)
        .await
}

/// モデルテンプレートの API キーを OS の資格情報ストアへ登録する。
///
/// 併せてテンプレートの取得元を `keyring` に切り替える。
#[tauri::command]
pub async fn set_model_credential(
    state: State<'_, AppState>,
    template_id: ModelTemplateId,
    secret: String,
) -> CoreResult<()> {
    state.host.orchestrator.set_credential(&template_id, &secret).await
}

/// モデルテンプレートの API キーを資格情報ストアから削除する。
#[tauri::command]
pub async fn clear_model_credential(
    state: State<'_, AppState>,
    template_id: ModelTemplateId,
) -> CoreResult<()> {
    state.host.orchestrator.clear_credential(&template_id).await
}

/// MCP の秘密の参照 1 つ（Spec 65 P4）。**値は持たない** — 保存済みかだけ。
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpSecretView {
    /// `${secret:NAME}` の NAME。
    pub name: String,
    /// 参照しているサーバー（個体別は `id:名前`）。
    pub servers: Vec<String>,
    /// 資格情報ストアに値があるか。
    pub stored: bool,
}

/// 村の `mcp.json`（共通と全個体）の `headers` が参照する秘密の一覧。
#[tauri::command]
pub async fn list_mcp_secrets(state: State<'_, AppState>) -> CoreResult<Vec<McpSecretView>> {
    let ids: Vec<_> = state
        .host
        .orchestrator
        .snapshots()
        .await
        .into_iter()
        .map(|s| s.id)
        .collect();
    let refs = fuseforks_host::village_mcp_secret_refs(&state.host.workspace, &ids).await;
    refs.into_iter()
        .map(|(name, servers)| {
            let stored = state.host.orchestrator.has_mcp_secret(&name)?;
            Ok(McpSecretView {
                name,
                servers,
                stored,
            })
        })
        .collect()
}

/// MCP の秘密の値を資格情報ストアへ保存する。**値は画面へ戻さない。**
#[tauri::command]
pub async fn set_mcp_secret(
    state: State<'_, AppState>,
    name: String,
    secret: String,
) -> CoreResult<()> {
    state.host.orchestrator.set_mcp_secret(&name, &secret)
}

/// MCP の秘密の値を資格情報ストアから消す。
#[tauri::command]
pub async fn clear_mcp_secret(state: State<'_, AppState>, name: String) -> CoreResult<()> {
    state.host.orchestrator.clear_mcp_secret(&name)
}

/// API キーが登録済みかどうかだけを返す。**値は返さない。**
///
/// 表示のために値を取り出すと、秘密が UI 層のメモリへ載る理由が無いのに載る。
#[tauri::command]
pub async fn model_credential_exists(
    state: State<'_, AppState>,
    template_id: ModelTemplateId,
) -> CoreResult<bool> {
    state.host.orchestrator.has_credential(&template_id)
}

/// ワークスペースのパスを返す。「フォルダを開く」導線で使う。
#[tauri::command]
pub async fn workspace_path(state: State<'_, AppState>) -> CoreResult<String> {
    Ok(state.host.workspace.display().to_string())
}

// ---- 外の LLM から依頼を受ける扉（Spec 25） ------------------------------------

/// 扉の現在の状態を返す。
///
/// **合鍵をそのまま返す。** ここは他の秘密（API キー）と扱いが逆で、
/// `model_credential_exists` が値を返さないのに対し、こちらは**画面に出して
/// クライアントの設定へ貼ってもらう**ためにある値。存在を隠す意味が無い。
#[tauri::command]
pub async fn mcp_host_status(
    state: State<'_, AppState>,
) -> CoreResult<crate::mcp_server::McpHostStatus> {
    let last_error = state
        .host.mcp_server_error
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default();
    Ok(state.host.mcp_server.lock().await.status(last_error))
}

/// 扉の ON / OFF とポートを設定して、その場で反映する。
///
/// **ON にした時点で合鍵を生成する**（`mcp_server_contract` 凍結 3）。
///
/// # Errors
/// 設定ファイルが読めず保存できない場合 [`CoreError::ConfigIo`]。
/// **ポートを掴めなかったのはエラーにしない** — 設定は保存されており、
/// 直すのはポート番号なので、状態の `lastError` として画面へ出す。
#[tauri::command]
pub async fn set_mcp_host(
    state: State<'_, AppState>,
    enabled: bool,
    port: u16,
) -> CoreResult<crate::mcp_server::McpHostStatus> {
    let mut manager = state.host.mcp_server.lock().await;
    let last_error = manager
        .apply(enabled, port)
        .await
        .map_err(|reason| CoreError::ConfigIo {
            path: crate::mcp_server::CONFIG_FILE.to_owned(),
            source: std::io::Error::other(reason),
        })?;
    if let Ok(mut slot) = state.host.mcp_server_error.lock() {
        *slot = last_error.clone();
    }
    Ok(manager.status(last_error))
}

/// 合鍵を作り直す（開いていれば新しい鍵で開き直す）。
///
/// # Errors
/// 設定ファイルが読めず保存できない場合 [`CoreError::ConfigIo`]。
#[tauri::command]
pub async fn regenerate_mcp_host_token(
    state: State<'_, AppState>,
) -> CoreResult<crate::mcp_server::McpHostStatus> {
    let mut manager = state.host.mcp_server.lock().await;
    let last_error = manager
        .regenerate_token()
        .await
        .map_err(|reason| CoreError::ConfigIo {
            path: crate::mcp_server::CONFIG_FILE.to_owned(),
            source: std::io::Error::other(reason),
        })?;
    if let Ok(mut slot) = state.host.mcp_server_error.lock() {
        *slot = last_error.clone();
    }
    Ok(manager.status(last_error))
}

/// 外部クライアントの呼び名（未設定なら `null` = 名乗りをそのまま使う）。
#[tauri::command]
pub async fn get_external_name(state: State<'_, AppState>) -> CoreResult<Option<String>> {
    Ok(state.host.orchestrator.external_name().await)
}

/// 外部クライアントの呼び名を設定する。`null` で未設定へ戻す。
///
/// **次のターンの封筒から効く。** 過去の履歴と会話ログは直さない
/// （利用者の呼び名と同じ規律）。
#[tauri::command]
pub async fn set_external_name(
    state: State<'_, AppState>,
    name: Option<String>,
) -> CoreResult<()> {
    state.host.orchestrator.set_external_name(name.as_deref()).await
}

/// 外部クライアントのアイコン（WebP バイト列）を返す。未設定なら `null`。
#[tauri::command]
pub async fn get_external_icon(state: State<'_, AppState>) -> CoreResult<Option<Vec<u8>>> {
    state.host.orchestrator.external_icon().await
}

/// 外部クライアントのアイコンを設定する。検証は他のアイコンと同じ述語を通る。
#[tauri::command]
pub async fn set_external_icon(state: State<'_, AppState>, data: Vec<u8>) -> CoreResult<()> {
    state.host.orchestrator.set_external_icon(&data).await
}

/// 外部クライアントのアイコンを削除する。
#[tauri::command]
pub async fn clear_external_icon(state: State<'_, AppState>) -> CoreResult<()> {
    state.host.orchestrator.clear_external_icon().await
}

/// 外部からの依頼を受ける窓口（未設定なら `None`）。
#[tauri::command]
pub async fn get_reception(state: State<'_, AppState>) -> CoreResult<Option<AgentId>> {
    Ok(state.host.orchestrator.reception().await)
}

/// 窓口を差し替える。`None` で未設定へ戻す。
///
/// # Errors
/// 指定したエージェントが未登録の場合 [`CoreError::AgentNotFound`]。
#[tauri::command]
pub async fn set_reception(state: State<'_, AppState>, agent_id: Option<AgentId>) -> CoreResult<()> {
    state.host.orchestrator.set_reception(agent_id.as_ref()).await
}

// ---- MCP ---------------------------------------------------------------------

/// `mcp.json` の宣言を返す。
#[tauri::command]
pub async fn read_mcp_config(state: State<'_, AppState>) -> CoreResult<fuseforks_core::McpConfig> {
    state.host.orchestrator.mcp_config().await
}

/// `mcp.json` を書き、その場で接続し直す。
#[tauri::command]
pub async fn write_mcp_config(
    state: State<'_, AppState>,
    config: fuseforks_core::McpConfig,
) -> CoreResult<()> {
    state.host.orchestrator.set_mcp_config(&config).await
}

/// MCP サーバーへ接続し直す。設定を変えずに再試行したいときに使う。
#[tauri::command]
pub async fn reload_mcp(state: State<'_, AppState>) -> CoreResult<()> {
    state.host.orchestrator.reload_mcp().await
}

/// 各 MCP サーバーの接続状態。
#[tauri::command]
pub async fn list_mcp_servers(
    state: State<'_, AppState>,
) -> CoreResult<Vec<fuseforks_core::McpServerStatus>> {
    Ok(state.host.orchestrator.mcp_statuses().await)
}

/// リモート MCP を OAuth で認可する（Spec 67 D7）。ブラウザで認可 URL を開き、戻りを待つ
/// （最長 10 分。キャンセルは [`mcp_oauth_cancel`]）。認可できたら、その接続先を使う MCP 接続を
/// 繋ぎ直す（道具一覧は接続のときにしか取らない）。
///
/// **ブラウザを開くのはここだけ**（D6 — 起動・再接続・ターンの途中では開かない）。
#[tauri::command]
pub async fn mcp_oauth_authorize(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    server: String,
    url: String,
) -> CoreResult<fuseforks_host::mcp_oauth_flow::AuthorizeOutcome> {
    use tauri_plugin_opener::OpenerExt;
    let host = &state.host;
    let registry = host.orchestrator.mcp_oauth();
    let opener = app.clone();
    let open = move |auth_url: &str| {
        opener
            .opener()
            .open_url(auth_url, None::<&str>)
            .map_err(|err| err.to_string())
    };
    let outcome = host
        .mcp_oauth_flows
        .authorize(
            &server,
            &url,
            std::sync::Arc::clone(&host.secrets),
            &registry,
            &open,
            fuseforks_host::mcp_oauth_flow::AUTHORIZE_TIMEOUT,
        )
        .await;
    if outcome == fuseforks_host::mcp_oauth_flow::AuthorizeOutcome::Authorized {
        host.orchestrator.reconnect_mcp_for(&url).await;
    }
    Ok(outcome)
}

/// 進行中の認可をキャンセルする（Spec 67 D2 の c）。受け口は閉じてポートを解放する。
#[tauri::command]
pub async fn mcp_oauth_cancel(state: State<'_, AppState>, url: String) -> CoreResult<()> {
    state.host.mcp_oauth_flows.cancel(&url);
    Ok(())
}

/// 認可を取り消す（Spec 67 D7）。手元の記録を消し（失効の要求の成否に関わらず）、その接続先を使う
/// MCP 接続を繋ぎ直す（状態は `required` へ）。認可サーバーに失効の口があれば失効も要求する。
#[tauri::command]
pub async fn mcp_oauth_revoke(
    state: State<'_, AppState>,
    server: String,
    url: String,
) -> CoreResult<fuseforks_host::mcp_oauth_flow::RevokeOutcome> {
    let host = &state.host;
    let registry = host.orchestrator.mcp_oauth();
    let outcome = fuseforks_host::mcp_oauth_flow::revoke(
        &server,
        &url,
        std::sync::Arc::clone(&host.secrets),
        &registry,
    )
    .await;
    host.orchestrator.reconnect_mcp_for(&url).await;
    Ok(outcome)
}

/// エージェント別 MCP の状態（Spec 02）。停止中は「未接続」が返る。
#[tauri::command]
pub async fn agent_mcp_status(
    state: State<'_, AppState>,
    agent_id: AgentId,
) -> CoreResult<fuseforks_core::AgentMcpStatus> {
    state.host.orchestrator.agent_mcp_status(&agent_id).await
}

// ---- 村の条例 ----------------------------------------------------------------

/// 村の条例（全エージェント共通の規則）を読む。未設定なら空文字。
#[tauri::command]
pub async fn read_ordinance(state: State<'_, AppState>) -> CoreResult<String> {
    state.host.orchestrator.read_ordinance().await
}

/// 村の条例を書く。次の発話からすべてのエージェントに反映される。
#[tauri::command]
pub async fn write_ordinance(state: State<'_, AppState>, content: String) -> CoreResult<()> {
    state.host.orchestrator.write_ordinance(&content).await
}

// ---- 村の黒板 ----------------------------------------------------------------

/// 村の黒板（work_dir の `blackboard/`）の付箋を読む。
///
/// **GUI に「内容を書く」経路は無い**（契約の凍結）。削除だけは在る（下記）。
#[tauri::command]
pub async fn list_blackboard(
    state: State<'_, AppState>,
) -> CoreResult<Vec<fuseforks_core::BlackboardNote>> {
    state.host.orchestrator.read_blackboard().await
}

/// 付箋を 1 枚**ごみ箱へ移す**（2026-08-12 の UI 追加）。
///
/// **完全削除はしない。** `file` ツールの remove と同じ規律で、ごみ箱が
/// 使えない環境では消さずに失敗を返す。**取り消せるからこそ、画面側で
/// 個別削除に確認を付けていない。**
///
/// `dir` は一覧が返した `BlackboardNote.dir` をそのまま渡す。コア側が
/// 「いまサーヴァントが向いている work_dir のどれか」であることを検査する。
/// `note_state` は状態フォルダ（Spec 54。`BlackboardNote.state`）。省略と空文字は直下。
/// 引数名が `state` でないのは Tauri の `State<'_, AppState>` と衝突するため —
/// ワイヤの欄名は `noteState`（`ipc.ts` の `deleteBlackboardNote` が写す）。
#[tauri::command]
pub async fn delete_blackboard_note(
    dir: String,
    name: String,
    note_state: Option<String>,
    state: State<'_, AppState>,
) -> CoreResult<()> {
    state
        .host.orchestrator
        .delete_blackboard_note(&dir, note_state.as_deref(), &name)
        .await
}

/// 付箋を全部ごみ箱へ移す。戻り値は移した枚数。
#[tauri::command]
pub async fn clear_blackboard(state: State<'_, AppState>) -> CoreResult<usize> {
    state.host.orchestrator.clear_blackboard().await
}

// ---- 村の設定（Spec 13） -------------------------------------------------------

/// トークン予算の天井（実効トークン建て）。`null` = 天井なし。
#[tauri::command]
pub async fn get_token_budget(state: State<'_, AppState>) -> CoreResult<Option<u64>> {
    Ok(state.host.orchestrator.token_budget().await)
}

/// トークン予算の天井を差し替える。メモリの `World` を変えてから `world.json` へ
/// 書き戻すので、**次の依頼から効く**（settings_contract の即時反映）。
/// `0` は `INVALID_TOKEN_BUDGET` で拒否（UI 側の入力検査との二重化）。
#[tauri::command]
pub async fn set_token_budget(
    state: State<'_, AppState>,
    ceiling: Option<u64>,
) -> CoreResult<()> {
    state.host.orchestrator.set_token_budget(ceiling).await
}

/// 委譲の待ち時間・秒（Spec 44）。`null` = 既定（600 秒）。
#[tauri::command]
pub async fn get_ask_timeout(state: State<'_, AppState>) -> CoreResult<Option<u64>> {
    Ok(state.host.orchestrator.ask_timeout_secs().await)
}

/// 委譲の待ち時間を差し替える。`deliver_and_wait` が呼び出しごとに `World` から
/// 読むので、**次の委譲から効く**（settings_contract の即時反映）。
/// 30..=3600 の外は `INVALID_ASK_TIMEOUT` で拒否（UI 側の入力検査との二重化）。
#[tauri::command]
pub async fn set_ask_timeout(state: State<'_, AppState>, secs: Option<u64>) -> CoreResult<()> {
    state.host.orchestrator.set_ask_timeout(secs).await
}

/// 計画の確認を飛ばすスイッチ（Spec 53 D3）。**メモリだけの状態で、起動時は必ず偽**。
#[tauri::command]
pub async fn get_plan_review_bypass(state: State<'_, AppState>) -> CoreResult<bool> {
    Ok(state.host.orchestrator.plan_review_bypass())
}

/// 計画の確認を飛ばすスイッチを切り替える。**`world.json` へは書かない**
/// （再起動で OFF に戻る — plan_edit_window 凍結 11 (b)）。次のターンの窓の判定から効く。
#[tauri::command]
pub async fn set_plan_review_bypass(state: State<'_, AppState>, on: bool) -> CoreResult<()> {
    state.host.orchestrator.set_plan_review_bypass(on);
    Ok(())
}

/// コマンドの承認モード（Spec 61）。**コアのメモリだけの状態で、起動時は必ず `required`**
/// （再起動をまたいで戻すのは画面側 — 端末の `localStorage` から設定し直す）。
#[tauri::command]
pub async fn get_run_approval(
    state: State<'_, AppState>,
) -> CoreResult<fuseforks_core::command::RunApproval> {
    Ok(state.host.orchestrator.run_approval())
}

/// コマンドの承認モードを切り替える（Spec 61）。`world.json` にも `run.json` にも書かない。
/// 次の `run` の提示と判定から効く。
#[tauri::command]
pub async fn set_run_approval(
    state: State<'_, AppState>,
    mode: fuseforks_core::command::RunApproval,
) -> CoreResult<()> {
    state.host.orchestrator.set_run_approval(mode);
    Ok(())
}

/// 次の候補を作るテンプレート（Spec 90）。`null` = 使わない（引けない・ツールを切ったテンプレートも `null`）。
#[tauri::command]
pub async fn get_next_steps_template(state: State<'_, AppState>) -> CoreResult<Option<ModelTemplateId>> {
    Ok(state.host.orchestrator.next_steps_template().await)
}

/// 次の候補を作るテンプレートを差し替える。`null` で「使わない」へ。次の答えから効く。
#[tauri::command]
pub async fn set_next_steps_template(
    state: State<'_, AppState>,
    template_id: Option<ModelTemplateId>,
) -> CoreResult<()> {
    state.host.orchestrator.set_next_steps_template(template_id.as_ref()).await
}

/// 次の候補の直近の結末（設定ページが「出ない」の理由を言うため）。まだ呼んでいなければ `null`。
#[tauri::command]
pub async fn get_next_steps_status(
    state: State<'_, AppState>,
) -> CoreResult<Option<fuseforks_core::next_steps::NextStepsStatus>> {
    Ok(state.host.orchestrator.next_steps_status())
}

/// 束ねの既定の検証役（Spec 53）。`null` = なし（削除済みの個体も `null`）。
#[tauri::command]
pub async fn get_default_verifier(state: State<'_, AppState>) -> CoreResult<Option<AgentId>> {
    Ok(state.host.orchestrator.default_verifier().await)
}

/// 束ねの既定の検証役を差し替える。`null` で「なし」へ戻す。次の plan から効く。
///
/// # Errors
/// 指定したエージェントが未登録の場合 [`CoreError::AgentNotFound`]。
#[tauri::command]
pub async fn set_default_verifier(
    state: State<'_, AppState>,
    agent_id: Option<AgentId>,
) -> CoreResult<()> {
    state.host.orchestrator.set_default_verifier(agent_id.as_ref()).await
}

/// 画面の表示言語（`"ja"` / `"en"` / `"zh-Hans"`）。bootstrap が初回に OS から確定済み。
#[tauri::command]
pub async fn get_language(
    state: State<'_, AppState>,
) -> CoreResult<fuseforks_core::world::DisplayLanguage> {
    Ok(state.host.orchestrator.display_language().await)
}

/// 画面の表示言語を差し替える。未知の値は serde の段階で弾かれる。
/// 次のターンからコアの声（Spec 35）も切り替わる — 简体中文の村は英語（Spec 74 D1）。
///
/// **保存が成功したらトレイの文言も差し替える**（Spec 69 D2）。トレイが無ければ何もしない。
#[tauri::command]
pub async fn set_language(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    language: fuseforks_core::world::DisplayLanguage,
) -> CoreResult<()> {
    state.host.orchestrator.set_language(language).await?;
    if let Err(err) = crate::tray::relabel(&app, language) {
        fuseforks_core::note!("トレイの文言を差し替えられませんでした: {err}");
    }
    Ok(())
}

// ---- 起動と終了（Spec 69） ------------------------------------------------------

/// 端末側の 2 つの設定（閉じるでトレイへ / 起動時に一括起動）。**組み立て前でも読める**
/// （`StartupState` は `setup` の最初に manage する）。
#[tauri::command]
pub fn get_startup_settings(
    startup: State<'_, crate::startup::StartupState>,
) -> crate::startup::StartupSettings {
    startup
        .store
        .lock()
        .map(|store| store.settings())
        .unwrap_or_default()
}

/// 端末側の 2 つの設定を保存し、トレイを出し入れする。**押した時点で反映**（保存ボタンを持たない）。
///
/// 書けなかったときは手元の値も変えない（画面は押す前の値へ戻す。Spec 69 D7）。
/// トレイは組み立てが済んでいるときだけ作る — 済んでいなければ組み立ての後に作られる。
///
/// # Errors
/// `startup.json` を書けなかった場合 [`CoreError::ConfigIo`]。
#[tauri::command]
pub async fn set_startup_settings(
    app: tauri::AppHandle,
    startup: State<'_, crate::startup::StartupState>,
    minimize_to_tray: bool,
    batch_start_on_launch: bool,
) -> CoreResult<crate::startup::StartupSettings> {
    use tauri::Manager;
    // トレイを先に作る。作れなかったら「トレイに隠れる」は保存しない（Spec 77 N1 — トレイが無いまま
    // ON を保存すると、✕ で窓が隠れて戻す入口が無くなる）。組み立て前は組み立ての後に作られる。
    let mut tray_failed = false;
    if minimize_to_tray && let Some(state) = app.try_state::<AppState>() {
        let language = state.host.orchestrator.display_language().await;
        if let Err(err) = crate::tray::install(&app, language) {
            fuseforks_core::note!("トレイを作れませんでした（閉じるとトレイに隠れる、は保存しません）: {err}");
            tray_failed = true;
        }
    }
    let next = crate::startup::with_tray_outcome(
        crate::startup::StartupSettings {
            minimize_to_tray,
            batch_start_on_launch,
        },
        tray_failed,
    );
    let saved = {
        let mut store = startup.store.lock().map_err(|_| CoreError::ConfigIo {
            path: crate::startup::CONFIG_FILE.to_owned(),
            source: std::io::Error::other("設定の棚を開けませんでした"),
        })?;
        let before = store.settings();
        store
            .save(next)
            .map_err(|reason| CoreError::ConfigIo {
                path: crate::startup::CONFIG_FILE.to_owned(),
                source: std::io::Error::other(reason),
            })
            .map_err(|err| (err, before))
    };
    match saved {
        Ok(()) => {
            if !next.minimize_to_tray {
                crate::tray::remove(&app);
            }
            Ok(next)
        }
        Err((err, before)) => {
            // 書けなかったときは手元の値も変えない（Spec 69 D7）— 先に作ったトレイも、前の値が OFF なら外す。
            if !before.minimize_to_tray {
                crate::tray::remove(&app);
            }
            Err(err)
        }
    }
}

/// サインイン時の自動起動の状態。**OS の登録そのものを読む**（アプリは写しを持たない）。
///
/// # Errors
/// OS の登録を読めなかった場合 [`CoreError::Autostart`]。
#[tauri::command]
pub async fn get_autostart() -> CoreResult<crate::autostart::AutostartView> {
    crate::autostart::read().map_err(|reason| CoreError::Autostart { reason })
}

/// サインイン時の自動起動を入れる / 切る。書いた後の状態を返す（画面はこの値で表示し直す）。
///
/// # Errors
/// OS の登録を書けなかった場合 [`CoreError::Autostart`]。
#[tauri::command]
pub async fn set_autostart(enabled: bool) -> CoreResult<crate::autostart::AutostartView> {
    let view = crate::autostart::set(enabled).map_err(|reason| CoreError::Autostart { reason })?;
    fuseforks_core::note!(
        "autostart: enabled={} scope={:?}",
        view.enabled,
        view.scope
    );
    Ok(view)
}

// ---- コマンドの承認（Spec 20） ------------------------------------------------

/// 全サーヴァントの判断待ち要求。読めなかった個体は `broken: true` で返る。
#[tauri::command]
pub async fn list_command_requests(
    state: State<'_, AppState>,
) -> CoreResult<Vec<fuseforks_core::CommandPolicyView>> {
    Ok(state.host.orchestrator.command_policies().await)
}

/// 判断待ちの 1 件を承認して `allow` へ入れる。
///
/// **粒度は `open` だけで指定する。** パターン文字列を受け取らないのは、
/// 受け取ると「粒度は機械が決めない」が**「粒度を GUI が何でも決められる」へ
/// 反転する**ため（`*` 1 文字も送れてしまう）。
#[tauri::command]
pub async fn approve_command(
    state: State<'_, AppState>,
    agent_id: AgentId,
    command: String,
    args: Vec<String>,
    open: bool,
) -> CoreResult<fuseforks_core::ApprovalOutcome> {
    state
        .host.orchestrator
        .approve_command(&agent_id, &command, &args, open)
        .await
}

/// 判断待ちの 1 件を却下して `deny` へ入れる。
#[tauri::command]
pub async fn reject_command(
    state: State<'_, AppState>,
    agent_id: AgentId,
    command: String,
    args: Vec<String>,
    open: bool,
) -> CoreResult<fuseforks_core::ApprovalOutcome> {
    state
        .host.orchestrator
        .reject_command(&agent_id, &command, &args, open)
        .await
}

/// 承認の直後に「続けてください」を 1 通配送する（Spec 56）。
///
/// **`approve_command` に引数を足さず、別の IPC にする。** あちらは
/// 「粒度を GUI が何でも決められる形にしない」ために引数を絞ってあり、
/// 配送の有無という別の軸を足すと**1 本が 2 つの判断を運ぶ**。
///
/// 承認（`run.json`）と配送（受信箱）は層が違うので、**同一トランザクションにも
/// しない** — まとめると「配送に失敗したので承認も無かったことにする」形になり、
/// 人が押した判断をアプリが取り消す（Spec 56 D8）。
#[tauri::command]
pub async fn resume_after_approval(
    state: State<'_, AppState>,
    agent_id: AgentId,
) -> CoreResult<()> {
    state.host.orchestrator.resume_after_approval(&agent_id).await
}
// ---- 利用者（Spec 19） --------------------------------------------------------

/// 利用者の呼び名を返す。未設定なら `null`。
///
/// **未設定を既定値へ倒さない** — 画面が「まだ設定していない」ことを示せるように
/// するため（`language` と違い、未設定が正常な状態）。
#[tauri::command]
pub async fn get_user_name(state: State<'_, AppState>) -> CoreResult<Option<String>> {
    Ok(state.host.orchestrator.user_name().await)
}

/// 利用者の呼び名を設定する。`null` で既定（「ユーザー」）へ戻す。
///
/// 次のターンの封筒から効く。**過去の履歴と会話ログは直さない**
/// （`user_identity_contract` 凍結 8）。
#[tauri::command]
pub async fn set_user_name(
    state: State<'_, AppState>,
    name: Option<String>,
) -> CoreResult<()> {
    state.host.orchestrator.set_user_name(name.as_deref()).await
}

/// 利用者のアイコン（WebP バイト列）を返す。未設定なら `null`。
#[tauri::command]
pub async fn get_user_icon(state: State<'_, AppState>) -> CoreResult<Option<Vec<u8>>> {
    state.host.orchestrator.user_icon().await
}

/// 利用者のアイコンを設定する。検証はエージェントのアイコンと同じ述語を通る。
#[tauri::command]
pub async fn set_user_icon(state: State<'_, AppState>, data: Vec<u8>) -> CoreResult<()> {
    state.host.orchestrator.set_user_icon(&data).await
}

/// 利用者のアイコンを削除する。
#[tauri::command]
pub async fn clear_user_icon(state: State<'_, AppState>) -> CoreResult<()> {
    state.host.orchestrator.clear_user_icon().await
}

// ---- アイコン ----------------------------------------------------------------

/// エージェントのアイコン（WebP バイト列）を返す。未設定なら `null`。
#[tauri::command]
pub async fn get_agent_icon(
    state: State<'_, AppState>,
    agent_id: AgentId,
) -> CoreResult<Option<Vec<u8>>> {
    state.host.orchestrator.agent_icon(&agent_id).await
}

/// エージェントのアイコンを設定する。
///
/// UI 側が png / jpg を **WebP へ変換してから**送る契約。コアは WebP の
/// マジック番号とサイズ上限だけを検証し、通らないバイト列は書かない。
#[tauri::command]
pub async fn set_agent_icon(
    state: State<'_, AppState>,
    agent_id: AgentId,
    data: Vec<u8>,
) -> CoreResult<()> {
    state.host.orchestrator.set_agent_icon(&agent_id, &data).await
}

/// エージェントのアイコンを削除する。
#[tauri::command]
pub async fn clear_agent_icon(
    state: State<'_, AppState>,
    agent_id: AgentId,
) -> CoreResult<()> {
    state.host.orchestrator.clear_agent_icon(&agent_id).await
}

// ---- ライフサイクルと配送 ---------------------------------------------------

/// エージェントを起動する。
#[tauri::command]
pub async fn start_agent(state: State<'_, AppState>, agent_id: AgentId) -> CoreResult<()> {
    state.host.orchestrator.start_agent(&agent_id).await
}

/// エージェントを停止する。
#[tauri::command]
pub async fn stop_agent(state: State<'_, AppState>, agent_id: AgentId) -> CoreResult<()> {
    state.host.orchestrator.stop_agent(&agent_id).await
}

/// 飛行中のターンを協調的に打ち切る（Spec 10）。
///
/// 切るのはターンであってエージェントではない — 稼働は降ろさず、会話も
/// 履歴も残る。飛行中のターンが無ければ何もしない（成功）。
#[tauri::command]
pub async fn interrupt_turn(state: State<'_, AppState>, agent_id: AgentId) -> CoreResult<()> {
    state.host.orchestrator.interrupt_turn(&agent_id).await;
    Ok(())
}

/// 村の飛行中ターンを全部打ち切る（Spec 10）。冪等 — 飛行中が 0 でも成功。
#[tauri::command]
pub async fn interrupt_all(state: State<'_, AppState>) -> CoreResult<()> {
    state.host.orchestrator.interrupt_all().await;
    Ok(())
}

/// 承認待ちの計画を、人が編集した最終形で配送する（Spec 43 — 編集窓の実行側）。
///
/// `tasks` が配送の真実 — 提案との差分は取らない（人が最後に見て押した形が
/// 唯一の真実）。検証・新しい因果の根・束ねの配送はコアの
/// `dispatch_plan_wave` が持つ。
#[tauri::command]
pub async fn dispatch_plan_wave(
    state: State<'_, AppState>,
    plan_id: u64,
    tasks: Vec<fuseforks_core::plan::PlanTaskInput>,
    // 計画の確認パネルで選んだ検証役（Spec 53）。**省略可 — 省略は `None`（なし）**
    // （plan_edit_window 凍結 4 の改訂）。
    verifier: Option<fuseforks_core::model::AgentId>,
) -> CoreResult<()> {
    state
        .host.orchestrator
        .dispatch_plan_wave(plan_id, tasks, verifier)
        .await
}

/// 承認待ちの計画を破棄する（Spec 43）。配送は一度も起きない。
#[tauri::command]
pub async fn discard_plan_wave(state: State<'_, AppState>, plan_id: u64) -> CoreResult<()> {
    state.host.orchestrator.discard_plan_wave(plan_id).await
}

/// トグルスイッチ 1 つで起動・停止を切り替える。
///
/// 「既に稼働中」「稼働していない」は、トグル操作の文脈では失敗ではなく
/// 望む状態が既に成立しているだけなので握り潰す。それ以外の失敗は伝える。
#[tauri::command]
pub async fn set_agent_running(
    state: State<'_, AppState>,
    agent_id: AgentId,
    running: bool,
) -> CoreResult<AgentSnapshot> {
    let result = if running {
        state.host.orchestrator.start_agent(&agent_id).await
    } else {
        state.host.orchestrator.stop_agent(&agent_id).await
    };

    match result {
        Ok(()) => {}
        Err(CoreError::AlreadyRunning { .. }) | Err(CoreError::NotRunning { .. }) => {}
        Err(err) => return Err(err),
    }

    state.host.orchestrator.snapshot(&agent_id).await
}

/// ユーザー発話をエージェントへ投入する。
///
/// `co_recipients` は同報の全宛先（受信者自身を含む）。同報時に UI が渡すと、
/// 受信者のプロンプトに「全員が既に受け取っている」注記が入り、反響を防ぐ。
/// 省略（単独宛）なら注記は付かない。
#[tauri::command]
#[allow(clippy::too_many_arguments)] // IPC の引数はフロントの名前つき引数で、束ねると呼び出し側の形が変わる
pub async fn send_user_message(
    state: State<'_, AppState>,
    agent_id: AgentId,
    content: String,
    co_recipients: Option<Vec<AgentId>>,
    attachments: Option<Vec<AttachmentPayload>>,
    // 会話の参照（Spec 58）。**発話 ID だけ**を受け取り、写しはコアが作る —
    // 本文を受け取る形にすると、検証できない文字列が「サーヴァントの発話」の
    // 名札でプロンプトへ入る（`quote_reference_contract` 凍結 1）。
    quote_ids: Option<Vec<String>>,
    // 再添付（Spec 73 D5）。**添付 ID だけ**を受け取り、参照はコアがリングから引く —
    // 形式やファイル名をフロントから受け取ると、コアが検証できない参照が発話に載る。
    attachment_refs: Option<Vec<String>>,
    // 入力欄の `/名前` で呼んだスキル（Spec 83）。**名前だけ**を受け取り、本文はコアが読む。
    // `content` は `/名前` を外した残り（本文の `$ARGUMENTS` へ入る）。
    skill: Option<String>,
    // 「止めて送る」（Spec 91 D3）。真なら、宛先の今のターンを止めてから次のターンとして送る。
    // 検査は同じ本体を通り、落ちたら何も止めない。省略はふつうの送信。
    stop_first: Option<bool>,
) -> CoreResult<()> {
    // 添付は base64 で届く（Spec 23）。復号はここで 1 回、検証と保存はコアが行う。
    let mut uploads = Vec::new();
    for payload in attachments.unwrap_or_default() {
        use base64::Engine as _;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&payload.data_base64)
            .map_err(|_| fuseforks_core::CoreError::InvalidAttachment {
                reason: "画像データを読み取れません（base64 の復号に失敗）".to_owned(),
            })?;
        uploads.push(fuseforks_core::AttachmentUpload {
            file_name: payload.file_name,
            bytes,
        });
    }
    let orchestrator = &state.host.orchestrator;
    let co_recipients = co_recipients.as_deref().unwrap_or(&[]);
    let quote_ids = quote_ids.as_deref().unwrap_or(&[]);
    let attachment_refs = attachment_refs.as_deref().unwrap_or(&[]);
    if stop_first.unwrap_or(false) {
        orchestrator
            .stop_and_send_user_message(
                &agent_id,
                &content,
                co_recipients,
                uploads,
                quote_ids,
                attachment_refs,
                skill.as_deref(),
            )
            .await
    } else {
        orchestrator
            .send_user_message_with_skill(
                &agent_id,
                &content,
                co_recipients,
                uploads,
                quote_ids,
                attachment_refs,
                skill.as_deref(),
            )
            .await
    }
}

// ---- スキル（Spec 83・skills_contract） -------------------------------------

/// 村のスキルの一覧（検査に落ちたものも理由つき）。
#[tauri::command]
pub async fn list_skills(state: State<'_, AppState>) -> CoreResult<Vec<fuseforks_core::skills::SkillEntry>> {
    state.host.orchestrator.list_skills().await
}

/// スキルのフォルダの中のファイルの一覧（Spec 85）。ルートの `SKILL.md` が先頭。
#[tauri::command]
pub async fn list_skill_files(
    state: State<'_, AppState>,
    name: String,
) -> CoreResult<fuseforks_core::skill_files::SkillFileList> {
    state.host.orchestrator.list_skill_files(&name).await
}

/// スキルのファイルを読む。**受けるのはスキルの名前と相対パスだけ**（絶対パスの口は無い）。
#[tauri::command]
pub async fn read_skill_file(
    state: State<'_, AppState>,
    name: String,
    path: String,
) -> CoreResult<fuseforks_core::skill_files::SkillFileContent> {
    state.host.orchestrator.read_skill_file(&name, &path).await
}

/// スキルのファイルを書く。読んだときと食い違っていれば書かずに `conflict` を返す。
#[tauri::command]
pub async fn write_skill_file(
    state: State<'_, AppState>,
    name: String,
    path: String,
    text: String,
    expected: fuseforks_core::skill_files::SkillFileExpected,
) -> CoreResult<fuseforks_core::skill_files::SkillFileWriteOutcome> {
    state.host.orchestrator.write_skill_file(&name, &path, &text, expected).await
}

/// スキルのフォルダに空のファイルを作る。
#[tauri::command]
pub async fn create_skill_file(state: State<'_, AppState>, name: String, path: String) -> CoreResult<()> {
    state.host.orchestrator.create_skill_file(&name, &path).await
}

/// スキルのファイルの名前を変える・移す（ルートの `SKILL.md` は不可）。
#[tauri::command]
pub async fn rename_skill_file(
    state: State<'_, AppState>,
    name: String,
    from: String,
    to: String,
) -> CoreResult<()> {
    state.host.orchestrator.rename_skill_file(&name, &from, &to).await
}

/// スキルのファイルをごみ箱へ送る（ルートの `SKILL.md` は不可）。
#[tauri::command]
pub async fn delete_skill_file(state: State<'_, AppState>, name: String, path: String) -> CoreResult<()> {
    state.host.orchestrator.delete_skill_file(&name, &path).await
}

/// 新しいスキルを雛形で作る。
#[tauri::command]
pub async fn create_skill(state: State<'_, AppState>, name: String, description: String) -> CoreResult<()> {
    state.host.orchestrator.create_skill(&name, &description).await
}

/// スキルを OS のごみ箱へ送る。
#[tauri::command]
pub async fn delete_skill(state: State<'_, AppState>, name: String) -> CoreResult<()> {
    state.host.orchestrator.delete_skill(&name).await
}

/// フォルダを選んでスキルとして取り込む。**フォルダの選択はここで開く** — 画面からパスを受け取ると、
/// 画面から任意のフォルダを村へ写せる口になる（添付の「保存…」と同じ考え方）。取り消したら `None`。
#[tauri::command]
pub async fn import_skill(app: tauri::AppHandle, state: State<'_, AppState>) -> CoreResult<Option<String>> {
    use tauri_plugin_dialog::DialogExt;

    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().pick_folder(move |picked| {
        let _ = tx.send(picked);
    });
    let Some(picked) = rx.await.ok().flatten() else {
        return Ok(None);
    };
    let source = picked.into_path().map_err(|err| fuseforks_core::CoreError::ConfigIo {
        path: String::new(),
        source: std::io::Error::other(err.to_string()),
    })?;
    state.host.orchestrator.import_skill(&source).await.map(Some)
}

/// 入力欄のパス補完に渡すファイル一覧（Spec 24）。
///
/// 作業フォルダ起点の相対パス（`/` 区切り・ソート済み）と、上限で打ち切ったか。
/// **候補の種別は載せない** — 将来サーヴァントの `@` 言及を足すときも、
/// その候補は `AgentSnapshot` からフロントのローカル状態だけで組めるので、
/// この IPC には `"file"` 以外が永久に入らない（Spec 24 D2）。
#[tauri::command]
pub async fn list_work_dir_files(
    state: State<'_, AppState>,
    agent_id: AgentId,
) -> CoreResult<fuseforks_core::WorkDirListing> {
    state.host.orchestrator.list_work_dir_files(&agent_id).await
}

/// 添付画像の実体（WebP バイト列）を返す（Spec 23。表示用）。
/// `null` は「保持期間を過ぎて削除された」— UI はプレースホルダの枠を出す。
#[tauri::command]
pub async fn read_attachment(
    state: State<'_, AppState>,
    id: String,
) -> CoreResult<Option<Vec<u8>>> {
    state.host.orchestrator.read_attachment(&id).await
}

/// 会話ペインの「保存…」の結果（2026-12-07）。取り消しも削除済みもエラーではなく通常の答え。
#[derive(Debug, serde::Serialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub enum AttachmentSaveOutcome {
    /// 保存した。`path` は人がダイアログで選んだ場所（通知に出す）。
    Saved { path: String },
    /// ダイアログを閉じた。
    Cancelled,
    /// 保持期間を過ぎて削除されていた（ダイアログは開かない）。
    Missing,
}

/// 添付の写しを、人が保存ダイアログで選んだ場所へコピーする（2026-12-07）。
///
/// **保存先のパスは画面から受け取らない。** ダイアログはここ（Rust 側）で開き、選ばれたパスは
/// 画面を通らずにコピーへ渡る — 画面から「この添付をこのパスへ書け」と頼める口を作ると、
/// 任意の場所へ書ける IPC になる。`file_name` は既定の名前の材料（表示名）にだけ使い、拡張子は
/// 保存されている形式から付け直す（`save_file_name`）。初期のフォルダはダウンロード。
///
/// 画面側の権限は増えない（ダイアログを Rust の API から開くので `dialog:allow-save` は要らない）。
///
/// # Errors
/// id が UUID の字種でない場合 [`CoreError::UnsafeIdentifier`]。コピーに失敗した場合
/// [`CoreError::ConfigIo`]（パスは保存先）。
#[tauri::command]
pub async fn save_attachment_as(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: String,
    file_name: String,
) -> CoreResult<AttachmentSaveOutcome> {
    use tauri::Manager;
    use tauri_plugin_dialog::DialogExt;

    let Some((source, format)) = state.host.orchestrator.attachment_location(&id).await? else {
        return Ok(AttachmentSaveOutcome::Missing);
    };
    let suggested = fuseforks_core::attachment::save_file_name(&file_name, format);
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut dialog = app
        .dialog()
        .file()
        .set_file_name(suggested)
        .add_filter(format.ext().to_uppercase(), &[format.ext()]);
    if let Ok(downloads) = app.path().download_dir() {
        dialog = dialog.set_directory(downloads);
    }
    dialog.save_file(move |picked| {
        let _ = tx.send(picked);
    });
    let Some(picked) = rx.await.ok().flatten() else {
        return Ok(AttachmentSaveOutcome::Cancelled);
    };
    let dest = picked.into_path().map_err(|err| CoreError::ConfigIo {
        path: String::new(),
        source: std::io::Error::other(err.to_string()),
    })?;
    match tokio::fs::copy(&source, &dest).await {
        Ok(_) => Ok(AttachmentSaveOutcome::Saved {
            path: dest.display().to_string(),
        }),
        // ダイアログを開いている間に保存元が消えた（GC は起動時だけなので、まず起きない）。
        Err(err) if err.kind() == std::io::ErrorKind::NotFound && !source.exists() => {
            Ok(AttachmentSaveOutcome::Missing)
        }
        Err(source) => Err(CoreError::ConfigIo {
            path: dest.display().to_string(),
            source,
        }),
    }
}

/// IPC で届く添付画像 1 枚（Spec 23）。
///
/// UI 層が WebP へ変換・縮小した後のデータで、コア側の
/// `AttachmentStore::save` がもう一度検証する（IPC から届くバイト列を
/// 検証なしで書かない）。
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentPayload {
    /// 元ファイル名（表示用）。
    pub file_name: String,
    /// WebP データの base64。
    pub data_base64: String,
}

/// 会話をリセットする（新規チャット）。消えるのは会話ログと履歴だけで、
/// 稼働状態・統計・Memory.md・個別 MCP 接続は残る。
///
/// **Spec 12 で意味が変わった**: 今の会話は捨てられず、閉じて新しい会話が開く
/// （前の会話はディスクに残り、一覧から戻れる）。処理中でも通る — 処理の答えは
/// 依頼した会話へ書かれる（Spec 75）。
#[tauri::command]
pub async fn reset_conversation(state: State<'_, AppState>) -> CoreResult<()> {
    state.host.orchestrator.reset_conversation().await
}

// ---- 会話（セッション。Spec 12） ---------------------------------------------

/// 保存されている会話の一覧（`updatedAt` の新しい順）。
#[tauri::command]
pub async fn list_sessions(
    state: State<'_, AppState>,
) -> CoreResult<Vec<fuseforks_core::SessionSummary>> {
    state.host.orchestrator.list_sessions().await
}

/// いま開いている会話の ID。保存先が開けていない村では空文字。
#[tauri::command]
pub async fn current_session(state: State<'_, AppState>) -> CoreResult<String> {
    Ok(state.host.orchestrator.current_session())
}

/// 保存されている会話を開き直す。
///
/// 処理中でも開ける — 処理の答えは依頼した会話へ書かれる（Spec 75）。
#[tauri::command]
pub async fn resume_session(state: State<'_, AppState>, session_id: String) -> CoreResult<()> {
    state.host.orchestrator.resume_session(&session_id).await
}

/// 分岐できる地点（その会話のユーザー発話）を古い順で返す。
#[tauri::command]
pub async fn list_fork_points(
    state: State<'_, AppState>,
    session_id: String,
) -> CoreResult<Vec<fuseforks_core::ForkPoint>> {
    state.host.orchestrator.list_fork_points(&session_id).await
}

/// 会話を `at_seq` **まで含めて**複製し、複製した側を開く。元は不変のまま残る。
#[tauri::command]
pub async fn fork_session(
    state: State<'_, AppState>,
    session_id: String,
    at_seq: u64,
) -> CoreResult<String> {
    state.host.orchestrator.fork_session(&session_id, at_seq).await
}

/// 会話の名前を書き換え、書いた名前を返す（Spec 79 D3）。空なら自動の表題に戻す。
///
/// 80 字（文字数）を超える名前と改行を含む名前は `INVALID_SESSION_TITLE`。`updatedAt` は動かさない。
#[tauri::command]
pub async fn rename_session(
    state: State<'_, AppState>,
    session_id: String,
    title: String,
) -> CoreResult<String> {
    state.host.orchestrator.rename_session(&session_id, &title).await
}

/// 処理の残っている会話の ID（Spec 79 D5）。削除を `SESSION_BUSY` で断る判定と同じ表から引く。
///
/// その時点の写しで、画面は会話一覧を開いている間だけ取り直す。
#[tauri::command]
pub async fn list_busy_sessions(state: State<'_, AppState>) -> CoreResult<Vec<String>> {
    Ok(state.host.orchestrator.busy_sessions())
}

/// 会話の末尾の発話（System 以外を 8 件・古い順。Spec 79 D6）。会話を開かずに読む。
#[tauri::command]
pub async fn session_preview(
    state: State<'_, AppState>,
    session_id: String,
) -> CoreResult<Vec<AgentMessage>> {
    state.host.orchestrator.session_preview(&session_id).await
}

/// 会話を消す。開いている会話を消した場合は次の会話へ切り替わる。
#[tauri::command]
pub async fn delete_session(state: State<'_, AppState>, session_id: String) -> CoreResult<()> {
    state.host.orchestrator.delete_session(&session_id).await
}

/// いまの会話を要約して続ける（Spec 12 P4）。要約できたサーヴァント数を返す。
///
/// **人が押したときだけ走る。** 自動では要約しない — 要約は LLM 呼び出し
/// = トークンで、`token_budget` の天井と競合する。
#[tauri::command]
pub async fn summarize_session(state: State<'_, AppState>) -> CoreResult<usize> {
    state.host.orchestrator.summarize_session().await
}

/// 会話を JSONL で書き出し、**書き出し先のパス**を返す。
///
/// 保存先（`sessions.redb`）はバイナリなので、人が読める出口が無いと診断が
/// grep できなくなる。書き出し先はワークスペース配下の `exports/` に固定する —
/// ファイル選択ダイアログのために plugin を足すより、置き場所を 1 つ決めて
/// パスを画面に出すほうが、依存も操作も少ない。
#[tauri::command]
pub async fn export_session(
    state: State<'_, AppState>,
    session_id: String,
) -> CoreResult<String> {
    let dir = state.host.workspace.join("exports");
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|err| CoreError::ConfigIo {
            path: "exports".to_owned(),
            source: err,
        })?;
    let dest = dir.join(format!("{session_id}.jsonl"));
    state.host.orchestrator.export_session(&session_id, &dest).await?;
    Ok(dest.display().to_string())
}

/// 統計（Spec 39）。`scope` は `{ kind: "session", sessionId } | { kind: "all" }`。
/// 集めるのはコア（`Orchestrator::session_stats`）、畳むのは純関数、ここは渡すだけ。
#[tauri::command]
pub async fn session_stats(
    state: State<'_, AppState>,
    scope: fuseforks_core::stats::StatsScope,
) -> CoreResult<fuseforks_core::stats::StatsReport> {
    state.host.orchestrator.session_stats(scope).await
}

/// 会話の中の図の根（Spec 80）。画面は根の発話に「この依頼の流れ」のアイコンを出すかを決める。
#[tauri::command]
pub async fn causal_roots(
    state: State<'_, AppState>,
    session_id: String,
) -> CoreResult<Vec<fuseforks_core::causal::CausalRoot>> {
    state.host.orchestrator.causal_roots(&session_id)
}

/// 1 依頼の因果の図（Spec 80）。集めて組むのはコア、ここは渡すだけ。
#[tauri::command]
pub async fn causal_timeline(
    state: State<'_, AppState>,
    session_id: String,
    root_id: String,
) -> CoreResult<fuseforks_core::causal::TimelineView> {
    state.host.orchestrator.causal_timeline(&session_id, &root_id).await
}

// ---- 予定（Spec 07） -----------------------------------------------------------

/// UI の一覧 1 行ぶんの予定。
///
/// `next_due_ms` と `recurrence_label` はコア側で算出して同梱する。
/// フロントにカレンダー計算を持たせない（真実が 2 箇所できる）ため、
/// 日本語表記も配送本文と同じ `Recurrence::label_ja` から取る。
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleView {
    /// 予定そのもの（camelCase で平坦化）。
    #[serde(flatten)]
    pub task: fuseforks_core::schedule::ScheduledTask,
    /// 次回の発火予定時刻（epoch ミリ秒）。求まらない場合は `null`。
    pub next_due_ms: Option<u64>,
    /// 再現規則の日本語表記（「毎週 木曜 17:00」）。配送本文の由来と同じ関数。
    pub recurrence_label: String,
    /// 前判定がこの端末で承認済みか（Spec 28）。**前判定が無ければ常に真**。
    ///
    /// 偽の行は発火しても `unapproved` で消化される。**画面がその理由を出せる
    /// ようにここへ載せる** — 出さないと「動かないが理由が分からない」になる。
    pub probe_approved: bool,
    /// 直近 1 回の判定の結末（Spec 28 D8）。まだ 1 度も走っていなければ `null`。
    ///
    /// **プロセス寿命**（再起動で消える）。再起動後の診断は `fuseforks.log` の
    /// `schedule probe:` 行が担う — 第 2 の永続ファイルは作らない。
    pub last_probe: Option<fuseforks_core::schedule_probe::ProbeReport>,
    /// 後判定がこの端末で承認済みか（Spec 46）。**後判定が無ければ常に真**。
    pub acceptance_approved: bool,
    /// 直近 1 回の**検収**の結末（Spec 46）。器も寿命も `last_probe` と同じ。
    pub last_acceptance: Option<fuseforks_core::schedule_probe::ProbeReport>,
    /// 済みの 1 回きりの予定か（Spec 92。`ScheduledTask::is_done` — 消化の記録で決まり、`enabled` は見ない）。
    pub done: bool,
}

impl ScheduleView {
    /// 現在時刻で `next_due` を評価して 1 行に整える。
    fn of(
        task: fuseforks_core::schedule::ScheduledTask,
        approvals: &crate::probe_approvals::ApprovalStore,
        village_id: &str,
        reports: &std::collections::HashMap<String, fuseforks_core::schedule_probe::ProbeReport>,
        acceptance_reports: &std::collections::HashMap<
            String,
            fuseforks_core::schedule_probe::ProbeReport,
        >,
    ) -> Self {
        let last_probe = reports.get(&task.id).cloned();
        let last_acceptance = acceptance_reports.get(&task.id).cloned();
        let next_due_ms = task
            .next_due(&chrono::Local::now())
            .and_then(|due| u64::try_from(due.timestamp_millis()).ok());
        let recurrence_label = task.recurrence.label_ja();
        let approved = |probe: &fuseforks_core::schedule_probe::ScheduleProbe| {
            fuseforks_core::orchestrator::ProbeApprovals::is_approved(
                approvals,
                &probe.approval_key(village_id),
            )
        };
        let probe_approved = task.probe.as_ref().is_none_or(&approved);
        let acceptance_approved = task
            .acceptance
            .as_ref()
            .is_none_or(|acceptance| approved(&acceptance.probe));
        let done = task.is_done();
        Self {
            task,
            next_due_ms,
            recurrence_label,
            probe_approved,
            last_probe,
            acceptance_approved,
            last_acceptance,
            done,
        }
    }
}

/// 登録済みの予定（登録順）。
#[tauri::command]
pub async fn list_schedules(state: State<'_, AppState>) -> CoreResult<Vec<ScheduleView>> {
    let village_id = state.host.orchestrator.village_id().await;
    let reports = state.host.orchestrator.probe_reports().await;
    let acceptance_reports = state.host.orchestrator.acceptance_reports().await;
    Ok(state
        .host.orchestrator
        .schedules()
        .await
        .into_iter()
        .map(|task| {
            ScheduleView::of(
                task,
                &state.host.probe_approvals,
                &village_id,
                &reports,
                &acceptance_reports,
            )
        })
        .collect())
}

/// 予定を登録する。
///
/// **前判定を伴う登録は、ここで承認も書く**（Spec 28 D10）。書いた人 =
/// 承認した人なので、追加の確認ダイアログは出さない — 自分がいま書いた
/// コマンドへの同意をもう一度問うのは、同じ意図の 2 つ目のスイッチになる。
///
/// **順序は 承認 → schedules。** 逆にすると、schedules だけ書けて承認が
/// 書けなかったとき、正当な前判定が `unapproved` で 1 回ぶんの発火を失う。
/// 承認だけ書けた残骸は**何も参照しない鍵**なので無害で、次の保存の掃除が拾う。
#[tauri::command]
pub async fn create_schedule(
    state: State<'_, AppState>,
    to: AgentId,
    message: String,
    recurrence: fuseforks_core::schedule::Recurrence,
    options: Option<fuseforks_core::schedule::ScheduleOptions>,
) -> CoreResult<ScheduleView> {
    let options = options.unwrap_or_default();
    let village_id = state.host.orchestrator.village_id().await;

    // **前判定と後判定の両方を承認する**（Spec 46 — 後判定も同じ承認機構に乗る。
    // 書いた人 = 承認した人、の理屈も同じ）。
    // **人のクリックだけがここへ到達する。** モデルは IPC を呼べないので、
    // `schedules.json` を `file write` で書いても承認は付かない。
    let probes = options
        .probe
        .iter()
        .chain(options.acceptance.as_ref().map(|acceptance| &acceptance.probe));
    for probe in probes {
        state
            .host.probe_approvals
            .approve(probe.approval_key(&village_id))
            .map_err(|reason| fuseforks_core::CoreError::ConfigIo {
                path: crate::probe_approvals::APPROVALS_FILE.to_owned(),
                source: std::io::Error::other(reason),
            })?;
    }

    let task = state
        .host.orchestrator
        .create_schedule(to, message, recurrence, options)
        .await?;

    // 使われなくなった承認を落とす（**時計ではなく参照で**肥大化を止める）。
    // 失敗しても登録は成立しているので、警告に留める。
    if let Err(reason) = state
        .host.probe_approvals
        .retain_for(
            &state.host.orchestrator.schedules().await,
            &state.host.orchestrator.goals().await,
            &village_id,
        )
    {
        fuseforks_core::note!("WARN probe approvals: 掃除に失敗しました: {reason}");
    }

    let reports = state.host.orchestrator.probe_reports().await;
    let acceptance_reports = state.host.orchestrator.acceptance_reports().await;
    Ok(ScheduleView::of(
        task,
        &state.host.probe_approvals,
        &village_id,
        &reports,
        &acceptance_reports,
    ))
}

/// 既存の予定を書き換える（id は不変）。
///
/// **編集も「書いた人 = 承認した人」**（[`create_schedule`] と同じ Spec 28 D10 の
/// 理屈）— いま画面で書き換えた probe への同意をもう一度問わない。
/// 旧いコマンドの承認は後段の掃除（`retain_for`）が落とす — どの予定からも
/// 参照されなくなった鍵を端末に残さない（取り消しの側が本体、の同じ規律）。
///
/// **順序は create と同じ 承認 → schedules → 掃除。** 承認だけ書けた残骸は
/// 何も参照しない鍵なので無害で、更新に失敗しても次の保存の掃除が拾う。
#[tauri::command]
pub async fn update_schedule(
    state: State<'_, AppState>,
    id: String,
    to: AgentId,
    message: String,
    recurrence: fuseforks_core::schedule::Recurrence,
    options: Option<fuseforks_core::schedule::ScheduleOptions>,
) -> CoreResult<ScheduleView> {
    let options = options.unwrap_or_default();
    let village_id = state.host.orchestrator.village_id().await;

    let probes = options
        .probe
        .iter()
        .chain(options.acceptance.as_ref().map(|acceptance| &acceptance.probe));
    for probe in probes {
        state
            .host.probe_approvals
            .approve(probe.approval_key(&village_id))
            .map_err(|reason| fuseforks_core::CoreError::ConfigIo {
                path: crate::probe_approvals::APPROVALS_FILE.to_owned(),
                source: std::io::Error::other(reason),
            })?;
    }

    let task = state
        .host.orchestrator
        .update_schedule(&id, to, message, recurrence, options)
        .await?;

    // 差し替えで参照されなくなった旧コマンドの承認を落とす（create / delete と
    // 同じ掃除。失敗しても更新は成立しているので警告に留める）。
    if let Err(reason) = state
        .host.probe_approvals
        .retain_for(
            &state.host.orchestrator.schedules().await,
            &state.host.orchestrator.goals().await,
            &village_id,
        )
    {
        fuseforks_core::note!("WARN probe approvals: 掃除に失敗しました: {reason}");
    }

    let reports = state.host.orchestrator.probe_reports().await;
    let acceptance_reports = state.host.orchestrator.acceptance_reports().await;
    Ok(ScheduleView::of(
        task,
        &state.host.probe_approvals,
        &village_id,
        &reports,
        &acceptance_reports,
    ))
}

/// 既存の予定の probe（前判定と後判定の両方）を、この端末で実行してよいと
/// 承認する（Spec 28 D10 / Spec 46）。
///
/// **配られた村・手で書いた `schedules.json` の probe はここを通るまで走らない。**
/// 画面がコマンド行の原文（`command` / `args` / `cwd` — 後判定があればそちらも）を
/// 出したうえで、人が中身を見て押す。**1 回の承認で両方に効く** — 画面が両方の
/// 原文を見せていることが前提で、片方ずつ承認する導線は作らない
/// （同じ意図の 2 つ目のスイッチになる）。
///
/// # Errors
/// 該当 ID が無い、probe を 1 つも持たない、または承認ファイルへ書けない場合。
#[tauri::command]
pub async fn approve_schedule_probe(state: State<'_, AppState>, id: String) -> CoreResult<()> {
    let village_id = state.host.orchestrator.village_id().await;
    let tasks = state.host.orchestrator.schedules().await;
    let task = tasks
        .iter()
        .find(|task| task.id == id)
        .ok_or_else(|| fuseforks_core::CoreError::ScheduleNotFound(id.clone()))?;
    let probes: Vec<_> = task
        .probe
        .iter()
        .chain(task.acceptance.as_ref().map(|acceptance| &acceptance.probe))
        .collect();
    if probes.is_empty() {
        return Err(fuseforks_core::CoreError::InvalidSchedule {
            reason: "この予定は前判定も後判定も持ちません".to_owned(),
        });
    }

    for probe in probes {
        state
            .host.probe_approvals
            .approve(probe.approval_key(&village_id))
            .map_err(|reason| fuseforks_core::CoreError::ConfigIo {
                path: crate::probe_approvals::APPROVALS_FILE.to_owned(),
                source: std::io::Error::other(reason),
            })?;
    }
    Ok(())
}

/// 予定を削除する。復元はできない。
///
/// **前判定の承認も一緒に落とす。** ここが承認を取り消す唯一の経路で、
/// 残すと「予定を消したのに端末には承認が残る」状態になる — そのあと
/// **GUI を通らない経路**（配られた村・手書きの `schedules.json`）で同じ
/// `command` / `args` / `cwd` が入ってくると、人が押していないのに走る。
///
/// **順序は schedules → 承認。** [`create_schedule`] と逆なのは、守る向きが
/// 逆だから — あちらは「承認だけ書けた残骸は無害」なので承認を先に書く。
/// こちらは**予定だけ消えて承認が残るほうが危険**なので、予定を消してから掃除する。
#[tauri::command]
pub async fn delete_schedule(state: State<'_, AppState>, id: String) -> CoreResult<()> {
    state.host.orchestrator.delete_schedule(&id).await?;

    // 掃除に失敗しても削除は成立しているので、警告に留める（create 側と同じ）。
    let village_id = state.host.orchestrator.village_id().await;
    if let Err(reason) = state
        .host.probe_approvals
        .retain_for(
            &state.host.orchestrator.schedules().await,
            &state.host.orchestrator.goals().await,
            &village_id,
        )
    {
        fuseforks_core::note!("WARN probe approvals: 掃除に失敗しました: {reason}");
    }
    Ok(())
}

/// 予定の一時停止・再開。
#[tauri::command]
pub async fn set_schedule_enabled(
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
) -> CoreResult<()> {
    state.host.orchestrator.set_schedule_enabled(&id, enabled).await
}

// ---- 目標（Spec 92） --------------------------------------------------------------

/// 目標の一覧の 1 行。目標そのもの（`goals.json` の形）に、画面が要る今の状態を足す。
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalView {
    /// 目標そのもの（camelCase で平坦化）。
    #[serde(flatten)]
    pub goal: fuseforks_core::goal::Goal,
    /// 走っている発火が残りから取り置いている実効トークン。
    pub reserved: u64,
    /// 担当の個体が村に居るか。偽なら結び付いた予定は発火しない。
    pub owner_exists: bool,
    /// 完了の検査がこの端末で承認済みか。**検査が無ければ常に真。**
    pub done_check_approved: bool,
    /// 完了の検査の直近 1 回の結末（プロセス寿命）。
    pub last_check: Option<fuseforks_core::schedule_probe::ProbeReport>,
    /// メモの字数（上限は 20,000）。
    pub memo_chars: usize,
    /// 「メモがいっぱい」で担当の追記を断ったままか（利用者がメモを直すと外れる）。
    pub memo_full: bool,
    /// 結び付いた予定の数。
    pub bound_schedules: usize,
}

async fn goal_views(state: &State<'_, AppState>) -> Vec<GoalView> {
    let orchestrator = &state.host.orchestrator;
    let village_id = orchestrator.village_id().await;
    let reserved = orchestrator.goal_reservations().await;
    let reports = orchestrator.goal_check_reports().await;
    let full = orchestrator.goals_with_full_memo().await;
    let schedules = orchestrator.schedules().await;
    let agents: std::collections::HashSet<AgentId> =
        orchestrator.snapshots().await.into_iter().map(|agent| agent.id).collect();
    let mut views = Vec::new();
    for goal in orchestrator.goals().await {
        let done_check_approved = goal.done_check.as_ref().is_none_or(|probe| {
            fuseforks_core::orchestrator::ProbeApprovals::is_approved(
                &*state.host.probe_approvals,
                &probe.approval_key(&village_id),
            )
        });
        let memo_chars = orchestrator
            .goal_memo(&goal.id)
            .await
            .map(|memo| memo.chars().count())
            .unwrap_or(0);
        views.push(GoalView {
            reserved: reserved.get(&goal.id).copied().unwrap_or(0),
            owner_exists: agents.contains(&goal.owner),
            done_check_approved,
            last_check: reports.get(&goal.id).cloned(),
            memo_chars,
            memo_full: full.contains(&goal.id),
            bound_schedules: schedules
                .iter()
                .filter(|task| task.goal_id.as_deref() == Some(goal.id.as_str()))
                .count(),
            goal,
        });
    }
    views
}

/// 完了の検査を承認の棚へ書く（書いた人 = 承認した人。予定の前判定と同じ理屈）。
fn approve_done_check(
    state: &State<'_, AppState>,
    draft: &fuseforks_core::goal::GoalDraft,
    village_id: &str,
) -> CoreResult<()> {
    let Some(probe) = &draft.done_check else {
        return Ok(());
    };
    state
        .host
        .probe_approvals
        .approve(probe.approval_key(village_id))
        .map_err(|reason| fuseforks_core::CoreError::ConfigIo {
            path: crate::probe_approvals::APPROVALS_FILE.to_owned(),
            source: std::io::Error::other(reason),
        })
}

/// 使われなくなった承認を落とす（予定の IPC と同じ掃除。失敗しても操作は成立しているので警告に留める）。
async fn prune_probe_approvals(state: &State<'_, AppState>) {
    let village_id = state.host.orchestrator.village_id().await;
    if let Err(reason) = state.host.probe_approvals.retain_for(
        &state.host.orchestrator.schedules().await,
        &state.host.orchestrator.goals().await,
        &village_id,
    ) {
        fuseforks_core::note!("WARN probe approvals: 掃除に失敗しました: {reason}");
    }
}

/// 目標の一覧（作った順）。
#[tauri::command]
pub async fn list_goals(state: State<'_, AppState>) -> CoreResult<Vec<GoalView>> {
    Ok(goal_views(&state).await)
}

/// 目標を作る。**完了の検査を伴うなら、ここで承認も書く**（順序は予定と同じ 承認 → 目標 → 掃除）。
#[tauri::command]
pub async fn create_goal(
    state: State<'_, AppState>,
    draft: fuseforks_core::goal::GoalDraft,
) -> CoreResult<fuseforks_core::goal::Goal> {
    let village_id = state.host.orchestrator.village_id().await;
    approve_done_check(&state, &draft, &village_id)?;
    let goal = state.host.orchestrator.create_goal(draft).await?;
    prune_probe_approvals(&state).await;
    Ok(goal)
}

/// 目標を直した結果。
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalUpdated {
    /// 直した後の目標。
    pub goal: fuseforks_core::goal::Goal,
    /// 担当を変えたことで、宛先が新しい担当へ変わった予定の数。
    pub moved_schedules: usize,
}

/// 目標を直す。担当を変えると、結び付いた予定の宛先も一緒に変わる。
#[tauri::command]
pub async fn update_goal(
    state: State<'_, AppState>,
    id: String,
    draft: fuseforks_core::goal::GoalDraft,
) -> CoreResult<GoalUpdated> {
    let village_id = state.host.orchestrator.village_id().await;
    approve_done_check(&state, &draft, &village_id)?;
    let (goal, moved_schedules) = state.host.orchestrator.update_goal(&id, draft).await?;
    // 差し替えで参照されなくなった旧い検査の承認を落とす。
    prune_probe_approvals(&state).await;
    Ok(GoalUpdated { goal, moved_schedules })
}

/// 利用者が目標の状態を変える操作。
#[derive(Debug, Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalAction {
    /// 一時停止する。
    Pause,
    /// 動いている状態へ戻す。
    Resume,
    /// 達成にする。
    Achieve,
    /// 止める。
    Stop,
}

/// 目標の状態を変える（一時停止・再開・達成にする・止める）。
#[tauri::command]
pub async fn set_goal_status(
    state: State<'_, AppState>,
    id: String,
    action: GoalAction,
) -> CoreResult<fuseforks_core::goal::Goal> {
    let orchestrator = &state.host.orchestrator;
    match action {
        GoalAction::Pause => orchestrator.pause_goal(&id).await,
        GoalAction::Resume => orchestrator.resume_goal(&id).await,
        GoalAction::Achieve => orchestrator.achieve_goal(&id).await,
        GoalAction::Stop => orchestrator.stop_goal(&id).await,
    }
}

/// 目標を消す。結び付いた予定は無効にして目標を外す（予定は残す）。戻り値は無効にした予定の数。
/// **順序は 目標 → 承認の掃除**（予定の削除と同じ向き — 目標だけ消えて検査の承認が残る形を作らない）。
#[tauri::command]
pub async fn delete_goal(state: State<'_, AppState>, id: String) -> CoreResult<usize> {
    let unbound = state.host.orchestrator.delete_goal(&id).await?;
    // 消した目標の検査の承認を落とす。
    prune_probe_approvals(&state).await;
    Ok(unbound)
}

/// 目標のメモ（全文）。
#[tauri::command]
pub async fn get_goal_memo(state: State<'_, AppState>, id: String) -> CoreResult<String> {
    state.host.orchestrator.goal_memo(&id).await
}

/// 利用者がメモを直す（全文の置き換え。20,000 字まで）。
#[tauri::command]
pub async fn set_goal_memo(state: State<'_, AppState>, id: String, text: String) -> CoreResult<()> {
    state.host.orchestrator.set_goal_memo(&id, text).await
}

/// 提案を承認する。**ここで初めて 1 回きりの予定になる。** 人のクリックだけがここへ到達する。
#[tauri::command]
pub async fn approve_goal_proposal(
    state: State<'_, AppState>,
    id: String,
    continue_session: Option<bool>,
) -> CoreResult<()> {
    // 省略は新しい会話（既定）。開いている会話に続けるのは、承認の横のチェックを付けたときだけ。
    state
        .host
        .orchestrator
        .approve_goal_proposal(&id, continue_session.unwrap_or(false))
        .await
        .map(|_| ())
}

/// 提案を却下する。予定は作らない。
#[tauri::command]
pub async fn reject_goal_proposal(state: State<'_, AppState>, id: String) -> CoreResult<()> {
    state.host.orchestrator.reject_goal_proposal(&id).await.map(|_| ())
}

/// 承認を待っている目標の案（Spec 93。古い順）。画面はこの一覧だけで帯とタブを描く。
#[tauri::command]
pub async fn list_goal_suggestions(
    state: State<'_, AppState>,
) -> CoreResult<Vec<fuseforks_core::orchestrator::GoalSuggestionView>> {
    Ok(state.host.orchestrator.goal_suggestions().await)
}

/// 目標の案を承認して目標を作る。`edited` があれば、その中身だけで作る（直して承認）。
///
/// **順序は `create_goal` と同じ 承認 → 目標 → 掃除。** 端末の承認を書けなければ目標を作らず、案は残る。
/// 目標の側で断られたときも掃除を通し、先に書いた承認を残さない。
#[tauri::command]
pub async fn accept_goal_suggestion(
    state: State<'_, AppState>,
    id: String,
    edited: Option<fuseforks_core::goal_suggestion::EditedSuggestion>,
) -> CoreResult<fuseforks_core::goal::Goal> {
    if let Some(edited) = &edited {
        let village_id = state.host.orchestrator.village_id().await;
        approve_done_check(&state, &edited.draft, &village_id)?;
    }
    let goal = state.host.orchestrator.accept_goal_suggestion(&id, edited).await;
    prune_probe_approvals(&state).await;
    goal
}

/// 目標の案を却下する。
#[tauri::command]
pub async fn dismiss_goal_suggestion(state: State<'_, AppState>, id: String) -> CoreResult<()> {
    state.host.orchestrator.dismiss_goal_suggestion(&id).await
}

/// 完了の検査の実行を、この端末で承認する（配られた村・`bake` の写しを GUI で開いたとき用）。
///
/// # Errors
/// 該当 ID が無い、検査を持たない、または承認ファイルへ書けない場合。
#[tauri::command]
pub async fn approve_goal_check(state: State<'_, AppState>, id: String) -> CoreResult<()> {
    let village_id = state.host.orchestrator.village_id().await;
    let goals = state.host.orchestrator.goals().await;
    let goal = goals
        .iter()
        .find(|goal| goal.id == id)
        .ok_or_else(|| fuseforks_core::CoreError::GoalNotFound(id.clone()))?;
    let probe = goal.done_check.as_ref().ok_or_else(|| fuseforks_core::CoreError::InvalidGoal {
        reason: "この目標は完了の検査を持ちません".to_owned(),
    })?;
    state
        .host
        .probe_approvals
        .approve(probe.approval_key(&village_id))
        .map_err(|reason| fuseforks_core::CoreError::ConfigIo {
            path: crate::probe_approvals::APPROVALS_FILE.to_owned(),
            source: std::io::Error::other(reason),
        })
}

/// 単価表の取得元の設定を返す（Spec 41）。**取りに行かない。**
#[tauri::command]
pub async fn pricing_source_status(
    state: State<'_, AppState>,
) -> CoreResult<crate::pricing_source::PricingSourceView> {
    let store = state.host.pricing_source.lock().await;
    Ok(crate::pricing_source::PricingSourceView {
        url: store.config().url.clone(),
        blocked: store.blocked().map(str::to_owned),
    })
}

/// 取得元の URL を保存する。**保存しただけでは取りに行かない**（凍結）。
///
/// # Errors
/// 設定ファイルが読めず保存できない場合 [`CoreError::ConfigIo`]。
#[tauri::command]
pub async fn save_pricing_source(
    state: State<'_, AppState>,
    url: String,
) -> CoreResult<crate::pricing_source::PricingSourceView> {
    let mut store = state.host.pricing_source.lock().await;
    store
        .save(crate::pricing_source::PricingSourceConfig { url })
        .map_err(|reason| CoreError::ConfigIo {
            path: crate::pricing_source::CONFIG_FILE.to_owned(),
            source: std::io::Error::other(reason),
        })?;
    Ok(crate::pricing_source::PricingSourceView {
        url: store.config().url.clone(),
        blocked: store.blocked().map(str::to_owned),
    })
}

/// 単価表を取りに行く。**利用者がボタンを押したときだけ呼ばれる唯一の入口。**
///
/// **`fetch_table` の呼び出し元はここ 1 箇所に限る**（Spec 41 の凍結事項。
/// 起動経路・画面遷移・タイマーから呼んではならない）。
///
/// # Errors
/// URL が未設定・不正、通信に失敗、表として読めない場合 [`CoreError::ConfigIo`]。
#[tauri::command]
pub async fn fetch_model_prices(
    state: State<'_, AppState>,
) -> CoreResult<crate::pricing_source::FetchedPrices> {
    // **読めない `pricing.json` のあいだは取りに行かない**（Spec 77 N2）。読めないときの設定は既定の配信元
    // なので、`config().url` をそのまま使うと、外へ出ない設定にしていた人でも既定の配信元へ出る。
    let url = {
        let store = state.host.pricing_source.lock().await;
        store
            .fetch_url()
            .map_err(|reason| CoreError::PricingFetch { reason })?
    };
    // **`ConfigIo` へ畳まない**（`PricingFetch` の doc）。理由ごとに次の手が違う —
    // 未設定なら URL を入れる / https でないなら直す / 通信の失敗なら回線か URL /
    // 表が壊れているなら表を直す。畳むと全部「設定ファイルの入出力に失敗」になり、
    // **壊れていない `pricing.json` を名指しする**。
    let table = crate::pricing_source::fetch_table(&url)
        .await
        .map_err(|reason| CoreError::PricingFetch { reason })?;
    Ok(crate::pricing_source::FetchedPrices::from(table))
}

// ---- ツール結果の即時圧縮（Spec 59 P2） -------------------------------------
//
// **投影を持たない**（読むのはシステム設定のページだけ）ので、フロントは生の
// `ipc` で呼ぶ。5 本とも**同じ `JevSettingsView` を返す** — 変更のたびに画面が
// 状態を組み直すのではなく、コアが決めた判定（`can_enable` / `active`）を返す。

/// 圧縮の設定を読む。**トークンの値は返さない**（登録済みかだけ）。
#[tauri::command]
pub async fn get_jev_settings(
    state: State<'_, AppState>,
) -> CoreResult<crate::jev_settings::JevSettingsView> {
    let store = state.host.jev.lock().await;
    Ok(crate::jev_settings::view(&store, state.host.secrets.as_ref()))
}

/// 圧縮の設定を保存し、採点器を差し込み直す。**押した時点で反映**（MCP のページと同じ）。
///
/// # Errors
/// 設定ファイルが読めず保存できない場合 [`CoreError::ConfigIo`]。
#[tauri::command]
pub async fn set_jev_settings(
    state: State<'_, AppState>,
    enabled: bool,
    account_id: String,
    threshold: f32,
) -> CoreResult<crate::jev_settings::JevSettingsView> {
    let mut store = state.host.jev.lock().await;
    store
        .save(crate::jev_settings::JevSettingsConfig {
            enabled,
            account_id,
            threshold,
        })
        .map_err(|reason| CoreError::ConfigIo {
            path: crate::jev_settings::CONFIG_FILE.to_owned(),
            source: std::io::Error::other(reason),
        })?;
    apply_jev(&state, &store).await;
    Ok(crate::jev_settings::view(&store, state.host.secrets.as_ref()))
}

/// API トークンを資格情報ストアへ書き、採点器を差し込み直す。
///
/// **値を返す口は作らない**（モデルの API キーと同じ扱い）。
///
/// # Errors
/// 資格情報ストアへ書けない場合。
#[tauri::command]
pub async fn set_jev_token(
    state: State<'_, AppState>,
    secret: String,
) -> CoreResult<crate::jev_settings::JevSettingsView> {
    // 貼り付け由来の前後空白を落とす（`set_credential` と同じ規律）。
    state
        .host.secrets
        .set(crate::jev_settings::TOKEN_KEY, secret.trim())?;
    let store = state.host.jev.lock().await;
    apply_jev(&state, &store).await;
    Ok(crate::jev_settings::view(&store, state.host.secrets.as_ref()))
}

/// API トークンを削除し、採点器を外す。
///
/// # Errors
/// 資格情報ストアから削除できない場合。
#[tauri::command]
pub async fn clear_jev_token(
    state: State<'_, AppState>,
) -> CoreResult<crate::jev_settings::JevSettingsView> {
    state.host.secrets.delete(crate::jev_settings::TOKEN_KEY)?;
    let store = state.host.jev.lock().await;
    apply_jev(&state, &store).await;
    Ok(crate::jev_settings::view(&store, state.host.secrets.as_ref()))
}

/// 接続を確かめる。**2 段落を 1 回投げる唯一の入口。**
///
/// **起動経路・画面遷移・タイマーから呼んではならない**（押していないのに外へ
/// 出る経路を作らない。Spec 59 D10。`pricing_fetch_freeze` と同じ形の凍結）。
/// **設定が OFF でも押せる** — 入れた鍵が通るかを、ON にする前に確かめたい。
///
/// # Errors
/// Account ID かトークンが無い、通信に失敗した、応答を解釈できない場合。
#[tauri::command]
pub async fn test_jev(state: State<'_, AppState>) -> CoreResult<crate::jev_settings::JevProbeView> {
    let scorer = {
        let store = state.host.jev.lock().await;
        crate::jev_settings::scorer_for(store.config(), state.host.secrets.as_ref())
    }
    .map_err(|reason| CoreError::JevProbe { reason })?;
    let probe = scorer
        .probe()
        .await
        .map_err(|reason| CoreError::JevProbe { reason })?;
    Ok(probe.into())
}

// ---- 画像生成（Spec 76 P2） --------------------------------------------------
//
// **投影を持たない**（読むのはシステム設定のページと、サーヴァント設定の注記だけ）ので、
// フロントは生の `ipc` で呼ぶ。接続確認以外の 4 本は**同じ `ImageGenSettingsView` を返す** —
// 「いま効いているか」はコアの `status` の 1 実装が決め、画面は同じ判定を書かない。

/// 画像生成の設定を読む。**鍵の値は返さない**（登録済みかだけ）。外へは 1 バイトも出ない。
#[tauri::command]
pub async fn get_image_gen_settings(
    state: State<'_, AppState>,
) -> CoreResult<crate::image_gen_settings::ImageGenSettingsView> {
    let store = state.host.image_gen.lock().await;
    Ok(crate::image_gen_settings::view(&store, state.host.secrets.as_ref()))
}

/// 画像生成の設定を保存し、差し込み口を埋め直す。**押した時点で反映**（Jev のページと同じ）。
///
/// # Errors
/// 設定ファイルが読めず保存できない場合 [`CoreError::ConfigIo`]。
#[tauri::command]
pub async fn set_image_gen_settings(
    state: State<'_, AppState>,
    config: crate::image_gen_settings::ImageGenSettingsConfig,
) -> CoreResult<crate::image_gen_settings::ImageGenSettingsView> {
    let mut store = state.host.image_gen.lock().await;
    store.save(config).map_err(|reason| CoreError::ConfigIo {
        path: crate::image_gen_settings::CONFIG_FILE.to_owned(),
        source: std::io::Error::other(reason),
    })?;
    crate::image_gen_settings::apply_and_note(
        &state.host.image_gen_slot,
        &store,
        state.host.secrets.as_ref(),
    );
    Ok(crate::image_gen_settings::view(&store, state.host.secrets.as_ref()))
}

/// 接続先の鍵を資格情報ストアへ書き、差し込み口を埋め直す。**値を返す口は作らない。**
///
/// # Errors
/// 資格情報ストアへ書けない場合。
#[tauri::command]
pub async fn set_image_gen_key(
    state: State<'_, AppState>,
    provider: fuseforks_core::image_gen::ImageProvider,
    secret: String,
) -> CoreResult<crate::image_gen_settings::ImageGenSettingsView> {
    // 貼り付け由来の前後空白を落とす（`set_credential` と同じ規律）。
    state
        .host
        .secrets
        .set(crate::image_gen_settings::key_name(provider), secret.trim())?;
    let store = state.host.image_gen.lock().await;
    crate::image_gen_settings::apply_and_note(
        &state.host.image_gen_slot,
        &store,
        state.host.secrets.as_ref(),
    );
    Ok(crate::image_gen_settings::view(&store, state.host.secrets.as_ref()))
}

/// 接続先の鍵を削除し、差し込み口を埋め直す（選んでいる接続先の鍵なら空く）。
///
/// # Errors
/// 資格情報ストアから削除できない場合。
#[tauri::command]
pub async fn clear_image_gen_key(
    state: State<'_, AppState>,
    provider: fuseforks_core::image_gen::ImageProvider,
) -> CoreResult<crate::image_gen_settings::ImageGenSettingsView> {
    state
        .host
        .secrets
        .delete(crate::image_gen_settings::key_name(provider))?;
    let store = state.host.image_gen.lock().await;
    crate::image_gen_settings::apply_and_note(
        &state.host.image_gen_slot,
        &store,
        state.host.secrets.as_ref(),
    );
    Ok(crate::image_gen_settings::view(&store, state.host.secrets.as_ref()))
}

/// 接続を確かめる。**画像を作らない GET を 1 本投げる唯一の入口。**
///
/// **起動経路・画面遷移・タイマーから呼んではならない**（押していないのに外へ出る経路を
/// 作らない。Spec 76 D8・`test_jev` と同じ凍結）。失敗は `Err` ではなく結果の `outcome` で返る。
#[tauri::command]
pub async fn test_image_gen(
    state: State<'_, AppState>,
) -> CoreResult<crate::image_gen_settings::ImageGenProbeView> {
    // 設定の写しを取ってから錠を離す（20 秒の往復の間、保存を止めない）。
    let config = state.host.image_gen.lock().await.config().clone();
    Ok(crate::image_gen_settings::probe(&config, state.host.secrets.as_ref()).await)
}

/// モデルテンプレートの接続テスト（Spec 68）。**保存済みの**テンプレートで LLM を 1 回だけ呼ぶ。
///
/// **押したときだけ呼ぶ**（起動経路・画面遷移・タイマーから呼ばない — D9）。LLM の失敗は `Err` ではなく
/// 結果の `result: "failed"` で返る（画面へ表示用の分類を届けるため）。
///
/// # Errors
/// テンプレートが保存されていない（`MODEL_TEMPLATE_NOT_FOUND`）ときだけ。
#[tauri::command]
pub async fn test_model_template(
    state: State<'_, AppState>,
    template_id: ModelTemplateId,
) -> CoreResult<fuseforks_core::template_probe::TemplateProbe> {
    state.host.orchestrator.probe_template(&template_id).await
}

/// 設定・トークンを変えた後に採点器を差し込み直す。**呼び出し元は上の 3 本だけ。**
async fn apply_jev(
    state: &State<'_, AppState>,
    store: &crate::jev_settings::JevSettingsStore,
) {
    crate::jev_settings::apply(
        &state.host.orchestrator,
        store.config(),
        store.blocked().is_some(),
        state.host.secrets.as_ref(),
    )
    .await;
}

// ---- 発話の中のファイルの位置（2026-11-08） -------------------------------------

/// 発話に書かれたパスを解決する。相対パスは `work_dir`（発言した個体・付箋を書いた個体の作業フォルダ。
/// 画面が投影から渡す）から。**実在しなければ `None`**（画面は「見つかりません」を出す）。
///
/// **`async` で受ける**（Spec 77 #25c）— 同期のコマンドは Windows では UI のスレッドで走り、応答しない
/// UNC の共有を指すと SMB のタイムアウトまで窓が「応答なし」になる。
#[tauri::command(async)]
pub fn resolve_message_path(
    work_dir: Option<String>,
    raw: String,
) -> Option<crate::editor::ResolvedPath> {
    let work_dir = work_dir.map(std::path::PathBuf::from);
    crate::editor::resolve_message_path(work_dir.as_deref(), &raw)
}

/// 外部エディタの設定（端末の棚 `editor.json`）。組み立て前でも読める。
#[tauri::command]
pub fn get_editor_settings(
    editor: State<'_, crate::editor::EditorState>,
) -> crate::editor::EditorSettings {
    editor
        .store
        .lock()
        .map(|store| store.settings())
        .unwrap_or_default()
}

/// 外部エディタの設定を保存する。空白だけの引数は落とす。
///
/// # Errors
/// `editor.json` を書けなかった場合 [`CoreError::ConfigIo`]。
#[tauri::command]
pub fn set_editor_settings(
    editor: State<'_, crate::editor::EditorState>,
    command: String,
    args: Vec<String>,
) -> CoreResult<crate::editor::EditorSettings> {
    let next = crate::editor::EditorSettings {
        command: command.trim().to_owned(),
        args: args
            .into_iter()
            .map(|arg| arg.trim().to_owned())
            .filter(|arg| !arg.is_empty())
            .collect(),
    };
    let mut store = editor.store.lock().map_err(|_| CoreError::ConfigIo {
        path: crate::editor::CONFIG_FILE.to_owned(),
        source: std::io::Error::other("設定の棚を開けませんでした"),
    })?;
    store.save(next.clone()).map_err(|reason| CoreError::ConfigIo {
        path: crate::editor::CONFIG_FILE.to_owned(),
        source: std::io::Error::other(reason),
    })?;
    Ok(next)
}

/// 解決済みのパスを外部エディタで開く。起動するコマンドは棚から読む（画面からは渡させない）。
///
/// # Errors
/// 未設定・コマンドが見つからない・パスが無い・起動に失敗した場合（理由の文）。
///
/// **`async` で受ける**（Spec 77 #25c — `resolve_message_path` と同じ理由。PATH の探索と `spawn` を含む）。
#[tauri::command(async)]
pub fn open_in_editor(
    editor: State<'_, crate::editor::EditorState>,
    path: String,
    line: Option<u32>,
) -> Result<(), String> {
    let settings = editor
        .store
        .lock()
        .map(|store| store.settings())
        .map_err(|_| "設定の棚を開けませんでした".to_owned())?;
    crate::editor::open_in_editor(&settings, &path, line)
}

/// OS の通知を出す（2026-12-17）。押されたら窓を前面へ戻す — 中身は [`crate::os_notice`]。
/// 出すかの判断・見出し・本文・権限の確認は画面側（`lib/osNotice.ts` / `lib/osNotify.ts`）。
///
/// **`async` で受ける** — Linux は D-Bus の呼び出しで、Windows は WinRT の呼び出しで塞がる。
#[tauri::command(async)]
pub fn show_os_notice(app: tauri::AppHandle, title: String, body: Option<String>) -> Result<(), String> {
    crate::os_notice::show(&app, &title, body.as_deref())
}

// ---- ローカルのモデル（Spec 86 P2） ---------------------------------------------

/// ローカルのモデルの口。GUI は `{app_local_data_dir}` を必ず渡すので、無いのは組み立ての誤りだけ。
fn local_models(
    state: &State<'_, AppState>,
) -> CoreResult<std::sync::Arc<fuseforks_host::local_llm::manage::LocalModels>> {
    state.host.local_models.clone().ok_or_else(|| CoreError::ConfigIo {
        path: fuseforks_host::local_llm::LOCAL_LLM_DIR.to_owned(),
        source: std::io::Error::other("ローカルのモデルの置き場がありません"),
    })
}

/// 推論サーバー・入れたモデル・取得の今の姿。**手元だけを見る**（外へ出ない）。
///
/// # Errors
/// 置き場が無い場合。
#[tauri::command]
pub async fn get_local_llm(
    state: State<'_, AppState>,
) -> CoreResult<fuseforks_host::local_llm::manage::LocalLlmView> {
    Ok(local_models(&state)?.view(&state.host.orchestrator).await)
}

/// 取得を始める（`model` が無ければ推論サーバーだけ）。終わりは待たず、進みと結末は
/// [`crate::state::LOCAL_DOWNLOAD_EVENT`] で届く。
///
/// **押したときだけ呼ぶ**（起動経路・画面遷移・タイマーから呼ばない — `local_llm_contract` 3・15）。
///
/// # Errors
/// 置き場が無い場合。始められなかった理由は `Err` ではなく結果の値で返る。
#[tauri::command]
pub async fn start_local_download(
    state: State<'_, AppState>,
    model: Option<fuseforks_core::LocalModelRef>,
) -> CoreResult<fuseforks_host::local_llm::manage::StartOutcome> {
    Ok(local_models(&state)?.start(model))
}

/// 取得を取り消す。取っていなければ何もしない。
///
/// # Errors
/// 置き場が無い場合。
#[tauri::command]
pub async fn cancel_local_download(state: State<'_, AppState>) -> CoreResult<()> {
    local_models(&state)?.cancel();
    Ok(())
}

/// 終わった取得の結末を片付ける。
///
/// # Errors
/// 置き場が無い場合。
#[tauri::command]
pub async fn dismiss_local_download(state: State<'_, AppState>) -> CoreResult<()> {
    local_models(&state)?.dismiss();
    Ok(())
}

/// ローカルのモデルに GPU を使うか（端末の設定。Spec 87・`local_llm_contract` 22）。
///
/// 動いているサーバーは止めず、次の呼び出しで起こし直す。
///
/// # Errors
/// 設定ファイルが読めない（書き戻さない）・書けない場合。
#[tauri::command]
pub async fn set_local_use_gpu(state: State<'_, AppState>, use_gpu: bool) -> CoreResult<()> {
    local_models(&state)?.set_use_gpu(use_gpu).map_err(|why| CoreError::ConfigIo {
        path: format!("{}/settings.json", fuseforks_host::local_llm::LOCAL_LLM_DIR),
        source: std::io::Error::other(why),
    })
}

/// モデルをごみ箱へ送る。使っている個体が動いていれば `in_use` で断る。
///
/// # Errors
/// 置き場が無い場合。
#[tauri::command]
pub async fn trash_local_model(
    state: State<'_, AppState>,
    model: fuseforks_core::LocalModelRef,
) -> CoreResult<fuseforks_host::local_llm::manage::TrashOutcome> {
    Ok(local_models(&state)?.trash(&state.host.orchestrator, &model).await)
}
