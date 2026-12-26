/**
 * 作業状況の盤の**配線**を機械で留める（Spec 88 / `activity_contract`）。
 *
 * 列・行・タイルの規則は `activityBoard.test.ts`、見え方は `useActivityView.test.ts` が見る。ここは型検査に
 * 掛からない継ぎ目だけ — コアの数字と綴り、イベントの受け口、部品が規則の側から引いているか、辞書。
 */
import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";
// @ts-expect-error 同上
import { fileURLToPath } from "node:url";

import { ACTIVITY_LIMIT } from "./activityBoard";

const read = (rel: string): string => readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8");

const core = read("../../../../crates/fuseforks-core/src/activity.rs");
const orchestrator = read("../composables/useOrchestrator.ts");
const pane = read("../components/PlanWavePane.vue");
const map = read("../components/TopologyMap.vue");
const style = pane.slice(pane.indexOf("<style"));

describe("作業状況の盤の配線", () => {
  it("上限はコアと同じ", () => {
    expect(core).toContain(`pub const ACTIVITY_CAPACITY: usize = ${ACTIVITY_LIMIT};`);
  });

  it("イベントを受けて合流し、起動時は波の後に一覧を引く。会話を消したら盤からも外す", () => {
    const at = orchestrator.indexOf('case "activityChanged":');
    expect(at).toBeGreaterThan(-1);
    expect(orchestrator.slice(at, orchestrator.indexOf("break;", at))).toContain("requestOf(event)");
    // 波より先に合流すると、確認待ちの計画を持つ依頼を上限で落としうる。
    expect(orchestrator.indexOf("await ipc.listActivity()")).toBeGreaterThan(
      orchestrator.indexOf("await ipc.listPlanWaves()"),
    );
    const del = orchestrator.slice(orchestrator.indexOf("async deleteSession("));
    expect(del.slice(0, del.indexOf("},\n"))).toContain("request.sessionId !== sessionId");
  });

  it("タイルの色は見た目の全部にあり、部品は状態を自分で判定しない", () => {
    const map = pane.slice(pane.indexOf("const TONE_CLASS"), pane.indexOf("};", pane.indexOf("const TONE_CLASS")));
    for (const name of new Set(map.match(/tile-[a-z]+/g))) expect(style, name).toContain(`.${name} {`);
    expect(pane).not.toMatch(/stop\.kind ===/);
  });

  it("弱めた色は oklab で混ぜ、動きを減らす設定では明滅を止める", () => {
    expect(style).toContain("color-mix(in oklab, var(--color-run) 45%");
    expect(style).not.toContain("in oklch");
    expect(style.slice(style.indexOf("prefers-reduced-motion"))).toContain("animation: none");
    // 色の値を直に書かない（トークンだけ）。
    expect(style).not.toMatch(/#[0-9a-f]{3,8}\b|rgb\(|oklch\(/i);
  });

  it("開けない列は押しても何もしない。見出しと名前の列はスクロールしても残る", () => {
    expect(pane).toMatch(/if \(!column\.openable \|\| !column\.sessionId\) return;/);
    expect(pane).toContain(':aria-disabled="!column.openable"');
    expect(pane).toMatch(/activity-head sticky top-0/);
    expect(pane).toMatch(/sticky left-0 z-20/);
  });

  it("盤は触れている所を渡し、離れたときとタブを替えたときに消す", () => {
    expect(pane).toMatch(/focusOf\(columns\.value, pointed\.value \?\? focused\.value\)/);
    expect(pane).toContain('@pointerleave="pointed = null"');
    expect(pane).toContain('@blur="focused = null"');
    expect(pane).toMatch(/onBeforeUnmount\(\(\) => \{\s*mapFocus\.value = null;/);
    // 盤は地図の作りを知らない。
    expect(pane).not.toContain("data-kizuna");
  });

  it("地図は光らせるだけ — 輪のクラスと辺の太さの 2 箇所でしか読まない", () => {
    const script = map.slice(0, map.indexOf("<template"));
    const reads = script.split("\n").filter((line) => line.includes("activityFocus.value"));
    expect(reads).toHaveLength(2);
    expect(reads.join("\n")).toMatch(/edgeIsLit\(/);
    expect(reads.join("\n")).toMatch(/is-lit/);
    expect(map.slice(map.indexOf("<template"))).not.toContain("activityFocus");
    // 地図は依頼を知らない。
    expect(map).not.toMatch(/state\.activity|activityBoard/);
    // 選択の太さと色が、光らせる規則に負けない（後ろに書いてあるほうが勝つ）。
    expect(map.indexOf(".is-selected .kizuna-ring")).toBeGreaterThan(map.indexOf(".is-lit .kizuna-ring"));
  });

  it("行の名前は、絆の見出しが短くなるのと同じ幅で消える", () => {
    const css = read("../style.css");
    const widths = (name: string) =>
      [...css.matchAll(new RegExp(`@container ${name} \\(min-width: (\\d+)px\\)`, "g"))].map((m) => Number(m[1]));
    // 見出し行は左右 12px の余白の内側を測る（`px-3`）。盤はペインの幅を測る。
    expect(map).toMatch(/class="kizuna-header [^"]*\bpx-3\b/);
    expect(widths("kizuna-header")).toHaveLength(2);
    expect(widths("activity-pane")).toEqual(widths("kizuna-header").map((w) => w + 24));
    expect(pane).toContain('class="activity-pane ');
    expect(pane).toContain('class="activity-names ');
    expect(pane.match(/class="activity-name[ "]/g)).toHaveLength(2);
    // 名前が消えてもホバーで読める。
    expect(pane).toMatch(/:title="\$t\('waves\.agentTitle'[^>]*data-activity-row/s);
  });

  it("辞書は 3 言語で同じ鍵を持ち、差し込みも揃う", () => {
    const dicts = ["ja", "en", "zh-Hans"].map(
      (loc) => (JSON.parse(read(`../locales/${loc}.json`)) as { activity: Record<string, string> }).activity,
    );
    const shape = (d: Record<string, string>) =>
      Object.entries(d).map(([k, v]) => [k, (v.match(/\{\w+\}/g) ?? []).sort()]);
    expect(shape(dicts[1])).toEqual(shape(dicts[0]));
    expect(shape(dicts[2])).toEqual(shape(dicts[0]));
    for (const key of Object.keys(dicts[0])) expect(pane, key).toContain(`activity.${key}`);
  });
});
