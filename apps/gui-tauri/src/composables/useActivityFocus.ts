import { shallowRef } from "vue";

import type { ActivityFocus } from "../lib/activityBoard";

/**
 * 作業状況の盤が「いま触れている所」を、絆の地図へ渡す窓（Spec 88 D7）。
 *
 * 渡すのは個体の集合と、頼んだ側 → 頼まれた側の組だけ。**盤は地図の作りを知らず、地図は依頼を
 * 知らない。** 保存しない — 触れている間だけの状態。
 */
const focus = shallowRef<ActivityFocus | null>(null);

export function useActivityFocus() {
  return { focus };
}
