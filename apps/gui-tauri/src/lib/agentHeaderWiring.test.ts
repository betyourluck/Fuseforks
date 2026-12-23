/**
 * 左ペインの「サーヴァント」の見出し行とグループの行が、狭いときも 1 行に収まることの配線を機械で留める
 * （2026-12-23 利用者要望。それまでは稼働数が 3 行に折り返し、見出しの高さ 38px からはみ出していた）。
 *
 * 見出しは「稼働数を外す → 題が『…』で縮む」の順。出し分けは `AgentList.vue` の style の container query
 * （`agent-list`）と、要素に付ける印で決まる。閾値の値は留めない（`kizunaHeaderWiring` と同じ理由）が、
 * 外す順だけは留める。
 */
import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";
// @ts-expect-error 同上
import { fileURLToPath } from "node:url";

function read(rel: string): string {
  return readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8") as string;
}

const list = read("../components/AgentList.vue");

function header(src: string): string {
  const at = src.indexOf("<header");
  expect(at, "<header").toBeGreaterThan(-1);
  return src.slice(at, src.indexOf("</header>", at));
}

describe("agentHeader: 左ペインの見出し行", () => {
  const head = header(list);

  it("どの幅でも折り返さない", () => {
    expect(head.slice(0, head.indexOf(">") + 1)).toContain("whitespace-nowrap");
  });

  it("題は文字のまま「…」で縮み、全文と稼働数はホバーに残る", () => {
    expect(head).toContain('<h2 class="min-w-0 truncate font-semibold tracking-wide" :title="headingFull">');
    expect(list).toContain('`${t("agentList.heading")} ${runningSummary.value}`');
    // 見出しの前に印を置かない（題を印に替える形は同日にやめた）。
    expect(head.slice(0, head.indexOf("</h2>"))).not.toContain("<svg");
  });

  it("稼働数は隠すのが既定で、ボタンの文字より先に外れる", () => {
    expect(head).toContain('class="agent-head-count ');
    expect(list).toMatch(/\n\.agent-head-count\s*\{\s*display:\s*none;\s*\}/);
    const count = [...list.matchAll(/@container agent-list \(min-width: (\d+)px\) \{\s*(\S+)/g)];
    expect(count.map((m) => m[2])).toEqual([":root:lang(zh)", ".agent-head-count"]);
    const label = list.match(
      /@container agent-list \(max-width: (\d+)px\) \{\s*\.agent-list-action-label\s*\{\s*display:\s*none;/,
    );
    expect(label).not.toBeNull();
    for (const m of count) expect(Number(m[1])).toBeGreaterThan(Number(label![1]));
  });
});

describe("agentHeader: グループの見出し行", () => {
  const at = list.indexOf("data-group-header");
  const row = list.slice(at, list.indexOf("<VueDraggable", at));

  it("折り返さず、縮むのは名前だけ（全文と数はホバー）", () => {
    expect(at).toBeGreaterThan(-1);
    expect(row.slice(0, row.indexOf(">"))).toContain("whitespace-nowrap");
    expect((row.match(/\btruncate\b/g) ?? []).length).toBe(1);
    expect(row).toContain('class="truncate font-semibold" :title="sectionHover(section, shown)"');
    expect(list).toContain('${sectionCount(section, shown)}`;');
  });

  it("狭いときは「非表示」の札、次に数の順で外す", () => {
    const limit = (cls: string): number => {
      expect(row, cls).toMatch(new RegExp(`class="${cls}\\b`));
      const m = list.match(
        new RegExp(`@container agent-list \\(max-width: (\\d+)px\\) \\{\\s*\\.${cls}\\s*\\{\\s*display:\\s*none;`),
      );
      expect(m, cls).not.toBeNull();
      return Number(m![1]);
    };
    expect(limit("agent-group-hidden-label")).toBeGreaterThan(limit("agent-group-count"));
  });
});
