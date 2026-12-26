import { describe, expect, it } from "vitest";

import type { ActivityRequest, ActivityTurn, PlanTaskState, PlanWaveRecord, TurnStop } from "../types";
import {
  ACTIVITY_LIMIT,
  MAX_STEPS,
  TASK_TONE,
  columnOf,
  columnsOf,
  focusOf,
  mergeRequests,
  requestOf,
  rowsOf,
  turnTone,
} from "./activityBoard";

const done: TurnStop = { kind: "completed" };

function turn(turnId: string, agentId: string, at: number, over: Partial<ActivityTurn> = {}): ActivityTurn {
  return {
    turnId,
    parentId: null,
    agentId,
    via: "root",
    planWave: null,
    startedAtMs: at,
    elapsedMs: 5,
    stop: done,
    handedTo: [],
    ...over,
  };
}

function request(rootId: string, turns: ActivityTurn[], over: Partial<ActivityRequest> = {}): ActivityRequest {
  return { rootId, sessionId: "s", origin: "user", label: rootId, startedAtMs: turns[0].startedAtMs, turns, ...over };
}

function wave(over: Partial<PlanWaveRecord>, tasks: [string, PlanTaskState][]): PlanWaveRecord {
  return {
    planId: 1,
    agentId: "z",
    wave: 1,
    state: "dispatched",
    startedAtMs: 10,
    tasks: tasks.map(([to, state]) => ({ to, state, elapsedMs: null, msgChars: 3 })),
    bundleChars: null,
    elapsedMs: null,
    rootId: "r",
    turnId: "r",
    ...over,
  };
}

const planned = (id: string, agentId: string, at: number, over: Partial<ActivityTurn> = {}) =>
  turn(id, agentId, at, { parentId: "r", via: "plan", planWave: 1, ...over });

describe("写しの合流", () => {
  it("終わったターンを、遅れて届いた一覧で走っている状態へ戻さない", () => {
    const ended = mergeRequests([], [request("r", [turn("r", "z", 1)])], []);
    const stale = request("r", [turn("r", "z", 1, { stop: null, elapsedMs: null })]);
    expect(mergeRequests(ended, [stale], [])[0].turns).toEqual(ended[0].turns);
  });

  it("イベント 1 通ずつで同じ依頼に足し、同じ 1 通が 2 回来ても増えない", () => {
    const base = { rootId: "r", sessionId: "s", origin: "user" as const, label: "頼み", startedAtMs: 1 };
    const first = requestOf({ ...base, turn: turn("r", "z", 1, { stop: null, elapsedMs: null }) });
    const child = requestOf({ ...base, turn: turn("c", "l", 2, { parentId: "r", via: "ask" }) });
    let state = mergeRequests([], [first], []);
    for (const change of [child, child]) state = mergeRequests(state, [change], []);
    expect(state).toHaveLength(1);
    expect(state[0].turns.map((t) => t.turnId)).toEqual(["r", "c"]);
  });

  it("上限では終わった古い依頼から落とし、走っている依頼と確認待ちの計画を持つ依頼は残す", () => {
    const many = Array.from({ length: ACTIVITY_LIMIT + 1 }, (_, i) =>
      request(`r${i}`, [turn(`r${i}`, "z", i, i === 0 ? { stop: null } : {})]),
    );
    const waves = [wave({ state: "pending", rootId: "r1", turnId: "r1" }, [["l", "running"]])];
    const kept = mergeRequests([], many, waves);
    expect(kept).toHaveLength(ACTIVITY_LIMIT);
    expect(kept.slice(0, 3).map((r) => r.rootId)).toEqual(["r0", "r1", "r3"]);
  });
});

describe("タイルの状態", () => {
  it("ターンの終わり方を全部読み分ける", () => {
    const tone = (stop: TurnStop | null, handedTo: string[] = []) => turnTone({ stop, handedTo });
    expect(tone(null)).toBe("running");
    expect(tone(done)).toBe("answered");
    expect(tone(done, ["m"])).toBe("handed");
    expect(tone({ kind: "repeat", tool: "grep" })).toBe("cut");
    expect(tone({ kind: "tool_limit" })).toBe("cut");
    expect(tone({ kind: "interrupted" })).toBe("person");
    expect(tone({ kind: "approval_pending" })).toBe("person");
    expect(tone({ kind: "failed", code: "X" })).toBe("failed");
    expect(tone({ kind: "budget_exhausted" })).toBe("failed");
    expect(tone({ kind: "reserve_short" })).toBe("failed");
  });

  it("ターンの無いタスクは波の記録から読む", () => {
    expect(TASK_TONE.undeliverable).toBe("undelivered");
    expect(TASK_TONE.running).toBe("waiting");
    expect(TASK_TONE.interrupted).toBe("person");
  });
});

