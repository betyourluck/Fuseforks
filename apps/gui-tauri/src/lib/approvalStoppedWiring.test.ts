// @ts-expect-error @types/node を入れない方針のため（editorSaveWiring.test.ts と同じ扱い）
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

import en from "../locales/en.json";
import ja from "../locales/ja.json";

import { TASK_TONE, turnTone } from "./activityBoard";
/**
 * 承認待ちの印（Spec 72 D5）の受け口と、`approval_pending` の表示の配線。
 *
 * - `useOrchestrator` の `switch` は `default` も網羅検査も無いので、`approvalStopped` の
 *   `case` を忘れても黙る（印は `run.json` に無く、`toolInvoked` の経路では動かない）
 * - 作業状況の盤のタイルは分類（`activityBoard.ts`）と色（`PlanWavePane` の style）が別のファイルに
 *   あるので、片方だけ変えると承認待ちが別の色で出る
 */
const orchestrator = readFileSync(
  new URL("../composables/useOrchestrator.ts", import.meta.url),
  "utf8",
);
const waves = readFileSync(new URL("../components/PlanWavePane.vue", import.meta.url), "utf8");

function lookup(dict: Record<string, unknown>, key: string): unknown {
  return key
    .split(".")
    .reduce<unknown>((node, part) => (node as Record<string, unknown> | undefined)?.[part], dict);
}

describe("承認待ちの印の配線", () => {
  it("approvalStopped を受けたら承認画面の投影を取り直す", () => {
    const at = orchestrator.indexOf('case "approvalStopped":');
    expect(at).toBeGreaterThan(-1);
    const body = orchestrator.slice(at, orchestrator.indexOf("break;", at));
    expect(body).toContain("refreshCommandRequests()");
  });

  it("作業状況の盤は承認待ちを人の手番の色で出す（失敗色にしない）", () => {
    expect(waves).toContain('approval_pending: "waves.state.approval_pending"');
    // 分類は純関数（Spec 88）。計画のタスクでも、ターンの終わり方でも同じ見た目になる。
    expect(TASK_TONE.approval_pending).toBe("person");
    expect(turnTone({ stop: { kind: "approval_pending" }, handedTo: [] })).toBe("person");
    expect(waves).toContain('person: "tile-person"');
    expect(waves).toMatch(/\.tile-person \{\s*background: var\(--color-warn\);/);
  });

  it("実行時に組む鍵は ja / en の両方にある", () => {
    for (const key of ["waves.state.approval_pending", "stats.stop.approvalPending"]) {
      expect(lookup(ja as Record<string, unknown>, key), `ja: ${key}`).toBeTypeOf("string");
      expect(lookup(en as Record<string, unknown>, key), `en: ${key}`).toBeTypeOf("string");
    }
  });
});
