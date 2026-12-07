/**
 * 左と中央のペインを畳む規則（2026-12-07 利用者要望）。
 *
 * 列の数は App.vue のグリッドに**出ている子の数**と一致しなければならない — 仕切りは `v-show` で
 * 消える（`display: none` は位置を取らない）ので、列だけ残ると会話ペインが仕切りの 2px の列に入る。
 */
import { describe, expect, it } from "vitest";

import {
  COLLAPSE_STORAGE_KEY,
  RAIL_WIDTH,
  SPLITTER_WIDTH,
  centerTabLeft,
  paneColumns,
  parseCollapse,
  railAgents,
  visibleSplitters,
  type PaneCollapse,
} from "./paneLayout";
import type { AgentGroup, AgentStatus } from "../types";

const widths = { leftWidth: 320, rightWidth: 520 };

const ALL: PaneCollapse[] = [
  { left: false, center: false },
  { left: true, center: false },
  { left: false, center: true },
  { left: true, center: true },
];

describe("paneColumns", () => {
  it("どれも畳んでいなければ従来の 5 列", () => {
    expect(paneColumns(widths, { left: false, center: false })).toBe(
      "320px 2px minmax(0, 1fr) 2px 520px",
    );
  });

  it("左を畳むと縦バーの幅になり、左の仕切りが消える", () => {
    expect(paneColumns(widths, { left: true, center: false })).toBe(
      `${RAIL_WIDTH}px minmax(0, 1fr) 2px 520px`,
    );
  });

  it("中央を畳むと列ごと消え、会話が残りを全部使う（覚えている会話の幅は使わない）", () => {
    expect(paneColumns(widths, { left: false, center: true })).toBe("320px 2px minmax(0, 1fr)");
  });

  it("両方畳むと縦バーと会話の 2 列", () => {
    expect(paneColumns(widths, { left: true, center: true })).toBe(
      `${RAIL_WIDTH}px minmax(0, 1fr)`,
    );
  });

  it("列の数 = 左と右 + 開いている中央 + 出している仕切りの数（付箋のタブは列を取らない）", () => {
    for (const collapse of ALL) {
      const splitters = visibleSplitters(collapse);
      const shown =
        Number(!collapse.center) + Number(splitters.left) + Number(splitters.right);
      const tracks = paneColumns(widths, collapse).split("minmax(0, 1fr)").join("fr").split(" ");
      expect(tracks, JSON.stringify(collapse)).toHaveLength(2 + shown);
    }
  });

  it("畳んでも覚えている幅は列に戻る（開いたら前の幅）", () => {
    expect(paneColumns({ leftWidth: 400, rightWidth: 700 }, { left: false, center: false })).toBe(
      "400px 2px minmax(0, 1fr) 2px 700px",
    );
  });
});

describe("centerTabLeft", () => {
  it("付箋のタブは会話ペインの左端 = 左の列 + 左の仕切り", () => {
    expect(centerTabLeft(widths, { left: false, center: true })).toBe(320 + SPLITTER_WIDTH);
  });

  it("左を畳んでいれば縦バーの右端（仕切りは無い）", () => {
    expect(centerTabLeft(widths, { left: true, center: true })).toBe(RAIL_WIDTH);
  });

  it("列の幅の和と一致する（タブが列とずれない）", () => {
    for (const left of [false, true]) {
      const collapse = { left, center: true };
      const tracks = paneColumns(widths, collapse).split("minmax(0, 1fr)").join("fr").split(" ");
      const beforeChat = tracks.slice(0, -1).reduce((sum, t) => sum + Number.parseInt(t, 10), 0);
      expect(centerTabLeft(widths, collapse), JSON.stringify(collapse)).toBe(beforeChat);
    }
  });
});

describe("visibleSplitters", () => {
  it("畳んだペインの隣の仕切りだけを消す", () => {
    expect(visibleSplitters({ left: true, center: false })).toEqual({ left: false, right: true });
    expect(visibleSplitters({ left: false, center: true })).toEqual({ left: true, right: false });
  });
});

describe("parseCollapse", () => {
  it("保存値が無ければ畳んでいない", () => {
    expect(parseCollapse(null)).toEqual({ left: false, center: false });
  });

  it("保存した値を読み戻す", () => {
    expect(parseCollapse(JSON.stringify({ left: true, center: false }))).toEqual({
      left: true,
      center: false,
    });
  });

  it("壊れた値・真偽値でない欄は畳んでいないへ落とす", () => {
    expect(parseCollapse("{")).toEqual({ left: false, center: false });
    expect(parseCollapse("null")).toEqual({ left: false, center: false });
    expect(parseCollapse(JSON.stringify({ left: "yes", center: 1 }))).toEqual({
      left: false,
      center: false,
    });
  });

  it("寸法とは別の鍵に保存する", () => {
    expect(COLLAPSE_STORAGE_KEY).not.toBe("fuseforks.layout.v1");
  });
});

describe("railAgents", () => {
  const groups = [{ id: "g1", name: "隠す", batchStart: true }] as unknown as AgentGroup[];
  function agent(id: string, order: number, status: AgentStatus, groupId: string | null = null) {
    return { id, order, status, groupId, batchStart: true };
  }

  it("稼働中だけを一覧の並びで返す", () => {
    const agents = [
      agent("c", 3, "running"),
      agent("a", 1, "running"),
      agent("b", 2, "idle"),
      agent("d", 4, "failed"),
      agent("e", 5, "starting"),
    ];
    expect(railAgents(agents, groups, []).map((a) => a.id)).toEqual(["a", "c"]);
  });

  it("隠したグループの個体は出さず、無所属と引けない id の個体は出す", () => {
    const agents = [
      agent("a", 1, "running", "g1"),
      agent("b", 2, "running", null),
      agent("c", 3, "running", "gone"),
    ];
    expect(railAgents(agents, groups, ["g1"]).map((a) => a.id)).toEqual(["b", "c"]);
    expect(railAgents(agents, groups, []).map((a) => a.id)).toEqual(["a", "b", "c"]);
  });
});
