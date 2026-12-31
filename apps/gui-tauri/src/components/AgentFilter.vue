<script setup lang="ts">
/**
 * 一覧をサーヴァント 1 体で絞る選択欄（2026-12-31 利用者要望）。スケジュールのダイアログの
 * 「予定」と「目標」の左ペインが共有する。
 *
 * **打てる選択欄** — 欄に文字を打つと、候補が名前か id の前方一致で減る（サーヴァントが多い村で探しやすくする）。
 * 選ぶのは 1 体。空は「すべて」。規則（候補・並び）は `lib/agentFilter.ts` の純関数。
 *
 * 候補の一覧は欄のすぐ下に `absolute` で出す。**画面全体を覆う層は作らない**（作ると「/」や Alt+↑↓ の
 * 覆いの判定に掛かる）。閉じるのは、選ぶ・Esc・欄の外へフォーカスが出る、の 3 つ。
 */
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";

import { agentCandidates, type FilterableAgent } from "../lib/agentFilter";

const props = defineProps<{
  /** 選んでいる個体の id。空文字は「すべて」。 */
  modelValue: string;
  agents: FilterableAgent[];
  /** 個体ごとの件数（候補の行の右に出す）。 */
  counts: Record<string, number>;
}>();
const emit = defineEmits<{ (e: "update:modelValue", id: string): void }>();

const { t } = useI18n();

const open = ref(false);
/** 打っている文字。開くたびに空から始める。 */
const query = ref("");
/** 候補の中で、キーで選んでいる位置。 */
const active = ref(0);
const input = ref<HTMLInputElement | null>(null);

const candidates = computed(() => agentCandidates(props.agents, query.value));
const selected = computed(() => props.agents.find((agent) => agent.id === props.modelValue) ?? null);

function label(agent: FilterableAgent): string {
  return t("schedule.agentLabel", { id: agent.id, name: agent.name });
}

/** 閉じている間、欄には選んでいる個体を出す（選んでいなければ空 = placeholder の「すべて」）。 */
const shown = computed(() => (open.value ? query.value : selected.value ? label(selected.value) : ""));

function openList(): void {
  if (open.value) return;
  open.value = true;
  query.value = "";
  active.value = 0;
}

function close(): void {
  open.value = false;
  query.value = "";
}

function pick(id: string): void {
  emit("update:modelValue", id);
  close();
  input.value?.blur();
}

function onInput(event: Event): void {
  openList();
  query.value = (event.target as HTMLInputElement).value;
  active.value = 0;
}

function onKeydown(event: KeyboardEvent): void {
  // 変換中の Enter / Esc は IME のもの。
  if (event.isComposing) return;
  if (event.key === "ArrowDown" || event.key === "ArrowUp") {
    event.preventDefault();
    openList();
    const count = candidates.value.length;
    if (count === 0) return;
    const step = event.key === "ArrowDown" ? 1 : -1;
    active.value = (active.value + step + count) % count;
  } else if (event.key === "Enter") {
    if (!open.value) return;
    event.preventDefault();
    const hit = candidates.value[active.value];
    if (hit) pick(hit.id);
  } else if (event.key === "Escape") {
    if (!open.value) return;
    // 候補を閉じるだけ。ダイアログまで届かせない。
    event.preventDefault();
    event.stopPropagation();
    close();
    input.value?.blur();
  }
}
</script>

<template>
  <div class="relative" data-agent-filter>
    <div class="flex items-center gap-1">
      <input
        ref="input"
        :value="shown"
        :placeholder="open ? $t('schedule.filterPlaceholder') : $t('schedule.filterAll')"
        :aria-label="$t('schedule.filterLabel')"
        :title="$t('schedule.filterLabel')"
        role="combobox"
        :aria-expanded="open"
        autocomplete="off"
        spellcheck="false"
        class="min-w-0 flex-1 rounded border bg-surface-1 px-2 py-1 outline-none focus:border-accent"
        :class="modelValue ? 'border-accent/60 text-ink' : 'border-line'"
        @focus="openList"
        @input="onInput"
        @keydown="onKeydown"
        @blur="close"
      />
      <!-- 絞り込みを外す。選んでいるときだけ出す。 -->
      <button
        v-if="modelValue"
        class="shrink-0 rounded border border-line px-1.5 py-1 text-ink-dim hover:border-accent hover:text-accent"
        :title="$t('schedule.filterClear')"
        :aria-label="$t('schedule.filterClear')"
        @click="pick('')"
      >
        ✕
      </button>
    </div>

    <!-- mousedown.prevent: 押した瞬間に欄の blur が先に走ると、候補が消えてクリックが当たらない。 -->
    <ul
      v-if="open"
      role="listbox"
      class="absolute inset-x-0 top-full z-10 mt-1 max-h-56 overflow-y-auto rounded border border-line bg-surface-2 py-1 shadow-xl"
      @mousedown.prevent
    >
      <li
        v-if="!query.trim()"
        role="option"
        :aria-selected="modelValue === ''"
        class="cursor-pointer px-2 py-1 text-ink-dim hover:bg-surface-1 hover:text-ink"
        @click="pick('')"
      >
        {{ $t("schedule.filterAll") }}
      </li>
      <li
        v-for="(agent, index) in candidates"
        :key="agent.id"
        role="option"
        :aria-selected="agent.id === modelValue"
        class="flex cursor-pointer items-center gap-2 px-2 py-1"
        :class="[
          index === active ? 'bg-surface-1 text-ink' : 'text-ink hover:bg-surface-1',
          { 'font-medium text-accent': agent.id === modelValue },
        ]"
        @click="pick(agent.id)"
      >
        <span class="min-w-0 flex-1 truncate">{{ label(agent) }}</span>
        <span class="shrink-0 text-ink-dim">{{ counts[agent.id] ?? 0 }}</span>
      </li>
      <li v-if="!candidates.length" class="px-2 py-1 text-ink-dim">
        {{ $t("schedule.filterNoMatch") }}
      </li>
    </ul>
  </div>
</template>
