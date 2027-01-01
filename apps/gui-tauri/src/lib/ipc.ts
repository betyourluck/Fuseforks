/**
 * Tauri IPC の型付きラッパ。
 *
 * `invoke` を直接呼ぶ代わりにここを通すことで、
 * - コマンド名の打ち間違いをコンパイル時に検出できる
 * - エラーが必ず {@link ErrorPayload} 形で返ることを型で保証できる
 *
 * Rust 側は引数名を snake_case で宣言しているが、Tauri v2 が JS の camelCase を
 * 自動変換するため、呼び出し側はキャメルケースで書く。
 */

import { invoke } from "@tauri-apps/api/core";

import { i18n } from "../i18n";
import type {
  ActivityRequest,
  AgentId,
  SkillEntry,
  SkillFileContent,
  SkillFileExpected,
  SkillFileList,
  SkillFileWriteOutcome,
  AgentMcpStatus,
  AgentMessage,
  AgentSnapshot,
  AgentSpec,
  ApprovalOutcome,
  AssistReply,
  AssistRequest,
  AttachmentPayload,
  AttachmentSaveOutcome,
  BlackboardNote,
  CommandPolicyView,
  ConfigFileKind,
  ErrorPayload,
  ForkPoint,
  DisplayLanguage,
  McpHostStatus,
  StartupSettings,
  EditorSettings,
  ResolvedPath,
  AutostartView,
  ModelTemplate,
  ModelTemplateId,
  NextStepsStatus,
  AgentGroup,
  GroupId,
  JudgeSpec,
  JudgeTrial,
  JudgeView,
  Role,
  RoleId,
  McpConfig,
  McpSecretView,
  McpOAuthOutcome,
  McpOAuthRevokeOutcome,
  McpServerStatus,
  PlanTaskInput,
  PlanWaveRecord,
  Recurrence,
  RunApproval,
  ToolCallDetail,
  ScheduleOptions,
  ScheduleView,
  GoalAction,
  EditedGoalSuggestion,
  GoalDraft,
  GoalSuggestionView,
  GoalView,
  SessionSummary,
  FetchedPrices,
  ImageGenProbeView,
  LocalDownloadStart,
  LocalLlmView,
  LocalModelRef,
  LocalModelTrash,
  ImageGenSettingsConfig,
  ImageGenSettingsView,
  ImageProvider,
  JevProbeView,
  JevSettingsView,
  PricingSourceView,
  StatsReport,
  StatsScope,
  CausalRoot,
  TimelineView,
  TemplateProbe,
  TopologyEdge,
  TopologyPosition,
  WorkDirListing,
} from "../types";

/**
 * Rust 側から返る失敗を、常に {@link ErrorPayload} の形へ正規化する。
 *
 * Tauri のブリッジ自体が落ちた場合（コマンド名の誤りなど）は `ErrorPayload` に
 * ならないため、ここで包み直す。UI 側に「形が 2 通りある」状態を持ち込まない。
 */
export function toErrorPayload(error: unknown): ErrorPayload {
  if (
    typeof error === "object" &&
    error !== null &&
    "code" in error &&
    "message" in error
  ) {
    return error as ErrorPayload;
  }
  return {
    code: "IPC_FAILED",
    message:
      typeof error === "string" ? error : i18n.global.t("orchestrator.ipcFailed"),
    detail: error instanceof Error ? error.message : null,
    agentId: null,
    retryable: false,
    retryAfterSecs: null,
    imagesRejected: false,
    timeoutSecs: null,
    localModel: null,
  };
}

/**
 * 引数を素の JSON 値へ落とす。
 *
 * Tauri v2 の IPC は structured clone を通るため、**Vue の reactive Proxy を
 * そのまま渡すと `DataCloneError` で弾かれる**。呼び出し側で `toRaw` を
 * 掛けて回る方式は、新しい画面を足すたびに同じ穴が空くので採らない。
 * 境界であるここで 1 回だけ正規化し、上位はリアクティブな値を素直に渡せるようにする。
 *
 * `undefined` のキーは JSON 化の過程で落ちる。Rust 側は該当引数を `Option` で
 * 受けており、キーの不在は `None` として解釈されるため、これで整合する。
 */
function toPlain(args?: Record<string, unknown>): Record<string, unknown> | undefined {
  if (args === undefined) return undefined;
  return JSON.parse(JSON.stringify(args)) as Record<string, unknown>;
}

/** `invoke` の薄いラッパ。失敗は必ず {@link ErrorPayload} として throw する。 */
async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(command, toPlain(args));
  } catch (error) {
    throw toErrorPayload(error);
  }
}

// ---- 起動ハンドシェイク -------------------------------------------------------

/** 起動の進み具合。`commands.rs` の `BootStatus` と一致させること。 */
export interface BootStatus {
  ready: boolean;
  error: string | null;
  /**
   * 失敗の印（Spec 64 D3）。村を別のプロセスが開いているときだけ `VILLAGE_LOCKED`。
   * 画面はこれで文言（ja / en）を選び、他は `error` の原文を出す。
   */
  errorCode: string | null;
}

/**
 * 初期化が終わったかを問い合わせる。
 *
 * バックエンドの初期化（MCP 接続を含む）はバックグラウンドで走っており、
 * 完了までは他のコマンドを呼んではいけない（状態が未登録で失敗する）。
 * これだけは初期化前でも常に答えが返る。
 */
export const bootStatus = () => call<BootStatus>("boot_status");

// ---- 参照系 -----------------------------------------------------------------

/** 登録済みエージェントを表示順で取得する。 */
export const listAgents = () => call<AgentSnapshot[]>("list_agents");

/** トポロジーの全辺を取得する。 */
export const listTopology = () => call<TopologyEdge[]>("list_topology");

/** サーヴァントの絆の保存済みノード座標を取得する。 */
export const listTopologyPositions = () =>
  call<Record<AgentId, TopologyPosition>>("list_topology_positions");

/** メッセージログを取得する。`limit` 指定時は末尾からその件数。 */
export const listMessages = (limit?: number) =>
  call<AgentMessage[]>("list_messages", { limit });

/** plan 波の記録を取得する（Spec 08 — 波ペイン。古い順・実行中の波も含む）。 */
export const listPlanWaves = () => call<PlanWaveRecord[]>("list_plan_waves");

/** 作業状況の盤の写し（Spec 88。古い順・走っている依頼も含む）。 */
export const listActivity = () => call<ActivityRequest[]>("list_activity");

