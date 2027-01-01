/**
 * Rust 側 `fuseforks-core` のドメイン型に 1 対 1 で対応する TypeScript 定義。
 *
 * **この 2 つは手で同期させる契約になっている。** Rust 側の `crates/fuseforks-core/src/model.rs`
 * および `event.rs` のフィールドを増減させたら、必ずここも直すこと。
 * serde は `rename_all = "camelCase"` を指定しているので、命名はキャメルケースで一致する。
 */

/** エージェント識別子。Rust 側は透過的な newtype なので、ワイヤ上はただの文字列。 */
export type AgentId = string;

/** サーヴァントの絆のノード座標。稼働状態と違い、再起動後にも復元する表示設定。 */
export interface TopologyPosition {
  x: number;
  y: number;
}

/** モデルテンプレート識別子。 */
export type ModelTemplateId = string;

/** エージェントのライフサイクル状態。 */
export type AgentStatus = "idle" | "starting" | "running" | "stopping" | "failed";

/** 設定ファイルの種別。実ファイル名の解決は Rust 側が行う。 */
/**
 * 個体の設定ファイルの種別（Spec 83 で `skill` / `construct` を撤去し、2 枚を `soul` 1 枚へ畳んだ）。
 * スキル（`{workspace}/skills/<name>/SKILL.md`）は個体のファイルではないので、ここには無い。
 */
export type ConfigFileKind = "soul" | "memory" | "mcp" | "run";

/**
 * LLM のワイヤプロトコル。未指定なら baseUrl から自動判定される。
 *
 * `gemini` / `xai_responses` / `open_ai_responses` は自動判定されない
 * （明示選択のみ）。どの base URL も OpenAI 互換としても動いており、
 * 自動判定を変えると既存の設定が黙って別のワイヤへ移ってしまうため。
 *
 * **`open_ai_compat` と `open_ai_responses` は既定 base URL が同じ文字列**
 * （`https://api.openai.com/v1`）。`DEFAULT_BASE_URL` は非単射になるが、
 * 引くのは常に provider を鍵にした前方参照なので壊れない
 * （Spec 34 D7。**URL から provider を逆引きする経路を足すとここが最初に壊れる**）。
 */
export type Provider =
  | "open_ai_compat"
  | "anthropic"
  | "gemini"
  | "xai_responses"
  | "open_ai_responses"
  | "meta_responses"
  | "perplexity_responses";

/** 推論の深さ。未指定ならリクエストに含めない。 */
export type Effort = "low" | "medium" | "high" | "xhigh" | "max";

/**
 * 認証情報の取得元。
 *
 * 秘密そのものを保持するバリアントは存在しない。実値は OS の資格情報ストアにあり、
 * フロントへは「登録済みかどうか」しか返らない。
 *
 * `unset`（未設定）と `not_required`（認証不要）は別の状態。まとめると、
 * キー未登録のテンプレートが認証ヘッダ無しで外部へ送られ、401 になる。
 */
export type CredentialSource = "unset" | "not_required" | "keyring";

/**
 * 発話の送り手・受け手。`kind` による判別共用体。
 *
 * `external` は外部の MCP クライアント（Spec 25）。**`user` に畳まない** —
 * 封筒 `【送り手: X】` はサーヴァントが読む入力の一部で、相手が人間かどうかは
 * 答え方を変える情報になる。`client` は `clientInfo.name` の自己申告だが、
 * コア側の `normalize_client_name` を通った値しかここへ来ない。
 */
export type Endpoint =
  | { kind: "user" }
  | { kind: "system" }
  | { kind: "agent"; id: AgentId }
  | { kind: "external"; client: string };

/**
 * 起動と終了の端末側の設定（Spec 69 D1）。`{app_data_dir}/startup.json`。**既定は両方 false。**
 * 村（`world.json`）には入らない — 配った先で開いただけで起動しないため。
 */
/** 外部エディタの設定（端末の棚 `editor.json`。2026-11-08）。`command` が空なら未設定。 */
export interface EditorSettings {
  /** 実行ファイルの名前か絶対パス（例: `code`）。 */
  command: string;
  /** 引数のひな形（1 要素 1 引数）。`{path}` と `{line}` を置き換え、`{path}` が無ければ末尾にパスを足す。 */
  args: string[];
}

/** 発話に書かれたパスを解決した結果（実在するものだけ）。 */
export interface ResolvedPath {
  /** 絶対パス（Windows の冗長な前置きは表示用に剥がしてある）。 */
  path: string;
  isDir: boolean;
}

export interface StartupSettings {
  /** 閉じる（✕ / OS の閉じる操作）で窓を隠し、トレイに残るか。 */
  minimizeToTray: boolean;
  /** 起動したとき、一括起動の対象（全体 ▶ と同じ集合）を 1 回だけ起こすか。 */
  batchStartOnLaunch: boolean;
}

/** サインイン時の自動起動の登録がどこにあるか（Spec 69 D4）。 */
export type AutostartScope = "user" | "machine" | "both" | "none";

/**
 * サインイン時の自動起動の状態（Spec 69 D4）。**OS の登録そのものを読んだ結果**で、アプリは写しを持たない。
 */
export interface AutostartView {
  /** サインインで起動するか（タスクマネージャーなど OS 側の無効化まで見た結果）。 */
  enabled: boolean;
  scope: AutostartScope;
  /** 登録されているコマンド。無ければ `null`。 */
  registeredCommand: string | null;
  /** 今動いている実行ファイルのパス。 */
  currentExe: string;
}

/**
 * 村が**自分で立てている** MCP サーバーの状態（Spec 25）。
 *
 * **`McpServerStatus` とは別物。** あちらは村が**接続しに行く**先のサーバーの
 * 状態（Spec 02）で、向きが逆。英語ではどちらも "MCP server status" になるので、
 * こちらを host（立てている側）と名付けて区別する。
 */
export interface McpHostStatus {
  /** 設定上の ON / OFF。 */
  enabled: boolean;
  /**
   * 実際に待ち受けているか。
   *
   * **`enabled` と別に持つ** — ポートが埋まっていると「ON なのに開いていない」が
   * 起こるので、1 つの真偽値に畳まない。
   */
  listening: boolean;
  port: number;
  /** 合鍵。未生成なら `null`。 */
  token: string | null;
  /** 設定ファイルが読めない理由（`null` 以外の間は保存できない）。 */
  blocked: string | null;
  /** 直近の起動の失敗理由（ポート衝突など）。 */
  lastError: string | null;
}

/** GUI 境界を越えるエラー表現。`code` は安定した機械可読値。 */
export interface ErrorPayload {
  code: string;
  message: string;
  detail: string | null;
  agentId: string | null;
  retryable: boolean;
  /**
   * 接続先が 60 秒を超える待ちを明示して再試行をやめたときの秒数。それ以外は `null`（2026-10-19）。
   * コアは秒数だけを運び、文にするのは `formatError`（表示の言語で添える）。
   */
  retryAfterSecs: number | null;
  /**
   * この接続先が画像を受け付けなかった（WebP も JPEG も 400）か（2026-10-20）。
   * コアは事実だけを運び、文にするのは `formatError`（表示の言語で原因と次の手を添える）。
   */
  imagesRejected: boolean;
  /**
   * 接続先がテンプレートの「タイムアウト(秒)」以内に応答せず、こちらが切ったときの秒数。それ以外は `null`
   * （2026-11-21）。コアは秒数だけを運び、文にするのは `formatError`（表示の言語で延ばす欄の名前を添える）。
   */
  timeoutSecs: number | null;
  /**
   * ローカルのモデルのサーバーを使えなかったときの印（Spec 86）。それ以外は `null`。
   * コアは名前と理由だけを運び、文にするのは `formatError`（表示の言語で次の手を添える）。
   */
  localModel: LocalModelNotice | null;
}

/** ローカルのモデルを使えない理由。コアの `LocalModelReason` の写し。 */
export type LocalModelReason =
  | "not_running"
  | "start_failed"
  | "missing_runtime"
  | "missing_model"
  | "missing_library";

/** `ErrorPayload.localModel` の中身。 */
export interface LocalModelNotice {
  /** モデルの呼び名（`repo/file`）。 */
  model: string;
  reason: LocalModelReason;
}

/** この端末のモデルへの参照（Spec 86）。Hugging Face の repo とファイル名。 */
export interface LocalModelRef {
  repo: string;
  file: string;
}

/** 取得が止まった理由と、文に要る数。ホストの `DownloadFailure` の写し。 */
export interface LocalDownloadFailure {
  reason: (typeof import("./lib/localModels").DOWNLOAD_FAILURES)[number];
  status: number | null;
  need: number | null;
  available: number | null;
  /** OS や接続の原文。 */
  detail: string | null;
}

/** 取得 1 回の今の姿（イベント `local-llm://download` と同じ形）。 */
export interface LocalDownload {
  /** 推論サーバーだけを取るときは `null`。 */
  model: LocalModelRef | null;
  step: "runtime" | "model";
  state: "running" | "done" | "failed";
  done: number;
  total: number | null;
  failure: LocalDownloadFailure | null;
}

/** 入れたモデル 1 つの今の姿。 */
export interface LocalModelView extends LocalModelRef {
  sha256: string;
  bytes: number;
  /** ファイルがあるか（一覧にあって手で消された形を名指しする）。 */
  present: boolean;
  /** サーバーが動いているか。 */
  running: boolean;
  /** どこで動いているか。動いていなければ `null`。 */
  placement: LocalPlacement | null;
  /** 動いているサーヴァントが使っているか（使っている間は消せない）。 */
  inUse: boolean;
}

/**
 * モデルをどこで動かしているか（Spec 87）。ホストの `server::Placement` の写し。
 * `layers < total` は GPU のメモリに載りきっていない形で、出力が大きく遅くなる。
 */
export type LocalPlacement =
  | { device: "gpu"; layers: number; total: number }
  /** `fellBack` = GPU で起こせなかったので CPU で起こし直した。 */
  | { device: "cpu"; fellBack: boolean }
  /** サーバーのログから読めなかった。 */
  | { device: "unknown" };

/** ローカルのモデルの画面が読む全体。 */
export interface LocalLlmView {
  /** この OS 向けの推論サーバーが無ければ `null`。 */
  runtime: { version: string; bytes: number; installed: boolean } | null;
  models: LocalModelView[];
  /** GPU を使う設定か（端末の設定）。 */
  useGpu: boolean;
  /** 設定ファイルが読めなかった理由。あれば変えられない。 */
  settingsError: string | null;
  catalogError: string | null;
  download: LocalDownload | null;
}

/** 取得を始めた結果。 */
export type LocalDownloadStart = "started" | (typeof import("./lib/localModels").START_REFUSALS)[number];

/** モデルをごみ箱へ送った結果。 */
export type LocalModelTrash =
  | { outcome: "trashed" }
  | { outcome: "in_use" }
  | { outcome: "failed"; detail: string };

/** モデルテンプレートの接続テスト（Spec 68）の失敗の分類。`template_probe.rs` の `ProbeFailure` の写し。 */
export type ProbeFailure =
  | "config"
  | "auth"
  | "not_found"
  | "rejected"
  | "rate_limit"
  | "billing"
  | "server_error"
  | "timeout"
  | "network"
  | "unexpected_shape";

/** 本文が空だった応答の終了理由（Spec 68）。 */
export type ProbeFinish = "stop" | "length" | "tool_use" | "other";

/** 接続テストで払ったトークン。 */
export interface TemplateProbeUsage {
  prompt: number;
  completion: number;
  reasoning: number;
}

/** 接続先が応答したときの形（`outcome` で判別）。 */
export type TemplateProbeReached =
  | { outcome: "replied"; text: string; usage: TemplateProbeUsage }
  | { outcome: "truncated"; limit: number; usage: TemplateProbeUsage }
  | { outcome: "no_text"; finish: ProbeFinish | null; usage: TemplateProbeUsage | null };

/**
 * IPC `test_model_template` の返り値（Spec 68 D7。`tests/ipc_contract.rs` が形を凍結）。
 * LLM の失敗も `result: "failed"` で返る（`Err` になるのはテンプレートが無いときだけ）。
 * **コアは訳した文字列を入れない** — 画面が `outcome` / `failure` / `finish` から辞書の鍵を選ぶ。
 */
export type TemplateProbe =
  | ({ result: "reached"; elapsedMs: number } & TemplateProbeReached)
  | {
      result: "failed";
      failure: ProbeFailure;
      status: number | null;
      retryAfterSecs: number | null;
      error: ErrorPayload;
      elapsedMs: number;
    };

