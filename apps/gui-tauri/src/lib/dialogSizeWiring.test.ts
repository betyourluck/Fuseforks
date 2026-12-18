/**
 * ダイアログの最大化（2026-12-14 利用者要望）の配線を機械で留める。
 * 大きさのクラスの規則は `dialogSize.test.ts` が持つ。
 *
 * ここで留めるのは、型検査にも単体にも掛からない 3 つ:
 * - 対象の 11 個すべてが、見出しの `✕` の**直前**に `DialogSizeButton` を置くこと
 * - 本体の大きさが `dialogSizeClass` を通ること（固定の寸法を class に直書きに戻すと、
 *   最大化もはみ出しの上限も黙って効かなくなる）
 * - 最大化の上端（38px）がタイトルバーの高さと一致すること（手で揃えている）
 */
import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";
// @ts-expect-error 同上
import { fileURLToPath } from "node:url";

import { DIALOG_MAXIMIZED, TITLE_BAR_HEIGHT_PX } from "./dialogSize";

function read(rel: string): string {
  return readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8");
}

/** 最大化できるダイアログ。タイトルバーの 7 個 + サーヴァント編集・モデル登録・会話一覧・判断役の編集。**足したらここに書く。** */
const DIALOGS = [
  "OrdinanceDialog",
  "RoleDialog",
  "SkillDialog",
  "CommandApprovalDialog",
  "McpDialog",
  "ScheduleDialog",
  "SettingsDialog",
  "AgentSettingsDialog",
  "ModelTemplateDialog",
  "SessionDialog",
  "JudgeDialog",
] as const;

describe("ダイアログの最大化", () => {
  it.each(DIALOGS)("%s: ✕ の直前に最大化のボタンがある", (name) => {
    const src = read(`../components/${name}.vue`);
    const at = src.indexOf('<DialogSizeButton v-model="maximized" />');
    expect(at).toBeGreaterThan(-1);
    expect(src.indexOf("<DialogSizeButton", at + 1)).toBe(-1);
    // 直後の要素は閉じるボタン（中身が ✕）。
    const next = src.slice(at).match(/<DialogSizeButton[^>]*\/>\s*(<button[\s\S]*?<\/button>)/);
    expect(next?.[1]).toContain("✕");
  });

  it.each(DIALOGS)("%s: 本体の大きさは dialogSizeClass を通る", (name) => {
    const src = read(`../components/${name}.vue`);
    expect(src).toMatch(/:class="dialogSizeClass\('h-\[\d+px\] w-\[\d+px\]', maximized\)"/);
    expect(src).toMatch(/const maximized = ref\(false\);/);
    // 固定の寸法と丸みを class に直書きで残していない（残すと最大化しても大きさが変わらない）。
    expect(src).not.toMatch(/class="flex h-\[\d+px\] w-\[\d+px\]/);
  });

  it("最大化の上端はタイトルバーの高さ", () => {
    const titleBar = read("../components/TitleBar.vue");
    expect(titleBar).toContain(`h-[${TITLE_BAR_HEIGHT_PX}px] shrink-0 select-none`);
    expect(DIALOG_MAXIMIZED).toContain(`top-[${TITLE_BAR_HEIGHT_PX}px]`);
  });

  it("ボタンの文言は最大化 / 元に戻すの 2 つ", () => {
    const button = read("../components/DialogSizeButton.vue");
    expect(button).toContain("$t('common.dialogRestore')");
    expect(button).toContain("$t('common.dialogMaximize')");
    expect(button).toContain('@click="maximized = !maximized"');
  });
});
