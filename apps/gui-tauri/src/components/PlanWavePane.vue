<script setup lang="ts">
/**
 * 中央ペイン下段: 作業状況タブ（Spec 88 — 依頼の盤。Spec 08 の波ペインを継いだ部品で、
 * 台帳・テスト内の「波ペイン」もここを指す）。黒板とタブで切り替える。
 *
 * **1 列 = 1 つの依頼**。中のタイルは、動いたターンを始まった順に左から並べたもの（計画で一斉に
 * 撒いた相手だけは縦に揃う）。`plan` の波に加えて、委譲・転送・判断役・検証役・束ね・承認の続行も
 * 同じ列に載る。列・行・タイルの規則は `lib/activityBoard.ts` の純関数が持ち、ここは描くだけ。
 *
 * **目立つのは「今」だけ**（凍結 14）。終わった列は静かな色で、走っている列と人の手番の列だけに
 * 縦線と地の色が付く。時間の長さとトークンは描かない — 見出しを押すと開く「この依頼の流れ」
 * （Spec 80）の役目。
 *
 * **確認待ちの計画（Spec 43）** はここに編集パネルとして現れ、人が本文を直し・消し・足してから
 * 「実行」する。操作できるのはそこだけで、盤の側は読み取り専用。
 *
 * # 列を縦の塊にする理由
 *
 * 行ごとに並べると、列に触れたときの地の色と、走っている列の縦線を、行の数だけのセルへ配ることに
 * なる。1 列を 1 つの箱にすれば `:hover` と枠線 1 本で済み、触れるたびに盤の全部を描き直さない。
 * 行の高さは全部の箱で同じ（`ROW`）なので、名前の列と揃う。
 */
import { computed, nextTick, onBeforeUnmount, ref, watch } from "vue";
import { useI18n } from "vue-i18n";

import { useActivityFocus } from "../composables/useActivityFocus";
import { useActivityView } from "../composables/useActivityView";
import { useOrchestrator } from "../composables/useOrchestrator";
import type { AgentId, BottomTab, PlanTaskInput, PlanTaskState } from "../types";
import BottomPaneTabs from "./BottomPaneTabs.vue";
import CausalTimelineDialog from "./CausalTimelineDialog.vue";
import {
  columnsOf,
  focusOf,
  rowsOf,
  type Column,
  type Step,
  type Tile,
  type TileTone,
  type Touch,
} from "../lib/activityBoard";
import { avatarHue, avatarInitial } from "../lib/avatar";
import { VIA_LABEL_KEYS } from "../lib/causalTimeline";
import { formatClock } from "../lib/clock";
import { pendingWaveCount } from "../lib/wavesBadge";
import { isOpenSession } from "../lib/sessionScope";
import { STOP_LABEL_KEYS, formatDuration } from "../lib/statsView";

/**
 * 開いている会話以外の依頼・計画か（Spec 75 凍結 6）。盤は村の作業の一覧なので**全部の依頼を出し**、
 * こうした列に「別の会話」の印を付ける。確認待ちのバッジも全部を数える（人の手番であることは
 * 会話を問わない）。承認すると、配る先は計画を提示した会話。
 */
function isElsewhere(source: { sessionId?: string | null }): boolean {
  return !isOpenSession(source.sessionId, state.currentSessionId);
}

defineProps<{ activeTab: BottomTab }>();

const emit = defineEmits<{ (e: "selectTab", tab: BottomTab): void }>();

const { t } = useI18n();

const orchestrator = useOrchestrator();
const { state } = orchestrator;

const view = useActivityView();

/** 左ペイン・一覧と同じ order 順。 */
const agents = computed(() => [...state.agents].sort((a, b) => a.order - b.order));

/** 盤の全部の列。表示クリアで隠したものも含む。 */
const allColumns = computed(() => columnsOf(state.activity, state.planWaves));

/**
 * 出す列。隠すのは表示クリアで選んだ終わった列だけで、**写しは `state.activity` に残り**、
 * 確認待ちのパネルは波の記録のほうを読む（確認待ちの列はそもそも隠れない）。
 */
const columns = computed(() => allColumns.value.filter((column) => !view.isHidden(column)));