/** ユーザーが編集するエージェント定義。 */
export interface AgentSpec {
  id: AgentId;
  name: string;
  modelTemplateId: ModelTemplateId;
  /**
   * 見出し索引（rag ツール）を張るフォルダの絶対パスの列（Spec 18）。
   * 読み取り専用の宣言で、work_dir の内外を問わない。実在検査は Rust 側が
   * 呼び出しごとに掛ける（無効化であって削除ではない — ここから消すのは人だけ）。
   */
  ragSources: string[];
  connectedAgents: AgentId[];
  order: number;
  /**
   * 同梱ツール（grep / diff）が読める作業フォルダの絶対パス。
   * `null` なら未設定で、ツールは「設定されていない」と答えるだけになる。
   * エージェントはプロンプトインジェクションを受けうるため、読める範囲は
   * ユーザーが明示したフォルダに限る（範囲の強制は Rust 側）。
   */
  workDir: string | null;
  /**
   * 1 回の発話処理で許すツール実行の回数。`null` なら既定値（6）。
   * コーディング用エージェントは調査のツール往復が多く、既定では
   * 途中で打ち切られやすいので個別に引き上げられる。
   */
  maxToolIterations: number | null;
  /**
   * 提示する同梱ツール名。`null` = 既定に従う（全提示。新しい同梱ツールも
   * 自動で増える）。明示配列 = 必要な道具だけ（自動で増えない）。
   * 新規作成時の保存値は null。作業フォルダ未設定によるファイル系の
   * 自動除外は、このリストより優先される（Rust 側で強制）。
   */
  enabledTools: string[] | null;
  /**
   * 使うスキルの名前（Spec 83）。村の `skills/<name>/` を参照で指す（コピーではない）。
   * 引けない名前（消したスキル）は残し、目録にも `skill` ツールにも出ない。既定は空。
   */
  skills: string[];
  /**
   * 広場ログ（他エージェント同士の会話）を受け取るか。既定 true。
   * 受信側だけの設定 — false でも自分の発話は他者の広場ログに載る
   * （プライバシー機能ではなくコスト機能）。
   */
  hearsRoomLog: boolean;
  /**
   * 転送（`transfer_to_*`）をこの個体へ提示するか。**既定は真。**
   *
   * 偽にすると**転送だけ**が消え、委譲（`ask_*`）は残る。並列委譲（`plan`）を切るのは `allowPlan`。
   * 転送の答えは利用者へ流れ、委譲の答えは依頼主へ戻る — 進行役が前者を
   * 選ぶとオーケストレーションが成立しないので、道具の側で選べなくする。
   */
  allowHandoff: boolean;
  /**
   * 手分け（`plan` ツール）を提示するか（Spec 81）。既定 true。
   *
   * 偽にすると、この個体には `plan` が出ない。委譲（`ask_*`）は残る。`planReview` は
   * 「撒く前に人が見るか」で、`plan` を止める働きは無い — 偽の間は読まれない（値は消さない）。
   */
  allowPlan: boolean;
  /** 黒板ツール（`blackboard`）を提示するか（Spec 55）。既定 true。 */
  usesBlackboard: boolean;
  /** 目標の提案（`suggest_goal`）を提示するか（Spec 93）。既定は偽。 */
  allowGoalSuggestions: boolean;
  /**
   * plan の編集窓（計画の確認・Spec 43）。**既定は偽。**
   *
   * 真なら plan は配送せず提案を記録してターンを終え、人の承認
   * （`dispatchPlanWave`）が配送を起こす。窓は人のための機構なので
   * per-call にしない — LLM に「窓を飛ばす」選択肢を与えない。
   */
  planReview: boolean;
  /**
   * 一括起動（左ペインの ▶）の対象にするか。既定 true。
   *
   * **自動起動ではない** — アプリを開いた時点では誰も走らず、▶ を押したときに
   * 「どれを起こすか」の選択だけを持つ。**稼働状態とも別**（それは `status`）。
   */
  batchStart: boolean;
  /**
   * この個体が**どの役職を雛形にして作られたか**（Spec 14）。`null` = 役職なし。
   *
   * **表示のためだけに持つ。** 設定の中身は作成時にコピー済みなので、
   * 役職を削除してもこのサーヴァントの動作は変わらない（バッジが消えるだけ）。
   *
   * **バッジは由来であって現在の中身を保証しない** — 作成後に Construct.md も
   * enabledTools も手で変えられるため、roleId が「調査役」のまま中身が別、
   * という個体が正当な操作で生まれる。コピー方式の必然（role_contract 凍結の外）。
   */
  roleId: RoleId | null;
  /**
   * 所属するグループ（Spec 51）。**参照**であってコピーではない（`roleId` と同じ形）。
   * `null` = 無所属。村に無い id は無所属として描き、次に所属を書く操作
   * （設定ダイアログの保存 / 無所属の箱への drop）で `null` へ正規化する。
   * **実行経路で読まない・プロンプトへ入れない**（group_contract 凍結 4・5）。
   */
  groupId: GroupId | null;
}

/** 役職の一意識別子（Spec 14）。表示名ではなく id で指すので、改名で参照が切れない。 */
export type RoleId = string;

/** グループの一意識別子（Spec 51）。**コアが発行する UUID v4** で、削除しても再発行しない。 */
export type GroupId = string;

/**
 * サーヴァント一覧の区分け = タスク名（Spec 51）。村（`world.json`）に住み、配ると付いて回る。
 *
 * **隠すのは見え方であって線ではない** — 非表示の集合はこの型に無く、端末の
 * `localStorage`（`useHiddenGroups`）に住む。並びは村の配列順（作成順）。
 */
export interface AgentGroup {
  id: GroupId;
  /** 見出しに出る名前。空は拒まれる。重複は拒まれない（タスク名は重なりうる）。 */
  name: string;
  /**
   * **全体の ▶** がこのグループの個体を対象にするか。グループ自身の ▶/■ には効かない。
   * 非表示とは独立 — 隠したグループも全体 ▶ で起きる。休ませるのはこのスイッチ。
   */
  batchStart: boolean;
}

/**
 * 判断特化のエージェント（Spec 62・`judge_contract`）。村（`world.json`）に住むのは
 * id・表示名・並びだけで、**問いと規則は `judges/<id>/judge.toml`**。
 *
 * **id はサーヴァントと同じ名前空間**（`AgentId`）— 衝突の検査は 2 つの一覧をまたぐ。
 * 起動・受信箱・会話を持たないので、選択状態（`selectedAgentId`）にも入らない。
 */
export interface JudgeSpec {
  id: AgentId;
  name: string;
  order: number;
  /** 利用者の有効/無効（左ペインのトグル）。**必ず送る** — 省くとコアは既定（有効）で読む。 */
  enabled: boolean;
  /**
   * 地図の表示を連動させるグループ（2026-11-29。編集ダイアログの「非表示に連動する」）。このグループを
   * 絆の地図で隠すと、この判断役と判断役に触れる線も隠れる。**表示だけ** — コアの評価・配送は読まない。
   * `null` = 連動しない。**必ず送る** — 省くとコアは `null`（連動しない）で読み、連動が外れる。
   * 組み立ては `judgeSpecOf`（`lib/judges.ts`）の 1 実装。
   */
  hideWithGroup: GroupId | null;
}

/**
 * 判断役が有効か（**有効の述語は 1 つ**。コアが読むたびに求める）。ツールを生やすか・
 * 左ペインの表示・地図の線はこの 1 つを読む。
 */
export type JudgeStatus =
  | { kind: "active" }
  | { kind: "disabled" }
  | { kind: "noFile" }
  | { kind: "invalid"; location: string; message: string }
  | { kind: "missingTargets"; targets: AgentId[] }
  | { kind: "noJudgeModel" };

/** 問いの型（`judge.toml` の `type`）。 */
export type QuestionKind = "choice" | "score" | "noul";

/**
 * `judge.toml` の概形（地図のホバー）。**問いの文面・選択肢・規則の中身は運ばない** —
 * 名前と型と数だけ。`rules` は `[[rules]]` の本数（`[otherwise]` は数えない）。
 */
export interface JudgeOutline {
  questions: { name: string; kind: QuestionKind }[];
  rules: number;
}

/** 判断役 1 つの一覧用の姿。`targets` は地図の破線の正本（ファイルが読めたときだけ）。 */
export interface JudgeView {
  id: AgentId;
  name: string;
  order: number;
  /** 利用者の有効/無効。更新を組み直すときに写す（写さないと名前を直しただけで有効へ戻る）。 */
  enabled: boolean;
  /** 地図の表示を連動させるグループ（`JudgeSpec.hideWithGroup` の写し。引けない id もそのまま来る）。 */
  hideWithGroup: GroupId | null;
  status: JudgeStatus;
  targets: AgentId[];
  /** `null` = ファイルが無いか検査に落ちている（「読めない」と「0 本」を畳まない）。 */
  outline: JudgeOutline | null;
}

// ---- AI 下書き補助（Spec 63） ---------------------------------------------------

/** 何の下書きか。 */
/**
 * `soul` = 個体の Soul.md / `skill` = 村のスキルの SKILL.md（`id` はスキルの名前）/ `judge` = 判断役。
 * **`skill` の意味は Spec 83 で変わった**（旧 = 個体の SKILL.md）。
 */
export type AssistKind = "soul" | "skill" | "judge";

/** 下書きの対象。**欄名は種類に依らず `id`**。 */
export interface AssistTarget {
  kind: AssistKind;
  id: AgentId;
}

/**
 * コアが作ったメッセージ。**フロントは中身を解釈しない** — 受け取ったまま保持し、
 * 次の呼び出しの `history` の末尾へ足して送り返すだけ（思考署名を含むので、組み立て直すと
 * 2 回目が 400 で落ちる — Spec 63 D3）。
 */
export type AssistMessage = unknown;

export interface AssistRequest {
  target: AssistTarget;
  templateId: ModelTemplateId;
  /** これまでの `appended` を順に（利用者の発話もその中に入っている）。 */
  history: AssistMessage[];
  /** 今回の利用者の発話。`forceDraft` のときは `null` でよい。 */
  input: string | null;
  /** 「下書きを出して」ボタン。 */
  forceDraft: boolean;
  /** 編集中の本文（未保存の変更を含む）。スキルでは空（コアがディスクから集める）。 */
  current: string;
  /** スキルの下書きで、これまでに受け取ったファイル（Spec 89）。そのまま送り返す。 */
  files?: DraftFile[];
}

/** 下書きの 1 ファイル（`assist_files::DraftFile`）。 */
export interface DraftFile {
  /** スキルのフォルダからの相対パス。 */
  path: string;
  /** 全文。 */
  content: string;
  /** 下書きを書いたときに生成役へ見せた中身の指紋。新しいファイルなら `null`。 */
  base: string | null;
}

/** 保存を止めない注意（`assist_files::DraftWarning`）。 */
export type DraftWarning =
  | { kind: "tooLong"; path: string; chars: number }
  | { kind: "unreferenced"; path: string };

/** スキルの下書きの終わり方。`checked` 以外は**検査していない**。 */
export type DraftEnd = "checked" | "rounds" | "cancelled" | "failed";

/** 判断役の下書きの検査結果（判別共用体 1 つ）。 */
export type AssistValidation =
  | { valid: true }
  | { valid: false; location: string; message: string };

export type AssistReply =
  | { type: "question"; appended: AssistMessage[]; text: string }
  | {
      type: "draft";
      appended: AssistMessage[];
      /** 生成役が下書きに添えた本文。 */
      text: string | null;
      /** 下書き。 */
      content: string;
      /** 仮定・未確認点。 */
      notes: string | null;
      /** `content` のコードポイント数。 */
      draftChars: number;
      /** 判断役だけ。Soul は `null`（検査しない）。 */
      validation: AssistValidation | null;
      attempts: number;
    }
  | {
      /** スキル（Spec 89）。 */
      type: "skillDraft";
      appended: AssistMessage[];
      text: string | null;
      /** 集合の全体（前から持っていた分を含む）。 */
      files: DraftFile[];
      notes: string | null;
      end: DraftEnd;
      /** 検査に落ちたまま返ったときの理由。 */
      problems: string[];
      warnings: DraftWarning[];
      /** `end` が `failed` のときの失敗。 */
      error: ErrorPayload | null;
    };

/** 「試す」の結果（配送はしない）。 */
export interface JudgeTrial {
  /** 判断モデルの版。 */
  model: string;
  /** 規則が読んだ値（問いの名前 → 表示用の文字列）。未回答の問いは載らない。 */
  values: Record<string, string>;
  /** 当たった規則（1 始まり）。`null` = otherwise または判定できなかった。 */
  rule: number | null;
  otherwise: boolean;
  /** 判定できなかった理由（`jev_error` / `timeout` / `too_large` / `unanswered`）。 */
  undecided: string | null;
  /** 当たった規則の行き先（`null` = return か判定できなかった）。 */
  to: AgentId[] | null;
  inputTokens: number;
}

