/**
 * オーケストレーターの状態を保持する単一ストア。
 *
 * Pinia を入れずにモジュールスコープの `reactive` で済ませているのは、
 * このアプリの状態が「コア層の写し」1 つしかないため。
 * **真実は常に Rust 側にあり、ここはその投影**という前提を崩さないよう、
 * 楽観的更新は最小限（トグルの即時反映のみ）に留めてある。
 */

import { reactive, readonly } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import { trackReplaced, type ReplacedSuggestions } from "../lib/goalSuggestions";
import { mergeRequests, requestOf } from "../lib/activityBoard";
import { snapshotToSpec } from "../lib/agentSpec";
import { reorderGroupIds } from "../lib/agentGroups";
import * as ipc from "../lib/ipc";
import { toErrorPayload } from "../lib/ipc";
import { formatError } from "../lib/errorText";
import { loadSwitchMemory, rememberSwitch } from "../lib/switchMemory";
import { answerNotice, isOpenSession, sessionOfLabel } from "../lib/sessionScope";
import { mergeFetchedMessages } from "../lib/messageMerge";
import { isBackground, noticeBody, osNoticeFor, osNoticeKey } from "../lib/osNotice";
import { sendOsNotice } from "../lib/osNotify";
import { recordProgress, type SkillDraftProgress } from "../lib/skillDraft";
import { recordSteered, type SteerMarks } from "../lib/steerMark";
import { acceptOffer, afterMessage, type NextStepsOffer } from "../lib/nextSteps";
import { useUiSettings } from "./useUiSettings";
import { i18n, setLocale } from "../i18n";
import type { ToolRun } from "../lib/chatRows";
import type {
  ActivityRequest,
  CausalRoot,
  TimelineView,
  AgentGroup,
  AgentId,
  AgentMessage,
  ForkPoint,
  GroupId,
  JudgeSpec,
  JudgeView,
  AgentSnapshot,
  AgentSpec,
  ApprovalOutcome,
  AttachmentPayload,
  CommandPolicyView,
  ConfigFileKind,
  CoreEvent,
  ErrorPayload,
  McpConfig,
  GoalSuggestionView,
  GoalView,
  McpHostStatus,
  StartupSettings,
  ModelTemplate,
  Role,
  SkillEntry,
  PlanTaskInput,
  PlanWaveRecord,
  SessionSummary,
  TopologyPosition,
  TopologyEdge,
  RunApproval,
} from "../types";

/** Rust 側が emit するイベント名。`state.rs` の `CORE_EVENT` と一致させること。 */
const CORE_EVENT = "core://event";

/** 画面に保持する発話の上限。超えた分は古いほうから捨てる。 */
const MESSAGE_LIMIT = 500;

/** 保持する波の上限。コアのリング（PLAN_WAVE_CAPACITY）と同じ規則で切る。 */
const PLAN_WAVE_LIMIT = 50;

/** 画面右上に出す通知。 */
export interface Toast {
  id: number;
  level: "error" | "warn" | "info";
  title: string;
  detail?: string;
  /**
   * 「開く」で開く会話（Spec 75 D10 — 開いていない会話に答えが届いた知らせ）。
   * ある間だけ通知に「開く」ボタンが付く。
   */
  openSessionId?: string;
}

interface OrchestratorState {
  agents: AgentSnapshot[];
  edges: TopologyEdge[];
  topologyPositions: Record<AgentId, TopologyPosition>;
  messages: AgentMessage[];
  templates: ModelTemplate[];
  /**
   * 登録済みの役職（Spec 14）。バッジの表示名はここから引く。
   *
   * **役職の目録はプロンプトに入らない**（role_contract 凍結 6）。読み手は
   * 「どの雛形を選ぶか」を決める人だけなので、投影も画面のためだけに持つ。
   */
  roles: Role[];
  /**
   * 村のスキル（Spec 83）。検査に落ちたものも理由つきで並ぶ。**目録はコアが組む** —
   * ここは設定ダイアログのチェック・スキルのダイアログ・入力欄の `/` 補完のための投影。
   */
  skills: SkillEntry[];
  /** グループ（Spec 51）。村の配列順 = 見出しの並び。 */
  groups: AgentGroup[];
  /**
   * 判断役（Spec 62）。`order` の昇順。**選択状態には入らない**（会話の相手ではない。
   * `selectedAgentId` はサーヴァントの id である前提で会話ペインが読む）。
   */
  judges: JudgeView[];
  workspace: string;
  selectedAgentId: AgentId | null;
  toasts: Toast[];
  ready: boolean;
  /** 初期化に失敗した理由。`null` なら未発生。 */
  initError: ErrorPayload | null;
  /**
   * エージェントアイコンの object URL。`null` は「確認済みで未設定」、
   * キー不在は「未確認」。バイト列を毎描画で運ばないための投影キャッシュ。
   */
  icons: Record<AgentId, string | null>;
  /**
   * 利用者の呼び名（Spec 19）。`null` = 未設定で、画面は `chat.you` へ落ちる。
   *
   * **既定値を入れない** — 入れると「未設定」と「既定と同じ名前を設定した」を
   * 画面が区別できなくなる。
   */
  userName: string | null;
  /**
   * 判断待ちのコマンド要求（Spec 20）。タイトルバーのバッジと承認画面が読む。
   *
   * **バッジが要るので共有状態に置く** — ダイアログの中だけで引くと、
   * 開かない限り件数が分からず「run.json を開かないと気づけない」今と変わらない。
   */
  commandRequests: CommandPolicyView[];
  /** 利用者のアイコンの object URL（Spec 19）。`null` = 未設定。 */
  userIcon: string | null;
  /**
   * 外の LLM から依頼を受ける扉の状態（Spec 25）。`null` = まだ読んでいない。
   *
   * **共有状態に置くのはステータスバーが読むから。** 扉が開いていることは
   * 設定を開かないと分からない状態で、開けっぱなしに気づけない — 常に
   * 見えている帯に出す価値がある数少ない情報（`StatusBar` の規律）。
   */
  mcpHost: McpHostStatus | null;
  /**
   * 目標の一覧（Spec 92）。起動時と `goalChanged` で取り直す。
   *
   * **共有状態に置くのはタイトルバーが読むから** — 承認待ちの提案は利用者の手番で、
   * スケジュールのダイアログを開かないと気づけない形にしない（コマンド承認のバッジと同じ）。
   */
  goals: GoalView[];
  /** 承認を待っている目標の案（Spec 93）。`goals` と同じくタイトルバーと会話ペインの帯が読む。 */
  goalSuggestions: GoalSuggestionView[];
  /** 置き換わった案の、前の案から変わった所（帯の知らせ）。メモリだけで、再起動すると空になる。 */
  replacedSuggestions: ReplacedSuggestions;
  /**
   * 起動と終了の端末側の 2 つの設定（Spec 69 D1）。`null` = まだ読んでいない。
   *
   * **共有状態に置くのは、閉じる経路（`App.vue`）が読むから。** 設定ダイアログを
   * 1 度も開かずに ✕ を押しても、トレイに隠すかどうかを知っていなければならない。
   */
  startup: StartupSettings | null;
  /**
   * 計画の確認を飛ばすスイッチ（Spec 53 — ステータスバー）。**コアのメモリだけ**の
   * 状態で、起動時に 1 回読み、以後は `planReviewBypassChanged` で追う。
   */
  planReviewBypass: boolean;
  /**
   * コマンドの承認モード（Spec 61 — ステータスバー）。コアのメモリだけの状態で、
   * 起動時に 1 回読み、以後は `runApprovalChanged` で追う。
   */
  runApproval: RunApproval;
  /**
   * 束ねの既定の検証役（Spec 53）。`null` = なし。**削除済みの個体はコアが `null` で
   * 返す**ので、画面は「削除済み」を区別できない（区別する欄をワイヤに持たない）。
   */
  defaultVerifier: AgentId | null;
  /**
   * 外部クライアントの呼び名（Spec 25）。`null` = 未設定で、表示は
   * **呼び出し側の名乗り**（`Endpoint::External` の `client`）へ落ちる。
   *
   * **既定値を入れない** — 入れると「未設定」と「名乗りと同じ名前を設定した」を
   * 画面が区別できなくなる（`userName` と同じ判断）。
   */
  externalName: string | null;
  /** 外部クライアントのアイコンの object URL（Spec 25）。`null` = 未設定。 */
  externalIcon: string | null;
  /**
   * 応答を作っている最中のエージェント。会話ペインの「入力中…」表示に使う。
   * true のキーだけを持ち、終了イベントでキーごと消す。
   *
   * **個体の単位のまま**（Spec 75 D10）— 会話を問わず「その個体が忙しい」。黒板の持ち主の
   * 状態と「全ターン停止」がこれを読むので、会話で絞ると壊れる。入力中のバブルだけは
   * {@link OrchestratorState.typingSession} で開いている会話に絞る。
   */
  typing: Record<AgentId, true>;
  /**
   * 処理中のターンの根の会話（Spec 75 D10）。`typing` と同じ時に立てて消す。
   * 入力中のバブルと周回数は、この会話が開いている会話のときだけ出す。
   */
  typingSession: Record<AgentId, string>;
  /**
   * 打ち切り要求中のエージェント（Spec 10）。停止ボタンを押してから、
   * コアが周回境界で検知するまでの間の表示に使う — 検知は飛行中の
   * LLM 呼び出しの完走を待つので、数秒〜分単位の遅れがありうる。
   * この間なにも変わらないと「押せていない」ように見える。
   * `turnInterrupted` か `agentTyping` の終了（完走で逃げ切った場合）で消す。
   */
  interruptPending: Record<AgentId, true>;
  /**
   * 実行されたツールの履歴。会話の時系列に混ぜて表示する。
   *
   * **エージェントが何をしたかは会話ログに現れない** — ツールの結果は
   * プロンプトの中で消えるので、発話だけを見ていると「黙って副作用だけ
   * 起きた」状態と区別がつかない。コアはそのために `toolInvoked` を撒いており、
   * ここがその受け手。
   *
   * 会話ログと同じ上限で切る（`MESSAGE_LIMIT`）。
   */
  toolRuns: ToolRun[];
  /**
   * エージェントごとの直近のツール実行。カードに出す。
   *
   * 履歴（`toolRuns`）とは別に持つ。一覧は「今この個体が何をしているか」を
   * 知りたい場所で、時系列を遡る場所ではない。
   */
  lastTool: Record<AgentId, ToolRun>;
  /**
   * 処理中の個体が、いま何周目のツール呼び出しまで進んだか（2026-10-15）。
   * 入力中バブルに「ツール N 周目」を出す。`toolInvoked` の `round` を写し、
   * ターンの終わり（`agentTyping` の終了）で消す — 残すと次のターンの冒頭で
   * 前のターンの周回が出る。ツールを 1 本も呼んでいないターンでは鍵が無い。
   */
  toolRound: Record<AgentId, number>;
  /**
   * 処理中のターンに取り込まれた発話の印（Spec 84 D7）。発話の id → 取り込まれた周。
   * 会話ペインが「作業中に渡しました」を出す。規則は `lib/steerMark.ts`。
   * **メモリだけ** — 会話を切り替えると消える（ツール行と同じ寿命）。
   */
  steerMarks: SteerMarks;
  /**
   * 次の候補（Spec 90）。開いている会話の、いちばん新しい 1 組だけ。規則は `lib/nextSteps.ts`。
   * **メモリだけ** — 利用者が何か送る・会話を切り替えると消える。
   */
  nextSteps: NextStepsOffer | null;
  /** 走っているスキルの下書きの進み（Spec 89）。読むのは開いているパネルだけ。 */
  assistProgress: SkillDraftProgress | null;
  /**
   * カードの失敗理由を人が閉じた個体（2026-08-11）。
   *
   * **コアへは送らない。** `AgentRecord.last_error` は `#[derive(Debug)]` だけで
   * serde されない = **プロセス寿命**なので、アプリを開き直せば両方消える。
   * コアが「人が読んだ」を知る必要も無い — 診断は `fuseforks.log` の
   * `turn failed:` 行が持っており、**画面の表示は人のためのもの**
   * （`showPresenceNotices` と同じ側の状態）。
   *
   * **`agentFailed` が来たら必ず外す。** 外さないと、一度閉じた個体の
   * **次の失敗が画面に出なくなる** — 消す機能が黙らせる機能に化ける。
   */
  dismissedErrors: AgentId[];
  /**
   * plan 波の記録（Spec 08 — 波ペイン）。古い順。
   *
   * 突き合わせの鍵は planId、タスクの鍵は (planId, to)。新規チャットでは
   * **消さない** — reset_rule が消すのは会話ログと履歴の 2 つだけで、
   * 波の記録は統計と同じ「起きた事実の観測」の側（コアも消していない）。
   */
  planWaves: PlanWaveRecord[];
  /** 作業状況の盤の写し（Spec 88）。古い順。所有者はコアで、ここは投影。 */
  activity: ActivityRequest[];
  /**
   * 保存されている会話の一覧（Spec 12。`updatedAt` の新しい順）。
   *
   * **常時は追いかけない** — 一覧ダイアログを開いたときと、会話が切り替わった
   * ときだけ取り直す。発話のたびに `updatedAt` が動くので、毎イベントで
   * 引くと会話中ずっと IPC が往復する（表示していない一覧のために）。
   */
  sessions: SessionSummary[];
  /** いま開いている会話の ID。保存先が開けていない村では空文字。 */
  currentSessionId: string;
  /**
   * `turnRecorded`（Spec 39）を受けた回数。**数字は運ばない** — 統計画面が
   * これを見て `sessionStats` を叩き直す。画面が閉じている間は誰も読まないので、
   * ここで IPC を呼ばない（村の表示中に `session_stats` が走らないのはこの構造で決まる）。
   */
  turnRecordedTick: number;
}

