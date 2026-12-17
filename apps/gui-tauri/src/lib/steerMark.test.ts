import { describe, expect, it } from "vitest";
import { recordSteered, steeredRound, type SteerMarks } from "./steerMark";

describe("作業中に渡した発話の印（Spec 84 D7）", () => {
  it("取り込んだ発話の id に、取り込まれた周を付ける", () => {
    const marks = recordSteered({}, { sessionId: "s1", messageIds: ["m1", "m2"], round: 3 }, "s1");
    expect(marks).toEqual({ m1: 3, m2: 3 });
    expect(steeredRound(marks, "m1")).toBe(3);
  });

  it("印の無い発話は null（普通に届いた発話・次のターンになった発話）", () => {
    const marks: SteerMarks = { m1: 2 };
    expect(steeredRound(marks, "m9")).toBeNull();
    // 継承した鍵（toString など）を印と読まない。
    expect(steeredRound(marks, "toString")).toBeNull();
    expect(steeredRound(marks, "constructor")).toBeNull();
  });

  it("開いていない会話の分は足さない", () => {
    const before: SteerMarks = { m1: 2 };
    const after = recordSteered(before, { sessionId: "s2", messageIds: ["m5"], round: 4 }, "s1");
    expect(after).toBe(before);
    expect(steeredRound(after, "m5")).toBeNull();
  });

  it("会話を持たない合図（-）は開いている会話の分として扱う", () => {
    const marks = recordSteered({}, { sessionId: "-", messageIds: ["m1"], round: 1 }, "s1");
    expect(steeredRound(marks, "m1")).toBe(1);
  });

  it("元の表を書き換えない（リアクティブな状態は差し替えで更新する）", () => {
    const before: SteerMarks = { m1: 2 };
    const after = recordSteered(before, { sessionId: "s1", messageIds: ["m2"], round: 5 }, "s1");
    expect(before).toEqual({ m1: 2 });
    expect(after).toEqual({ m1: 2, m2: 5 });
    expect(after).not.toBe(before);
  });

  it("id の無い合図では表を変えない", () => {
    const before: SteerMarks = { m1: 2 };
    expect(recordSteered(before, { sessionId: "s1", messageIds: [], round: 2 }, "s1")).toBe(before);
  });
});