/**
 * 役職バッジの色（Spec 14）。**閉じた列挙**で、実際の色値は持たない。
 *
 * 対応する CSS 変数は `style.css` の `--color-role-*`。明度と彩度は固定で、
 * 変わるのは色相だけ — 自由入力にすると暗い背景に暗い色を選べてしまい、
 * 読めないバッジが作れる（`avatarHue` と同じ形）。
 */
export type RoleColor =
  | "red"
  | "orange"
  | "amber"
  | "green"
  | "teal"
  | "blue"
  | "violet"
  | "pink";

/**
 * 役職（Spec 14）。**雛形**と**ラベル**の 2 役を兼ねる。
 *
 * `defaults` は**新規作成のときだけ**流し込まれ（コピー）、`name` は
 * `roleId` から毎回引かれる（参照）。この非対称が Spec 14 の核 —
 * 中身を参照にすると「後から直すと全員に効く共有規則」の層が条例と 2 つになり、
 * 名前をコピーにすると改名が伝わらない。
 */
export interface Role {
  id: RoleId;
  name: string;
  /**
   * 人が読む説明。**プロンプトには入らない**（role_contract 凍結 6）。
   * 読み手は「どの雛形を選ぶか」を決める人だけ。
   */
  description: string;
  /**
   * バッジの色。`null` / 未設定 = 色なし（既定の枠線と字色）。
   *
   * **`name` と同じ「参照」側**（`defaults` ではない）。色を変えると
   * **既にいる全個体のバッジが追従する** — 表示の属性であって、作成時に
   * コピーされる設定ではない。**プロンプトには入らない。**
   */
  color: RoleColor | null;
  defaults: RoleDefaults;
}

/**
 * 役職が持つ既定値（role_contract 凍結 2 の「入れる」5 欄）。
 *
 * `AgentSpec` の欄のうちここに来るのは 4 欄だけ（+ soul はファイル。分類は `role_contract` が正）。
 * **入れない 5 欄**: connectedAgents（入れると役職を選んだ瞬間に線が引かれ、
 * 「線は人が引く」が崩れる）/ workDir（端末ごとに違う絶対パス）/ order /
 * batchStart / hearsRoomLog（いずれも役職ではなく運用の選択）。
 */
export interface RoleDefaults {
  /** `Soul.md` へ書き込む本文。役職の本体（Spec 83 で `construct` から改名。旧い欄はコアが読み替える）。 */
  soul: string;
  /**
   * 使用するモデルテンプレート。`null` = 役職として意見を持たない。
   * **ここだけ存在検査が掛かる**（world.json に宣言された登録簿なので）。
   */
  modelTemplateId: ModelTemplateId | null;
  /** 提示する同梱ツール名。`null` = 既定に従う。 */
  enabledTools: string[] | null;
  /** 1 回の発話処理で許すツール実行の回数。`null` = 既定に従う。 */
  maxToolIterations: number | null;
  /** 使うスキルの名前（Spec 83）。`null` = 意見なし。存在は検査しない。 */
  skills: string[] | null;
}

/** UI へ渡るエージェントの現在像（定義 + 実行時統計）。 */
export interface AgentSnapshot {
  id: AgentId;
  name: string;
  /** 解決済みのモデル名。テンプレート欠落時は `<unknown>`。 */
  model: string;
  modelTemplateId: ModelTemplateId;
  status: AgentStatus;
  /** いまの稼働の秒数。停止で 0 に戻る（`totalTokens` も同じ）。 */
  uptimeSecs: number;
  totalTokens: number;
  ragSources: string[];
  connectedAgents: AgentId[];
  order: number;
  /** 同梱ツール（grep / diff）の作業フォルダ。未設定なら `null`。 */
  workDir: string | null;
  /** ツール実行回数の個別上限。`null` なら既定値。 */
  maxToolIterations: number | null;
  /** 提示する同梱ツール名。`null` なら既定（全提示）。 */
  enabledTools: string[] | null;
  /** 使うスキルの名前（Spec 83）。 */
  skills: string[];
  /** 広場ログを受け取るか。 */
  hearsRoomLog: boolean;
  /**
   * 転送（`transfer_to_*`）をこの個体へ提示するか。**既定は真。**
   *
   * 偽にすると**転送だけ**が消え、委譲（`ask_*`）は残る。並列委譲（`plan`）を切るのは `allowPlan`。
   * 転送の答えは利用者へ流れ、委譲の答えは依頼主へ戻る — 進行役が前者を
   * 選ぶとオーケストレーションが成立しないので、道具の側で選べなくする。
   */
  allowHandoff: boolean;
  /**
   * 手分け（`plan` ツール）を提示するか（Spec 81）。既定 true。
   *
   * 偽にすると、この個体には `plan` が出ない。委譲（`ask_*`）は残る。`planReview` は
   * 「撒く前に人が見るか」で、`plan` を止める働きは無い — 偽の間は読まれない（値は消さない）。
   */
  allowPlan: boolean;
  /** 黒板ツール（`blackboard`）を提示するか（Spec 55）。既定 true。 */
  usesBlackboard: boolean;
  /** 目標の提案（`suggest_goal`）を提示するか（Spec 93）。既定は偽。 */
  allowGoalSuggestions: boolean;
  /** plan の編集窓（計画の確認・Spec 43）。**投影にも要る**（保存で消えない）。 */
  planReview: boolean;
  /** 一括起動（▶）の対象か。稼働状態とは別（それは `status`）。 */
  batchStart: boolean;
  /**
   * どの役職を雛形にして作られたか（Spec 14）。`null` = 役職なし。
   *
   * **投影に載せる理由が 2 つある。** (1) バッジはカードに出るので、
   * 投影に無いと画面に出しようがない (2) 設定ダイアログと一括起動トグルは
   * 投影から `AgentSpec` を組み直して保存する作りなので、**投影に無い欄は
   * 保存のたびに消える**。
   */
  roleId: RoleId | null;
  /** 所属（Spec 51）。`roleId` と同じ理由で**投影にも要る**。 */
  groupId: GroupId | null;
  /**
   * `totalTokens` のうち入力（プロンプト）側。
   * **キャッシュ率の分母はこちら。出力はキャッシュできないので、
   * 合計を分母にすると天井が 100% にならず、取り残し量が読めない。**
   */
  promptTokens: number;
  /** 入力トークンのうち、プロンプトキャッシュから読まれた分。 */
  cachedTokens: number;
  /**
   * **直近の LLM 呼び出し 1 回ぶん**の入力トークン（Spec 49）。累計ではない。
   * 会話ペインの輪の分子で、分母はテンプレートの `contextLength`。
   * `null` = まだ 1 度も呼び出していない（輪を出さない）。再起動で `null` に戻る。
   */
  lastPromptTokens: number | null;
  lastError: ErrorPayload | null;
}

/** LLM 接続設定のテンプレート。API キーの実値は保持せず、環境変数名だけを持つ。 */
export interface ModelTemplate {
  id: ModelTemplateId;
  name: string;
  /** API の base URL。パス（`/chat/completions` 等）は Rust 側が付ける。 */
  baseUrl: string;
  model: string;
  contextLength: number;
  /** `null` なら送らない。新しめのモデルは temperature 非対応で 400 を返す。 */
  temperature: number | null;
  maxOutputTokens: number;
  /**
   * 認証情報の取得元。**キーの実値はこの型のどこにも現れない。**
   * 登録の有無は `model_credential_exists` で別途問い合わせる。
   */
  credential: CredentialSource;
  provider: Provider | null;
  useTools: boolean;
  effort: Effort | null;
  /**
   * Google 検索による接地。**`provider === "gemini"` のときだけ効く。**
   * OpenAI 互換の口は `google_search` を 400 で拒否するため、互換経路のまま
   * 真にしても接地は起きない。関数呼び出しとは併用でき、委譲は止まらない。
   */
  googleSearch: boolean;
  /**
   * Grok の Live Search（web 検索 / X 検索。Spec 31）。
   * **`provider === "xai_responses"` のときだけ効く。** 互換経路のまま真にしても
   * 検索は起きない（判定はコアの AND 述語 — フラグ単独を読まない）。
   * 別トグルなのは別ツール・別課金・別 output 種別のため（1 つに畳むと
   * web だけ欲しい村が X の攻撃面まで開ける）。
   */
  xaiWebSearch: boolean;
  xaiXSearch: boolean;
  /**
   * OpenAI の web 検索（Spec 34）。**`provider === "open_ai_responses"` の
   * ときだけ効く。** 提示するだけで input が 4,434 トークン増える（実測。
   * 2 回目以降はキャッシュに乗る）ので、押す前に画面で言う。
   */
  openaiWebSearch: boolean;
  /**
   * OpenAI の Pro 推論モード（`reasoning.mode = "pro"`。Spec 34）。
   * **`provider === "open_ai_responses"` のときだけ効く。**
   * 2 状態で足りるのは、送らないのと `"standard"` が完全に一致するため。
   * 既定 OFF — 効きは収穫逓減で、入力の固定費が +1,538 トークンある。
   */
  openaiReasoningPro: boolean;
  /**
   * Meta の web 検索（Spec 37）。**`provider === "meta_responses"` のときだけ効く。**
   *
   * 互換の口に検索は露出していないので、互換のまま真にしても何も起きない
   * （コア側の `meta_web_search_active` が AND で判定する）。
   *
   * **検索は入力を桁で膨らませる** — 実測で `input_tokens` が 66,350
   * （検索なしの同型は 12〜141）。既定 OFF。
   */
  metaWebSearch: boolean;
  /**
   * Perplexity の固有スキル 4 本（Spec 45 D3）。すべて既定 false、
   * `provider == perplexity_responses` でのみ効く（コアの `*_active()` 述語）。
   * 別トグルなのは別ツール・別課金・別 output 種別。finance / people は
   * 1 回 $0.005、fetch_url は $0.0005 の呼び出し課金つき。
   * **finance を ON にするとコアが `max_steps: 5` を対で送る**（D4 —
   * 送らないと 200 のまま黙って空振りする実測）。
   */
  perplexityWebSearch: boolean;
  perplexityFinanceSearch: boolean;
  perplexityPeopleSearch: boolean;
  perplexityFetchUrl: boolean;
  /**
   * Gemini の URL context（Spec 48 D3）。依頼文に書かれた URL を Google 側が
   * 取得して答えに使う。**`provider === "gemini"` のときだけ効く**（コアの
   * `gemini_url_context_active` が AND で判定する）。
   * 取得本文は入力単価で課金される — 実測 1 ページ 8,999 トークンで、
   * `prompt` へ畳んで数える（D4）。既定 OFF。
   */
  geminiUrlContext: boolean;
  /**
   * Anthropic の web 検索（Spec 71）。サーバー側ツール `web_search_20250305` を 1 要求 5 回まで。
   * **`provider === "anthropic"` のときだけ効く**（コアの `anthropic_web_search_active` が AND で判定）。
   * 検索結果は入力トークンに入り（1 検索 約 1 万トークン）、**検索料（1,000 回 $10）は
   * トークンの上限にも統計にも入らない**。既定 OFF。
   */
  anthropicWebSearch: boolean;
  requestTimeoutSecs: number;
  maxRetries: number;
  /**
   * 100 万トークンあたりの単価（USD。Spec 41）。**未設定は 0 ではなく「無い」。**
   *
   * **`inputPerMtok` と `outputPerMtok` が両方揃って初めて「単価登録済み」**。
   * 片方で他方を埋めない（出力を入力単価で埋めると桁が 5 倍違う嘘になる）。
   * **未設定のキャッシュ単価は 1 段上へ落ちる** — `cacheWrite1h → cacheWrite → input`。
   */
  inputPerMtok: number | null;
  outputPerMtok: number | null;
  cacheReadPerMtok: number | null;
  /** **書き込みの単価。3 欄で計算すると実測で 1.52 倍ずれる。** */
  cacheWritePerMtok: number | null;
  /** うち 1 時間 TTL（Anthropic のみ）。 */
  cacheWrite1hPerMtok: number | null;
  /** **この単価が正しいと信じられる時点**（取得なら表の日付、手入力ならその日）。 */
  pricingAsOf: string | null;
  /**
   * この端末のモデルを使うときの参照（Spec 86）。使わないテンプレートでは欄ごと無い（コアが書き出さない）。
   * あるとき `baseUrl` / `provider` / `credential` はコアが保存のときに固定するので、画面は出さない。
   */
  localModel?: LocalModelRef | null;
}

/**
 * ツール結果の即時圧縮の設定（Spec 59）。**トークンの値は返らない。**
 *
 * 判定（`canEnable` / `active`）は Rust が決めたものをそのまま受ける —
 * 画面で組み直すと「画面では ON なのに掛かっていない」が作れる。
 */
