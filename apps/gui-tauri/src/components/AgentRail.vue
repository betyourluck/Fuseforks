<script setup lang="ts">
/**
 * サーヴァント一覧を畳んだときの縦バー（2026-12-07 利用者要望 —「左ペインは非表示にしても
 * 稼働中エージェントのアイコンだけを表示する縦バーになり、クリックで選択を切り替えられる」）。
 *
 * - 並ぶのは**稼働中で、隠したグループに居ない個体**（`lib/paneLayout.ts` の `railAgents`）。
 *   並びは一覧と Alt+↑↓ と同じ
 * - 押すと選ぶ（一覧のカードを押したのと同じ `orchestrator.select`）。会話の宛先が変わる
 * - 選んでいる個体は accent の輪、応答を作っている個体は右下に点（一覧のカードと同じ読み方）
 * - いちばん上は見出しと同じ高さ 38px の行で、一覧へ戻す矢印（`PaneToggle`）を置く
 *
 * 止まっている個体はここから選べない — 選ぶなら一覧を開く。
 */
import { computed } from "vue";
import { useI18n } from "vue-i18n";

import PaneToggle from "./PaneToggle.vue";
import { useHiddenGroups } from "../composables/useHiddenGroups";
import { useOrchestrator } from "../composables/useOrchestrator";
import { avatarHue, avatarInitial } from "../lib/avatar";
import { railAgents } from "../lib/paneLayout";
import type { AgentSnapshot } from "../types";

const { t } = useI18n();
const orchestrator = useOrchestrator();
const { state } = orchestrator;
const hiddenGroups = useHiddenGroups();

const agents = computed(() => railAgents(state.agents, state.groups, hiddenGroups.hidden));

function titleOf(agent: AgentSnapshot): string {
  return state.typing[agent.id] ? t("chat.typingTitle", { name: agent.name }) : agent.name;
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
          @click="orchestrator.select(agent.id)"
        >
          <img
            v-if="state.icons[agent.id]"
            :src="state.icons[agent.id] ?? undefined"
            class="size-8 rounded-full object-cover ring-1 ring-line"
            :alt="agent.name"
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
  </nav>
</template>
