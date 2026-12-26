/**
 * サーヴァントのトークンの読み方（カードと、会話ペインのアイコンのホバーが共有する）。
 *
 * 数字は**いまの稼働のぶん**で、停止すると 0 に戻る。
 * 発言 1 つの消費ではないので、ホバーの文には「起動してから」と書く。
 */
import type { AgentSnapshot } from "../types";
import { compactNumber, exactNumber } from "./format";

type Usage = Pick<AgentSnapshot, "totalTokens" | "promptTokens" | "cachedTokens">;

/**
 * 入力のうちプロンプトキャッシュから読まれた割合（%）。まだ喋っていなければ `null`。
 *
 * **分母は入力だけ。** 出力はキャッシュできないので、合計を分母にすると
 * 天井が 100% にならず「あと何が取り残されているか」が読めない。
 */
export function cacheRate(usage: Usage): number | null {
  if (usage.promptTokens <= 0) return null;
  return Math.round((usage.cachedTokens / usage.promptTokens) * 100);
}

/** ホバーの 1 行分。辞書の鍵と差し込みを返す（この層は i18n を知らない）。 */
export type UsageLine = { key: string; params: Record<string, string | number> };

/** 会話ペインのアイコンのホバーに、名前の下へ並べる行。0 のときは空（名前だけになる）。 */
export function usageLines(usage: Usage): UsageLine[] {
  if (usage.totalTokens <= 0) return [];
  const rate = cacheRate(usage);
  const lines: UsageLine[] = [
    { key: "chat.avatarTokens", params: { total: compactNumber(usage.totalTokens) } },
  ];
  // 喋っていない間の「入力 0 / 出力 0 / キャッシュ 0%」は、0% が警告に読める。
  if (rate !== null) {
    lines.push({
      key: "chat.avatarTokensDetail",
      params: {
        input: exactNumber(usage.promptTokens),
        output: exactNumber(usage.totalTokens - usage.promptTokens),
        rate,
      },
    });
  }
  return lines;
}
