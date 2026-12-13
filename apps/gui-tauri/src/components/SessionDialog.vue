<script setup lang="ts">
/**
 * 会話（セッション）の一覧ダイアログ。会話ペインの「会話一覧」から開く（Spec 12・Spec 79）。
 *
 * **2 ペイン**（Spec 79 D1）: 左 = 一覧（系譜・日付の見出し・絞り込み）、右 = 選んだ会話
 * （表題と改名・顔ぶれ・系譜・末尾の発話・操作）。左の行のクリックは**選ぶだけ**で、開くのは右の
 * 「開く」か行のダブルクリック — 確かめるために選んだだけの操作で会話ペインを切り替えない。
 *
 * 新規チャットは会話ペインのボタンが担うので、ここには置かない（同じ操作の入口を 2 つ作らない）。
 *
 * **処理中でも開ける・分岐できる**（Spec 75 D11）。消せないのは処理の残っている会話だけで、
 * その印は `list_busy_sessions`（コアの削除の拒否と同じ表）**だけ**から作る。`typingSession` からは
 * 作らない（受信箱で待つ依頼や確認待ちの計画を数えないので、印が無いのに断られる）。
 * 取り直しは一覧が開いている間だけ（`lib/sessionBusy.ts`）。
 */
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from "vue";
import { dialogSizeClass } from "../lib/dialogSize";
import DialogSizeButton from "./DialogSizeButton.vue";
import { useI18n } from "vue-i18n";

import { askConfirm } from "../composables/useConfirm";
import { useOrchestrator } from "../composables/useOrchestrator";
import { avatarHue, avatarInitial } from "../lib/avatar";
import { startBusyPolling, type BusyPoller } from "../lib/sessionBusy";
import { avatarSlice, buildSessionList, lineageOf, previewTarget } from "../lib/sessionList";
import type { AgentId, AgentMessage, Endpoint, ForkPoint, SessionSummary } from "../types";

const emit = defineEmits<{
  (e: "close"): void;
  /**
   * 分岐したので、選んだ依頼を入力欄へ差し戻してほしい。
   *
   * 依頼そのものは複製先に残していない（残すと返事の付かない依頼が宙に浮く）。
   * 書き換えて送るところまでが分岐の操作なので、文面は入力欄に置く。
   */
  (e: "prefill", payload: { text: string; to: string | null }): void;
}>();

const { t } = useI18n();
const orchestrator = useOrchestrator();
const { state } = orchestrator;

const loading = ref(true);
const busy = ref(false);
const query = ref("");

/** 選んでいる会話。 */
const selectedId = ref<string | null>(null);

/** 処理の残っている会話（コアの `list_busy_sessions` の写し）。 */
const busyIds = ref<Set<string>>(new Set());
let poller: BusyPoller | null = null;

/** 選んだ会話の末尾の発話。`null` = 読み込み中か読めなかった。 */
const preview = ref<AgentMessage[] | null>(null);
const previewFailed = ref(false);

/** 分岐点を選んでいる最中か（右ペインの下半分が分岐点の一覧に替わる。Spec 79 D7）。 */
const forking = ref(false);
const forkPoints = ref<ForkPoint[]>([]);

/** 改名の欄。`null` なら編集していない。 */
const renameDraft = ref<string | null>(null);
const renameInput = ref<HTMLInputElement | null>(null);

const sessions = computed(() => state.sessions);

function nameOf(id: AgentId): string {
  return state.agents.find((a) => a.id === id)?.name ?? id;
}

const groups = computed(() =>
  buildSessionList(sessions.value, { now: Date.now(), query: query.value, nameOf }),
);

const selected = computed<SessionSummary | null>(
  () => sessions.value.find((s) => s.id === selectedId.value) ?? null,
);

const lineage = computed(() => (selected.value ? lineageOf(sessions.value, selected.value) : null));

onMounted(async () => {
  poller = startBusyPolling(
    () => orchestrator.busySessions(),
    (ids) => {
      busyIds.value = ids;
    },
  );
  await orchestrator.refreshSessions();
  loading.value = false;
  // 開いた直後は表示中の会話を選ぶ（無ければ一覧の先頭）。
  const first = groups.value[0]?.rows[0]?.session.id ?? null;
  selectedId.value = sessions.value.some((s) => s.id === state.currentSessionId)
    ? state.currentSessionId
    : first;
});

