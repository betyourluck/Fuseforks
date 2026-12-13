/**
 * ダイアログの大きさ — 通常の寸法と、最大化（2026-12-14 利用者要望）。
 *
 * # 通常の寸法
 *
 * 寸法はダイアログごとに違い、呼び出し側が `h-[560px] w-[680px]` のように渡す
 * （中身の量で決まるべきもの — `dialogShell.test.ts` の「留めないこと」）。
 * ここで足すのは**窓に収める上限** {@link DIALOG_FIT} だけ。窓の最小は 880×640 で、
 * スケジュール（1000×680）・サーヴァント編集（880×640）・会話一覧（880×600）は
 * 上限が無いと最小の窓で画面からはみ出していた。
 *
 * - 高さの上限は `100vh − 96px`。ダイアログは窓の中央に置かれるので、上の余白は
 *   その半分の 48px になり、タイトルバー（{@link TITLE_BAR_HEIGHT_PX}）に重ならない
 * - 幅の上限は `100vw − 32px`（左右に 16px）
 * - 上限で縮むときは中身が内側でスクロールする（本文は `min-h-0 flex-1`）
 *
 * # 最大化
 *
 * タイトルバーの下から窓の下端まで、左右いっぱいに広げる。**タイトルバーは隠さない**
 * （利用者の指定）— 覆い（`bg-scrim`）の下で見えたまま。角の丸みは外す（窓の縁に接するため）。
 * 開くたびに通常の大きさから始める（保存しない）— 普段は通常の大きさで足りるので、
 * 最大化はそのときだけの操作にする。
 *
 * **クラスの字面はここに書く**。Tailwind はソースの字面からクラスを生成するので、
 * 実行時に組み立てた文字列にすると CSS が生まれない（`failures.md` #54）。
 */

/** タイトルバーの高さ（`TitleBar.vue` の `h-[38px]`）。最大化したダイアログの上端。 */
export const TITLE_BAR_HEIGHT_PX = 38;

/** 通常の寸法に足す、窓に収める上限。 */
export const DIALOG_FIT = "max-h-[calc(100vh-96px)] max-w-[calc(100vw-32px)] rounded-lg";

/** 最大化したときの位置と大きさ。上端はタイトルバーの下端（38px）。 */
export const DIALOG_MAXIMIZED = "fixed inset-x-0 bottom-0 top-[38px] rounded-none";

/**
 * ダイアログ本体の大きさのクラス。`normal` はそのダイアログの通常の寸法
 * （`h-[560px] w-[680px]` など。字面は呼び出し側のソースに書く）。
 */
export function dialogSizeClass(normal: string, maximized: boolean): string {
  return maximized ? DIALOG_MAXIMIZED : `${normal} ${DIALOG_FIT}`;
}
