import { describe, expect, it } from "vitest";

import { markdownToPlainText, renderMarkdown } from "./markdown";

const strong = (source: string): string[] =>
  [...renderMarkdown(source).matchAll(/<strong>(.*?)<\/strong>/g)].map((m) => m[1]);

describe("日本語・中国語の中の強調", () => {
  it("記号で終わる太字のすぐ後に文字が続いても閉じる", () => {
    expect(strong("現金創出力を持つ**「The Good（優良な事業）」**に分類できます")).toEqual([
      "「The Good（優良な事業）」",
    ]);
    expect(strong("**76点（100点満点）**とします")).toEqual(["76点（100点満点）"]);
    expect(strong("**A (x)**は")).toEqual(["A (x)"]);
    expect(strong("这是**“重点”**的内容")).toEqual(["“重点”"]);
    expect(strong("이것은 **'강조'**입니다")).toEqual(["'강조'"]);
  });

  it("同じ段落の後ろの太字まで範囲がずれない", () => {
    const source =
      "現金創出力を持つ**「優良な事業」**に分類できますが、**終値3,400円には安全域がありません。** 採点では**76点（100点満点）**、投資判断は**見送り**とします。";
    expect(strong(source)).toEqual([
      "「優良な事業」",
      "終値3,400円には安全域がありません。",
      "76点（100点満点）",
      "見送り",
    ]);
    expect(renderMarkdown(source)).not.toContain("**");
  });

  it("開けなかった `**` があっても、句読点の前の `**` は次と組にならない", () => {
    expect(strong("FCF**-678億**、純利益**-151億**でした")).toEqual(["-151億"]);
    expect(strong("売上**+12%**、利益**-3%**。")).toEqual(["+12%", "-3%"]);
    expect(strong("A社**（注）**、B社**（注）**です")).toEqual(["（注）", "（注）"]);
    // 括弧のすぐ内側の `**` は開くだけ
    expect(strong("前**「（**甲**）")).toEqual(["甲"]);
  });

  it("記号に挟まれた `**` も、句読点の前では太字を始めない", () => {
    expect(strong("FCF**-5億（予想）**、純利益**-151億**でした")).toEqual(["-151億"]);
  });

  it("半角の記号で始まる語も太字にできる", () => {
    expect(strong("この**.env**を編集")).toEqual([".env"]);
    expect(strong("CSSの**!important**を使う")).toEqual(["!important"]);
    expect(strong("擬似クラス**:root**に書く")).toEqual([":root"]);
    expect(strong("Rustの**?演算子**を使う")).toEqual(["?演算子"]);
  });

  it("斜体・取り消し線・入れ子にも効き、平文にも記号が残らない", () => {
    expect(renderMarkdown("これは*「斜体」*です")).toContain("<em>「斜体」</em>");
    expect(renderMarkdown("これは~~「旧版」~~です")).toContain("<s>「旧版」</s>");
    expect(renderMarkdown("**全体の*「一部」*です**")).toContain(
      "<strong>全体の<em>「一部」</em>です</strong>",
    );
    expect(markdownToPlainText("持つ**「事業」**に分類")).toBe("持つ「事業」に分類");
  });

  it("サロゲートペアの漢字の隣でも閉じる", () => {
    expect(strong("**「𠮷野」**𠮷")).toEqual(["「𠮷野」"]);
    expect(strong("𠮷**「野」**は")).toEqual(["「野」"]);
    expect(strong("𠮷**(a)**")).toEqual(["(a)"]);
  });

  it("標準の規則を変えない（空白の隣・英文・下線・コードの中・エスケープ）", () => {
    expect(strong("値は ** 空白 ** です")).toEqual([]);
    expect(strong("値は** 空白 **です")).toEqual([]);
    expect(strong("a**(b)**c")).toEqual([]);
    expect(renderMarkdown("変数_「名前」_です")).not.toContain("<em>");
    expect(renderMarkdown("`持つ**「A」**に`")).toContain("**「A」**");
    expect(strong("持つ\\*\\*「A」\\*\\*に")).toEqual([]);
  });
});
