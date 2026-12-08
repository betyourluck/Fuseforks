/**
 * 「手分けを許す」（Spec 81）の配線を機械で留める。
 *
 * 型検査に掛からない食い違いが 4 つある:
 *
 * - `snapshotToSpec` が `allowPlan` を写さないと、保存のたびに既定（真）へ戻る
 * - dirty 判定に無いと、チェックを変えても保存ボタンが有効にならない
 * - 確認のチェックが `disabled` にならないと、効かない設定を触らせる
 * - 説明文の条件を部品に直書きすると、「使えません」と「撒く前に止まります」が同時に出る
 */
import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";
// @ts-expect-error 同上
import { fileURLToPath } from "node:url";

import en from "../locales/en.json";
import ja from "../locales/ja.json";
import zh from "../locales/zh-Hans.json";

function read(rel: string): string {
  return readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8");
}

/** `<script>` と HTML コメントを落としたテンプレート（コメントの字面で通さない）。 */
function template(src: string): string {
  const start = src.indexOf("<template>");
  return src.slice(start).replace(/<!--[\s\S]*?-->/g, "");
}

/** `marker` を含む開きタグ 1 つ（`<` から `>` まで）。 */
function tagWith(src: string, marker: string): string {
  const at = src.indexOf(marker);
  expect(at, `${marker} が在ること`).toBeGreaterThan(-1);
  return src.slice(src.lastIndexOf("<", at), src.indexOf(">", at) + 1);
}

const dialog = read("../components/AgentSettingsDialog.vue");
const view = template(dialog);
const script = dialog.slice(0, dialog.indexOf("<template>"));

describe("欄の写し", () => {
  it("snapshotToSpec が allowPlan を写す", () => {
    expect(read("./agentSpec.ts")).toMatch(/allowPlan:\s*snapshot\.allowPlan/);
  });

  it("新規作成の既定は真", () => {
    expect(read("../components/AgentList.vue")).toMatch(/allowPlan:\s*true/);
  });

  it("dirty 判定に allowPlan が在る", () => {
    expect(script).toMatch(/current\.allowPlan\s*!==\s*source\.allowPlan/);
  });
});

describe("設定ダイアログの並び", () => {
  it("「手分けを許す」は「転送を許す」の次、「撒く前に確認する」はその次に在る", () => {
    const handoff = view.indexOf('v-model="draft.allowHandoff"');
    const plan = view.indexOf('v-model="draft.allowPlan"');
    const review = view.indexOf('v-model="draft.planReview"');
    expect(handoff).toBeGreaterThan(-1);
    expect(plan).toBeGreaterThan(handoff);
    expect(review).toBeGreaterThan(plan);
  });

  it("確認のチェックは、手分けを外している間 disabled", () => {
    expect(tagWith(view, 'v-model="draft.planReview"')).toContain(':disabled="!draft.allowPlan"');
  });

  it("確認のチェックは字下げしてぶら下げる", () => {
    const at = view.indexOf('v-model="draft.planReview"');
    const label = view.slice(view.lastIndexOf("<label", at), at);
    expect(label).toContain("data-plan-review");
    expect(label).toMatch(/\bml-\d/);
  });

  it("説明文の条件は planHints の 1 実装から引く（部品に直書きしない）", () => {
    expect(script).toMatch(/planHints\(/);
    expect(script).toMatch(/servantPeerCount\(/);
    expect(tagWith(view, "data-plan-hint-off")).toContain('v-if="planHint.off"');
    expect(tagWith(view, "data-plan-hint-needs-two")).toContain('v-if="planHint.needsTwo"');
    expect(tagWith(view, "data-plan-hint-review")).toContain('v-if="planHint.review"');
    // 旧い条件（確認の値だけを見る）が残っていない。
    expect(view).not.toContain('v-if="draft.planReview"');
  });
});

describe("辞書", () => {
  const settings = [ja, en, zh].map((d) => d.agentSettings as unknown as Record<string, string>);

  it("新しい鍵が 3 言語に在る", () => {
    for (const s of settings) {
      for (const key of ["allowPlan", "allowPlanHint", "allowPlanNeedsTwo", "planReview", "planReviewHint"]) {
        expect(s[key], key).toBeTruthy();
      }
    }
  });

  it("転送を外したときの説明は、手分けに触れない（allowPlan の値で嘘にならない）", () => {
    expect(settings[0].allowHandoffHint).not.toContain("手分け");
    expect(settings[1].allowHandoffHint.toLowerCase()).not.toContain("split");
    expect(settings[2].allowHandoffHint).not.toContain("分配");
    expect(settings[2].allowHandoffHint).not.toContain("分工");
  });

  it("ラベルの語は 3 言語とも、ツールの表示名（tools.plan）と同じ語", () => {
    // 画面の名詞は 1 つにそろえる（Spec 81 D5）。
    expect(settings[0].allowPlan).toContain("手分け");
    expect(settings[1].allowPlan.toLowerCase()).toContain("split");
    expect(settings[2].allowPlan).toContain("分工");
    expect(settings[0].planReview).not.toContain("plan");
  });
});
