/**
 * 左と中央のペインを畳む規則（2026-12-07 利用者要望 —「サーヴァント一覧と、絆と黒板を隠して
 * 2 ペイン・1 ペインにしたい。左は畳んでも稼働中のアイコンだけの縦バーになり、クリックで
 * 選択を切り替えられる」）。
 *
 * - **左**は畳むと縦バー（`AgentRail.vue`）になる。並ぶのは稼働中で、隠したグループに居ない個体
 * - **中央**（絆と黒板・作業状況）は畳むと**列ごと消える**。戻す口は会話ペインの左端に浮かぶ
 *   付箋のタブ（利用者裁定 2026-12-07 — 最初は幅 28px の帯に残したが、実機を見て「非表示にして
 *   インデックス付箋のようなフロートを」へ改めた）。タブは列を取らない（`absolute`）
 * - **右**（会話）は畳まない。中央を畳んでいる間は残りの幅を全部使う
 *
 * 寸法（`usePaneLayout` の `PaneLayout`）とは別に持つ — 畳んでも幅は覚えたままにして、
 * 開いたときに前の幅へ戻すため。
 */
import { visibleAgents, type GroupableAgent } from "./agentGroups";
import type { AgentGroup, AgentStatus, GroupId } from "../types";

/** 畳めるペイン。 */
export type CollapsiblePane = "left" | "center";

/** どのペインを畳んでいるか。 */
export interface PaneCollapse {
  left: boolean;
  center: boolean;
}

/** 左を畳んだときの縦バーの幅。アバター（32px）+ 選択の輪 + 余白。 */
export const RAIL_WIDTH = 48;
/** ペインの間の仕切りの幅（`PaneSplitter` の列）。 */
export const SPLITTER_WIDTH = 2;

/** 端末に保存する鍵。寸法（`fuseforks.layout.v1`）とは別の鍵。 */
export const COLLAPSE_STORAGE_KEY = "fuseforks.paneCollapse.v1";

/** 保存値を読む。無い・壊れている・真偽値でない欄は「畳んでいない」へ落とす。 */
export function parseCollapse(raw: string | null): PaneCollapse {
  if (!raw) return { left: false, center: false };
  try {
    const parsed = JSON.parse(raw) as Partial<Record<CollapsiblePane, unknown>> | null;
    return {
      left: parsed?.left === true,
      center: parsed?.center === true,
    };
  } catch {
    // 壊れた保存値で画面が開けなくなるほうが害が大きい（寸法の読み込みと同じ判断）。
    return { left: false, center: false };
  }
}

/** ペインの間の仕切りを出すか。畳んだペインの隣の仕切りは出さない（動かす幅が無い）。 */
export function visibleSplitters(collapse: PaneCollapse): { left: boolean; right: boolean } {
  return { left: !collapse.left, right: !collapse.center };
}

/**
 * 村の画面のグリッドの列（`grid-template-columns`）。
 *
 * **並びは App.vue の子と 1 対 1** — 左 / 左の仕切り / 中央 / 右の仕切り / 右。畳んだ中央と出さない
 * 仕切りは `v-show` で消える（`display: none` の要素はグリッドの位置を取らない）ので、列もその分だけ
 * 減らす。列の数と出ている子の数がずれると、会話ペインが仕切りの細い列に押し込まれる。
 *
 * 中央を畳んでいる間は会話が残りを全部使い、覚えている会話の幅（`rightWidth`）は使わない。
 * 戻す付箋のタブは `absolute` で列を取らない。
 */
export function paneColumns(
  widths: { leftWidth: number; rightWidth: number },
  collapse: PaneCollapse,
): string {
  const splitters = visibleSplitters(collapse);
  const tracks: string[] = [collapse.left ? `${RAIL_WIDTH}px` : `${widths.leftWidth}px`];
  if (splitters.left) tracks.push(`${SPLITTER_WIDTH}px`);
  if (!collapse.center) tracks.push("minmax(0, 1fr)");
  if (splitters.right) tracks.push(`${SPLITTER_WIDTH}px`);
  tracks.push(collapse.center ? "minmax(0, 1fr)" : `${widths.rightWidth}px`);
  return tracks.join(" ");
}

/**
 * 中央を戻す付箋のタブの左端（村のグリッドの左端からの px）= 会話ペインの左端。左の列（畳んでいれば
 * 縦バー）と、出していれば左の仕切りの幅を足す。`paneColumns` と同じ数から組むので、列とずれない。
 */
export function centerTabLeft(
  widths: { leftWidth: number },
  collapse: PaneCollapse,
): number {
  const left = collapse.left ? RAIL_WIDTH : widths.leftWidth;
  return left + (visibleSplitters(collapse).left ? SPLITTER_WIDTH : 0);
}

/**
 * 縦バーに並べる個体。**稼働中だけ**で、隠したグループの個体は出さない（一覧・地図・Alt+↑↓ と同じ
 * 可視の集合）。並びは一覧と同じ（`visibleAgents` が `inListOrder` を通す）。
 */
export function railAgents<T extends GroupableAgent & { status: AgentStatus }>(
  agents: readonly T[],
  groups: readonly AgentGroup[],
  hidden: readonly GroupId[],
): T[] {
  return visibleAgents(agents, groups, hidden).filter((agent) => agent.status === "running");
}
