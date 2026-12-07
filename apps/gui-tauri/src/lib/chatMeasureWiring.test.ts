/**
 * 会話の読む幅（2026-12-07 利用者要望 —「会話ペインを横に広げすぎたときに、適度に横の余白を入れて
 * 読みやすく」）の配線を機械で留める。
 *
 * 規則は `style.css` の `.chat-measure > *`（直下の子に上限と左右の自動余白）で、掛ける先は
 * 会話の流れと入力欄の根の 2 つ。**クラス名を 3 ファイルで手で揃えている**ので、片方だけ改名すると
 * 上限が黙って効かなくなる（`chatZoomWiring` と同じ形）。値（60rem）の良し悪しは見ない — 読みやすい
 * 幅は人が実機で決める。
 */
import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";
// @ts-expect-error 同上
import { fileURLToPath } from "node:url";

function read(rel: string): string {
  return readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8");
}

/** コメントを落とす — 散文に出てくる語を定義と読み違えないため。 */
const css = read("../style.css").replace(/\/\*[\s\S]*?\*\//g, "");
const panel = read("../components/ChatPanel.vue");
const input = read("../components/ChatInput.vue");

/** テンプレートの範囲。閉じは `lastIndexOf`（`<template v-for>` が中にある）。 */
function template(src: string): string {
  return src.slice(src.indexOf("<template>"), src.lastIndexOf("</template>"));
}

describe("会話の読む幅の配線", () => {
  it("style.css の .chat-measure が直下の子に上限と左右の自動余白を掛ける", () => {
    const rule = /\.chat-measure > \*\s*\{([^}]*)\}/.exec(css);
    expect(rule, ".chat-measure > * の定義が style.css に無い").not.toBeNull();
    expect(rule![1]).toMatch(/max-width:\s*[\d.]+rem;/);
    expect(rule![1]).toMatch(/margin-inline:\s*auto;/);
  });

  it("掛ける先は会話の流れ（スクロールする側）と入力欄の根の 2 つ", () => {
    const body = template(panel);
    expect(body.match(/chat-measure/g) ?? []).toHaveLength(1);
    expect(body).toMatch(/class="chat-zoom chat-measure[^"]*overflow-y-auto/);

    const root = template(input);
    const rootTag = root.slice(root.indexOf("<div"), root.indexOf(">", root.indexOf("<div")) + 1);
    expect(rootTag).toContain("chat-measure");
    expect(rootTag).toContain('data-tour="chat"');
  });

  it("ペインの見出し行と .chat-panel のルートには掛けない（幅いっぱいの枠の側）", () => {
    const body = template(panel);
    const header = /<header[\s\S]*?>/.exec(body);
    expect(header).not.toBeNull();
    expect(header![0]).not.toContain("chat-measure");
    const root = /<div class="chat-panel[^"]*"/.exec(body);
    expect(root).not.toBeNull();
    expect(root![0]).not.toContain("chat-measure");
  });
});
