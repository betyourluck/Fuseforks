/**
 * 作業状況の盤の組み立て（Spec 88 / `activity_contract`）。**純関数だけ** — 部品
 * （`PlanWavePane.vue`）は返った列とタイルを描くだけで、状態を自分で判定しない。
 *
 * - 1 列 = 1 つの依頼。中を**手順**に割る: ターン 1 本 = 手順 1 つ。同じ波で撒いた相手だけは
 *   1 手順に縦に並べる（凍結 10）
 * - 波の記録（`PlanWaveRecord`）は `rootId` で列に重ねる。ターンの無いタスク（確認待ち・
 *   届かなかった相手）はそこからしか分からない（凍結 6）
 * - 行は盤の依頼で動いた個体だけ（凍結 11）
 *
 * 時間の長さは描かない。長さとトークンを読むのは「この依頼の流れ」（Spec 80）。
 */
import type {
  ActivityChange,
  ActivityRequest,
  ActivityTurn,
  AgentId,
  PlanTaskRecord,
  PlanTaskState,
  PlanWaveRecord,
  TurnStop,
} from "../types";

/** 盤が持つ依頼の上限。コアの `ACTIVITY_CAPACITY` と同じ（`activityWiring.test.ts` が突き合わせる）。 */
export const ACTIVITY_LIMIT = 50;

/** 1 列に描く手順の上限（畳んだ印の 1 枚を含む）。 */
export const MAX_STEPS = 12;

// ---- 写しの更新 -----------------------------------------------------------

/** 終わったターンを走っている状態へ戻さない（凍結 5 — 一覧の応答は終わりのイベントより古いことがある）。 */
function newerTurn(existing: ActivityTurn, incoming: ActivityTurn): ActivityTurn {
  return existing.stop !== null && incoming.stop === null ? existing : incoming;
}

function mergeTurns(existing: readonly ActivityTurn[], incoming: readonly ActivityTurn[]): ActivityTurn[] {
  const out = [...existing];
  for (const turn of incoming) {
    const at = out.findIndex((t) => t.turnId === turn.turnId);
    if (at < 0) out.push(turn);
    else out[at] = newerTurn(out[at], turn);
  }
  // `sort` は安定なので、同じ時刻は届いた順のまま。
  return out.sort((a, b) => a.startedAtMs - b.startedAtMs);
}

/** 走っているターンがあるか。 */
export function isRunning(request: ActivityRequest): boolean {
  return request.turns.some((turn) => turn.stop === null);
}

/** 依頼を合流する。上限を超えたら、コアと同じ規則で終わった古い依頼から落とす（凍結 4）。 */
export function mergeRequests(
  current: readonly ActivityRequest[],
  incoming: readonly ActivityRequest[],
  waves: readonly PlanWaveRecord[],
): ActivityRequest[] {
  const out = [...current];
  for (const request of incoming) {
    const at = out.findIndex((r) => r.rootId === request.rootId);
    if (at < 0) out.push(request);
    else {
      out[at] = {
        ...request,
        startedAtMs: Math.min(out[at].startedAtMs, request.startedAtMs),
        turns: mergeTurns(out[at].turns, request.turns),
      };
    }
  }
  out.sort((a, b) => a.startedAtMs - b.startedAtMs);
  const pinned = new Set(waves.filter((w) => w.state === "pending").map((w) => w.rootId));
  while (out.length > ACTIVITY_LIMIT) {
    const at = out.findIndex((r) => !isRunning(r) && !pinned.has(r.rootId));
    if (at < 0) break;
    out.splice(at, 1);
  }
  return out;
}

/** イベント 1 通を、依頼 1 件の形にする。 */
export function requestOf(change: ActivityChange): ActivityRequest {
  const { rootId, sessionId, origin, label, startedAtMs, turn } = change;
  return { rootId, sessionId, origin, label, startedAtMs, turns: [turn] };
}

// ---- タイルの状態（凍結 12） ----------------------------------------------

/** タイルの見た目。`waiting` は、撒いたが相手がまだ始めていない。 */
export type TileTone =
  | "running"
  | "answered"
  | "handed"
  | "cut"
  | "person"
  | "failed"
  | "undelivered"
  | "waiting"
  | "pending";