describe("列と手順", () => {
  it("ターン 1 本 = 手順 1 つ。同じ波の相手だけは 1 手順に並ぶ", () => {
    const column = columnOf(
      request("r", [
        turn("r", "z", 1),
        planned("a", "g", 11),
        planned("b", "l", 12),
        turn("v", "m", 20, { parentId: "r", via: "verify", planWave: 1 }),
        turn("u", "z", 30, { parentId: "r", via: "bundle" }),
        planned("c", "g", 40, { planWave: 2 }),
      ]),
      [],
    );
    expect(column.steps.map((s) => s.tiles.map((t) => t.agentId))).toEqual([["z"], ["g", "l"], ["m"], ["z"], ["g"]]);
  });

  it("届かなかった相手は波の記録から同じ手順に載り、ターンがある相手はターンが勝つ", () => {
    const column = columnOf(
      request("r", [turn("r", "z", 1), planned("a", "g", 11, { stop: null, elapsedMs: null })]),
      [wave({}, [["g", "timed_out"], ["i", "undeliverable"]])],
    );
    expect(column.steps).toHaveLength(2);
    expect(column.steps[1].tiles.map((t) => [t.agentId, t.tone])).toEqual([["g", "running"], ["i", "undelivered"]]);
    expect(column.steps[1].tiles[0].task?.state).toBe("timed_out");
    expect(column.agentIds).toEqual(["z", "g", "i"]);
  });

  it("確認待ちの計画は 1 手順として載り、走っているターンより人の手番を先に見せる", () => {
    const pending = wave({ state: "pending" }, [["g", "running"], ["l", "running"]]);
    const column = columnOf(request("r", [turn("r", "z", 1, { stop: null })]), [pending]);
    expect(column.steps[1].tiles.map((t) => t.tone)).toEqual(["pending", "pending"]);
    expect(column.mark).toBe("person");
  });

  it("破棄した計画は手順にしない。別の依頼の波も載せない", () => {
    const waves = [
      wave({ state: "discarded" }, [["g", "running"]]),
      wave({ rootId: "other", turnId: "other" }, [["l", "running"]]),
    ];
    const column = columnOf(request("r", [turn("r", "z", 1)]), waves);
    expect(column.steps).toHaveLength(1);
    expect(column.mark).toBeNull();
  });

  it("撒いたがまだ始めていない相手がいる間は、走っている列", () => {
    const column = columnOf(request("r", [turn("r", "z", 1)]), [wave({}, [["g", "running"]])]);
    expect(column.mark).toBe("running");
  });

  it("手順が上限を超えたら古い側を畳み、描く枚数は印と合わせて上限のまま", () => {
    const turns = Array.from({ length: MAX_STEPS + 3 }, (_, i) => turn(`t${i}`, i === 0 ? "old" : "z", i));
    const column = columnOf(request("r", turns), []);
    expect([column.folded, column.steps.length, column.stepCount]).toEqual([4, MAX_STEPS - 1, MAX_STEPS + 3]);
    expect(column.steps[column.steps.length - 1].key).toBe(`turn:t${MAX_STEPS + 2}`);
    // 畳んだ手順で動いた個体も数える（行が黙って消えない）。
    expect(column.agentIds).toContain("old");
    expect(columnOf(request("r", turns.slice(0, MAX_STEPS)), []).folded).toBe(0);
  });

  it("「この依頼の流れ」は、記録が 1 本でもあり保存先がある依頼だけ開ける", () => {
    const running = turn("r", "z", 1, { stop: null });
    expect(columnOf(request("r", [running]), []).openable).toBe(false);
    expect(columnOf(request("r", [running, turn("c", "l", 2)]), []).openable).toBe(true);
    expect(columnOf(request("r", [turn("r", "z", 1)], { sessionId: null }), []).openable).toBe(false);
  });

  it("続きのターンが始まると、表示クリアの鍵が変わる", () => {
    const before = columnOf(request("r", [turn("r", "z", 1)]), []).clearKey;
    const after = columnOf(request("r", [turn("r", "z", 1), turn("n", "z", 9, { via: "resume" })]), []).clearKey;
    expect(after).not.toBe(before);
  });
});

