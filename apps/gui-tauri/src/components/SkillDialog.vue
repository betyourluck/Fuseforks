<script setup lang="ts">
/**
 * スキルのダイアログ（Spec 83 D7）。タイトルバーの「スキル」から開く。
 *
 * 村で共有する `{workspace}/skills/<name>/` を一覧し、作る・取り込む・SKILL.md を直す・
 * フォルダを開く・ごみ箱へ送る。**どの個体が使うかはここでは決めない** — 個体の設定ダイアログの
 * チェック（と役職の雛形）で選ぶ。ここで直した説明は、そのスキルを選んだ個体の目録に次のターンから入る。
 *
 * - 検査は**コアが持つ**。一覧の `problem` を辞書の文で出すだけで、画面で同じ検査を書かない
 *   （名前の形だけは、作るボタンを押せるかの表示に使う — `isValidSkillName`）
 * - 本文の保存は検査に落ちる文でも通す。落ちた理由は一覧に出る（書きかけを保存できないと困る）
 * - 取り込みのフォルダ選択は **Rust 側で開く**（画面はパスを渡さない）
 * - 付属のファイル（scripts/ など）はここでは編集しない。「フォルダを開く」で OS の側で扱う
 */
import { computed, ref, watch } from "vue";
import { dialogSizeClass } from "../lib/dialogSize";
import DialogSizeButton from "./DialogSizeButton.vue";
import { useI18n } from "vue-i18n";
import { openPath } from "@tauri-apps/plugin-opener";

import AssistPanel from "./AssistPanel.vue";
import CodeEditor from "./CodeEditor.vue";

import * as ipc from "../lib/ipc";
import { formatError } from "../lib/errorText";
import { DESCRIPTION_MAX_CHARS, isValidSkillName, problemDisplay } from "../lib/skills";
import { askConfirm } from "../composables/useConfirm";
import { useOrchestrator } from "../composables/useOrchestrator";
import type { SkillEntry } from "../types";

const emit = defineEmits<{ (e: "close"): void }>();

const { t } = useI18n();
const { state, refreshAll } = useOrchestrator();

const busy = ref(false);
const error = ref("");

/** 選んでいるスキルの名前。`null` なら何も開いていない。 */
const selected = ref<string | null>(null);
/** 編集中の SKILL.md の本文と、読んだときの本文（未保存の判定）。 */
const text = ref("");
const original = ref("");
const loading = ref(false);
const dirty = computed(() => text.value !== original.value);

/** 新規作成のフォーム。 */
const creating = ref(false);
const newName = ref("");
const newDescription = ref("");
const canCreate = computed(
  () =>
    !busy.value &&
    isValidSkillName(newName.value) &&
    newDescription.value.trim().length > 0 &&
    [...newDescription.value].length <= DESCRIPTION_MAX_CHARS &&
    !state.skills.some((s) => s.name === newName.value),
);

const entries = computed(() => [...state.skills].sort((a, b) => a.name.localeCompare(b.name)));
const current = computed<SkillEntry | null>(
  () => state.skills.find((s) => s.name === selected.value) ?? null,
);

/** このスキルを選んでいる個体（削除の確認に名前を出す）。 */
const users = computed(() =>
  selected.value === null
    ? []
    : state.agents.filter((a) => a.skills.includes(selected.value as string)).map((a) => a.name),
);

const assistOpen = ref(false);

function problemText(entry: SkillEntry): string {
  if (!entry.problem) return "";
  const { key, params } = problemDisplay(entry.problem);
  return t(key, params);
}

async function guard(op: () => Promise<void>): Promise<boolean> {
  busy.value = true;
  error.value = "";
  try {
    await op();
    return true;
  } catch (e) {
    error.value = formatError(ipc.toErrorPayload(e));
    return false;
  } finally {
    busy.value = false;
  }
}

/** 開いている本文を捨ててよいか（未保存なら確認する）。 */
async function mayLeave(): Promise<boolean> {
  if (!dirty.value) return true;
  return askConfirm({
    title: t("editor.discardSwitchTitle"),
    message: t("editor.discardSwitchMessage"),
    confirmLabel: t("editor.discardSwitchConfirm"),
    cancelLabel: t("editor.keepEditing"),
    danger: true,
  });
}

async function open(name: string): Promise<void> {
  if (name === selected.value) return;
  if (!(await mayLeave())) return;
  creating.value = false;
  assistOpen.value = false;
  selected.value = name;
}

async function load(): Promise<void> {
  const name = selected.value;
  if (name === null) {
    text.value = original.value = "";
    return;
  }
  loading.value = true;
  error.value = "";
  try {
    const body = await ipc.readSkillText(name);
    if (selected.value !== name) return;
    text.value = original.value = body;
  } catch (e) {
    text.value = original.value = "";
    error.value = formatError(ipc.toErrorPayload(e));
  } finally {
    loading.value = false;
  }
}
watch(selected, load);

