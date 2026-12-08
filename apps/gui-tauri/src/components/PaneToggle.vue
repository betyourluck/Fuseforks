<script setup lang="ts">
/**
 * ペインを畳む・開く矢印（2026-12-07 利用者要望 —「見出しのタイトルの左端に、畳むと直感的に
 * 分かる矢印のトグル」）。
 *
 * 置き場は 3 つ — 開いているときはサーヴァント一覧の見出し（`AgentList.vue`）と絆の見出し
 * （`TopologyMap.vue`）の左端、左を畳んでいるときは縦バー（`AgentRail.vue`）のいちばん上。
 * 畳んだ中央を戻す口は会話ペインの左端の付箋のタブ（`App.vue` の `data-center-tab`）で、この部品では
 * ないが同じ `toggleCollapse` を呼ぶ。**どれも同じ `usePaneLayout` の状態を読み書きする**ので、
 * 置き場の間で食い違わない。
 *
 * 左も中央も**左へ畳む**ので、開いているときは「«」、畳んでいるときは「»」。
 *
 * **畳んでいるときの「»」は accent で、触れると accent の枠が出る**（2026-12-09 利用者要望 —
 * 中央の付箋のタブの「»」と同じ色に）。枠は付箋のタブの触れたときの枠と同じ濃さ（`accent/60`）で、
 * 光（box-shadow）は付けない — 初版は 6px の光を付けて、実機で「光りすぎ」だった。開く口はどちらも同じ色で読める。開いているときの「«」は
 * 今までどおり薄い色（見出しの中で目立たせない）。色は `--color-accent` だけで、テーマに追従する。
 */
import { computed } from "vue";
import { useI18n } from "vue-i18n";

import { usePaneLayout } from "../composables/usePaneLayout";
import type { CollapsiblePane } from "../lib/paneLayout";

const props = defineProps<{ pane: CollapsiblePane }>();

const { t } = useI18n();
const { collapse, toggleCollapse } = usePaneLayout();

const collapsed = computed(() => collapse[props.pane]);
const label = computed(() =>
  t(collapsed.value ? `paneToggle.expand.${props.pane}` : `paneToggle.collapse.${props.pane}`),
);
</script>

<template>
  <button
    type="button"
    class="flex size-5 shrink-0 items-center justify-center rounded transition focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-accent"
    :class="
      collapsed
        ? 'border border-transparent text-accent hover:border-accent/60'
        : 'text-ink-dim hover:bg-surface-2 hover:text-accent'
    "
    :title="label"
    :aria-label="label"
    :aria-expanded="!collapsed"
    :data-pane-toggle="pane"
    @click="toggleCollapse(pane)"
  >
    <svg
      class="size-3.5"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      <template v-if="collapsed">
        <path d="m6 17 5-5-5-5" />
        <path d="m13 17 5-5-5-5" />
      </template>
      <template v-else>
        <path d="m11 17-5-5 5-5" />
        <path d="m18 17-5-5 5-5" />
      </template>
    </svg>
  </button>
</template>
