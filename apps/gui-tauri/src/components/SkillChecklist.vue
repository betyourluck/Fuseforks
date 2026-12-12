<script setup lang="ts">
/**
 * スキルのチェック（Spec 83 D4）。サーヴァントの設定ダイアログと役職ダイアログが同じ部品を使う —
 * 2 箇所に書くと、片方だけ「使えない名前」を黙って落とす形が生まれる。
 *
 * - 並べるのは**検査に通った村のスキル**（`state.skills`）
 * - 選んでいるのに使えない名前（消した・検査に落ちた）は**残し**、下に「効いていない」として出して外せるようにする
 *   （`skills_contract` 4 — 作り直せば戻る。保存で黙って落とさない）
 * - 目録の字数を出す（上限は置かず、量を見せる）
 */
import { computed } from "vue";

import { useOrchestrator } from "../composables/useOrchestrator";
import { catalogChars, toggleSkill, unusableSelections, usableSkills } from "../lib/skills";

const props = defineProps<{ modelValue: string[] }>();
const emit = defineEmits<{ (e: "update:modelValue", value: string[]): void }>();

const { state } = useOrchestrator();

const usable = computed(() => usableSkills(state.skills));
const unusable = computed(() => unusableSelections(props.modelValue, state.skills));
const chars = computed(() => catalogChars(props.modelValue, state.skills));

function set(name: string, checked: boolean): void {
  emit("update:modelValue", toggleSkill(props.modelValue, name, checked));
}
</script>

<template>
  <div data-skill-checklist>
    <p v-if="usable.length === 0 && unusable.length === 0" class="text-[10px] text-ink-dim">
      {{ $t("skills.checklist.none") }}
    </p>
    <div class="space-y-1">
      <label
        v-for="entry in usable"
        :key="entry.name"
        class="flex items-start gap-2 text-[12px]"
        :title="entry.meta?.description"
      >
        <input
          type="checkbox"
          class="mt-0.5"
          :checked="modelValue.includes(entry.name)"
          @change="set(entry.name, ($event.target as HTMLInputElement).checked)"
        />
        <span class="min-w-0">
          <span class="font-mono">{{ entry.name }}</span>
          <span v-if="entry.meta?.disableModelInvocation" class="ml-1 text-[10px] text-ink-dim">
            {{ $t("skills.checklist.manualOnly") }}
          </span>
          <span class="block truncate text-[10px] text-ink-dim">{{ entry.meta?.description }}</span>
        </span>
      </label>
    </div>
    <div v-if="unusable.length > 0" class="mt-1 space-y-0.5" data-skill-unusable>
      <p class="text-[10px] text-warn">{{ $t("skills.checklist.unusable") }}</p>
      <div v-for="name in unusable" :key="name" class="flex items-center gap-2 pl-1 text-[11px]">
        <span class="font-mono text-ink-dim line-through">{{ name }}</span>
        <button
          class="rounded border border-line px-1 text-[10px] text-ink-dim hover:border-accent hover:text-accent"
          @click="set(name, false)"
        >
          {{ $t("skills.checklist.remove") }}
        </button>
      </div>
    </div>
    <p v-if="chars > 0" class="mt-1 text-[10px] text-ink-dim" data-skill-catalog-chars>
      {{ $t("skills.checklist.catalogChars", { chars }) }}
    </p>
  </div>
</template>
