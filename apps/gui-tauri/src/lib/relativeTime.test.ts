import { describe, expect, it } from "vitest";

import { formatRelative, relativeParts } from "./relativeTime";

const SEC = 1_000;
const MIN = 60 * SEC;
const HOUR = 60 * MIN;
const DAY = 24 * HOUR;
const NOW = new Date(2026, 11, 14, 10, 0, 0).getTime();

/** `NOW` から `elapsed` だけ前の時刻の区分。 */
function ago(elapsed: number) {
  return relativeParts(NOW - elapsed, NOW);
}

describe("relativeParts", () => {
  it("1 分未満は「たった今」", () => {
    expect(ago(0)).toEqual({ kind: "justNow" });
    expect(ago(59 * SEC)).toEqual({ kind: "justNow" });
  });

  it("未来の時刻も「たった今」（時計のずれで「0 秒後」を出さない）", () => {
    expect(ago(-5 * SEC)).toEqual({ kind: "justNow" });
    expect(ago(-3 * HOUR)).toEqual({ kind: "justNow" });
  });

  it("1 分から 59 分は分", () => {
    expect(ago(MIN)).toEqual({ kind: "ago", value: 1, unit: "minute" });
    expect(ago(36 * MIN + 59 * SEC)).toEqual({ kind: "ago", value: 36, unit: "minute" });
    expect(ago(HOUR - 1)).toEqual({ kind: "ago", value: 59, unit: "minute" });
  });

  it("1 時間から 23 時間は時間", () => {
    expect(ago(HOUR)).toEqual({ kind: "ago", value: 1, unit: "hour" });
    expect(ago(DAY - 1)).toEqual({ kind: "ago", value: 23, unit: "hour" });
  });

  it("1 日から 29 日は日（経過時間で数え、暦の「昨日」にしない）", () => {
    expect(ago(DAY)).toEqual({ kind: "ago", value: 1, unit: "day" });
    expect(ago(30 * DAY - 1)).toEqual({ kind: "ago", value: 29, unit: "day" });
  });

  it("30 日から 364 日は月（30 日を 1 か月とする）", () => {
    expect(ago(30 * DAY)).toEqual({ kind: "ago", value: 1, unit: "month" });
    expect(ago(125 * DAY)).toEqual({ kind: "ago", value: 4, unit: "month" });
    expect(ago(365 * DAY - 1)).toEqual({ kind: "ago", value: 12, unit: "month" });
  });

  it("365 日以上は年", () => {
    expect(ago(365 * DAY)).toEqual({ kind: "ago", value: 1, unit: "year" });
    expect(ago(800 * DAY)).toEqual({ kind: "ago", value: 2, unit: "year" });
  });

  it("数でない時刻は null（NaN を画面に出さない）", () => {
    expect(relativeParts(Number.NaN, NOW)).toBeNull();
    expect(relativeParts(NOW, Number.NaN)).toBeNull();
  });
});

describe("formatRelative", () => {
  // 文字列そのものは ICU が決める（WebView と Node で空白の入り方が違いうる）ので、
  // 同じ Intl へ同じ引数を渡した結果と突き合わせる。ここで見るのは「どの単位と数を渡すか」と
  // 「numeric: always（昨日・昨年へ畳まない）」と「たった今の扱い」だけ。
  it("過去の時刻は Intl の always 書式で出す（3 言語）", () => {
    for (const locale of ["ja", "en", "zh-Hans"] as const) {
      const rtf = new Intl.RelativeTimeFormat(locale, { numeric: "always" });
      expect(formatRelative({ kind: "ago", value: 2, unit: "day" }, locale, "x")).toBe(
        rtf.format(-2, "day"),
      );
      expect(formatRelative({ kind: "ago", value: 1, unit: "day" }, locale, "x")).toBe(
        rtf.format(-1, "day"),
      );
    }
  });

  it("1 日前を「昨日」、1 年前を「昨年」へ畳まない", () => {
    const auto = new Intl.RelativeTimeFormat("ja", { numeric: "auto" });
    expect(formatRelative({ kind: "ago", value: 1, unit: "day" }, "ja", "x")).not.toBe(
      auto.format(-1, "day"),
    );
    expect(formatRelative({ kind: "ago", value: 1, unit: "year" }, "ja", "x")).not.toBe(
      auto.format(-1, "year"),
    );
  });

  it("「たった今」は渡した文言をそのまま出す", () => {
    expect(formatRelative({ kind: "justNow" }, "en", "just now")).toBe("just now");
  });

  it("null は —", () => {
    expect(formatRelative(null, "ja", "x")).toBe("—");
  });
});
