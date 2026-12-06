import { describe, expect, it } from "vitest";
import { filterAfterSend } from "./chatFilter";
import type { AgentId } from "../types";

const jemmy = "agent_3" as AgentId;
const luna = "agent_8" as AgentId;

describe("filterAfterSend", () => {
  it("絞り込みの外の相手へ送ったら「すべて」へ戻す（2026-12-06 の実機の形）", () => {
    expect(filterAfterSend(jemmy, luna)).toBe("");
  });

  it("送った相手で絞っているなら絞り込みを残す", () => {
    expect(filterAfterSend(luna, luna)).toBe(luna);
  });

  it("絞っていなければ何も変えない", () => {
    expect(filterAfterSend("", luna)).toBe("");
  });
});
