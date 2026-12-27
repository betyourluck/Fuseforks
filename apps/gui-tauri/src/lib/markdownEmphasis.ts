/**
 * 日本語・中国語・韓国語の中の強調（`**` / `*` / `~~`）の判定（2026-12-26 利用者要望）。
 *
 * CommonMark は記号（`」` や `）`）の隣の `**` を、反対側が空白か記号のときだけ開き・閉じと
 * みなす。空白で語を区切らない文章では `持つ**「事業」**に分類` の `**` がどちらにもならず、
 * 記号がそのまま出て、同じ段落の後ろの太字の範囲までずれる。LLM の答えに多い形。
 *
 * 規則は 1 つ: **両隣が空白でなく、どちらかが CJK の文字か記号なら、開きにも閉じにもなれる。**
 * どちらになるかは対応する相手の有無で決まる（markdown-it の `balance_pairs`）。
 * ただし、直後が閉じる側の記号（`億**、`）なら閉じるだけ、直前が開く側の記号（`（**甲`）なら開くだけ
 * （両方にすると、手前の `**` が開けなかったときに次の `**` と組になり、違う所が太字になる。標準に任せても、
 * `）**、` のように記号に挟まれた `**` は両方になる）。
 * 空白の隣・CJK を含まない文・`_`（`snake_case` を壊さない）は標準の規則のまま。
 */
import type MarkdownIt from "markdown-it";

/** CJK の文字（`ー` `「` `。` など複数の文字体系で共有するものを含む）と、全角の記号・英数字。 */
const CJK = /[\p{scx=Han}\p{scx=Hiragana}\p{scx=Katakana}\p{scx=Hangul}\p{scx=Bopomofo}\u3000-\u303f\uff00-\uffef]/u;

/** この字の前の `**` は閉じるだけ。半角の `.` `!` `?` `:` は語の先頭にも来る（`.env` `:root`）ので入れない。 */
const CLOSING = /[、。，．！？：；）］｝」』】〉》〕”’,;)\]}]/;
/** この字の後の `**` は開くだけ。 */
const OPENING = /[（［｛「『【〈《〔“‘([{]/;

export function markdownEmphasis(md: MarkdownIt): void {
  const { isWhiteSpace } = md.utils;

  // `State` はこの md だけのものへ差し替える（prototype を書き換えると他の markdown-it にも効く）。
  md.inline.State = class extends md.inline.State {
    override scanDelims(start: number, canSplitWord: boolean) {
      const scanned = super.scanDelims(start, canSplitWord);
      const end = start + scanned.length;
      // 行頭・行末は空白と同じ扱い（標準の規則のまま）。
      if (!canSplitWord || start === 0 || end >= this.posMax) return scanned;

      const before = this.src.slice(Math.max(0, start - 2), start);
      const last = [...before].pop() ?? "";
      const next = String.fromCodePoint(this.src.codePointAt(end) ?? 0x20);
      if (isWhiteSpace(last.charCodeAt(0)) || isWhiteSpace(next.charCodeAt(0))) return scanned;
      if (!CJK.test(last) && !CJK.test(next)) return scanned;
      const closes = CLOSING.test(next);
      const opens = OPENING.test(last);
      return { ...scanned, can_open: opens || !closes, can_close: closes || !opens };
    }
  };
}
