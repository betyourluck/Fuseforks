/**
 * 会話ペインの絞り込みを、送信のあとにどうするか（2026-12-06）。
 *
 * 絞り込みは「その個体が送り手か宛先の発話」と、その個体の入力中バブル・ツール行だけを出す
 * （`ChatPanel.vue` の `visible` / `visibleToolRuns` / `typingAgents`）。宛先は左の一覧の選択で、
 * **絞り込みとは別に決まる**ので、ジェミーで絞ったままルナへ送ると、送った発話もルナの入力中も
 * ルナの答えも画面から外れ、理由はどこにも出ない（2026-12-06 の実機。コアは 4 通とも開いている
 * 会話へ書いていた）。
 *
 * 規則は 1 つ — **絞り込みの外の相手へ送ったら「すべて」（空文字）へ戻す。** 送った相手で
 * 絞っているか、絞っていないなら何も変えない。宛先の個体へ切り替える形は採らない — 切り替えると、
 * その個体が頼んだ先（委譲・判断役の振り分け）の入力中バブルとツール行が今度は隠れる。
 *
 * 戻すのは**送信が通ったときだけ**（呼び出し側の責務）。断られた送信では新しく見る発話が無い。
 */
import type { AgentId } from "../types";

/** 絞り込みの値。空文字は「すべて」。 */
export type ChatFilter = AgentId | "";

/** 送信が通ったあとの絞り込み。`recipient` は送った相手。 */
export function filterAfterSend(current: ChatFilter, recipient: AgentId): ChatFilter {
  if (current === "" || current === recipient) return current;
  return "";
}
