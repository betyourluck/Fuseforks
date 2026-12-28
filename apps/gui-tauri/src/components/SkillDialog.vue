<script setup lang="ts">
/**
 * スキルのダイアログ（Spec 83 D7・Spec 85）。タイトルバーの「スキル」から開く。
 *
 * 村で共有する `{workspace}/skills/<name>/` を一覧し、作る・取り込む・中のファイルを直す・
 * フォルダを開く・ごみ箱へ送る。**どの個体が使うかはここでは決めない** — 個体の設定ダイアログの
 * チェック（と役職の雛形）で選ぶ。ここで直した説明は、そのスキルを選んだ個体の目録に次のターンから入る。
 *
 * - 検査は**コアが持つ**。一覧の `problem` を辞書の文で出すだけで、画面で同じ検査を書かない
 *   （名前とパスの形だけは、ボタンを押せるかの表示に使う — `isValidSkillName` / `pathProblem`）
 * - 本文の保存は検査に落ちる文でも通す。落ちた理由は一覧に出る（書きかけを保存できないと困る）
 * - 取り込みのフォルダ選択は **Rust 側で開く**（画面はパスを渡さない）
 * - 中のファイル（`references/` など）は左の一覧から選び、同じエディタで開く（Spec 85）。渡すのは
 *   スキルの名前と相対パスだけ。開けるのは文字のファイルで、ほかは「フォルダを開く」で OS の側で扱う
 * - **応答は、要求したときの（スキル, パス）が今の選択と同じときだけ採る**。保存・改名・ごみ箱は、
 *   押した時点の（スキル, パス, 本文）を変数に控えてから待つ
 */
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { dialogSizeClass } from "../lib/dialogSize";
import DialogSizeButton from "./DialogSizeButton.vue";
import { useI18n } from "vue-i18n";
import { openPath as openInOs } from "@tauri-apps/plugin-opener";

import CodeEditor from "./CodeEditor.vue";
import SkillAssistPanel from "./SkillAssistPanel.vue";

import * as ipc from "../lib/ipc";
import { formatError } from "../lib/errorText";
import { DESCRIPTION_MAX_CHARS, isValidSkillName, problemDisplay } from "../lib/skills";
import {
  NEW_FILE_PREFIX,
  ROOT_SKILL_MD,
  SKILL_FILE_MAX_BYTES,
  SKILL_TOOL_MAX_CHARS,
  charCount,
  expectedOf,
  fileRows,
  formatBytes,
  hasCarriageReturn,
  isRootSkillMd,
  languageOf,
  normalizeNewlines,
  pathProblem,
  type OpenState,
} from "../lib/skillFiles";
import { askConfirm } from "../composables/useConfirm";
import { useOrchestrator } from "../composables/useOrchestrator";
import type { SkillEntry, SkillFileContent, SkillFileList, SkillFileWriteOutcome } from "../types";

const emit = defineEmits<{ (e: "close"): void }>();

const { t } = useI18n();
const { state, refreshAll } = useOrchestrator();

const busy = ref(false);
const error = ref("");

/** 選んでいるスキルの名前。`null` なら何も開いていない。 */
const selected = ref<string | null>(null);
/** 選んでいるスキルのファイルの一覧。 */
const files = ref<SkillFileList | null>(null);
/** 開いているファイルの相対パスと、右ペインの状態。 */
const openPath = ref<string | null>(null);
const view = ref<OpenState>({ kind: "none" });
/** 編集中の本文と、読んだときの本文（どちらも改行を LF に揃えた形。未保存の判定）。 */
const text = ref("");
const original = ref("");
const dirty = computed(() => view.value.kind === "text" && text.value !== original.value);
/** 保存が食い違いで止まったときの、いまのディスクの状態。 */
const conflict = ref<"changed" | "missing" | "appeared" | null>(null);
/** 「ファイルを追加」「名前を変える」の 1 行の入力。 */
const pathForm = ref<{ mode: "add" | "rename"; value: string } | null>(null);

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
const rows = computed(() => (files.value ? fileRows(files.value) : []));
const existingPaths = computed(() => files.value?.files.map((f) => f.path) ?? []);
/** 開いているのがルートの `SKILL.md` か（改名とごみ箱を出さない）。 */
const isRoot = computed(() => openPath.value !== null && isRootSkillMd(openPath.value));
const chars = computed(() => charCount(text.value));
const overLimit = computed(() => chars.value > SKILL_TOOL_MAX_CHARS);