/** 隠している列の数。0 なら案内ごと出さない。 */
const hiddenCount = computed(() => allColumns.value.length - columns.value.length);

/** 隠せる列（出ていて終わっている列）が 1 つでもあるか。 */
const canClear = computed(() => columns.value.some((column) => column.mark === null));

/** 出す行と、畳んだ個体の数。 */
const board = computed(() => rowsOf(agents.value, columns.value, view.rowsMode() === "all"));

// ---- 絆の地図との連動（Spec 88 D7）---------------------------------------

/** ポインタで触れている所と、キーボードで選んでいる見出し。両方あればポインタが勝つ。 */
const pointed = ref<Touch | null>(null);
const focused = ref<Touch | null>(null);

/** 見出しに焦点が来た。**マウスで押したときの焦点は数えない** — 離れた後も光ったままになる。 */
function onHeadFocus(event: FocusEvent, column: Column): void {
  if ((event.target as HTMLElement).matches(":focus-visible")) focused.value = { rootId: column.rootId };
}

const { focus: mapFocus } = useActivityFocus();

// 列から引き直すので、触れている間に手順が増えれば地図も増え、列が消えれば光も消える。
watch(
  () => focusOf(columns.value, pointed.value ?? focused.value),
  (next) => {
    mapFocus.value = next;
  },
);
// タブを替えるとこの部品ごと外れる。離れた知らせは来ない。
onBeforeUnmount(() => {
  mapFocus.value = null;
});

/** 「この依頼の流れ」（Spec 80）を開いている列。 */
const flowOpen = ref<{ sessionId: string; rootId: string } | null>(null);

function openFlow(column: Column): void {
  if (!column.openable || !column.sessionId) return;
  flowOpen.value = { sessionId: column.sessionId, rootId: column.rootId };
}

// ---- 検証役（Spec 53）。既定は見出し、波ごとの選択は確認待ちパネル。 ----------

/**
 * 画面で使う既定の検証役。**一覧に居ない個体は「なし」として扱う**（コアも削除済みを
 * `null` で返す — ここは読み込み後に削除された場合の同じ扱い）。
 */
const defaultVerifier = computed(() => {
  const id = state.defaultVerifier;
  return id && state.agents.some((a) => a.id === id) ? id : null;
});

async function onDefaultVerifier(value: string): Promise<void> {
  await orchestrator.setDefaultVerifier(value || null);
}

/**
 * 確認待ちパネルで選んだ検証役（`""` = なし）。**初期値は村の既定**で、提案が
 * 切り替わるたびに既定へ戻す（前の提案の選択を次の提案へ持ち越さない）。
 */
const panelVerifier = ref<AgentId | "">("");

/** 計画のタスクの語彙（辞書キー）。ターンの無いタイルで使う。 */
const STATE_LABEL_KEYS: Record<PlanTaskState, string> = {
  running: "waves.state.running",
  answered: "waves.state.answered",
  handed_off: "waves.state.handed_off",
  undeliverable: "waves.state.undeliverable",
  no_answer: "waves.state.no_answer",
  timed_out: "waves.state.timed_out",
  interrupted: "waves.state.interrupted",
  budget_exhausted: "waves.state.budget_exhausted",
  approval_pending: "waves.state.approval_pending",
};

/** タイルの見た目 → クラス（色は下の `<style>` がトークンから組む）。 */
const TONE_CLASS: Record<TileTone, string> = {
  running: "tile-running",
  answered: "tile-done",
  handed: "tile-done tile-handed",
  cut: "tile-done tile-cut",
  person: "tile-person",
  failed: "tile-failed",
  undelivered: "tile-undelivered",
  waiting: "tile-waiting",
  pending: "tile-pending",
};

function displayName(agentId: AgentId): string {
  return state.agents.find((a) => a.id === agentId)?.name ?? agentId;
}

