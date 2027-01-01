/**
 * 目標（Spec 92）の画面の規則。主題は**往復**（保存済みの目標 → フォーム → ワイヤ型で欄が落ちない）と、
 * 状態ごとに押せる操作・残り・利用者の手番の数。
 */
import { describe, expect, it } from "vitest";

import {
  doneCheckCommandLine,
  emptyGoalForm,
  goalActions,
  goalAttention,
  goalFormFromView,
  goalFormToDraft,
  goalFormValid,
  goalRemaining,
  goalStatusKey,
  isOpen,
  pendingProposalCount,
  resumeHintKey,
} from "./goals";
import type { GoalStatus, GoalSuggestionView, GoalView } from "../types";

/** 欄が最も多い形の目標。 */
function fullGoal(): GoalView {
  return {
    id: "g1",
    title: "移行",
    objective: "旧 API の呼び出しを 0 件にする",
    owner: "agent_1",
    status: { kind: "active" },
    tokenCeiling: 5_000_000,
    spent: 1_200_000,
    deadlineMs: new Date(2027, 2, 31, 18, 0).getTime(),
    doneCheck: {
      command: "python",
      args: ["check.py", "--strict"],
      expect: "DONE",
      timeoutSecs: 90,
      cwd: "D:\\work",
    },
    pendingProposal: null,
    proposalsReplaced: 0,
    createdAtMs: 0,
    reserved: 300_000,
    ownerExists: true,
    doneCheckApproved: true,
    lastCheck: null,
    memoChars: 0,
    memoFull: false,
    boundSchedules: 1,
  };
}

/** 既定の欄がワイヤに現れない形（天井・期限・検査・提案なし）。 */
function bareGoal(): GoalView {
  const goal = fullGoal();
  delete goal.tokenCeiling;
  delete goal.deadlineMs;
  delete goal.doneCheck;
  delete goal.pendingProposal;
  delete goal.proposalsReplaced;
  return goal;
}

describe("目標のフォームの往復", () => {
  it("全部盛りの目標が 1 欄も落ちずに元へ戻る", () => {
    const goal = fullGoal();
    const form = goalFormFromView(goal);
    expect(goalFormToDraft(form)).toEqual({
      title: "移行",
      objective: "旧 API の呼び出しを 0 件にする",
      owner: "agent_1",
      tokenCeiling: 5_000_000,
      deadlineMs: goal.deadlineMs,
      doneCheck: goal.doneCheck,
    });
    expect(goalFormValid(form)).toBe(true);
  });

  it("天井・期限・検査の無い目標は、開いて保存しても無いまま", () => {
    // 新規の初期値は「天井あり」。保存済みの「天井なし」を初期値で上書きしない。
    const draft = goalFormToDraft(goalFormFromView(bareGoal()));
    expect(draft.tokenCeiling).toBeNull();
    expect(draft.deadlineMs).toBeNull();
    expect(draft.doneCheck).toBeNull();
  });

  it("題・目的・担当のどれかが空なら送信できない", () => {
    const form = goalFormFromView(fullGoal());
    expect(goalFormValid({ ...form, title: "  " })).toBe(false);
    expect(goalFormValid({ ...form, objective: "" })).toBe(false);
    expect(goalFormValid({ ...form, owner: "" })).toBe(false);
    expect(goalFormValid(emptyGoalForm())).toBe(false);
  });

  it("付けた欄は中身が要る（天井 1 以上・期限の日時・検査のコマンドと期待値）", () => {
    const form = goalFormFromView(fullGoal());
    expect(goalFormValid({ ...form, ceiling: 0 })).toBe(false);
    expect(goalFormValid({ ...form, ceilingOn: false, ceiling: 0 })).toBe(true);
    expect(goalFormValid({ ...form, deadlineAt: "" })).toBe(false);
    expect(goalFormValid({ ...form, deadlineOn: false, deadlineAt: "" })).toBe(true);
    expect(goalFormValid({ ...form, checkCommand: "" })).toBe(false);
    expect(goalFormValid({ ...form, checkExpect: " " })).toBe(false);
  });
});