/**
 * ツール呼び出し 1 件の中身を引く（Spec 57 — 会話ペインの行を開いたとき）。
 *
 * **`null` は「押し出された / 会話を切り替えた」でエラーではない。**
 */
export const getToolCall = (callId: number) =>
  call<ToolCallDetail | null>("get_tool_call", { callId });

/**
 * 承認待ちの計画を、人が編集した最終形で配送する（Spec 43 — 編集窓の実行側）。
 * `tasks` が配送の真実 — 提案との差分は取らない。
 */
export const dispatchPlanWave = (
  planId: number,
  tasks: PlanTaskInput[],
  /** 計画の確認パネルで選んだ検証役（Spec 53）。`null` / 省略 = なし。 */
  verifier?: AgentId | null,
) => call<void>("dispatch_plan_wave", { planId, tasks, verifier: verifier ?? null });

/** 承認待ちの計画を破棄する（Spec 43）。配送は一度も起きない。 */
export const discardPlanWave = (planId: number) =>
  call<void>("discard_plan_wave", { planId });

/** エージェント別トークン消費量を取得する（Rust 側で Rayon 集計）。 */
export const tokenUsage = () => call<Record<AgentId, number>>("token_usage");

/** モデルテンプレート一覧を取得する。 */
export const listModelTemplates = () => call<ModelTemplate[]>("list_model_templates");

/** ワークスペースの実パスを取得する。 */
export const workspacePath = () => call<string>("workspace_path");

// ---- 外の LLM から依頼を受ける扉（Spec 25） ----------------------------------

/**
 * 扉の状態を取得する。
 *
 * **合鍵をそのまま返す。** API キー（`modelCredentialExists` が存在しか返さない）
 * とは扱いが逆で、こちらは画面に出してクライアントの設定へ貼るための値。
 */
export const mcpHostStatus = () => call<McpHostStatus>("mcp_host_status");

/** 扉の ON / OFF とポートを保存し、その場で反映する。ON にすると合鍵ができる。 */
export const setMcpHost = (enabled: boolean, port: number) =>
  call<McpHostStatus>("set_mcp_host", { enabled, port });

/** 合鍵を作り直す（開いていれば新しい鍵で開き直す）。 */
export const regenerateMcpHostToken = () =>
  call<McpHostStatus>("regenerate_mcp_host_token");

/**
 * 起動と終了の端末側の 2 つの設定（Spec 69 D1）。**組み立て前でも読める**（覆いの間も呼べる）。
 */
export const getStartupSettings = () => call<StartupSettings>("get_startup_settings");

/** 2 つの設定を保存し、トレイを出し入れする（押した時点で反映）。書けなければ例外で、値は変わらない。 */
export const setStartupSettings = (settings: StartupSettings) =>
  call<StartupSettings>("set_startup_settings", {
    minimizeToTray: settings.minimizeToTray,
    batchStartOnLaunch: settings.batchStartOnLaunch,
  });

/**
 * 発話に書かれたパスを解決する（2026-11-08）。相対パスは `workDir`（発言した個体・付箋を書いた
 * 個体の作業フォルダ）から。実在しなければ `null`。
 */
export const resolveMessagePath = (workDir: string | null, raw: string) =>
  call<ResolvedPath | null>("resolve_message_path", { workDir, raw });

/** 外部エディタの設定（端末の棚）。 */
export const getEditorSettings = () => call<EditorSettings>("get_editor_settings");

/** 外部エディタの設定を保存する。空白だけの引数はコアが落とす。 */
export const setEditorSettings = (settings: EditorSettings) =>
  call<EditorSettings>("set_editor_settings", { command: settings.command, args: settings.args });

/** 解決済みのパスを外部エディタで開く。起動するコマンドはコアが棚から読む。失敗は理由の文で例外。 */
export const openInEditor = (path: string, line: number | null) =>
  call<void>("open_in_editor", { path, line });

/**
 * OS の通知を出す（2026-12-17）。押されたら窓を前面へ戻すのは Rust 側（`os_notice.rs`）—
 * プラグインの `sendNotification` は押されたことを受け取れない。本文が無ければ見出しだけ。
 */
export const showOsNotice = (title: string, body: string | null) =>
  call<void>("show_os_notice", { title, body });

/** サインイン時の自動起動の状態。**OS の登録そのものを読む**（Spec 69 D4）。 */
export const getAutostart = () => call<AutostartView>("get_autostart");

/** サインイン時の自動起動を入れる / 切る。書いた後の状態が返る。 */
export const setAutostart = (enabled: boolean) => call<AutostartView>("set_autostart", { enabled });

/** 外部クライアントの呼び名。未設定なら `null`（名乗りをそのまま使う）。 */
export const getExternalName = () => call<string | null>("get_external_name");

/** 外部クライアントの呼び名を設定する。`null` で未設定へ戻す。 */
export const setExternalName = (name: string | null) =>
  call<void>("set_external_name", { name });

/** 外部クライアントのアイコン（WebP バイト列）。未設定なら `null`。 */
export const getExternalIcon = () => call<number[] | null>("get_external_icon");

/** 外部クライアントのアイコンを設定する。 */
export const setExternalIcon = (data: number[]) =>
  call<void>("set_external_icon", { data });

/** 外部クライアントのアイコンを削除する。 */
export const clearExternalIcon = () => call<void>("clear_external_icon");

/** 外部からの依頼を受ける窓口。未設定なら `null`。 */
export const getReception = () => call<AgentId | null>("get_reception");

/** 窓口を差し替える。`null` で未設定へ戻す。 */
export const setReception = (agentId: AgentId | null) =>
  call<void>("set_reception", { agentId });

/**
 * API キーを OS の資格情報ストアへ登録する。
 *
 * 秘密がフロントを通る経路はどれも片道（ほかに Jev のトークンと MCP の秘密の値）。
 * 読み出す API は存在しない。
 */
export const setModelCredential = (templateId: ModelTemplateId, secret: string) =>
  call<void>("set_model_credential", { templateId, secret });

/** API キーを資格情報ストアから削除する。 */
export const clearModelCredential = (templateId: ModelTemplateId) =>
  call<void>("clear_model_credential", { templateId });

/** 村の MCP の `${secret:NAME}` の一覧（Spec 65 P4）。値は返らない。 */
export const listMcpSecrets = () => call<McpSecretView[]>("list_mcp_secrets");

