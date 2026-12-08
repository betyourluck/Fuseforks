<script setup lang="ts">
/**
 * サーヴァント一覧を畳んだときの縦バー（2026-12-07 利用者要望 —「左ペインは非表示にしても
 * 稼働中エージェントのアイコンだけを表示する縦バーになり、クリックで選択を切り替えられる」）。
 *
 * - 並ぶのは**稼働中で、隠したグループに居ない個体**（`lib/paneLayout.ts` の `railAgents`）。
 *   並びは一覧と Alt+↑↓ と同じ
 * - 押すと選ぶ（一覧のカードを押したのと同じ `orchestrator.select`）。会話の宛先が変わる
 * - **アイコンを絆の地図のノードへドラッグすると絆が張られる**（同日の利用者要望 —「サーヴァント
 *   リストと同じように、アイコンになったときも絆へのドラッグで配線されるように」）。地図の上の見た目・
 *   落ちたノード・張る規則と応答は一覧のカードと同じ `useKizunaDrop`。動かし方だけが違う —
 *   一覧は Sortable（並べ替えも担う）、ここは並べ替えが無いのでポインタのイベントで自前に動かす。
 *   `RAIL_DRAG_THRESHOLD` 未満の移動で離せばクリック（選択）
 * - 選んでいる個体は accent の輪、応答を作っている個体は右下に点（一覧のカードと同じ読み方）
 * - いちばん上は見出しと同じ高さ 38px の行で、一覧へ戻す矢印（`PaneToggle`）を置く
 * - その下に一括起動 / 一括停止のボタン（2026-12-09 利用者要望。規則は一覧の見出しと同じ `useBatchRun`）
 *
 * 止まっている個体はここから選べない — 選ぶなら一覧を開く。
 */
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";

import PaneToggle from "./PaneToggle.vue";
import { useBatchRun } from "../composables/useBatchRun";
import { useHiddenGroups } from "../composables/useHiddenGroups";
import { useKizunaDrop } from "../composables/useKizunaDrop";
import { useOrchestrator } from "../composables/useOrchestrator";
import { avatarHue, avatarInitial } from "../lib/avatar";
import { passedDragThreshold } from "../lib/kizunaDrop";
import { railAgents } from "../lib/paneLayout";
import type { AgentId, AgentSnapshot } from "../types";

const { t } = useI18n();
const orchestrator = useOrchestrator();
const { state } = orchestrator;
const hiddenGroups = useHiddenGroups();
const kizunaDrop = useKizunaDrop();
/** 一括起動 / 一括停止。対象と役の規則は一覧の見出しのボタンと同じ `useBatchRun`。 */
const { batch, batchView, runBatch } = useBatchRun();

const agents = computed(() => railAgents(state.agents, state.groups, hiddenGroups.hidden));

function titleOf(agent: AgentSnapshot): string {
  return state.typing[agent.id] ? t("chat.typingTitle", { name: agent.name }) : agent.name;
}

/** 押している間の記録。閾値を超えて動いたら `dragging` が立つ。 */
interface Press {
  agentId: AgentId;
  pointerId: number;
  x: number;
  y: number;
  dragging: boolean;
}
let press: Press | null = null;

/**
 * ドラッグ中にポインタに付いて動くアイコンの影。**`pointer-events: none`** なので、離した点の
 * `elementFromPoint`（`kizunaDrop.nodeAt`）は影ではなくその下の地図のノードに当たる。
 */
const ghost = ref<{ agent: AgentSnapshot; x: number; y: number } | null>(null);

/**
 * ドラッグで離した直後のクリックを 1 回だけ飲む。ポインタを掴んでいる（`setPointerCapture`）ので、
 * 地図の上で離してもクリックは押したアイコンへ届き、そのままだと選択まで変わる。
 * 次に押したときに必ず下ろす（クリックが来なかったときに、次の本物のクリックを飲まない）。
 */
let swallowClick = false;

