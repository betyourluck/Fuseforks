import { describe, expect, it } from "vitest";

import type { GroundingView } from "./grounding";
import { GROUNDING_FOLD_OVER, foldsGrounding, groundingCounts } from "./groundingFold";

function view(queries: number, sources: number): GroundingView {
  return {
    engine: "perplexity",
    queries: Array.from({ length: queries }, (_, i) => `query ${i}`),
    sources: Array.from({ length: sources }, (_, i) => ({
      uri: `https://example.com/${i}`,
      title: `title ${i}`,
    })),
    sourcesMissing: sources === 0,
  };
}

describe("foldsGrounding", () => {
  it("少ない来歴は畳まない", () => {
    expect(foldsGrounding(view(3, 0))).toBe(false);
    expect(foldsGrounding(view(2, 4))).toBe(false);
  });

  it("境界: 合計がちょうど上限なら畳まず、1 件超えたら畳む", () => {
    expect(foldsGrounding(view(GROUNDING_FOLD_OVER, 0))).toBe(false);
    expect(foldsGrounding(view(GROUNDING_FOLD_OVER + 1, 0))).toBe(true);
  });

  it("検索語と参照元は合計で数える（片方ずつでは上限以下でも畳む）", () => {
    expect(foldsGrounding(view(6, 6))).toBe(true);
  });

  it("参照元だけが多い来歴も畳む（X 検索は検索語 1 件に参照元 45 件を返す）", () => {
    expect(foldsGrounding(view(1, 45))).toBe(true);
  });
});

describe("groundingCounts", () => {
  it("検索語と参照元を別々に数える", () => {
    expect(groundingCounts(view(53, 12))).toEqual({ queries: 53, sources: 12 });
  });
});