describe("状態と操作", () => {
  const cases: [GoalStatus, string, string[], boolean][] = [
    [{ kind: "active" }, "goals.status.active", ["pause", "achieve", "stop"], true],
    [{ kind: "paused" }, "goals.status.paused", ["resume", "achieve", "stop"], true],
    [{ kind: "achieved", by: "check" }, "goals.status.achievedCheck", ["resume"], false],
    [{ kind: "achieved", by: "user" }, "goals.status.achievedUser", ["resume"], false],
    [{ kind: "stopped", reason: "budget" }, "goals.status.stoppedBudget", ["resume"], false],
    [{ kind: "stopped", reason: "deadline" }, "goals.status.stoppedDeadline", ["resume"], false],
    [{ kind: "stopped", reason: "user" }, "goals.status.stoppedUser", ["resume"], false],
  ];
  it.each(cases)("%j の表示の鍵・押せる操作・開いているか", (status, key, actions, open) => {
    expect(goalStatusKey(status)).toBe(key);
    expect(goalActions(status)).toEqual(actions);
    expect(isOpen(status)).toBe(open);
  });
});

describe("残りと利用者の手番", () => {
  it("残りは 天井 − 累計 − 取り置き。天井が無ければ無し、0 より下へは行かない", () => {
    expect(goalRemaining(fullGoal())).toBe(3_500_000);
    expect(goalRemaining(bareGoal())).toBeNull();
    expect(goalRemaining({ ...fullGoal(), spent: 4_900_000 })).toBe(0);
  });

  it("承認待ちの提案を持つ目標と、目標の案を合わせて数える", () => {
    const proposal = { atMs: 1, message: "続き", proposedAtMs: 0 };
    expect(pendingProposalCount([fullGoal(), bareGoal()], [])).toBe(0);
    expect(
      pendingProposalCount([{ ...fullGoal(), pendingProposal: proposal }, bareGoal(), fullGoal()], [
        {} as GoalSuggestionView,
      ]),
    ).toBe(2);
  });

  it("気づくべきことは、放っておくと進まないものから並ぶ", () => {
    expect(goalAttention(fullGoal())).toEqual([]);
    expect(
      goalAttention({
        ...fullGoal(),
        memoFull: true,
        doneCheckApproved: false,
        ownerExists: false,
        pendingProposal: { atMs: 1, message: "続き", proposedAtMs: 0 },
      }),
    ).toEqual(["proposal", "ownerMissing", "checkUnapproved", "memoFull"]);
  });

  it("完了の検査のコマンド行は、コマンドと引数を並べた原文", () => {
    expect(doneCheckCommandLine(fullGoal())).toBe("python check.py --strict");
    expect(doneCheckCommandLine(bareGoal())).toBe("");
  });
});

describe("止まった目標を戻す案内", () => {
  it("天井と期限で止まったときだけ、直してから再開する手順を出す", () => {
    const goal = (status: GoalStatus): GoalView => ({ ...fullGoal(), status });
    expect(resumeHintKey(goal({ kind: "stopped", reason: "budget" }))).toBe("goals.resumeHint.budget");
    expect(resumeHintKey(goal({ kind: "stopped", reason: "deadline" }))).toBe("goals.resumeHint.deadline");
    // 手動の停止・達成・動いている目標は「再開」だけで足りるか、案内が要らない。
    expect(resumeHintKey(goal({ kind: "stopped", reason: "user" }))).toBeNull();
    expect(resumeHintKey(goal({ kind: "achieved", by: "check" }))).toBeNull();
    expect(resumeHintKey(goal({ kind: "active" }))).toBeNull();
    expect(resumeHintKey(goal({ kind: "paused" }))).toBeNull();
  });
});
