/**
 * カードから絆を引く（Spec 21）— 絆の追加規則と drop 座標の取り出し。
 *
 * 追加の規則は 2 経路が共有する: サーヴァントを地図のノードへ落とす drop と、
 * 地図の接続モード（ノードの右クリック →「ここから絆を伸ばす」→ 行き先をクリック。
 * 2026-10-24）。規則を 2 箇所に書かないための置き場がこのファイル。
 * drop の入口は一覧のカードと、一覧を畳んだ縦バーのアイコン（2026-12-07）の 2 つで、
 * どちらも `composables/useKizunaDrop.ts` の `tie` を通ってここへ来る。
 * （起票時は「地図のハンドルドラッグ」を 2 経路目に数えていたが、その経路は存在しなかった。下の doc）
 */
import type { AgentId } from "../types";

export interface TieHolder {
  id: AgentId;
  connectedAgents: AgentId[];
}

/**
 * source → target の絆を足したあとの接続先一覧。張れないときは `null`。
 *
 * 「接続済み」は**方向付き**で判定する — `A→B` があっても `B→A` は張れる
 * （既存の「逆も引く」と同じ規則。地図では両端矢の 1 本になる）。
 *
 * 自己接続は張らない。**効くのは drop 経路だけ** — 地図の中でドラッグして
 * 繋ぐ経路は存在しない（2026-08-13 に確定。`failures.md` #102 の一般化 3）。
 * 起票時の doc は「ハンドル経路は自己接続を発火させない」と書いていたが、
 * **その経路自体が無かった**（観察は playground の既定ノードでのもの）。
 * それでも規則側に置くのは、入口が増えたときに検査が付いて回るため。
 * **2026-10-24 に入口が実際に増えた**（地図の接続モード）。ただし地図側は、起点をもう一度
 * 押したらここを呼ぶ前に取り消す（自分自身への `null` を「張れなかった」と光らせないため）。
 */
export function tieAddition(
  agents: readonly TieHolder[],
  sourceId: AgentId,
  targetId: AgentId,
  /**
   * サーヴァント以外に**受け側にだけ**なれる id（Spec 62 の判断役）。判断役は線を持たない
   * （判断役 → サーヴァントの正本は `judge.toml` の `to`）ので、`source` には来ない。
   */
  receivers: readonly AgentId[] = [],
): AgentId[] | null {
  if (sourceId === targetId) return null;

  const source = agents.find((a) => a.id === sourceId);
  if (!source) return null;
  if (!agents.some((a) => a.id === targetId) && !receivers.includes(targetId)) return null;
  if (source.connectedAgents.includes(targetId)) return null;

  return [...source.connectedAgents, targetId];
}

export interface DropPoint {
  x: number;
  y: number;
}

/**
 * ドラッグ終端イベントから座標を取り出す。取れなければ `null`。
 *
 * Sortable の `originalEvent` は TouchEvent のことがある（Spec 21 rev2）。
 * TouchEvent に clientX は無いので、構造で見分ける — instanceof にしないのは
 * テストが node 環境（DOM 無し）で走るため。
 */
export function dropPoint(
  event: { clientX?: number; clientY?: number } | { changedTouches?: ArrayLike<{ clientX: number; clientY: number }> } | undefined,
): DropPoint | null {
  if (!event) return null;

  const mouse = event as { clientX?: number; clientY?: number };
  if (typeof mouse.clientX === "number" && typeof mouse.clientY === "number") {
    return { x: mouse.clientX, y: mouse.clientY };
  }

  const touches = (event as { changedTouches?: ArrayLike<{ clientX: number; clientY: number }> }).changedTouches;
  if (touches && touches.length > 0) {
    return { x: touches[0].clientX, y: touches[0].clientY };
  }

  return null;
}

/**
 * 縦バーのアイコンを押してから、ドラッグとみなすまでの移動量（px。2026-12-07）。
 * これ未満で離せばクリック（選択）。押した手が少し揺れただけで選択が絆の drop に化けないための遊び。
 */
export const RAIL_DRAG_THRESHOLD = 4;

/** 押した点から今の点までが閾値に届いたか（クリックとドラッグの分かれ目）。 */
export function passedDragThreshold(
  from: DropPoint,
  to: DropPoint,
  threshold: number = RAIL_DRAG_THRESHOLD,
): boolean {
  return Math.hypot(to.x - from.x, to.y - from.y) >= threshold;
}