/** タイルの状態の名前。色だけに頼らない（`aria-label` とホバーに出す）。 */
function stateText(tile: Tile): string {
  if (tile.turn) {
    if (tile.tone === "running") return t("waves.state.running");
    if (tile.tone === "handed") {
      return t("activity.handedTo", { names: tile.turn.handedTo.map(displayName).join(" / ") });
    }
    return tile.turn.stop ? t(STOP_LABEL_KEYS[tile.turn.stop.kind]) : "";
  }
  if (tile.tone === "pending") return t("waves.pendingBadge");
  if (tile.tone === "waiting") return t("activity.waiting");
  return tile.task ? t(STATE_LABEL_KEYS[tile.task.state]) : "";
}

function tileLabel(tile: Tile): string {
  return t("activity.tile", { name: displayName(tile.agentId), state: stateText(tile) });
}

function tileTitle(tile: Tile): string {
  const lines = [tileLabel(tile)];
  const { turn, task } = tile;
  if (turn) {
    lines.push(t(VIA_LABEL_KEYS[turn.via], { wave: turn.planWave ?? 1 }));
    lines.push(t("activity.startedAt", { time: formatClock(new Date(turn.startedAtMs)) }));
    if (turn.elapsedMs !== null) {
      lines.push(t("activity.elapsed", { duration: formatDuration(turn.elapsedMs) }));
    }
  }
  if (task) lines.push(t("waves.requestChars", { count: task.msgChars }));
  if (turn && task?.state === "timed_out") lines.push(t("activity.askerGaveUp"));
  return lines.join("\n");
}

function tileFor(step: Step, agentId: AgentId): Tile | undefined {
  return step.tiles.find((tile) => tile.agentId === agentId);
}

/** 見出しの時刻（`HH:MM`）。日付まではホバーで読む。 */
function clockOf(ms: number): string {
  return formatClock(new Date(ms)).slice(11, 16);
}

function columnTitle(column: Column): string {
  const lines = [
    column.label ?? t("activity.noLabel"),
    t("activity.startedAt", { time: formatClock(new Date(column.startedAtMs)) }),
    t("activity.columnCount", { agents: column.agentIds.length, steps: column.stepCount }),
  ];
  if (column.mark === "person") lines.push(t("waves.pendingBadge"));
  if (column.mark === "running") lines.push(t("waves.state.running"));
  if (column.sessionId && isElsewhere(column)) {
    lines.push(t("waves.otherSessionTitle", { title: orchestrator.sessionTitle(column.sessionId) }));
  }
  lines.push(t(column.openable ? "activity.openFlow" : "activity.openFlowLater"));
  return lines.join("\n");
}

// ---- 編集窓（Spec 43）。確認待ちの波を 1 件ずつ、古い順に扱う。 ------------

/** 確認待ちの波（最古の 1 件）。複数あるときは件数だけ横に出す。 */
const pendingWave = computed(() => state.planWaves.find((w) => w.state === "pending"));
const pendingCount = computed(() => pendingWaveCount(state.planWaves));

/**
 * 編集中の下書き。**フロントだけが持つ**（D4 — 編集の中間状態に API を
 * 与えない。画面を切り替えたら消え、提案は記録された形のまま残る）。
 */
const draft = ref<PlanTaskInput[]>([]);
/** 追加行の宛先選択。 */
const addTarget = ref<AgentId | "">("");
/** 実行・破棄の連打防止。 */
const busy = ref(false);

watch(
  () => pendingWave.value?.planId,
  () => {
    // 提案の真実（記録された tasks）から下書きを組み直す。
    draft.value = (pendingWave.value?.tasks ?? []).map((task) => ({
      to: task.to,
      message: task.message ?? "",
    }));
    addTarget.value = "";
    panelVerifier.value = defaultVerifier.value ?? "";
  },
  { immediate: true },
);

/**
 * 追加で選べる宛先 = **進行役の今の接続先**から、下書きに居ない相手。
 * 窓は線を引き直す場所ではない（凍結 3 — 検証はコア側でもう一度掛かる）。
 */
const addableTargets = computed(() => {
  const wave = pendingWave.value;
  if (!wave) return [];
  const connected =
    state.agents.find((a) => a.id === wave.agentId)?.connectedAgents ?? [];
  return connected.filter((id) => !draft.value.some((task) => task.to === id));
});

function removeDraftTask(index: number): void {
  draft.value.splice(index, 1);
}