/** このスキルを選んでいる個体（削除の確認に名前を出す）。 */
const users = computed(() =>
  selected.value === null
    ? []
    : state.agents.filter((a) => a.skills.includes(selected.value as string)).map((a) => a.name),
);

const assistOpen = ref(false);

/** 「AI で作成」。下書きの元はディスクの中身なので、未保存の編集を先に片付ける。 */
async function openAssist(): Promise<void> {
  if (selected.value === null || busy.value) return;
  if (!(await mayLeave())) return;
  text.value = original.value;
  pathForm.value = null;
  error.value = "";
  assistOpen.value = true;
}

/** パネルが書いた。一覧と検査の結果を取り直す（開いているファイルは閉じたときに読み直す）。 */
async function onAssistSaved(): Promise<void> {
  if (selected.value !== null) await refreshFiles(selected.value);
  await refreshAll();
}

async function closeAssist(): Promise<void> {
  assistOpen.value = false;
  const name = selected.value;
  if (name !== null) await loadFile(name, openPath.value ?? ROOT_SKILL_MD);
}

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

function resetFile(): void {
  openPath.value = null;
  view.value = { kind: "none" };
  text.value = original.value = "";
  conflict.value = null;
  pathForm.value = null;
  assistOpen.value = false;
}

/** 読んだ結果を右ペインへ入れる。本文は改行を LF に揃えてから持つ。 */
function applyContent(content: SkillFileContent): void {
  conflict.value = null;
  if (content.kind === "text") {
    text.value = original.value = normalizeNewlines(content.text);
    view.value = { kind: "text", stamp: content.stamp, hadCarriageReturn: hasCarriageReturn(content.text) };
  } else if (content.kind === "absent") {
    text.value = original.value = "";
    view.value = { kind: "text", stamp: null, hadCarriageReturn: false };
  } else {
    text.value = original.value = "";
    view.value = content.kind === "tooLarge" ? { kind: "tooLarge", bytes: content.bytes } : { kind: "notText" };
  }
}

async function refreshFiles(name: string): Promise<void> {
  try {
    const list = await ipc.listSkillFiles(name);
    if (selected.value === name) files.value = list;
  } catch (e) {
    if (selected.value !== name) return;
    files.value = null;
    error.value = formatError(ipc.toErrorPayload(e));
  }
}

/** ファイルを読んで開く。読めなければ理由を出し、一覧を取り直してルートの `SKILL.md` へ戻る。 */
async function loadFile(name: string, path: string): Promise<void> {
  openPath.value = path;
  view.value = { kind: "loading" };
  text.value = original.value = "";
  conflict.value = null;
  pathForm.value = null;
  assistOpen.value = false;
  try {
    const content = await ipc.readSkillFile(name, path);
    if (selected.value !== name || openPath.value !== path) return;
    if (content.kind === "absent" && !isRootSkillMd(path)) {
      // 一覧に出ていたのに消えていた。空のエディタでは開かない。
      error.value = t("skills.files.gone", { path });
      await refreshFiles(name);
      if (selected.value === name && openPath.value === path) await loadFile(name, ROOT_SKILL_MD);
      return;
    }
    applyContent(content);
  } catch (e) {
    if (selected.value !== name || openPath.value !== path) return;
    error.value = formatError(ipc.toErrorPayload(e));
    await refreshFiles(name);
    if (selected.value !== name || openPath.value !== path) return;
    if (isRootSkillMd(path)) view.value = { kind: "none" };
    else await loadFile(name, ROOT_SKILL_MD);
  }
}

/** スキルを選ぶ（`null` で何も選ばない）。一覧を取り、ルートの `SKILL.md` を開く。 */
async function showSkill(name: string | null): Promise<void> {
  selected.value = name;
  files.value = null;
  resetFile();
  if (name === null) return;
  await refreshFiles(name);
  if (selected.value === name) await loadFile(name, ROOT_SKILL_MD);
}

async function open(name: string): Promise<void> {
  if (name === selected.value) return;
  if (!(await mayLeave())) return;
  creating.value = false;
  error.value = "";
  await showSkill(name);
}

async function openFile(path: string): Promise<void> {
  const name = selected.value;
  if (name === null || path === openPath.value) return;
  if (!(await mayLeave())) return;
  error.value = "";
  await loadFile(name, path);
}

async function startCreate(): Promise<void> {
  if (!(await mayLeave())) return;
  await showSkill(null);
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
    await showSkill(name);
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
    await showSkill(imported);
  }
}

const canSave = computed(() => !busy.value && dirty.value && selected.value !== null && openPath.value !== null);

