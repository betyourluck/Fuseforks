/**
 * 予定と目標の一覧を、サーヴァントで絞る規則（2026-12-31 利用者要望）。
 * 候補は**前方一致**（入力した文字で始まる名前か id）、一覧は選んだ 1 体の分だけ。
 */
import { describe, expect, it } from "vitest";

import { agentCandidates, countBy, keepSelection, onlyFor } from "./agentFilter";

const agents = [
  { id: "agent", name: "ザリ", order: 2 },
  { id: "agent_3", name: "ジェミー", order: 0 },
  { id: "agent_8", name: "ルナ", order: 1 },
  { id: "agent_9", name: "Muse", order: 3 },
];

describe("agentCandidates", () => {
  it("問いが空なら全員を、左の一覧と同じ並びで返す", () => {
    expect(agentCandidates(agents, "").map((a) => a.id)).toEqual(["agent_3", "agent_8", "agent", "agent_9"]);
    expect(agentCandidates(agents, "   ").length).toBe(4);
  });

  it("名前の先頭で絞る。途中に含むだけでは当たらない", () => {
    expect(agentCandidates(agents, "ジ").map((a) => a.name)).toEqual(["ジェミー"]);
    // 「ミ」はジェミーの途中にあるが、先頭ではない。
    expect(agentCandidates(agents, "ミ")).toEqual([]);
  });

  it("id の先頭でも当たる", () => {
    expect(agentCandidates(agents, "agent_").map((a) => a.id)).toEqual(["agent_3", "agent_8", "agent_9"]);
    expect(agentCandidates(agents, "agent_8").map((a) => a.name)).toEqual(["ルナ"]);
  });

  it("大文字小文字と全角半角を畳んで比べる", () => {
    expect(agentCandidates(agents, "mu").map((a) => a.name)).toEqual(["Muse"]);
    expect(agentCandidates(agents, "ＭＵ").map((a) => a.name)).toEqual(["Muse"]);
    expect(agentCandidates(agents, "ｼﾞ").map((a) => a.name)).toEqual(["ジェミー"]);
  });
});

describe("onlyFor / countBy / keepSelection", () => {
  const tasks = [
    { id: "t1", to: "agent_8" },
    { id: "t2", to: "agent_3" },
    { id: "t3", to: "agent_8" },
    { id: "t4", to: "agent_gone" },
  ];

  it("選んでいなければ全部、選んでいればその 1 体の分だけ", () => {
    expect(onlyFor(tasks, "", (t) => t.to)).toEqual(tasks);
    expect(onlyFor(tasks, "agent_8", (t) => t.to).map((t) => t.id)).toEqual(["t1", "t3"]);
    expect(onlyFor(tasks, "agent", (t) => t.to)).toEqual([]);
  });

  it("件数は個体ごと。村に居ない宛先の分も数える", () => {
    expect(countBy(tasks, (t) => t.to)).toEqual({ agent_8: 2, agent_3: 1, agent_gone: 1 });
  });

  it("選んでいた個体が村から消えたら、絞り込みを外す", () => {
    expect(keepSelection(agents, "agent_8")).toBe("agent_8");
    expect(keepSelection(agents, "agent_gone")).toBe("");
    expect(keepSelection(agents, "")).toBe("");
  });
});