function addDraftTask(): void {
  if (!addTarget.value) return;
  draft.value.push({ to: addTarget.value, message: "" });
  addTarget.value = "";
}

async function dispatchPending(): Promise<void> {
  const wave = pendingWave.value;
  if (!wave || busy.value) return;
  busy.value = true;
  try {
    // 成功の投影は event（planWaveStarted）が運ぶ。失敗は mutate がトーストへ。
    // 検証役は**押したときの選択**が真実（Spec 53 — 村の既定はここでは読まない）。
    await orchestrator.dispatchPlanWave(wave.planId, draft.value, panelVerifier.value || null);
  } finally {
    busy.value = false;
  }
}

async function discardPending(): Promise<void> {
  const wave = pendingWave.value;
  if (!wave || busy.value) return;
  busy.value = true;
  try {
    await orchestrator.discardPlanWave(wave.planId);
  } finally {
    busy.value = false;
  }
}

/** 横スクロールの入れ物。右端追従の判定に使う。 */
const scroller = ref<HTMLElement | null>(null);

// 盤が現れたら最新の側から見せる（古い順に並ぶので、放っておくと左端 = 最も古い列になる）。
watch(scroller, (el) => {
  if (el) el.scrollLeft = el.scrollWidth;
});

/**
 * 盤が横に伸びたら右端へ追従する — ただし**既に右端に居るときだけ**。遡って読んでいる最中に
 * 視点を奪わない。見ているのは手順の数 — 列が増えなくても、委譲で列が太くなる。
 */
watch(
  () => columns.value.reduce((sum, column) => sum + column.steps.length + 1, 0),
  async () => {
    const el = scroller.value;
    if (!el) return;
    const atRight = el.scrollLeft + el.clientWidth >= el.scrollWidth - 16;
    if (!atRight) return;
    await nextTick();
    el.scrollLeft = el.scrollWidth;
  },
);
</script>

