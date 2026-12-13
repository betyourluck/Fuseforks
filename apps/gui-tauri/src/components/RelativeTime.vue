<script setup lang="ts">
/**
 * 時刻を相対表示（「36 分前」）で出し、ホバーで日時を出す小さな部品。
 *
 * - 区分と文字列は `lib/relativeTime.ts`、進める時計は `composables/useNow.ts`。
 *   **この部品だけが時計を読む**ので、時計が進んで描き直されるのはこの span だけ
 * - ホバーの日時は `formatClock`（`YYYY-MM-DD HH:MM:SS`）で、**言語に追従させない** —
 *   ステータスバーの時計と同じく、撮った画面から `fuseforks.log` の行を引くため
 * - `extraTitle` は同じ span に元から載っていた情報（発話の転送回数）を、
 *   日時の後ろへ ` · ` で並べて残すための口
 */
import { computed } from "vue";
import { useI18n } from "vue-i18n";

import { useNow } from "../composables/useNow";
import { formatClock } from "../lib/clock";
import { formatRelative, relativeParts } from "../lib/relativeTime";

const props = defineProps<{
  /** 表示する時刻（エポックからのミリ秒）。 */
  ms: number;
  /** 日時の後ろに並べる補足（ホバーだけに出る）。 */
  extraTitle?: string;
}>();

const { t, locale } = useI18n();
const now = useNow();

const text = computed(() =>
  formatRelative(relativeParts(props.ms, now.value), locale.value, t("relativeTime.justNow")),
);

const title = computed(() => {
  const at = formatClock(new Date(props.ms));
  return props.extraTitle ? `${at} · ${props.extraTitle}` : at;
});
</script>

<template>
  <span :title="title" data-relative-time>{{ text }}</span>
</template>