export interface JevSettingsView {
  /** 設定上の ON / OFF。 */
  enabled: boolean;
  /** Cloudflare のアカウント ID。**秘密ではない。** */
  accountId: string;
  /** 閾値（集合に丸めた後の値）。 */
  threshold: number;
  /** トークンが登録済みか。**値は返らない。** */
  hasToken: boolean;
  /** ON にできる状態か（チェックの `disabled` はこの否定）。 */
  canEnable: boolean;
  /** **いま実際に掛かっているか。** `enabled` と別に持つ。 */
  active: boolean;
  /** 設定ファイルが読めない理由（`null` 以外の間は保存できない）。 */
  blocked: string | null;
}

/** 「接続を確かめる」の結果（Spec 59 P2）。 */
export interface JevProbeView {
  /** サーバーが名乗ったモデル版（例 `jev-1.13.0`）。 */
  model: string;
  /** 往復の実測（ms）。 */
  elapsedMs: number;
  /** 依頼の核として送った段落の点。 */
  relevant: number | null;
  /** 定型文として送った段落の点。 */
  boilerplate: number | null;
}

/** 画像生成の接続先（Spec 76 D1）。並びは Rust の `ImageProvider::ALL`。 */
export type ImageProvider = "openai" | "gemini" | "meta" | "xai";

/** 縦横比（3 値）。 */
export type ImageAspect = "square" | "landscape" | "portrait";

/** 解像度の段（3 段。**モデルに選ばせない** — 費用を決めるのは利用者）。 */
export type ImageResolution = "standard" | "high" | "highest";

/** 接続先ごとの枠。空の欄は既定。**切り替えても他の枠の値は残る。** */
export interface ImageGenProviderSlot {
  model: string;
  baseUrl: string;
  /** `null` = 既定。 */
  timeoutSecs: number | null;
}

/** `{app_data_dir}/image_gen.json` の中身そのもの。**鍵は入らない。** */
export interface ImageGenSettingsConfig {
  /** `null` = 使わない（既定）。 */
  provider: ImageProvider | null;
  perProvider: Partial<Record<ImageProvider, ImageGenProviderSlot>>;
  aspect: ImageAspect;
  resolution: ImageResolution;
}

/** 画像生成が効いていない理由（閉じた 3 つ。Rust の `InactiveReason`）。 */
export type ImageGenInactiveReason = "config_unreadable" | "no_provider" | "no_key";

/** 接続先 1 つぶんの行。**既定値は Rust から受ける**（画面に同じ表を書かない）。 */
export interface ImageGenProviderView {
  id: ImageProvider;
  slot: ImageGenProviderSlot;
  /** 鍵が登録済みか。**値は返らない。** */
  hasKey: boolean;
  defaultModel: string;
  defaultBaseUrl: string;
  defaultTimeoutSecs: number;
  /** 解像度の段が効くか（Meta は偽）。 */
  honorsResolution: boolean;
}

/**
 * 画像生成の設定（Spec 76 P2）。**鍵の値は返らない。**
 * `active` / `inactiveReason` は Rust の `status` の 1 実装が決めたもの — 画面で組み直さない。
 */
export interface ImageGenSettingsView {
  provider: ImageProvider | null;
  aspect: ImageAspect;
  resolution: ImageResolution;
  providers: ImageGenProviderView[];
  active: boolean;
  inactiveReason: ImageGenInactiveReason | null;
  /** 設定ファイルが読めない理由（`null` 以外の間は保存できない）。 */
  blocked: string | null;
}

/**
 * 「接続を確かめる」の結果。`outcome` は閉じた集合（`ok` / 失敗の 8 区分 / `no_provider` / `no_key`）。
 */
export interface ImageGenProbeView {
  provider: ImageProvider | null;
  outcome: string;
  /** 往復の実測（ms）。送らなかったときは `null`。 */
  elapsedMs: number | null;
  /** 状態コード（`api` のときだけ）。 */
  status: number | null;
  /** 接続先が返した理由の要点。`auth` には付かない。 */
  detail: string | null;
}

/** 単価表の取得元（Spec 41）。**URL は秘密ではない** — 見て変えられることが根拠。 */
export interface PricingSourceView {
  /** 取得先。**空なら通信そのものが起きない。** */
  url: string;
  /** 設定ファイルが読めない理由（`Some` の間は保存できない）。 */
  blocked: string | null;
}

/** 取得の結果。**欄に入れるだけで保存はしない**（Spec 41 D3）。 */
export interface FetchedPrices {
  asOf: string | null;
  models: FetchedPrice[];
  /** 値が不正で落とした件数。**落としたことを画面に出す。** */
  dropped: number;
}

/** 取得した 1 モデルぶんの単価。 */
export interface FetchedPrice {
  /** 突き合わせる鍵（`ModelTemplate.model`）。 */
  key: string;
  inputPerMtok: number | null;
  outputPerMtok: number | null;
  cacheReadPerMtok: number | null;
  cacheWritePerMtok: number | null;
  cacheWrite1hPerMtok: number | null;
  /**
   * 入力の窓（Spec 50）。`contextLength` へ入る。表に無いか不正なら `null` で、
   * 画面は欄を触らず通知の 2 文目で「表にありません」と言う。
   */
  maxInputTokens: number | null;
}

/**
 * おおよその金額（Spec 41 D4）。**単価が 1 行も引けなければ `null`。**
 *
 * **被覆率を必ず一緒に出す** — これが無いと部分合計が全体の合計に見える。
 */
export interface CostSummary {
  /** 単価が引けた行だけの合計（USD）。**近似**。 */
  totalUsd: number;
  pricedRows: number;
  totalRows: number;
  /** **素のトークン**（`prompt + completion`）での被覆率。実効では数えない。 */
  pricedTokens: number;
  totalTokens: number;
  /** 使った単価のうち**最も古い**時点。 */
  asOf: string | null;
}

/** 参照した web ページ 1 件。 */
export interface GroundingSource {
  uri: string;
  /** ページ表題。取れなければ空文字。 */
  title: string;
}

/**
 * プロバイダが代行して実行した接地の記録（Spec 05）。
 *
 * **`sources` が空であることが「出典は存在しない」の判定**であり、
 * モデルが本文で語る出典を信じない根拠になる。表示層はこの区別を潰さない。
 */
/**
 * 接地の機構（Spec 31 D5）。閉じた列挙。
 *
 * `engine` 欄を持たない古い記録は `google` として読む（Spec 31 以前の接地は
 * すべて Spec 05 の Google 検索由来。コア側の serde 既定と同じ向き）。
 *
 * 3 値目 `open_ai` は Spec 34（**`openai` ではない** — コアの
 * `rename_all = "snake_case"` が `OpenAi` を `open_ai` へ割る。`Provider` の
 * `open_ai_compat` / `open_ai_responses` と同じ綴りで揃う）。**出典は普通の web URL** なので、
 * `sourceLabel` / `sourceIcon` の X 専用分岐は触らない — アイコンが意味を
 * 足すのはラベルがホストを語らないときだけ。
 *
 * 4 値目 `meta`（Spec 37 D4）と 5 値目 `perplexity`（Spec 45 D5）も出典は普通の
 * web URL で、X 専用分岐は触らない。**`perplexity` は固有スキル 4 本
 * （web / 金融 / 人物 / URL 取得）を 1 値で写す**ので、辞書の表示名はどれか 1 本の
 * 名ではなく「検索・取得」— どのツールが走ったかは記録に無い（`pplx tools:` 行が持つ）。
 * この 2 値は Rust の列挙に 6〜8 週間先に入っており、ここと辞書が追従していなかった
 * （`failures.md` #141）。
 */
export type GroundingEngine = "google" | "xai" | "open_ai" | "meta" | "perplexity" | "anthropic";

export interface Grounding {
  queries: string[];
  sources: GroundingSource[];
  /** どの機構が接地したか（Spec 31 D5）。表示のエンジン名はここから辞書で引く。 */
  engine: GroundingEngine;
}

/**
 * 添付画像の参照（Spec 23）。実体は `{workspace}/attachments/{id}.webp` に
 * あり、表示は `read_attachment` で引く。base64 は発話に載らない。
 */
export interface Attachment {
  id: string;
  /**
   * 形式（Spec 36）。**欄を持たない古いレコードは webp**（Spec 23 の時代の
   * 添付はすべて WebP の画像だった）— コア側の `#[serde(default)]` と対。
   */
  /** `jpeg` はサーヴァントの返事に付く生成画像の写しだけ（Spec 76 S76-1）。 */
  format?: "webp" | "jpeg" | "mp3" | "wav" | "mp4" | "pdf";
  /** 幅（px）。**画像のときだけ**（音声・PDF に寸法は無い）。 */
  width?: number;
  /** 高さ（px）。画像のときだけ。 */
  height?: number;
  /** 元ファイル名（表示用）。 */
  fileName: string;
}

/**
 * 会話ペインの「保存…」の結果（2026-12-07。`commands.rs` の `AttachmentSaveOutcome`）。
 * 保存先は人がネイティブの保存ダイアログで選んだ場所で、画面から渡したものではない。
 */
export type AttachmentSaveOutcome =
  | { outcome: "saved"; path: string }
  | { outcome: "cancelled" }
  | { outcome: "missing" };

/**
 * 入力欄のパス補完に渡す、作業フォルダのファイル一覧（Spec 24）。
 *
 * **種別は持たない。** 将来サーヴァントの `@` 言及を足すとき、その候補は
 * `state.agents` から組めるので IPC が要らない — 候補の合流はフロントで起きるので、
 * 種別を持つのは補完の `Candidate` 型のほう（Spec 24 D2）。
 */
export interface WorkDirListing {
  /** 作業フォルダ起点の相対パス。区切りは `/`、ソート済み。 */
  paths: string[];
  /** 上限で打ち切られたか。**真なら画面に出す**（Spec 24 D4）。 */
  truncated: boolean;
}

/** 送信時に IPC へ載せる添付画像（Spec 23）。UI が WebP へ変換済みの形。 */
export interface AttachmentPayload {
  fileName: string;
  dataBase64: string;
}

/** 会話ログの 1 発話。 */
export interface AgentMessage {
  id: string;
  from: Endpoint;
  to: Endpoint;
  content: string;
  tokens: number;
  tsMs: number;
  /** ユーザー入力を起点とした転送回数。無限往復を止める燃料。 */
  hop: number;
  /** 同報の全宛先（受信者自身を含む）。単独宛では省かれる。 */
  coRecipients?: AgentId[];
  /**
   * 接地の来歴。接地が起きなかった発話では省かれる。
   * **表示専用** — モデルへは戻らない（Spec 05 Notes 9）。
   */
  grounding?: Grounding;
  /**
   * モデルが返した思考の要約（Spec 33）。無い発話では省かれる。
   *
   * **表示専用 — モデルへは戻らない。** 履歴（プロンプト）へ積まないことは
   * コア側で型が保証している（`ChatMessage` にこの欄が無い）。
   * **英語で返る**（問いが日本語でも。3 社とも実測）。
   */
  reasoningSummary?: string[];
  /** 添付画像の参照（Spec 23）。無い発話では省かれる。 */
  attachments?: Attachment[];
  /**
   * 利用者が `@@` で添えた、過去の発話の写し（Spec 58）。**利用者発の発話にだけ付く。**
   * 他の表示専用の欄と違い、**これはモデルへ渡っている** — コアが本文の後ろへ展開する。
   */
  quotes?: QuotedMessage[];
  /**
   * 利用者が `/名前` で呼んだスキルの写し（Spec 83）。**利用者発の発話にだけ付く。**
   * `quotes` と同じく**モデルへ渡っている** — コアが本文の後ろへ展開し、履歴にも残る。
   */
  skill?: InvokedSkill;
}

/** `/名前` で呼んだスキルの写し（Spec 83）。 */
export interface InvokedSkill {
  /** スキルの名前。 */
  name: string;
  /** 本文（前付けを除き、`$ARGUMENTS` を差し込んだもの）。 */
  text: string;
}

/**
 * 会話の参照の写し 1 件（Spec 58 / `quote_reference_contract` 凍結 3）。
 * ワイヤ形は `tests/ipc_contract.rs` の `quoted_message_wire_is_frozen` が留めている。
 */
export interface QuotedMessage {
  /** 原本の発話 ID。 */
  messageId: string;
  /** 原本の送り手。常にサーヴァント。 */
  from: Endpoint;
  /** 原本の宛先。 */
  to: Endpoint;
  /** 原本の時刻。 */
  tsMs: number;
  /** 切り詰め後の写し（**無害化する前の原文**。寄せるのはプロンプトへ入れるときだけ）。 */
  text: string;
  /** 原本の字数。 */
  totalChars: number;
  /** 上限（10,000 字）を超えて切ったか。 */
  truncated: boolean;
}