const state = reactive<OrchestratorState>({
  agents: [],
  edges: [],
  topologyPositions: {},
  messages: [],
  templates: [],
  roles: [],
  skills: [],
  groups: [],
  judges: [],
  workspace: "",
  selectedAgentId: null,
  toasts: [],
  ready: false,
  initError: null,
  icons: {},
  commandRequests: [],
  userName: null,
  userIcon: null,
  mcpHost: null,
  goals: [],
  goalSuggestions: [],
  replacedSuggestions: {},
  startup: null,
  planReviewBypass: false,
  runApproval: "required",
  defaultVerifier: null,
  externalName: null,
  externalIcon: null,
  typing: {},
  typingSession: {},
  interruptPending: {},
  toolRuns: [],
  lastTool: {},
  toolRound: {},
  steerMarks: {},
  nextSteps: null,
  assistProgress: null,
  dismissedErrors: [],
  planWaves: [],
  activity: [],
  sessions: [],
  currentSessionId: "",
  turnRecordedTick: 0,
});

/** ツール実行の連番。イベントに ID が無いので受け手側で振る。 */
let toolRunSeq = 0;

let toastSeq = 0;
let unlisten: UnlistenFn | null = null;
/** 既に通知済みの退避（テンプレート ID + 理由）。同じ通知を積み上げない。 */
const reportedDegradations = new Set<string>();
/**
 * 初期化済みフラグ。
 *
 * モジュールスコープに置き、**コンポーネントのアンマウントでは解除しない**。
 * `useOrchestrator()` は 8 個のコンポーネントから呼ばれるため、
 * ここで `onUnmounted` を登録すると、モーダルを 1 つ閉じただけで
 * イベント購読が切れてアプリ全体が更新を受け取らなくなる。
 * 購読はページの寿命と一致させるのが正しい。
 */
let initialized = false;

/** 通知を積む。同じ内容が連続しても潰さない（発生回数が診断の材料になるため）。 */
function pushToast(level: Toast["level"], title: string, detail?: string): void {
  const toast: Toast = { id: ++toastSeq, level, title, detail };
  state.toasts.push(toast);
  // 情報通知だけ自動で消す。失敗は消さない — 見落とすと原因追跡ができなくなる。
  if (level === "info") {
    setTimeout(() => dismissToast(toast.id), 4000);
  }
}

/** 通知を閉じる。 */
export function dismissToast(id: number): void {
  const index = state.toasts.findIndex((t) => t.id === id);
  if (index >= 0) state.toasts.splice(index, 1);
}

/**
 * 会話の表示名（一覧の表題。依頼の無い会話は ID の末尾）。
 * 一覧（`state.sessions`）に無ければ ID の末尾で出す — 一覧は常時は追いかけていない。
 */
function sessionTitle(sessionId: string): string {
  const title = state.sessions.find((s) => s.id === sessionId)?.meta.title;
  return title || i18n.global.t("session.untitled", { id: sessionId.slice(-8) });
}

/**
 * 開いていない会話に出している知らせ（会話 ID → トーストと件数。Spec 75 D10）。
 * 同じ会話への知らせは 1 枚にまとめる — 予定の波で 5 体が答えるとトーストが 5 枚並ぶ。
 */
const sessionNotices = new Map<string, { toastId: number; count: number }>();

/**
 * 開いていない会話にサーヴァントの答えが届いたことを知らせる（Spec 75 D10）。
 *
 * **自動では消さない**（情報通知の 4 秒の自動消去を使わない）。席を外している間に届いた答えを
 * 知らせる唯一の経路で、消えると予定の結果がどの会話に書かれたかを人が探すことになる。
 * 消えるのは ✕・「開く」・その会話が開かれたとき（`sessionSwitched`）。
 */
function noticeAnswerElsewhere(sessionId: string, agentId: AgentId): void {
  // 一覧を引いている間にその会話が開かれていれば、知らせは要らない。
  if (isOpenSession(sessionId, state.currentSessionId)) return;
  const name = state.agents.find((a) => a.id === agentId)?.name ?? agentId;
  const previous = sessionNotices.get(sessionId);
  const alive = previous && state.toasts.some((toast) => toast.id === previous.toastId);
  const notice = answerNotice(alive ? previous.count : null);
  const title = i18n.global.t(notice.key, {
    title: sessionTitle(sessionId),
    name,
    count: notice.count,
  });
  if (alive) {
    const index = state.toasts.findIndex((toast) => toast.id === previous.toastId);
    state.toasts[index] = { ...state.toasts[index], title };
    previous.count = notice.count;
    return;
  }
  const toast: Toast = { id: ++toastSeq, level: "info", title, openSessionId: sessionId };
  state.toasts.push(toast);
  sessionNotices.set(sessionId, { toastId: toast.id, count: notice.count });
}

/** その会話を指す知らせを閉じる（その会話が開かれたとき）。 */
function dismissSessionNotice(sessionId: string): void {
  const notice = sessionNotices.get(sessionId);
  if (!notice) return;
  sessionNotices.delete(sessionId);
  dismissToast(notice.toastId);
}

/**
 * IPC の失敗を表す番兵。
 *
 * **`null` を失敗の印にしてはいけない。** Rust の `CoreResult<()>` は JSON で
 * `null` にシリアライズされるため、戻り値が void のコマンド
 * （`write_ordinance` / `write_agent_config` / `set_agent_icon` …）は
 * **成功しても `null` を返す**。かつて `null` を失敗と読んでいたせいで、
 * 保存が成功しているのに「未保存」表示が残り、アイコンを差し替えても
 * 再起動まで反映されなかった（failures.md #22）。
 *
 * 番兵を専用の値にすれば、コマンドの戻り値が何であっても衝突しない。
 */
const FAILED = Symbol("ipc-failed");

/** 失敗しなかったか。呼び出し側はこれで成功を判定する。 */
function succeeded<T>(result: T | typeof FAILED): result is T {
  return result !== FAILED;
}

/**
 * 参照系の IPC を包み、失敗を通知へ変換する。失敗なら [`FAILED`]。
 *
 * 状態を変えない呼び出し専用。変更系は [`mutate`] を使うこと。
 */
async function guard<T>(
  labelKey: string,
  task: () => Promise<T>,
): Promise<T | typeof FAILED> {
  try {
    return await task();
  } catch (error) {
    const payload = error as ErrorPayload;
    pushToast(
      "error",
      i18n.global.t("orchestrator.opFailed", { op: i18n.global.t(labelKey) }),
      formatError(payload),
    );
    return FAILED;
  }
}

/**
 * 変更系の IPC を包む。**成否によらず必ずコア側から状態を取り直す。**
 *
 * 以前は呼び出しごとに「ここは再同期が要るか」を判断していた。その方式では
 * 判断を落とした経路だけが古い投影を表示し続ける。実際に接続の更新と並び替えが
 * 落ちており、削除に失敗したテンプレート行も一覧に残って再クリックを誘発した。
 *
 * 真実はコア側にあり、ここはその投影でしかない。**投影を更新するかどうかを
 * 判断の対象にしない**のが正しい。このアプリの payload は小さく、
 * 毎回取り直す代償は無視できる。
 */
async function mutate<T>(
  labelKey: string,
  task: () => Promise<T>,
): Promise<T | typeof FAILED> {
  try {
    return await task();
  } catch (error) {
    const payload = error as ErrorPayload;
    pushToast(
      "error",
      i18n.global.t("orchestrator.opFailed", { op: i18n.global.t(labelKey) }),
      formatError(payload),
    );
    return FAILED;
  } finally {
    // 再同期自体の失敗で、元の操作の通知を上書きしない。ただし黙殺もしない —
    // 取り直しが落ちると投影が古いまま残るので、痕跡が無いと調査不能になる。
    await refreshAll().catch((error) =>
      console.warn("[useOrchestrator] 再同期に失敗しました（表示が古い可能性）:", error),
    );
  }
}

/**
 * 判断待ちのコマンド要求を引き直す（Spec 20）。
 *
 * **`refreshAll` には混ぜない** — あらゆる操作のたびに全個体の `run.json` を
 * 読むのは払いすぎ。引くのは (1) 起動時 (2) 承認・却下のあと
 * (3) **`run` が呼ばれたとき** (4) `approvalStopped` を受けたとき (5) 「続けさせる」の戻り、
 * の 5 つだけ（(4)(5) は Spec 72 — 止まった印は `run.json` に無いので (3) では動かない）。
 *
 * (3) が要るのは実機の指摘（2026-08-05）— それまで引き直しが (1)(2) しか
 * 無かったので、**サーヴァントが判断待ちを積んでも件数が動かなかった**。
 * バッジは「開かなくても気づける」ために置いたのに、開くまで気づけない状態
 * だった。**`run` の呼び出しは判断待ちが増える唯一の経路**なので、そこだけを
 * 見れば足りる（他のツールでは増えない）。
 */