/** MCP の秘密の値を資格情報ストアへ保存する。片道で、読み出す API は無い。 */
export const setMcpSecret = (name: string, secret: string) =>
  call<void>("set_mcp_secret", { name, secret });

/** MCP の秘密の値を資格情報ストアから消す。 */
export const clearMcpSecret = (name: string) => call<void>("clear_mcp_secret", { name });

/** API キーが登録済みかだけを問い合わせる。値は返らない。 */
export const modelCredentialExists = (templateId: ModelTemplateId) =>
  call<boolean>("model_credential_exists", { templateId });

// ---- 定義の編集 -------------------------------------------------------------

/** エージェントを登録する。 */
export const createAgent = (spec: AgentSpec) =>
  call<AgentSnapshot>("create_agent", { spec });

/** エージェント定義を差し替える。 */
export const updateAgent = (spec: AgentSpec) =>
  call<AgentSnapshot>("update_agent", { spec });

/** エージェントを削除する。稼働中なら停止してから消される。 */
export const deleteAgent = (agentId: AgentId) =>
  call<void>("delete_agent", { agentId });

/** 接続先を差し替える。 */
export const setConnections = (agentId: AgentId, targets: AgentId[]) =>
  call<void>("set_connections", { agentId, targets });

/** 左ペインの並び順を確定する。 */
export const reorderAgents = (order: AgentId[]) =>
  call<void>("reorder_agents", { order });

/** サーヴァントの絆で移動したノードの座標を保存する。 */
export const setTopologyPosition = (agentId: AgentId, position: TopologyPosition) =>
  call<void>("set_topology_position", { agentId, position });

/** 複数ノードの座標をまとめて保存する（「重なりをほどく」）。書き込みも通知も 1 回。 */
export const setTopologyPositions = (positions: Record<AgentId, TopologyPosition>) =>
  call<void>("set_topology_positions", { positions });

/** モデルテンプレートを登録または更新する。 */
export const upsertModelTemplate = (template: ModelTemplate) =>
  call<void>("upsert_model_template", { template });

/** モデルテンプレートを削除する。参照中のエージェントが居れば拒否される。 */
export const deleteModelTemplate = (templateId: ModelTemplateId) =>
  call<void>("delete_model_template", { templateId });

// ---- 役職（Spec 14） --------------------------------------------------------

/** 登録済みの役職一覧。 */
export const listRoles = () => call<Role[]>("list_roles");

/**
 * 役職を登録または更新する。
 *
 * **既存のサーヴァントには何も起きない** — 既定値は新規作成のときにコピー
 * されるので（role_contract 凍結 4）、ここで中身を直しても既に居る個体の設定は
 * 変わらない。変わるのは名前を参照しているバッジと顔ぶれだけ。
 */
export const upsertRole = (role: Role) => call<void>("upsert_role", { role });

/**
 * 役職を削除する。**参照中でも拒まない**（モデルテンプレートとの決定的な差）。
 *
 * 役職はコピー済みなので、消してもサーヴァントの動作は変わらない —
 * バッジと顔ぶれの役職表示が消えるだけ。
 */
export const deleteRole = (roleId: RoleId) => call<void>("delete_role", { roleId });

// ---- グループ（Spec 51） ----------------------------------------------------

/** グループの一覧（村の配列順 = 見出しの並び）。 */
export const listGroups = () => call<AgentGroup[]>("list_groups");

/** グループを新設する。**id はコアが発行する**（UUID v4）。 */
export const createGroup = (name: string) => call<AgentGroup>("create_group", { name });

/** 改名 / 全体 ▶ のスイッチ。既存のサーヴァントには何も起きない。 */
export const upsertGroup = (group: AgentGroup) => call<void>("upsert_group", { group });

/** グループの並び（見出しの並び）を振り直す。送らなかったグループは元の順で後ろへ残る。 */
export const reorderGroups = (order: GroupId[]) => call<void>("reorder_groups", { order });

/**
 * グループを削除する。**個体の `groupId` には触らない**（group_contract 凍結 3）—
 * 引けない id は無所属として描かれ、次に所属を書く操作で `null` へ正規化される。
 */
export const deleteGroup = (groupId: GroupId) => call<void>("delete_group", { groupId });

/**
 * drop の確定（group_contract 凍結 8）。**並びと所属を 1 回で永続化する** —
 * `reorderAgents` + `updateAgent` の 2 本に割ると、片方だけ通った状態が村に残る。
 * `regroup` は動かしたカードの新しい所属（`groupId: null` = 無所属の箱へ落ちた）。
 */
export const commitAgentDrop = (
  order: AgentId[],
  regroup: { id: AgentId; groupId: GroupId | null } | null,
) => call<void>("commit_agent_drop", { order, regroup });

// ---- 判断役（Spec 62） ------------------------------------------------------

/** 判断役の一覧と、有効かどうか（コアが読むたびに求める）。 */
export const listJudges = () => call<JudgeView[]>("list_judges");

// ---- スキル（Spec 83） ----------------------------------------------------------

/** 村のスキル（`{workspace}/skills/`）。検査に落ちたものも理由つきで返る。 */
export const listSkills = () => call<SkillEntry[]>("list_skills");
/**
 * スキルのフォルダの中のファイル（Spec 85）。**渡すのはスキルの名前と `/` 区切りの相対パスだけ** —
 * 絶対パスを受ける口は無い。ルートの `SKILL.md` もこの口で読み書きする。
 */
export const listSkillFiles = (name: string) => call<SkillFileList>("list_skill_files", { name });
/** 読む。開けない理由（無い・大きすぎる・文字でない）は型で返る。 */
export const readSkillFile = (name: string, path: string) =>
  call<SkillFileContent>("read_skill_file", { name, path });
/** 書く。読んだときと食い違っていれば書かずに `conflict` を返す。検査に落ちる本文も保存できる。 */
export const writeSkillFile = (name: string, path: string, text: string, expected: SkillFileExpected) =>
  call<SkillFileWriteOutcome>("write_skill_file", { name, path, text, expected });
/** 空のファイルを作る（途中のフォルダも作る）。 */
export const createSkillFile = (name: string, path: string) =>
  call<void>("create_skill_file", { name, path });
/** 名前を変える・別のフォルダへ移す（ルートの `SKILL.md` は不可）。 */
export const renameSkillFile = (name: string, from: string, to: string) =>
  call<void>("rename_skill_file", { name, from, to });
/** ごみ箱へ送る（ルートの `SKILL.md` は不可。スキルごと消すのは `deleteSkill`）。 */
export const deleteSkillFile = (name: string, path: string) =>
  call<void>("delete_skill_file", { name, path });