<template>
  <div class="activity-pane flex h-full flex-col">
    <!--
      高さは 4 ペイン共通の 38px 固定（AgentList のコメント参照）。
      下線は引かない — VS Code のパネル（問題 / 出力）と同じで、タブと中身の
      間に境界線を置かない（2026-08-02 利用者指定。下段タブの 2 ペイン共通）。
      **どの幅でも 1 行**（`whitespace-nowrap`）。狭いときに文字をアイコンへ替えるのは
      `bottom-pane-header` の container query（閾値は `style.css` の 1 箇所。黒板と共通）。
    -->
    <header
      class="bottom-pane-header flex h-[38px] shrink-0 items-center gap-3 px-3 text-xs whitespace-nowrap text-ink-dim"
    >
      <!-- タイトルはタブが兼ねる。読み方の説明はタブのホバーへ（サーヴァントの絆と同じ規則）。 -->
      <BottomPaneTabs :active="activeTab" @select="emit('selectTab', $event)" />
      <!--
        件数は狭いときは出さず、間の幅では末尾を「…」で切る（全文はホバー）。
        **文は選択欄より先に縮む**（`shrink-[100]`）— 等しく縮むと、長い文が残ったまま
        検証役の選択欄が潰れる（英語の 400px で選択欄が 10px になった）。
      -->
      <span
        v-if="columns.length"
        class="pane-head-wide min-w-0 shrink-[100] truncate"
        :title="$t('activity.count', { count: columns.length })"
      >{{ $t("activity.count", { count: columns.length }) }}</span>
      <!--
        表示クリアの案内。**消していないことを画面で言い、そこから戻せる**
        （会話ペインの表示クリアと同じ規律）。狭いときは文を畳み、戻すボタンは目のアイコンに
        して残す（文はボタンのホバーへ — 戻す導線を幅で消さない）。文は件数と同じく先に縮む。
        **文とボタンを 1 つの span で包まない** — 包みが縮むと、縮まないボタンが包みの外へ
        はみ出して検証役の欄に重なる（2026-11-27 に踏んだ）。どちらも見出し行の直接の子にし、
        ボタンは `shrink-0`（文との間隔は見出し行の gap のまま — 狭いときは文が消え、
        負の余白を足すとタブとの間だけ詰まる）。
      -->
      <template v-if="hiddenCount">
        <span class="pane-head-wide min-w-0 shrink-[100] truncate text-[10px]">{{
          $t("activity.clearedNote", { count: hiddenCount })
        }}</span>
        <button
          type="button"
          class="flex shrink-0 items-center rounded border border-line px-1.5 py-0.5 text-[10px] hover:border-accent hover:text-accent"
          :title="$t('activity.clearedNote', { count: hiddenCount })"
          :aria-label="$t('waves.clearedRestore')"
          @click="view.restore()"
        >
          <svg
            class="pane-head-narrow size-3.5"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12z" />
            <path d="M12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6z" />
          </svg>
          <span class="pane-head-wide">{{ $t("waves.clearedRestore") }}</span>
        </button>
      </template>
      <!--
        束ねの既定の検証役（Spec 53）。**村の内容物**なので、計画を見るこの見出しに置く
        （システム設定ではない — #52 の境界）。絆は要らないので全員から選べる。
        狭いときは「検証役:」を盾のアイコンに替え、選択欄は縮んで名前の末尾が切れる。
        名前は `aria-label` に残す（文字が消えると `label` からは名前が取れない）。
      -->
      <label
        class="ml-auto flex min-w-0 items-center gap-1 text-[10px]"
        :title="$t('waves.verifierTitle')"
        data-default-verifier
      >
        <svg
          class="pane-head-narrow size-3.5 shrink-0"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <path d="M12 3 5 6v5c0 4.4 2.9 8.3 7 10 4.1-1.7 7-5.6 7-10V6z" />
          <path d="m9 12 2 2 4-4" />
        </svg>
        <span class="pane-head-wide">{{ $t("waves.verifierLabel") }}</span>
        <select
          :value="defaultVerifier ?? ''"
          :aria-label="$t('waves.panelVerifierLabel')"
          class="min-w-0 rounded border border-line bg-surface-0 px-1 py-0.5 text-[10px] text-ink"
          @change="onDefaultVerifier(($event.target as HTMLSelectElement).value)"
        >
          <option value="">{{ $t("waves.verifierNone") }}</option>
          <option v-for="agent in agents" :key="agent.id" :value="agent.id">
            {{ agent.name }}
          </option>
        </select>
      </label>
      <!--
        表示クリア。アイコンは会話ペインと黒板と同じ消しゴム（同じ「消す」の絵を
        2 つ持たない）。**こちらは表示だけ**なので黒板の一括削除と違って確認を出さず、
        hover も失敗色ではなく accent（会話ペインと同じ）。
      -->
      <button
        type="button"
        class="grid size-6 shrink-0 place-items-center rounded text-ink-dim transition-colors hover:text-accent focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-accent disabled:opacity-40 disabled:hover:text-ink-dim"
        :disabled="!canClear"
        :title="$t('activity.clearView')"
        :aria-label="$t('activity.clearView')"
        @click="view.clear(columns)"
      >
        <svg
          class="size-4"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <path d="m15 5 5 5-8 8H7l-4-4z" />
          <path d="M21 20h-11" />
        </svg>
      </button>
    </header>

    <!-- 確認待ちの編集パネル（Spec 43）。最古の 1 件を扱い、残りは件数だけ。 -->
    <div
      v-if="pendingWave"
      class="shrink-0 border-b border-l-2 border-line border-l-warn bg-surface-1 px-3 py-1.5"
      data-plan-pending-editor
    >
      <div class="mb-1.5 flex items-center gap-2 text-[11px]">
        <span class="rounded-sm bg-warn/20 px-1.5 py-0.5 text-warn">
          {{ $t("waves.pendingBadge") }}
        </span>
        <span class="text-ink">
          {{ $t("waves.pendingTitle", { name: displayName(pendingWave.agentId) }) }}
        </span>
        <span v-if="pendingCount > 1" class="text-ink-dim">
          {{ $t("waves.pendingMore", { count: pendingCount - 1 }) }}
        </span>
      </div>
      <!-- 別の会話で提示された計画（Spec 75 凍結 6）。承認しても配る先は提示した会話で、
           束ねもそちらへ書かれる — ここを見ている人が答えを待たないように先に言う。 -->
      <p
        v-if="pendingWave.sessionId && isElsewhere(pendingWave)"
        class="mb-1.5 text-[11px] text-ink-dim"
        data-plan-other-session
      >
        {{ $t("waves.pendingOtherSession", { title: orchestrator.sessionTitle(pendingWave.sessionId) }) }}
      </p>
      <div class="flex flex-col gap-1.5">
        <div
          v-for="(task, index) in draft"
          :key="`${pendingWave.planId}:${task.to}`"
          class="flex items-start gap-2"
        >
          <span class="w-32 shrink-0 truncate pt-1 text-[11px] text-ink" :title="task.to">
            {{ displayName(task.to) }}
          </span>
          <textarea
            v-model="task.message"
            rows="2"
            class="min-h-[2.5rem] flex-1 resize-y rounded border border-line bg-surface-0 px-2 py-1 text-[12px] text-ink"
          />
          <button
            type="button"
            class="shrink-0 pt-1 text-[11px] text-ink-dim hover:text-fail"
            :title="$t('waves.removeTask')"
            @click="removeDraftTask(index)"
          >
            ✕
          </button>
        </div>
        <div class="flex items-center gap-2">
          <select
            v-model="addTarget"
            class="rounded border border-line bg-surface-0 px-1.5 py-0.5 text-[11px] text-ink"
          >
            <option value="">{{ $t("waves.addTargetPlaceholder") }}</option>
            <option v-for="id in addableTargets" :key="id" :value="id">
              {{ displayName(id) }}
            </option>
          </select>
          <button
            type="button"
            class="text-[11px] text-ink-dim hover:text-ink disabled:opacity-40"
            :disabled="!addTarget"
            @click="addDraftTask"
          >
            {{ $t("waves.addTask") }}
          </button>
          <div class="flex-1" />
          <!--
            この波の検証役（Spec 53）。初期選択は村の既定で、「なし」も選べる。
            **押したときの選択が真実** — 既定を後から変えても、この選択は変わらない。
          -->
          <label class="flex items-center gap-1 text-[11px] text-ink-dim" data-panel-verifier>
            <span>{{ $t("waves.panelVerifierLabel") }}</span>
            <select
              v-model="panelVerifier"
              class="rounded border border-line bg-surface-0 px-1.5 py-0.5 text-[11px] text-ink"
            >
              <option value="">{{ $t("waves.verifierNone") }}</option>
              <option v-for="agent in agents" :key="agent.id" :value="agent.id">
                {{ agent.name }}
              </option>
            </select>
          </label>
          <button
            type="button"
            class="rounded border border-line px-2 py-0.5 text-[11px] text-ink-dim hover:text-fail disabled:opacity-40"
            :disabled="busy"
            @click="discardPending"
          >
            {{ $t("waves.discard") }}
          </button>
          <button
            type="button"
            class="rounded bg-accent px-3 py-0.5 text-[11px] text-surface-0 disabled:opacity-40"
            :disabled="busy || draft.length === 0"
            @click="dispatchPending"
          >
            {{ $t("waves.dispatch") }}
          </button>
        </div>
      </div>
    </div>

    <div
      v-if="columns.length === 0"
      class="flex flex-1 items-center justify-center px-4 text-center text-xs text-ink-dim"
    >
      {{ hiddenCount ? $t("activity.clearedAll") : $t("activity.empty") }}
    </div>

    <!-- 盤。縦の塊（名前の列 + 依頼の列）を横に並べる。行の高さは全部の塊で同じ 24px、見出しは 40px。 -->
    <div v-else ref="scroller" class="min-h-0 flex-1 overflow-auto" data-activity-board>
      <div class="flex w-max min-w-full">
        <!-- 名前の列。横のスクロールでも残り、左上の角だけは縦にも残る。 -->
        <!-- 狭いときはアイコンだけ（`style.css` の `.activity-pane`。絆の見出しが短くなるのと同じ幅）。 -->
        <div class="activity-names sticky left-0 z-20 shrink-0 bg-surface-0">
          <div
            class="sticky top-0 z-10 flex h-10 items-center border-b border-line bg-surface-0 px-3 text-[11px] text-ink-dim"
          >
            <span class="activity-name">{{ $t("waves.servant") }}</span>
          </div>
          <div
            v-for="row in board.rows"
            :key="row.id"
            class="flex h-6 items-center gap-1.5 border-b border-line/50 px-2.5 text-[11px]"
            :class="row.agent ? 'text-ink' : 'text-ink-dim'"
            :title="$t('waves.agentTitle', { id: row.id, name: displayName(row.id) })"
            data-activity-row
          >
            <img
              v-if="state.icons[row.id]"
              :src="state.icons[row.id] ?? undefined"
              alt=""
              class="size-4 shrink-0 rounded-full object-cover"
            />
            <span
              v-else
              class="grid size-4 shrink-0 place-items-center rounded-full text-[9px] font-semibold text-surface-0"
              :style="{ backgroundColor: avatarHue(displayName(row.id)) }"
              aria-hidden="true"
            >{{ avatarInitial(displayName(row.id)) }}</span>
            <span class="activity-name truncate">{{ displayName(row.id) }}</span>
          </div>
        </div>

        <!-- 依頼の列。縦線は走っている列と人の手番の列だけ（終わった列は透明のまま幅を揃える）。 -->
        <div
          v-for="column in columns"
          :key="column.rootId"
          class="activity-column shrink-0 border-l-2"
          :class="{
            'is-running': column.mark === 'running',
            'is-person': column.mark === 'person',
          }"
          :data-mark="column.mark ?? 'none'"
          data-activity-column
          @pointerenter="pointed = { rootId: column.rootId }"
          @pointerleave="pointed = null"
        >
          <button
            type="button"
            class="activity-head sticky top-0 z-10 flex h-10 w-full flex-col items-center justify-center gap-0.5 border-b border-line text-[9px] text-ink-dim focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-accent"
            :class="column.openable ? 'cursor-pointer hover:text-accent' : 'cursor-default'"
            :aria-disabled="!column.openable"
            :aria-label="columnTitle(column)"
            :title="columnTitle(column)"
            data-activity-head
            @focus="onHeadFocus($event, column)"
            @blur="focused = null"
            @click="openFlow(column)"
          >
            <span class="relative flex w-full items-center justify-center gap-1 px-1">
              <img
                v-if="state.icons[column.firstAgentId]"
                :src="state.icons[column.firstAgentId] ?? undefined"
                alt=""
                class="size-4 shrink-0 rounded-full object-cover"
              />
              <span
                v-else
                class="grid size-4 shrink-0 place-items-center rounded-full text-[9px] font-semibold text-surface-0"
                :style="{ backgroundColor: avatarHue(displayName(column.firstAgentId)) }"
              >{{ avatarInitial(displayName(column.firstAgentId)) }}</span>
              <!-- 依頼文は太い列だけ。細い列に入れると数文字で切れて読めない（ホバーで読む）。 -->
              <span
                v-if="column.steps.length >= 5 && column.label"
                class="w-0 flex-1 truncate text-left text-[10px] text-ink"
              >{{ column.label }}</span>
              <!-- 別の会話の依頼（Spec 75 凍結 6）。表題はホバーで読む。 -->
              <span
                v-if="isElsewhere(column)"
                class="absolute -top-0.5 right-0 size-1.5 rounded-full bg-warn"
                data-wave-other-session
              />
            </span>
            <span class="flex gap-1 tabular-nums">
              <span v-if="column.folded" class="text-ink">+{{ column.folded }}</span>
              {{ clockOf(column.startedAtMs) }}
            </span>
          </button>
          <div
            v-for="row in board.rows"
            :key="row.id"
            class="flex h-6 items-center gap-[3px] border-b border-line/50 px-[5px]"
          >
            <!-- 畳んだ古い手順の場所。 -->
            <span v-if="column.folded" class="tile tile-none" />
            <template v-for="step in column.steps" :key="step.key">
              <template v-for="tile in [tileFor(step, row.id)]" :key="row.id">
                <span
                  v-if="tile"
                  class="tile"
                  :class="TONE_CLASS[tile.tone]"
                  role="img"
                  :aria-label="tileLabel(tile)"
                  :title="tileTitle(tile)"
                  :data-tone="tile.tone"
                  @pointerenter="
                    pointed = {
                      rootId: column.rootId,
                      tile: { agentId: tile.agentId, turnId: tile.turn?.turnId ?? null },
                    }
                  "
                  @pointerleave="pointed = { rootId: column.rootId }"
                />
                <span v-else class="tile tile-none" />
              </template>
            </template>
          </div>
        </div>

        <!-- 右の余白。行の下線を端まで引く。 -->
        <div class="min-w-3 flex-1" aria-hidden="true">
          <div class="sticky top-0 h-10 border-b border-line bg-surface-0" />
          <div v-for="row in board.rows" :key="row.id" class="h-6 border-b border-line/50" />
        </div>
      </div>
      <!-- 動いていない個体は 1 行に畳む（凍結 11）。横にスクロールしても左に残す。 -->
      <button
        v-if="board.idle"
        type="button"
        class="sticky left-0 px-3 py-1.5 text-[11px] text-ink-dim hover:text-accent focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-accent"
        :aria-expanded="view.rowsMode() === 'all'"
        data-activity-idle
        @click="view.toggleRows()"
      >
        {{
          view.rowsMode() === "all"
            ? `▾ ${$t("activity.hideIdle")}`
            : `▸ ${$t("activity.idle", { count: board.idle })}`
        }}
      </button>
    </div>

    <CausalTimelineDialog
      v-if="flowOpen"
      :session-id="flowOpen.sessionId"
      :root-id="flowOpen.rootId"
      @close="flowOpen = null"
    />
  </div>
