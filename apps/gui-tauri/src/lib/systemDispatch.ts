/**
 * Fuseforks（コア）がサーヴァントへ送った依頼文を、会話ペインで畳む規則（2026-12-31 利用者要望）。
 *
 * 予定の発火・承認の続行・計画の束ね・検収の再依頼は、コアが `System → Agent` の発話として送る。
 * 予定が 1 分ごとに回ると、同じ依頼文の吹き出しが会話を埋める — 利用者の言葉「アイコンは出ていたほうが
 * いいが、発言は畳めて、みたい人だけ見れる形」。**行（アイコンと送り手 → 宛先）は残し、吹き出しだけ畳む。**
 *
 * 畳んだ行には見出し（最初の行 = `【定期実行: 1 分ごと】` のような由来の前置き）と字数を出す。
 * 告知（`System → User`）は元から 1 行の別の描き方なので対象外。**畳むのは見え方だけ**で、
 * コピーは全文を写す。
 */
import type { Endpoint } from "../types";

/** 見出しに出す字数の上限（code point）。 */
export const DISPATCH_HEADLINE_CHARS = 60;

/** コアからサーヴァント宛ての発話か。 */
export function isSystemDispatch(message: { from: Endpoint; to: Endpoint }): boolean {
  return message.from.kind === "system" && message.to.kind === "agent";
}

/** 畳んだ行に出す見出し。最初の空でない行を、長ければ切って「…」を付ける。 */
export function dispatchHeadline(content: string): string {
  const line = content
    .split("\n")
    .map((candidate) => candidate.trim())
    .find((candidate) => candidate !== "");
  if (!line) return "";
  const chars = Array.from(line);
  if (chars.length <= DISPATCH_HEADLINE_CHARS) return line;
  return `${chars.slice(0, DISPATCH_HEADLINE_CHARS).join("")}…`;
}
