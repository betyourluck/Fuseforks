/**
 * 予定と目標の一覧を、サーヴァントで絞る規則（2026-12-31 利用者要望）。**純関数だけ。**
 *
 * 入口は `AgentFilter.vue`（スケジュールのダイアログの左ペイン）。選ぶのは 1 体で、
 * **候補は入力した文字の前方一致で減らす**（利用者 —「エージェントの数が多いと探すのが大変なので、
 * 入力した文字の前半でさらに選択する形」）。左ペインの一覧の絞り込み（`agentSearch.ts`）は部分一致で
 * 役職とモデルも見るが、こちらは「誰の分か」を 1 体選ぶ欄なので、名前と id の先頭だけを見る。
 */
import { inListOrder } from "./agentNav";
import { fold } from "./agentSearch";
import type { AgentId } from "../types";

/** 候補に要る欄だけ。`AgentSnapshot` をそのまま渡せる。 */
export interface FilterableAgent {
  id: AgentId;
  name: string;
  order: number;
}

/**
 * 選択欄に出す候補。問いが空なら全員、あれば**名前か id がその文字で始まる**個体だけ。
 * 並びは左の一覧と同じ（`inListOrder`）。比べるときは NFKC + 小文字に畳む。
 */
export function agentCandidates<T extends FilterableAgent>(agents: readonly T[], query: string): T[] {
  const head = fold(query.trim());
  const ordered = inListOrder([...agents]);
  if (head === "") return ordered;
  return ordered.filter((agent) => fold(agent.name).startsWith(head) || fold(agent.id).startsWith(head));
}

/** 一覧を選んだ 1 体の分だけにする。選んでいなければ（空文字）そのまま返す。 */
export function onlyFor<T>(items: readonly T[], agentId: string, agentOf: (item: T) => string): T[] {
  if (agentId === "") return [...items];
  return items.filter((item) => agentOf(item) === agentId);
}

/** 個体ごとの件数（候補の行に添える）。 */
export function countBy<T>(items: readonly T[], agentOf: (item: T) => string): Record<string, number> {
  const counts: Record<string, number> = {};
  for (const item of items) {
    const id = agentOf(item);
    counts[id] = (counts[id] ?? 0) + 1;
  }
  return counts;
}

/** 選んでいた個体が村から消えたら、絞り込みを外す（消えた個体で絞ったまま、一覧が空に見える形を作らない）。 */
export function keepSelection(agents: readonly FilterableAgent[], agentId: string): string {
  return agents.some((agent) => agent.id === agentId) ? agentId : "";
}