/**
 * 保存する。読んだときの指紋（無いはずなら「無い」）を添え、食い違っていればコアは書かずに返す。
 * `overwrite` は食い違いの確認で「上書きする」を選んだ後だけ。
 */
async function save(overwrite = false): Promise<void> {
  const name = selected.value;
  const path = openPath.value;
  const opened = view.value;
  if (busy.value || name === null || path === null || opened.kind !== "text") return;
  if (!overwrite && !dirty.value) return;
  const body = text.value;
  const expected = expectedOf(opened.stamp, overwrite);
  const result: { outcome: SkillFileWriteOutcome | null } = { outcome: null };
  const ok = await guard(async () => {
    const outcome = await ipc.writeSkillFile(name, path, body, expected);
    result.outcome = outcome;
    if (outcome.kind === "saved") {
      await refreshFiles(name);
      await refreshAll();
    }
  });
  const outcome = result.outcome;
  if (!ok || outcome === null) return;
  if (selected.value !== name || openPath.value !== path) return;
  if (outcome.kind === "saved") {
    original.value = body;
    view.value = { kind: "text", stamp: outcome.stamp, hadCarriageReturn: false };
    conflict.value = null;
  } else {
    conflict.value = outcome.now;
  }
}

function saveFromEditor(): void {
  if (canSave.value) void save();
}

/** 食い違いの確認の「読み直す」。編集中の本文は捨てる（押した人が選んだ）。 */
async function reloadAfterConflict(): Promise<void> {
  const name = selected.value;
  const path = openPath.value;
  if (name === null || path === null) return;
  error.value = "";
  await refreshFiles(name);
  await loadFile(name, path);
}

/** 「ファイルを追加」「名前を変える」の入力を出す。未保存なら先に確認し、通れば編集を捨てる。 */
async function startPathForm(mode: "add" | "rename"): Promise<void> {
  if (selected.value === null || busy.value) return;
  if (mode === "rename" && (openPath.value === null || isRoot.value)) return;
  if (!(await mayLeave())) return;
  text.value = original.value;
  error.value = "";
  pathForm.value = { mode, value: mode === "add" ? NEW_FILE_PREFIX : (openPath.value ?? "") };
}

const formProblem = computed(() =>
  pathForm.value === null ? null : pathProblem(pathForm.value.value, existingPaths.value),
);
const canSubmitPath = computed(() => !busy.value && pathForm.value !== null && formProblem.value === null);

async function submitPath(): Promise<void> {
  const name = selected.value;
  const form = pathForm.value;
  const from = openPath.value;
  if (!canSubmitPath.value || name === null || form === null) return;
  const to = form.value;
  const mode = form.mode;
  if (mode === "rename" && from === null) return;
  const ok = await guard(async () => {
    if (mode === "add") await ipc.createSkillFile(name, to);
    else await ipc.renameSkillFile(name, from as string, to);
    await refreshFiles(name);
  });
  if (!ok || selected.value !== name) return;
  pathForm.value = null;
  await loadFile(name, to);
}

async function trashFile(): Promise<void> {
  const name = selected.value;
  const path = openPath.value;
  if (name === null || path === null || isRootSkillMd(path) || busy.value) return;
  const ok = await askConfirm({
    title: t("skills.files.confirmTrashTitle", { path }),
    message: t("skills.files.confirmTrashBody"),
    confirmLabel: t("skills.files.trash"),
    danger: true,
  });
  if (!ok) return;
  const done = await guard(async () => {
    await ipc.deleteSkillFile(name, path);
    await refreshFiles(name);
  });
  if (done && selected.value === name) await loadFile(name, ROOT_SKILL_MD);
}

async function openFolder(): Promise<void> {
  if (current.value) await guard(() => openInOs(current.value!.path));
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
  if (done) await showSkill(null);
}

async function close(): Promise<void> {
  if (await mayLeave()) emit("close");
}

/**
 * 窓が前面に戻ったら一覧を取り直す（外のエディタやエクスプローラーで変えた分を拾う）。
 * 未保存でなければ開いているファイルも読み直す（指紋が同じなら何も変えない）。未保存なら触らない —
 * 食い違いは保存のときに出る。
 */
