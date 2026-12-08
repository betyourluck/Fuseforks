/**
 * 一括起動 / 一括停止のボタンが読むもの。入口は 2 つ — サーヴァント一覧の見出し（`AgentList.vue`）と、
 * 一覧を畳んだときの縦バー（`AgentRail.vue`。2026-12-09 利用者要望 —「縮小したアイコンパネルに
 * 一括起動ボタンが欲しい」）。
 *
 * **対象と役の規則を 2 箇所に書かない。** 対象は個体のトグルとグループのスイッチの 2 段
 * （`batchEligible`。Spec 51 凍結 7 — 非表示は見ない）、役（起動 / 停止 / 押せない）は
 * `lib/batchStart.ts`。入口ごとに組むと、片方だけ隠したグループを外す・片方だけ遷移中に
 * 停止へ変わる、という食い違いが型検査に掛からずに入る。
 *
 * **一括の操作が走っている間は、どの入口のボタンも押せない**（同日の利用者要望 — 二度押しの防止）。
 * 走っている印は部品の外に 1 つだけ持ち、一覧の見出し・グループの見出し・縦バーが同じ印を読む。
 * コアを叩く口も `runTargets` の 1 つ（印を立てずに叩く経路を作らない）。
 */
import { computed, ref } from "vue";

import { batchEligible } from "../lib/agentGroups";
import { batchAction, batchLabel, gateBatch, type BatchAction } from "../lib/batchStart";
import type { AgentId } from "../types";
import { useOrchestrator } from "./useOrchestrator";

/** 一括の操作が走っているか。保存しない（画面を作り直せば偽から始まる）。 */
const busy = ref(false);

export function useBatchRun() {
  const orchestrator = useOrchestrator();
  const { state } = orchestrator;

  const eligible = computed(() => batchEligible(state.agents, state.groups));

  /** 走っている間は「押せない」へ倒す。グループの見出しも自分の役をこれに通す。 */
  function gate(action: BatchAction): BatchAction {
    return gateBatch(action, busy.value);
  }

  /** ボタンが次に行う操作。 */
  const batch = computed(() => gateBatch(batchAction(eligible.value), busy.value));

  /** ボタンの記号と説明（押せないときは理由）。 */
  const batchView = computed(() => batchLabel(batch.value, eligible.value.length));

  /** 対象を順に起動 / 停止する。走っている間の 2 回目は何もしない。 */
  async function runTargets(targets: readonly AgentId[], start: boolean): Promise<void> {
    if (busy.value) return;
    busy.value = true;
    try {
      await orchestrator.runBatch(targets, start);
    } finally {
      busy.value = false;
    }
  }

  /** 一括起動 / 一括停止を実行する。 */
  async function runBatch(): Promise<void> {
    if (batch.value.mode === "none") return;
    await runTargets(batch.value.targets, batch.value.mode === "start");
  }

  return { batch, batchView, runBatch, gate, runTargets };
}
