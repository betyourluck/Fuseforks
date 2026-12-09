/**
 * 左と中央のペインを畳む配線（2026-12-07 利用者要望）を機械で留める。
 *
 * 規則は `lib/paneLayout.ts` の純関数で、ここは**テンプレートが規則どおりに繋がっているか**だけを見る。
 * どれも型検査にも lint にも掛からない — 仕切りの `v-show` を外すと列の数と子の数がずれ、会話ペインが
 * 2px の列に押し込まれる / 矢印を見出しから外すと畳んだペインを戻せなくなる。
 */
import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";
// @ts-expect-error 同上
import { fileURLToPath } from "node:url";

function read(rel: string): string {
  return readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8");
}

const app = read("../App.vue");
const list = read("../components/AgentList.vue");
const map = read("../components/TopologyMap.vue");
const rail = read("../components/AgentRail.vue");
const toggle = read("../components/PaneToggle.vue");

/** テンプレートの範囲（`<template>` の最初から最後の `</template>` まで）。 */
function template(src: string): string {
  return src.slice(src.indexOf("<template>"), src.lastIndexOf("</template>"));
}

/** 部品の最初の `<header` から閉じタグまで（ペインの見出し行）。 */
function firstHeader(src: string): string {
  const body = template(src);
  const at = body.indexOf("<header");
  expect(at, "<header").toBeGreaterThan(-1);
  return body.slice(at, body.indexOf("</header>", at));
}

/** `marker` を含む開きタグ 1 つ（`<` から `>` まで）。 */
function tagWith(src: string, marker: string): string {
  const at = src.indexOf(marker);
  expect(at, marker).toBeGreaterThan(-1);
  const start = src.lastIndexOf("<", at);
  return src.slice(start, src.indexOf(">", at) + 1);
}