onUnmounted(() => {
  poller?.stop();
  poller = null;
});

// 選び直したら、分岐と改名をやめてプレビューを読み直す。表示中の会話へ発話が書かれて
// `updatedAt` が動いたときも読み直す。古い応答は捨てる。
watch(
  () => [selectedId.value, selected.value?.meta.updatedAt] as const,
  async ([id], previous) => {
    if (!previous || previous[0] !== id) {
      forking.value = false;
      renameDraft.value = null;
    }
    // 一覧に居ない会話（消した直後で、選択の付け替えがまだ）は読みに行かない。
    const target = previewTarget(id, sessions.value);
    if (!target) {
      preview.value = null;
      previewFailed.value = false;
      return;
    }
    if (!previous || previous[0] !== id) preview.value = null;
    previewFailed.value = false;
    const messages = await orchestrator.sessionPreview(target);
    if (selectedId.value !== id) return;
    preview.value = messages;
    previewFailed.value = messages === null;
  },
);

/** 一覧に出す時刻。日付をまたぐ判断が要るので日付ごと出す。 */
function stamp(ms: number): string {
  return new Date(ms).toLocaleString("ja-JP", {
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
}

function titleOf(session: SessionSummary): string {
  // 表題は最初の依頼（利用者・予定・外部クライアント）から採るので、依頼の無い会話は空になる。
  return session.meta.title || t("session.untitled", { id: session.id.slice(-8) });
}

function countLabel(session: SessionSummary): string {
  const count = session.meta.messageCount;
  return count === undefined
    ? t("session.messageCountUnknown")
    : t("session.messageCount", { count });
}

/** 送り手の表示名（会話ペインと同じ規則）。 */
function senderName(endpoint: Endpoint): string {
  switch (endpoint.kind) {
    case "user":
      return state.userName ?? t("chat.you");
    case "system":
      return "Fuseforks";
    case "agent":
      return nameOf(endpoint.id);
    case "external":
      return state.externalName ?? endpoint.client;
  }
}

function senderIcon(endpoint: Endpoint): string | null {
  switch (endpoint.kind) {
    case "user":
      return state.userIcon;
    case "agent":
      return state.icons[endpoint.id] ?? null;
    case "external":
      return state.externalIcon;
    default:
      return null;
  }
}

function isBusy(sessionId: string): boolean {
  return busyIds.value.has(sessionId);
}

function select(sessionId: string): void {
  selectedId.value = sessionId;
}

async function open(sessionId: string): Promise<void> {
  if (busy.value || sessionId === state.currentSessionId) return;
  busy.value = true;
  const ok = await orchestrator.resumeSession(sessionId);
  busy.value = false;
  if (ok) emit("close");
}

async function beginFork(): Promise<void> {
  const session = selected.value;
  if (!session || busy.value) return;
  busy.value = true;
  const points = await orchestrator.forkPoints(session.id);
  busy.value = false;
  if (selectedId.value !== session.id) return;
  forkPoints.value = points;
  forking.value = true;
}

async function fork(point: ForkPoint): Promise<void> {
  const session = selected.value;
  if (!session || busy.value) return;
  busy.value = true;
  const ok = await orchestrator.forkSession(session.id, point.atSeq);
  busy.value = false;
  if (!ok) return;
  emit("prefill", { text: point.text, to: point.to ?? null });
  emit("close");
}

async function remove(session: SessionSummary): Promise<void> {
  if (busy.value || isBusy(session.id)) return;
  const ok = await askConfirm({
    title: t("session.deleteConfirmTitle", { title: titleOf(session) }),
    message: t("session.deleteConfirmMessage"),
    confirmLabel: t("session.deleteAction"),
    danger: true,
  });
  if (!ok) return;
  busy.value = true;
  const deleted = await orchestrator.deleteSession(session.id);
  busy.value = false;
  // 断られた（押した瞬間に処理が始まった）なら、印をすぐ取り直す。
  if (!deleted) await poller?.refresh();
  else if (selectedId.value === session.id) {
    selectedId.value = groups.value[0]?.rows[0]?.session.id ?? null;
  }
}

async function exportOne(sessionId: string): Promise<void> {
  if (busy.value) return;
  busy.value = true;
  await orchestrator.exportSession(sessionId);
  busy.value = false;
}

async function beginRename(): Promise<void> {
  if (!selected.value) return;
  renameDraft.value = selected.value.meta.title;
  await nextTick();
  renameInput.value?.select();
}

async function saveRename(): Promise<void> {
  const session = selected.value;
  if (!session || renameDraft.value === null || busy.value) return;
  busy.value = true;
  const ok = await orchestrator.renameSession(session.id, renameDraft.value);
  busy.value = false;
  // 断られた（長すぎる・改行）なら欄を残して直してもらう。理由は通知に出る。
  if (ok) renameDraft.value = null;
}

function onRenameKey(event: KeyboardEvent): void {
  if (event.isComposing) return;
  if (event.key === "Enter") {
    event.preventDefault();
    void saveRename();
  } else if (event.key === "Escape") {
    event.preventDefault();
    event.stopPropagation();
    renameDraft.value = null;
  }
}

/** 最大化しているか（見出しの `DialogSizeButton`）。開くたびに通常の大きさから始まる。 */
const maximized = ref(false);
</script>

<template>
  <!-- 会話ペインの根は container query のコンテナ（`container-type: inline-size`）で、その封じ込めが
       `fixed` の基準を作る。中に置くと覆いもダイアログも会話ペインの枠に閉じ込められ、880px が
       ペインより広いと切れる。`ImagePreview` と同じく body へ出す。 -->
  <Teleport to="body">
  <div
    class="fixed inset-0 z-40 flex items-center justify-center bg-scrim"
    @click.self="emit('close')"
  >
    <div
      class="flex flex-col overflow-hidden border border-line bg-surface-1 shadow-2xl"
      :class="dialogSizeClass('h-[600px] w-[880px]', maximized)"
    >
      <header class="flex shrink-0 items-center gap-2 border-b border-line px-3 py-2.5 text-xs">
        <h2 class="flex-1 font-semibold">{{ $t("session.title") }}</h2>
        <DialogSizeButton v-model="maximized" />
        <button class="px-1 text-ink-dim hover:text-ink" @click="emit('close')">✕</button>
      </header>

      <div class="flex min-h-0 flex-1">
        <!-- 左: 一覧 -->
        <section class="flex w-[320px] shrink-0 flex-col border-r border-line">
          <div class="shrink-0 border-b border-line p-2">
            <input
              v-model="query"
              type="text"
              class="w-full rounded border border-line bg-surface-0 px-2 py-1 text-[11px] outline-none focus:border-accent"
              :placeholder="$t('session.searchPlaceholder')"
            />
          </div>

          <div class="min-h-0 flex-1 overflow-y-auto p-2">
            <p v-if="loading" class="py-8 text-center text-[11px] text-ink-dim">
              {{ $t("session.loading") }}
            </p>
            <p
              v-else-if="!sessions.length"
              class="rounded border border-line bg-surface-0 p-3 text-[11px] text-ink-dim"
            >
              {{ $t("session.empty") }}
            </p>
            <p
              v-else-if="!groups.length"
              class="rounded border border-line bg-surface-0 p-3 text-[11px] text-ink-dim"
            >
              {{ $t("session.noMatch") }}
            </p>
            <template v-else>
              <div v-for="group in groups" :key="group.bucket" class="mb-2">
                <h3 class="px-1 pb-1 text-[10px] font-semibold text-ink-dim">
                  {{ $t(`session.bucket.${group.bucket}`) }}
                </h3>
                <ul class="space-y-0.5">
                  <li v-for="row in group.rows" :key="row.session.id">
                    <button
                      class="flex w-full flex-col gap-0.5 rounded border px-2 py-1.5 text-left text-[11px] transition"
                      :class="[
                        row.session.id === selectedId
                          ? 'border-accent bg-surface-0'
                          : 'border-transparent hover:bg-surface-0',
                        row.dimmed ? 'opacity-50' : '',
                      ]"
                      :style="{ paddingLeft: `${0.5 + row.depth * 0.9}rem` }"
                      :title="row.dimmed ? $t('session.dimmedTitle') : undefined"
                      data-session-row
                      @click="select(row.session.id)"
                      @dblclick="open(row.session.id)"
                    >
                      <span class="flex w-full items-center gap-1.5">
                        <span v-if="row.depth > 0" class="shrink-0 text-ink-dim" aria-hidden="true">↳</span>
                        <span class="min-w-0 flex-1 truncate font-semibold text-ink">
                          {{ titleOf(row.session) }}
                        </span>
                        <span
                          v-if="row.session.id === state.currentSessionId"
                          class="shrink-0 rounded border border-accent px-1 text-[9px] text-accent"
                        >
                          {{ $t("session.current") }}
                        </span>
                        <span
                          v-if="isBusy(row.session.id)"
                          class="shrink-0 rounded border border-warn px-1 text-[9px] text-warn"
                        >
                          {{ $t("session.busy") }}
                        </span>
                      </span>
                      <span class="flex w-full items-center gap-1.5 text-[10px] text-ink-dim">
                        <span class="flex shrink-0 items-center -space-x-1">
                          <template v-for="id in avatarSlice(row.session.meta.participants).shown" :key="id">
                            <img
                              v-if="state.icons[id]"
                              :src="state.icons[id]!"
                              alt=""
                              class="size-4 rounded-full object-cover ring-1 ring-surface-1"
                              :title="nameOf(id)"
                            />
                            <span
                              v-else
                              class="flex size-4 items-center justify-center rounded-full text-[8px] font-semibold text-surface-0 ring-1 ring-surface-1"
                              :style="{ backgroundColor: avatarHue(nameOf(id)) }"
                              :title="nameOf(id)"
                            >
                              {{ avatarInitial(nameOf(id)) }}
                            </span>
                          </template>
                        </span>
                        <span
                          v-if="avatarSlice(row.session.meta.participants).more"
                          class="shrink-0"
                        >
                          +{{ avatarSlice(row.session.meta.participants).more }}
                        </span>
                        <span class="ml-auto shrink-0 tabular-nums">{{ stamp(row.session.meta.updatedAt) }}</span>
                        <span class="shrink-0 tabular-nums">{{ countLabel(row.session) }}</span>
                      </span>
                    </button>
                  </li>
                </ul>
              </div>
            </template>
          </div>
        </section>

        <!-- 右: 選んだ会話 -->
        <section class="flex min-w-0 flex-1 flex-col">
          <p
            v-if="!selected"
            class="m-auto max-w-[280px] text-center text-[11px] text-ink-dim"
          >
            {{ $t("session.selectPrompt") }}
          </p>

          <template v-else>
            <div class="shrink-0 space-y-2 border-b border-line p-3 text-[11px]">
              <!-- 表題と改名 -->
              <div v-if="renameDraft === null" class="flex items-center gap-2">
                <h3 class="selectable min-w-0 flex-1 truncate text-sm font-semibold text-ink">
                  {{ titleOf(selected) }}
                </h3>
                <span
                  v-if="selected.id === state.currentSessionId"
                  class="shrink-0 rounded border border-accent px-1 text-[10px] text-accent"
                >
                  {{ $t("session.current") }}
                </span>
                <span
                  v-if="isBusy(selected.id)"
                  class="shrink-0 rounded border border-warn px-1 text-[10px] text-warn"
                >
                  {{ $t("session.busy") }}
                </span>
                <button
                  class="shrink-0 rounded border border-line px-1.5 py-0.5 text-[10px] text-ink-dim transition hover:border-accent hover:text-accent disabled:opacity-40"
                  :disabled="busy"
                  @click="beginRename"
                >
                  {{ $t("session.rename") }}
                </button>
              </div>
              <div v-else class="flex items-center gap-2">
                <input
                  ref="renameInput"
                  v-model="renameDraft"
                  type="text"
                  class="min-w-0 flex-1 rounded border border-accent bg-surface-0 px-2 py-1 text-[12px] outline-none"
                  :placeholder="$t('session.renamePlaceholder')"
                  @keydown="onRenameKey"
                />
                <button
                  class="shrink-0 rounded border border-accent px-1.5 py-0.5 text-[10px] text-accent disabled:opacity-40"
                  :disabled="busy"
                  @click="saveRename"
                >
                  {{ $t("session.renameSave") }}
                </button>
                <button
                  class="shrink-0 rounded border border-line px-1.5 py-0.5 text-[10px] text-ink-dim hover:text-ink"
                  @click="renameDraft = null"
                >
                  {{ $t("session.renameCancel") }}
                </button>
              </div>

              <!-- 顔ぶれ -->
              <div class="flex flex-wrap items-center gap-x-2 gap-y-1 text-ink-dim">
                <span class="shrink-0">{{ $t("session.participants") }}</span>
                <span v-if="selected.meta.participants === undefined">{{ $t("session.uncounted") }}</span>
                <span v-else-if="!selected.meta.participants.length">{{ $t("session.noParticipants") }}</span>
                <template v-else>
                <span
                  v-for="id in selected.meta.participants"
                  :key="id"
                  class="inline-flex items-center gap-1 text-ink"
                >
                  <img
                    v-if="state.icons[id]"
                    :src="state.icons[id]!"
                    alt=""
                    class="size-4 rounded-full object-cover"
                  />
                  <span
                    v-else
                    class="flex size-4 items-center justify-center rounded-full text-[8px] font-semibold text-surface-0"
                    :style="{ backgroundColor: avatarHue(nameOf(id)) }"
                  >
                    {{ avatarInitial(nameOf(id)) }}
                  </span>
                  {{ nameOf(id) }}
                </span>
                </template>
              </div>

              <!-- 時刻と発話数 -->
              <div class="flex flex-wrap gap-x-3 text-[10px] text-ink-dim tabular-nums">
                <span>{{ $t("session.updatedAt", { time: stamp(selected.meta.updatedAt) }) }}</span>
                <span>{{ $t("session.createdAt", { time: stamp(selected.meta.createdAt) }) }}</span>
                <span>{{ countLabel(selected) }}</span>
              </div>

              <!-- 系譜 -->
              <div
                v-if="lineage && (selected.meta.parentId || lineage.childCount)"
                class="flex flex-wrap gap-x-3 text-[10px] text-ink-dim"
              >
                <button
                  v-if="lineage.parent"
                  class="text-accent hover:underline"
                  @click="select(lineage.parent.id)"
                >
                  {{
                    $t("session.forkedFromParent", {
                      title: titleOf(lineage.parent),
                      seq: selected.meta.forkedAtSeq,
                    })
                  }}
                </button>
                <span v-else-if="lineage.parentMissing">
                  {{ $t("session.parentDeleted", { seq: selected.meta.forkedAtSeq }) }}
                </span>
                <span v-if="lineage.childCount">
                  {{ $t("session.childCount", { count: lineage.childCount }) }}
                </span>
              </div>
            </div>

            <!-- 下半分: 末尾の発話 / 分岐点の一覧 -->
            <div class="min-h-0 flex-1 overflow-y-auto p-3">
              <template v-if="forking">
                <div class="mb-2 flex items-center gap-2">
                  <h4 class="flex-1 text-[11px] font-semibold">{{ $t("session.forkTitle") }}</h4>
                  <button
                    class="rounded border border-line px-1.5 py-0.5 text-[10px] text-ink-dim hover:border-accent hover:text-accent"
                    @click="forking = false"
                  >
                    {{ $t("session.forkCancel") }}
                  </button>
                </div>
                <p class="mb-2 text-[11px] text-ink-dim">
                  {{ $t("session.forkNoticeBefore")
                  }}<strong class="text-ink">{{ $t("session.forkNoticeStrong") }}</strong
                  >{{ $t("session.forkNoticeAfter") }}
                </p>
                <p
                  v-if="!forkPoints.length"
                  class="rounded border border-line bg-surface-0 p-3 text-[11px] text-ink-dim"
                >
                  {{ $t("session.forkEmpty") }}
                </p>
                <ul v-else class="space-y-1.5">
                  <li v-for="point in forkPoints" :key="point.atSeq">
                    <button
                      class="flex w-full items-center gap-2 rounded border border-line bg-surface-0 p-2 text-left text-[11px] transition hover:border-accent disabled:opacity-40"
                      :disabled="busy"
                      :title="point.text"
                      @click="fork(point)"
                    >
                      <span class="shrink-0 tabular-nums text-ink-dim">{{ stamp(point.tsMs) }}</span>
                      <span v-if="point.to" class="shrink-0 text-ink-dim">
                        {{ $t("session.forkPointTo", { name: nameOf(point.to) }) }}
                      </span>
                      <span class="min-w-0 flex-1 truncate">{{ point.preview }}</span>
                      <span class="shrink-0 text-accent">{{ $t("session.forkPointAction") }}</span>
                    </button>
                  </li>
                </ul>
              </template>

              <template v-else>
                <h4 class="mb-2 text-[11px] font-semibold text-ink-dim">{{ $t("session.previewTitle") }}</h4>
                <p v-if="previewFailed" class="text-[11px] text-ink-dim">{{ $t("session.previewFailed") }}</p>
                <p v-else-if="preview === null" class="text-[11px] text-ink-dim">{{ $t("session.loading") }}</p>
                <p v-else-if="!preview.length" class="text-[11px] text-ink-dim">{{ $t("session.previewEmpty") }}</p>
                <ul v-else class="space-y-2">
                  <li v-for="message in preview" :key="message.id" class="flex gap-2 text-[11px]">
                    <img
                      v-if="senderIcon(message.from)"
                      :src="senderIcon(message.from)!"
                      alt=""
                      class="mt-0.5 size-5 shrink-0 rounded-full object-cover"
                    />
                    <span
                      v-else
                      class="mt-0.5 flex size-5 shrink-0 items-center justify-center rounded-full text-[9px] font-semibold text-surface-0"
                      :style="{ backgroundColor: avatarHue(senderName(message.from)) }"
                    >
                      {{ avatarInitial(senderName(message.from)) }}
                    </span>
                    <div class="min-w-0 flex-1">
                      <div class="flex items-center gap-2 text-[10px] text-ink-dim">
                        <span class="font-semibold text-ink">{{ senderName(message.from) }}</span>
                        <span class="tabular-nums">{{ stamp(message.tsMs) }}</span>
                      </div>
                      <p class="selectable line-clamp-3 whitespace-pre-wrap break-words">{{ message.content }}</p>
                    </div>
                  </li>
                </ul>
              </template>
            </div>

            <!-- 操作 -->
            <footer class="flex shrink-0 items-center gap-1.5 border-t border-line px-3 py-2 text-[11px]">
              <button
                class="rounded border border-accent px-2 py-0.5 text-accent transition hover:bg-accent hover:text-surface-0 disabled:opacity-40"
                :disabled="busy || selected.id === state.currentSessionId"
                :title="$t('session.openTitle')"
                @click="open(selected.id)"
              >
                {{ $t("session.open") }}
              </button>
              <button
                class="rounded border border-line px-2 py-0.5 transition hover:border-accent hover:text-accent disabled:opacity-40"
                :disabled="busy || forking"
                :title="$t('session.forkBtnTitle')"
                @click="beginFork"
              >
                {{ $t("session.fork") }}
              </button>
              <button
                class="rounded border border-line px-2 py-0.5 transition hover:border-accent hover:text-accent disabled:opacity-40"
                :disabled="busy"
                :title="$t('session.exportTitle')"
                @click="exportOne(selected.id)"
              >
                {{ $t("session.export") }}
              </button>
              <span class="min-w-0 flex-1 truncate px-1 text-[10px] text-ink-dim">
                {{ $t("session.openNote") }}
              </span>
              <button
                class="rounded border border-line px-2 py-0.5 text-fail transition hover:border-fail disabled:opacity-40"
                :disabled="busy || isBusy(selected.id)"
                :title="isBusy(selected.id) ? $t('session.deleteBusyTitle') : $t('session.deleteBtnTitle')"
                data-session-delete
                @click="remove(selected)"
              >
                {{ $t("session.delete") }}
              </button>
            </footer>
          </template>
        </section>
      </div>
    </div>
  </div>
  </Teleport>
</template>
