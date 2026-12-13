/**
 * 会話ペインの時刻の相対表示（「36 分前」「2 日前」「1 年前」）。
 *
 * # 区分
 *
 * 経過時間で数える（暦の日付ではない）。境界は下の表で、区分の中は切り捨て。
 *
 * | 経過 | 出し方 |
 * |---|---|
 * | 1 分未満（未来を含む） | たった今 |
 * | 1 分〜59 分 | N 分前 |
 * | 1 時間〜23 時間 | N 時間前 |
 * | 1 日〜29 日 | N 日前 |
 * | 30 日〜364 日 | N か月前（30 日を 1 か月とする） |
 * | 365 日以上 | N 年前（365 日を 1 年とする） |
 *
 * **未来の時刻は「たった今」**。発話の時刻はコア、ツール行の時刻は画面が付けるので、
 * わずかなずれで未来になりうる。`Intl` へ渡すと「0 秒後」「3 時間後」が出る。
 *
 * # 文字列は Intl に任せ、`numeric: "always"` に固定する
 *
 * `"auto"` は 1 日前を「昨日」、1 年前を「昨年」へ畳む。区分は経過時間なので、
 * 23:50 の発話を翌 00:10 に見ると「20 分前」なのに、25 時間後には暦では一昨日でも
 * 「昨日」と出る — 暦と食い違う語を出さない。「たった今」だけは `Intl` が
 * 「0 秒後」を出すので、辞書の文言を呼び出し側が渡す。
 *
 * # なぜ現在時刻を引数で受け取るか
 *
 * `clock.ts` と同じ。内部で `Date.now()` を読むとテストが壁時計に依存する。
 * ティッカーは `composables/useNow.ts` が持つ。
 */

export type RelativeUnit = "minute" | "hour" | "day" | "month" | "year";

export type RelativeParts =
  | { kind: "justNow" }
  | { kind: "ago"; value: number; unit: RelativeUnit };

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/** `ms` の時刻を `now` から見た区分にする。どちらかが数でなければ `null`。 */
export function relativeParts(ms: number, now: number): RelativeParts | null {
  if (!Number.isFinite(ms) || !Number.isFinite(now)) return null;
  const elapsed = now - ms;
  if (elapsed < MINUTE) return { kind: "justNow" };
  if (elapsed < HOUR) return { kind: "ago", value: Math.floor(elapsed / MINUTE), unit: "minute" };
  if (elapsed < DAY) return { kind: "ago", value: Math.floor(elapsed / HOUR), unit: "hour" };
  const days = Math.floor(elapsed / DAY);
  if (days < 30) return { kind: "ago", value: days, unit: "day" };
  if (days < 365) return { kind: "ago", value: Math.floor(days / 30), unit: "month" };
  return { kind: "ago", value: Math.floor(days / 365), unit: "year" };
}

/** 言語ごとの整形器。作るのは高くないが、1 分ごとに全行で作り直さないよう覚えておく。 */
const formatters = new Map<string, Intl.RelativeTimeFormat>();

function formatterFor(locale: string): Intl.RelativeTimeFormat {
  let formatter = formatters.get(locale);
  if (!formatter) {
    formatter = new Intl.RelativeTimeFormat(locale, { numeric: "always" });
    formatters.set(locale, formatter);
  }
  return formatter;
}

/**
 * 区分を表示の文字列にする。`justNow` は辞書の「たった今」を呼び出し側が渡す。
 * `null`（数でない時刻）は `—`（`clock.ts` の `formatClock` と同じ扱い）。
 */
export function formatRelative(
  parts: RelativeParts | null,
  locale: string,
  justNow: string,
): string {
  if (!parts) return "—";
  if (parts.kind === "justNow") return justNow;
  return formatterFor(locale).format(-parts.value, parts.unit);
}
