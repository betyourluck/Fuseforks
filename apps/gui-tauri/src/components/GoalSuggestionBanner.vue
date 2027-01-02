<script setup lang="ts">
/**
 * 目標の案（Spec 93）の帯。会話ペインの入力欄の上に 1 件だけ出す（次の回の提案の帯と同じ場所）。
 *
 * ボタンは 全文 / 却下 / 直す / 承認。**全文を開かなくても承認できる**（利用者裁定）— 承認しても目標ができる
 * だけで、何も発火しない（最初の 1 回は、次の回の提案の帯でもう一度承認する）。
 * 置き換わった案には、承認か却下まで知らせを出す（帯の中身が黙って入れ替わると気づけない）。
 * 「直す」は作成欄が要るので、スケジュールのダイアログの「目標」のタブで開く。
 */
import { computed, ref } from "vue";

import { useI18n } from "vue-i18n";

import { useOrchestrator } from "../composables/useOrchestrator";
import { formatClock } from "../lib/clock";
import { afterApproval, SUGGESTED_CEILING, type SuggestionBanner } from "../lib/goalSuggestions";
import GoalSuggestionDetail from "./GoalSuggestionDetail.vue";
import RelativeTime from "./RelativeTime.vue";

const props = defineProps<{ banner: SuggestionBanner }>();
const emit = defineEmits<{
  (e: "edit", id: string): void;
  (e: "more"): void;
}>();

const orchestrator = useOrchestrator();
const { state } = orchestrator;
const { t } = useI18n();
const one = computed(() => props.banner.suggestion);
/** 前の案から変わった所。前の案を見ていなければ（再起動の後）空。 */
const changed = computed(() =>
  (state.replacedSuggestions[one.value.id] ?? [])
    .map((field) => t(`goals.suggestion.field.${field}`))
    .join(t("goals.suggestion.fieldJoin")),
);
const firstRun = computed(() => (one.value.firstRun ? afterApproval(one.value.firstRun.afterMinutes) : null));

/** 全文を開いている案の id。案が置き換わると閉じる（読んでいない中身を開いたまま差し替えない）。 */
const opened = ref<string | null>(null);
/** IPC が走っている間（二度押しを止める）。 */
const busy = ref(false);

async function decide(op: (id: string) => Promise<boolean>): Promise<void> {
  if (busy.value) return;
  busy.value = true;
  try {
    await op(one.value.id);
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <div
    class="shrink-0 space-y-1 border-t border-accent/40 bg-accent/10 px-3 py-1.5 text-[11px] text-ink"
    role="status"
    data-goal-suggestion-banner
  >
    <p v-if="one.replaced > 0" class="font-medium text-warn" data-goal-suggestion-replaced>
      {{ changed ? $t("chat.suggestionReplacedFields", { fields: changed }) : $t("chat.suggestionReplaced") }}
    </p>
    <div class="flex flex-wrap items-center gap-x-2 gap-y-1">
      <span class="min-w-0 flex-1 basis-48 truncate">
        {{ $t("chat.suggestionBanner", { name: banner.owner, title: one.title }) }}
        <span class="text-ink-dim">{{ banner.objective }}</span>
      </span>
      <button
        v-if="banner.others > 0"
        class="shrink-0 text-[10px] text-ink-dim underline hover:text-ink"
        @click="emit('more')"
      >
        {{ $t("chat.proposalMore", { count: banner.others }) }}
      </button>
      <button
        class="shrink-0 rounded border border-line px-1.5 py-0.5 text-[10px] transition hover:border-accent hover:text-accent"
        :aria-expanded="opened === one.id"
        @click="opened = opened === one.id ? null : one.id"
      >
        {{ $t("chat.proposalFull") }}
      </button>
      <button
        class="shrink-0 rounded border border-line px-1.5 py-0.5 text-[10px] transition hover:border-fail hover:text-fail disabled:opacity-40"
        :disabled="busy"
        @click="decide(orchestrator.dismissGoalSuggestion)"
      >
        {{ $t("goals.proposalReject") }}
      </button>
      <button
        class="shrink-0 rounded border border-line px-1.5 py-0.5 text-[10px] transition hover:border-accent hover:text-accent disabled:opacity-40"
        :disabled="busy"
        @click="emit('edit', one.id)"
      >
        {{ $t("goals.suggestion.edit") }}
      </button>
      <button
        class="shrink-0 rounded bg-accent px-1.5 py-0.5 text-[10px] font-medium text-surface-0 disabled:opacity-40"
        :disabled="busy"
        @click="decide(orchestrator.acceptGoalSuggestion)"
      >
        {{ $t("chat.proposalApprove") }}
      </button>
    </div>

    <GoalSuggestionDetail
      v-if="opened === one.id"
      class="max-h-64 overflow-y-auto rounded border border-line bg-surface-0 p-2"
      :suggestion="one"
    />
    <div v-else class="flex flex-wrap gap-x-3 gap-y-0.5 text-[10px] text-ink-dim">
      <span class="min-w-0 truncate">{{ $t("goals.suggestion.doneWhen", { text: banner.doneWhen }) }}</span>
      <span>
        {{
          one.deadlineMs == null
            ? $t("goals.suggestion.noDeadline")
            : $t("goals.deadlineAt", { time: formatClock(new Date(one.deadlineMs)) })
        }}
      </span>
      <span>
        {{ $t("goals.suggestion.firstRunHeading") }}:
        {{ firstRun ? $t(firstRun.key, { count: firstRun.count }) : $t("goals.suggestion.none") }}
      </span>
      <span>{{ $t("goals.suggestion.ceiling", { ceiling: SUGGESTED_CEILING.toLocaleString("en-US") }) }}</span>
      <RelativeTime :ms="one.suggestedAtMs" />
      <span v-if="one.replaced > 1">{{ $t("goals.suggestion.replaced", { count: one.replaced }) }}</span>
    </div>
  </div>
</template>