async function startCreate(): Promise<void> {
  if (!(await mayLeave())) return;
  selected.value = null;
  assistOpen.value = false;
  creating.value = true;
  newName.value = "";
  newDescription.value = "";
  error.value = "";
}

async function create(): Promise<void> {
  if (!canCreate.value) return;
  const name = newName.value;
  const ok = await guard(async () => {
    await ipc.createSkill(name, newDescription.value.trim());
    await refreshAll();
  });
  if (ok) {
    creating.value = false;
    selected.value = name;
  }
}

async function importFolder(): Promise<void> {
  if (!(await mayLeave())) return;
  let imported: string | null = null;
  const ok = await guard(async () => {
    imported = await ipc.importSkill();
    if (imported !== null) await refreshAll();
  });
  if (ok && imported !== null) {
    creating.value = false;
    selected.value = imported;
  }
}

const canSave = computed(() => !busy.value && dirty.value && selected.value !== null);

async function save(): Promise<void> {
  const name = selected.value;
  if (!canSave.value || name === null) return;
  const body = text.value;
  const ok = await guard(async () => {
    await ipc.writeSkillText(name, body);
    await refreshAll();
  });
  if (ok) original.value = body;
}

function saveFromEditor(): void {
  if (canSave.value) void save();
}

async function openFolder(): Promise<void> {
  if (current.value) await guard(() => openPath(current.value!.path));
}

async function remove(): Promise<void> {
  const name = selected.value;
  if (name === null) return;
  const ok = await askConfirm({
    title: t("skills.confirmDeleteTitle", { name }),
    message:
      users.value.length > 0
        ? t("skills.confirmDeleteUsed", { names: users.value.join("、") })
        : t("skills.confirmDeleteBody"),
    confirmLabel: t("skills.delete"),
    danger: true,
  });
  if (!ok) return;
  const done = await guard(async () => {
    await ipc.deleteSkill(name);
    await refreshAll();
  });
  if (done) {
    selected.value = null;
    text.value = original.value = "";
  }
}

async function close(): Promise<void> {
  if (await mayLeave()) emit("close");
}

/** 最大化しているか（見出しの `DialogSizeButton`）。開くたびに通常の大きさから始まる。 */
const maximized = ref(false);
</script>

