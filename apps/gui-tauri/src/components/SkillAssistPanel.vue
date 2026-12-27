<script setup lang="ts">
/**
 * スキルを複数ファイルで下書きするパネル（Spec 89 P2）。`SkillDialog` から開く。
 *
 * - 左でヒアリング、右に変更セット（ファイルごとの差分・選択）。会話は使い捨て
 * - **保存はここでする**（`Soul.md` と判断役のパネルは流し込むだけ）— 選んだファイルを既存の
 *   `write_skill_file` で書く。規則（順・食い違い・元に戻す）は `lib/skillDraft.ts`
 * - 下書きの集合はこの部品が持ち、頼むたびにコアへ送り返す。**`appended` の中身は読まない**（Spec 63 D3）
 * - 開いている間、後ろのエディタは覆いの下にある（呼ぶ側が未保存の編集を先に片付ける）
 */
import { computed, nextTick, onBeforeUnmount, ref, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";

import { askConfirm } from "../composables/useConfirm";
import { useOrchestrator } from "../composables/useOrchestrator";
import { codePoints, draftDelta, pickTemplate, readRemembered, templateChoices, writeRemembered } from "../lib/assist";
import { formatError } from "../lib/errorText";
import * as ipc from "../lib/ipc";
import {
  type DraftIo,
  type SaveResult,
  type UndoEntry,
  diffRows,
  displayOrder,
  isStale,
  leftBehind,
  nextSelection,
  rebase,
  saveDraft,
  undoSave,
  writtenPaths,
} from "../lib/skillDraft";
import type { AssistMessage, AssistReply, DraftFile, ErrorPayload, SkillFileContent } from "../types";

const props = defineProps<{ skill: string }>();
const emit = defineEmits<{
  /** ディスクへ書いた（保存・元に戻す）。呼んだ側が一覧を取り直す。 */
  (e: "saved"): void;
  (e: "close"): void;
}>();

const { t } = useI18n();
const { state } = useOrchestrator();

function storage(): Storage | null {
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

const choices = computed(() => templateChoices(state.templates));
const templateId = ref(pickTemplate(state.templates, readRemembered(storage())));

function selectTemplate(id: string): void {
  templateId.value = id;
  writeRemembered(storage(), id);
}

// ---- ヒアリング ----

/** コアへ送り返す履歴（不透明。中身を読まない）。 */
const history = shallowRef<AssistMessage[]>([]);
const transcript = ref<{ from: "user" | "generator"; text: string }[]>([]);
const input = ref("");
const busy = ref(false);
const cancelling = ref(false);
const error = ref<ErrorPayload | null>(null);
/** 閉じた後に返ってきた結果を捨てるための番号。 */
let seq = 0;

type SkillDraft = Extract<AssistReply, { type: "skillDraft" }>;

/** 下書きの集合。頼むたびに全部送り返す。 */
const files = shallowRef<DraftFile[]>([]);
/** 直前の下書きの検査の結果。集合を保存した後も、残りがある間は出す。 */
const verdict = shallowRef<Pick<SkillDraft, "end" | "problems" | "warnings" | "notes"> | null>(null);
const selected = ref<Set<string>>(new Set());
const openPath = ref<string | null>(null);
/** 差分の元 = ディスクの今の中身。 */
const disk = ref<Map<string, SkillFileContent>>(new Map());

const saving = ref(false);
const results = shallowRef<Map<string, SaveResult>>(new Map());
const undo = shallowRef<UndoEntry[]>([]);
const notice = ref("");

const idle = computed(() => !busy.value && !saving.value);
const canSend = computed(() => idle.value && templateId.value !== null && input.value.trim() !== "");
const canForce = computed(() => idle.value && templateId.value !== null);

const progress = computed(() =>
  busy.value && state.assistProgress?.skill === props.skill ? state.assistProgress : null,
);

const conversation = ref<HTMLElement | null>(null);
watch([() => transcript.value.length, () => progress.value?.written.length, busy], async () => {
  await nextTick();
  if (conversation.value) conversation.value.scrollTop = conversation.value.scrollHeight;
});

async function send(forceDraft: boolean): Promise<void> {
  if (templateId.value === null || !idle.value) return;
  const text = input.value.trim();
  if (!forceDraft && text === "") return;
  busy.value = true;
  cancelling.value = false;
  error.value = null;
  const mine = ++seq;
  transcript.value.push({ from: "user", text: forceDraft ? t("assist.forceDraftSent") : text });
  try {
    const reply = await ipc.assistDraft({
      target: { kind: "skill", id: props.skill },
      templateId: templateId.value,
      history: history.value,
      input: forceDraft ? text || null : text,
      forceDraft,
      // 空 = コアがディスクの SKILL.md を読む（開く前に未保存の編集は片付いている）。
      current: "",
      files: files.value,
    });
    if (mine !== seq) return;
    // **中身を解釈せず逐語で足す**（Spec 63 D3）。
    history.value = [...history.value, ...reply.appended];
    input.value = "";
    if (reply.type === "question") transcript.value.push({ from: "generator", text: reply.text });
    else if (reply.type === "skillDraft") await receive(reply);
  } catch (err) {
    if (mine !== seq) return;
    // 送れなかった発話は会話から外す（コアの履歴にも入っていない）。
    transcript.value.pop();
    error.value = ipc.toErrorPayload(err);
  } finally {
    if (mine === seq) busy.value = false;
  }
}

async function receive(reply: SkillDraft): Promise<void> {
  const written = writtenPaths(files.value, reply.files);
  selected.value = nextSelection(files.value, selected.value, reply.files);
  files.value = reply.files;
  verdict.value = reply;
  error.value = reply.error;
  // 前の保存の結果は、書き直した後の集合には当てはまらない。
  results.value = new Map();
  undo.value = [];
  notice.value = "";
  const summary = written.length > 0 ? t("skillAssist.wrote", { count: written.length }) : t("skillAssist.wroteNone");
  transcript.value.push({ from: "generator", text: [reply.text, summary].filter(Boolean).join("\n\n") });
  await readDisk(reply.files.map((f) => f.path));
  if (!files.value.some((f) => f.path === openPath.value) || !written.includes(openPath.value ?? "")) {
    openPath.value = displayOrder(files.value.filter((f) => written.includes(f.path)))[0]?.path ?? files.value[0]?.path ?? null;
  }
}

async function cancel(): Promise<void> {
  cancelling.value = true;
  try {
    await ipc.cancelAssistDraft(props.skill);
  } catch (err) {
    cancelling.value = false;
    error.value = ipc.toErrorPayload(err);
  }
}

function onKeydown(event: KeyboardEvent): void {
  if (event.isComposing) return;
  if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
    event.preventDefault();
    void send(false);
  }
}

// ---- 変更セット ----

const io: DraftIo = {
  read: (path) => ipc.readSkillFile(props.skill, path),
  write: (path, text, expected) => ipc.writeSkillFile(props.skill, path, text, expected),
  trash: (path) => ipc.deleteSkillFile(props.skill, path),
};

/** 差分の元を読む。読めなかったファイルは元を持たない（差分の代わりに全文を出す）。 */
async function readDisk(paths: string[]): Promise<void> {
  const next = new Map(disk.value);
  await Promise.all(
    paths.map(async (path) => {
      try {
        next.set(path, await io.read(path));
      } catch {
        next.delete(path);
      }
    }),
  );
  disk.value = next;
}

function diskText(path: string): string {
  const content = disk.value.get(path);
  return content?.kind === "text" ? content.text : "";
}

const rows = computed(() =>
  displayOrder(files.value).map((file) => {
    const delta = draftDelta(diskText(file.path), file.content);
    return {
      file,
      isNew: file.base === null,
      stale: isStale(file, disk.value.get(file.path)),
      added: delta.added,
      removed: delta.removed,
      result: results.value.get(file.path) ?? null,
    };
  }),
);
const open = computed(() => rows.value.find((row) => row.file.path === openPath.value) ?? null);
const diff = computed(() => (open.value ? diffRows(diskText(open.value.file.path), open.value.file.content) : []));
const behind = computed(() => leftBehind(files.value, selected.value));
const canSave = computed(() => idle.value && files.value.some((f) => selected.value.has(f.path)));

function toggle(path: string): void {
  const next = new Set(selected.value);
  if (!next.delete(path)) next.add(path);
  selected.value = next;
}

function resultText(result: SaveResult): string {
  switch (result.kind) {
    case "saved":
      return "";
    case "conflict":
      return t(`skills.files.conflict.${result.now}`);
    case "held":
      return t("skillAssist.held");
    case "failed":
      return formatError(ipc.toErrorPayload(result.error));
  }
}

async function save(): Promise<void> {
  if (!canSave.value) return;
  saving.value = true;
  notice.value = "";
  try {
    const report = await saveDraft(files.value, selected.value, io);
    const done = report.undo.map((entry) => entry.file.path);
    // 保存した分は集合から外す（残すと、次に頼んだとき「新しいファイル」のまま送ってしまう）。
    files.value = files.value.filter((f) => !done.includes(f.path));
    results.value = report.results;
    if (done.length > 0) {
      // 分けて保存しても全部戻せるよう、次の下書きが来るまでためる。
      undo.value = [...undo.value, ...report.undo];
      emit("saved");
    }
    notice.value = t("skillAssist.saved", { count: done.length });
    await readDisk(files.value.map((f) => f.path));
    if (!files.value.some((f) => f.path === openPath.value)) openPath.value = displayOrder(files.value)[0]?.path ?? null;
  } finally {
    saving.value = false;
  }
}

async function undoLast(): Promise<void> {
  if (!idle.value || undo.value.length === 0) return;
  saving.value = true;
  try {
    const { restored, left } = await undoSave(undo.value, io);
    undo.value = [];
    results.value = new Map();
    // 戻した分は下書きに返す（もう一度保存できる）。
    const back = new Set(restored.map((f) => f.path));
    files.value = [...files.value.filter((f) => !back.has(f.path)), ...restored];
    selected.value = new Set([...selected.value, ...back]);
    notice.value =
      left.length > 0
        ? t("skillAssist.undoneLeft", { paths: left.join(", ") })
        : t("skillAssist.undone", { count: restored.length });
    emit("saved");
    await readDisk(files.value.map((f) => f.path));
    openPath.value ??= displayOrder(files.value)[0]?.path ?? null;
  } finally {
    saving.value = false;
  }
}

/** ディスクの今の中身と比べ直す。差分を見直したうえで保存できるようになる。 */
async function compareAgain(file: DraftFile): Promise<void> {
  if (!idle.value) return;
  await readDisk([file.path]);
  const now = disk.value.get(file.path);
  const next = now ? rebase(file, now) : null;
  if (next === null) return;
  files.value = files.value.map((f) => (f.path === file.path ? next : f));
  results.value = new Map([...results.value].filter(([path]) => path !== file.path));
}

async function requestClose(): Promise<void> {
  if (saving.value) return;
  if (
    (transcript.value.length > 0 || files.value.length > 0) &&
    !(await askConfirm({
      title: t("assist.closeConfirmTitle"),
      message:
        files.value.length > 0
          ? t("skillAssist.closeWithFiles", { count: files.value.length })
          : t("skillAssist.closeMessage"),
      confirmLabel: t("assist.closeConfirm"),
      cancelLabel: t("assist.keep"),
      danger: files.value.length > 0,
    }))
  ) {
    return;
  }
  emit("close");
}

// 閉じたら（外されたら）結果を捨て、走っている下書きを止める。
onBeforeUnmount(() => {
  seq += 1;
  if (busy.value) void ipc.cancelAssistDraft(props.skill).catch(() => undefined);
});
</script>

<template>
  <div
    class="fixed inset-0 z-50 flex items-center justify-center bg-scrim"
    data-skill-assist-panel
    @click.self="requestClose"
  >
    <div
      class="flex h-[760px] max-h-[92vh] w-[1240px] max-w-[96vw] flex-col overflow-hidden rounded-lg border border-line bg-surface-1 text-xs shadow-2xl"
    >
      <header class="flex shrink-0 items-center gap-2 border-b border-line px-3 py-2.5">
        <span class="font-semibold">{{ t("assist.title.skill") }}</span>
        <span class="min-w-0 truncate font-mono text-ink-dim">{{ skill }}</span>
        <label class="ml-auto flex shrink-0 items-center gap-1.5 text-[11px] text-ink-dim">
          {{ t("assist.templateLabel") }}
          <select
            class="rounded border border-line bg-surface-0 px-1.5 py-0.5 text-[11px] text-ink outline-none focus:border-accent"
            :value="templateId ?? ''"
            :disabled="busy"
            @change="selectTemplate(($event.target as HTMLSelectElement).value)"
          >
            <option v-if="templateId === null" value="" disabled>{{ t("assist.noTemplate") }}</option>
            <option
              v-for="c in choices"
              :key="c.id"
              :value="c.id"
              :disabled="c.disabled"
              :title="c.disabled ? t('assist.templateNoTools') : c.model"
            >
              {{ c.disabled ? `${c.name}（${t("assist.templateNoToolsShort")}）` : c.name }}
            </option>
          </select>
        </label>
        <button class="px-1 text-ink-dim hover:text-ink" :aria-label="$t('common.close')" @click="requestClose">✕</button>
      </header>

      <p class="shrink-0 border-b border-line bg-surface-0 px-3 py-2 text-[11px] text-ink-dim">
        {{ t("skillAssist.description") }}
      </p>

      <div class="grid min-h-0 flex-1 grid-cols-[minmax(0,2fr)_minmax(0,3fr)]">
        <!-- 左: ヒアリング -->
        <section class="flex min-h-0 flex-col border-r border-line">
          <div ref="conversation" class="min-h-0 flex-1 space-y-2 overflow-y-auto p-3 text-[12px]">
            <p v-if="transcript.length === 0" class="text-[11px] text-ink-dim">{{ t("skillAssist.empty") }}</p>
            <div
              v-for="(entry, i) in transcript"
              :key="i"
              class="selectable whitespace-pre-wrap break-words rounded px-2 py-1.5"
              :class="entry.from === 'user' ? 'ml-6 bg-surface-2 text-ink' : 'mr-6 border border-line bg-surface-0 text-ink'"
            >
              <span class="mb-0.5 block text-[10px] text-ink-dim">
                {{ entry.from === "user" ? t("assist.you") : t("assist.generator") }}
              </span>{{ entry.text }}
            </div>
            <div v-if="busy" class="text-[11px] text-ink-dim" aria-live="polite" data-skill-assist-progress>
              <p>
                {{
                  cancelling
                    ? t("skillAssist.cancelling")
                    : progress && progress.written.length > 0
                      ? t("skillAssist.writing", { count: progress.written.length, round: progress.round })
                      : t("assist.thinking")
                }}
              </p>
              <ul v-if="progress" class="mt-1 space-y-0.5 pl-3 font-mono text-[10px]">
                <li v-for="path in progress.written" :key="path" class="truncate">
                  <span class="text-run">✓</span> {{ path }}
                </li>
              </ul>
            </div>
          </div>
          <p v-if="error" class="selectable shrink-0 border-t border-line px-3 py-1.5 text-[11px] text-fail">
            {{ formatError(error) }}
          </p>
          <div class="shrink-0 border-t border-line p-2">
            <textarea
              v-model="input"
              rows="3"
              class="w-full resize-none rounded border border-line bg-surface-0 px-2 py-1.5 text-[12px] outline-none focus:border-accent"
              :placeholder="t('assist.placeholder.skill')"
              :disabled="busy"
              @keydown="onKeydown"
            />
            <p class="mt-1 text-[10px] text-ink-dim">{{ t("skillAssist.sendNote") }}</p>
            <div class="mt-1.5 flex items-center justify-end gap-2">
              <button
                v-if="busy"
                class="shrink-0 whitespace-nowrap rounded border border-line px-2 py-1 text-[11px] hover:border-fail hover:text-fail disabled:opacity-40"
                :disabled="cancelling"
                data-skill-assist-cancel
                @click="cancel"
              >
                {{ t("skillAssist.cancel") }}
              </button>
              <button
                class="shrink-0 whitespace-nowrap rounded border border-line px-2 py-1 text-[11px] hover:border-accent hover:text-accent disabled:opacity-40"
                :disabled="!canForce"
                data-assist-force
                @click="send(true)"
              >
                {{ t("assist.forceDraft") }}
              </button>
              <button
                class="shrink-0 whitespace-nowrap rounded bg-accent px-3 py-1 text-[11px] font-medium text-surface-0 disabled:opacity-40"
                :disabled="!canSend"
                @click="send(false)"
              >
                {{ busy ? t("assist.sending") : t("assist.send") }}
              </button>
            </div>
          </div>
        </section>

        <!-- 右: 変更セット -->
        <section class="flex min-h-0 flex-col" data-skill-assist-set>
          <p v-if="files.length === 0" class="flex-1 p-3 text-[11px] text-ink-dim">{{ t("skillAssist.noFiles") }}</p>
          <template v-else>
            <ul class="max-h-[34%] shrink-0 overflow-y-auto border-b border-line p-1.5 text-[11px]">
              <li v-for="row in rows" :key="row.file.path">
                <div class="flex items-center gap-2 rounded px-1.5 py-1" :class="row.file.path === openPath ? 'bg-surface-2' : ''">
                  <input
                    type="checkbox"
                    class="shrink-0 accent-accent"
                    :checked="selected.has(row.file.path)"
                    :disabled="!idle"
                    :aria-label="t('skillAssist.choose', { path: row.file.path })"
                    @change="toggle(row.file.path)"
                  />
                  <button class="flex min-w-0 flex-1 items-center gap-2 text-left" @click="openPath = row.file.path">
                    <span class="min-w-0 flex-1 truncate font-mono text-ink" :title="row.file.path">{{ row.file.path }}</span>
                    <span class="shrink-0 text-[10px] text-ink-dim">
                      {{ row.isNew ? t("skillAssist.isNew") : t("skillAssist.isChanged") }}
                    </span>
                    <span class="shrink-0 text-[10px] tabular-nums">
                      <span class="text-run">+{{ row.added }}</span> <span class="text-fail">−{{ row.removed }}</span>
                    </span>
                  </button>
                </div>
                <div
                  v-if="row.stale || (row.result && row.result.kind !== 'saved')"
                  class="ml-6 flex flex-wrap items-center gap-2 px-1.5 pb-1 text-warn"
                  data-skill-assist-stale
                >
                  <span>{{ row.result ? resultText(row.result) : t("skillAssist.stale") }}</span>
                  <button
                    v-if="row.stale"
                    class="rounded border border-line px-1.5 py-0.5 text-[10px] text-ink hover:border-accent hover:text-accent disabled:opacity-40"
                    :disabled="!idle"
                    @click="compareAgain(row.file)"
                  >
                    {{ t("skillAssist.compareAgain") }}
                  </button>
                </div>
              </li>
            </ul>

            <div v-if="verdict" class="max-h-[30%] shrink-0 space-y-1 overflow-y-auto px-3 pt-2 text-[11px]" data-skill-assist-verdict>
              <p v-if="verdict.end !== 'checked'" class="text-warn">{{ t(`skillAssist.end.${verdict.end}`) }}</p>
              <p v-else-if="verdict.problems.length === 0" class="text-run">{{ t("skillAssist.passed") }}</p>
              <div v-else class="text-fail">
                {{ t("skillAssist.problems") }}
                <ul class="list-disc pl-5">
                  <li v-for="problem in verdict.problems" :key="problem" class="selectable">{{ problem }}</li>
                </ul>
              </div>
              <p v-for="w in verdict.warnings" :key="`${w.kind}/${w.path}`" class="text-warn">
                {{
                  w.kind === "tooLong"
                    ? t("skillAssist.warn.tooLong", { path: w.path, chars: w.chars.toLocaleString("en-US") })
                    : t("skillAssist.warn.unreferenced", { path: w.path })
                }}
              </p>
              <p v-if="verdict.notes" class="selectable whitespace-pre-wrap rounded border border-line bg-surface-0 p-2 text-ink">
                <span class="mb-0.5 block text-ink-dim">{{ t("assist.notes") }}</span>{{ verdict.notes }}
              </p>
            </div>

            <div class="min-h-0 flex-1 overflow-auto p-3">
              <template v-if="open">
                <p class="mb-1 flex items-baseline gap-2 text-[10px] text-ink-dim">
                  <span class="font-mono">{{ open.file.path }}</span>
                  <span>{{ t("skills.files.chars", { count: codePoints(open.file.content).toLocaleString("en-US") }) }}</span>
                </p>
                <p v-if="diff.length === 0" class="text-[11px] text-ink-dim">{{ t("skillAssist.noDiff") }}</p>
                <div
                  v-else
                  class="selectable overflow-hidden rounded border border-line/50 bg-surface-0 font-mono text-[12px] leading-relaxed"
                  data-skill-assist-diff
                >
                  <div
                    v-for="(row, i) in diff"
                    :key="i"
                    class="flex whitespace-pre-wrap break-words px-2"
                    :class="{ 'bg-run/15': row.kind === 'add', 'bg-fail/15': row.kind === 'remove', 'text-ink-dim': row.kind !== 'add' }"
                  >
                    <template v-if="row.kind === 'gap'">{{ t("skillAssist.gap", { count: row.count }) }}</template>
                    <template v-else>
                      <span class="w-4 shrink-0 select-none">{{ row.kind === "add" ? "+" : row.kind === "remove" ? "−" : "" }}</span>
                      <span class="min-w-0 flex-1">{{ row.text }}</span>
                    </template>
                  </div>
                </div>
              </template>
            </div>
          </template>

          <div class="shrink-0 border-t border-line px-3 py-2">
            <p v-if="behind.length > 0" class="mb-1.5 text-[11px] text-warn" data-skill-assist-behind>
              {{ t("skillAssist.leftBehind", { paths: behind.join(", ") }) }}
            </p>
            <div class="flex items-center gap-2">
              <span class="min-w-0 flex-1 text-[10px] text-ink-dim" aria-live="polite">
                {{ notice || t("skillAssist.saveNote") }}
              </span>
              <button
                v-if="undo.length > 0"
                class="shrink-0 rounded px-2 py-1 text-[11px] text-ink-dim hover:text-ink disabled:opacity-40"
                :disabled="!idle"
                data-skill-assist-undo
                @click="undoLast"
              >
                {{ t("skillAssist.undo") }}
              </button>
              <button
                class="shrink-0 rounded bg-accent px-3 py-1 text-[11px] font-medium text-surface-0 disabled:opacity-40"
                :disabled="!canSave"
                data-skill-assist-save
                @click="save"
              >
                {{ saving ? t("editor.saving") : t("skillAssist.save", { count: files.filter((f) => selected.has(f.path)).length }) }}
              </button>
            </div>
          </div>
        </section>
      </div>
    </div>
  </div>
</template>
