// @ts-expect-error @types/node を入れない方針のため（editorSaveWiring.test.ts と同じ扱い）
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

/** 予定の一覧の木と「済みを消す」の配線（Spec 92 P6 の実機から）。規則は `scheduleTree.ts` が持つ。 */
const read = (rel: string): string => readFileSync(new URL(rel, import.meta.url), "utf8");
const dialog = read("../components/ScheduleDialog.vue");
const locales = ["ja", "en", "zh-Hans"].map(
  (name) => [name, JSON.parse(read(`../locales/${name}.json`))] as const,
);

describe("予定の一覧の木の配線", () => {
  it("一覧は絞り込んだ後の予定から木を組み、枝ごとに描く", () => {
    expect(dialog).toContain("agentScheduleTree(shownSchedules.value, state.goals, state.agents)");
    expect(dialog).toMatch(/<li v-for="group in tree" :key="group\.agentId"/);
    expect(dialog).toMatch(/<li v-for="branch in group\.branches" :key="branchKey\(group, branch\)"/);
    expect(dialog).toMatch(/v-for="task in branch\.tasks"/);
    // 予定を部品の中で目標ごとに振り分け直さない（規則が 2 箇所になる）。
    expect(dialog).not.toMatch(/shownSchedules\.value\.filter\(\(task\) => task\.goalId/);
  });

  it("枝の見出しを押すと畳める。畳んだ枝は予定を描かない", () => {
    expect(dialog).toMatch(/data-schedule-agent[\s\S]{0,300}@click="toggleFold\(agentKey\(group\)\)"/);
    expect(dialog).toMatch(/data-schedule-branch[\s\S]{0,300}@click="toggleBranch\(group, branch\)"/);
    expect(dialog).toMatch(/v-show="!isBranchCollapsed\(group, branch\)"/);
    expect(dialog).toContain("initiallyCollapsed(branch)");
  });

  it("選んだ予定が畳んだ枝の中なら、その枝を開く（選択が見えなくならない）", () => {
    expect(dialog).toMatch(/function select\([\s\S]{0,400}expandBranchOf\(/);
    // 開くのはサーヴァントの段と目標の枝の両方。
    const fn = /function expandBranchOf\([\s\S]*?\n}\n/.exec(dialog)?.[0] ?? "";
    expect(fn).toContain("folds[agentKey(group)] = false;");
    expect(fn).toContain("folds[branchKey(group, branch)] = false;");
  });

  it("済みを消すボタンは、見えている済みの予定があるときだけ出し、確認してから 1 本ずつ消す", () => {
    expect(dialog).toContain("doneOnce(shownSchedules.value)");
    expect(dialog).toMatch(/v-if="doneTasks\.length"[\s\S]{0,300}data-clear-done[\s\S]{0,200}@click="clearDone"/);
    const fn = /async function clearDone\(\)[\s\S]*?\n}\n/.exec(dialog)?.[0] ?? "";
    expect(fn).toContain("askConfirm(");
    expect(fn).toMatch(/for \(const task of targets\)[\s\S]{0,200}ipc\.deleteSchedule\(task\.id\)/);
    // 途中で失敗しても、消せた分を一覧に反映する。
    expect(fn).toMatch(/finally \{[\s\S]*await load\(\)/);
  });

  it("辞書 3 言語に木と消去の文がある", () => {
    for (const [name, dict] of locales) {
      for (const key of ["noGoalBranch", "branchCount", "clearDone", "clearDoneConfirmTitle", "clearDoneConfirmMessage", "clearDoneAction"]) {
        expect(dict.schedule[key], `${name} schedule.${key}`).toBeTruthy();
      }
    }
  });
});
