import { describe, expect, it } from "vitest";
import { proposalBanner } from "./proposalBanner";
import type { AgentSnapshot, GoalView } from "../types";

function goal(id: string, owner: string, proposal: { atMs: number; message: string } | null): GoalView {
  return {
    id,
    title: `目標 ${id}`,
    objective: "",
    owner,
    status: { kind: "active" },
    spent: 0,
    createdAtMs: 0,
    reserved: 0,
    ownerExists: true,
    doneCheckApproved: true,
    lastCheck: null,
    memoChars: 0,
    memoFull: false,
    boundSchedules: 0,
    pendingProposal: proposal ? { ...proposal, proposedAtMs: 1 } : null,
  } as GoalView;
}

const agents = [{ id: "agent", name: "ザリ" }] as AgentSnapshot[];

describe("次の回の提案の帯", () => {
  it("提案が 1 件も無ければ出さない", () => {
    expect(proposalBanner([], agents)).toBeNull();
    expect(proposalBanner([goal("a", "agent", null)], agents)).toBeNull();
  });

  it("担当の表示名・目標の名前・日時・依頼文を運ぶ", () => {
    const banner = proposalBanner([goal("a", "agent", { atMs: 5000, message: "続きをやる" })], agents);
    expect(banner).toEqual({
      goalId: "a",
      title: "目標 a",
      owner: "ザリ",
      atMs: 5000,
      proposedAtMs: 1,
      message: "続きをやる",
      headline: "続きをやる",
      others: 0,
    });
  });

  it("複数あれば予定の時刻が早いものを出し、残りを数える", () => {
    const banner = proposalBanner(
      [
        goal("late", "agent", { atMs: 9000, message: "後" }),
        goal("none", "agent", null),
        goal("soon", "agent", { atMs: 3000, message: "先" }),
      ],
      agents,
    );
    expect(banner?.goalId).toBe("soon");
    expect(banner?.others).toBe(1);
  });

  it("見出しは最初の空でない行だけ。長ければ切る。全文は message に残る", () => {
    const long = "あ".repeat(100);
    const banner = proposalBanner([goal("a", "agent", { atMs: 1, message: `\n${long}\n二行目` })], agents);
    expect(banner?.headline).toBe(`${"あ".repeat(60)}…`);
    expect(banner?.message).toContain("二行目");
  });

  it("担当が一覧に居なければ id を出す", () => {
    expect(proposalBanner([goal("a", "gone", { atMs: 1, message: "x" })], agents)?.owner).toBe("gone");
  });
});