<template>
  <div class="fixed inset-0 z-40 flex items-center justify-center bg-scrim" @click.self="close">
    <div
      class="flex flex-col overflow-hidden border border-line bg-surface-1 shadow-2xl"
      :class="dialogSizeClass('h-[600px] w-[860px]', maximized)"
      data-skill-dialog
    >
      <header class="flex shrink-0 items-center gap-2 border-b border-line px-3 py-2.5 text-xs">
        <h2 class="flex-1 font-semibold">{{ $t("skills.title") }}</h2>
        <DialogSizeButton v-model="maximized" />
        <button class="px-1 text-ink-dim hover:text-ink" :aria-label="$t('skills.close')" @click="close">
          ✕
        </button>
      </header>

      <p class="shrink-0 border-b border-line bg-surface-0 px-3 py-2 text-[11px] text-ink-dim">
        {{ $t("skills.help") }}
      </p>

      <div class="flex min-h-0 flex-1 text-[11px]">
        <aside class="flex w-56 shrink-0 flex-col border-r border-line">
          <div class="flex gap-1 border-b border-line p-2">
            <button
              class="flex-1 rounded border border-line px-2 py-1 hover:border-accent hover:text-accent disabled:opacity-40"
              :disabled="busy"
              @click="startCreate"
            >
              {{ $t("skills.new") }}
            </button>
            <button
              class="flex-1 rounded border border-line px-2 py-1 hover:border-accent hover:text-accent disabled:opacity-40"
              :disabled="busy"
              :title="$t('skills.importTitle')"
              @click="importFolder"
            >
              {{ $t("skills.import") }}
            </button>
          </div>
          <ul class="min-h-0 flex-1 overflow-y-auto p-1">
            <li v-if="entries.length === 0" class="px-2 py-1 text-ink-dim">{{ $t("skills.empty") }}</li>
            <li v-for="entry in entries" :key="entry.name">
              <button
                class="w-full rounded px-2 py-1 text-left"
                :class="entry.name === selected ? 'bg-surface-2 text-ink' : 'text-ink-dim hover:text-ink'"
                @click="open(entry.name)"
              >
                <span class="font-mono">{{ entry.name }}</span>
                <span v-if="entry.problem" class="ml-1 text-warn">{{ $t("skills.broken") }}</span>
                <span v-else-if="entry.meta?.disableModelInvocation" class="ml-1 text-[10px]">
                  {{ $t("skills.checklist.manualOnly") }}
                </span>
              </button>
            </li>
          </ul>
        </aside>

        <section class="flex min-w-0 flex-1 flex-col">
          <p
            v-if="error"
            class="selectable m-3 mb-0 rounded border border-fail/50 bg-surface-0 p-2 text-[11px] text-fail"
          >
            {{ error }}
          </p>

          <!-- 新規作成。名前と説明から SKILL.md の雛形を作る（本文はその後で書く）。 -->
          <div v-if="creating" class="p-3" data-skill-create>
            <label class="mb-2 block">
              <span class="mb-0.5 block text-ink-dim">{{ $t("skills.fields.name") }}</span>
              <input
                v-model="newName"
                class="w-full rounded border border-line bg-surface-0 px-2 py-1 font-mono outline-none focus:border-accent"
                placeholder="pdf-reader"
              />
              <span
                class="mt-0.5 block"
                :class="newName && !isValidSkillName(newName) ? 'text-warn' : 'text-ink-dim'"
              >
                {{ $t("skills.fields.nameHelp") }}
              </span>
            </label>
            <label class="mb-2 block">
              <span class="mb-0.5 block text-ink-dim">{{ $t("skills.fields.description") }}</span>
              <textarea
                v-model="newDescription"
                rows="4"
                class="w-full rounded border border-line bg-surface-0 px-2 py-1 outline-none focus:border-accent"
              />
              <span class="mt-0.5 block text-ink-dim">
                {{ $t("skills.fields.descriptionHelp", { max: DESCRIPTION_MAX_CHARS }) }}
              </span>
            </label>
            <div class="flex justify-end gap-2">
              <button class="rounded px-2 py-1 text-ink-dim hover:text-ink" @click="creating = false">
                {{ $t("skills.cancel") }}
              </button>
              <button
                class="rounded bg-accent px-3 py-1 font-medium text-surface-0 disabled:opacity-40"
                :disabled="!canCreate"
                @click="create"
              >
                {{ $t("skills.create") }}
              </button>
            </div>
          </div>

          <template v-else-if="current">
            <div class="flex shrink-0 items-center gap-2 border-b border-line px-3 py-1.5">
              <span class="font-mono text-ink">{{ current.name }}/SKILL.md</span>
              <span v-if="dirty" class="ml-auto text-warn">{{ $t("editor.unsaved") }}</span>
              <button
                class="rounded border border-line px-2 py-0.5 text-ink-dim hover:border-accent hover:text-accent"
                :class="dirty ? '' : 'ml-auto'"
                data-assist-open
                @click="assistOpen = true"
              >
                {{ $t("assist.open") }}
              </button>
              <button
                class="rounded border border-line px-2 py-0.5 text-ink-dim hover:border-accent hover:text-accent"
                @click="openFolder"
              >
                {{ $t("skills.openFolder") }}
              </button>
              <button
                class="rounded border border-line px-2 py-0.5 text-ink-dim hover:border-fail hover:text-fail"
                @click="remove"
              >
                {{ $t("skills.delete") }}
              </button>
            </div>

            <!-- 検査の結果。落ちたスキルは目録にも / にも出ない（理由をここで言う）。 -->
            <p v-if="current.problem" class="mx-3 mt-2 text-warn" data-skill-problem>
              {{ $t("skills.problemLead") }} {{ problemText(current) }}
            </p>
            <p
              v-else-if="current.meta && current.meta.ignoredKeys.length > 0"
              class="mx-3 mt-2 text-ink-dim"
              data-skill-ignored
            >
              {{ $t("skills.ignoredKeys", { keys: current.meta.ignoredKeys.join(", ") }) }}
            </p>

            <AssistPanel
              v-if="assistOpen"
              :target="{ kind: 'skill', id: current.name }"
              :current="text"
              @apply="text = $event"
              @close="assistOpen = false"
            />

            <div class="min-h-0 flex-1 p-3">
              <p v-if="loading" class="text-ink-dim">{{ $t("editor.loading") }}</p>
              <CodeEditor
                v-else
                v-model="text"
                class="h-full"
                language="markdown"
                @save="saveFromEditor"
              />
            </div>
            <div class="flex shrink-0 justify-end gap-2 border-t border-line px-3 py-2">
              <button
                class="rounded px-2 py-1 text-ink-dim hover:text-ink disabled:opacity-40"
                :disabled="!dirty"
                @click="text = original"
              >
                {{ $t("editor.discard") }}
              </button>
              <button
                class="rounded bg-accent px-3 py-1 font-medium text-surface-0 disabled:opacity-40"
                :disabled="!canSave"
                @click="save"
              >
                {{ busy ? $t("editor.saving") : $t("editor.save") }}
              </button>
            </div>
          </template>

          <p v-else class="p-3 text-ink-dim">{{ $t("skills.pick") }}</p>
        </section>
      </div>
    </div>
  </div>
</template>