/**
 * MCP サーバー 1 台の繋ぎ方（Claude Desktop の設定と同じ形。Spec 47 で 2 形）。
 * 検証はコア側（5 段・エントリ名の名指し）— ここは写し。
 */
export type McpServerConfig = McpStdioServerConfig | McpHttpServerConfig;

/** 子プロセスを起動して stdio で話す（従来形。`type` 無しはこちら）。 */
export interface McpStdioServerConfig {
  type?: "stdio";
  command: string;
  args: string[];
  /** 追加の環境変数。**秘密は書かないこと** — mcp.json は平文で保存される。 */
  env: Record<string, string>;
  /** 設定を消さずに一時停止するための欄。 */
  enabled: boolean;
}

/** リモートの Streamable HTTP サーバーへ繋ぐ（Spec 47）。 */
export interface McpHttpServerConfig {
  type: "http";
  /** https、または loopback の http だけが通る（コア側 D4 が検査する）。 */
  url: string;
  /**
   * 毎リクエストに付けるヘッダー。**env より 1 段重い** — Authorization は
   * 外部へ送信され、村（workspace）を配るとトークンごと配られる。
   */
  headers?: Record<string, string>;
  enabled: boolean;
}

/** `mcp.json` 全体。キー名は Claude Desktop 互換。 */
export interface McpConfig {
  mcpServers: Record<string, McpServerConfig>;
}

/** MCP サーバー 1 台の接続状態。 */
/**
 * MCP の `headers` の `${secret:NAME}` 1 つ（Spec 65 P4）。**値は持たない** — 保存済みかだけ。
 * 村の有効な http サーバー（共通と全個体）から拾う。個体別のサーバーは `id:名前`。
 */
export interface McpSecretView {
  name: string;
  servers: string[];
  stored: boolean;
}

export interface McpServerStatus {
  name: string;
  connected: boolean;
  /** 提供されたツール名（サーバー名で修飾済み）。 */
  tools: string[];
  error: string | null;
  /**
   * OAuth の認可の状態（Spec 67 D6）。`auth: "oauth"` でないエントリは `none`。
   * 接続の有無と独立に、資格情報ストアの記録とこの実行の拒否から決まる。
   */
  auth: McpAuthState;
  /** OAuth のエントリの url（「認可する」「認可を取り消す」が接続先を名指す）。それ以外は無い。 */
  url?: string;
}

/** OAuth の認可の状態（Spec 67 D6。`mcp_oauth.rs` の `McpAuthState` と一致させること）。 */
export type McpAuthState = "none" | "authorized" | "required";

/** 認可の結末（Spec 67 P2。`mcp_oauth_flow.rs` の `AuthorizeOutcome` と一致させること）。 */
export type McpOAuthOutcome =
  | { kind: "authorized" }
  | { kind: "cancelled" }
  | { kind: "timedOut" }
  | { kind: "denied" }
  | { kind: "failed"; message: string };

/** 取り消しの結末（`mcp_oauth_flow.rs` の `RevokeOutcome`）。 */
export interface McpOAuthRevokeOutcome {
  /** 手元の記録を消した（常に真）。 */
  localCleared: boolean;
  /** 接続先への失効の要求が通ったか。 */
  remoteRevoked: boolean;
}

/**
 * エージェント別 MCP の状態（Spec 02）。
 * 接続はエージェントの稼働に紐付くため、停止中は `running: false` で
 * サーバー一覧は空になる（状態は永続化されない）。
 */
export interface AgentMcpStatus {
  running: boolean;
  /** mcp.json の読み込み失敗（外部編集で壊れた場合）。 */
  loadError: string | null;
  servers: McpServerStatus[];
}

/** トポロジーの有向辺。 */
export interface TopologyEdge {
  source: AgentId;
  target: AgentId;
}

// ---- 予定（Spec 07） ----------------------------------------------------------

/** 曜日。Rust 側 `schedule::Weekday` と同じ表記。 */
export type Weekday = "mon" | "tue" | "wed" | "thu" | "fri" | "sat" | "sun";

/**
 * 再現規則。`kind` による判別共用体。
 *
 * cron 式は採らない（読めない人には一切読めず、UI も自由入力欄にしかならない）。
 * 要望の 2 例（毎週 X 曜 hh:mm / 定期的に）が言い切れる最小の構造。
 */
export type Recurrence =
  | { kind: "interval"; everyMinutes: number }
  | { kind: "daily"; hour: number; minute: number }
  | { kind: "weekly"; weekday: Weekday; hour: number; minute: number }
  /** 1 回きり（Spec 92）。`atMs` は UTC の epoch ミリ秒。過ぎていれば次の見回りで 1 回だけ発火する。 */
  | { kind: "once"; atMs: number };

/**
 * 配送の前に走らせる判定（Spec 28）。**LLM を通さない。**
 *
 * 判定は stdout の 1 行目（トリム後）と `expect` の完全一致だけ。
 * **exit code は判定に使わない** — 監視の慣習は異常を非 0 で表すため
 * （`echo CHANGED; exit 1` が発火しないと主戦場で永遠に沈黙する）。
 */
export interface ScheduleProbe {
  /** 実行ファイル名またはパス。空は保存時に拒否される。 */
  command: string;
  /** 引数の配列。**順序は意味を持つ**（承認鍵にもそのまま入る）。 */
  args: string[];
  /** stdout の 1 行目と完全一致させる合図。空は保存時に拒否される。 */
  expect: string;
  /** 打ち切りまでの秒数（既定 60・上限 3600）。 */
  timeoutSecs: number;
  /** 作業フォルダ（絶対パス）。null なら workspace。 */
  cwd: string | null;
}

/** 配送をどの会話へ積むか（Spec 28）。 */
export type SessionMode = "continue" | "fresh";

/** 前判定 1 回の結末（Spec 28 D8）。 */
export type ProbeOutcome = "match" | "no_match" | "error" | "timeout" | "unapproved";

/**
 * 直近 1 回の判定の結末（Spec 28 D8）。
 *
 * **プロセス寿命**（再起動で消える）。`schedules.json` へは書かない —
 * 機械が書く欄を人が編集するファイルへ増やすと衝突面が広がる。
 * 再起動後の診断は `fuseforks.log` の `schedule probe:` 行が担う。
 */
export interface ProbeReport {
  outcome: ProbeOutcome;
  /** 失敗理由。**値を持つのは `outcome === "error"` のときだけ**（他は `-`）。 */
  reason: string;
  atMs: number;
}

/**
 * 予定を作るときの追加の指定（Spec 28）。
 *
 * **既定値の欄はワイヤに現れない**（Rust 側が `skip_serializing_if` で落とす）。
 * 受け取り側は「欄が無い = 既定」として読むこと — 前判定を持たない既存の予定を
 * 読んで保存し直してもファイルが 1 バイトも変わらない、を成立させている。
 */
/**
 * 予定の後判定（Spec 46）— 検収の probe と、通るまでの再依頼。
 *
 * 判定部は前判定と同じ欄（Rust 側が `serde(flatten)` で平坦化する）。
 * `maxAttempts` がこの中に住むのは、後判定なしのとき意味を持たない欄を
 * 構造で締め出すため。
 */
export interface Acceptance extends ScheduleProbe {
  /** 再依頼を含めた総試行回数。既定 2・範囲 1..=5。 */
  maxAttempts: number;
}

export interface ScheduleOptions {
  probe?: ScheduleProbe | null;
  sessionMode?: SessionMode;
  summarizeAfter?: boolean;
  /** 因果の完了後に走らせる検収（Spec 46）。 */
  acceptance?: Acceptance | null;
  /** この予定の因果では計画の確認を開けない（Spec 53）。 */
  autoApprovePlans?: boolean;
  /**
   * 結び付ける目標（Spec 92）。**編集でも必ず送る** — コアは追加指定を丸ごと差し替えるので、
   * 送らないと保存のたびに目標から外れる。
   */
  goalId?: string | null;
}

/**
 * 予定一覧の 1 行。`nextDueMs` と `recurrenceLabel` はコア側で算出される —
 * フロントはカレンダー計算を持たない（真実が 2 箇所できる）。
 */
export interface ScheduleView {
  id: string;
  to: AgentId;
  message: string;
  recurrence: Recurrence;
  createdAtMs: number;
  /** 直近に「消化した」予定時刻。発火時刻ではない。 */
  lastConsumedDueMs: number | null;
  /** 偽なら発火も消化もしない（設定を消さずに一時停止する欄）。 */
  enabled: boolean;
  /** 前判定（Spec 28）。既定（無し）ならワイヤに現れない。 */
  probe?: ScheduleProbe | null;
  /** 配送先の会話。既定（continue）ならワイヤに現れない。 */
  sessionMode?: SessionMode;
  /** 因果の完了後に参加した個体を要約するか。既定（偽）ならワイヤに現れない。 */
  summarizeAfter?: boolean;
  /**
   * この予定の因果では計画の確認を開けない（Spec 53）。既定（偽）ならワイヤに現れない。
   */
  autoApprovePlans?: boolean;
  /** 次回の発火予定時刻（epoch ミリ秒）。求まらなければ null。 */
  nextDueMs: number | null;
  /** 再現規則の日本語表記（「毎週 木曜 17:00」）。配送本文の由来と同じ関数。 */
  recurrenceLabel: string;
  /**
   * 前判定がこの端末で承認済みか（Spec 28）。**前判定が無ければ常に真**。
   *
   * 偽の行は発火しても実行されない（`unapproved` で消化される）。
   * **画面はここを見て承認の導線を出す** — 出さないと「動かないが理由が
   * 分からない」になる。
   */
  probeApproved: boolean;
  /** 直近 1 回の判定（Spec 28 D8）。まだ 1 度も走っていなければ null。 */
  lastProbe: ProbeReport | null;
  /** 後判定（Spec 46）。既定（無し）ならワイヤに現れない。 */
  acceptance?: Acceptance | null;
  /** 後判定がこの端末で承認済みか（Spec 46）。**後判定が無ければ常に真**。 */
  acceptanceApproved: boolean;
  /** 直近 1 回の検収（Spec 46）。器も寿命も `lastProbe` と同じ。 */
  lastAcceptance: ProbeReport | null;
  /** 結び付いた目標（Spec 92）。無ければワイヤに現れない。 */
  goalId?: string | null;
  /** 済みの 1 回きりの予定か（Spec 92）。消化の記録で決まり、`enabled` とは別。 */
  done: boolean;
}

// ---- 目標（Spec 92） ---------------------------------------------------------------

/** 目標の状態（閉じた 4 つ）。Rust 側 `goal::GoalStatus` と同じ形。 */
export type GoalStatus =
  | { kind: "active" }
  | { kind: "paused" }
  | { kind: "achieved"; by: "check" | "user" }
  | { kind: "stopped"; reason: "budget" | "deadline" | "user" };

/** 担当が出した「次の 1 回」の提案。利用者が承認して初めて 1 回きりの予定になる。 */
export interface GoalProposal {
  atMs: number;
  message: string;
  proposedAtMs: number;
}

/** 目標を作る・直すときに利用者が決める欄（作成と編集が同じ器）。 */
export interface GoalDraft {
  title: string;
  objective: string;
  owner: AgentId;
  /** 累計の天井（実効トークン）。null = 天井なし。 */
  tokenCeiling: number | null;
  /** 期限（UTC の epoch ミリ秒）。 */
  deadlineMs: number | null;
  /** 完了の検査。前判定と同じ欄。 */
  doneCheck: ScheduleProbe | null;
}

/**
 * 目標の一覧の 1 行。目標そのもの（`goals.json` の形）+ 画面が要る今の状態。
 * **既定の欄はワイヤに現れない**（`tokenCeiling` / `deadlineMs` / `doneCheck` / `pendingProposal` /
 * `proposalsReplaced`）— 無い欄は「無し」「0」として読む。
 */
export interface GoalView {
  id: string;
  title: string;
  objective: string;
  owner: AgentId;
  status: GoalStatus;
  tokenCeiling?: number | null;
  /** これまでの累計（実効トークン）。 */
  spent: number;
  deadlineMs?: number | null;
  doneCheck?: ScheduleProbe | null;
  pendingProposal?: GoalProposal | null;
  /** 承認も却下もされないまま、新しい提案に置き換えられた数。 */
  proposalsReplaced?: number;
  createdAtMs: number;
  /** 走っている発火が残りから取り置いている実効トークン。 */
  reserved: number;
  /** 担当の個体が村に居るか。 */
  ownerExists: boolean;
  /** 完了の検査がこの端末で承認済みか（検査が無ければ常に真）。 */
  doneCheckApproved: boolean;
  /** 完了の検査の直近 1 回の結末（プロセス寿命）。 */
  lastCheck: ProbeReport | null;
  /** メモの字数（上限 20,000）。 */
  memoChars: number;
  /** 「メモがいっぱい」で担当の追記を断ったままか。 */
  memoFull: boolean;
  /** 結び付いた予定の数。 */
  boundSchedules: number;
}

