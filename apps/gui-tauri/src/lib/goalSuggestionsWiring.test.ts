/** 目標の案（Spec 93 P2）の配線の走査。規則は `goalSuggestions.test.ts`、ここは部品がその規則を通っているかを見る。 */
import { describe, expect, it } from "vitest";

import { REPLACED_FIELDS } from "./goalSuggestions";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";

const read = (rel: string): string => readFileSync(new URL(rel, import.meta.url), "utf8");
const banner = read("../components/GoalSuggestionBanner.vue");
const detail = read("../components/GoalSuggestionDetail.vue");
const pane = read("../components/GoalsPane.vue");
const panel = read("../components/ChatPanel.vue");
const app = read("../App.vue");
const dialog = read("../components/ScheduleDialog.vue");
const settings = read("../components/AgentSettingsDialog.vue");
const orchestrator = read("../composables/useOrchestrator.ts");
const rules = read("./goalSuggestions.ts");
const rustGoal = read("../../../../crates/fuseforks-core/src/goal.rs");
const rustSuggestion = read("../../../../crates/fuseforks-core/src/goal_suggestion.rs");

describe("コアと同じ値", () => {
  it("天井・最初の 1 回の範囲・依頼文の上限", () => {
    expect(rustSuggestion).toContain("DEFAULT_CEILING: u64 = 2_000_000;");
    expect(rules).toContain("SUGGESTED_CEILING = 2_000_000;");
    expect(rustGoal).toMatch(/MIN_PROPOSAL_MINUTES: u64 = 5;/);
    expect(rustGoal).toMatch(/MAX_PROPOSAL_MINUTES: u64 = 43_200;/);
    expect(rules).toContain("{ min: 5, max: 43_200 }");
    expect(rustGoal).toMatch(/MAX_PROPOSAL_CHARS: usize = 2_000;/);
    expect(rules).toContain("MAX_FIRST_RUN_CHARS = 2_000;");
  });
});

describe("会話ペインの帯", () => {
  it("純関数が選んだ 1 件を、次の回の帯の下・入力欄の上に出す", () => {
    expect(panel).toContain("suggestionBanner(state.goals, state.goalSuggestions, state.agents)");
    const at = panel.indexOf("<GoalSuggestionBanner");
    expect(at).toBeGreaterThan(panel.indexOf("data-proposal-banner"));
    expect(at).toBeLessThan(panel.indexOf("<ChatInput"));
  });

  it("置き換わった案は、承認か却下まで知らせを出す。変わった所は分かるときだけ", () => {
    expect(banner).toMatch(/<p v-if="one\.replaced > 0"[^>]*text-warn[^>]*data-goal-suggestion-replaced>/);
    expect(banner).toContain("state.replacedSuggestions[one.value.id]");
    expect(banner).toContain('$t("chat.suggestionReplacedFields", { fields: changed })');
    expect(banner).toContain('$t("chat.suggestionReplaced")');
    // 1 回目は知らせと重なるので、回数は 2 回から。
    expect(banner).toContain('v-if="one.replaced > 1"');
    // 取り直しの前の一覧と比べる（代入の後だと、いつも同じものどうしになる）。
    expect(orchestrator).toMatch(
      /const next = await ipc\.listGoalSuggestions\(\);\s*state\.replacedSuggestions = trackReplaced\(state\.replacedSuggestions, state\.goalSuggestions, next\);\s*state\.goalSuggestions = next;/,
    );
  });

  it("変わった所の名前が 3 言語にある", () => {
    for (const lang of ["ja", "en", "zh-Hans"]) {
      const dict = JSON.parse(read(`../locales/${lang}.json`));
      for (const field of REPLACED_FIELDS) expect(dict.goals.suggestion.field[field], `${lang} ${field}`).toBeTruthy();
      expect(dict.goals.suggestion.fieldJoin, lang).toBeTruthy();
    }
  });

  it("全文・却下・直す・承認がこの順に並び、見えている案の id で操作する", () => {
    const order = ["chat.proposalFull", "goals.proposalReject", "goals.suggestion.edit", "chat.proposalApprove"];
    const at = order.map((key) => banner.indexOf(`$t("${key}")`));
    expect(at.every((n) => n > 0)).toBe(true);
    expect([...at].sort((a, b) => a - b)).toEqual(at);
    expect(banner).toContain("await op(one.value.id);");
    expect(banner).toContain("@click=\"emit('edit', one.id)\"");
  });

  it("「直す」は案の id を持って目標のタブの作成欄を開く", () => {
    expect(panel).toContain("@edit=\"emit('open-schedules', $event)\"");
    expect(app).toMatch(/<ChatPanel[\s\S]{0,120}@open-schedules="openSchedules"/);
    // タイトルバーからは案を持たない（クリックのイベントを id と取り違えない）。
    expect(app).toMatch(/<TitleBar[\s\S]*?@open-schedules="openSchedules\(\)"/);
    expect(app).toContain(':edit-suggestion="editSuggestion"');
    expect(dialog).toContain(':edit-suggestion="editSuggestion"');
    expect(pane).toMatch(/\(\) => props\.editSuggestion,[\s\S]{0,260}editSuggestionForm\(one\)[\s\S]{0,40}immediate: true/);
  });

  it("全文には依頼文まで入り、日時は計算して出さない", () => {
    for (const field of ["suggestion.objective", "suggestion.doneWhen", "suggestion.firstRun.message"]) {
      expect(detail).toContain(field);
    }
    expect(detail).toContain("afterApproval(suggestion.firstRun.afterMinutes)");
    expect(detail + banner).not.toMatch(/afterMinutes \*/);
  });
});

describe("目標のタブ", () => {
  it("直している間に置き換わっても書きかけを消さず、承認だけを止める", () => {
    expect(pane).toContain('if (!gone || panel.value !== "suggestion" || busy.value) return;');
    expect(pane).toContain('v-if="panel === \'accept\' && suggestionGone && !busy"');
    expect(pane).toContain(':disabled="!acceptValid || suggestionGone || busy"');
  });

  it("素の承認は null、直して承認は欄の中身を送る", () => {
    expect(pane).toContain("edit ? toEditedSuggestion(form, firstRun) : null");
    expect(pane).toContain('@click="acceptSuggestion(opened, false)"');
    expect(pane).toContain('@click="acceptSuggestion(opened, true)"');
  });
});

describe("共有状態・通知・設定", () => {
  it("起動時とイベントで取り直し、読めなくても起動は止めない", () => {
    expect(orchestrator).toMatch(/void refreshGoals\(\);\s*void refreshGoalSuggestions\(\);/);
    const arm = /case "goalSuggestionsChanged": \{([\s\S]*?)\n {4}\}/.exec(orchestrator);
    expect(arm![1]).toContain("void refreshGoalSuggestions();");
    expect(arm![1]).toContain("osNoticeFor(event)");
    expect(arm![1]).toContain("!isBackground(document)");
    expect(orchestrator).toMatch(/try \{\s*const next = await ipc\.listGoalSuggestions\(\);[\s\S]{0,200}?\} catch/);
  });

  it("個体の設定のチェックは、変えたら保存できる", () => {
    expect(settings).toContain('v-model="draft.allowGoalSuggestions"');
    expect(settings).toContain("current.allowGoalSuggestions !== source.allowGoalSuggestions");
  });
});
