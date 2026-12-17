/**
 * 接地の来歴の畳みの配線を走査で留める。
 *
 * 規則（`groundingFold.ts`）は単体で留めてあるが、部品がそれを読まない・
 * 「参照元は返ってきていません」の文を畳みの中へ入れる・件数の辞書鍵を欠く、の
 * どれも型検査には掛からない。部品をマウントする土台は無いので、ソースの形で見る。
 */
import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";
// @ts-expect-error 同上
import { dirname, resolve } from "node:path";
// @ts-expect-error 同上
import { fileURLToPath } from "node:url";

import ja from "../locales/ja.json";
import en from "../locales/en.json";
import zh from "../locales/zh-Hans.json";

const here = dirname(fileURLToPath(import.meta.url));
const source: string = readFileSync(resolve(here, "../components/GroundingNote.vue"), "utf8");

/** HTML コメントを落としたテンプレート。コメントの中の字面に当たらないようにする。 */
const template = source
  .slice(source.indexOf("<template>"))
  .replace(/<!--[\s\S]*?-->/g, "");

describe("GroundingNote の畳み", () => {
  it("畳むかどうかは lib の規則から引く（部品の中で件数を比べない）", () => {
    expect(source).toMatch(/const folded = computed\(\(\) => foldsGrounding\(props\.view\)\)/);
    expect(source).not.toMatch(/\.length\s*[<>]=?\s*\d/);
  });

  it("畳むときだけ details / summary になる", () => {
    expect(template).toMatch(/<component :is="folded \? 'details' : 'div'"[^>]*data-grounding-list/);
    expect(template).toMatch(/:is="folded \? 'summary' : 'p'"/);
  });

  it("検索語と参照元の一覧は畳みの中にある", () => {
    const list = template.slice(
      template.indexOf("data-grounding-list"),
      template.lastIndexOf("</component>"),
    );
    expect(list).toContain("view.queries");
    expect(list).toContain("view.sources");
  });

  it("「参照元は返ってきていません」は畳みの外にある", () => {
    const afterList = template.slice(template.lastIndexOf("</component>"));
    expect(afterList).toMatch(/v-if="view\.sourcesMissing"[^>]*data-grounding-missing/);
    expect(afterList).toContain('$t("grounding.sourcesMissing")');
    const list = template.slice(0, template.lastIndexOf("</component>"));
    expect(list).not.toContain("grounding.sourcesMissing");
  });

  it("件数は畳んだときだけ見出しに出し、辞書は 3 言語とも 2 つの数を受ける", () => {
    expect(template).toMatch(/v-if="folded"[^>]*data-grounding-counts/);
    expect(template).toContain('$t("grounding.counts", counts)');
    for (const dict of [ja, en, zh]) {
      const text = (dict as { grounding: { counts: string } }).grounding.counts;
      expect(text).toContain("{queries}");
      expect(text).toContain("{sources}");
    }
  });
});
