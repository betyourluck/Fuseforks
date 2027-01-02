<script setup lang="ts">
/**
 * 目標（Spec 92）のタブ。スケジュールのダイアログの中で、予定の 2 ペインと同じ形で並ぶ。
 *
 * 目標 = 目的の文・担当・累計の天井・期限・完了の検査・メモを持つ、予定の入れ物。
 * 左が一覧 + 「新規作成」、右が選んだ目標の状態・提案・フォーム・メモ。
 *
 * **予定を書くのは人の操作だけ** — 担当が出した「次の 1 回」の提案は、ここで承認して初めて
 * 1 回きりの予定になる。提案の文と日時を見せてから押させる。
 *
 * 規則（フォームの往復・押せる操作・残り・気づくべきこと）は `lib/goals.ts` の純関数が持つ。
 * 一覧は共有状態 `state.goals`（タイトルバーのバッジと同じ源）。
 */
import { computed, reactive, ref, watch } from "vue";
import { useI18n } from "vue-i18n";

import * as ipc from "../lib/ipc";
import { formatError } from "../lib/errorText";
import AgentFilter from "./AgentFilter.vue";
import GoalSuggestionDetail from "./GoalSuggestionDetail.vue";
import { askConfirm } from "../composables/useConfirm";
import { useOrchestrator } from "../composables/useOrchestrator";
import { useUiSettings } from "../composables/useUiSettings";
import { countBy, onlyFor } from "../lib/agentFilter";
import { goalTree } from "../lib/scheduleTree";
import {
  MAX_MEMO_CHARS,
  doneCheckCommandLine,
  emptyGoalForm,
  goalActions,
  goalAttention,
  goalFormFromView,
  goalFormToDraft,
  goalFormValid,
  goalRemaining,
  goalStatusKey,
  isOpen,
  resumeHintKey,
} from "../lib/goals";
import {
  acceptFormValid,
  emptyFirstRun,
  FIRST_RUN_MINUTES,
  goalFormFromSuggestion,
  hasSameName,
  toEditedSuggestion,
} from "../lib/goalSuggestions";
import { goalCheckDisplay } from "../lib/scheduleProbe";
import type { GoalAction, GoalSuggestionView, GoalView, ScheduleView } from "../types";

const props = defineProps<{
  /** 予定の一覧（結び付いた予定を名指しするため。持ち主は親のダイアログ）。 */
  schedules: ScheduleView[];
  /** 一覧を絞っているサーヴァントの id（空文字 = すべて）。「予定」のタブと共有するので持ち主は親。 */
  filterAgent: string;
  /** 開いたときに「直して承認」の欄を出す目標の案（会話ペインの帯の「直す」。Spec 93）。 */
  editSuggestion?: string | null;
}>();
const emit = defineEmits<{
  /** 予定の側も変わりうる操作をした（提案の承認・目標の削除・担当の変更）。 */
  (e: "changed"): void;
  /** 結び付いた予定を「予定」のタブで開く。 */
  (e: "open-schedule", id: string): void;
  (e: "update:filterAgent", id: string): void;
}>();

const { t } = useI18n();
const orchestrator = useOrchestrator();
const { state } = orchestrator;

const goals = computed(() => state.goals);
/** 絞った後の目標（担当がその個体のもの）。 */
const shownGoals = computed(() => onlyFor(goals.value, props.filterAgent, (goal) => goal.owner));
/** 承認を待っている目標の案（Spec 93）。目標と同じ絞り込みを掛ける。 */
const suggestions = computed(() => state.goalSuggestions);
const shownSuggestions = computed(() =>
  onlyFor(suggestions.value, props.filterAgent, (one) => one.agentId),
);
const goalCounts = computed(() =>
  countBy([...goals.value.map((goal) => goal.owner), ...suggestions.value.map((one) => one.agentId)], (id) => id),
);
/** 絞り込んだ後の目標を、担当のサーヴァントごとに束ねたもの（並びは左の一覧と同じ。`lib/scheduleTree.ts`）。 */
const goalGroups = computed(() => goalTree(shownGoals.value, shownSuggestions.value, state.agents));
/** 利用者が畳んだ担当の束（id → 畳んでいるか）。保存しない。 */
const groupFolds = reactive<Record<string, boolean>>({});
const agents = computed(() => state.agents);
const busy = ref(false);
const error = ref("");

/** 右ペインの形。none = 何も選んでいない / new = 新規 / edit = 既存の編集 / suggestion = 案を読む / accept = 案を直して承認。 */
const panel = ref<"none" | "new" | "edit" | "suggestion" | "accept">("none");
const selectedId = ref<string | null>(null);
const form = reactive(emptyGoalForm());
const selected = computed(() => goals.value.find((goal) => goal.id === selectedId.value) ?? null);
const valid = computed(() => goalFormValid(form));

// ---- メモ ----------------------------------------------------------------------