/** 新しいスキルを雛形で作る。名前が規則に合わない・既にあると拒否される。 */
export const createSkill = (name: string, description: string) =>
  call<void>("create_skill", { name, description });
/** スキルを OS のごみ箱へ送る。 */
export const deleteSkill = (name: string) => call<void>("delete_skill", { name });
/**
 * フォルダを選んでスキルとして取り込む。**フォルダの選択は Rust 側で開く**（画面はパスを渡さない）。
 * 取り込んだスキルの名前。取り消したら `null`。
 */
export const importSkill = () => call<string | null>("import_skill");

/**
 * 判断役を作る。**id は画面が導く**（`deriveId` をサーヴァントと判断役の両方の一覧で。
 * 衝突はコアも `DUPLICATE_AGENT` で拒む）。`judge.toml` が無ければコアが雛形を書く。
 */
export const createJudge = (spec: JudgeSpec) => call<void>("create_judge", { spec });

/** 表示名と並びを差し替える。 */
export const updateJudge = (spec: JudgeSpec) => call<void>("update_judge", { spec });

/** 判断役を消す（サーヴァント → 判断役の線・座標・`judges/<id>/` も）。 */
export const deleteJudge = (judgeId: AgentId) => call<void>("delete_judge", { judgeId });

/** `judge.toml` の本文。**id で受けてパスは受けない**。 */
export const readJudgeFile = (judgeId: AgentId) => call<string>("read_judge_file", { judgeId });

/** `judge.toml` を保存する。検査に落ちたら `INVALID_JUDGE_FILE` で拒まれ、書かれない。 */
export const saveJudgeFile = (judgeId: AgentId, text: string) =>
  call<void>("save_judge_file", { judgeId, text });

/**
 * 「試す」— 編集中の本文とサンプルの文で判定だけを行う。**配送しない。押したときだけ
 * Jev へ送る**（開いただけでは 1 バイトも出ない）。
 */
export const tryJudge = (text: string, message: string) =>
  call<JudgeTrial>("try_judge", { text, message });

/**
 * AI 下書き補助の 1 往復（Spec 63）。**押したときだけ**選んだテンプレートの接続先へ送る。
 * 返った `appended` は**中身を解釈せず**次の `history` の末尾へ足す（コアが作ったメッセージを
 * 逐語で往復する — 思考署名を落とすと 2 回目が 400 で落ちる）。保存はしない。
 */
export const assistDraft = (req: AssistRequest) => call<AssistReply>("assist_draft", { req });
/** 走っているスキルの下書きを中止する。いまの応答が返ったところで止まり、書けた分は返りに残る。 */
export const cancelAssistDraft = (skill: string) => call<boolean>("cancel_assist_draft", { skill });

// ---- 設定ファイル -----------------------------------------------------------

/** 設定ファイルを読む。未作成なら空文字が返る。 */
export const readAgentConfig = (agentId: AgentId, kind: ConfigFileKind) =>
  call<string>("read_agent_config", { agentId, kind });

/** 個体のフォルダに残っている旧 2 枚（`Construct.md` / `SKILL.md`）の名前（Spec 83 追補。移行の案内）。 */
export const listLegacySoulFiles = (agentId: AgentId) =>
  call<string[]>("list_legacy_soul_files", { agentId });

/** 設定ファイルを書く。 */
export const writeAgentConfig = (
  agentId: AgentId,
  kind: ConfigFileKind,
  content: string,
) => call<void>("write_agent_config", { agentId, kind, content });

// ---- 村の条例 ----------------------------------------------------------------

/** 村の条例（全エージェント共通の規則）を読む。未設定なら空文字。 */
export const readOrdinance = () => call<string>("read_ordinance");

/** 村の条例を書く。次の発話からすべてのエージェントに反映される。 */
export const writeOrdinance = (content: string) =>
  call<void>("write_ordinance", { content });

// ---- 村の黒板 ----------------------------------------------------------------

/**
 * 村の黒板（work_dir の `blackboard/`）の付箋を読む。
 *
 * **内容を書く IPC は存在しない。** 書くのはエージェント（file ツール）と人で、
 * 条例の「1 人 1 ファイル」運用を GUI が迂回しない。**削除だけは在る**（下記）—
 * 誰かの名前で内容を書く操作ではないので、その凍結を破らない。
 */
export const listBlackboard = () => call<BlackboardNote[]>("list_blackboard");

/**
 * 付箋を 1 枚**ごみ箱へ移す**。
 *
 * `dir` は一覧が返した `BlackboardNote.dir` をそのまま渡す（コア側が
 * 「いま使われている work_dir か」を検査する）。**完全削除はしない**ので、
 * 個別削除には確認を付けていない。
 */
export const deleteBlackboardNote = (dir: string, name: string, noteState?: string) =>
  call<void>("delete_blackboard_note", { dir, name, noteState: noteState ?? null });

/** 付箋を全部ごみ箱へ移す。戻り値は移した枚数。 */
export const clearBlackboard = () => call<number>("clear_blackboard");

// ---- 村の設定（Spec 13） -------------------------------------------------------

/** トークン予算の天井（実効トークン建て）。`null` = 天井なし。 */
export const getTokenBudget = () => call<number | null>("get_token_budget");

/**
 * トークン予算の天井を差し替える。**次の依頼から効く**（再起動不要 —
 * settings_contract の即時反映）。`0` は `INVALID_TOKEN_BUDGET` で拒否されるが、
 * 入力段でも弾くこと（「保存したのに黙って別の値になる」を画面に作らない）。
 */
export const setTokenBudget = (ceiling: number | null) =>
  call<void>("set_token_budget", { ceiling });

/** 委譲の待ち時間（秒）。`null` = 既定（600 秒）。 */
export const getAskTimeout = () => call<number | null>("get_ask_timeout");

/**
 * 委譲の待ち時間を差し替える。**次の委譲から効く**（再起動不要）。
 * 30..=3600 の外は `INVALID_ASK_TIMEOUT` で拒否されるが、入力段でも弾くこと
 * （「保存したのに黙って別の値になる」を画面に作らない）。
 */
export const setAskTimeout = (secs: number | null) => call<void>("set_ask_timeout", { secs });

/**
 * 計画の確認を飛ばすスイッチ（Spec 53 — ステータスバー）。**コアのメモリだけ**の状態で、
 * 起動時は必ず `false`（コアは保存しない）。再起動をまたいで戻すのは画面側
 * （`lib/switchMemory.ts`。2026-09-27 利用者裁定）。
 */