</template>

<style scoped>
/*
 * 盤の色はトークンからだけ組む。弱めた色は `oklab` で混ぜる — `oklch` で地の色と混ぜると色相まで
 * 動いて緑が青緑になり、走っている accent と紛れる（`activity_contract` 凍結 13）。
 */
.activity-column {
  --column-ground: var(--color-surface-0);
  border-left-color: transparent;
  background: var(--column-ground);
}
.activity-column.is-running {
  --column-ground: color-mix(in oklab, var(--color-accent) 8%, var(--color-surface-0));
  border-left-color: var(--color-accent);
}
.activity-column.is-person {
  --column-ground: color-mix(in oklab, var(--color-warn) 8%, var(--color-surface-0));
  border-left-color: var(--color-warn);
}
.activity-column:hover,
.activity-column:focus-within {
  --column-ground: color-mix(in oklab, var(--color-ink) 9%, var(--color-surface-0));
}
/* 見出しは縦のスクロールで行の上に重なるので、透けない地の色を持つ。 */
.activity-head {
  background: var(--column-ground);
}

.tile {
  position: relative;
  flex: none;
  width: 18px;
  height: 16px;
  border-radius: 3px;
}
.tile-none::after {
  content: "";
  position: absolute;
  inset: 7px 8px;
  border-radius: 9999px;
  background: var(--color-line);
}
.tile-done {
  background: color-mix(in oklab, var(--color-run) 45%, var(--color-surface-0));
}
/* 転送 = 右向きの切り欠き。 */
.tile-handed {
  clip-path: polygon(0 0, 68% 0, 100% 50%, 68% 100%, 0 100%);
}
.tile-cut {
  border-bottom: 3px solid var(--color-warn);
}
.tile-person {
  background: var(--color-warn);
}
.tile-failed {
  background: var(--color-fail);
}
.tile-undelivered {
  border: 1px solid var(--color-fail);
}
.tile-waiting {
  border: 1px solid var(--color-accent);
}
.tile-pending {
  border: 1px dashed var(--color-warn);
}
.tile-running {
  background: var(--color-accent);
  box-shadow: 0 0 7px color-mix(in oklab, var(--color-accent) 70%, transparent);
  animation: tile-breathe 1.6s ease-in-out infinite;
}
@keyframes tile-breathe {
  50% {
    opacity: 0.5;
  }
}
@media (prefers-reduced-motion: reduce) {
  .tile-running {
    animation: none;
  }
}
</style>