async function refreshCommandRequests(): Promise<boolean> {
  const views = await guard("orchestrator.op.listCommandRequests", () =>
    ipc.listCommandRequests(),
  );
  if (succeeded(views)) state.commandRequests = views;
  return succeeded(views);
}

/**
 * 目標の一覧を取り直す（Spec 92）。起動時と `goalChanged` で呼ぶ。
 *
 * **失敗しても黙る** — `goals.json` が読めない村でも起動と会話は止めない。読めないことは
 * スケジュールのダイアログの「目標」のタブが、操作したときのエラーとして出す。
 */
async function refreshGoals(): Promise<void> {
  try {
    state.goals = await ipc.listGoals();
  } catch (error) {
    console.warn("[useOrchestrator] 目標の一覧を読めませんでした:", error);
  }
}

/** 目標の案を取り直す（Spec 93）。起動時と `goalSuggestionsChanged` で呼ぶ。失敗しても黙る（上と同じ理由）。 */
async function refreshGoalSuggestions(): Promise<void> {
  try {
    const next = await ipc.listGoalSuggestions();
    state.replacedSuggestions = trackReplaced(state.replacedSuggestions, state.goalSuggestions, next);
    state.goalSuggestions = next;
  } catch (error) {
    console.warn("[useOrchestrator] 目標の案を読めませんでした:", error);
  }
}

/** 進行中の取り直し。単一飛行 — 同時に走る取り直しは常に 1 本だけ。 */
let inflightRefresh: Promise<void> | null = null;
/** 進行中の 1 本の完了後に走る追走。何本重なっても追加の 1 周に相乗りする。 */
let trailingRefresh: Promise<void> | null = null;

/**
 * 一覧をコア側から取り直す。
 *
 * refreshAll は「mutate の完了時」と「コアイベント受信時」の 2 系統から呼ばれ、
 * 並行しうる。IPC の完了順は開始順と一致しないので、素朴に並走させると
 * 古い応答が後から着地して新しい状態を上書きする（failures.md #19）。
 *
 * **単一飛行 + 追走 1 周**で直列化する:
 * - 進行中が無ければ、その場で取り直す
 * - 進行中が有れば、その完了後にもう 1 周走る追走へ相乗りする。
 *   進行中の 1 本は自分の変更より**古い**データを持ちうるので、
 *   それを待つだけでは足りない — 完了後の再取得まで待って初めて
 *   「await から戻った時点で自分の変更が見えている」を保証できる。
 *   保存直後に state から下書きを作り直す画面（設定ダイアログ等）はこの保証に
 *   依存する。世代ガード（古い応答を捨てる方式）はこの保証が無く、
 *   「保存したのに未保存表示に戻る」を生んだ。
 */
function refreshAll(): Promise<void> {
  if (inflightRefresh) {
    trailingRefresh ??= inflightRefresh
      .catch(() => undefined)
      .then(() => {
        trailingRefresh = null;
        return refreshAll();
      });
    return trailingRefresh;
  }
  inflightRefresh = fetchAndAssign().finally(() => {
    inflightRefresh = null;
  });
  return inflightRefresh;
}

/** 取り直しの実体。呼び出しは [`refreshAll`] 経由に限る（直列化の内側）。 */
async function fetchAndAssign(): Promise<void> {
  const [agents, edges, topologyPositions, templates, roles, groups, judges, skills] = await Promise.all([
    ipc.listAgents(),
    ipc.listTopology(),
    ipc.listTopologyPositions(),
    ipc.listModelTemplates(),
    ipc.listRoles(),
    ipc.listGroups(),
    ipc.listJudges(),
    ipc.listSkills(),
  ]);
  state.agents = agents;
  // 会話の送信先と左右ペインの強調表示を必ず同じ選択状態にする。
  if (!agents.some((agent) => agent.id === state.selectedAgentId)) {
    state.selectedAgentId = agents[0]?.id ?? null;
  }
  state.edges = edges;
  state.topologyPositions = topologyPositions;
  state.templates = templates;
  state.roles = roles;
  state.skills = skills;
  state.groups = groups;
  state.judges = [...judges].sort((a, b) => a.order - b.order);
  await refreshIcons();
}

/** バイト列をアイコン表示用の object URL にする。 */
function iconUrlOf(bytes: number[]): string {
  return URL.createObjectURL(new Blob([new Uint8Array(bytes)], { type: "image/webp" }));
}

/**
 * アイコンの投影キャッシュを一覧と同期する。
 *
 * 取得するのは**未確認のエージェントだけ**。mutate のたびに全アイコンを
 * 引き直すと、数十 KB のバイト列が毎操作 IPC を往復する。
 * 差し替え・削除は操作したアクション側がキャッシュを直接更新する。
 */
async function refreshIcons(): Promise<void> {
  // 消えたエージェントの URL は破棄する。object URL はプロセスが持つ実リソースで、
  // 放置するとエージェントの作り直しのたびに Blob が溜まり続ける。
  const known = new Set(state.agents.map((a) => a.id));
  for (const id of Object.keys(state.icons)) {
    if (!known.has(id)) {
      const url = state.icons[id];
      if (url) URL.revokeObjectURL(url);
      delete state.icons[id];
    }
  }

  await Promise.all(
    state.agents
      .filter((a) => !(a.id in state.icons))
      .map(async (a) => {
        try {
          const bytes = await ipc.getAgentIcon(a.id);
          state.icons[a.id] = bytes && bytes.length ? iconUrlOf(bytes) : null;
        } catch {
          // アイコンは装飾であり、取得失敗で操作全体の通知を汚さない。
          state.icons[a.id] = null;
        }
      }),
  );
}

/** 単一エージェントの一部フィールドだけを差し替える。 */
function patchAgent(agentId: AgentId, patch: Partial<AgentSnapshot>): void {
  const index = state.agents.findIndex((a) => a.id === agentId);
  if (index >= 0) {
    state.agents[index] = { ...state.agents[index], ...patch };
  }
}

/** コアイベントを状態へ反映する。 */
/**
 * 波の記録を planId で upsert する（Spec 08 の projection_rule）。
 *
 * **順序（リスナー登録 → list → upsert）が欠落側の本体で、upsert は重複側の対策。**
 * list の応答と event が同じ波を運んできたとき、どちらが新しいかは保証されない —
 * だが記録の遷移は片方向（running → 解決、null → 値）なので、
 * 「進んでいる方を採る」だけで正しく合流できる。
 */
function upsertPlanWave(incoming: PlanWaveRecord): void {
  const index = state.planWaves.findIndex((w) => w.planId === incoming.planId);
  if (index < 0) {
    state.planWaves.push(incoming);
    // コアのリングと同じ上限・同じ規則（状態を問わず古い方から）。
    if (state.planWaves.length > PLAN_WAVE_LIMIT) {
      state.planWaves.splice(0, state.planWaves.length - PLAN_WAVE_LIMIT);
    }
    return;
  }

  const existing = state.planWaves[index];
  state.planWaves[index] = {
    ...incoming,
    // 波レベル状態の遷移は片方向（pending → dispatched / discarded — Spec 43）。
    // list の応答が event より古い可能性があるので、確定済みを pending で
    // 巻き戻さない（タスクの「解決済みを running で巻き戻さない」と同じ規則）。
    state:
      incoming.state === "pending" && existing.state !== "pending"
        ? existing.state
        : incoming.state,
    tasks: incoming.tasks.map((task) => {
      const prev = existing.tasks.find((t) => t.to === task.to);
      // 解決済みを running で巻き戻さない。
      return prev && task.state === "running" && prev.state !== "running" ? prev : task;
    }),
    bundleChars: incoming.bundleChars ?? existing.bundleChars,
    elapsedMs: incoming.elapsedMs ?? existing.elapsedMs,
    // 波の会話は撒いた・提示した時に決まって動かない（Spec 75 凍結 6）。片方にしか無ければそれを採る。
    sessionId: incoming.sessionId ?? existing.sessionId ?? null,
    rootId: incoming.rootId ?? existing.rootId ?? null,
    turnId: incoming.turnId ?? existing.turnId ?? null,
  };
}

const { settings: uiSettings } = useUiSettings();

/**
 * OS の通知（2026-12-07）。答えが届いた・利用者の手番になったときに、**窓が前面に無ければ**鳴らす。
 * 判断は `lib/osNotice.ts`、出す口は `lib/osNotify.ts`。載せるのは個体の名前と種類だけ。
 * 全部のイベントを先頭で通す — 種類ごとの `case` に散らすと、受け口を足したときに鳴らし忘れる。
 *
 * **ここで何が起きても、後ろのイベント処理を止めない。** 先頭で通すので、例外を素通しにすると
 * 会話の発話も状態の投影も届かなくなる（通知のために画面が壊れる）。
 */
function notifyOs(event: CoreEvent): void {
  try {
    const notice = osNoticeFor(event);
    if (!notice || !uiSettings.osNotifications) return;
    if (!isBackground(typeof document === "undefined" ? undefined : document)) return;
    const name = state.agents.find((a) => a.id === notice.agentId)?.name ?? notice.agentId;
    const title = i18n.global.t(osNoticeKey(notice.kind), { name, title: notice.goalTitle ?? "" });
    // 答えの通知だけ本文に答えの先頭を載せる。開いていない会話の答えは、その会話の末尾から引く。
    void noticeBody(event, ipc.sessionPreview).then((body) => sendOsNotice(title, body));
  } catch (error) {
    console.warn("[useOrchestrator] OS の通知の判断に失敗しました:", error);
  }
}