export const getPlanReviewBypass = () => call<boolean>("get_plan_review_bypass");

/** スイッチを切り替える。変化は `planReviewBypassChanged` イベントでも届く。 */
export const setPlanReviewBypass = (on: boolean) => call<void>("set_plan_review_bypass", { on });

/**
 * コマンドの承認モード（Spec 61 — ステータスバー）。**コアのメモリだけ**の状態で、
 * 起動時は必ず `required`。再起動をまたいで戻すのは画面側（`lib/switchMemory.ts`）。
 */
export const getRunApproval = () => call<RunApproval>("get_run_approval");

/** モードを切り替える。変化は `runApprovalChanged` イベントでも届く。 */
export const setRunApproval = (mode: RunApproval) => call<void>("set_run_approval", { mode });

/** 次の候補を作るテンプレート（Spec 90）。`null` = 使わない（消えた・ツールを切ったテンプレートも `null`）。 */
export const getNextStepsTemplate = () => call<ModelTemplateId | null>("get_next_steps_template");

/** 次の候補を作るテンプレートを差し替える。`null` で「使わない」へ。次の答えから効く。 */
export const setNextStepsTemplate = (templateId: ModelTemplateId | null) =>
  call<void>("set_next_steps_template", { templateId });

/** 次の候補の直近の結末。起動してから 1 度も呼んでいなければ `null`。 */
export const getNextStepsStatus = () => call<NextStepsStatus | null>("get_next_steps_status");

/** 束ねの既定の検証役（Spec 53）。`null` = なし（削除済みの個体も `null`）。 */
export const getDefaultVerifier = () => call<AgentId | null>("get_default_verifier");

/** 既定の検証役を差し替える。`null` で「なし」へ戻す。次の plan から効く。 */
export const setDefaultVerifier = (agentId: AgentId | null) =>
  call<void>("set_default_verifier", { agentId });

/** UI の表示言語。bootstrap が初回に OS から確定済みなので、必ず値が返る。 */
export const getLanguage = () => call<DisplayLanguage>("get_language");

/**
 * UI の表示言語を差し替える。保存されるのは `world.json` の 1 フィールドだけで、
 * システムプロンプトは変わらない（settings_contract の多言語化 3 層）。
 */
export const setLanguage = (language: DisplayLanguage) =>
  call<void>("set_language", { language });

// ---- コマンドの承認（Spec 20） ------------------------------------------------

/** 全サーヴァントの判断待ち要求。読めなかった個体は `broken: true` で返る。 */
export const listCommandRequests = () =>
  call<CommandPolicyView[]>("list_command_requests");

/**
 * 判断待ちの 1 件を承認して `allow` へ入れる。
 *
 * **粒度は `open` だけで指定する。** パターン文字列を送る口は無い —
 * あると「粒度は機械が決めない」が「粒度を GUI が何でも決められる」へ反転する。
 */
export const approveCommand = (
  agentId: AgentId,
  command: string,
  args: string[],
  open: boolean,
) => call<ApprovalOutcome>("approve_command", { agentId, command, args, open });

/** 判断待ちの 1 件を却下して `deny` へ入れる。 */
export const rejectCommand = (
  agentId: AgentId,
  command: string,
  args: string[],
  open: boolean,
) => call<ApprovalOutcome>("reject_command", { agentId, command, args, open });

/**
 * 承認の直後に「続けてください」を 1 通配送する（Spec 56）。
 *
 * **承認そのものは `approveCommand` が済ませている。** こちらは配送だけで、
 * `run.json` には触らない — 承認と配送は別の操作（配送に失敗しても
 * 承認は取り消さない）。
 */
export const resumeAfterApproval = (agentId: AgentId) =>
  call<void>("resume_after_approval", { agentId });
// ---- 利用者（Spec 19） --------------------------------------------------------

/**
 * 利用者の呼び名。`null` = 未設定。
 *
 * **未設定を既定値へ倒さずそのまま返す** — 画面が「まだ設定していない」ことを
 * 示せるようにするため。封筒の既定（「ユーザー」）はコアが持つ。
 */
export const getUserName = () => call<string | null>("get_user_name");

/**
 * 利用者の呼び名を差し替える。`null` で既定へ戻す。
 *
 * 書式（空 / `】` / 制御文字 / 32 字超）はコアが拒否する（`INVALID_USER_NAME`）。
 * **フロントで先回りして検査しない** — 同じ規律が 2 箇所に生える。
 */
export const setUserName = (name: string | null) =>
  call<void>("set_user_name", { name });

/** 利用者のアイコン（WebP バイト列）。未設定なら `null`。 */
export const getUserIcon = () => call<number[] | null>("get_user_icon");

/** 利用者のアイコンを設定する。`data` は UI 側で WebP へ変換済みであること。 */
export const setUserIcon = (data: number[]) =>
  call<void>("set_user_icon", { data });

/** 利用者のアイコンを削除する。 */
export const clearUserIcon = () => call<void>("clear_user_icon");

// ---- MCP ---------------------------------------------------------------------

/** `mcp.json` の宣言を読む。未作成なら空の集合。 */
export const readMcpConfig = () => call<McpConfig>("read_mcp_config");

/** `mcp.json` を書き、その場で接続し直す。 */
export const writeMcpConfig = (config: McpConfig) =>
  call<void>("write_mcp_config", { config });

/** 設定を変えずに接続し直す。 */
export const reloadMcp = () => call<void>("reload_mcp");

/** 各 MCP サーバーの接続状態。 */
export const listMcpServers = () => call<McpServerStatus[]>("list_mcp_servers");

/**
 * リモート MCP を OAuth で認可する（Spec 67）。ブラウザを開き、戻りを待つ（最長 10 分）。
 * **ブラウザを開くのはこの呼び出しだけ**（起動・再接続では開かない）。
 */
export const mcpOAuthAuthorize = (server: string, url: string) =>
  call<McpOAuthOutcome>("mcp_oauth_authorize", { server, url });

/** 進行中の認可をキャンセルする（受け口を閉じる）。 */
export const mcpOAuthCancel = (url: string) => call<void>("mcp_oauth_cancel", { url });

/** 認可を取り消す（手元の記録を消し、接続先へ失効を頼み、繋ぎ直す）。 */
export const mcpOAuthRevoke = (server: string, url: string) =>
  call<McpOAuthRevokeOutcome>("mcp_oauth_revoke", { server, url });

