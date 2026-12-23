/**
 * サーヴァントの絆の見出し行が、狭いときに件数を数だけに替え、題を「…」で縮めることの配線を機械で留める
 * （2026-12-10 利用者要望「中央ペインが狭いと文字がはみ出る」。題を印に替える形は 2026-12-23 にやめた —
 * 「サーヴァ…のほうがよかった」）。
 *
 * 出し分けは `style.css` の container query（`kizuna-header`）と、`TopologyMap.vue` が付ける
 * `kizuna-head-wide` / `kizuna-head-narrow` の 2 つの印で決まる。**名前は 2 ファイルで手で
 * 揃えている**ので、片方だけ改名すると切り替えが黙って効かなくなる（`bottomPaneHeaderWiring` と同じ形）。
 * 閾値の値は留めない — 字幅の見積もりで決めた数で、言語のラベルが変われば測り直すもの。
 */
import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";
// @ts-expect-error 同上
import { fileURLToPath } from "node:url";

function read(rel: string): string {
  return readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8") as string;
}

const map = read("../components/TopologyMap.vue");
const css = read("../style.css");

function header(src: string): string {
  const at = src.indexOf("<header");
  expect(at, "<header").toBeGreaterThan(-1);
  return src.slice(at, src.indexOf("</header>", at));
}

describe("kizunaHeader: 絆の見出し行", () => {
  const head = header(map);
  const open = head.slice(0, head.indexOf(">") + 1);

  it("見出し行がコンテナで、どの幅でも折り返さない", () => {
    expect(open).toMatch(/class="kizuna-header\b/);
    expect(open).toContain("whitespace-nowrap");
  });

  it("題はどの幅でも文字のまま「…」で縮み、件数は狭いときに数だけになる", () => {
    expect(head).toContain(
      '<span class="min-w-0 truncate font-medium text-ink" :title="summaryFull">{{ $t("map.heading") }}</span>',
    );
    expect(head).not.toContain("<svg");
    expect((head.match(/class="kizuna-head-wide\b/g) ?? []).length).toBe(1);
    expect(head).toContain('$t("map.summary"');
    const at = head.indexOf("kizuna-head-narrow");
    expect(at).toBeGreaterThan(-1);
    const narrow = head.slice(at, head.indexOf("</span>", at));
    // 全文はホバーと読み上げに残す。
    expect(narrow).toContain(':title="summaryFull"');
    expect(narrow).toContain(':aria-label="summaryFull"');
    // 数は wide と同じ値から引く（2 箇所で数えない）。
    expect(head).toContain("{{ visible.length }} / {{ tieCount }}");
    expect(head).toContain('<template v-if="bidirectionalCount"> ({{ bidirectionalCount }})</template>');
  });

  it("全文は題・件数・双方向の内訳を同じ辞書の鍵から組む", () => {
    expect(map).toContain('t("map.heading")');
    expect(map).toContain('t("map.summary", { nodes: visible.value.length, edges: tieCount.value })');
    expect(map).toContain('t("map.bidirectional", { count: bidirectionalCount.value })');
  });
});

describe("kizunaHeader: style.css", () => {
  it("コンテナの名前が見出し行の印と一致する", () => {
    expect(css).toMatch(/\.kizuna-header\s*\{[^}]*container-type:\s*inline-size/);
    expect(css).toMatch(/\.kizuna-header\s*\{[^}]*container-name:\s*kizuna-header/);
  });

  it("狭い側が既定（広い文は display: none から始まる）", () => {
    expect(css).toMatch(/\n\.kizuna-head-wide\s*\{\s*display:\s*none;\s*\}/);
  });

  it("2 段の閾値: 英語と中文を名指しで狭く、それ以外は広い側", () => {
    const named = css.indexOf(":root:is(:lang(en), :lang(zh)) .kizuna-head-wide");
    expect(named).toBeGreaterThan(-1);
    const queries = css.match(/@container kizuna-header \(min-width: \d+px\)/g) ?? [];
    expect(queries.length).toBe(2);
    const plain = css.slice(css.lastIndexOf("@container kizuna-header"));
    expect(plain).toMatch(/\{\s*\.kizuna-head-wide\s*\{\s*display:\s*inline;/);
    expect(plain).toMatch(/\.kizuna-head-narrow\s*\{\s*display:\s*none;/);
  });
});