function applyEvent(event: CoreEvent): void {
  notifyOs(event);
  switch (event.type) {
    case "agentStatusChanged":
      patchAgent(event.agentId, { status: event.status });
      // 停止・失敗したエージェントの「入力中…」を残さない保険。
      // 通常は agentTyping の終了イベントが対で消すが、二重の網にしておく。
      if (event.status !== "running" && event.status !== "starting") {
        delete state.typing[event.agentId];
        delete state.typingSession[event.agentId];
        delete state.toolRound[event.agentId];
      }
      break;

    case "agentStatsUpdated":
      patchAgent(event.agentId, {
        uptimeSecs: event.uptimeSecs,
        totalTokens: event.totalTokens,
        promptTokens: event.promptTokens,
        cachedTokens: event.cachedTokens,
        lastPromptTokens: event.lastPromptTokens,
      });
      break;

    case "messageSent":
      state.messages.push(event.message);
      state.nextSteps = afterMessage(state.nextSteps, event.message);
      if (state.messages.length > MESSAGE_LIMIT) {
        state.messages.splice(0, state.messages.length - MESSAGE_LIMIT);
      }
      break;

    case "topologyChanged":
      // 辺の変化は一覧全体に波及しうるので、差分適用せず取り直す。
      // mutate 由来の取り直しと並行しうるが、世代ガードが後勝ち上書きを防ぐ。
      refreshAll().catch((error) =>
        console.warn("[useOrchestrator] イベント由来の再同期に失敗しました:", error),
      );
      break;

    case "agentTyping":
      if (event.active) {
        state.typing[event.agentId] = true;
        // 根の会話（Spec 75 D10）。バブルはこの会話が開いているときだけ出す。
        state.typingSession[event.agentId] = event.sessionId;
      } else {
        delete state.typing[event.agentId];
        delete state.typingSession[event.agentId];
        // ターンは何らかの形で終わった。打ち切り要求が検知される前に完走で
        // 逃げ切った場合、ここで消さないと「停止要求中…」が永遠に残る。
        delete state.interruptPending[event.agentId];
        delete state.toolRound[event.agentId];
      }
      break;

    case "turnInterrupted":
      // 出口の行（System の 1 行）は会話ログ側に別途届く（messageSent）。
      // ここでの仕事は「要求中」表示の解除だけ — トーストは出さない。
      // 利用者が自分で押した操作の完了をトーストで重ねると、波の連鎖では
      // 1 回の操作に対して人数分の通知が積まれる。
      delete state.interruptPending[event.agentId];
      break;

    case "toolInvoked": {
      const run: ToolRun = {
        id: `tool-${++toolRunSeq}`,
        // 中身を引く鍵（Spec 57）。写し忘れると行は出るのに開いても何も引けない。
        callId: event.callId,
        agentId: event.agentId,
        tool: event.tool,
        ok: event.ok,
        reason: event.reason,
        tsMs: Date.now(),
        round: event.round,
      };
      // 会話ペインのツール行は**開いている会話の分だけ**積む（Spec 75 D10）。他の会話の行は
      // 時系列に混ぜると、その会話に無い行が並ぶ。開き直しても戻らないのは今と同じ
      // （ツール行はメモリだけの投影 — Spec 57）。
      if (isOpenSession(event.sessionId, state.currentSessionId)) {
        state.toolRuns.push(run);
        if (state.toolRuns.length > MESSAGE_LIMIT) {
          state.toolRuns.splice(0, state.toolRuns.length - MESSAGE_LIMIT);
        }
      }
      // 入力中バブルの「ツール N 周目」。同じ周の並列呼び出しは同じ値を書くだけ。
      // 個体の単位で持つ（バブルを出すかは `typingSession` が決める）。
      state.toolRound[event.agentId] = event.round;
      // カードの直近のツールは個体の単位のまま（会話を問わず「今この個体が何をしているか」）。
      state.lastTool[event.agentId] = run;
      // `run` は判断待ちが増える唯一の経路。押し出されて消えることもあるので、
      // 成否によらず引き直す（拒否されたときにこそ増える）。
      if (event.tool === "run") {
        void refreshCommandRequests();
      }
      break;
    }

    case "toolLimitReached": {
      // 打ち切りは会話ログにも本文として現れるが、そちらはモデルの言葉で、
      // これはこちらが打ち切った事実。設定で直せる種類の詰まりなので、
      // どの上限に当たったかを数字で出す。
      const name =
        state.agents.find((a) => a.id === event.agentId)?.name ?? event.agentId;
      pushToast(
        "warn",
        i18n.global.t("orchestrator.toolLimit", { name }),
        i18n.global.t("orchestrator.toolLimitDetail", { max: event.maxIterations }),
      );
      break;
    }

    case "toolRepeatBlocked": {
      // 上限到達と混ぜない。当たったのは上限ではないので、上限を上げても
      // 直らない — 直し方が違う打ち切りは、別の文言で出す。
      const name =
        state.agents.find((a) => a.id === event.agentId)?.name ?? event.agentId;
      pushToast(
        "warn",
        i18n.global.t("orchestrator.repeatBlocked", { name }),
        i18n.global.t("orchestrator.repeatBlockedDetail", {
          tool: event.tool,
          repeats: event.repeats,
        }),
      );
      break;
    }

    case "conversationCleared":
      // messages は Shared.log の投影。コア側が先にクリアし、この通知で
      // 投影を追従させる（順序は reset_rule で固定）。
      state.messages = [];
      // ツール実行は会話に紐づく事実なので、会話と一緒に消す。
      state.toolRuns = [];
      state.lastTool = {};
      // 取り込みの印も会話に紐づく（Spec 84）。残すと、別の会話の発話の id の印が表に溜まる。
      state.steerMarks = {};
      state.nextSteps = null;
      // **ここでは通知を出さない**（Spec 12）。この 1 本は新規チャットでも
      // 開き直しでも分岐でも同じように飛ぶので、「新規チャットを開始しました」と
      // 言うと開き直しのときに嘘になる。何が起きたかは操作した側が知っている。
      break;

    case "assistProgress":
      state.assistProgress = recordProgress(state.assistProgress, event);
      break;

    case "nextStepsOffered":
      state.nextSteps = acceptOffer(state.nextSteps, event, state.currentSessionId, state.messages);
      break;

    case "messageSteered":
      // 作業中に送った発話が、今のターンの次の周に入った（Spec 84 D7）。開いている会話の分だけ印を付ける。
      state.steerMarks = recordSteered(state.steerMarks, event, state.currentSessionId);
      break;

    case "turnRecorded":
      // ターンの使用量が保存された（Spec 39）。id だけの通知なので、ここでは
      // 数を進めるだけ — 取り直すかは統計画面（開いている間だけ）が決める。
      state.turnRecordedTick += 1;
      break;

    case "sessionSwitched":
      // 会話が切り替わった（Spec 12）。conversationCleared が空にした直後に
      // 届くので、**ここでコア側の復元結果を引き直す** — 開き直しと分岐では
      // コアが会話ログを戻しており、空のままにすると画面だけが白紙に見える。
      state.currentSessionId = event.sessionId;
      // その会話への知らせはもう要らない（開いた）。
      dismissSessionNotice(event.sessionId);
      void guard("orchestrator.op.loadSession", async () => {
        const fetched = await ipc.listMessages(MESSAGE_LIMIT);
        // 待っている間に別の会話へ切り替わったら、この読み取りは古い会話のもの（Spec 77 #18）。
        // 読んでいる間に届いた発話は消さずに後ろへ残す（N13）。
        if (state.currentSessionId === event.sessionId) {
          state.messages = mergeFetchedMessages(fetched, state.messages, MESSAGE_LIMIT);
        }
        state.sessions = await ipc.listSessions();
      });
      // 承認待ちの印は（個体, 会話）で持つ（Spec 75 凍結 5）。「続けさせる」が出るのは
      // 開いている会話の印だけなので、開いている会話が変わったら取り直す。
      void refreshCommandRequests();
      break;

    case "sessionUpdated":
      // 開いていない会話に発話が書かれた（Spec 75 D10）。受け手は 2 つ — 会話一覧
      // （並びと更新時刻）と、サーヴァントの発話だったときの知らせ。**System 行にはしない**
      // （開いている会話のログとプロンプトへ入る = failures.md #89 の経路）。一覧を先に引くのは
      // 知らせに会話の表題を出すため。引けなくても知らせは出す（表題は ID の末尾で代える）。
      void (async () => {
        const listed = await guard("orchestrator.op.listSessions", () => ipc.listSessions());
        if (succeeded(listed)) state.sessions = listed;
        if (event.from.kind === "agent") noticeAnswerElsewhere(event.sessionId, event.from.id);
      })();
      break;

    case "agentFailed": {
      patchAgent(event.agentId, { lastError: event.error });
      // **新しい失敗は必ず見せる。** 前の失敗を閉じたことが残っていると、
      // この個体の以後の失敗が画面に出なくなる（消す機能が黙らせる機能になる）。
      state.dismissedErrors = state.dismissedErrors.filter(
        (id) => id !== event.agentId,
      );
      const name =
        state.agents.find((a) => a.id === event.agentId)?.name ?? event.agentId;
      pushToast(
        "error",
        i18n.global.t("orchestrator.agentFailed", { name }),
        formatError(event.error),
      );
      break;
    }

    case "backendDegraded": {
      // 退避は発話のたびに起きるので、同じ理由の通知は 1 回だけ出す。
      const key = `${event.modelTemplateId}::${event.reason}`;
      if (!reportedDegradations.has(key)) {
        reportedDegradations.add(key);
        const name =
          state.templates.find((t) => t.id === event.modelTemplateId)?.name ??
          event.modelTemplateId;
        pushToast(
          "warn",
          i18n.global.t("orchestrator.degraded", { name }),
          i18n.global.t("orchestrator.degradedDetail", { reason: event.reason }),
        );
      }
      break;
    }

    case "hopLimitReached": {
      const name =
        state.agents.find((a) => a.id === event.agentId)?.name ?? event.agentId;
      pushToast(
        "warn",
        i18n.global.t("orchestrator.hopLimit"),
        i18n.global.t("orchestrator.hopLimitDetail", { name, max: event.maxHops }),
      );
      break;
    }

    case "activityChanged":
      state.activity = mergeRequests(state.activity, [requestOf(event)], state.planWaves);
      break;

    case "planWaveStarted":
      upsertPlanWave({
        planId: event.planId,
        agentId: event.agentId,
        wave: event.wave,
        state: "dispatched",
        startedAtMs: event.startedAtMs,
        tasks: event.tasks.map((task) => ({
          to: task.to,
          state: "running",
          elapsedMs: null,
          msgChars: task.msgChars,
        })),
        bundleChars: null,
        elapsedMs: null,
        sessionId: sessionOfLabel(event.sessionId),
        rootId: event.rootId,
        turnId: event.turnId,
      });
      break;

    // Spec 43（編集窓）。提案は本文つきで届き、承認（planWaveStarted）が
    // タスクを最終形で置き換えるか、破棄（planWaveDiscarded）が閉じる。
    case "planWaveProposed":
      upsertPlanWave({
        planId: event.planId,
        agentId: event.agentId,
        wave: event.wave,
        state: "pending",
        startedAtMs: event.startedAtMs,
        tasks: event.tasks.map((task) => ({
          to: task.to,
          state: "running",
          elapsedMs: null,
          msgChars: [...task.message].length,
          message: task.message,
        })),
        bundleChars: null,
        elapsedMs: null,
        sessionId: sessionOfLabel(event.sessionId),
        rootId: event.rootId,
        turnId: event.turnId,
      });
      break;

    case "planReviewBypassChanged":
      state.planReviewBypass = event.on;
      rememberSwitch({ planReviewBypass: event.on });
      break;
    case "runApprovalChanged":
      state.runApproval = event.mode;
      rememberSwitch({ runApproval: event.mode });
      break;
    case "goalChanged": {
      void refreshGoals();
      // 窓が前面のときは OS の通知が鳴らない（`notifyOs`）。提案や停止を見落とさないよう、同じ文をトーストでも出す。
      const notice = osNoticeFor(event);
      if (notice) {
        const name = state.agents.find((a) => a.id === notice.agentId)?.name ?? notice.agentId;
        const level = event.notice === "achieved" || event.notice === "proposed" ? "info" : "warn";
        pushToast(level, i18n.global.t(osNoticeKey(notice.kind), { name, title: notice.goalTitle ?? "" }));
      }
      break;
    }
    case "goalSuggestionsChanged": {
      void refreshGoalSuggestions();
      // 新しく記録したときだけ鳴らす（置き換え・承認・却下は `notice` が無い）。窓が前面なら OS の通知は出ない。
      const notice = osNoticeFor(event);
      if (notice && !isBackground(document)) {
        const name = state.agents.find((a) => a.id === notice.agentId)?.name ?? notice.agentId;
        pushToast("info", i18n.global.t(osNoticeKey(notice.kind), { name, title: notice.goalTitle ?? "" }));
      }
      break;
    }

    case "approvalStopped":
      // 止まった印は `run.json` に無い（Spec 72 D5）ので、`toolInvoked` の経路では動かない。
      // 立てる・外すの両方で取り直す — 外す側を取り直さないと「続けさせる」を押した直後も
      // 押せるまま残り、連打で 2 通目が出る。
      void refreshCommandRequests();
      break;

    case "planWaveDiscarded": {
      const wave = state.planWaves.find((w) => w.planId === event.planId);
      if (wave) {
        wave.state = "discarded";
        // 本文を落とす（コアの discard_wave と同じ後始末）。
        for (const task of wave.tasks) delete task.message;
      }
      break;
    }

    case "planTaskResolved": {
      // Started より前に Resolved は来ない（per planId の順序保証）。
      // 波が無いのはリングから押し出された後だけで、その更新は捨ててよい。
      const wave = state.planWaves.find((w) => w.planId === event.planId);
      const task = wave?.tasks.find((t) => t.to === event.to);
      if (task) {
        task.state = event.state;
        task.elapsedMs = event.elapsedMs;
      }
      break;
    }

    case "planWaveFinished": {
      const wave = state.planWaves.find((w) => w.planId === event.planId);
      if (wave) {
        wave.bundleChars = event.bundleChars;
        wave.elapsedMs = event.elapsedMs;
        // 完了した波に「実行中」を残さない（コアの finish_wave と同じ後始末）。
        for (const task of wave.tasks) {
          if (task.state === "running") task.state = "no_answer";
        }
      }
      break;
    }
  }
}