async function onWindowFocus(): Promise<void> {
  const name = selected.value;
  if (name === null || busy.value || creating.value || assistOpen.value) return;
  await refreshFiles(name);
  const path = openPath.value;
  const opened = view.value;
  if (selected.value !== name || path === null || opened.kind !== "text") return;
  if (dirty.value || pathForm.value !== null || conflict.value !== null) return;
  if (!isRootSkillMd(path) && !existingPaths.value.includes(path)) {
    await loadFile(name, ROOT_SKILL_MD);
    return;
  }
  try {
    const content = await ipc.readSkillFile(name, path);
    if (selected.value !== name || openPath.value !== path || dirty.value) return;
    if (content.kind === "text" && content.stamp === opened.stamp) return;
    if (content.kind === "absent" && (opened.stamp === null || !isRootSkillMd(path))) return;
    applyContent(content);
  } catch {
    // 読めなくなっていた。次に行を押すか保存したときに理由が出る。
  }
}
onMounted(() => window.addEventListener("focus", onWindowFocus));
onBeforeUnmount(() => window.removeEventListener("focus", onWindowFocus));

/** 出てきた入力にカーソルを置く（末尾へ。既定の値 `references/` の続きから打てる）。 */
const vFocus = {
  mounted(el: HTMLInputElement): void {
    el.focus();
    el.setSelectionRange(el.value.length, el.value.length);
  },
};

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
              <!-- 選んだスキルの中のファイル（Spec 85）。ルートの SKILL.md が先頭。 -->
              <ul
                v-if="entry.name === selected && files"
                class="mb-1 ml-2 border-l border-line pl-1"
                data-skill-files
              >
                <li v-for="row in rows" :key="row.path">
                  <button
                    class="flex w-full items-baseline gap-1 rounded px-1.5 py-0.5 text-left font-mono text-[10px]"
                    :class="row.path === openPath ? 'bg-surface-2 text-ink' : 'text-ink-dim hover:text-ink'"
                    :title="row.path"
                    @click="openFile(row.path)"
                  >
                    <span class="min-w-0 flex-1 truncate">
                      <span class="opacity-60">{{ row.dir }}</span>{{ row.base }}
                    </span>
                    <span v-if="row.missing" class="shrink-0 text-warn">{{ $t("skills.files.missing") }}</span>
                  </button>
                </li>
                <li v-if="files.truncated" class="px-1.5 py-0.5 text-[10px] text-warn">
                  {{ $t("skills.files.truncated") }}
                </li>
                <li v-if="files.skipped > 0" class="px-1.5 py-0.5 text-[10px] text-warn">
                  {{ $t("skills.files.skipped", { count: files.skipped }) }}
                </li>
              </ul>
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
            <div class="flex shrink-0 flex-wrap items-center gap-2 border-b border-line px-3 py-1.5">
              <span class="min-w-0 truncate font-mono text-ink" data-skill-open-path>
                {{ current.name }}/{{ openPath ?? ROOT_SKILL_MD }}
              </span>
              <span v-if="dirty" class="text-warn">{{ $t("editor.unsaved") }}</span>
              <span class="flex-1" />
              <button
                class="rounded border border-line px-2 py-0.5 text-ink-dim hover:border-accent hover:text-accent disabled:opacity-40"
                :disabled="busy"
                data-assist-open
                @click="openAssist"
              >
                {{ $t("assist.open") }}
              </button>
              <button
                class="rounded border border-line px-2 py-0.5 text-ink-dim hover:border-accent hover:text-accent disabled:opacity-40"
                :disabled="busy"
                data-skill-file-add
                @click="startPathForm('add')"
              >
                {{ $t("skills.files.add") }}
              </button>
              <template v-if="openPath !== null && !isRoot">
                <button
                  class="rounded border border-line px-2 py-0.5 text-ink-dim hover:border-accent hover:text-accent disabled:opacity-40"
                  :disabled="busy"
                  data-skill-file-rename
                  @click="startPathForm('rename')"
                >
                  {{ $t("skills.files.rename") }}
                </button>
                <button
                  class="rounded border border-line px-2 py-0.5 text-ink-dim hover:border-fail hover:text-fail disabled:opacity-40"
                  :disabled="busy"
                  data-skill-file-trash
                  @click="trashFile"
                >
                  {{ $t("skills.files.trash") }}
                </button>
              </template>
              <button
                class="rounded border border-line px-2 py-0.5 text-ink-dim hover:border-accent hover:text-accent"
                @click="openFolder"
              >
                {{ $t("skills.openFolder") }}
              </button>
              <button
                class="rounded border border-line px-2 py-0.5 text-ink-dim hover:border-fail hover:text-fail disabled:opacity-40"
                :disabled="busy"
                @click="remove"
              >
                {{ $t("skills.delete") }}
              </button>
            </div>

            <!-- 「ファイルを追加」「名前を変える」の入力。パスはスキルのフォルダからの相対（区切りは /）。 -->
            <form
              v-if="pathForm"
              class="shrink-0 border-b border-line bg-surface-0 px-3 py-2"
              data-skill-path-form
              @submit.prevent="submitPath"
              @keydown.esc.stop="pathForm = null"
            >
              <div class="flex items-center gap-2">
                <span class="shrink-0 text-ink-dim">
                  {{ pathForm.mode === "add" ? $t("skills.files.addLabel") : $t("skills.files.renameLabel") }}
                </span>
                <input
                  v-model="pathForm.value"
                  v-focus
                  class="min-w-0 flex-1 rounded border border-line bg-surface-1 px-2 py-1 font-mono outline-none focus:border-accent"
                  spellcheck="false"
                />
                <button type="button" class="rounded px-2 py-1 text-ink-dim hover:text-ink" @click="pathForm = null">
                  {{ $t("skills.cancel") }}
                </button>
                <button
                  type="submit"
                  class="rounded bg-accent px-3 py-1 font-medium text-surface-0 disabled:opacity-40"
                  :disabled="!canSubmitPath"
                >
                  {{ pathForm.mode === "add" ? $t("skills.create") : $t("skills.files.renameSubmit") }}
                </button>
              </div>
              <p class="mt-1" :class="formProblem ? 'text-warn' : 'text-ink-dim'">
                {{ formProblem ? $t(`skills.files.pathProblem.${formProblem}`) : $t("skills.files.pathHelp") }}
              </p>
            </form>

            <!-- 検査の結果。落ちたスキルは目録にも / にも出ない。スキル単位なので、どのファイルを開いていても出す。 -->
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

            <!-- 保存が食い違いで止まった。本文はそのまま持っている。 -->
            <div
              v-if="conflict"
              class="mx-3 mt-2 rounded border border-warn/60 bg-surface-0 p-2 text-warn"
              data-skill-conflict
            >
              <p>{{ $t(`skills.files.conflict.${conflict}`) }}</p>
              <div class="mt-1.5 flex gap-2">
                <button
                  class="rounded border border-line px-2 py-0.5 text-ink hover:border-accent hover:text-accent disabled:opacity-40"
                  :disabled="busy"
                  @click="reloadAfterConflict"
                >
                  {{ $t("skills.files.conflict.reload") }}
                </button>
                <button
                  class="rounded border border-line px-2 py-0.5 text-ink hover:border-fail hover:text-fail disabled:opacity-40"
                  :disabled="busy"
                  @click="save(true)"
                >
                  {{ $t("skills.files.conflict.overwrite") }}
                </button>
                <button class="rounded px-2 py-0.5 text-ink-dim hover:text-ink" @click="conflict = null">
                  {{ $t("skills.files.conflict.keep") }}
                </button>
              </div>
            </div>

            <SkillAssistPanel
              v-if="assistOpen"
              :key="current.name"
              :skill="current.name"
              @saved="onAssistSaved"
              @close="closeAssist"
            />

            <div class="min-h-0 flex-1 p-3">
              <p v-if="view.kind === 'loading'" class="text-ink-dim">{{ $t("editor.loading") }}</p>
              <CodeEditor
                v-else-if="view.kind === 'text'"
                :key="`${current.name}/${openPath}`"
                v-model="text"
                class="h-full"
                :language="languageOf(openPath ?? ROOT_SKILL_MD)"
                @save="saveFromEditor"
              />
              <p v-else-if="view.kind === 'tooLarge'" class="text-ink-dim" data-skill-file-unopenable>
                {{
                  $t("skills.files.tooLarge", {
                    size: formatBytes(view.bytes),
                    max: formatBytes(SKILL_FILE_MAX_BYTES),
                  })
                }}
              </p>
              <p v-else-if="view.kind === 'notText'" class="text-ink-dim" data-skill-file-unopenable>
                {{ $t("skills.files.notText") }}
              </p>
            </div>
            <div
              v-if="view.kind === 'text'"
              class="flex shrink-0 items-center gap-2 border-t border-line px-3 py-2"
            >
              <span
                class="min-w-0 flex-1 text-[10px]"
                :class="overLimit ? 'text-warn' : 'text-ink-dim'"
                data-skill-chars
              >
                {{ $t("skills.files.chars", { count: chars.toLocaleString("en-US") }) }}
                <template v-if="overLimit">
                  —
                  {{
                    $t(isRoot ? "skills.files.overLimitRoot" : "skills.files.overLimit", {
                      max: SKILL_TOOL_MAX_CHARS.toLocaleString("en-US"),
                    })
                  }}
                </template>
                <template v-if="view.hadCarriageReturn"> · {{ $t("skills.files.crlfNote") }}</template>
              </span>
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
                @click="save()"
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