/** 見ている（直している）案。**写しを持つ** — 直している間に置き換わっても、書きかけと元の案を消さない。 */
const opened = ref<GoalSuggestionView | null>(null);
const firstRun = reactive(emptyFirstRun());
/** 開いている案が、もう今の案ではない（置き換わったか、別の画面で決まった）。 */
const suggestionGone = computed(
  () => opened.value !== null && !suggestions.value.some((one) => one.id === opened.value!.id),
);
/** 置き換わった先の案（同じ個体の今の案）。 */
const newerSuggestion = computed(() =>
  suggestionGone.value ? (suggestions.value.find((one) => one.agentId === opened.value!.agentId) ?? null) : null,
);
const acceptValid = computed(() => acceptFormValid(form, firstRun));
const sameName = computed(() => panel.value === "accept" && hasSameName(form, goals.value));

/** メモの編集中の本文と、読んだときの本文（未保存かの判定に使う）。 */
const memoText = ref("");
const memoLoaded = ref("");
const memoDirty = computed(() => memoText.value !== memoLoaded.value);
/** 字数は code point で数える（コアの上限と同じ数え方）。 */
const memoChars = computed(() => Array.from(memoText.value).length);

async function loadMemo(id: string): Promise<void> {
  try {
    const text = await ipc.getGoalMemo(id);
    // 読んでいる間に別の目標へ移っていたら捨てる。
    if (selectedId.value !== id) return;
    memoText.value = text;
    memoLoaded.value = text;
  } catch (e) {
    // 読んでいる間に消えたか、別の目標へ移った。
    if (selectedId.value !== id) return;
    error.value = formatError(ipc.toErrorPayload(e));
  }
}

// 担当が追記するとメモの字数が変わる。**利用者が書きかけていない間だけ**読み直す（書きかけを上書きしない）。
watch(
  () => selected.value?.memoChars,
  (chars) => {
    // 目標が消えると字数も無くなる。消えた目標のメモは読みに行かない。
    if (chars === undefined) return;
    if (selectedId.value && !memoDirty.value) void loadMemo(selectedId.value);
  },
);

/** 提案を承認して作る予定を開いている会話に続けるかは、端末の設定（会話ペインの帯と同じ値）。 */
const { settings } = useUiSettings();

// 選んでいた目標が消えたら（削除・ファイルの差し替え）右ペインを畳む。
watch(selected, (goal) => {
  if (panel.value === "edit" && !goal) {
    panel.value = "none";
    selectedId.value = null;
  }
});

// 読んでいた案が無くなったら、同じ個体の新しい案へ移るか畳む。**直している途中（accept）では動かさない。**
watch(suggestionGone, (gone) => {
  if (!gone || panel.value !== "suggestion" || busy.value) return;
  if (newerSuggestion.value) selectSuggestion(newerSuggestion.value);
  else panel.value = "none";
});

// ---- 選択 ----------------------------------------------------------------------

function selectSuggestion(one: GoalSuggestionView): void {
  selectedId.value = null;
  opened.value = one;
  panel.value = "suggestion";
}

/** 案を作成欄に入れて開く（直して承認）。 */
function editSuggestionForm(one: GoalSuggestionView): void {
  const filled = goalFormFromSuggestion(one);
  selectedId.value = null;
  opened.value = one;
  Object.assign(form, filled.form);
  Object.assign(firstRun, filled.firstRun);
  panel.value = "accept";
}

// 会話ペインの帯の「直す」から開いたとき。
watch(
  () => props.editSuggestion,
  (id) => {
    const one = id ? suggestions.value.find((candidate) => candidate.id === id) : undefined;
    if (one) editSuggestionForm(one);
  },
  { immediate: true },
);

function startNew(): void {
  selectedId.value = null;
  panel.value = "new";
  // 絞り込み中は、その個体を担当に入れておく。変えられる。
  Object.assign(form, emptyGoalForm(), { owner: props.filterAgent });
  memoText.value = "";
  memoLoaded.value = "";
}

function select(goal: GoalView): void {
  // 絞り込みの外の目標を開くとき（別の担当で作った直後）は、絞り込みを外す。
  if (props.filterAgent && goal.owner !== props.filterAgent) emit("update:filterAgent", "");
  selectedId.value = goal.id;
  panel.value = "edit";
  Object.assign(form, goalFormFromView(goal));
  memoText.value = "";
  memoLoaded.value = "";
  void loadMemo(goal.id);
}

// ---- 操作 ----------------------------------------------------------------------

/** 操作 1 回の共通の枠（多重押しを止め、失敗を上の帯へ出し、一覧を取り直す）。 */
async function run(op: () => Promise<void>, touchesSchedules = false): Promise<boolean> {
  if (busy.value) return false;
  busy.value = true;
  error.value = "";
  try {
    await op();
    await orchestrator.refreshGoals();
    if (touchesSchedules) emit("changed");
    return true;
  } catch (e) {
    error.value = formatError(ipc.toErrorPayload(e));
    return false;
  } finally {
    busy.value = false;
  }
}