/** 最初の 1 回（Spec 93）。時刻ではなく「承認してから何分後か」。 */
export interface GoalFirstRun {
  afterMinutes: number;
  message: string;
}

/** 承認を待っている目標の案（Spec 93）。コアの `GoalSuggestionView` と同じ形。1 体につき 1 件。 */
export interface GoalSuggestionView {
  /** 記録のたびに新しい。置き換わると変わるので、古い画面からの操作は断られる。 */
  id: string;
  /** 提案した個体（素の承認では担当になる）。 */
  agentId: AgentId;
  title: string;
  objective: string;
  doneWhen: string;
  deadlineMs?: number | null;
  firstRun?: GoalFirstRun | null;
  sessionId: string;
  suggestedAtMs: number;
  /** この案が置き換えてきた数。 */
  replaced: number;
  ownerExists: boolean;
  /** 承認したときの目的（終わりの条件をつないだ後）。 */
  fullObjective: string;
}

/** 直して承認するときに利用者が決めた中身。コアは案の値と混ぜない。 */
export interface EditedGoalSuggestion {
  draft: GoalDraft;
  firstRun: GoalFirstRun | null;
}

/** 利用者に知らせる出来事（`goalChanged` の `notice`）。Rust 側 `goal::GoalNotice` と同じ綴り。 */
export type GoalNotice =
  | "proposed"
  | "memo_full"
  | "achieved"
  | "stopped_budget"
  | "stopped_deadline";

/** 利用者が目標の状態を変える操作（`set_goal_status`）。 */
export type GoalAction = "pause" | "resume" | "achieve" | "stop";

/**
 * 曜日の辞書キー。表示は `$t(WEEKDAY_LABEL_KEYS[w])` で引く（Spec 13 P3）。
 * 日本語の語彙は Rust 側 `Weekday::label_ja` と同じ。
 */
export const WEEKDAY_LABEL_KEYS: Record<Weekday, string> = {
  mon: "labels.weekday.mon",
  tue: "labels.weekday.tue",
  wed: "labels.weekday.wed",
  thu: "labels.weekday.thu",
  fri: "labels.weekday.fri",
  sat: "labels.weekday.sat",
  sun: "labels.weekday.sun",
};

/**
 * plan の 1 タスクの解決分類（Spec 08 — 波ペイン）。
 *
 * 文言 parse では取らない — コアが型で刻んだ値がそのまま届く。
 * セル色の対応は data_contract.yaml の PlanTaskState が正。
 */
export type PlanTaskState =
  | "running"
  | "answered"
  | "handed_off"
  | "undeliverable"
  | "no_answer"
  | "timed_out"
  /** 人が止めさせた（Spec 10）。失敗ではない — セル色も失敗色にしない。 */
  | "interrupted"
  /** トークン予算の天井が止めた（Spec 11）。資源の事実なので色は失敗系。 */
  | "budget_exhausted"
  /** `run` の承認待ちで止まった（Spec 72）。次の手は人なので色は注意色（失敗ではない）。 */
  | "approval_pending";

/** `planWaveStarted` が運ぶタスクの告知形（開始時点で確定している 2 欄だけ）。 */
export interface PlanTaskAnnounced {
  to: AgentId;
  msgChars: number;
}

/**
 * 波レベルの状態（Spec 43）。セルの分類（`PlanTaskState`）とは別の軸 —
 * あちらは配送されたタスクの結末、こちらは波そのものの段。
 */
export type PlanWaveState = "pending" | "dispatched" | "discarded";

/** 波の 1 タスクの記録。同一性は `(planId, to)`（同一宛先の重複は静的な不正）。 */
export interface PlanTaskRecord {
  to: AgentId;
  state: PlanTaskState;
  /** 配送からこのタスクの解決まで。相手のキュー待ちを含む（並列なのは配送）。 */
  elapsedMs: number | null;
  msgChars: number;
  /**
   * 依頼本文。**波が `pending` の間だけ**埋まる（編集 UI が読む提案の真実 —
   * Spec 43 D4）。dispatch / discard で落ちる。ワイヤは欄ごと省略されるので任意。
   */
  message?: string;
}

/** `dispatchPlanWave` が受けるタスクの入力形（plan ツールの引数と同じ 2 欄）。 */
export interface PlanTaskInput {
  to: AgentId;
  message: string;
}

/** plan 1 波の実行記録。所有者はコアの in-memory（リング上限 50・プロセス寿命）。 */
export interface PlanWaveRecord {
  /** プロセス内で単調増加。1 始まり・0 は予約。 */
  planId: number;
  /** 進行役。 */
  agentId: AgentId;
  /** ターン内連番（ターンを跨いで重複する。同定は planId の仕事）。 */
  wave: number;
  /** 波レベルの状態（Spec 43）。旧レコードは欄が無く `dispatched` 扱い。 */
  state: PlanWaveState;
  startedAtMs: number;
  /** 入力順（束ねと同じ。解決順ではない）。 */
  tasks: PlanTaskRecord[];
  /** 波の完了時に埋まる。 */
  bundleChars: number | null;
  /** 波全体の所要（= キュー待ち込みの最遅 1 体分）。波の完了時に埋まる。 */
  elapsedMs: number | null;
  /**
   * 波を撒いた・提示した会話（Spec 75 凍結 6）。作業状況タブは開いている会話以外の波に
   * 「別の会話」と出す。保存先の無い村と、欄の無い旧い記録では `null` / 欠落。
   */
  sessionId?: string | null;
  /** 撒いた・提示したターンの図の根（Spec 88 凍結 6）。盤がこれで依頼の列に重ねる。 */
  rootId?: string | null;
  /** 撒いた・提示したターンの id（同上）。 */
  turnId?: string | null;
}

/** 保存された会話 1 本の表題と系譜（Spec 12）。 */
export interface SessionMeta {
  /**
   * 最初の依頼（利用者・予定・外部クライアント）の先頭 30 字から自動生成される。利用者が書き換えられる（Spec 79 D3・
   * `renameSession`）。手で付けた名前か自動の表題かは区別しない。
   */
  title: string;
  createdAt: number;
  /** 一覧の並びと「最新」の判定はこれで行う（ID の辞書順に依存させない）。 */
  updatedAt: number;
  /** 分岐で生まれたときだけ入る。 */
  parentId?: string;
  /** 分岐した地点の seq（**この seq を含む**）。分岐で生まれたときだけ入る。 */
  forkedAtSeq?: number;
  /**
   * 全種別のレコード数（1 往復でおよそ 4 件増える）。画面には出さない — 発話の数は
   * {@link SessionMeta.messageCount}（Spec 79 D4）。
   */
  recordCount: number;
  /**
   * 参加したサーヴァント（初めて現れた順。Spec 79 D4）。**欠けている = まだ数えていない**
   * （旧版の会話。起動の直後にコアが埋める）。空の配列 = 数えて 0 体。
   */
  participants?: AgentId[];
  /** System 以外の発話の数（Spec 79 D4）。欠けている = まだ数えていない（画面は「—」）。 */
  messageCount?: number;
}

/** 会話一覧の 1 行。 */
export interface SessionSummary {
  id: string;
  meta: SessionMeta;
}

/**
 * 分岐できる地点（Spec 12）。候補は**ユーザー発話だけ**で、
 * **先頭の発話は含まない**（その手前は空の会話＝新規チャットと同じになるため）。
 *
 * 切るのはその発話の**直前**。依頼そのものは複製先に残さず、{@link ForkPoint.text}
 * を入力欄へ差し戻して書き換えてもらう — 依頼を含めて複製すると、返事の付かない
 * 依頼が宙に浮いたまま残る（返事はその発話より後に書かれるため）。
 */
export interface ForkPoint {
  /** `forkSession(id, atSeq)` へそのまま渡す（= この依頼を出す直前の状態）。 */
  atSeq: number;
  /** 一覧に出す 1 行（60 字・改行は空白へ潰してある）。 */
  preview: string;
  /** 入力欄へ差し戻す**原文**（改行込み・切り詰めなし）。 */
  text: string;
  /** この依頼の宛先。差し戻した文面を別のサーヴァントへ送らないために持つ。 */
  to?: AgentId;
  tsMs: number;
}

// ---- 統計（Spec 39）— stats_contract のミラー ------------------------------------

/**
 * ターンの終わり方（`Record::Turn.stop`）。閉じた列挙 8 値。`repeat` は止めたツール名、
 * `failed` はエラーのコードを持つ。`approval_pending` は Spec 72（`run` の承認待ちで閉じた —
 * 払ったが答えが無いので統計の色は失敗側。作業状況のセルの注意色とは別の分類）。
 */
export type TurnStop =
  | { kind: "completed" }
  | { kind: "repeat"; tool: string }
  | { kind: "tool_limit" }
  | { kind: "failed"; code: string }
  | { kind: "interrupted" }
  | { kind: "budget_exhausted" }
  | { kind: "reserve_short" }
  | { kind: "approval_pending" };

// ---- 因果のタイムライン（Spec 80）— causal_timeline_contract のミラー ---------------------

/** ターンがどう渡ってきたか（閉じた列挙 9 値）。 */
export type TurnVia =
  | "root"
  | "ask"
  | "plan"
  | "verify"
  | "judge"
  | "handoff"
  | "bundle"
  | "resume"
  | "redeliver";

/** ツール 1 本の終わり方（閉じた列挙 4 値）。 */
export type ToolSpanState = "ok" | "failed" | "blocked" | "approval_pending";

/** ターンの中のツール 1 本の区間。**引数・本文・理由は持たない。** */
export interface ToolSpan {
  name: string;
  round: number;
  /** ターン開始からの経過（ms）。 */
  startMs: number;
  elapsedMs: number;
  state: ToolSpanState;
  /** この呼び出しが生んだ子のターンの id（= 子の受信の `AgentMessage.id`）。 */
  children: string[];
}

/**
 * ターン 1 本の記録（`Record::Turn`）。Spec 80 の 7 欄は旧い記録では省略される
 * （省略 = 記録していない）。
 */
export interface TurnRecord {
  agentId: AgentId;
  tsMs: number;
  hop: number;
  rounds: number;
  waves: number;
  stop: TurnStop;
  prompt: number;
  cached: number;
  completion: number;
  reasoning: number;
  cacheWrite: number;
  cacheWrite1h: number;
  model: string;
  backend: string;
  elapsedMs: number;
  messageId?: string;
  rootId?: string;
  parentId?: string;
  via?: TurnVia;
  planWave?: number;
  tools: ToolSpan[];
  toolsDropped: number;
}

// ---- 作業状況の盤（Spec 88）— activity_contract のミラー ----------------------------------

/** 依頼の出どころ。 */
export type ActivityOrigin = "user" | "schedule" | "external";

/** 依頼の中のターン 1 本。**走っている間は `stop` と `elapsedMs` が `null`**。 */
export interface ActivityTurn {
  turnId: string;
  /** 生んだターン。根では `null`。 */
  parentId: string | null;
  agentId: AgentId;
  via: TurnVia;
  planWave: number | null;
  startedAtMs: number;
  elapsedMs: number | null;
  stop: TurnStop | null;
  handedTo: AgentId[];
}

/** 1 つの依頼（IPC `list_activity`。古い順・走っている依頼も含む）。 */
export interface ActivityRequest {
  rootId: string;
  sessionId: string | null;
  /** 根のターンを知らないとき（押し出した依頼に続きが始まった）は `null`。`label` も同じ。 */
  origin: ActivityOrigin | null;
  /** 依頼文の 1 行目の先頭 40 字。 */
  label: string | null;
  startedAtMs: number;
  turns: ActivityTurn[];
}

/** `activityChanged` の中身。依頼の欄と、変わったターン 1 本。 */
export type ActivityChange = Omit<ActivityRequest, "turns"> & { turn: ActivityTurn };

/** 図の 1 行（IPC `causal_timeline`）。表示名と金額は今の村と単価表から添えたもの。 */
export interface TimelineRowView {
  turn: TurnRecord;
  depth: number;
  /** 親が見つからない・輪の中にしか居ないので根の直下に置いた。 */
  orphan: boolean;
  displayName: string;
  effective: number;
  /** およその金額（USD）。単価の無いモデルは `null`。 */
  costUsd: number | null;
}

/** 1 依頼の因果の図。 */
export interface TimelineView {
  rootId: string;
  rows: TimelineRowView[];
}

/** 会話の中の図の根 1 つ（IPC `causal_roots`）。`messageId` は会話ペインの根の発話の id。 */
export interface CausalRoot {
  messageId: string;
  tsMs: number;
  turns: number;
  effective: number;
}

