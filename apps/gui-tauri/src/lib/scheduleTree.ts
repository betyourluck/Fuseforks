import { inListOrder } from "./agentNav";
import { isOpen } from "./goals";
import type { GoalBranch } from "./goalSuggestions";
import type { AgentSnapshot, GoalSuggestionView, GoalView, ScheduleView } from "../types";

/**
 * 予定の一覧を、目標ごとの枝に分ける規則（Spec 92 P6 の実機から）。
 *
 * 提案の承認のたびに 1 回きりの予定が 1 本増えるので、平らな一覧では目標に結び付いた予定が
 * ほかの予定に紛れた。枝は「目標 1 つ = 1 本」で、目標の無い予定は最後の 1 本にまとめる。
 * **表示の規則だけ**で、予定にも目標にも何も書かない。
 */
export interface ScheduleBranch {
  /** この枝の目標。`null` は「目標なし」の枝（消えた目標を指す予定もここ）。 */
  goal: GoalView | null;
  /** これから発火するものを時刻順、時刻の無いもの（一時停止・待機）、済みの順。 */
  tasks: ScheduleView[];
  /** 済みの 1 回きりの数（見出しに出す）。 */
  doneCount: number;
}

/** 枝の中の並び: 0 = 次回の時刻がある / 1 = 時刻が無い（一時停止など）/ 2 = 済み。 */
function rank(task: ScheduleView): number {
  if (task.done) return 2;
  return task.nextDueMs == null ? 1 : 0;
}

function ordered(tasks: ScheduleView[]): ScheduleView[] {
  // 元の並びを保つ安定な並べ替え（同じ段・同じ時刻は一覧の順のまま）。
  return tasks
    .map((task, index) => ({ task, index }))
    .sort(
      (a, b) =>
        rank(a.task) - rank(b.task) ||
        (a.task.nextDueMs ?? 0) - (b.task.nextDueMs ?? 0) ||
        a.index - b.index,
    )
    .map((entry) => entry.task);
}

function branch(goal: GoalView | null, tasks: ScheduleView[]): ScheduleBranch {
  return { goal, tasks: ordered(tasks), doneCount: tasks.filter((task) => task.done).length };
}

/**
 * 枝の並びは、開いている目標（進行中・一時停止）→ 終わった目標 → 目標なし。目標どうしは `goals` の順。
 * **予定が 1 本も無い枝は出さない**（目標そのものの一覧は「目標」のタブにある）。
 */
export function scheduleTree(
  tasks: readonly ScheduleView[],
  goals: readonly GoalView[],
): ScheduleBranch[] {
  const known = new Set(goals.map((goal) => goal.id));
  const of = (goal: GoalView): ScheduleView[] => tasks.filter((task) => task.goalId === goal.id);
  const bound = [
    ...goals.filter((goal) => isOpen(goal.status)),
    ...goals.filter((goal) => !isOpen(goal.status)),
  ]
    .map((goal) => branch(goal, of(goal)))
    .filter((entry) => entry.tasks.length > 0);
  const free = tasks.filter((task) => task.goalId == null || !known.has(task.goalId));
  return free.length > 0 ? [...bound, branch(null, free)] : bound;
}

/** 終わった目標（達成・停止）の枝は畳んで始める。予定がもう発火しないので、開いたままだと一覧を埋める。 */
export function initiallyCollapsed(entry: ScheduleBranch): boolean {
  return entry.goal !== null && !isOpen(entry.goal.status);
}

/** 済みの予定（発火し終えた 1 回きり）。「済みを消す」の対象。 */
export function doneOnce(tasks: readonly ScheduleView[]): ScheduleView[] {
  return tasks.filter((task) => task.done);
}

/** サーヴァント 1 体ぶんの束。 */
export interface AgentGroup<T> {
  agentId: string;
  /** 表示名（村に居ない個体は id）。 */
  name: string;
  items: T[];
}

/**
 * サーヴァントごとに束ねる。**並びは左の一覧と同じ**（`inListOrder`）。何も持たない個体の束は出さない。
 * 村に居ない個体の分は、id を名前にして最後に置く（一覧から落とさない）。
 */
export function byAgent<T>(
  items: readonly T[],
  agents: readonly AgentSnapshot[],
  agentOf: (item: T) => string,
): AgentGroup<T>[] {
  const known = inListOrder(agents).map((agent) => ({ agentId: agent.id, name: agent.name }));
  const knownIds = new Set(known.map((agent) => agent.agentId));
  const unknown = [...new Set(items.map(agentOf).filter((id) => !knownIds.has(id)))].map((id) => ({
    agentId: id,
    name: id,
  }));
  return [...known, ...unknown]
    .map((agent) => ({ ...agent, items: items.filter((item) => agentOf(item) === agent.agentId) }))
    .filter((group) => group.items.length > 0);
}

/** 目標のタブの木（担当 → 案と目標）。**案だけを持つ個体の枝も作る**（Spec 93）。案は 1 体に 1 件。 */
export function goalTree(
  goals: readonly GoalView[],
  suggestions: readonly GoalSuggestionView[],
  agents: readonly AgentSnapshot[],
): GoalBranch[] {
  type Entry = { owner: string; goal?: GoalView; suggestion?: GoalSuggestionView };
  const entries: Entry[] = [
    ...suggestions.map((suggestion) => ({ owner: suggestion.agentId, suggestion })),
    ...goals.map((goal) => ({ owner: goal.owner, goal })),
  ];
  return byAgent(entries, agents, (entry) => entry.owner).map((group) => ({
    agentId: group.agentId,
    name: group.name,
    suggestion: group.items.find((entry) => entry.suggestion)?.suggestion ?? null,
    items: group.items.flatMap((entry) => (entry.goal ? [entry.goal] : [])),
  }));
}

/** 予定の一覧の 1 段目（サーヴァント）。その下に目標ごとの枝が付く。 */
export interface AgentScheduleGroup {
  agentId: string;
  name: string;
  /** この個体宛ての予定の数。 */
  count: number;
  branches: ScheduleBranch[];
}

/** サーヴァント → 目標 → 予定の 3 段。束ね方は `byAgent`、枝の分け方は `scheduleTree`。 */
export function agentScheduleTree(
  tasks: readonly ScheduleView[],
  goals: readonly GoalView[],
  agents: readonly AgentSnapshot[],
): AgentScheduleGroup[] {
  return byAgent(tasks, agents, (task) => task.to).map((group) => ({
    agentId: group.agentId,
    name: group.name,
    count: group.items.length,
    branches: scheduleTree(group.items, goals),
  }));
}