describe("行", () => {
  const agents = [{ id: "l" }, { id: "z" }, { id: "g" }, { id: "i" }];

  it("動いた個体だけを左ペインの順で出し、残りは数で返す。全員も出せる", () => {
    const columns = columnsOf([request("r", [turn("r", "z", 1), turn("c", "l", 2)])], []);
    expect(rowsOf(agents, columns, false)).toEqual({
      rows: [{ id: "l", agent: { id: "l" } }, { id: "z", agent: { id: "z" } }],
      idle: 2,
    });
    const all = rowsOf(agents, columns, true);
    expect([all.rows.length, all.idle]).toEqual([4, 2]);
  });

  it("依頼が終わっても行は減らない", () => {
    const at = (stop: TurnStop | null) =>
      rowsOf(agents, columnsOf([request("r", [turn("r", "z", 1, { stop })])], []), false).rows.map((r) => r.id);
    expect(at(done)).toEqual(at(null));
  });

  it("確認待ちの宛先と、届かなかった宛先も数える", () => {
    const waves = [wave({ state: "pending" }, [["g", "running"]]), wave({ planId: 2, wave: 2 }, [["i", "undeliverable"]])];
    const columns = columnsOf([request("r", [turn("r", "z", 1)])], waves);
    expect(rowsOf(agents, columns, false).rows.map((r) => r.id)).toEqual(["z", "g", "i"]);
  });

  it("村から消えた個体のタイルは、最後の行に id で残る", () => {
    const columns = columnsOf([request("r", [turn("r", "gone", 1), turn("c", "z", 2)])], []);
    expect(rowsOf(agents, columns, false).rows).toEqual([
      { id: "z", agent: { id: "z" } },
      { id: "gone", agent: null },
    ]);
  });
});

describe("絆の地図で光らせるもの", () => {
  // z が l に訊き、l がさらに g に訊いた。別に m へ撒いて、i には届かなかった。
  const columns = columnsOf(
    [
      request("r", [
        turn("r", "z", 1),
        turn("c", "l", 2, { parentId: "r", via: "ask" }),
        turn("d", "g", 3, { parentId: "c", via: "ask" }),
        planned("p", "m", 11),
        turn("u", "z", 20, { parentId: "r", via: "bundle" }),
      ]),
    ],
    [wave({}, [["m", "answered"], ["i", "undeliverable"]])],
  );
  const lit = (touch: Parameters<typeof focusOf>[1]) => {
    const focus = focusOf(columns, touch);
    return focus && { agents: [...focus.agentIds].sort(), ties: focus.ties };
  };

  it("列は加わった全員と、頼んだ側 → 頼まれた側の組。同じ個体が受け直す束ねは組にしない", () => {
    expect(lit({ rootId: "r" })).toEqual({
      agents: ["g", "i", "l", "m", "z"],
      ties: [["z", "l"], ["l", "g"], ["z", "m"]],
    });
  });

  it("タイルはそのターンの親と子だけ", () => {
    expect(lit({ rootId: "r", tile: { agentId: "l", turnId: "c" } })).toEqual({
      agents: ["g", "l", "z"],
      ties: [["z", "l"], ["l", "g"]],
    });
    expect(lit({ rootId: "r", tile: { agentId: "g", turnId: "d" } })).toEqual({ agents: ["g", "l"], ties: [["l", "g"]] });
  });

  it("届かなかった相手のタイルは、その個体だけ（使われていない絆は光らせない）", () => {
    expect(lit({ rootId: "r", tile: { agentId: "i", turnId: null } })).toEqual({ agents: ["i"], ties: [] });
  });

  it("触れていない・盤から消えた列では何も光らせない", () => {
    expect(lit(null)).toBeNull();
    expect(lit({ rootId: "gone" })).toBeNull();
    expect(lit({ rootId: "r", tile: { agentId: "l", turnId: "gone" } })).toBeNull();
  });
});