/** 集計の範囲。閉じた列挙 2 値。 */
export type StatsScope =
  | { kind: "session"; sessionId: string }
  | { kind: "all"; period?: StatsPeriod };

/**
 * 期間（Spec 42）。**半開 `[sinceMs, untilMs)`** をターンの開始時刻で切る。
 * **`all` にだけ載る** — 会話は会話そのものが境界。境界の計算は `lib/statsPeriod.ts`
 * （締め日 + 締め月 → ローカル時刻 → epoch ms）で、コアは 2 数だけ受ける。
 */
export interface StatsPeriod {
  sinceMs: number;
  untilMs: number;
}

/** 使用量の 1 切片（村全体 / 個体別で同じ形）。実効は `budget.rs` の 1 実装。 */
export interface StatsSlice {
  turns: number;
  /** 払ったが答えが無かったターン（`is_failure`）。 */
  failed: number;
  prompt: number;
  cached: number;
  completion: number;
  /** `completion` の内数。 */
  reasoning: number;
  /**
   * `prompt` の内数。キャッシュへ**書き込んだ**ぶん（Spec 40）。
   *
   * 素の新規入力は `prompt - cached - cacheWrite`。実測ではこれが 1 ラウンド
   * あたり数トークンで、**「未キャッシュ」の実体はほぼ全部が書き込み**だった。
   *
   * **`effective` には 1.0× で入っている。** 実際の課金は 1.25〜2.0× なので、
   * **金額が要るならこの生の数へ外部の単価表を当てる。**
   *
   * **この版より前の会話では 0**（記録していなかった。「書き込みが無かった」ではない）。
   */
  cacheWrite: number;
  /** `cacheWrite` のうち 1 時間 TTL のぶん（部分集合）。OpenAI 形では常に 0。 */
  cacheWrite1h: number;
  /** 実効トークン（Spec 11 の重み）。**通貨ではない。** */
  effective: number;
  /** `prompt > 0 ? cached / prompt : 0`。 */
  cacheRate: number;
  /** `(prompt + completion) > 0 ? completion / (prompt + completion) : 0`。 */
  outputShare: number;
  avgElapsedMs: number;
  avgTokensPerTurn: number;
}

/**
 * **(個体, モデル)** 別の 1 行（Slice を平坦に持つ）。
 *
 * `agentId` は**一意ではない** — モデルを切り替えた個体は行が増える。表示の鍵には
 * `agentId` + `model` を使うこと。
 */
export interface AgentStats extends StatsSlice {
  agentId: AgentId;
  model: string;
}

/** 終わり方の内訳の 1 行。`failed` は CODE ごとに分かれる。 */
export interface StopCount {
  stop: TurnStop["kind"];
  code?: string;
  count: number;
}

/** 時系列の 1 点（ターン 1 本）。 */
export interface SeriesPoint {
  tsMs: number;
  agentId: AgentId;
  effective: number;
  prompt: number;
  completion: number;
  stop: TurnStop;
}

/** 時系列（`session` スコープだけ）。末尾 500 件・落とした件数は `dropped`。 */
export interface StatsSeries {
  points: SeriesPoint[];
  dropped: number;
}

/** 会話ごとの合計。`forkedFrom` はセッションの属性（分岐元）。 */
export interface SessionStats {
  sessionId: string;
  title: string;
  forkedFrom?: string;
  turns: number;
  effective: number;
}

/** 集計の結果（IPC `session_stats` の戻り）。 */
export interface StatsReport {
  scope: StatsScope;
  scopeMeta: {
    /**
     * スコープ内で最初のターンの開始時刻。**`null` なら記録が無い**（この版より前の
     * 会話）— 0 の表を出さず「記録はこの版から」と言う（D6）。
     */
    recordedSince: number | null;
    /**
     * **`all` のときだけ**: 期間に関わらず村で最初のターンの開始時刻（◀ の下限。Spec 42）。
     * `session` では `null`、ターンが 1 件も無い村も `null`。
     */
    oldestMs: number | null;
    /**
     * `session` では 1 件、`all` では会話ごとの合計表。
     * **`all` で期間があるときは `turns > 0` の会話だけ**（Spec 42 D4）。
     */
    sessions: SessionStats[];
  };
  totals: StatsSlice;
  /** 実効の多い順。 */
  byAgent: AgentStats[];
  /** 件数の多い順。 */
  byStop: StopCount[];
  /** `session` のみ。`all` では `null`。 */
  series: StatsSeries | null;
  /**
   * おおよその金額（Spec 41）。**単価が 1 行も引けなければ `null`** —
   * 画面は金額の塊ごと出さない（0 と書かない）。
   */
  cost: CostSummary | null;
  /**
   * AI 下書き補助の使用量（Spec 63 D10）。**`totals` はターンだけ**で、ここは別に出る。
   * `turns` は LLM 呼び出しの回数。金額（`cost`）には両方が入っている。
   */
  assist: AssistStatsReport;
  /** 次の候補の使用量（Spec 90）。扱いは `assist` と同じ（`totals` に入らず、金額には入る）。 */
  nextSteps: AssistStatsReport;
  /**
   * スコープの中で、払いを見積もった呼び出しの数（Spec 91）。途中で止めた呼び出しは応答が無いので、
   * 入力を見積もって `totals` に入れてある（出力は 0）。旧い版のコアは返さない。
   */
  estimatedCalls?: number;
}

/** 次の候補の直近の結末（`next_steps::NextStepsStatus`。Spec 90 D8）。 */
export interface NextStepsStatus {
  tsMs: number;
  outcome: "offered" | "none" | "stale" | "failed";
  /** `failed` のときの理由。 */
  error: ErrorPayload | null;
}

/** ターンではない呼び出し（AI 下書き補助・次の候補）の 1 行（モデル別）。 */
export interface AssistStats extends StatsSlice {
  model: string;
  templateId: ModelTemplateId;
}

export interface AssistStatsReport {
  rows: AssistStats[];
  total: StatsSlice;
}

/** 村の黒板の付箋 1 枚（work_dir の `blackboard/` 直下。読み取り専用の投影）。 */
export interface BlackboardNote {
  /** 由来の work_dir（実パス）。複数の work_dir が混在するときの区別用。 */
  dir: string;
  /**
   * 仕事の状態 = `blackboard/` 直下のフォルダ名そのもの（Spec 54）。無ければ直下の
   * 平置き（「状態なし」）。コアは欄ごと省くので `undefined` で来る。3 値かどうかは
   * 画面（`lib/blackboardLanes.ts`）が見る。
   */
  state?: string;
  /**
   * ファイル名（フォルダを含めない。前半は持ち主の `agent_id` — Spec 55）。コアの並びは
   * 直下 → `state` の文字列順 → 名前順で、**画面の列順とは別**（列順はフロントが持つ）。
   */
  name: string;
  content: string;
  /** 最終更新時刻（epoch ms）。取得できない環境では 0。 */
  modifiedMs: number;
}

/** 中央下段ペインのタブ。状態は App.vue が持つ。 */
export type BottomTab = "blackboard" | "waves";

/**
 * 画面の表示言語（Spec 13 / Spec 74）。Rust 側 `world::DisplayLanguage` の serde 値と一致させる。
 * 選択肢は 3 つ — 「自動」は無く、初回起動時に OS から確定して保存される。
 * **简体中文の村のモデルへの指示は英語**（コアの声は Rust 側の `voice()` が決める。画面は知らなくてよい）。
 * 名前を Rust と揃えたのは、将来コアに中国語を入れる日に「言語」が 2 つある状態を作らないため。
 */
export type DisplayLanguage = "ja" | "en" | "zh-Hans";

/**
 * コマンドの承認モード（Spec 61）。Rust 側 `command::RunApproval` の serde 値と一致させる。
 * 変わるのは `allow` にも `deny` にも無い呼び出しの扱いだけ（禁止は常に禁止）。
 */
export type RunApproval = "required" | "auto_approve" | "no_approval";

/**
 * ツール呼び出しの理由の状態（Spec 27）。Rust 側 `tool_reason::ReasonState` の写し。
 *
 * **`string | null` にしない。** 空欄が 3 種類あり、`null` では区別できない —
 * **フロントには「このツールは理由を持てるはずか」を知る手段が原理的に無い**
 * （`wants_reason` はコアにしかなく、MCP 接続は動的）。**推測せず `kind` で分岐する。**
 */
export type ReasonState =
  /** モデルが書いた。トリム済みで、超過していれば切り詰め済み。 */
  | { kind: "written"; text: string }
  /** 尋ねたが書かなかった。画面には「理由なし」。 */
  | { kind: "omitted" }
  /** 外部（MCP）のスキーマなので尋ねていない。画面には「外部ツール」。 */
  | { kind: "unsupported" }
  /**
   * この村の判断で対象外にしているツール（`ask` / `handoff` / `plan` /
   * `room_log`）。**画面には理由の行を出さない。**
   *
   * `unsupported` と分けるのは**ラベルが嘘になる**ため —
   * `ask_agent_3` に「外部ツール」と出すのは誤り。
   */
  | { kind: "excluded" };

/**
 * ツール呼び出し 1 件の中身（Spec 57）。Rust 側 `tool_calls::ToolCallDetail` の写し。
 *
 * コアのメモリにだけ在り、ログにも `sessions.redb` にも書き出しにも残らない。
 * ワイヤ形は `ipc_contract.rs` の `tool_call_detail_wire_is_frozen` が凍結している。
 */
export interface ToolCallDetail {
  callId: number;
  /**
   * モデルが送った引数。**形は `argsTruncated` だけで決まる** — 偽なら JSON 値
   * そのまま、真なら詰めた形の文字列の先頭（途中で切った JSON は parse できない）。
   * **`typeof` で推測せず、旗で分岐する**（引数そのものが文字列の JSON 値でありうる）。
   */
  args: unknown;
  /** 引数の**元の**字数。詰めた形で数える = `tool:` 行の `args_chars` と同じ。 */
  argsChars: number;
  argsTruncated: boolean;
  /** モデルへ返した本文（切った後）。 */
  body: string;
  /** 本文の**元の**字数。 */
  bodyChars: number;
  bodyTruncated: boolean;
}

