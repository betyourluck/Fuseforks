<script setup lang="ts">
/**
 * 1 依頼の因果の図（Spec 80 D5）。会話ペインの根の発話のアイコンから開く。
 *
 * 縦はコアの深さ優先の並び（1 ターン 1 行・字下げは深さ）、横は壁時計。棒はターンの開始から終わりまで、
 * 棒に重ねた区間がツール 1 本ずつ。**区間に覆われていない時間は LLM の呼び出し**（再試行の待ちを含む）。
 * 子を生んだ区間（`ask` / `plan` / 判断役）に触れると子の行が光り、行に触れるとその行を生んだ区間が光る
 * — 結び付けは区間の `children`（時刻の重なりで推測しない）。
 *
 * 位置と色調は `lib/causalTimeline.ts` の純関数が決める。ここは描くだけ。取り直すのは開いたときと
 * `turnRecorded` の通知（`state.turnRecordedTick`）のとき — 走っている最中のターンは記録がまだ無いので出ない。
 */
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";

import { useOrchestrator } from "../composables/useOrchestrator";
import { compactNumber, exactNumber } from "../lib/format";
import { STOP_LABEL_KEYS, formatDuration, stopTone } from "../lib/statsView";
import {
  VIA_LABEL_KEYS,
  costDigits,
  highlighted,
  layoutTimeline,
  totals,
  type Hover,
  type SpanTone,
} from "../lib/causalTimeline";
import type { TimelineView } from "../types";

const props = defineProps<{
  /** 根が書かれている会話（Spec 75 — 1 つの根の全ターンは同じ会話にある）。 */
  sessionId: string;
  /** 図の根のターンの id（= 根の発話の id）。 */
  rootId: string;
}>();
const emit = defineEmits<{ close: [] }>();

const { t } = useI18n();
const orchestrator = useOrchestrator();
const { state } = orchestrator;

const view = ref<TimelineView | null>(null);
const failed = ref(false);
const loading = ref(true);
const hover = ref<Hover>(null);

async function load(): Promise<void> {
  const next = await orchestrator.causalTimeline(props.sessionId, props.rootId);
  loading.value = false;
  if (next) {
    view.value = next;
    failed.value = false;
  } else if (!view.value) {
    failed.value = true;
  }
}

watch(
  () => [props.sessionId, props.rootId, state.turnRecordedTick],
  () => void load(),
  { immediate: true },
);

const layout = computed(() => (view.value ? layoutTimeline(view.value) : null));
const sum = computed(() => (view.value ? totals(view.value) : null));
const lit = computed(() => (layout.value ? highlighted(layout.value, hover.value) : new Set<string>()));
const dropped = computed(
  () => view.value?.rows.reduce((n, r) => n + (r.turn.toolsDropped ?? 0), 0) ?? 0,
);
const hasOrphan = computed(() => view.value?.rows.some((r) => r.orphan) ?? false);

/** 区間の色（トークンだけ — 配色は `style.css` の 1 箇所）。 */
const SPAN_CLASS: Record<SpanTone, string> = {
  ok: "bg-run",
  failed: "bg-fail",
  blocked: "bg-ink-dim",
  pending: "bg-warn",
  wait: "bg-accent",
};

function viaText(via: string | undefined, planWave: number | undefined): string {
  if (!via) return "";
  const key = VIA_LABEL_KEYS[via as keyof typeof VIA_LABEL_KEYS];
  return key ? t(key, { wave: planWave ?? 1 }) : via;
}

const root = ref<HTMLElement | null>(null);
let previousFocus: HTMLElement | null = null;
onMounted(() => {
  previousFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  root.value?.focus();
});
onBeforeUnmount(() => previousFocus?.focus());
</script>

