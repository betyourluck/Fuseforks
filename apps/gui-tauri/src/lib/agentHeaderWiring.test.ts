/**
 * 左ペインの「サーヴァント」の見出し行が、狭いときに魂の印だけへ替わることの配線を機械で留める
 * （2026-12-23 利用者要望 —「幅が短くなったとき、サーヴァントという文字と xx/xx 稼働は消してもいい」。
 * それまでは稼働数が 3 行に折り返し、見出しの高さ 38px からはみ出していた）。
 *
 * 出し分けは `AgentList.vue` の style の container query（`agent-list`）と、見出しに付ける
 * `agent-head-wide` / `agent-head-narrow` で決まる。閾値の値は留めない（`kizunaHeaderWiring` と同じ理由）が、
 * **題を先に縮め、ボタンの文字は後で消す順**だけは留める。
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
const map = read("../components/TopologyMap.vue");

function header(src: string): string {
  const at = src.indexOf("<header");
  expect(at, "<header").toBeGreaterThan(-1);
  return src.slice(at, src.indexOf("</header>", at));
}

/** 魂の印の 1 本目の線。 */
const SOUL = "M12 3c1.2 2.6-.4 4.2 1.6 6.6";

describe("agentHeader: 左ペインの見出し行", () => {
  const head = header(list);

  it("どの幅でも折り返さない", () => {
    expect(head.slice(0, head.indexOf(">") + 1)).toContain("whitespace-nowrap");
  });

  it("題と稼働数は広いときだけ、魂の印は狭いときだけ", () => {
    expect((head.match(/class="agent-head-wide\b/g) ?? []).length).toBe(2);
    const at = head.indexOf('class="agent-head-narrow"');
    expect(at).toBeGreaterThan(-1);
    const narrow = head.slice(at, head.indexOf("</h2>", at));
    expect(narrow).toContain(SOUL);
    // 消した文字はホバーと読み上げに残す。
    expect(narrow).toContain(':title="headingFull"');
    expect(narrow).toContain(':aria-label="headingFull"');
    expect(list).toContain('`${t("agentList.heading")} ${runningSummary.value}`');
  });

  it("魂の印は左ペインだけが使い、絆の見出しは別の絵", () => {
    expect(header(map)).not.toContain(SOUL);
  });

  it("狭い側が既定で、題のほうがボタンの文字より先に縮む", () => {
    expect(list).toMatch(/\n\.agent-head-wide\s*\{\s*display:\s*none;\s*\}/);
    const wide = [...list.matchAll(/@container agent-list \(min-width: (\d+)px\) \{\s*(\S+)/g)];
    expect(wide.map((m) => m[2])).toEqual([":root:lang(zh)", ".agent-head-wide"]);
    const label = list.match(
      /@container agent-list \(max-width: (\d+)px\) \{\s*\.agent-list-action-label\s*\{\s*display:\s*none;/,
    );
    expect(label).not.toBeNull();
    for (const m of wide) expect(Number(m[1])).toBeGreaterThan(Number(label![1]));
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
