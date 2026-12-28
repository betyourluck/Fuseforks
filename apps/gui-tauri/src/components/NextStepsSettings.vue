<script setup lang="ts">
/**
 * システム設定 ＞ ユーザーインターフェース ＞ 次の候補（Spec 90 D6）。
 *
 * 選んだ瞬間に保存する（選ぶものが 1 つだけなので、保存ボタンを持たない）。断られたら元の選択へ戻す。
 * 「出ない」の理由を言えるように、直近の 1 回の結末を 1 行出す（D8 — 会話の画面には失敗を出さない）。
 */
import { onMounted, ref } from "vue";

import RelativeTime from "./RelativeTime.vue";
import { useOrchestrator } from "../composables/useOrchestrator";
import { formatError } from "../lib/errorText";
import * as ipc from "../lib/ipc";
import type { NextStepsStatus } from "../types";

const { state } = useOrchestrator();

/** 空文字 = 使わない。 */
const selected = ref("");
const status = ref<NextStepsStatus | null>(null);
const busy = ref(true);
const saved = ref(false);
const error = ref("");

/** コアから読み直す。画面の選択は、いつもコアの値に合わせる。 */
async function load(): Promise<void> {
  selected.value = (await ipc.getNextStepsTemplate()) ?? "";
  status.value = await ipc.getNextStepsStatus();
}

/** 1 つの操作。失敗したら理由を出し、選択をコアの値へ戻す。 */
async function run(action: () => Promise<void>): Promise<void> {
  busy.value = true;
  error.value = "";
  try {
    await action();
  } catch (e) {
    error.value = formatError(ipc.toErrorPayload(e));
    await load().catch(() => undefined);
  } finally {
    busy.value = false;
  }
}

onMounted(() => run(load));

async function choose(event: Event): Promise<void> {
  const next = (event.target as HTMLSelectElement).value;
  saved.value = false;
  selected.value = next;
  await run(async () => {
    await ipc.setNextStepsTemplate(next || null);
    saved.value = true;
  });
}
</script>

<template>
  <section data-next-steps-settings>
    <h3 class="mb-1 text-xs font-semibold text-ink">{{ $t("settings.nextSteps.heading") }}</h3>
    <p class="mb-3 text-ink-dim">{{ $t("settings.nextSteps.help") }}</p>
    <p v-if="error" class="selectable mb-2 rounded border border-fail/50 bg-surface-0 p-2 text-fail">{{ error }}</p>
    <div class="space-y-2 rounded border border-line bg-surface-0 p-3">
      <label class="flex items-center gap-2">
        <span class="shrink-0">{{ $t("settings.nextSteps.label") }}</span>
        <select
          :value="selected"
          :disabled="busy"
          class="min-w-0 rounded border border-line bg-surface-1 px-2 py-1 outline-none focus:border-accent disabled:opacity-40"
          @change="choose"
        >
          <option value="">{{ $t("settings.nextSteps.off") }}</option>
          <!-- 候補は道具で受け取るので、ツールを使わないテンプレートは選べない。 -->
          <option v-for="tpl in state.templates" :key="tpl.id" :value="tpl.id" :disabled="!tpl.useTools">
            {{ tpl.useTools ? tpl.name : $t("settings.nextSteps.noTools", { name: tpl.name }) }}
          </option>
        </select>
        <span v-if="saved" class="shrink-0 text-run">{{ $t("settings.nextSteps.saved") }}</span>
      </label>
      <p class="text-ink-dim">{{ $t("settings.nextSteps.costNote") }}</p>
      <p v-if="status" class="text-ink-dim" data-next-steps-status>
        {{ $t("settings.nextSteps.last") }}
        <span :class="status.outcome === 'failed' ? 'text-fail' : 'text-ink'">{{
          $t(`settings.nextSteps.outcome.${status.outcome}`)
        }}</span>
        <RelativeTime class="ml-1" :ms="status.tsMs" />
        <span v-if="status.error" class="selectable block text-fail">{{ formatError(status.error) }}</span>
      </p>
    </div>
    <p class="mt-2 text-ink-dim">{{ $t("settings.villageScope") }}</p>
  </section>
</template>