/** エージェント別 MCP の状態。停止中は running: false でサーバー一覧は空。 */
export const agentMcpStatus = (agentId: AgentId) =>
  call<AgentMcpStatus>("agent_mcp_status", { agentId });

/**
 * 新しい会話を開く（新規チャット）。稼働状態・統計・Memory.md は残る。
 *
 * **Spec 12 で意味が変わった**: 今の会話は捨てられず、閉じて新しい会話が開く。
 */
export const resetConversation = () => call<void>("reset_conversation");

// ---- 会話（セッション。Spec 12） ---------------------------------------------

/** 保存されている会話の一覧（`updatedAt` の新しい順）。 */
export const listSessions = () => call<SessionSummary[]>("list_sessions");

/** いま開いている会話の ID。保存先が開けていない村では空文字。 */
export const currentSession = () => call<string>("current_session");

/**
 * 保存されている会話を開き直す。
 *
 * 処理中でも開ける（Spec 75 D11 — 処理の答えは依頼した会話へ書かれる）。
 */
export const resumeSession = (sessionId: string) =>
  call<void>("resume_session", { sessionId });

/** 分岐できる地点（その会話のユーザー発話）を古い順で返す。 */
export const listForkPoints = (sessionId: string) =>
  call<ForkPoint[]>("list_fork_points", { sessionId });

/** `atSeq` **まで含めて**複製し、複製した側を開く。元は不変のまま残る。 */
export const forkSession = (sessionId: string, atSeq: number) =>
  call<string>("fork_session", { sessionId, atSeq });

/**
 * 会話の名前を書き換え、書いた名前を返す（Spec 79 D3）。空なら自動の表題に戻す。
 *
 * 80 字を超える名前と改行を含む名前は `INVALID_SESSION_TITLE`。`updatedAt` は動かない
 * （整理のために改名しても一覧の位置は変わらない）。
 */
export const renameSession = (sessionId: string, title: string) =>
  call<string>("rename_session", { sessionId, title });

/**
 * 処理の残っている会話の ID（Spec 79 D5）。削除を `SESSION_BUSY` で断るのと同じ表から引く。
 *
 * その時点の写し。参照を手放す経路の多くはイベントを出さないので、会話一覧は開いている間
 * 取り直す（`lib/sessionBusy.ts`）。
 */
export const listBusySessions = () => call<string[]>("list_busy_sessions");

/** 会話の末尾の発話（System 以外を 8 件・古い順。Spec 79 D6）。会話を開かずに読む。 */
export const sessionPreview = (sessionId: string) =>
  call<AgentMessage[]>("session_preview", { sessionId });

/**
 * 会話を消す。開いている会話を消した場合は次の会話へ切り替わる。
 *
 * その会話にまだ処理が残っていると `SESSION_BUSY` で失敗する（Spec 75 D11。開いているかを問わない）。
 */
export const deleteSession = (sessionId: string) =>
  call<void>("delete_session", { sessionId });

/** 会話を JSONL で書き出し、**書き出し先のパス**を返す。 */
export const exportSession = (sessionId: string) =>
  call<string>("export_session", { sessionId });

/**
 * いまの会話を要約して続ける。要約できたサーヴァント数を返す。
 *
 * **人が押したときだけ走る**（LLM 呼び出し = トークンなので自動化しない）。
 */
export const summarizeSession = () => call<number>("summarize_session");

/**
 * 統計（Spec 39）。`scope` は `{ kind: "session", sessionId }` か `{ kind: "all" }`。
 *
 * 数字はコアの集計（`aggregate` の 1 実装）から出る唯一の経路。`turnRecorded` は
 * id だけを運ぶので、受けたらこれを叩き直す（統計画面を開いている間だけ）。
 */
export const sessionStats = (scope: StatsScope) =>
  call<StatsReport>("session_stats", { scope });

/** 会話の中の図の根（Spec 80）。会話ペインが根の発話にアイコンを出すかを決める材料。 */
export const causalRoots = (sessionId: string) =>
  call<CausalRoot[]>("causal_roots", { sessionId });

/** 1 依頼の因果の図（Spec 80）。組むのはコア、画面は返った行を描くだけ。 */
export const causalTimeline = (sessionId: string, rootId: string) =>
  call<TimelineView>("causal_timeline", { sessionId, rootId });

// ---- 単価表（Spec 41） --------------------------------------------------------

/** 取得元の設定を読む。**取りに行かない。** */
export const pricingSourceStatus = () => call<PricingSourceView>("pricing_source_status");

/** 取得元の URL を保存する。**保存しただけでは取りに行かない**（凍結）。 */
export const savePricingSource = (url: string) =>
  call<PricingSourceView>("save_pricing_source", { url });

/**
 * 単価表を取りに行く。**利用者がボタンを押したときだけ呼ぶ唯一の入口。**
 *
 * **起動経路・画面遷移・タイマーから呼んではならない**
 * （`data_contract` の `pricing_fetch_freeze`）。
 */
export const fetchModelPrices = () => call<FetchedPrices>("fetch_model_prices");

// ---- ツール結果の即時圧縮（Spec 59） -----------------------------------------
//
// **投影を持たない**（読むのはシステム設定のページだけ）ので生の `ipc` で呼ぶ。
// 5 本とも同じ `JevSettingsView` を返すので、画面は戻り値をそのまま置き換える。

/** 圧縮の設定を読む。**トークンの値は返らない**（登録済みかだけ）。 */
export const getJevSettings = () => call<JevSettingsView>("get_jev_settings");

/** 圧縮の設定を保存し、採点器を差し込み直す。**押した時点で反映。** */
export const setJevSettings = (enabled: boolean, accountId: string, threshold: number) =>
  call<JevSettingsView>("set_jev_settings", { enabled, accountId, threshold });

/** API トークンを登録する。**読み出す口は無い。** */
export const setJevToken = (secret: string) =>
  call<JevSettingsView>("set_jev_token", { secret });

/** API トークンを削除する。 */
export const clearJevToken = () => call<JevSettingsView>("clear_jev_token");

/**
 * 接続を確かめる。**2 段落を 1 回投げる唯一の入口。**
 *
 * **起動経路・画面遷移・タイマーから呼んではならない**（押していないのに
 * 外へ出る経路を作らない。Spec 59 D10）。
 */
export const testJev = () => call<JevProbeView>("test_jev");