/**
 * ストアを初期化する。アプリのルートコンポーネントから 1 回だけ呼ぶ。
 *
 * 失敗しても例外を投げず、{@link OrchestratorState.initError} に理由を残す。
 * ここで握り潰したまま `ready` を false に据え置くと、UI は「読み込み中」の
 * 覆いが外れないだけになり、初期化失敗と処理継続中が見分けられなくなる。
 */
async function initialize(): Promise<void> {
  if (initialized) return;
  initialized = true;
  state.initError = null;

  try {
    // バックエンドの初期化（MCP 接続を含む）が終わるまで待つ。
    // ウィンドウは即時に出る設計なので、この間は「初期起動中…」の覆いが見える。
    // 完了前に他のコマンドを呼ぶと状態未登録で失敗するため、ここが関門になる。
    for (;;) {
      const boot = await ipc.bootStatus();
      if (boot.error) {
        // 村を別のプロセスが開いている（Spec 64 D3）ときだけ文言を変える —
        // 「再起動してください」では直らず、閉じるべきものが別にある。
        const key =
          boot.errorCode === "VILLAGE_LOCKED"
            ? "orchestrator.villageLocked"
            : "orchestrator.bootFailed";
        throw {
          code: "BOOT_FAILED",
          message: i18n.global.t(key),
          detail: boot.error,
          agentId: null,
          retryable: false,
          retryAfterSecs: null,
          imagesRejected: false,
          timeoutSecs: null,
          localModel: null,
        } satisfies ErrorPayload;
      }
      if (boot.ready) break;
      await new Promise((resolve) => setTimeout(resolve, 250));
    }

    // 購読を先に張る。読み込み中に発生したイベントを取りこぼさない。
    unlisten?.();
    unlisten = await listen<CoreEvent>(CORE_EVENT, (e) => applyEvent(e.payload));

    await refreshAll();
    // 購読は上で張ってあるので、読んでいる間に届いた発話は投影に積まれている。読んだ結果で
    // 丸ごと置き換えず、後ろへ残す（Spec 77 N13）。
    const fetched = await ipc.listMessages(MESSAGE_LIMIT);
    state.messages = mergeFetchedMessages(fetched, state.messages, MESSAGE_LIMIT);
    // 波の再投影（Spec 08）。リスナーは上で登録済みなので、この取得中に
    // 飛んだ event は取りこぼさない。同じ波が両経路から来たら upsert が合流する。
    for (const wave of await ipc.listPlanWaves()) {
      upsertPlanWave(wave);
    }
    // 盤の写しも同じ順（購読 → 一覧 → 合流）。取得中に終わったターンを走っている状態へ戻さない
    // のは合流の側（Spec 88 凍結 5）。
    state.activity = mergeRequests(state.activity, await ipc.listActivity(), state.planWaves);
    state.workspace = await ipc.workspacePath();
    // 開いている会話（Spec 12）。一覧はダイアログを開くまで引かない。
    state.currentSessionId = await ipc.currentSession();
    // 表示言語（Spec 13）。world.json で確定済みの値を映す — 覆いが外れる前に
    // 当てることで、確定言語と違う文言が一瞬見える継ぎ目を作らない。
    setLocale(await ipc.getLanguage());
    // 利用者の呼び名とアイコン（Spec 19）。会話ペインの自分の行に出るので、
    // 覆いが外れる前に当てておく（言語と同じ理由）。
    state.commandRequests = await ipc.listCommandRequests();
    state.userName = await ipc.getUserName();
    const userIconBytes = await ipc.getUserIcon();
    state.userIcon =
      userIconBytes && userIconBytes.length ? iconUrlOf(userIconBytes) : null;
    // 扉（Spec 25）。**起動時に 1 回読めば足りる** — 状態が変わる点は
    // 起動・設定の適用・合鍵の作り直しの 3 つで、どれもこの composable を通る。
    // 定期的に引き直す理由が無い（`refreshAll` にも混ぜない）。
    state.mcpHost = await ipc.mcpHostStatus();
    // 目標（Spec 92）。タイトルバーのバッジ（承認待ちの提案）が読む。待たない — 読めなくても起動は進める。
    void refreshGoals();
    void refreshGoalSuggestions();
    // 起動と終了（Spec 69）。閉じる経路が読むので、設定ダイアログを開く前に持っておく。
    state.startup = await ipc.getStartupSettings();
    // 計画の確認を飛ばすスイッチと既定の検証役（Spec 53）。スイッチは起動直後なら
    // 必ず OFF だが、画面の再読み込み（コアは生きている）では ON のことがあるので読む。
    state.planReviewBypass = await ipc.getPlanReviewBypass();
    state.runApproval = await ipc.getRunApproval();
    // 端末に覚えたスイッチ（2026-09-27 利用者裁定）。コアは起動のたびに既定へ戻るので、
    // 覚えた値と違えば設定し直す。画面の再読み込み（コアは生きている）では同じ値なので
    // 何も呼ばない。**失敗しても起動は止めない**（既定 = 確認あり の側に残るだけ）。
    const remembered = loadSwitchMemory();
    try {
      if (
        remembered.planReviewBypass !== undefined &&
        remembered.planReviewBypass !== state.planReviewBypass
      ) {
        await ipc.setPlanReviewBypass(remembered.planReviewBypass);
        state.planReviewBypass = remembered.planReviewBypass;
      }
      if (remembered.runApproval !== undefined && remembered.runApproval !== state.runApproval) {
        await ipc.setRunApproval(remembered.runApproval);
        state.runApproval = remembered.runApproval;
      }
    } catch (error) {
      console.warn("restoring the status bar switches failed", error);
    }
    state.defaultVerifier = await ipc.getDefaultVerifier();
    // 外部クライアントの呼び名とアイコン（Spec 25）。会話ペインの外部の行に
    // 出るので、覆いが外れる前に当てておく（利用者の呼び名と同じ理由）。
    state.externalName = await ipc.getExternalName();
    const externalIconBytes = await ipc.getExternalIcon();
    state.externalIcon =
      externalIconBytes && externalIconBytes.length ? iconUrlOf(externalIconBytes) : null;
    state.ready = true;
  } catch (error) {
    // 再試行できるよう、失敗時はフラグを戻す。
    initialized = false;
    state.initError = toErrorPayload(error);
  }
}