async function add(): Promise<void> {
  if (!valid.value) return;
  let createdId = "";
  const ok = await run(async () => {
    createdId = (await ipc.createGoal(goalFormToDraft(form))).id;
  });
  const created = ok ? goals.value.find((goal) => goal.id === createdId) : undefined;
  if (created) select(created);
}

async function save(): Promise<void> {
  const id = selectedId.value;
  if (!valid.value || !id) return;
  let moved = 0;
  const ok = await run(async () => {
    moved = (await ipc.updateGoal(id, goalFormToDraft(form))).movedSchedules;
  }, true);
  if (!ok) return;
  // 保存された形（トリム済みの欄）を流し込み直す。
  if (selected.value) Object.assign(form, goalFormFromView(selected.value));
  if (moved > 0) orchestrator.notify("info", t("goals.movedSchedules", { count: moved }));
}

async function act(goal: GoalView, action: GoalAction): Promise<void> {
  // 終わらせる操作は確認を挟む（結び付いた予定が発火しなくなる）。
  if (action === "achieve" || action === "stop") {
    const ok = await askConfirm({
      title: t(`goals.confirm.${action}Title`),
      message: t(`goals.confirm.${action}Message`, { title: goal.title }),
      confirmLabel: t(`goals.action.${action}`),
    });
    if (!ok) return;
  }
  await run(() => ipc.setGoalStatus(goal.id, action));
}

async function remove(goal: GoalView): Promise<void> {
  const ok = await askConfirm({
    title: t("goals.confirm.deleteTitle"),
    message: t("goals.confirm.deleteMessage", { title: goal.title, count: goal.boundSchedules }),
    confirmLabel: t("goals.delete"),
    danger: true,
  });
  if (!ok) return;
  let unbound = 0;
  const done = await run(async () => {
    unbound = await ipc.deleteGoal(goal.id);
  }, true);
  if (done && unbound > 0) orchestrator.notify("info", t("goals.unboundSchedules", { count: unbound }));
}

async function saveMemo(goal: GoalView): Promise<void> {
  const text = memoText.value;
  const ok = await run(() => ipc.setGoalMemo(goal.id, text));
  if (ok) memoLoaded.value = text;
}

/** 提案を承認する（ここで 1 回きりの予定になる）。日時と依頼文は画面に出ているものがそのまま使われる。 */
/** 案を承認する。`edit` が真なら作成欄の中身で作る。**承認しても何も発火しない** — 最初の 1 回は次の回の提案に入る。 */
async function acceptSuggestion(one: GoalSuggestionView, edit: boolean): Promise<void> {
  if (edit && !acceptValid.value) return;
  let createdId = "";
  const ok = await run(async () => {
    createdId = (await ipc.acceptGoalSuggestion(one.id, edit ? toEditedSuggestion(form, firstRun) : null)).id;
  });
  // 断られたときも取り直す（置き換わっていたら、今の案を見せる）。
  await orchestrator.refreshGoalSuggestions();
  if (!ok) return;
  opened.value = null;
  const created = goals.value.find((goal) => goal.id === createdId);
  if (created) select(created);
  else panel.value = "none";
}

async function dismissSuggestion(one: GoalSuggestionView): Promise<void> {
  const ok = await run(() => ipc.dismissGoalSuggestion(one.id));
  await orchestrator.refreshGoalSuggestions();
  if (!ok) return;
  opened.value = null;
  panel.value = "none";
}

/** 置き換わった後、書きかけをそのまま新しい目標の作成欄にする（最初の 1 回は持ち越さない）。 */
function keepAsNewGoal(): void {
  opened.value = null;
  panel.value = "new";
}

async function approveProposal(goal: GoalView): Promise<void> {
  await run(() => ipc.approveGoalProposal(goal.id, settings.proposalContinueSession), true);
}

async function rejectProposal(goal: GoalView): Promise<void> {
  await run(() => ipc.rejectGoalProposal(goal.id));
}

/** 完了の検査の実行を、この端末で承認する。**押す前にコマンド行の原文を出す**（予定の前判定と同じ）。 */
async function approveCheck(goal: GoalView): Promise<void> {
  const ok = await askConfirm({
    title: t("schedule.approveConfirmTitle"),
    message: t("schedule.approveConfirmMessage", { command: doneCheckCommandLine(goal) }),
    confirmLabel: t("schedule.approveAction"),
  });
  if (!ok) return;
  await run(() => ipc.approveGoalCheck(goal.id));
}

// ---- 表示 ----------------------------------------------------------------------

function agentLabel(id: string): string {
  const agent = state.agents.find((a) => a.id === id);
  return agent ? t("schedule.agentLabel", { id, name: agent.name }) : id;
}

/** 実効トークンの数。桁区切りは言語に追従させない（ログの数字と突き合わせる）。 */
function tokens(n: number): string {
  return Math.round(n).toLocaleString("en-US");
}

