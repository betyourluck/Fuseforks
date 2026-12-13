import { describe, expect, it } from "vitest";

import { DIALOG_FIT, DIALOG_MAXIMIZED, dialogSizeClass } from "./dialogSize";

describe("dialogSizeClass", () => {
  it("通常は渡した寸法に、窓に収める上限を足す", () => {
    const cls = dialogSizeClass("h-[560px] w-[680px]", false);
    expect(cls).toContain("h-[560px] w-[680px]");
    expect(cls).toContain(DIALOG_FIT);
    expect(cls).not.toContain("fixed");
  });

  it("最大化すると通常の寸法を使わず、タイトルバーの下から下端までに広げる", () => {
    const cls = dialogSizeClass("h-[560px] w-[680px]", true);
    expect(cls).toBe(DIALOG_MAXIMIZED);
    expect(cls).not.toContain("h-[560px]");
    expect(cls).not.toContain("max-h-");
  });

  it("通常の上限は高さと幅の両方（最小の窓 880×640 で収まる）", () => {
    expect(DIALOG_FIT).toMatch(/max-h-\[calc\(100vh-\d+px\)\]/);
    expect(DIALOG_FIT).toMatch(/max-w-\[calc\(100vw-\d+px\)\]/);
  });

  it("高さの上限は、中央に置いたとき上の余白がタイトルバーより広い", () => {
    const margin = Number(DIALOG_FIT.match(/100vh-(\d+)px/)![1]);
    // 中央に置くので上の余白は差の半分。タイトルバー 38px に重ならない。
    expect(margin / 2).toBeGreaterThanOrEqual(38);
  });
});