export function useOrchestrator() {
  const init = initialize;

  return {
    state: readonly(state) as Readonly<OrchestratorState>,

    init,

    /**
     * 画面右上の通知を出す。IPC を通らない UI 層の操作
     * （プラグイン呼び出しなど）が失敗したときの表面化に使う。
     * ハンドラ内の例外を素通しにすると Vue の ErrorBoundary まで昇り、
     * 無関係な区画が「表示に失敗しました」ごと落ちる。
     */
    /** 目標の一覧を取り直す（スケジュールのダイアログが操作の後に呼ぶ）。 */
    refreshGoals,
    refreshGoalSuggestions,

    notify(level: Toast["level"], title: string, detail?: string): void {
      pushToast(level, title, detail);
    },

    /**
     * 会話ペインの添付の写しを、人が選んだ場所へ保存する（2026-12-07 — 「保存…」）。
     *
     * 保存ダイアログはコア側で開くので、ここは結果を通知へ写すだけ。保存したら保存先を出し、
     * 保持期間で消えていたらそう言う。**取り消しは黙る**（閉じた本人が知っている）。
     */
    async saveAttachment(id: string, fileName: string): Promise<void> {
      const result = await guard("orchestrator.op.saveAttachment", () =>
        ipc.saveAttachmentAs(id, fileName),
      );
      if (!succeeded(result)) return;
      if (result.outcome === "saved") {
        pushToast("info", i18n.global.t("chat.attachmentSaved"), result.path);
      } else if (result.outcome === "missing") {
        pushToast("error", i18n.global.t("chat.attachmentDeleted"));
      }
    },

    async refreshAll(): Promise<void> {
      await guard("orchestrator.op.refresh", refreshAll);
    },

    /** 選択中のエージェントを切り替える。 */
    select(agentId: AgentId | null): void {
      state.selectedAgentId = agentId;
    },

    /** 選択中のエージェント（無ければ `null`）。 */
    selected(): AgentSnapshot | null {
      return state.agents.find((a) => a.id === state.selectedAgentId) ?? null;
    },

    /**
     * カードの失敗理由を閉じる（表示だけ。IPC は通らない）。
     *
     * コアの `last_error` は残す — **消えるのは画面の 1 枚で、事実ではない**。
     * 次の `agentFailed` で自動的に開き直る。
     */
    dismissError(agentId: AgentId): void {
      if (!state.dismissedErrors.includes(agentId)) {
        state.dismissedErrors.push(agentId);
      }
    },

    /** カードに失敗理由を出すか（`AgentCard` の表示条件の 1 実装）。 */
    showsError(agent: AgentSnapshot): boolean {
      return agent.lastError !== null && !state.dismissedErrors.includes(agent.id);
    },

    async toggleRunning(agentId: AgentId, running: boolean): Promise<void> {
      // 楽観的に状態を進める。トグルの反応が LLM の応答待ちに引きずられないように。
      // 確定値は mutate の再同期が上書きする。
      patchAgent(agentId, { status: running ? "starting" : "stopping" });
      await mutate(running ? "orchestrator.op.start" : "orchestrator.op.stop", () =>
        ipc.setAgentRunning(agentId, running),
      );
    },

    /**
     * 飛行中のターンを打ち切る（Spec 10 — 会話ペインの停止ボタン）。
     *
     * 検知は周回境界（飛行中の LLM 呼び出しは完走する）なので、押した瞬間には
     * 止まらない。その間の「押せている」表示は `interruptPending` が担い、
     * `turnInterrupted` か typing の終了で解除される。
     */
    async interruptTurn(agentId: AgentId): Promise<void> {
      state.interruptPending[agentId] = true;
      await mutate("orchestrator.op.interruptTurn", () => ipc.interruptTurn(agentId));
    },

    /**
     * 村の飛行中ターンを全部打ち切る（Spec 10 — 全体停止）。
     *
     * 要求中の表示は今まさに飛行中の面々にだけ立てる。飛行していない
     * エージェントは切られないので、立てると解除する契機が来ない。
     */
    async interruptAll(): Promise<void> {
      for (const agentId of Object.keys(state.typing)) {
        state.interruptPending[agentId] = true;
      }
      await mutate("orchestrator.op.interruptAll", () => ipc.interruptAll());
    },

    /**
     * 承認待ちの計画を、人が編集した最終形で配送する（Spec 43）。
     *
     * 成否は戻り値で読む（`mutate` は失敗をトーストにして `FAILED` を返す）。
     * 成功の投影は event（`planWaveStarted`）が運ぶので、ここでは何も書かない。
     */
    async dispatchPlanWave(
      planId: number,
      tasks: PlanTaskInput[],
      /** 計画の確認パネルで選んだ検証役（Spec 53）。`null` = なし。村の既定は読まない。 */
      verifier: AgentId | null = null,
    ): Promise<boolean> {
      const result = await mutate("orchestrator.op.dispatchPlan", () =>
        ipc.dispatchPlanWave(planId, tasks, verifier),
      );
      return result !== FAILED;
    },

    /**
     * 計画の確認を飛ばすスイッチを切り替える（Spec 53 — ステータスバー）。
     *
     * 投影はイベント（`planReviewBypassChanged`）でも届くが、**成功した時点で先に
     * 書く**（押した直後の見た目をイベントの到着に待たせない）。
     */
    async setPlanReviewBypass(on: boolean): Promise<boolean> {
      const done = await mutate("orchestrator.op.setPlanReviewBypass", () =>
        ipc.setPlanReviewBypass(on),
      );
      if (succeeded(done)) {
        state.planReviewBypass = on;
        rememberSwitch({ planReviewBypass: on });
      }
      return succeeded(done);
    },

    /**
     * コマンドの承認モードを切り替える（Spec 61 — ステータスバー）。
     * 成功した値だけを端末に覚える（コアが受け入れなかった値を次の起動で戻さない）。
     */
    async setRunApproval(mode: RunApproval): Promise<boolean> {
      const done = await mutate("orchestrator.op.setRunApproval", () => ipc.setRunApproval(mode));
      if (succeeded(done)) {
        state.runApproval = mode;
        rememberSwitch({ runApproval: mode });
      }
      return succeeded(done);
    },

    /** 束ねの既定の検証役を保存する（Spec 53）。`null` で「なし」へ戻す。 */
    async setDefaultVerifier(agentId: AgentId | null): Promise<boolean> {
      const done = await mutate("orchestrator.op.saveDefaultVerifier", () =>
        ipc.setDefaultVerifier(agentId),
      );
      if (succeeded(done)) state.defaultVerifier = agentId;
      return succeeded(done);
    },

    /** 承認待ちの計画を破棄する（Spec 43）。配送は一度も起きない。 */
    async discardPlanWave(planId: number): Promise<boolean> {
      const result = await mutate("orchestrator.op.discardPlan", () =>
        ipc.discardPlanWave(planId),
      );
      return result !== FAILED;
    },

    /**
     * 一括起動 / 一括停止（左ペインヘッダの ▶ / ■）。
     *
     * 対象の決定は `lib/batchStart.ts` の純関数が持ち、ここは配送だけを担う。
     *
     * **1 体ずつ順に叩く。** 並列にすると N 体ぶんの `refreshAll` が同時に
     * 走って世代ガードの取り直し合戦になり、しかも失敗が同時に N 個の
     * トーストとして出る。起動要求そのものは即座に返る（実際の立ち上げは
     * コア側で非同期に進む）ので、直列でも待ち時間は増えない。
     */
    async runBatch(agentIds: readonly AgentId[], running: boolean): Promise<void> {
      for (const agentId of agentIds) {
        patchAgent(agentId, { status: running ? "starting" : "stopping" });
      }
      for (const agentId of agentIds) {
        await mutate(
          running ? "orchestrator.op.batchStart" : "orchestrator.op.batchStop",
          () => ipc.setAgentRunning(agentId, running),
        );
      }
    },

    /**
     * 一括起動の対象に含めるかを切り替える（永続。`world.json` へ入る）。
     *
     * **稼働状態は変えない。** この 2 つを混ぜないことが本機構の要点で、
     * 「今は止まっているが、次の一括起動では起こしたい」を表現できるように
     * するための分離である。
     *
     * 保存は `updateAgent`（spec 全体の差し替え）を通す。専用の IPC を
     * 足さないのは、1 フィールドごとにコマンドを増やすと同期させる箇所が
     * 増えるだけだから。
     */
    async setBatchStart(agentId: AgentId, batchStart: boolean): Promise<void> {
      const current = state.agents.find((a) => a.id === agentId);
      if (!current) return;
      // 楽観的に反映する（チェックの手応えを IPC 往復に待たせない）。
      patchAgent(agentId, { batchStart });
      // 全欄の複写は snapshotToSpec の 1 実装（Spec 29 D4）。
      // 「写さないと保存のたびに欄が既定へ戻る」の規律はあちらが持つ。
      await mutate("orchestrator.op.saveBatchStart", () =>
        ipc.updateAgent(snapshotToSpec(current, { batchStart })),
      );
    },

    async createAgent(spec: AgentSpec): Promise<AgentSnapshot | null> {
      const created = await mutate("orchestrator.op.createAgent", () =>
        ipc.createAgent(spec),
      );
      return succeeded(created) ? created : null;
    },

    async updateAgent(spec: AgentSpec): Promise<void> {
      await mutate("orchestrator.op.saveAgent", () => ipc.updateAgent(spec));
    },

    // ---- グループ（Spec 51） ------------------------------------------------

    /** グループを新設する。id はコアが発行する。成功したら一覧を取り直す。 */
    async createGroup(name: string): Promise<AgentGroup | null> {
      const created = await mutate("orchestrator.op.createGroup", () => ipc.createGroup(name));
      return succeeded(created) ? created : null;
    },

    /** 改名 / 全体 ▶ のスイッチ。楽観的に反映して保存する。 */
    async upsertGroup(group: AgentGroup): Promise<boolean> {
      const index = state.groups.findIndex((g) => g.id === group.id);
      if (index >= 0) state.groups[index] = { ...group };
      const result = await mutate("orchestrator.op.saveGroup", () => ipc.upsertGroup(group));
      return succeeded(result);
    },

    /**
     * グループの並びを振り直す。見た目を先に動かしてから保存する（`commitDrop` と同じ操作感）。
     * 並べ直しは `reorderGroupIds` の 1 実装 — コアの `reorder_groups` と同じ規則（1 つも失わない）。
     */
    async reorderGroups(order: GroupId[]): Promise<boolean> {
      const ids = reorderGroupIds(
        state.groups.map((g) => g.id),
        order,
      );
      const byId = new Map(state.groups.map((g) => [g.id, g]));
      state.groups = ids.map((id) => byId.get(id)!);
      const result = await mutate("orchestrator.op.saveGroup", () => ipc.reorderGroups(ids));
      return succeeded(result);
    },

    /** グループを削除する。個体の `groupId` には触らない（凍結 3）。 */
    async deleteGroup(groupId: GroupId): Promise<boolean> {
      const result = await mutate("orchestrator.op.deleteGroup", () => ipc.deleteGroup(groupId));
      return succeeded(result);
    },

    /**
     * drop の確定（凍結 8）。並びと所属を楽観的に反映してから IPC 1 本で永続化する。
     * `reorder` と同じく見た目を先に動かす（操作感）。
     */
    async commitDrop(
      order: AgentId[],
      regroup: { id: AgentId; groupId: GroupId | null } | null,
    ): Promise<void> {
      order.forEach((id, index) => patchAgent(id, { order: index }));
      if (regroup) patchAgent(regroup.id, { groupId: regroup.groupId });
      state.agents.sort((a, b) => a.order - b.order);
      await mutate("orchestrator.op.commitDrop", () => ipc.commitAgentDrop(order, regroup));
    },

    // ---- 判断役（Spec 62） --------------------------------------------------

    /** 判断役を作る。id は呼び手が 2 つの一覧をまたいで導く（`deriveId`）。 */
    async createJudge(spec: JudgeSpec): Promise<boolean> {
      const result = await mutate("orchestrator.op.createJudge", () => ipc.createJudge(spec));
      return succeeded(result);
    },

    /** 表示名と並びを差し替える。 */
    async updateJudge(spec: JudgeSpec): Promise<boolean> {
      const result = await mutate("orchestrator.op.saveJudge", () => ipc.updateJudge(spec));
      return succeeded(result);
    },

    /** 判断役を消す（線・座標・`judges/<id>/` も）。 */
    async deleteJudge(judgeId: AgentId): Promise<boolean> {
      const result = await mutate("orchestrator.op.deleteJudge", () => ipc.deleteJudge(judgeId));
      return succeeded(result);
    },

    async deleteAgent(agentId: AgentId): Promise<void> {
      const done = await mutate("orchestrator.op.deleteAgent", () =>
        ipc.deleteAgent(agentId),
      );
      if (succeeded(done) && state.selectedAgentId === agentId) {
        state.selectedAgentId = null;
      }
    },

    async setConnections(agentId: AgentId, targets: AgentId[]): Promise<void> {
      await mutate("orchestrator.op.setConnections", () =>
        ipc.setConnections(agentId, targets),
      );
    },

    async setTopologyPosition(
      agentId: AgentId,
      position: TopologyPosition,
    ): Promise<void> {
      await mutate("orchestrator.op.savePosition", () =>
        ipc.setTopologyPosition(agentId, position),
      );
    },

    /** 複数ノードの座標をまとめて保存する（地図の「重なりをほどく」）。 */
    async setTopologyPositions(positions: Record<AgentId, TopologyPosition>): Promise<void> {
      await mutate("orchestrator.op.savePosition", () => ipc.setTopologyPositions(positions));
    },

    async reorder(order: AgentId[]): Promise<void> {
      // 並び替えは即座に見た目へ反映しないと操作感が壊れるので、先に order を振る。
      order.forEach((id, index) => patchAgent(id, { order: index }));
      state.agents.sort((a, b) => a.order - b.order);
      await mutate("orchestrator.op.reorder", () => ipc.reorderAgents(order));
    },

    /**
     * 成否を返す。呼び出し側（ダイアログ）は成功時だけ「保存しました」を
     * 出す — 失敗時はエラートーストが出るので、そこへ成功表示を重ねると
     * 画面が矛盾する。
     */
    async upsertTemplate(template: ModelTemplate): Promise<boolean> {
      const done = await mutate("orchestrator.op.saveTemplate", () =>
        ipc.upsertModelTemplate(template),
      );
      return done !== FAILED;
    },

    /**
     * API キーを OS の資格情報ストアへ預ける。
     *
     * 秘密は引数として通り抜けるだけで、ストアには入れない。
     * ここへ控えを持つと、値を保持しない設計が UI 層で崩れる。
     */
    async setCredential(templateId: string, secret: string): Promise<boolean> {
      const done = await mutate("orchestrator.op.setCredential", () =>
        ipc.setModelCredential(templateId, secret),
      );
      if (succeeded(done)) {
        pushToast("info", i18n.global.t("orchestrator.credentialSaved"));
        // 退避の通知は「もう解決したかもしれない」ので、次の失敗で出し直す。
        reportedDegradations.clear();
      }
      return succeeded(done);
    },

    /** API キーを資格情報ストアから削除する。 */
    async clearCredential(templateId: string): Promise<boolean> {
      const done = await mutate("orchestrator.op.clearCredential", () =>
        ipc.clearModelCredential(templateId),
      );
      if (succeeded(done)) reportedDegradations.clear();
      return succeeded(done);
    },

    async deleteTemplate(templateId: string): Promise<void> {
      await mutate("orchestrator.op.deleteTemplate", () =>
        ipc.deleteModelTemplate(templateId),
      );
    },

    /** MCP の宣言を保存し、その場で接続し直す。 */
    async saveMcpConfig(config: McpConfig): Promise<boolean> {
      const done = await mutate("orchestrator.op.saveMcp", () =>
        ipc.writeMcpConfig(config),
      );
      if (succeeded(done)) {
        pushToast(
          "info",
          i18n.global.t("orchestrator.mcpReconnected"),
          i18n.global.t("orchestrator.mcpReconnectedDetail"),
        );
      }
      return succeeded(done);
    },

    /** 設定を変えずに MCP へ繋ぎ直す。 */
    async reloadMcp(): Promise<boolean> {
      const done = await mutate("orchestrator.op.reloadMcp", () => ipc.reloadMcp());
      return succeeded(done);
    },

    /** 村の条例を保存する。次の発話から全エージェントに反映される。 */
    async saveOrdinance(content: string): Promise<boolean> {
      const done = await mutate("orchestrator.op.saveOrdinance", () =>
        ipc.writeOrdinance(content),
      );
      if (succeeded(done)) {
        pushToast(
          "info",
          i18n.global.t("orchestrator.ordinanceSaved"),
          i18n.global.t("orchestrator.ordinanceSavedDetail"),
        );
      }
      return succeeded(done);
    },

    /**
     * アイコンを保存する。`bytes` は UI 側で WebP へ変換済みであること。
     * 成功したらキャッシュを手元のバイト列で直接更新する（再フェッチしない）。
     */
    async setAgentIcon(agentId: AgentId, bytes: Uint8Array): Promise<boolean> {
      const done = await mutate("orchestrator.op.saveIcon", () =>
        ipc.setAgentIcon(agentId, Array.from(bytes)),
      );
      if (succeeded(done)) {
        const old = state.icons[agentId];
        if (old) URL.revokeObjectURL(old);
        state.icons[agentId] = iconUrlOf(Array.from(bytes));
      }
      return succeeded(done);
    },

    /**
     * 判断待ちの要求を引き直す（Spec 20）。
     *
     * 承認画面を開いたときと、承認・却下のあとに呼ぶ。**`mutate` の
     * `refreshAll` には混ぜない** — 承認画面を開いていない間は誰も見ないので、
     * 全操作のたびに全個体の run.json を読むのは払いすぎ。
     */
    refreshCommandRequests,

    /**
     * 判断待ちの 1 件を承認する（Spec 20）。粒度は `open` だけで決まる。
     *
     * 戻りが `"notFound"` なら**許容は 1 行も増えていない** — 押し出しなどで
     * 一覧から消えた後に押された。呼び出し側が一覧を引き直して告げる。
     */
    async approveCommand(
      agentId: AgentId,
      command: string,
      args: string[],
      open: boolean,
    ): Promise<ApprovalOutcome | null> {
      const outcome = await mutate("orchestrator.op.approveCommand", () =>
        ipc.approveCommand(agentId, command, args, open),
      );
      if (!succeeded(outcome)) return null;
      await this.refreshCommandRequests();
      return outcome;
    },

    /** 判断待ちの 1 件を却下する（Spec 20）。`deny` へ入る。 */
    async rejectCommand(
      agentId: AgentId,
      command: string,
      args: string[],
      open: boolean,
    ): Promise<ApprovalOutcome | null> {
      const outcome = await mutate("orchestrator.op.rejectCommand", () =>
        ipc.rejectCommand(agentId, command, args, open),
      );
      if (!succeeded(outcome)) return null;
      await this.refreshCommandRequests();
      return outcome;
    },

    /**
     * 承認の直後に続きを走らせる（Spec 56）。真なら配送できた。
     *
     * **承認とは別の操作。** 呼ぶ側は `approveCommand` が成功してから呼び、
     * ここが偽を返しても**承認は取り消さない** — 人が押した判断を配送の失敗で
     * 巻き戻さない（D8）。失敗の通知は `mutate` のトーストが出すので、
     * 呼ぶ側は「承認だけは残った」ことを画面で言い足す。
     *
     * **一覧は引き直さない** — `run.json` はこの経路で 1 文字も変わらない
     * （直前の `approveCommand` が既に引き直している）。
     */
    /**
     * 担当が出した「次の回」の提案を承認する（Spec 92）。会話ペインの帯が呼ぶ。
     *
     * 目標のタブと同じ IPC。`continueSession` が真なら、作る予定は開いている会話に続ける。
     * **`mutate` を通さない** — 変わるのは目標と予定だけで、全状態の取り直しは要らない。
     * 目標は `goalChanged` でも取り直されるが、帯がすぐ消えるようにここでも取り直す。
     */
    async approveGoalProposal(goalId: string, continueSession: boolean): Promise<boolean> {
      const done = await guard("orchestrator.op.approveGoalProposal", () =>
        ipc.approveGoalProposal(goalId, continueSession),
      );
      await refreshGoals();
      return succeeded(done);
    },
    /** 提案を却下する（予定は増えない）。 */
    async rejectGoalProposal(goalId: string): Promise<boolean> {
      const done = await guard("orchestrator.op.rejectGoalProposal", () =>
        ipc.rejectGoalProposal(goalId),
      );
      await refreshGoals();
      return succeeded(done);
    },
    /** 目標の案をそのまま承認する（Spec 93。会話ペインの帯が呼ぶ）。最初の 1 回は「次の回の提案」に入る。 */
    async acceptGoalSuggestion(id: string): Promise<boolean> {
      const done = await guard("orchestrator.op.acceptGoalSuggestion", () => ipc.acceptGoalSuggestion(id, null));
      await Promise.all([refreshGoals(), refreshGoalSuggestions()]);
      return succeeded(done);
    },
    /** 目標の案を却下する。 */
    async dismissGoalSuggestion(id: string): Promise<boolean> {
      const done = await guard("orchestrator.op.dismissGoalSuggestion", () => ipc.dismissGoalSuggestion(id));
      await refreshGoalSuggestions();
      return succeeded(done);
    },
    async resumeAfterApproval(agentId: AgentId): Promise<boolean> {
      const done = await mutate("orchestrator.op.resumeAfterApproval", () =>
        ipc.resumeAfterApproval(agentId),
      );
      return succeeded(done);
    },
    /**
     * 利用者の呼び名を保存する（Spec 19）。`null` で既定へ戻す。
     *
     * **書式の検査はコアに任せる。** フロントで先回りすると同じ規律が 2 箇所に
     * 生え、片方だけ直したときに画面とコアが食い違う（`run.json` の
     * `resolve_in_work_dir` と同じ判断）。
     */
    async setUserName(name: string | null): Promise<boolean> {
      const done = await mutate("orchestrator.op.saveUserName", () =>
        ipc.setUserName(name),
      );
      if (succeeded(done)) state.userName = name;
      return succeeded(done);
    },

    /**
     * 扉の ON / OFF とポートを適用する（Spec 25）。
     *
     * **投影を持つので `orchestrator` 経由にする** — ステータスバーが
     * `state.mcpHost` を読むため、生の `ipc` で呼ぶと画面の片方だけが古くなる
     * （Spec 19 P3 の「使い分けの基準は投影を持つか」）。
     *
     * `null` を返すのは失敗したときだけ。**bind の失敗は失敗ではない** —
     * 設定は保存されており、開かなかった理由は `lastError` に載る。
     */
    async setMcpHost(enabled: boolean, port: number): Promise<McpHostStatus | null> {
      const status = await ipc.setMcpHost(enabled, port);
      state.mcpHost = status;
      return status;
    },

    /**
     * 起動と終了の端末側の設定を保存する（Spec 69）。**投影を持つので `orchestrator` 経由** —
     * 閉じる経路（`App.vue`）が `state.startup` を読む。書けなければ例外で、`state.startup` は変えない。
     */
    async setStartupSettings(next: StartupSettings): Promise<StartupSettings> {
      const saved = await ipc.setStartupSettings(next);
      state.startup = saved;
      return saved;
    },

    /** 扉の合鍵を作り直す（開いていれば新しい鍵で開き直す）。 */
    async regenerateMcpHostToken(): Promise<McpHostStatus> {
      const status = await ipc.regenerateMcpHostToken();
      state.mcpHost = status;
      return status;
    },

    /** 利用者のアイコンを保存する。`bytes` は UI 側で WebP へ変換済みであること。 */
    async setUserIcon(bytes: Uint8Array): Promise<boolean> {
      const done = await mutate("orchestrator.op.saveIcon", () =>
        ipc.setUserIcon(Array.from(bytes)),
      );
      if (succeeded(done)) {
        if (state.userIcon) URL.revokeObjectURL(state.userIcon);
        state.userIcon = iconUrlOf(Array.from(bytes));
      }
      return succeeded(done);
    },

    /**
     * 外部クライアントの呼び名を保存する（Spec 25）。`null` で未設定へ戻す。
     *
     * **次のターンの封筒から効く。** 設定すると、サーヴァントが読む送り手名が
     * 自己申告から人の決めた値へ変わる（`clientInfo.name` は攻撃者が書ける
     * 唯一の経路なので、設定はそれを閉じる側に効く）。
     */
    async setExternalName(name: string | null): Promise<boolean> {
      const done = await mutate("orchestrator.op.saveExternalName", () =>
        ipc.setExternalName(name),
      );
      if (succeeded(done)) state.externalName = name;
      return succeeded(done);
    },

    /** 外部クライアントのアイコンを保存する（WebP へ変換済みであること）。 */
    async setExternalIcon(bytes: Uint8Array): Promise<boolean> {
      const done = await mutate("orchestrator.op.saveIcon", () =>
        ipc.setExternalIcon(Array.from(bytes)),
      );
      if (succeeded(done)) {
        if (state.externalIcon) URL.revokeObjectURL(state.externalIcon);
        state.externalIcon = iconUrlOf(Array.from(bytes));
      }
      return succeeded(done);
    },

    /** 外部クライアントのアイコンを削除する。 */
    async clearExternalIcon(): Promise<boolean> {
      const done = await mutate("orchestrator.op.clearIcon", () =>
        ipc.clearExternalIcon(),
      );
      if (succeeded(done)) {
        if (state.externalIcon) URL.revokeObjectURL(state.externalIcon);
        state.externalIcon = null;
      }
      return succeeded(done);
    },

    /** 利用者のアイコンを削除する。 */
    async clearUserIcon(): Promise<boolean> {
      const done = await mutate("orchestrator.op.clearIcon", () =>
        ipc.clearUserIcon(),
      );
      if (succeeded(done)) {
        if (state.userIcon) URL.revokeObjectURL(state.userIcon);
        state.userIcon = null;
      }
      return succeeded(done);
    },

    /** アイコンを削除する。 */
    async clearAgentIcon(agentId: AgentId): Promise<boolean> {
      const done = await mutate("orchestrator.op.clearIcon", () =>
        ipc.clearAgentIcon(agentId),
      );
      if (succeeded(done)) {
        const old = state.icons[agentId];
        if (old) URL.revokeObjectURL(old);
        state.icons[agentId] = null;
      }
      return succeeded(done);
    },

    async readConfig(agentId: AgentId, kind: ConfigFileKind): Promise<string | null> {
      const text = await guard("orchestrator.op.readConfig", () =>
        ipc.readAgentConfig(agentId, kind),
      );
      return succeeded(text) ? text : null;
    },

    async writeConfig(
      agentId: AgentId,
      kind: ConfigFileKind,
      content: string,
    ): Promise<boolean> {
      const done = await mutate("orchestrator.op.saveConfig", () =>
        ipc.writeAgentConfig(agentId, kind, content),
      );
      if (succeeded(done)) pushToast("info", i18n.global.t("orchestrator.saved"));
      return succeeded(done);
    },

    async send(
      agentId: AgentId,
      content: string,
      attachments?: AttachmentPayload[],
      quoteIds?: string[],
      attachmentRefs?: string[],
      /** `/名前` で呼んだスキル（Spec 83）。名前だけ。 */
      skill?: string,
      /** 「止めて送る」（Spec 91 D3）。真なら、宛先の今のターンを止めてから次のターンとして送る。 */
      stopFirst?: boolean,
    ): Promise<boolean> {
      // 発話は MessageSent イベントで届くので、ここでの再同期は
      // 送信が拒否された場合に一覧を正しく戻すために効く。
      //
      // **成否を返す**（Spec 58）— 入力欄は送る前に下書きを消すので、拒否されたときに
      // 文面・添付・参照を戻すには、呼び手が成否を知る必要がある。`mutate` は例外を
      // 飲んでトーストを出すので、ここで見るのは戻り値。
      const done = await mutate("orchestrator.op.send", () =>
        ipc.sendUserMessage(agentId, content, undefined, attachments, quoteIds, attachmentRefs, skill, stopFirst),
      );
      return succeeded(done);
    },

    /**
     * 新しい会話を開く（新規チャット）。表示は conversationCleared が消し、
     * sessionSwitched が新しい会話を載せる。
     *
     * **前の会話は捨てられずディスクに残る**（Spec 12）。
     */
    async newChat(): Promise<void> {
      const done = await guard("orchestrator.op.newChat", () =>
        ipc.resetConversation(),
      );
      if (succeeded(done)) {
        pushToast(
          "info",
          i18n.global.t("orchestrator.newChatOpened"),
          i18n.global.t("orchestrator.newChatOpenedDetail"),
        );
      }
    },

    // ---- 会話（セッション。Spec 12） ---------------------------------------

    /** 会話一覧を取り直す。一覧ダイアログを開いたときに呼ぶ。 */
    async refreshSessions(): Promise<void> {
      const listed = await guard("orchestrator.op.listSessions", () =>
        ipc.listSessions(),
      );
      if (succeeded(listed)) state.sessions = listed;
    },

    /**
     * 保存されている会話を開き直す。
     *
     * **処理中でも開ける**（Spec 75 D11）。処理の答えは依頼した会話へ書かれるので、
     * 開く会話に無関係な答えが混ざらない。
     */
    async resumeSession(sessionId: string): Promise<boolean> {
      const done = await guard("orchestrator.op.resumeSession", () =>
        ipc.resumeSession(sessionId),
      );
      return succeeded(done);
    },

    /**
     * 知らせの「開く」（Spec 75 D10）。その会話を開き、開けたら知らせを閉じる
     * （`sessionSwitched` でも閉じるが、もう開いている会話を指していた場合に残らないように）。
     */
    async openNoticedSession(toast: Toast): Promise<void> {
      const sessionId = toast.openSessionId;
      if (!sessionId) return;
      if (sessionId !== state.currentSessionId) {
        const done = await guard("orchestrator.op.resumeSession", () =>
          ipc.resumeSession(sessionId),
        );
        if (!succeeded(done)) return;
      }
      dismissSessionNotice(sessionId);
      dismissToast(toast.id);
    },

    /** 会話の表示名（一覧の表題。無ければ ID の末尾）。 */
    sessionTitle,

    /**
     * 会話の名前を書き換える（Spec 79 D3）。空なら自動の表題に戻る。成功したら一覧を取り直す
     * （知らせの見出しも `state.sessions` から引くので、改名がそちらにも届く）。
     */
    async renameSession(sessionId: string, title: string): Promise<boolean> {
      const done = await guard("orchestrator.op.renameSession", () =>
        ipc.renameSession(sessionId, title),
      );
      if (!succeeded(done)) return false;
      const listed = await guard("orchestrator.op.listSessions", () => ipc.listSessions());
      if (succeeded(listed)) state.sessions = listed;
      return true;
    },

    /** 会話の末尾の発話（Spec 79 D6）。読めなかったら `null`（空の会話の `[]` と分ける）。 */
    async sessionPreview(sessionId: string): Promise<AgentMessage[] | null> {
      const messages = await guard("orchestrator.op.sessionPreview", () =>
        ipc.sessionPreview(sessionId),
      );
      return succeeded(messages) ? messages : null;
    },

    /**
     * 会話の中の図の根（Spec 80）。ターンが記録されるたびに会話ペインが取り直すので `guard` を通さない
     * （失敗のたびに通知を積まない）。失敗は投げ、呼び手が前の写しを残す。
     */
    causalRoots(sessionId: string): Promise<CausalRoot[]> {
      return ipc.causalRoots(sessionId);
    },

    /** 1 依頼の因果の図（Spec 80）。読めなかったら `null`。 */
    async causalTimeline(sessionId: string, rootId: string): Promise<TimelineView | null> {
      const view = await guard("orchestrator.op.causalTimeline", () =>
        ipc.causalTimeline(sessionId, rootId),
      );
      return succeeded(view) ? view : null;
    },

    /**
     * 処理の残っている会話の ID（Spec 79 D5）。会話一覧が 2 秒ごとに呼ぶので `guard` を通さない
     * （失敗のたびに通知を積まない）。失敗は投げ、`startBusyPolling` が前の写しを残す。
     */
    busySessions(): Promise<string[]> {
      return ipc.listBusySessions();
    },

    /** 分岐できる地点（その会話のユーザー発話）。 */
    async forkPoints(sessionId: string): Promise<ForkPoint[]> {
      const points = await guard("orchestrator.op.forkPoints", () =>
        ipc.listForkPoints(sessionId),
      );
      return succeeded(points) ? points : [];
    },

    /** `atSeq` まで含めて複製し、複製した側を開く。元は不変のまま残る。 */
    async forkSession(sessionId: string, atSeq: number): Promise<boolean> {
      const done = await guard("orchestrator.op.forkSession", () =>
        ipc.forkSession(sessionId, atSeq),
      );
      if (succeeded(done)) {
        pushToast(
          "info",
          i18n.global.t("orchestrator.sessionForked"),
          i18n.global.t("orchestrator.sessionForkedDetail"),
        );
      }
      return succeeded(done);
    },

    /**
     * 会話を消す。開いている会話を消した場合は次の会話へ切り替わる。
     *
     * その会話にまだ処理が残っている（受信箱で待っている依頼・飛行中のターン・承認待ちの計画・
     * 予定の後処理・要約）とコアが `SESSION_BUSY` で拒む（Spec 75 D11）。開いているかを問わない。
     * 拒否の文面は guard がそのまま出す。
     */
    async deleteSession(sessionId: string): Promise<boolean> {
      const done = await guard("orchestrator.op.deleteSession", () =>
        ipc.deleteSession(sessionId),
      );
      if (succeeded(done)) {
        // 消した会話を指す知らせを閉じる — 残すと「開く」が無い会話を開きに行く。
        // 承認待ちの印はコアが削除と同時に外し、`approvalStopped` で承認画面が取り直す。
        dismissSessionNotice(sessionId);
        // 消した会話の依頼文を作業状況の盤に残さない（Spec 88 凍結 8。コアの写しも同時に外れる）。
        state.activity = state.activity.filter((request) => request.sessionId !== sessionId);
        const listed = await guard("orchestrator.op.listSessions", () =>
          ipc.listSessions(),
        );
        if (succeeded(listed)) state.sessions = listed;
        pushToast("info", i18n.global.t("orchestrator.sessionDeleted"));
      }
      return succeeded(done);
    },

    /**
     * いまの会話を要約して続ける（Spec 12 P4）。
     *
     * サーヴァント 1 体につき 1 回 LLM を呼ぶので、**押した時点でトークンを使う**。
     * 呼び出し中は数十秒かかりうるため、開始した事実も通知に出す。
     */
    async summarize(): Promise<void> {
      pushToast(
        "info",
        i18n.global.t("orchestrator.summarizing"),
        i18n.global.t("orchestrator.summarizingDetail"),
      );
      const count = await guard("orchestrator.op.summarize", () =>
        ipc.summarizeSession(),
      );
      if (!succeeded(count)) return;
      if (count === 0) {
        pushToast(
          "info",
          i18n.global.t("orchestrator.summarizeEmpty"),
          i18n.global.t("orchestrator.summarizeEmptyDetail"),
        );
        return;
      }
      pushToast(
        "info",
        i18n.global.t("orchestrator.summarized", { count }),
        i18n.global.t("orchestrator.summarizedDetail"),
      );
    },

    /** 会話を JSONL で書き出す。書き出し先のパスを通知に出す。 */
    async exportSession(sessionId: string): Promise<void> {
      const path = await guard("orchestrator.op.exportSession", () =>
        ipc.exportSession(sessionId),
      );
      if (succeeded(path)) {
        pushToast("info", i18n.global.t("orchestrator.sessionExported"), path);
      }
    },

    // ユーザーからの同報（複数宛先へ一斉送信）は UI から外した。全員のターンが
    // 並列に走り、誰も他の答えを見ないまま応答するため混乱する。まとめて動かす
    // 経路は「進行役 1 体に頼む」（orchestrator-workers）に一本化した。
    // **コア側の同報機構は残っている** — エージェント発の fan-out が使っている。

    dismissToast,
  };
}
