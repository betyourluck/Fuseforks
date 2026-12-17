/**
 * 接地の来歴を畳むかどうかの規則（2026-12-17 利用者要望）。
 *
 * 検索語と参照元は件数を減らさずに全部出す（`GroundingNote.vue` —
 * 黙って減らすと「これで全部」と読まれる）。そのため件数が多いターンでは
 * 来歴だけで会話ペインを埋める。実機で Perplexity の検索語が 1 発話に
 * 50 件を超え、答えの本文が画面の外へ押し出された。
 *
 * # 多いときだけ畳む
 *
 * 検索語 2〜3 件の来歴まで畳むと、短い注記が毎回クリックの向こうに隠れる
 * （利用者裁定「多いときだけ畳む」）。思考の要約（`ThinkingNote.vue`）が
 * 常に畳むのは、あちらが最大 3,475 字の英文だから。
 *
 * # 畳むのは一覧だけ
 *
 * 「参照元は返ってきていません」の文は畳まない。出典が無いことを
 * 黙って隠さない、という `lib/grounding.ts` の約束は件数と無関係に成り立つ。
 * 見出し・エンジン名・件数も畳まない（開かなくても規模が分かる）。
 */

import type { GroundingView } from "./grounding";

/**
 * 検索語と参照元の合計がこの数を**超えたら**畳む。
 *
 * 10 件までは今までどおり開いて出す。会話ペインの既定の幅で、検索語 10 件は
 * おおよそ 4〜5 行に収まる。
 */
export const GROUNDING_FOLD_OVER = 10;

/**
 * 来歴の件数。見出しに出す数と、畳む判定の両方がここから引く。
 *
 * `interface` ではなく型の別名にしてある。vue-i18n の `$t` の引数は
 * `Record<string, unknown>` で、`interface` は添字の型を持たないので渡せない。
 */
export type GroundingCounts = {
  queries: number;
  sources: number;
};

/** 検索語と参照元の件数を数える。 */
export function groundingCounts(view: GroundingView): GroundingCounts {
  return { queries: view.queries.length, sources: view.sources.length };
}

/** 一覧を畳んで出すか。合計が `GROUNDING_FOLD_OVER` を超えたときだけ真。 */
export function foldsGrounding(view: GroundingView): boolean {
  const { queries, sources } = groundingCounts(view);
  return queries + sources > GROUNDING_FOLD_OVER;
}
