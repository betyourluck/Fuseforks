/**
 * 「手分けを許す」まわりの説明文をいつ出すか（Spec 81 D5 の表）。
 */
import { describe, expect, it } from "vitest";

import { planHints, servantPeerCount } from "./allowPlan";

describe("servantPeerCount", () => {
  it("接続先のうちサーヴァントだけを数える（判断役の id は数えない）", () => {
    // `draft.connectedAgents` にはサーヴァントと判断役の id が混ざる。コアの `offers_plan()` が
    // 数えるのはサーヴァントだけ。
    expect(servantPeerCount(["agent_2", "judge_router"], ["agent_1", "agent_2", "agent_3"])).toBe(1);
    expect(servantPeerCount(["agent_2", "agent_3", "judge_router"], ["agent_2", "agent_3"])).toBe(2);
  });

  it("村に居ない id（消した個体）は数えない", () => {
    expect(servantPeerCount(["agent_9"], ["agent_1"])).toBe(0);
  });
});

describe("planHints", () => {
  it("手分けを外すと「使えません」だけを出し、確認の説明は出さない", () => {
    // 確認の値は保つ（true のまま）。そのとき「撒く前に提案として止まります」を一緒に出すと、
    // 「使えません」と相反する 2 文が並ぶ。
    expect(planHints({ allowPlan: false, planReview: true, servantPeers: 3 })).toEqual({
      off: true,
      review: false,
      needsTwo: false,
    });
  });

  it("手分けと確認の両方が付いているときだけ、確認の説明を出す", () => {
    expect(planHints({ allowPlan: true, planReview: true, servantPeers: 2 }).review).toBe(true);
    expect(planHints({ allowPlan: true, planReview: false, servantPeers: 2 }).review).toBe(false);
  });

  it("接続先のサーヴァントが 1 体以下なら「2 体以上のとき」を添える。外しているときは添えない", () => {
    expect(planHints({ allowPlan: true, planReview: false, servantPeers: 1 }).needsTwo).toBe(true);
    expect(planHints({ allowPlan: true, planReview: false, servantPeers: 2 }).needsTwo).toBe(false);
    expect(planHints({ allowPlan: false, planReview: false, servantPeers: 0 }).needsTwo).toBe(false);
  });
});