<template>
  <!-- 会話ペインの根は container query のコンテナで `fixed` の基準を作るので、body へ出す
       （Spec 79 P3 の教訓 — 中に置くと会話ペインの枠に閉じ込められる）。 -->
  <Teleport to="body">
    <div
      ref="root"
      class="fixed inset-0 z-40 flex items-center justify-center bg-scrim outline-none"
      role="dialog"
      aria-modal="true"
      :aria-label="t('causal.title')"
      tabindex="-1"
      data-causal-timeline
      @click.self="emit('close')"
      @keydown.esc.stop.prevent="emit('close')"
    >
      <div
        class="flex h-[600px] w-[960px] max-w-[calc(100vw-2rem)] flex-col overflow-hidden rounded-lg border border-line bg-surface-1 shadow-2xl"
      >
        <header class="flex shrink-0 items-center gap-3 border-b border-line px-3 py-2.5 text-xs">
          <h2 class="font-semibold">{{ t("causal.title") }}</h2>
          <span v-if="sum && layout" class="flex-1 truncate text-[11px] text-ink-dim tabular-nums">
            {{ t("causal.summary", { turns: sum.turns, effective: compactNumber(sum.effective), duration: formatDuration(layout.totalMs) }) }}
            <template v-if="sum.costUsd !== null">
              · {{ t("stats.cost.approx", { usd: costDigits(sum.costUsd) }) }}<template v-if="sum.partial">{{ t("causal.costPartial") }}</template>
            </template>
          </span>
          <span v-else class="flex-1" />
          <button class="px-1 text-ink-dim hover:text-ink" :aria-label="t('common.close')" @click="emit('close')">✕</button>
        </header>

        <!-- 凡例。棒の地の色が LLM（区間に覆われていない時間）。 -->
        <div class="flex shrink-0 flex-wrap items-center gap-3 border-b border-line px-3 py-1.5 text-[10px] text-ink-dim">
          <span class="flex items-center gap-1"><span class="inline-block h-2 w-3 rounded-sm bg-accent/25 ring-1 ring-accent/40" />{{ t("causal.legend.llm") }}</span>
          <span class="flex items-center gap-1"><span class="inline-block h-2 w-3 rounded-sm bg-run" />{{ t("causal.legend.tool") }}</span>
          <span class="flex items-center gap-1"><span class="inline-block h-2 w-3 rounded-sm bg-accent" />{{ t("causal.legend.wait") }}</span>
          <span class="flex items-center gap-1"><span class="inline-block h-2 w-3 rounded-sm bg-fail" />{{ t("causal.legend.failed") }}</span>
          <span class="flex items-center gap-1"><span class="inline-block h-2 w-3 rounded-sm bg-warn" />{{ t("causal.legend.pending") }}</span>
          <span class="flex items-center gap-1"><span class="inline-block h-2 w-3 rounded-sm bg-ink-dim" />{{ t("causal.legend.blocked") }}</span>
        </div>

        <div class="min-h-0 flex-1 overflow-y-auto px-3 py-2">
          <p v-if="loading && !view" class="py-8 text-center text-[11px] text-ink-dim">{{ t("causal.loading") }}</p>
          <p v-else-if="failed" class="py-8 text-center text-[11px] text-ink-dim">{{ t("causal.failed") }}</p>
          <p v-else-if="layout && layout.rows.length === 0" class="py-8 text-center text-[11px] text-ink-dim">
            {{ t("causal.empty") }}
          </p>
          <ul v-else-if="layout" class="flex flex-col gap-1">
            <li
              v-for="laid in layout.rows"
              :key="laid.key"
              class="flex items-center gap-2 rounded px-1 py-0.5"
              :class="lit.has(laid.key) ? 'bg-accent/15 ring-1 ring-accent' : ''"
              :data-causal-row="laid.key"
              @mouseenter="hover = { kind: 'row', rowKey: laid.key }"
              @mouseleave="hover = null"
            >
              <!-- 左: 誰が・どう渡ってきたか。字下げは深さ。 -->
              <div
                class="flex w-[250px] shrink-0 items-center gap-1.5 truncate text-[11px]"
                :style="{ paddingLeft: `${laid.row.depth * 14}px` }"
              >
                <span v-if="laid.row.depth > 0" class="text-ink-dim" aria-hidden="true">└</span>
                <span class="truncate font-medium" :title="laid.row.turn.agentId">{{ laid.row.displayName }}</span>
                <span
                  v-if="laid.row.turn.via"
                  class="shrink-0 rounded-sm bg-surface-2 px-1 text-[9px] text-ink-dim ring-1 ring-line"
                >
                  {{ viaText(laid.row.turn.via, laid.row.turn.planWave) }}
                </span>
                <span v-if="laid.row.orphan" class="shrink-0 text-[9px] text-warn" :title="t('causal.orphanHint')">
                  {{ t("causal.orphan") }}
                </span>
              </div>

              <!-- 中: 壁時計の上の棒と区間。座標は純関数の % をそのまま使う。 -->
              <div class="relative h-4 min-w-0 flex-1">
                <div
                  class="absolute inset-y-0.5 rounded-sm bg-accent/25 ring-1 ring-accent/40"
                  :style="{ left: `${laid.leftPct}%`, width: `${laid.widthPct}%` }"
                  :title="t('causal.turnHint', { model: laid.row.turn.model, duration: formatDuration(laid.row.turn.elapsedMs) })"
                />
                <div
                  v-for="box in laid.spans"
                  :key="box.index"
                  class="absolute inset-y-0 rounded-sm"
                  :class="[SPAN_CLASS[box.tone], lit.has(`${laid.key}:${box.index}`) ? 'ring-2 ring-ink' : '']"
                  :style="{ left: `${box.leftPct}%`, width: `${box.widthPct}%` }"
                  :title="t('causal.spanHint', { name: box.span.name, duration: formatDuration(box.span.elapsedMs) })"
                  :data-causal-span="`${laid.key}:${box.index}`"
                  @mouseenter.stop="hover = { kind: 'span', rowKey: laid.key, index: box.index }"
                  @mouseleave.stop="hover = { kind: 'row', rowKey: laid.key }"
                />
              </div>

              <!-- 右: 周回・実効トークン・およその金額・終わり方。 -->
              <div class="flex w-[220px] shrink-0 items-center justify-end gap-2 text-[10px] text-ink-dim tabular-nums">
                <span>{{ t("causal.rounds", { count: laid.row.turn.rounds }) }}</span>
                <span :title="exactNumber(laid.row.effective)">{{ compactNumber(laid.row.effective) }}</span>
                <span v-if="laid.row.costUsd !== null">{{ t("stats.cost.approx", { usd: costDigits(laid.row.costUsd) }) }}</span>
                <span :class="stopTone(laid.row.turn.stop.kind) === 'ok' ? '' : 'text-fail'">
                  {{ t(STOP_LABEL_KEYS[laid.row.turn.stop.kind]) }}
                </span>
              </div>
            </li>
          </ul>
        </div>

        <footer
          v-if="dropped > 0 || hasOrphan"
          class="shrink-0 border-t border-line px-3 py-1.5 text-[10px] text-ink-dim"
        >
          <span v-if="dropped > 0">{{ t("causal.toolsDropped", { count: dropped }) }}</span>
          <span v-if="hasOrphan"> {{ t("causal.orphanHint") }}</span>
        </footer>
      </div>
    </div>
  </Teleport>
</template>