/** ターンの見た目。`TurnStop` の全部の値に腕を書く（値が増えたら型検査で落ちる）。 */
export function turnTone(turn: Pick<ActivityTurn, "stop" | "handedTo">): TileTone {
  if (turn.stop === null) return "running";
  const kind: TurnStop["kind"] = turn.stop.kind;
  switch (kind) {
    case "completed":
      return turn.handedTo.length > 0 ? "handed" : "answered";
    case "repeat":
    case "tool_limit":
      return "cut";
    case "interrupted":
    case "approval_pending":
      return "person";
    case "failed":
    case "budget_exhausted":
    case "reserve_short":
      return "failed";
  }
}

/** ターンの無いタスクの見た目。 */
export const TASK_TONE: Record<PlanTaskState, TileTone> = {
  running: "waiting",
  answered: "answered",
  handed_off: "handed",
  undeliverable: "undelivered",
  no_answer: "undelivered",
  timed_out: "undelivered",
  interrupted: "person",
  budget_exhausted: "failed",
  approval_pending: "person",
};

// ---- 列 -------------------------------------------------------------------

export interface Tile {
  agentId: AgentId;
  tone: TileTone;
  /** ターンがあればターンが勝つ（凍結 12）。 */
  turn: ActivityTurn | null;
  /** 計画のタスクなら、その記録。 */
  task: PlanTaskRecord | null;
}

export interface Step {
  key: string;
  atMs: number;
  tiles: Tile[];
}

export interface Column {
  rootId: string;
  sessionId: string | null;
  label: string | null;
  startedAtMs: number;
  /** 最初に受けた個体（見出しのアバター）。 */
  firstAgentId: AgentId;
  /** 描く手順（新しい側）。 */
  steps: Step[];
  /** 畳んだ古い手順の数。0 なら畳んでいない。 */
  folded: number;
  /** この依頼のターンの全部（畳んだ手順の分も含む）。 */
  turns: readonly ActivityTurn[];
  /** 動いた個体（畳んだ手順の分も含む）。 */
  agentIds: AgentId[];
  /** 全部の手順の数。 */
  stepCount: number;
  /** 目立たせる理由（凍結 14 — 両方なら人の手番が先）。`null` は終わった列。 */
  mark: "person" | "running" | null;
  /** 「この依頼の流れ」を開けるか（凍結 15 — 記録が 1 本でもあり、保存先がある）。 */
  openable: boolean;
  /** 表示クリアの鍵。続きのターンが始まると変わる。 */
  clearKey: string;
}

const waveStepKey = (turnId: string, wave: number): string => `wave:${turnId}:${wave}`;

/** 1 つの依頼を列にする。 */
export function columnOf(request: ActivityRequest, waves: readonly PlanWaveRecord[]): Column {
  const steps = new Map<string, Step>();
  const stepAt = (key: string, atMs: number): Step => {
    const found = steps.get(key);
    if (found) {
      found.atMs = Math.min(found.atMs, atMs);
      return found;
    }
    const made = { key, atMs, tiles: [] };
    steps.set(key, made);
    return made;
  };

  for (const turn of request.turns) {
    const key =
      turn.via === "plan" && turn.parentId !== null && turn.planWave !== null
        ? waveStepKey(turn.parentId, turn.planWave)
        : `turn:${turn.turnId}`;
    stepAt(key, turn.startedAtMs).tiles.push({
      agentId: turn.agentId,
      tone: turnTone(turn),
      turn,
      task: null,
    });
  }

  let pending = false;
  let waiting = false;
  for (const wave of waves) {
    // 破棄した計画は 1 通も配っていないので、手順にしない（破棄の事実は会話に残る）。
    if (wave.rootId !== request.rootId || !wave.turnId || wave.state === "discarded") continue;
    const step = stepAt(waveStepKey(wave.turnId, wave.wave), wave.startedAtMs);
    for (const task of wave.tasks) {
      const tile = step.tiles.find((t) => t.agentId === task.to);
      if (tile) {
        tile.task = task;
        continue;
      }
      const tone = wave.state === "pending" ? "pending" : TASK_TONE[task.state];
      if (tone === "pending") pending = true;
      if (tone === "waiting") waiting = true;
      step.tiles.push({ agentId: task.to, tone, turn: null, task });
    }
  }

  const ordered = [...steps.values()].sort((a, b) => a.atMs - b.atMs);
  const folded = ordered.length > MAX_STEPS ? ordered.length - (MAX_STEPS - 1) : 0;
  const last = request.turns[request.turns.length - 1];
  return {
    rootId: request.rootId,
    sessionId: request.sessionId,
    label: request.label,
    startedAtMs: request.startedAtMs,
    firstAgentId: request.turns[0].agentId,
    steps: ordered.slice(folded),
    folded,
    turns: request.turns,
    agentIds: [...new Set(ordered.flatMap((step) => step.tiles.map((tile) => tile.agentId)))],
    stepCount: ordered.length,
    mark: pending ? "person" : waiting || isRunning(request) ? "running" : null,
    openable: request.sessionId !== null && request.turns.some((turn) => turn.stop !== null),
    clearKey: `${request.rootId}:${last.turnId}`,
  };
}

