import { describe, expect, it } from "vitest";
import { agentScheduleTree, byAgent, doneOnce, initiallyCollapsed, scheduleTree } from "./scheduleTree";
import type { AgentSnapshot } from "../types";
import type { GoalView, ScheduleView } from "../types";

function task(id: string, over: Partial<ScheduleView> = {}): ScheduleView {
  return {
    id,
    to: "agent",
    message: id,
    recurrence: { kind: "interval", minutes: 5 },
    createdAtMs: 0,
    lastConsumedDueMs: null,
    enabled: true,
    nextDueMs: 1000,
    recurrenceLabel: "",
    probeApproved: true,
    lastProbe: null,
    acceptanceApproved: true,
    lastAcceptance: null,
    done: false,
    ...over,
  } as ScheduleView;
}

function goal(id: string, kind: "active" | "paused" | "achieved" | "stopped"): GoalView {
  const status =
    kind === "achieved"
      ? { kind, by: "check" }
      : kind === "stopped"
        ? { kind, reason: "budget" }
        : { kind };
  return { id, title: `目標 ${id}`, owner: "agent", status } as unknown as GoalView;
}

describe("予定の一覧の木", () => {
  it("目標ごとの枝に分け、目標の無い予定は最後の枝に置く", () => {
    const tree = scheduleTree(
      [task("free"), task("a1", { goalId: "A" }), task("b1", { goalId: "B" }), task("a2", { goalId: "A" })],
      [goal("A", "active"), goal("B", "active")],
    );
    expect(tree.map((branch) => [branch.goal?.id ?? null, branch.tasks.map((t) => t.id)])).toEqual([
      ["A", ["a1", "a2"]],
      ["B", ["b1"]],
      [null, ["free"]],
    ]);
  });

  it("開いている目標の枝が先、終わった目標の枝が後（目標の並びは保つ）", () => {
    const tree = scheduleTree(
      [task("x", { goalId: "done" }), task("y", { goalId: "open" }), task("z", { goalId: "stop" })],
      [goal("done", "achieved"), goal("open", "paused"), goal("stop", "stopped")],
    );
    expect(tree.map((branch) => branch.goal?.id)).toEqual(["open", "done", "stop"]);
  });

  it("予定が 1 本も無い目標の枝は出さない。目標の無い予定が無ければその枝も出さない", () => {
    const tree = scheduleTree([task("a1", { goalId: "A" })], [goal("A", "active"), goal("B", "active")]);
    expect(tree.map((branch) => branch.goal?.id ?? null)).toEqual(["A"]);
    expect(scheduleTree([], [goal("A", "active")])).toEqual([]);
  });

  it("枝の中は、これから発火するものを時刻順に、済みを最後に並べる", () => {
    const tree = scheduleTree(
      [
        task("done", { goalId: "A", done: true, nextDueMs: null }),
        task("late", { goalId: "A", nextDueMs: 9000 }),
        task("paused", { goalId: "A", enabled: false, nextDueMs: null }),
        task("soon", { goalId: "A", nextDueMs: 3000 }),
      ],
      [goal("A", "active")],
    );
    expect(tree[0].tasks.map((t) => t.id)).toEqual(["soon", "late", "paused", "done"]);
    expect(tree[0].doneCount).toBe(1);
  });

  it("消えた目標を指す予定は、目標の無い枝に入れる（一覧から落とさない）", () => {
    const tree = scheduleTree([task("orphan", { goalId: "gone" })], []);
    expect(tree).toHaveLength(1);
    expect(tree[0].goal).toBeNull();
    expect(tree[0].tasks[0].id).toBe("orphan");
  });

  it("終わった目標の枝は畳んで始める。開いている目標と目標なしは開いて始める", () => {
    const tree = scheduleTree(
      [task("a", { goalId: "A" }), task("d", { goalId: "D" }), task("f")],
      [goal("A", "active"), goal("D", "achieved")],
    );
    expect(tree.map(initiallyCollapsed)).toEqual([false, true, false]);
  });
});

const roster = [
  { id: "agent_2", name: "ジェミー", order: 1 },
  { id: "agent", name: "ザリ", order: 0 },
] as AgentSnapshot[];

describe("サーヴァントごとの束", () => {
  it("左の一覧と同じ並びで束ね、何も持たない個体の束は出さない", () => {
    const groups = byAgent(
      [{ who: "agent_2", n: 1 }, { who: "agent", n: 2 }, { who: "agent_2", n: 3 }],
      roster,
      (item) => item.who,
    );
    expect(groups.map((group) => [group.agentId, group.name, group.items.map((item) => item.n)])).toEqual([
      ["agent", "ザリ", [2]],
      ["agent_2", "ジェミー", [1, 3]],
    ]);
    expect(byAgent([], roster, (item: { who: string }) => item.who)).toEqual([]);
  });

  it("村に居ない個体の分は、id を名前にして最後に置く（一覧から落とさない）", () => {
    const groups = byAgent([{ who: "gone" }, { who: "agent" }], roster, (item) => item.who);
    expect(groups.map((group) => [group.agentId, group.name])).toEqual([
      ["agent", "ザリ"],
      ["gone", "gone"],
    ]);
  });

  it("予定はサーヴァント → 目標 → 予定の 3 段になる", () => {
    const groups = agentScheduleTree(
      [task("z-free"), task("z-goal", { goalId: "A" }), task("j-free", { to: "agent_2" })],
      [goal("A", "active")],
      roster,
    );
    expect(
      groups.map((group) => [
        group.name,
        group.count,
        group.branches.map((branch) => [branch.goal?.id ?? null, branch.tasks.map((t) => t.id)]),
      ]),
    ).toEqual([
      ["ザリ", 2, [["A", ["z-goal"]], [null, ["z-free"]]]],
      ["ジェミー", 1, [[null, ["j-free"]]]],
    ]);
  });
});

describe("済みの 1 回きり", () => {
  it("済みの予定だけを拾う（一時停止中・これから発火する 1 回きりは拾わない）", () => {
    const tasks = [
      task("done", { done: true }),
      task("paused", { enabled: false }),
      task("pending", { recurrence: { kind: "once", atMs: 5 } }),
    ];
    expect(doneOnce(tasks).map((t) => t.id)).toEqual(["done"]);
  });
});
