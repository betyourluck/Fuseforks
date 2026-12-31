import { describe, expect, it } from "vitest";
import { isBackground, osNoticeFor, osNoticeKey } from "./osNotice";
import type { AgentMessage, CoreEvent, Endpoint } from "../types";

const luna: Endpoint = { kind: "agent", id: "agent_8" };
const jemmy: Endpoint = { kind: "agent", id: "agent_3" };
const user: Endpoint = { kind: "user" };
const system: Endpoint = { kind: "system" };

function sent(from: Endpoint, to: Endpoint): CoreEvent {
  return { type: "messageSent", message: { from, to } as unknown as AgentMessage };
}

describe("osNoticeFor", () => {
  it("サーヴァントから利用者への答えで鳴る", () => {
    expect(osNoticeFor(sent(luna, user))).toEqual({ kind: "answered", agentId: "agent_8" });
  });

  it("サーヴァント同士のやり取り・利用者の発話・System の行では鳴らない", () => {
    expect(osNoticeFor(sent(luna, jemmy))).toBeNull();
    expect(osNoticeFor(sent(user, luna))).toBeNull();
    expect(osNoticeFor(sent(system, user))).toBeNull();
  });

  it("開いていない会話へ届いた答えでも鳴り、そこでのサーヴァント同士では鳴らない", () => {
    expect(osNoticeFor({ type: "sessionUpdated", sessionId: "s", from: jemmy, to: user })).toEqual({
      kind: "answered",
      agentId: "agent_3",
    });
    expect(osNoticeFor({ type: "sessionUpdated", sessionId: "s", from: jemmy, to: luna })).toBeNull();
  });

  it("承認待ちで止まったときだけ鳴り、印が外れたときは鳴らない", () => {
    expect(
      osNoticeFor({ type: "approvalStopped", agentId: "agent_8", stopped: true, sessionId: "s" }),
    ).toEqual({ kind: "approval", agentId: "agent_8" });
    expect(
      osNoticeFor({ type: "approvalStopped", agentId: "agent_8", stopped: false, sessionId: "s" }),
    ).toBeNull();
  });

  it("計画の確認待ちで鳴る", () => {
    const event = {
      type: "planWaveProposed",
      planId: 1,
      agentId: "agent_8",
      wave: 1,
      tasks: [],
      startedAtMs: 0,
      sessionId: "s", rootId: null, turnId: null,
    } as CoreEvent;
    expect(osNoticeFor(event)).toEqual({ kind: "planReview", agentId: "agent_8" });
  });

  it("目標の知らせは、知らせの種類があるときだけ鳴る（Spec 92）", () => {
    const goal = (notice: string | null) =>
      ({ type: "goalChanged", goalId: "g1", title: "移行", owner: "agent_8", notice }) as CoreEvent;
    // 一覧が変わっただけ（利用者の操作・累計の加算）では鳴らさない。
    expect(osNoticeFor(goal(null))).toBeNull();
    expect(osNoticeFor(goal("proposed"))).toEqual({
      kind: "goalProposed",
      agentId: "agent_8",
      goalTitle: "移行",
    });
    expect(osNoticeFor(goal("memo_full"))?.kind).toBe("goalMemoFull");
    expect(osNoticeFor(goal("achieved"))?.kind).toBe("goalAchieved");
    expect(osNoticeFor(goal("stopped_budget"))?.kind).toBe("goalStoppedBudget");
    expect(osNoticeFor(goal("stopped_deadline"))?.kind).toBe("goalStoppedDeadline");
    expect(osNoticeKey("goalProposed")).toBe("osNotice.goalProposed");
  });

  it("辞書の鍵は種類ごと", () => {
    expect(osNoticeKey("answered")).toBe("osNotice.answered");
    expect(osNoticeKey("approval")).toBe("osNotice.approval");
    expect(osNoticeKey("planReview")).toBe("osNotice.planReview");
  });
});

describe("isBackground", () => {
  const doc = (visibilityState: DocumentVisibilityState, focused: boolean) => ({
    visibilityState,
    hasFocus: () => focused,
  });

  it("前面で見ている間は鳴らさない", () => {
    expect(isBackground(doc("visible", true))).toBe(false);
  });

  it("隠している・最小化している・別のアプリを見ているときは鳴らす", () => {
    expect(isBackground(doc("hidden", false))).toBe(true);
    expect(isBackground(doc("hidden", true))).toBe(true);
    expect(isBackground(doc("visible", false))).toBe(true);
  });

  it("文書の無い環境では鳴らさない", () => {
    expect(isBackground(undefined)).toBe(false);
  });
});
