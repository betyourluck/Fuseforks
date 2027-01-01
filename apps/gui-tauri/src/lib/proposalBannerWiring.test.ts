// @ts-expect-error @types/node を入れない方針のため（editorSaveWiring.test.ts と同じ扱い）
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

/**
 * 会話ペインの「次の回の提案」の帯の配線（Spec 92 P6 の実機から）。
 *
 * 判定は `proposalBanner.ts` の純関数が持つ。ここが確かめるのは、画面がそれを読んでいること・
 * 帯の中で承認と却下が押せること・承認が目標のタブと同じ口を通ること。
 */
const read = (rel: string): string => readFileSync(new URL(rel, import.meta.url), "utf8");
const panel = read("../components/ChatPanel.vue");
const app = read("../App.vue");
const orchestrator = read("../composables/useOrchestrator.ts");
const locales = ["ja", "en", "zh-Hans"].map(
  (name) => [name, JSON.parse(read(`../locales/${name}.json`))] as const,
);

const band = /<div\s+v-if="proposal"[\s\S]*?\n    <\/div>/.exec(panel)?.[0] ?? "";

describe("提案の帯の配線", () => {
  it("帯は純関数を読み、提案がある間だけ、入力欄の上・承認待ちの帯の下に出す", () => {
    expect(panel).toContain("proposalBanner(state.goals, state.agents, state.goalSuggestions.length)");
    expect(band, "帯が無い").not.toBe("");
    expect(band).toContain("data-proposal-banner");
    const at = panel.indexOf('v-if="proposal"');
    expect(at).toBeGreaterThan(panel.indexOf('v-if="approval"'));
    expect(at).toBeLessThan(panel.indexOf("<ChatInput"));
    // 会話の表示倍率は掛けない・画面を覆う層を作らない。
    expect(band).not.toContain("chat-zoom");
    expect(band).not.toContain("fixed");
  });

  it("帯の中で却下と承認を押せる。承認は「今の会話に続ける」のチェックを運ぶ", () => {
    expect(band).toMatch(/<input[^>]*v-model="settings\.proposalContinueSession"[^>]*type="checkbox"/);
    expect(band).toContain('@click="rejectProposal(proposal.goalId)"');
    expect(band).toContain('@click="approveProposal(proposal.goalId)"');
    expect(band).toMatch(/:disabled="proposalBusy"[\s\S]*:disabled="proposalBusy"/);
    expect(panel).toMatch(/orchestrator\.approveGoalProposal\(goalId, settings\.proposalContinueSession\)/);
    expect(panel).toContain("orchestrator.rejectGoalProposal(goalId)");
    // 全文はホバーで読める（帯に出すのは先頭の 1 行）。
    expect(band).toContain(':title="proposal.message"');
    // 「全文」は帯のその場で開く（ホバーに頼らない。Spec 93 D6）。置き換わった提案では閉じる。
    expect(band).toContain("data-proposal-full");
    expect(band).toMatch(/v-if="proposalOpened === proposalKey"[\s\S]*\{\{ proposal\.message \}\}/);
  });

  it("チェックは端末に覚え、目標のタブと同じ設定を読む（部品の中に別の状態を持たない）", () => {
    expect(panel).not.toMatch(/proposalContinue = ref\(/);
    expect(read("../components/GoalsPane.vue")).toContain('v-model="settings.proposalContinueSession"');
  });

  it("共有の口は目標のタブと同じ IPC を呼び、失敗を通知し、目標を取り直す", () => {
    expect(orchestrator).toMatch(
      /async approveGoalProposal\(goalId: string, continueSession: boolean\)[\s\S]{0,260}ipc\.approveGoalProposal\(goalId, continueSession\)/,
    );
    expect(orchestrator).toMatch(/async rejectGoalProposal\(goalId: string\)[\s\S]{0,260}ipc\.rejectGoalProposal\(goalId\)/);
    expect(orchestrator).toMatch(/async approveGoalProposal[\s\S]{0,400}await refreshGoals\(\)/);
  });

  it("ほかの提案は目標のタブで見る（押すとスケジュールのダイアログが開く）", () => {
    expect(band).toMatch(/v-if="proposal\.others > 0"[\s\S]*emit\('open-schedules'\)/);
    expect(app).toMatch(/<ChatPanel[\s\S]{0,120}@open-schedules="openSchedules"/);
  });

  it("辞書 3 言語に帯の文がある", () => {
    for (const [name, dict] of locales) {
      for (const key of ["proposalBanner", "proposalApprove", "proposalMore", "proposalFull", "suggestionBanner"]) {
        expect(dict.chat[key], `${name} chat.${key}`).toBeTruthy();
      }
      for (const key of ["approveGoalProposal", "rejectGoalProposal"]) {
        expect(dict.orchestrator.op[key], `${name} op.${key}`).toBeTruthy();
      }
    }
  });
});