describe("paneCollapse: 見出しの左端の矢印", () => {
  it("サーヴァント一覧の見出しで、題の前に左の矢印", () => {
    const header = firstHeader(list);
    const toggleAt = header.indexOf('<PaneToggle pane="left"');
    expect(toggleAt, "PaneToggle left").toBeGreaterThan(-1);
    expect(toggleAt).toBeLessThan(header.indexOf("<h2"));
  });

  it("絆の見出しで、題の前に中央の矢印", () => {
    const header = firstHeader(map);
    const toggleAt = header.indexOf('<PaneToggle pane="center"');
    expect(toggleAt, "PaneToggle center").toBeGreaterThan(-1);
    expect(toggleAt).toBeLessThan(header.indexOf('$t("map.heading")'));
  });

  it("縦バーのいちばん上に左の矢印（畳んだ一覧を戻す口）", () => {
    const body = template(rail);
    const toggleAt = body.indexOf('<PaneToggle pane="left"');
    expect(toggleAt, "PaneToggle left").toBeGreaterThan(-1);
    expect(toggleAt).toBeLessThan(body.indexOf("<ul"));
  });

  // 2026-12-09 利用者要望 —「左を畳んだときの » は、中央の付箋の » と同じ青にし、触れると青い矩形が出る」。
  it("畳んでいる側の矢印は accent で、触れると accent の枠が出る（開いている側は今までどおり）", () => {
    const binding = toggle.match(/:class="\s*collapsed\s*\?\s*'([^']*)'\s*:\s*'([^']*)'/);
    expect(binding, "collapsed で切り替える :class").not.toBeNull();
    const [, whenCollapsed, whenOpen] = binding!;
    expect(whenCollapsed).toContain("text-accent");
    expect(whenCollapsed).toContain("border-transparent");
    // 枠の濃さは付箋のタブの触れたときと同じ。光は付けない（初版は実機で「光りすぎ」）。
    expect(whenCollapsed).toContain("hover:border-accent/60");
    expect(whenCollapsed).not.toContain("shadow");
    expect(app).toContain("hover:border-accent/60");
    expect(whenOpen).toContain("text-ink-dim");
    expect(whenOpen).not.toContain("border");
    // 付箋のタブの矢印も同じ色のトークン。
    expect(app).toContain('class="size-3.5 shrink-0 text-accent"');
  });

  it("矢印は畳む状態の composable を読み書きする（置き場の間で食い違わない）", () => {
    expect(toggle).toContain("usePaneLayout()");
    expect(toggle).toMatch(/@click="toggleCollapse\(pane\)"/);
    expect(toggle).toMatch(/:aria-expanded="!collapsed"/);
  });
});

describe("paneCollapse: App.vue のグリッド", () => {
  const body = template(app);

  it("列は paneColumns、仕切りは visibleSplitters（同じ規則の表裏）", () => {
    expect(app).toContain("paneColumns(layout, collapse)");
    expect(app).toContain("visibleSplitters(collapse)");
    expect(body).toContain(':style="{ gridTemplateColumns: columns }"');
  });

  it("左右の仕切りが畳む状態で出し分けられる", () => {
    expect(tagWith(body, "app.splitters.left")).toContain('v-show="splitters.left"');
    expect(tagWith(body, "app.splitters.right")).toContain('v-show="splitters.right"');
  });

  it("左は一覧を v-show で残し、畳んでいる間は縦バー", () => {
    expect(body).toMatch(/<AgentList v-show="!collapse\.left" \/>/);
    expect(body).toMatch(/<AgentRail v-if="collapse\.left" \/>/);
  });

  it("中央は地図を v-show で残し、下段は v-if で外す（畳むと列ごと消える）", () => {
    const main = tagWith(body, "gridTemplateRows: centerRows");
    expect(main).toContain('v-show="!collapse.center"');
    expect(tagWith(body, 'data-tour="board"')).toContain('v-if="!collapse.center"');
  });

  it("畳んだ中央を戻す付箋のタブ: 畳んでいる間だけ・列を取らない・会話ペインの左端・押すと開く", () => {
    const tab = tagWith(body, "data-center-tab");
    expect(tab).toContain('v-if="collapse.center"');
    expect(tab).toMatch(/class="[^"]*\babsolute\b/);
    expect(tab).toContain("left: `${centerTabX}px`");
    expect(tab).toContain("@click=\"toggleCollapse('center')\"");
    expect(app).toContain("centerTabLeft(layout, collapse)");
    // 位置の基準になるので、グリッド自身が位置指定されている。
    expect(tagWith(body, "gridTemplateColumns: columns")).toMatch(/class="grid relative/);
  });

  it("付箋のタブ: 計画の確認待ちがあれば件数と accent。数えるのは下段のタブと同じ pendingWaveCount", () => {
    const tab = tagWith(body, "data-center-tab");
    expect(app).toContain("pendingWaveCount(state.planWaves)");
    expect(tab).toContain(":class=\"centerTabPending > 0 ? 'border-accent/60 text-accent' : 'border-line text-ink-dim'\"");
    expect(tab).toContain(':title="centerTabTitle"');
    // 色は排他の 2 組。固定の class に text-ink-dim / border-line を残すと accent と同じ強さで競る。
    expect(tab).not.toMatch(/\sclass="[^"]*\btext-ink-dim\b/);
    expect(tab).not.toMatch(/\sclass="[^"]*\bborder-line\b/);
    const badge = body.slice(body.indexOf("data-center-tab-pending") - 200, body.indexOf("data-center-tab-pending") + 200);
    expect(badge).toContain('v-if="centerTabPending > 0"');
    expect(app).toContain('t("paneToggle.expandPending", { count: centerTabPending.value })');
  });

  it("グリッドの子の並びは 左 / 左の仕切り / 中央 / 右の仕切り / 右（列の並びと同じ。タブは最後）", () => {
    const order = [
      body.indexOf("<AgentList"),
      body.indexOf("app.splitters.left"),
      body.indexOf("gridTemplateRows: centerRows"),
      body.indexOf("app.splitters.right"),
      body.indexOf("<ChatPanel"),
      body.indexOf("data-center-tab"),
    ];
    expect(order.every((at) => at > -1), JSON.stringify(order)).toBe(true);
    expect([...order].sort((a, b) => a - b)).toEqual(order);
  });

  it("案内を出すときは畳んだペインを開く", () => {
    expect(app).toMatch(/watch\(showTour, \(shown\) => \{\s*if \(shown\) expandAll\(\);/);
  });
});

describe("paneCollapse: 縦バー", () => {
  it("並べるのは railAgents、押すと一覧のカードと同じ select（地図へのドラッグは kizunaDropWiring）", () => {
    expect(rail).toContain("railAgents(state.agents, state.groups, hiddenGroups.hidden)");
    expect(template(rail)).toContain('@click="onClick(agent)"');
    const click = rail.slice(rail.indexOf("function onClick"), rail.indexOf("\n}", rail.indexOf("function onClick")));
    expect(click).toContain("orchestrator.select(agent.id)");
  });
});

describe("paneCollapse: 辞書", () => {
  // 矢印の文言の鍵は実行時に組む（`paneToggle.${…}.${pane}`）ので、`usedKeys.test.ts` の字面の網に掛からない。
  const keys = [
    ["paneToggle", "collapse", "left"],
    ["paneToggle", "collapse", "center"],
    ["paneToggle", "expand", "left"],
    ["paneToggle", "expand", "center"],
    ["paneToggle", "tabLabel"],
    ["paneToggle", "expandPending"],
    ["agentRail", "label"],
  ];

  for (const lang of ["ja", "en", "zh-Hans"]) {
    it(`${lang} に矢印・付箋のタブ・縦バーの文言がある`, () => {
      const dict = JSON.parse(read(`../locales/${lang}.json`)) as Record<string, unknown>;
      for (const path of keys) {
        let node: unknown = dict;
        for (const part of path) node = (node as Record<string, unknown> | undefined)?.[part];
        expect(typeof node, `${lang}: ${path.join(".")}`).toBe("string");
      }
    });
  }
});