/** 盤の全部の列（古い順）。 */
export function columnsOf(
  requests: readonly ActivityRequest[],
  waves: readonly PlanWaveRecord[],
): Column[] {
  return requests.filter((r) => r.turns.length > 0).map((r) => columnOf(r, waves));
}

// ---- 絆の地図との連動（凍結 16） -------------------------------------------

/** 地図で光らせるもの。地図へ渡すのはこれだけ。 */
export interface ActivityFocus {
  agentIds: ReadonlySet<AgentId>;
  /** 頼んだ側 → 頼まれた側。 */
  ties: readonly (readonly [from: AgentId, to: AgentId])[];
}

/** 盤の触れている所。`tile` が無ければ列の全部。ターンの無いタイルは `turnId` が `null`。 */
export interface Touch {
  rootId: string;
  tile?: { agentId: AgentId; turnId: string | null };
}

/**
 * 触れている所から、光らせる個体と組を引く。列なら加わった全員と全部の組、タイルならそのターンの
 * 親と子だけ。束ね・続行は同じ個体が受け直すだけなので組にならない。
 *
 * 盤から消えた列・ターンは `null`（部品の側は、触れた印を消し忘れても光りっぱなしにならない）。
 */
export function focusOf(columns: readonly Column[], touch: Touch | null): ActivityFocus | null {
  const column = touch && columns.find((c) => c.rootId === touch.rootId);
  if (!column) return null;
  const { tile } = touch;
  const byId = new Map(column.turns.map((turn) => [turn.turnId, turn]));
  const agentIds = new Set<AgentId>(tile ? [tile.agentId] : column.agentIds);
  if (tile?.turnId && !byId.has(tile.turnId)) return null;

  const ties: [AgentId, AgentId][] = [];
  for (const turn of column.turns) {
    const parent = turn.parentId === null ? undefined : byId.get(turn.parentId);
    if (!parent) continue;
    if (tile && (!tile.turnId || (turn.turnId !== tile.turnId && parent.turnId !== tile.turnId))) continue;
    agentIds.add(parent.agentId).add(turn.agentId);
    if (parent.agentId !== turn.agentId) ties.push([parent.agentId, turn.agentId]);
  }
  return { agentIds, ties };
}

// ---- 行（凍結 11） --------------------------------------------------------

export interface Row<A> {
  id: AgentId;
  /** 村から消えた個体は `null`（id で出す — タイルを黙って落とさない）。 */
  agent: A | null;
}

/**
 * 出す行と、畳んだ個体の数。
 *
 * `agents` は左ペインの順で渡す。**1 件終わっても行は減らない** — 見ているのは列に載っている個体で、
 * 走っているかどうかではない。
 */
export function rowsOf<A extends { id: AgentId }>(
  agents: readonly A[],
  columns: readonly Column[],
  showAll: boolean,
): { rows: Row<A>[]; idle: number } {
  const used = new Set(columns.flatMap((column) => column.agentIds));
  const known = new Set(agents.map((agent) => agent.id));
  const rows: Row<A>[] = agents
    .filter((agent) => showAll || used.has(agent.id))
    .map((agent) => ({ id: agent.id, agent }));
  for (const id of used) if (!known.has(id)) rows.push({ id, agent: null });
  return { rows, idle: agents.filter((agent) => !used.has(agent.id)).length };
}