function onPointerDown(event: PointerEvent, agent: AgentSnapshot): void {
  swallowClick = false;
  if (event.button !== 0) return;
  press = {
    agentId: agent.id,
    pointerId: event.pointerId,
    x: event.clientX,
    y: event.clientY,
    dragging: false,
  };
  (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
}

function onPointerMove(event: PointerEvent, agent: AgentSnapshot): void {
  if (!press || press.pointerId !== event.pointerId) return;
  const now = { x: event.clientX, y: event.clientY };
  if (!press.dragging) {
    if (!passedDragThreshold(press, now)) return;
    press.dragging = true;
    kizunaDrop.begin();
  }
  ghost.value = { agent, ...now };
}

async function onPointerUp(event: PointerEvent): Promise<void> {
  if (!press || press.pointerId !== event.pointerId) return;
  const { agentId, dragging } = press;
  press = null;
  if (!dragging) return; // 動かさずに離した = クリック（`onClick` が選ぶ）
  swallowClick = true;
  ghost.value = null;
  kizunaDrop.end();
  const node = kizunaDrop.nodeAt({ x: event.clientX, y: event.clientY });
  if (node) await kizunaDrop.tie(agentId, node);
}

/** 掴みが途中で切れた（窓の外へ出た・OS が奪った）。何も張らずに後片付けだけする。 */
function onPointerCancel(event: PointerEvent): void {
  if (!press || press.pointerId !== event.pointerId) return;
  if (press.dragging) kizunaDrop.end();
  press = null;
  ghost.value = null;
}

function onClick(agent: AgentSnapshot): void {
  if (swallowClick) {
    swallowClick = false;
    return;
  }
  orchestrator.select(agent.id);
}
</script>

<template>
  <nav
    class="flex h-full flex-col border-r border-line"
    :aria-label="$t('agentRail.label')"
    data-agent-rail
  >
    <!-- 高さは見出し行と同じ 38px（AgentList のコメント参照）。 -->
    <div class="flex h-[38px] shrink-0 items-center justify-center border-b border-line">
      <PaneToggle pane="left" />
    </div>

    <!--
      一括起動 / 一括停止（2026-12-09）。縦バーには稼働中の個体しか並ばないので、全員が止まっていると
      ここが空になり、起こすには一覧を開くしかなかった。記号・色・押せない理由は一覧の見出しの
      ボタンと同じ。案内の印（data-tour）は付けない — 印は一覧の側の 1 つだけ。
    -->
    <div class="flex shrink-0 justify-center border-b border-line py-1.5">
      <button
        type="button"
        class="rounded border px-1.5 py-0.5 text-xs leading-none transition-colors disabled:opacity-40"
        :class="
          batch.mode === 'stop'
            ? 'border-line text-warn hover:border-warn'
            : 'border-line text-run hover:border-run'
        "
        :disabled="batch.mode === 'none'"
        :title="$t(batchView.titleKey, batchView.titleParams ?? {})"
        :aria-label="$t(batchView.titleKey, batchView.titleParams ?? {})"
        data-rail-batch
        @click="runBatch"
      >
        {{ batchView.icon }}
      </button>
    </div>

    <ul class="flex min-h-0 flex-1 flex-col items-center gap-2 overflow-y-auto py-2">
      <li v-for="agent in agents" :key="agent.id">
        <button
          type="button"
          class="relative block rounded-full focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
          :class="
            agent.id === state.selectedAgentId
              ? 'ring-2 ring-accent ring-offset-2 ring-offset-surface-0'
              : 'opacity-80 hover:opacity-100'
          "
          :title="titleOf(agent)"
          :aria-label="titleOf(agent)"
          :aria-pressed="agent.id === state.selectedAgentId"
          :data-rail-agent="agent.id"
          @pointerdown="onPointerDown($event, agent)"
          @pointermove="onPointerMove($event, agent)"
          @pointerup="onPointerUp"
          @pointercancel="onPointerCancel"
          @click="onClick(agent)"
        >
          <img
            v-if="state.icons[agent.id]"
            :src="state.icons[agent.id] ?? undefined"
            class="pointer-events-none size-8 rounded-full object-cover ring-1 ring-line"
            :alt="agent.name"
            draggable="false"
          />
          <span
            v-else
            class="flex size-8 items-center justify-center rounded-full text-[12px] font-semibold text-surface-0"
            :style="{ backgroundColor: avatarHue(agent.name) }"
          >
            {{ avatarInitial(agent.name) }}
          </span>
          <span
            v-if="state.typing[agent.id]"
            class="absolute -right-0.5 -bottom-0.5 size-2.5 animate-pulse rounded-full bg-accent ring-2 ring-surface-0"
            aria-hidden="true"
          />
        </button>
      </li>
    </ul>

    <!--
      ドラッグの影。body へ出す — 縦バーは overflow-hidden の列の中にあり、影は地図の上まで動く。
      pointer-events-none で、離した点の判定（nodeAt）に当たらない。
    -->
    <Teleport to="body">
      <div
        v-if="ghost"
        class="pointer-events-none fixed z-50 -translate-x-1/2 -translate-y-1/2 opacity-80"
        :style="{ left: `${ghost.x}px`, top: `${ghost.y}px` }"
        aria-hidden="true"
        data-rail-ghost
      >
        <img
          v-if="state.icons[ghost.agent.id]"
          :src="state.icons[ghost.agent.id] ?? undefined"
          class="size-8 rounded-full object-cover shadow-lg ring-2 ring-accent"
          alt=""
        />
        <span
          v-else
          class="flex size-8 items-center justify-center rounded-full text-[12px] font-semibold text-surface-0 shadow-lg ring-2 ring-accent"
          :style="{ backgroundColor: avatarHue(ghost.agent.name) }"
        >
          {{ avatarInitial(ghost.agent.name) }}
        </span>
      </div>
    </Teleport>
  </nav>
</template>