function dateTime(ms: number): string {
  return new Date(ms).toLocaleString("ja-JP", {
    year: "numeric",
    month: "numeric",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

/** 累計の 1 行（天井があれば「累計 / 天井（残り）」）。 */
function spentLabel(goal: GoalView): string {
  const remaining = goalRemaining(goal);
  if (goal.tokenCeiling == null || remaining === null) {
    return t("goals.spentNoCeiling", { spent: tokens(goal.spent) });
  }
  return t("goals.spent", {
    spent: tokens(goal.spent),
    ceiling: tokens(goal.tokenCeiling),
    remaining: tokens(remaining),
  });
}

function lastCheckLabel(goal: GoalView): string {
  const display = goalCheckDisplay(goal.lastCheck);
  if (!display) return t("goals.checkNeverRan");
  const reason = display.reason === null ? "" : `（${display.reason}）`;
  return `${t(display.labelKey)}${reason} · ${dateTime(display.atMs)}`;
}

/** この目標に結び付いた予定。 */
function boundSchedules(goal: GoalView): ScheduleView[] {
  return props.schedules.filter((task) => task.goalId === goal.id);
}
</script>

<template>
  <div class="flex min-h-0 flex-1 flex-col text-[11px]" data-goals-pane>
    <p
      v-if="error"
      class="selectable shrink-0 border-b border-fail/50 bg-surface-0 px-3 py-2 text-fail"
    >
      {{ error }}
    </p>

    <div class="flex min-h-0 flex-1">
      <!-- 左ペイン: 新規作成 + 一覧 -->
      <aside class="flex w-[300px] shrink-0 flex-col border-r border-line">
        <div class="shrink-0 border-b border-line p-2">
          <button
            class="w-full rounded bg-accent px-3 py-1.5 font-medium text-surface-0 hover:opacity-90"
            @click="startNew"
          >
            {{ $t("goals.new") }}
          </button>
          <AgentFilter
            class="mt-2"
            :model-value="filterAgent"
            :agents="agents"
            :counts="goalCounts"
            @update:model-value="emit('update:filterAgent', $event)"
          />
        </div>
        <div class="min-h-0 flex-1 overflow-y-auto p-2">
          <p
            v-if="!goals.length && !suggestions.length"
            class="rounded border border-line bg-surface-0 p-3 text-ink-dim"
          >
            {{ $t("goals.empty") }}
          </p>
          <p
            v-else-if="!goalGroups.length"
            class="rounded border border-line bg-surface-0 p-3 text-ink-dim"
          >
            {{ $t("goals.filterEmpty") }}
          </p>
          <ul v-else class="space-y-2">
            <li v-for="group in goalGroups" :key="group.agentId">
              <!-- 1 段目: 担当のサーヴァント。押すと畳める。 -->
              <button
                class="flex w-full items-center gap-1.5 rounded bg-surface-1 px-1.5 py-1 text-left text-ink hover:text-accent"
                :aria-expanded="!groupFolds[group.agentId]"
                data-goal-agent
                @click="groupFolds[group.agentId] = !groupFolds[group.agentId]"
              >
                <svg
                  class="size-2.5 shrink-0 transition-transform"
                  :class="{ 'rotate-90': !groupFolds[group.agentId] }"
                  viewBox="0 0 16 16"
                  fill="none"
                  stroke="currentColor"
                  stroke-width="2"
                  stroke-linecap="round"
                  stroke-linejoin="round"
                  aria-hidden="true"
                >
                  <path d="M6 3l5 5-5 5" />
                </svg>
                <span class="min-w-0 truncate font-medium">{{ group.name }}</span>
                <span class="ml-auto shrink-0 text-[10px] text-ink-dim">
                  {{ $t("schedule.agentCount", { count: group.items.length + (group.suggestion ? 1 : 0) }) }}
                </span>
              </button>
              <ul v-show="!groupFolds[group.agentId]" class="mt-1 space-y-1.5 pl-2">
            <!-- 目標の案（Spec 93）。利用者の手番なので、枝の先頭に置く。 -->
            <li v-if="group.suggestion">
              <div
                class="w-full cursor-pointer rounded border border-dashed bg-surface-0 p-2 text-left"
                :class="opened?.id === group.suggestion.id && (panel === 'suggestion' || panel === 'accept')
                  ? 'border-accent'
                  : 'border-accent/50 hover:border-accent'"
                data-goal-suggestion
                @click="selectSuggestion(group.suggestion)"
              >
                <div class="flex items-center gap-1.5">
                  <span class="truncate font-medium text-ink">{{ group.suggestion.title }}</span>
                  <span class="ml-auto shrink-0 rounded border border-accent/60 px-1 py-0.5 text-accent">
                    {{ $t("goals.suggestion.badge") }}
                  </span>
                </div>
              </div>
            </li>
            <li v-for="goal in group.items" :key="goal.id">
              <div
                class="w-full cursor-pointer rounded border bg-surface-0 p-2 text-left"
                :class="[
                  goal.id === selectedId ? 'border-accent' : 'border-line hover:border-accent/50',
                  { 'opacity-60': !isOpen(goal.status) },
                ]"
                @click="select(goal)"
              >
                <div class="flex items-center gap-1.5">
                  <span class="truncate font-medium text-ink">{{ goal.title }}</span>
                  <span class="ml-auto shrink-0 rounded bg-surface-1 px-1.5 py-0.5 text-ink-dim">
                    {{ $t(goalStatusKey(goal.status)) }}
                  </span>
                </div>
                <p class="mt-1 truncate text-ink-dim">{{ spentLabel(goal) }}</p>
                <!-- 利用者が気づくべきことは一覧でも見せる — 開かないと気づけない形にしない。 -->
                <div v-if="goalAttention(goal).length" class="mt-1 flex flex-wrap gap-1.5">
                  <span
                    v-for="attention in goalAttention(goal)"
                    :key="attention"
                    class="rounded border px-1 py-0.5"
                    :class="
                      attention === 'proposal'
                        ? 'border-accent/60 text-accent'
                        : 'border-warn/50 text-warn'
                    "
                  >
                    {{ $t(`goals.attention.${attention}`) }}
                  </span>
                </div>
              </div>
            </li>
              </ul>
            </li>
          </ul>
        </div>
      </aside>

      <!-- 右ペイン -->
      <section class="min-h-0 flex-1 overflow-y-auto p-3">
        <p v-if="panel === 'none'" class="py-10 text-center text-ink-dim">
          {{ $t("goals.selectPrompt") }}
        </p>

        <!-- 目標の案を読む（Spec 93）。承認しても目標ができるだけで、何も発火しない。 -->
        <div
          v-else-if="panel === 'suggestion' && opened"
          class="space-y-2 rounded border border-accent/60 bg-surface-0 p-3"
          data-goal-suggestion-panel
        >
          <p class="font-medium text-accent">
            {{ $t("goals.suggestion.heading", { name: agentLabel(opened.agentId), title: opened.title }) }}
          </p>
          <GoalSuggestionDetail :suggestion="opened" />
          <p class="text-ink-dim">{{ $t("goals.suggestion.hint") }}</p>
          <div class="flex justify-end gap-2">
            <button
              class="rounded border border-line px-2 py-0.5 hover:border-fail hover:text-fail disabled:opacity-40"
              :disabled="busy"
              @click="dismissSuggestion(opened)"
            >
              {{ $t("goals.proposalReject") }}
            </button>
            <button
              class="rounded border border-line px-2 py-0.5 hover:border-accent hover:text-accent disabled:opacity-40"
              :disabled="busy"
              @click="editSuggestionForm(opened)"
            >
              {{ $t("goals.suggestion.edit") }}
            </button>
            <button
              class="rounded bg-accent px-2 py-0.5 font-medium text-surface-0 disabled:opacity-40"
              :disabled="busy"
              @click="acceptSuggestion(opened, false)"
            >
              {{ $t("goals.suggestion.accept") }}
            </button>
          </div>
        </div>

        <template v-else>
          <h3 class="mb-2 font-semibold text-ink-dim">
            {{
              panel === "new"
                ? $t("goals.addHeading")
                : panel === "accept"
                  ? $t("goals.suggestion.editHeading")
                  : $t("goals.editHeading")
            }}
          </h3>

          <!-- 直している間に案が置き換わった。書きかけは消さず、次の手を選ばせる。 -->
          <div
            v-if="panel === 'accept' && suggestionGone && !busy"
            class="mb-2 flex flex-wrap items-center gap-2 rounded border border-warn/50 bg-surface-0 p-2"
            data-goal-suggestion-gone
          >
            <span class="flex-1 text-warn">
              {{ newerSuggestion ? $t("goals.suggestion.changed") : $t("goals.suggestion.gone") }}
            </span>
            <button
              v-if="newerSuggestion"
              class="shrink-0 rounded border border-line px-2 py-0.5 hover:border-accent hover:text-accent"
              @click="selectSuggestion(newerSuggestion)"
            >
              {{ $t("goals.suggestion.showNew") }}
            </button>
            <button
              class="shrink-0 rounded border border-line px-2 py-0.5 hover:border-accent hover:text-accent"
              @click="keepAsNewGoal"
            >
              {{ $t("goals.suggestion.keepAsNew") }}
            </button>
          </div>

          <div v-if="panel === 'edit' && selected" class="mb-2 space-y-1.5">
            <!-- いまの状態 -->
            <div class="space-y-0.5 rounded border border-line bg-surface-0 p-2 text-ink-dim">
              <div>
                {{ $t("goals.statusLabel") }}
                <span class="text-ink">{{ $t(goalStatusKey(selected.status)) }}</span>
              </div>
              <div>{{ spentLabel(selected) }}</div>
              <div v-if="selected.reserved > 0">
                {{ $t("goals.reserved", { reserved: tokens(selected.reserved) }) }}
              </div>
              <div v-if="selected.deadlineMs != null">
                {{ $t("goals.deadlineAt", { time: dateTime(selected.deadlineMs) }) }}
              </div>
              <div v-if="selected.doneCheck">
                {{ $t("goals.checkLabel") }} {{ lastCheckLabel(selected) }}
              </div>
              <div>
                {{ $t("goals.boundCount", { count: selected.boundSchedules }) }}
                <button
                  v-for="task in boundSchedules(selected)"
                  :key="task.id"
                  class="ml-1 rounded border border-line px-1 hover:border-accent hover:text-accent"
                  :title="task.message"
                  @click="emit('open-schedule', task.id)"
                >
                  {{ task.recurrenceLabel }}
                </button>
              </div>
              <!-- 天井か期限で止まった目標は、「再開」だけでは戻らない（直してから）。次の手を書く。 -->
              <p v-if="resumeHintKey(selected)" class="text-warn" data-goal-resume-hint>
                {{ $t(resumeHintKey(selected)!) }}
              </p>
              <p v-if="!selected.boundSchedules && isOpen(selected.status)" class="text-warn">
                {{ $t("goals.noSchedules") }}
              </p>
            </div>

            <!-- 担当の提案（利用者の手番）。承認して初めて 1 回きりの予定になる。 -->
            <div
              v-if="selected.pendingProposal"
              class="space-y-1.5 rounded border border-accent/60 bg-surface-0 p-2"
              data-goal-proposal
            >
              <p class="font-medium text-accent">
                {{
                  $t("goals.proposalHeading", {
                    name: agentLabel(selected.owner),
                    time: dateTime(selected.pendingProposal.atMs),
                  })
                }}
              </p>
              <p class="selectable whitespace-pre-wrap text-ink">
                {{ selected.pendingProposal.message }}
              </p>
              <p v-if="(selected.proposalsReplaced ?? 0) > 0" class="text-ink-dim">
                {{ $t("goals.proposalsReplaced", { count: selected.proposalsReplaced }) }}
              </p>
              <label
                class="flex items-center gap-1.5 text-ink-dim"
                :title="$t('goals.proposalContinueHint')"
              >
                <input v-model="settings.proposalContinueSession" type="checkbox" data-proposal-continue />
                {{ $t("goals.proposalContinue") }}
              </label>
              <div class="flex items-center gap-2">
                <span class="flex-1 text-ink-dim">{{ $t("goals.proposalHint") }}</span>
                <button
                  class="shrink-0 rounded border border-line px-2 py-0.5 hover:border-fail hover:text-fail disabled:opacity-40"
                  :disabled="busy"
                  @click="rejectProposal(selected)"
                >
                  {{ $t("goals.proposalReject") }}
                </button>
                <button
                  class="shrink-0 rounded bg-accent px-2 py-0.5 font-medium text-surface-0 disabled:opacity-40"
                  :disabled="busy"
                  @click="approveProposal(selected)"
                >
                  {{ $t("goals.proposalApprove") }}
                </button>
              </div>
            </div>

            <p
              v-if="!selected.ownerExists"
              class="rounded border border-warn/50 bg-surface-0 p-2 text-warn"
            >
              {{ $t("goals.ownerMissing", { id: selected.owner }) }}
            </p>

            <div
              v-if="!selected.doneCheckApproved"
              class="flex items-center gap-2 rounded border border-warn/50 bg-surface-0 p-2"
            >
              <span class="flex-1 text-warn">{{ $t("goals.checkUnapproved") }}</span>
              <button
                class="shrink-0 rounded border border-warn px-2 py-0.5 text-warn hover:bg-warn hover:text-surface-0 disabled:opacity-40"
                :disabled="busy"
                @click="approveCheck(selected)"
              >
                {{ $t("schedule.approve") }}
              </button>
            </div>
          </div>

          <p v-if="!agents.length" class="rounded border border-line bg-surface-0 p-3 text-ink-dim">
            {{ $t("schedule.noAgents") }}
          </p>
          <div v-else class="space-y-2 rounded border border-line bg-surface-0 p-3">
            <label class="flex items-center gap-2">
              <span class="w-14 shrink-0 text-ink-dim">{{ $t("goals.title") }}</span>
              <input
                v-model="form.title"
                :placeholder="$t('goals.titlePlaceholder')"
                class="flex-1 rounded border border-line bg-surface-1 px-2 py-1 outline-none focus:border-accent"
              />
            </label>

            <label class="flex items-start gap-2">
              <span class="w-14 shrink-0 pt-1 text-ink-dim">{{ $t("goals.objective") }}</span>
              <textarea
                v-model="form.objective"
                rows="3"
                :placeholder="$t('goals.objectivePlaceholder')"
                class="flex-1 resize-y rounded border border-line bg-surface-1 px-2 py-1 outline-none focus:border-accent"
              />
            </label>
            <p class="pl-16 text-ink-dim">{{ $t("goals.objectiveHint") }}</p>
            <p v-if="sameName" class="pl-16 text-warn">{{ $t("goals.suggestion.sameName") }}</p>

            <label class="flex items-center gap-2">
              <span class="w-14 shrink-0 text-ink-dim">{{ $t("goals.owner") }}</span>
              <select
                v-model="form.owner"
                class="flex-1 rounded border border-line bg-surface-1 px-2 py-1 outline-none focus:border-accent"
              >
                <option value="" disabled>{{ $t("schedule.selectServant") }}</option>
                <option v-for="agent in agents" :key="agent.id" :value="agent.id">
                  {{ $t("schedule.agentLabel", { id: agent.id, name: agent.name }) }}
                </option>
              </select>
            </label>
            <p
              v-if="panel === 'edit' && selected && form.owner !== selected.owner && selected.boundSchedules"
              class="pl-16 text-warn"
            >
              {{ $t("goals.ownerChangeHint", { count: selected.boundSchedules }) }}
            </p>

            <!-- 累計の天井。発火をまたいで数える（村のトークン制限は依頼 1 件ごと）。 -->
            <div class="border-t border-line pt-2">
              <label class="flex items-center gap-2">
                <input v-model="form.ceilingOn" type="checkbox" />
                <span class="font-medium text-ink">{{ $t("goals.ceilingToggle") }}</span>
                <input
                  v-if="form.ceilingOn"
                  v-model.number="form.ceiling"
                  type="number"
                  min="1"
                  step="100000"
                  class="w-32 rounded border border-line bg-surface-1 px-2 py-1 outline-none focus:border-accent"
                />
              </label>
              <p class="mt-1 pl-6 text-ink-dim">
                {{ form.ceilingOn ? $t("goals.ceilingHint") : $t("goals.ceilingOffHint") }}
              </p>
            </div>

            <div class="border-t border-line pt-2">
              <label class="flex items-center gap-2">
                <input v-model="form.deadlineOn" type="checkbox" />
                <span class="font-medium text-ink">{{ $t("goals.deadlineToggle") }}</span>
                <input
                  v-if="form.deadlineOn"
                  v-model="form.deadlineAt"
                  type="datetime-local"
                  class="rounded border border-line bg-surface-1 px-2 py-1 outline-none focus:border-accent"
                />
              </label>
              <p class="mt-1 pl-6 text-ink-dim">{{ $t("goals.deadlineHint") }}</p>
            </div>

            <!-- 完了の検査。予定の前判定と同じ欄（コマンドの出力の 1 行目が合図と一致したら達成）。 -->
            <div class="border-t border-line pt-2">
              <label class="flex items-center gap-2">
                <input v-model="form.checkOn" type="checkbox" />
                <span class="font-medium text-ink">{{ $t("goals.checkToggle") }}</span>
              </label>
              <p class="mt-1 pl-6 text-ink-dim">
                {{ form.checkOn ? $t("goals.checkHint") : $t("goals.checkOffHint") }}
              </p>

              <div v-if="form.checkOn" class="mt-2 space-y-2 pl-6">
                <label class="flex items-center gap-2">
                  <span class="w-20 shrink-0 text-ink-dim">{{ $t("schedule.probeCommand") }}</span>
                  <input
                    v-model="form.checkCommand"
                    :placeholder="$t('schedule.probeCommandPlaceholder')"
                    class="flex-1 rounded border border-line bg-surface-1 px-2 py-1 font-mono outline-none focus:border-accent"
                  />
                </label>
                <label class="flex items-start gap-2">
                  <span class="w-20 shrink-0 pt-1 text-ink-dim">{{ $t("schedule.probeArgs") }}</span>
                  <textarea
                    v-model="form.checkArgs"
                    rows="3"
                    :placeholder="$t('schedule.probeArgsPlaceholder')"
                    class="flex-1 resize-y rounded border border-line bg-surface-1 px-2 py-1 font-mono outline-none focus:border-accent"
                  />
                </label>
                <label class="flex items-center gap-2">
                  <span class="w-20 shrink-0 text-ink-dim">{{ $t("schedule.probeExpectLabel") }}</span>
                  <input
                    v-model="form.checkExpect"
                    :placeholder="$t('goals.checkExpectPlaceholder')"
                    class="flex-1 rounded border border-line bg-surface-1 px-2 py-1 font-mono outline-none focus:border-accent"
                  />
                </label>
                <label class="flex items-center gap-2">
                  <span class="w-20 shrink-0 text-ink-dim">{{ $t("schedule.probeTimeout") }}</span>
                  <input
                    v-model.number="form.checkTimeout"
                    type="number"
                    min="1"
                    max="3600"
                    class="w-20 rounded border border-line bg-surface-1 px-2 py-1 outline-none focus:border-accent"
                  />
                  <span class="text-ink-dim">{{ $t("schedule.probeTimeoutSuffix") }}</span>
                </label>
                <label class="flex items-center gap-2">
                  <span class="w-20 shrink-0 text-ink-dim">{{ $t("schedule.probeCwd") }}</span>
                  <input
                    v-model="form.checkCwd"
                    :placeholder="$t('schedule.probeCwdPlaceholder')"
                    class="flex-1 rounded border border-line bg-surface-1 px-2 py-1 font-mono outline-none focus:border-accent"
                  />
                </label>
              </div>
            </div>

            <!-- 最初の 1 回（直して承認のときだけ）。承認してから数え、次の回の提案としてもう一度承認を通す。 -->
            <div v-if="panel === 'accept'" class="border-t border-line pt-2" data-goal-first-run>
              <label class="flex items-center gap-2">
                <input v-model="firstRun.on" type="checkbox" />
                <span class="font-medium text-ink">{{ $t("goals.suggestion.firstRunToggle") }}</span>
              </label>
              <div v-if="firstRun.on" class="mt-2 space-y-2 pl-6">
                <label class="flex items-center gap-2">
                  <input
                    v-model.number="firstRun.afterMinutes"
                    type="number"
                    :min="FIRST_RUN_MINUTES.min"
                    :max="FIRST_RUN_MINUTES.max"
                    class="w-24 rounded border border-line bg-surface-1 px-2 py-1 outline-none focus:border-accent"
                  />
                  <span class="text-ink-dim">{{ $t("goals.suggestion.firstRunSuffix") }}</span>
                </label>
                <textarea
                  v-model="firstRun.message"
                  rows="4"
                  :placeholder="$t('goals.suggestion.firstRunPlaceholder')"
                  class="w-full resize-y rounded border border-line bg-surface-1 px-2 py-1 outline-none focus:border-accent"
                />
              </div>
              <p class="mt-1 pl-6 text-ink-dim">{{ $t("goals.suggestion.firstRunHint") }}</p>
            </div>

            <div class="flex flex-wrap items-center gap-2 border-t border-line pt-2">
              <button
                v-if="panel === 'accept' && opened"
                class="ml-auto rounded bg-accent px-3 py-1 font-medium text-surface-0 disabled:opacity-40"
                :disabled="!acceptValid || suggestionGone || busy"
                data-goal-suggestion-accept
                @click="acceptSuggestion(opened, true)"
              >
                {{ $t("goals.suggestion.accept") }}
              </button>
              <template v-if="panel === 'edit' && selected">
                <button
                  v-for="action in goalActions(selected.status)"
                  :key="action"
                  class="rounded border border-line px-2 py-0.5 hover:border-accent hover:text-accent disabled:opacity-40"
                  :disabled="busy"
                  :data-goal-action="action"
                  @click="act(selected, action)"
                >
                  {{ $t(`goals.action.${action}`) }}
                </button>
                <button
                  class="rounded border border-line px-2 py-0.5 text-fail hover:border-fail disabled:opacity-40"
                  :disabled="busy"
                  @click="remove(selected)"
                >
                  {{ $t("goals.delete") }}
                </button>
              </template>
              <button
                v-if="panel === 'new'"
                class="ml-auto rounded bg-accent px-3 py-1 font-medium text-surface-0 disabled:opacity-40"
                :disabled="!valid || busy"
                @click="add"
              >
                {{ $t("goals.add") }}
              </button>
              <button
                v-else
                class="ml-auto rounded bg-accent px-3 py-1 font-medium text-surface-0 disabled:opacity-40"
                :disabled="!valid || busy"
                @click="save"
              >
                {{ $t("goals.save") }}
              </button>
            </div>
          </div>

          <!-- メモ。担当が `goal` ツールで追記し、発火のたびに依頼文へ添えられる。利用者はここで直す。 -->
          <div
            v-if="panel === 'edit' && selected"
            class="mt-2 space-y-1.5 rounded border border-line bg-surface-0 p-3"
            data-goal-memo
          >
            <div class="flex items-center gap-2">
              <h4 class="flex-1 font-semibold text-ink-dim">{{ $t("goals.memoHeading") }}</h4>
              <span :class="memoChars > MAX_MEMO_CHARS ? 'text-fail' : 'text-ink-dim'">
                {{ $t("goals.memoChars", { chars: tokens(memoChars), max: tokens(MAX_MEMO_CHARS) }) }}
              </span>
            </div>
            <p class="text-ink-dim">{{ $t("goals.memoHint") }}</p>
            <p v-if="selected.memoFull" class="rounded border border-warn/50 p-2 text-warn">
              {{ $t("goals.memoFull") }}
            </p>
            <textarea
              v-model="memoText"
              rows="10"
              spellcheck="false"
              class="w-full resize-y rounded border border-line bg-surface-1 px-2 py-1 font-mono outline-none focus:border-accent"
            />
            <div class="flex items-center gap-2">
              <span v-if="memoDirty" class="flex-1 text-warn">{{ $t("goals.memoDirty") }}</span>
              <button
                class="ml-auto rounded bg-accent px-3 py-1 font-medium text-surface-0 disabled:opacity-40"
                :disabled="busy || !memoDirty || memoChars > MAX_MEMO_CHARS"
                @click="saveMemo(selected)"
              >
                {{ $t("goals.memoSave") }}
              </button>
            </div>
          </div>
        </template>
      </section>
    </div>
  </div>
</template>
