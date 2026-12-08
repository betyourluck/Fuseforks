/**
 * 一括起動 / 一括停止のボタンが読むもの。入口は 2 つ — サーヴァント一覧の見出し（`AgentList.vue`）と、
 * 一覧を畳んだときの縦バー（`AgentRail.vue`。2026-12-09 利用者要望 —「縮小したアイコンパネルに
 * 一括起動ボタンが欲しい」）。
 *
 * **対象と役の規則を 2 箇所に書かない。** 対象は個体のトグルとグループのスイッチの 2 段
 * （`batchEligible`。Spec 51 凍結 7 — 非表示は見ない）、役（起動 / 停止 / 押せない）は
 * `lib/batchStart.ts`。入口ごとに組むと、片方だけ隠したグループを外す・片方だけ遷移中に
 * 停止へ変わる、という食い違いが型検査に掛からずに入る。
 */
import { computed } from "vue";

import { batchEligible } from "../lib/agentGroups";
import { batchAction, batchLabel } from "../lib/batchStart";
import { useOrchestrator } from "./useOrchestrator";

export function useBatchRun() {
  const orchestrator = useOrchestrator();
  const { state } = orchestrator;

  const eligible = computed(() => batchEligible(state.agents, state.groups));

  /** ボタンが次に行う操作。 */
  const batch = computed(() => batchAction(eligible.value));

  /** ボタンの記号と説明（押せないときは理由）。 */
  const batchView = computed(() => batchLabel(batch.value, eligible.value.length));

  /** 一括起動 / 一括停止を実行する。 */
  async function runBatch(): Promise<void> {
    if (batch.value.mode === "none") return;
    await orchestrator.runBatch(batch.value.targets, batch.value.mode === "start");
  }

  return { batch, batchView, runBatch };
}