// ---- 画像生成（Spec 76 P2） ----------------------------------------------------
//
// **投影を持たない**（読むのはシステム設定のページとサーヴァント設定の注記だけ）ので生の `ipc` で呼ぶ。
// 接続確認以外の 4 本は同じ `ImageGenSettingsView` を返すので、画面は戻り値をそのまま置き換える。

/** 画像生成の設定を読む。**鍵の値は返らない**（登録済みかだけ）。外へは出ない。 */
export const getImageGenSettings = () => call<ImageGenSettingsView>("get_image_gen_settings");

/** 画像生成の設定を保存し、差し込み口を埋め直す。**押した時点で反映。** */
export const setImageGenSettings = (config: ImageGenSettingsConfig) =>
  call<ImageGenSettingsView>("set_image_gen_settings", { config });

/** 接続先の鍵を登録する。**読み出す口は無い。** */
export const setImageGenKey = (provider: ImageProvider, secret: string) =>
  call<ImageGenSettingsView>("set_image_gen_key", { provider, secret });

/** 接続先の鍵を削除する。 */
export const clearImageGenKey = (provider: ImageProvider) =>
  call<ImageGenSettingsView>("clear_image_gen_key", { provider });

/**
 * 接続を確かめる。**画像を作らない GET を 1 本投げる唯一の入口。**
 *
 * **起動経路・画面遷移・タイマーから呼んではならない**（押していないのに
 * 外へ出る経路を作らない。Spec 76 D8）。失敗は `outcome` で返る。
 */
export const testImageGen = () => call<ImageGenProbeView>("test_image_gen");

// ---- ローカルのモデル（Spec 86 P2） --------------------------------------------
//
// 進みと結末はイベント `local-llm://download` で届く（`useLocalModels.ts`）。

/** 推論サーバー・入れたモデル・取得の今の姿。手元だけを見る（外へ出ない）。 */
export const getLocalLlm = () => call<LocalLlmView>("get_local_llm");

/**
 * 取得を始める（`null` なら推論サーバーだけ）。終わりは待たない。
 *
 * **起動経路・画面遷移・タイマーから呼んではならない**（押していないのに外へ出る経路を作らない）。
 */
export const startLocalDownload = (model: LocalModelRef | null) =>
  call<LocalDownloadStart>("start_local_download", { model });

/** 取得を取り消す。 */
export const cancelLocalDownload = () => call<void>("cancel_local_download");

/** 終わった取得の結末を片付ける。 */
export const dismissLocalDownload = () => call<void>("dismiss_local_download");

/** ローカルのモデルに GPU を使うか（端末の設定）。動いているサーバーは次の呼び出しで起こし直す。 */
export const setLocalUseGpu = (useGpu: boolean) => call<void>("set_local_use_gpu", { useGpu });

/** モデルをごみ箱へ送る。使っているサーヴァントが動いていれば `in_use`。 */
export const trashLocalModel = (model: LocalModelRef) =>
  call<LocalModelTrash>("trash_local_model", { model });

/**
 * モデルテンプレートの接続テスト（Spec 68）。**保存済みの**テンプレートで LLM を 1 回だけ呼ぶ。
 * **押したときだけ呼ぶ**（ダイアログを開いた・選んだ・保存したときには呼ばない — D9）。
 */
export const testModelTemplate = (templateId: ModelTemplateId) =>
  call<TemplateProbe>("test_model_template", { templateId });

// ---- アイコン ----------------------------------------------------------------

/** エージェントのアイコン（WebP バイト列）を取得する。未設定なら `null`。 */
export const getAgentIcon = (agentId: AgentId) =>
  call<number[] | null>("get_agent_icon", { agentId });

/** エージェントのアイコンを保存する。`data` は WebP へ変換済みであること。 */
export const setAgentIcon = (agentId: AgentId, data: number[]) =>
  call<void>("set_agent_icon", { agentId, data });

/** エージェントのアイコンを削除する。 */
export const clearAgentIcon = (agentId: AgentId) =>
  call<void>("clear_agent_icon", { agentId });

// ---- ライフサイクルと配送 ---------------------------------------------------

/** トグル操作で稼働状態を切り替える。既に望む状態なら何も起きない。 */
export const setAgentRunning = (agentId: AgentId, running: boolean) =>
  call<AgentSnapshot>("set_agent_running", { agentId, running });

/**
 * 飛行中のターンを協調的に打ち切る（Spec 10）。
 *
 * 切るのはターンであってエージェントではない — 稼働は降ろさず、会話も
 * 履歴も残る。飛行中のターンが無ければ何も起きない（成功）。検知は周回境界
 * なので、押した瞬間には止まらない — 表示は `interruptPending` が担う。
 */
export const interruptTurn = (agentId: AgentId) =>
  call<void>("interrupt_turn", { agentId });

/** 村の飛行中ターンを全部打ち切る（Spec 10）。冪等 — 飛行中 0 でも成功。 */
export const interruptAll = () => call<void>("interrupt_all");

/**
 * ユーザー発話をエージェントへ投入する。
 *
 * `coRecipients` は同報の全宛先（受信者自身を含む）。同報時だけ渡すと、
 * 受信者のプロンプトに「全員が既に受け取っている」注記が入り、
 * 各エージェントが律儀に転送し合う反響を防ぐ。単独宛では省略する。
 */
export const sendUserMessage = (
  agentId: AgentId,
  content: string,
  coRecipients?: AgentId[],
  attachments?: AttachmentPayload[],
  /**
   * 会話の参照（Spec 58）— 利用者が `@@` で選んだ発話の ID。**本文は送らない**。
   * 写しを作るのはコアで、無い ID・サーヴァント発でない ID・4 件以上は
   * `INVALID_QUOTE` で発話ごと拒否される。
   */
  quoteIds?: string[],
  /**
   * 渡し直す過去の添付の ID（Spec 73 D5）。**本体は送らない** — コアが会話ログから元の
   * 参照を引き、ファイルの保持期間を延ばす。無い ID・消えたファイルは発話ごと拒否される。
   */
  attachmentRefs?: string[],
  /**
   * 入力欄の `/名前` で呼んだスキル（Spec 83）。**名前だけを送る** — 本文はコアが読み、
   * 宛先が選んでいない・検査に落ちた名前は `INVALID_SKILL` で発話ごと拒否される。
   * `content` は `/名前` を外した残り（スキルの本文の `$ARGUMENTS` へ入る）。
   */
  skill?: string,
  /**
   * 「止めて送る」（Spec 91 D3）。真なら、宛先が処理中のとき今のターンを止め、この発話を次のターンとして送る
   * （今のターンへは差し込まない）。検査に落ちたら何も止めずに断る。処理中でなければふつうの送信と同じ。
   */
  stopFirst?: boolean,
) =>
  call<void>("send_user_message", {
    agentId,
    content,
    coRecipients,
    attachments,
    quoteIds,
    attachmentRefs,
    skill,
    stopFirst,
  });