/** コア層から押し出される状態変化。`type` による判別共用体。 */
export type CoreEvent =
  | { type: "agentStatusChanged"; agentId: AgentId; status: AgentStatus }
  | {
      type: "agentStatsUpdated";
      agentId: AgentId;
      uptimeSecs: number;
      totalTokens: number;
      /** キャッシュ率の分母・分子。合計だけだと率が refreshAll 頼みになり、
          再起動後の会話で欄ごと消える（failures.md #33 の経路版）。 */
      promptTokens: number;
      cachedTokens: number;
      /** 直近の呼び出しの入力（Spec 49。輪の分子）。乗せないと更新が refreshAll 頼み。 */
      lastPromptTokens: number | null;
    }
  | { type: "messageSent"; message: AgentMessage }
  | { type: "topologyChanged" }
  | { type: "agentFailed"; agentId: AgentId; error: ErrorPayload }
  | {
      type: "backendDegraded";
      modelTemplateId: ModelTemplateId;
      reason: string;
    }
  /**
   * `sessionId` はそのターンの根の会話（Spec 75 凍結 10。保存先の無い村では `"-"`）。
   * `typing` は個体の単位のまま持ち、入力中のバブルだけを開いている会話で絞る。
   */
  | { type: "agentTyping"; agentId: AgentId; active: boolean; sessionId: string }
  | { type: "conversationCleared" }
  /**
   * **開いていない会話**へ発話が書かれた（Spec 75 凍結 2・10）。本文は運ばない — 開くと
   * `sessionSwitched` → `listMessages` で読む。受け手は会話一覧の引き直しと、送り手が
   * サーヴァントのときの知らせ（トーストと「開く」）。
   */
  /** `to`（2026-12-07 加算）は OS の通知が利用者宛ての答えだけで鳴るため。 */
  | { type: "sessionUpdated"; sessionId: string; from: Endpoint; to: Endpoint }
  /**
   * 処理中のターンが、利用者の発話を次の周の入力へ取り込んだ（Spec 84・`steering_contract` 凍結 10）。
   * 取り込んだ周に 1 通。発話そのものは届いた時点の `messageSent` が運んでいる。受け手は会話ペインの印
   * （`lib/steerMark.ts`。メモリだけ）。取り込まれずに次のターンになった発話では出ない。
   * ワイヤ形は `ipc_contract.rs` の `message_steered_event_wire_is_frozen` が留める。
   */
  /**
   * 利用者へ返した答えに、次の頼み方の候補ができた（Spec 90）。**候補の文を運ぶのはこの 1 通だけ**で、
   * 引き直す口は無い。受け取る規則は `lib/nextSteps.ts`。
   */
  | { type: "nextStepsOffered"; sessionId: string; messageId: string; agentId: AgentId; items: string[] }
  | { type: "assistProgress"; skill: string; round: number; path: string | null }
  | { type: "messageSteered"; agentId: AgentId; sessionId: string; messageIds: string[]; round: number }
  /**
   * 開いている会話が変わった（Spec 12）。**加算的変更** —
   * `conversationCleared` の意味は「会話ペインを空にせよ」のまま変えない。
   * 新規チャット・resume・fork・continueLatest のすべてがこの順
   * （`conversationCleared` → `sessionSwitched`）で 2 本出る。
   */
  | { type: "sessionSwitched"; sessionId: string }
  /**
   * ターンの使用量が `Record::Turn` として保存された（Spec 39。4 出口すべて）。
   * **id だけ・数字を運ばない** — 数字は `session_stats` が集計から出す 1 経路。
   * 受け手は統計画面だけで、開いていない間は読み捨てる。**加算的変更**。
   */
  | { type: "turnRecorded"; agentId: AgentId; sessionId: string }
  | {
      type: "toolInvoked";
      agentId: AgentId;
      tool: string;
      /**
       * **返り値が `Ok` だったか。副作用が成功したかではない。**
       *
       * 同梱ツールは失敗を `Err` ではなく `Ok(<エラー文>)` で返すので、
       * **`ok=true` のまま失敗している行が常態**。表示も「成功 / 失敗」と
       * 書かない（Spec 27 D11）。
       */
      ok: boolean;
      reason: ReasonState;
      /**
       * この呼び出しの中身を引く鍵（Spec 57）。1 始まり・単調増加・プロセス寿命。
       *
       * **引数と結果の本文はこのイベントに載らない** — 行を開いたときに
       * `get_tool_call` で引く。発行より前にコアのリングへ記録してあるので、
       * 受けた時点で必ず引ける。引けなくなるのは押し出し（500 件）と
       * 会話の切り替えの後だけ。
       */
      callId: number;
      /** この呼び出しが走った周回（1 始まり。ログの `tool:` 行の `round=` と同じ。2026-10-15）。 */
      round: number;
      /** そのターンの根の会話（Spec 75 凍結 10。保存先の無い村では `"-"`）。会話ペインは
          開いている会話の行だけ積む。 */
      sessionId: string;
    }
  | { type: "toolLimitReached"; agentId: AgentId; maxIterations: number }
  /** 同じツール呼び出しの繰り返しを検出して実行せずに打ち切った
      （failures.md #41 の処方 1）。上限到達とは別の打ち切りで、直し方も違う。 */
  | { type: "toolRepeatBlocked"; agentId: AgentId; tool: string; repeats: number }
  | { type: "hopLimitReached"; agentId: AgentId; maxHops: number }
  // Spec 08（波ペイン）。順序保証は per planId のみ（Started → Resolved* → Finished）。
  | {
      type: "planWaveStarted";
      planId: number;
      agentId: AgentId;
      wave: number;
      tasks: PlanTaskAnnounced[];
      startedAtMs: number;
      /** 波の会話（Spec 75 凍結 6。保存先の無い村では `"-"`）。 */
      sessionId: string;
      /** 撒いたターン（Spec 88 凍結 6）。 */
      rootId: string | null;
      turnId: string | null;
    }
  | {
      type: "planTaskResolved";
      planId: number;
      to: AgentId;
      state: PlanTaskState;
      elapsedMs: number;
    }
  | {
      type: "planWaveFinished";
      planId: number;
      bundleChars: number;
      elapsedMs: number;
    }
  // Spec 43（編集窓）。提案 → 承認（planWaveStarted）か破棄（planWaveDiscarded）。
  | {
      type: "planWaveProposed";
      planId: number;
      agentId: AgentId;
      wave: number;
      /** 提案されたタスク（入力順・本文つき — 編集 UI が読む提案の真実）。 */
      tasks: PlanTaskInput[];
      startedAtMs: number;
      /** 計画を提示した会話（Spec 75 凍結 6。保存先の無い村では `"-"`）。承認すると、配る先はこの会話。 */
      sessionId: string;
      /** 提示したターン（Spec 88 凍結 6）。 */
      rootId: string | null;
      turnId: string | null;
    }
  | { type: "planWaveDiscarded"; planId: number }
  /** 依頼の中のターンが始まった・終わった（Spec 88 — 作業状況の盤）。`(rootId, turnId)` で上書きする。 */
  | ({ type: "activityChanged" } & ActivityChange)
  /** 計画の確認を飛ばすスイッチが切り替わった（Spec 53 — ステータスバー）。 */
  | { type: "planReviewBypassChanged"; on: boolean }
  /** コマンドの承認モードが切り替わった（Spec 61 — ステータスバー）。 */
  | { type: "runApprovalChanged"; mode: RunApproval }
  /** `run` の承認待ちで止まった個体の印が変わった（Spec 72 D5）。立てる（真）と外す（偽）の
      両方で来る — 偽が来ないと「続けさせる」を押した直後も押せるまま残る。受け手は承認画面と帯
      （`refreshCommandRequests`）。印は `run.json` に無いので `toolInvoked` の経路では動かない。
      `sessionId` は印の会話（Spec 75 凍結 5。印は（個体, 会話）で持つ）。 */
  | { type: "approvalStopped"; agentId: AgentId; stopped: boolean; sessionId: string }
  /** 目標が変わった（Spec 92）。受け手は目標の一覧の取り直しと、`notice` があるときの OS の通知。
      本文（目的・メモ・提案の文）は運ばない。ワイヤ形はコアの `ipc_contract` が留める。 */
  | { type: "goalChanged"; goalId: string; title: string; owner: AgentId; notice: GoalNotice | null }
  /** 承認を待っている目標の案が変わった（Spec 93。記録・置き換え・承認・却下）。`notice` は新しく記録したときだけ。
      ワイヤ形はコアの `ipc_contract` が留める。 */
  | { type: "goalSuggestionsChanged"; agentId: AgentId; title: string; notice: "suggested" | null }
  /** 飛行中のターンが人の指示で打ち切られた（Spec 10）。飛行中の中断でだけ
      流れる（未着手封筒の畳みでは流れない）。受け手（トースト）は Phase 3。 */
  | { type: "turnInterrupted"; agentId: AgentId; turnSeq: number };

/** 設定ファイル種別と表示名の対応。Rust 側の実ファイル名と揃えてある。 */
/**
 * 判断待ちのコマンド要求 1 件（Spec 20）。`command.rs` の `PendingCommand` の写し。
 */
export interface PendingCommand {
  command: string;
  args: string[];
  /** 最初に要求された時刻。**畳んでも更新しない**（いつから欲しがっているかが消える）。 */
  firstRequestedAtMs: number;
  /** 要求された回数。 */
  count: number;
}

/**
 * 承認画面へ渡す 1 体分の投影（Spec 20）。`command.rs` の `CommandPolicyView` の写し。
 *
 * `broken` は `run.json` が読めなかったこと。**既定で埋めて「判断待ちゼロ」に
 * 見せない** — 壊れている事実が画面から消える。
 */
export interface CommandPolicyView {
  agentId: AgentId;
  name: string;
  pending: PendingCommand[];
  broken: boolean;
  /** 直近のターンが `run` の承認待ちで止まり、まだ続けさせていない（Spec 72 D5）。
      `run.json` に無い印（コアのメモリの写し。再起動で消える）。
      **開いている会話の印だけ**（Spec 75 凍結 5。他の会話の印は `stoppedElsewhere`）。
      真なら判断待ちが 0 件でも個体の節を残し、「続けさせる」を出す。 */
  stoppedForApproval: boolean;
  /** 開いていない会話でこの個体が承認待ちで止まっている、その会話の ID（Spec 75 凍結 5。ID 順）。
      画面は「別の会話（タイトル）で止まっています」の 1 行で出し、「続けさせる」は出さない
      （その会話を開くと出る）。欄の無い旧いコアでは欠落。 */
  stoppedElsewhere?: string[];
}

/** 承認・却下の結果（Spec 20）。`NotFound` は「もう一覧に無い」。 */
export type ApprovalOutcome = "applied" | "notFound";
export const CONFIG_FILE_LABELS: Record<ConfigFileKind, string> = {
  soul: "Soul.md",
  memory: "Memory.md",
  /** エージェント別 MCP。保存時に JSON 検証があり、壊れた内容は保存拒否される。 */
  mcp: "mcp.json",
  /**
   * エージェント別のコマンド許容規則（Spec 15 rev4）。同じく JSON 検証あり。
   *
   * **人と機械の両方が書く唯一の設定ファイル** — エージェントが `pending` を
   * 足すので、開きっぱなしにしていると画面の内容が古くなることがある。
   */
  run: "run.json",
};

/** 状態の辞書キー。表示は `$t(STATUS_LABEL_KEYS[s])` で引く（Spec 13 P3）。 */
export const STATUS_LABEL_KEYS: Record<AgentStatus, string> = {
  idle: "labels.status.idle",
  starting: "labels.status.starting",
  running: "labels.status.running",
  stopping: "labels.status.stopping",
  failed: "labels.status.failed",
};

/**
 * 未入力の設定ファイルに入れるひな型（Spec 15 rev4 で追加）。
 *
 * **空欄から書き始めさせない。** JSON の設定ファイルは「どの鍵が要るか」を
 * 知らないと 1 文字も書けない。**外殻だけを入れて中身は空**にするのは、
 * ひな型が既定値のふりをして意図しない設定を作らないため
 * （`allow` に例を入れると、消し忘れがそのまま許可になる）。
 */
export const CONFIG_FILE_TEMPLATES: Partial<Record<ConfigFileKind, string>> = {
  mcp: `{
  "mcpServers": {
  }
}
`,
  run: `{
  "version": 1,
  "allow": [],
  "deny": [],
  "pending": [],
  "timeoutSecs": 60
}
`,
};

// ---- スキル（Spec 83） ----------------------------------------------------------

/** スキルの前付けを読んだ結果（`skills::SkillMeta`）。 */
export interface SkillMeta {
  name: string;
  description: string;
  /** 真なら目録に出さず、`/名前` でだけ使える。 */
  disableModelInvocation: boolean;
  /** 書かれていたが、この村では効かない欄（`allowed-tools` / `context` / `agent`）。 */
  ignoredKeys: string[];
  /** 本文（前付けを除く）のコードポイント数。 */
  bodyChars: number;
}

/** 検査に落ちた理由（`skills::SkillProblem`。`skills_contract` 5）。 */
export type SkillProblem =
  | { kind: "missingFile" }
  | { kind: "unreadable"; message: string }
  | { kind: "noFrontmatter" }
  | { kind: "invalidYaml"; message: string }
  | { kind: "notAMapping" }
  | { kind: "nameMissing" }
  | { kind: "nameInvalid"; name: string }
  | { kind: "nameMismatch"; name: string; dir: string }
  | { kind: "descriptionMissing" }
  | { kind: "descriptionTooLong"; chars: number };

/** スキル 1 件（`skills::SkillEntry`）。`meta` と `problem` はどちらか一方だけが入る。 */
export interface SkillEntry {
  /** フォルダ名。 */
  name: string;
  /** フォルダの絶対パス（「フォルダを開く」用）。 */
  path: string;
  meta: SkillMeta | null;
  problem: SkillProblem | null;
}

/** スキルのフォルダの中のファイル 1 件（`skill_files::SkillFile`。Spec 85）。 */
export interface SkillFile {
  /** スキルのフォルダからの相対パス（区切りは `/`）。 */
  path: string;
  bytes: number;
}

/** スキルのフォルダの中のファイルの一覧（`skill_files::SkillFileList`）。 */
export interface SkillFileList {
  /** ルートの `SKILL.md` が先頭、残りは相対パスの文字列順。500 件まで。 */
  files: SkillFile[];
  /** ルートに `SKILL.md` が無い。 */
  skillMdMissing: boolean;
  /** 上限で切った。 */
  truncated: boolean;
  /** UTF-8 で表せない名前で落とした数。 */
  skipped: number;
}

/** 読んだ結果（`skill_files::SkillFileContent`）。開けない理由は型で来る。 */
export type SkillFileContent =
  | { kind: "text"; text: string; stamp: string }
  | { kind: "absent" }
  | { kind: "tooLarge"; bytes: number }
  | { kind: "notText" };

/** 保存のときに渡す「読んだときの状態」（`skill_files::SkillFileExpected`）。 */
export type SkillFileExpected = { kind: "stamp"; stamp: string } | { kind: "absent" } | { kind: "any" };

/** 保存の結果（`skill_files::SkillFileWriteOutcome`）。食い違いは失敗ではなく結果として来る。 */
export type SkillFileWriteOutcome =
  | { kind: "saved"; stamp: string }
  | { kind: "conflict"; now: "changed" | "missing" | "appeared" };
