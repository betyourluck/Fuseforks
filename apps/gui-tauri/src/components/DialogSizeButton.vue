<script setup lang="ts">
/**
 * ダイアログの最大化 / 元に戻すボタン（2026-12-14 利用者要望）。見出しの `✕` の左に置く。
 *
 * 状態は持たない — 持ち主のダイアログが `v-model` で持つ（ダイアログは `v-if` で開くので、
 * 開くたびに通常の大きさから始まる）。大きさのクラスは `lib/dialogSize.ts`。
 * アイコンは SVG で `currentColor`（絵文字は配色に追従しない）。
 */
const maximized = defineModel<boolean>({ required: true });
</script>

<template>
  <button
    type="button"
    class="px-1 text-ink-dim hover:text-ink"
    :title="maximized ? $t('common.dialogRestore') : $t('common.dialogMaximize')"
    :aria-label="maximized ? $t('common.dialogRestore') : $t('common.dialogMaximize')"
    data-dialog-size
    @click="maximized = !maximized"
  >
    <!-- 元に戻す: 重なった 2 つの四角 -->
    <svg
      v-if="maximized"
      viewBox="0 0 16 16"
      class="size-3"
      fill="none"
      stroke="currentColor"
      stroke-width="1.4"
      aria-hidden="true"
    >
      <rect x="2.5" y="5.5" width="8" height="8" rx="1" />
      <path d="M5.5 5.5V3.5a1 1 0 0 1 1-1h6a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1h-2" />
    </svg>
    <!-- 最大化: 四角 1 つ -->
    <svg
      v-else
      viewBox="0 0 16 16"
      class="size-3"
      fill="none"
      stroke="currentColor"
      stroke-width="1.4"
      aria-hidden="true"
    >
      <rect x="2.5" y="2.5" width="11" height="11" rx="1" />
    </svg>
  </button>
</template>
