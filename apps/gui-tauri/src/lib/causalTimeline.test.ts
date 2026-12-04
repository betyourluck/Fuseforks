import { describe, expect, it } from "vitest";

import type { TimelineRowView, TimelineView, ToolSpan, TurnRecord, TurnVia } from "../types";
import {
  VIA_LABEL_KEYS,
  costDigits,
  highlighted,
  layoutTimeline,
  spanTone,
  totals,
} from "./causalTimeline";

function span(over: Partial<ToolSpan> = {}): ToolSpan {
  return { name: "t", round: 1, startMs: 0, elapsedMs: 10, state: "ok", children: [], ...over };
}

function turn(id: string, tsMs: number, elapsedMs: number, over: Partial<TurnRecord> = {}): TurnRecord {
  return {
    agentId: "a",
    tsMs,
    hop: 0,
    rounds: 1,
    waves: 0,
    stop: { kind: "completed" },
    prompt: 0,
    cached: 0,
    completion: 0,
    reasoning: 0,
    cacheWrite: 0,
    cacheWrite1h: 0,
    model: "m",
    backend: "b",
    elapsedMs,
    messageId: id,
    rootId: "r",
    tools: [],
    toolsDropped: 0,
    ...over,
  };
}

function row(t: TurnRecord, over: Partial<TimelineRowView> = {}): TimelineRowView {
  return { turn: t, depth: 0, orphan: false, displayName: t.agentId, effective: 0, costUsd: null, ...over };
}

describe("layoutTimeline", () => {
  it("places bars and spans on one wall-clock axis", () => {
    const view: TimelineView = {
      rootId: "r",
      rows: [
        row(turn("r", 1000, 1000, { tools: [span({ startMs: 200, elapsedMs: 500, children: ["c"] })] })),
        row(turn("c", 1300, 300, { parentId: "r" }), { depth: 1 }),
      ],
    };
    const layout = layoutTimeline(view);
    expect(layout.startMs).toBe(1000);
    expect(layout.totalMs).toBe(1000);
    expect(layout.rows[0]).toMatchObject({ key: "r", leftPct: 0, widthPct: 100 });
    // 区間はターンの開始に足した位置（1000 + 200 → 20%）。
    expect(layout.rows[0].spans[0]).toMatchObject({ leftPct: 20, widthPct: 50, tone: "wait" });
    expect(layout.rows[1]).toMatchObject({ key: "c", leftPct: 30, widthPct: 30 });
  });

  it("keeps the core's row order and survives zero-length turns", () => {
    const view: TimelineView = {
      rootId: "r",
      rows: [row(turn("r", 5, 0)), row(turn("b", 5, 0)), row(turn("a", 5, 0))],
    };
    const layout = layoutTimeline(view);
    expect(layout.rows.map((r) => r.key)).toEqual(["r", "b", "a"]);
    expect(layout.rows.every((r) => Number.isFinite(r.leftPct) && r.widthPct > 0)).toBe(true);
  });

  it("returns an empty layout for an empty view", () => {
    expect(layoutTimeline({ rootId: "r", rows: [] }).rows).toEqual([]);
  });
});

describe("spanTone", () => {
  it("prefers wait for spans that spawned children, otherwise follows the state", () => {
    expect(spanTone(span({ state: "failed", children: ["x"] }))).toBe("wait");
    expect(spanTone(span({ state: "ok" }))).toBe("ok");
    expect(spanTone(span({ state: "failed" }))).toBe("failed");
    expect(spanTone(span({ state: "blocked" }))).toBe("blocked");
    expect(spanTone(span({ state: "approval_pending" }))).toBe("pending");
  });
});

describe("highlighted", () => {
  const view: TimelineView = {
    rootId: "r",
    rows: [
      row(
        turn("r", 0, 100, {
          tools: [span({ children: ["c1"] }), span({ children: ["c2"] })],
        }),
      ),
      row(turn("c1", 10, 10, { parentId: "r" })),
      row(turn("c2", 20, 10, { parentId: "r" })),
    ],
  };
  const layout = layoutTimeline(view);

  it("lights the children of a hovered span", () => {
    expect([...highlighted(layout, { kind: "span", rowKey: "r", index: 1 })]).toEqual(["c2"]);
  });

  it("lights the span that spawned a hovered row, by its children list", () => {
    expect([...highlighted(layout, { kind: "row", rowKey: "c1" })]).toEqual(["r:0"]);
    expect([...highlighted(layout, { kind: "row", rowKey: "r" })]).toEqual([]);
    expect(highlighted(layout, null).size).toBe(0);
  });
});

describe("totals and costDigits", () => {
  it("marks the sum partial when some turns have no rates", () => {
    const view: TimelineView = {
      rootId: "r",
      rows: [row(turn("r", 0, 1), { effective: 10, costUsd: 0.5 }), row(turn("c", 0, 1), { effective: 5 })],
    };
    expect(totals(view)).toEqual({ turns: 2, effective: 15, costUsd: 0.5, partial: true });
    expect(totals({ rootId: "r", rows: [row(turn("r", 0, 1))] }).costUsd).toBeNull();
  });

  it("shows more digits for sub-cent amounts", () => {
    expect(costDigits(0.0031)).toBe("0.0031");
    expect(costDigits(1.234)).toBe("1.23");
    expect(costDigits(0)).toBe("0.00");
  });
});

describe("VIA_LABEL_KEYS", () => {
  it("names every via under causal.via", () => {
    const all: TurnVia[] = ["root", "ask", "plan", "verify", "judge", "handoff", "bundle", "resume", "redeliver"];
    expect(Object.keys(VIA_LABEL_KEYS).sort()).toEqual([...all].sort());
    for (const via of all) expect(VIA_LABEL_KEYS[via]).toBe(`causal.via.${via}`);
  });
});