/**
 * 添付画像の実体（WebP バイト列）を読む（Spec 23）。
 *
 * `null` は「保持期間を過ぎて削除された」（D9）— エラーではなく通常の答えで、
 * 表示側はプレースホルダの枠を出す。
 */
export const readAttachment = (id: string) =>
  call<number[] | null>("read_attachment", { id });

/**
 * 添付の写しを、人が保存ダイアログで選んだ場所へコピーする（2026-12-07）。
 * **保存先は渡さない** — ダイアログはコア側（Rust）で開く。`fileName` は既定の名前の材料だけ。
 */
export const saveAttachmentAs = (id: string, fileName: string) =>
  call<AttachmentSaveOutcome>("save_attachment_as", { id, fileName });

/**
 * 入力欄のパス補完に渡すファイル一覧（Spec 24）。
 *
 * **`@` を打った瞬間に 1 回だけ呼び、補完が開いている間は呼び直さない**（D6）。
 * 作業フォルダが未設定なら空の一覧が返るが、**その判定は呼ぶ前にできる** —
 * `AgentSnapshot.workDir` がフロントにあるので、未設定なら呼ばずに理由を出す。
 */
export const listWorkDirFiles = (agentId: AgentId) =>
  call<WorkDirListing>("list_work_dir_files", { agentId });

// ---- 予定（Spec 07） ----------------------------------------------------------

/** 登録済みの予定（登録順）。次回発火時刻はコア側で算出済み。 */
export const listSchedules = () => call<ScheduleView[]>("list_schedules");

/**
 * 予定を登録する。宛先は停止中でもよいが、未登録なら拒否される。
 *
 * **`options.probe` を伴う登録は、この呼び出しが承認も書く**（Spec 28 D10）—
 * 書いた人 = 承認した人なので、追加の確認は出さない。
 * **承認を書く経路はこの IPC だけ**で、`schedules.json` を直接書いても承認は
 * 付かない（配られた村の前判定が黙って走らないのはこれが根拠）。
 */
export const createSchedule = (
  to: AgentId,
  message: string,
  recurrence: Recurrence,
  options?: ScheduleOptions,
) => call<ScheduleView>("create_schedule", { to, message, recurrence, options });

/**
 * 既存の予定を書き換える（id は不変）。
 *
 * **編集も「書いた人 = 承認した人」**（`createSchedule` と同じ）— この呼び出しが
 * 前後の probe の承認も書き、差し替えで参照されなくなった旧コマンドの承認は
 * 保存後の掃除が落とす。飛行中の因果には触れず、次の発火から新設定が効く。
 */
export const updateSchedule = (
  id: string,
  to: AgentId,
  message: string,
  recurrence: Recurrence,
  options?: ScheduleOptions,
) => call<ScheduleView>("update_schedule", { id, to, message, recurrence, options });

/**
 * 既存の予定の前判定を、この端末で実行してよいと承認する（Spec 28 D10）。
 *
 * 配られた村・手で書いた `schedules.json` の前判定はここを通るまで走らない。
 * **押す前にコマンド行の原文を画面へ出すこと** — 中身を見ずに押せる形にすると、
 * 承認が「読まずにクリックする儀式」に落ちる。
 */
export const approveScheduleProbe = (id: string) =>
  call<void>("approve_schedule_probe", { id });

/** 予定を削除する。復元はできない。 */
export const deleteSchedule = (id: string) => call<void>("delete_schedule", { id });

/** 予定の一時停止・再開。停止中は発火も消化もされない。 */
export const setScheduleEnabled = (id: string, enabled: boolean) =>
  call<void>("set_schedule_enabled", { id, enabled });

// ---- 目標（Spec 92） ---------------------------------------------------------------

/** 目標の一覧（作った順）。 */
export const listGoals = () => call<GoalView[]>("list_goals");

/** 目標を作る。完了の検査を伴うなら、この呼び出しが承認も書く（書いた人 = 承認した人）。 */
export const createGoal = (draft: GoalDraft) => call<{ id: string }>("create_goal", { draft });

/** 目標を直す。担当を変えると、結び付いた予定の宛先も一緒に変わる（`movedSchedules` がその数）。 */
export const updateGoal = (id: string, draft: GoalDraft) =>
  call<{ goal: { id: string }; movedSchedules: number }>("update_goal", { id, draft });

/** 一時停止・再開・達成にする・止める。 */
export const setGoalStatus = (id: string, action: GoalAction) =>
  call<unknown>("set_goal_status", { id, action }).then(() => undefined);

/** 目標を消す。結び付いた予定は無効にして目標を外す。戻り値はその数。 */
export const deleteGoal = (id: string) => call<number>("delete_goal", { id });

/** 目標のメモ（全文）。 */
export const getGoalMemo = (id: string) => call<string>("get_goal_memo", { id });

/** メモを直す（全文の置き換え）。 */
export const setGoalMemo = (id: string, text: string) => call<void>("set_goal_memo", { id, text });

/** 提案を承認する（ここで初めて 1 回きりの予定になる）。 */
export const approveGoalProposal = (id: string, continueSession: boolean) =>
  call<void>("approve_goal_proposal", { id, continueSession });

/** 提案を却下する。 */
export const rejectGoalProposal = (id: string) => call<void>("reject_goal_proposal", { id });

/** 承認を待っている目標の案（Spec 93。古い順）。 */
export const listGoalSuggestions = () => call<GoalSuggestionView[]>("list_goal_suggestions");

/** 目標の案を承認して目標を作る。`edited` を渡すと、その中身だけで作る（直して承認）。 */
export const acceptGoalSuggestion = (id: string, edited: EditedGoalSuggestion | null) =>
  call<{ id: string }>("accept_goal_suggestion", { id, edited });

/** 目標の案を却下する。 */
export const dismissGoalSuggestion = (id: string) => call<void>("dismiss_goal_suggestion", { id });

/** 完了の検査の実行を、この端末で承認する。 */
export const approveGoalCheck = (id: string) => call<void>("approve_goal_check", { id });
