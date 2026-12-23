<script setup lang="ts">
/**
 * 左ペイン: 登録済みエージェントのカードリスト。
 *
 * 新規作成はここに置く。エージェントが 0 体のとき、作成導線が
 * 別画面にあると「何もできないアプリ」に見えるため。
 */
import { computed, nextTick, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { VueDraggable } from "vue-draggable-plus";

import AgentCard from "./AgentCard.vue";
import AgentSettingsDialog from "./AgentSettingsDialog.vue";
import BatchWorkDirDialog from "./BatchWorkDirDialog.vue";
import GroupDialog from "./GroupDialog.vue";
import JudgeList from "./JudgeList.vue";
import ModelTemplateDialog from "./ModelTemplateDialog.vue";
import PaneToggle from "./PaneToggle.vue";
import { useAgentSearch } from "../composables/useAgentSearch";
import { useBatchRun } from "../composables/useBatchRun";
import { useHiddenGroups } from "../composables/useHiddenGroups";
import { useOrchestrator } from "../composables/useOrchestrator";
import {
  UNASSIGNED,
  commitDrop,
  sectionize,
  type Section,
} from "../lib/agentGroups";
import { inListOrder } from "../lib/agentNav";
import { filterAgents } from "../lib/agentSearch";
import { batchAction, batchLabel } from "../lib/batchStart";
import { deriveId } from "../lib/judges";
import { dropPoint } from "../lib/kizunaDrop";
import { useKizunaDrop } from "../composables/useKizunaDrop";
import { useMoveSelection } from "../composables/useMoveSelection";
import type { AgentGroup, AgentId, AgentSnapshot, AgentSpec, RoleId } from "../types";

const orchestrator = useOrchestrator();
const { state } = orchestrator;
const { t } = useI18n();

const showTemplates = ref(false);
const showBatchWorkDir = ref(false);
/** 設定ダイアログを開いているエージェント。`null` なら閉じている。 */
const configuring = ref<AgentId | null>(null);
const creating = ref(false);
const newName = ref("");

/** 表示順に並べたエージェント。 */
// 並び順は lib/agentNav.ts と共有する。**別々に整列すると、Alt+↑↓ の移動が
// 画面の並びと違う順で飛ぶ**（同じ規則を 2 箇所に書かない）。
const agents = computed(() => inListOrder(state.agents));

// ---- グループ（Spec 51）--------------------------------------------------------
//
// 一覧は「無所属 → グループの配列順」の区分けで、各区分けが 1 つの並び替えの箱。
// 全部に同じ `group` 名を与えて箱をまたげるようにする（Sortable の共有グループ）。
// **グループが 1 つも無い村では見出しを出さない**（今までの一覧と 1 ミリも変わらない）。

const hiddenGroups = useHiddenGroups();
const showGroups = ref(false);
/** 区分け。純関数 `sectionize` が唯一の規則。 */
const sections = computed(() => sectionize(state.agents, state.groups));
const hasGroups = computed(() => state.groups.length > 0);

function isCollapsed(section: Section<AgentSnapshot>): boolean {
  return section.group !== null && hiddenGroups.isHidden(section.group.id);
}

// ---- 絞り込み（2026-10-27）------------------------------------------------------
//
// 照合は `lib/agentSearch` の 1 実装で、Alt+↑↓（`App.vue`）も同じ問いと関数を読む。
// **隠したグループの個体は、当たってもカードを出さない**（Spec 51 の「隠す」を検索で
// 破らない）。当たりのある隠した区分けは見出しだけ残るので、目を押せば出せる。
// 1 体も当たらない区分けは見出しごと消す。

const { query: searchQuery, active: searching, clear: clearSearch } = useAgentSearch();

const matchIds = computed(
  () => new Set(filterAgents(state.agents, state.roles, searchQuery.value).map((a) => a.id)),
);

/** 描く区分け。`section` は区分けの全員（▶ と数はこちら）、`shown` は当たった個体。 */
interface ShownSection {
  section: Section<AgentSnapshot>;
  shown: AgentSnapshot[];
}

const shownSections = computed<ShownSection[]>(() => {
  if (!searching.value) return sections.value.map((section) => ({ section, shown: section.agents }));
  return sections.value
    .map((section) => ({ section, shown: section.agents.filter((a) => matchIds.value.has(a.id)) }))
    .filter((entry) => entry.shown.length > 0);
});

/** 箱に描くカード。隠した区分けは空（絞り込みに当たっても隠したまま）。 */
function cardsOf(section: Section<AgentSnapshot>, shown: AgentSnapshot[]): AgentSnapshot[] {
  return isCollapsed(section) ? [] : shown;
}

/**
 * 絞り込み中のドラッグの箱。**並べ替えとグループの移動を止め、地図への drop だけを残す。**
 *
 * 並べ替えは隠れた個体も含めた順番を組み直す処理だが、Sortable は描いたカードしか返さない
 * （畳んだ区分けと同じ問題）。絞った状態で並べ替えると、隠れた個体の位置が決まらない。
 * `sort: false` で箱の中の並べ替えを、`put: false` で別の箱への受け入れを止める —
 * 掴んで動かすこと自体は止めないので、地図のノードの上で離せば絆は張れる
 * （判定は `onDragEnd` から呼ぶ `useKizunaDrop` の `nodeAt` で、Sortable の外にある）。
 */
const SEARCH_DRAG_GROUP = { name: "agents", pull: true, put: false } as const;

/** Esc は問いを消す。空ならフォーカスを外す（IME の変換中は触らない）。 */
function onSearchEscape(event: KeyboardEvent): void {
  if (event.isComposing) return;
  event.preventDefault();
  if (searchQuery.value) clearSearch();
  else (event.target as HTMLInputElement).blur();
}

/** 見出しの ▶/■。**全体と同じ純関数に部分集合を渡すだけ**（凍結 7）。 */
function sectionBatch(section: Section<AgentSnapshot>) {
  const action = gate(batchAction(section.agents));
  const eligible = section.agents.filter((a) => a.batchStart).length;
  return { action, view: batchLabel(action, eligible) };
}

/** グループの行に出す数。絞り込み中は「当たった数 / 全員」。 */
function sectionCount(section: Section<AgentSnapshot>, shown: AgentSnapshot[]): string {
  return searching.value
    ? t("agentList.searchMatches", { matched: shown.length, total: section.agents.length })
    : t("agentList.groupMembers", { count: section.agents.length });
}

/** グループ名のホバー。狭いと名前は「…」で切れ、数は出ないので両方を入れる。 */
function sectionHover(section: Section<AgentSnapshot>, shown: AgentSnapshot[]): string {
  return `${section.group?.name ?? t("agentList.unassigned")} ${sectionCount(section, shown)}`;
}

/**
 * 見出しの ▶/■ の説明。全体のものと文が違う（グループ名を言う）ので、辞書キーを
 * ここで差し替える。`none` のときは全体と同じ理由文。
 */
function sectionTitle(section: Section<AgentSnapshot>): string {
  const { action, view } = sectionBatch(section);
  const name = section.group?.name ?? t("agentList.unassigned");
  if (action.mode === "start") {
    return t("agentList.groupBatchStart", { name, count: action.targets.length });
  }
  if (action.mode === "stop") {
    return t("agentList.groupBatchStop", { name, count: action.targets.length });
  }
  return view.titleKey === "agentList.batchTransitioning"
    ? t(view.titleKey)
    : t("agentList.groupBatchNoTargets");
}

async function runSectionBatch(section: Section<AgentSnapshot>): Promise<void> {
  const { action } = sectionBatch(section);
  if (action.mode === "none") return;
  await runTargets(action.targets, action.mode === "start");
}

/** 全体 ▶ の門（スイッチ）。見出しだけに置く（`GroupDialog` には置かない — 二重管理にしない）。 */
/**
 * 見出しのドラッグでグループの並びを変える（2026-11-05 利用者要望）。外側の箱は区分けを並べるだけで、
 * カードの箱（`group: 'agents'`）とは別の名前 — カードを見出しの間へ落とせず、見出しをカードの箱へ
 * 落とせない。動かせるのは掴み手（`data-group-handle`）からだけで、無所属は先頭に固定（並べ直しは
 * グループの id だけを読むので、無所属がどこへ落ちても描き直すと先頭へ戻る）。
 */
const SECTION_DRAG_GROUP = "agent-sections";
/**
 * 外側の箱へ渡す配列は**グループの区分けだけ**。vue-draggable-plus は配列を `oldDraggableIndex` /
 * `newDraggableIndex`（`draggable` に当たる子だけで数えた位置）で入れ替えるので、動かせない無所属を
 * 配列に混ぜると 1 つずれた位置を入れ替える（2026-11-05 実機 — 並びがおかしくなった）。
 * DOM の差し戻しは子要素の位置（`oldIndex`）で行うので、描画は無所属込みの `shownSections` のままでよい。
 */
const groupSections = computed(() => shownSections.value.filter((e) => e.section.group));
function onSectionsReordered(entries: ShownSection[]): void {
  const order = entries.flatMap((e) => (e.section.group ? [e.section.group.id] : []));
  void orchestrator.reorderGroups(order);
}

/**
 * Shift を押したまま見出しを押すと、その区分けの個体を地図の「移動のための選択」に入れる
 * （もう一度押すと外す。2026-11-05 利用者要望）。**地図に出ている個体だけ** — 隠した区分けの
 * 個体は地図に居ないので動かせない。ボタンと掴み手の上のクリックはそれぞれの操作に任せる。
 */
const moveSelection = useMoveSelection();
function onHeaderClick(section: Section<AgentSnapshot>, event: MouseEvent): void {
  if (!event.shiftKey) return;
  if ((event.target as Element | null)?.closest("button, [data-group-handle]")) return;
  moveSelection.toggleGroup(isCollapsed(section) ? [] : section.agents.map((a) => a.id));
}

async function toggleGate(group: AgentGroup): Promise<void> {
  await orchestrator.upsertGroup({ ...group, batchStart: !group.batchStart });
}

/** 一覧の最下段の点線エリア（作成の入口）。改名・削除は見出しの鉛筆からダイアログへ。 */
const addingGroup = ref(false);
const newGroupName = ref("");

async function submitGroup(): Promise<void> {
  const name = newGroupName.value.trim();
  if (!name) return;
  const created = await orchestrator.createGroup(name);
  if (created) {
    newGroupName.value = "";
    addingGroup.value = false;
    await orchestrator.refreshAll();
  }
}

/**
 * 選択が変わったら、そのカードを見える位置へ寄せる（Alt+↑↓ 用）。
 *
 * **`block: "nearest"` にするのは、既に見えているときに動かさないため** —
 * クリックで選んだときも同じ watch を通るので、毎回中央へ寄せると画面が跳ねる。
 * 9 体並ぶ村では一覧がスクロールするので、これが無いと選択だけ動いて見えない。
 */
watch(
  () => state.selectedAgentId,
  async (id) => {
    if (!id) return;
    await nextTick();
    document
      .querySelector(`[data-agent-id="${id}"]`)
      ?.scrollIntoView({ block: "nearest" });
  },
);

/** 稼働中の数。ヘッダの要約に出す。 */
const runningCount = computed(
  () => state.agents.filter((a) => a.status === "running").length,
);

const runningSummary = computed(() =>
  t("agentList.runningSummary", { running: runningCount.value, total: state.agents.length }),
);

/** 見出しの全文。狭い見出し（魂の印だけ）のホバーと読み上げに使う。 */
const headingFull = computed(() => `${t("agentList.heading")} ${runningSummary.value}`);

/**
 * 見出しの一括ボタン。対象と役の規則は `useBatchRun`（縦バー `AgentRail.vue` と共有）。
 */
const { batch, batchView, runBatch, gate, runTargets } = useBatchRun();

/**
 * ID を名前から機械的に導く。**判断役の id とも衝突させない**（Spec 62 — 名前空間は 1 つ。
 * サーヴァントの一覧だけ見ると、コアが `DUPLICATE_AGENT` で拒む id を作る）。
 */
function deriveAgentId(name: string): AgentId {
  return deriveId(name, [...state.agents.map((a) => a.id), ...state.judges.map((j) => j.id)]);
}

/** 新規作成で選ぶ役職。`null` = 役職なし（今までどおりの作成）。 */
const newRoleId = ref<RoleId | null>(null);

async function submitNew(): Promise<void> {
  const name = newName.value.trim();
  if (!name) return;

  const template = state.templates[0];
  if (!template) {
    // テンプレートが 1 件も無いと必ず失敗するので、先にそちらへ誘導する。
    showTemplates.value = true;
    return;
  }

  const spec: AgentSpec = {
    id: deriveAgentId(name),
    name,
    modelTemplateId: template.id,
    ragSources: [],
    connectedAgents: [],
    order: state.agents.length,
    workDir: null,
    maxToolIterations: null,
    // 新規作成の保存値は null（既定に従う）。UI の全 ON 表示は null の効果。
    enabledTools: null,
    // スキル（Spec 83）は選ばずに作る。役職の雛形の `skills` はコアが流し込む。
    skills: [],
    hearsRoomLog: true,
    allowHandoff: true,
    // 手分け（plan）は既定で許す（Spec 81）— 既存の村と同じ。
    allowPlan: true,
    usesBlackboard: true,
    // 計画の確認（Spec 43）は既定 OFF — 既存の村の plan の挙動を変えない。
    planReview: false,
    // 作ったら一括起動の対象に入れる。外すのが例外側（重いモデル・実験中）。
    batchStart: true,
    // 役職（Spec 14）。**設定の流し込みはコアがやる** — ここで前埋めしない。
    // このフォームは名前しか集めないので、上書きされて困る編集値が存在しない
    // （P2 で立てた D5 は、フォームがこの形である限り起きない）。
    roleId: newRoleId.value,
    // 所属（Spec 51）は作成後に設定ダイアログかドラッグで付ける。作成フォームには置かない。
    groupId: null,
  };

  const created = await orchestrator.createAgent(spec);
  newRoleId.value = null;
  if (created) {
    orchestrator.select(created.id);
    newName.value = "";
    creating.value = false;
  }
}

// ---- カードのドラッグ（並び替え + 地図への絆 drop。Spec 21）----
//
// Sortable の発火順は update:model-value → end（Spec 21 P0 実測 1）。
// 並び替えをその場で確定すると、地図で終わった drop を取り消せないので、
// update では保留するだけにして end のヒットテストで確定か破棄を決める。

/** Sortable の end イベントのうち、この画面が使う形。 */
interface DragEndEvent {
  item?: HTMLElement;
  from?: HTMLElement;
  to?: HTMLElement;
  oldIndex?: number;
  originalEvent?: MouseEvent | TouchEvent;
}

/**
 * ドラッグ中の並び替え結果を**箱ごとに**保留する（Spec 51 D6）。箱をまたぐと出た箱と
 * 入った箱の 2 回、同じ箱の中なら 1 回 `update:model-value` が飛ぶ。end で確定するまで
 * コアへは渡さない（Spec 21 の保留コミットの形は据え置き）。
 */
let pendingBySection: Record<string, AgentId[]> = {};

function holdReorder(section: Section<AgentSnapshot>, reordered: AgentSnapshot[]): void {
  // 絞り込み中は並べ替えを止めている（`SEARCH_DRAG_GROUP`）。届いても保留しない。
  if (searching.value) return;
  const incoming = reordered.map((a) => a.id);
  // 畳んだ区分けにはカードが描かれていないので、Sortable が返すのは落ちたカード
  // だけ。**畳まれた中の個体を先に置き、落ちたカードを末尾へ**（凍結 8「末尾へ」）。
  pendingBySection[section.key] = isCollapsed(section)
    ? [...section.agents.map((a) => a.id).filter((id) => !incoming.includes(id)), ...incoming]
    : incoming;
}

/** `data-section-key` から区分けを引く。付いていなければ無所属の箱と読む。 */
function sectionOf(el: HTMLElement | undefined): Section<AgentSnapshot> | undefined {
  const key = el?.dataset.sectionKey ?? UNASSIGNED;
  return sections.value.find((s) => s.key === key);
}

/**
 * 掴んだカード。**Sortable の `oldIndex` は描いたカードの中の位置**なので、描いた並び
 * （`cardsOf`）から引く — 絞り込み中に区分けの全員から引くと、別の個体を掴んだことになる。
 */
function draggedAgent(evt: DragEndEvent): AgentSnapshot | undefined {
  if (typeof evt.oldIndex !== "number") return undefined;
  const key = evt.from?.dataset.sectionKey ?? UNASSIGNED;
  const entry = shownSections.value.find((e) => e.section.key === key);
  return entry ? cardsOf(entry.section, entry.shown)[evt.oldIndex] : undefined;
}

/**
 * 地図への drop の共有部分（地図の上の copy カーソル・落ちたノード・張る規則と応答）。
 * 左を畳んだときの縦バー（`AgentRail.vue`）も同じものを使う。
 */
const kizunaDrop = useKizunaDrop();

function onDragStart(): void {
  kizunaDrop.begin();
}

async function onDragEnd(evt: DragEndEvent): Promise<void> {
  kizunaDrop.end();

  const pending = pendingBySection;
  pendingBySection = {};
  const toSection = sectionOf(evt.to);
  const source = draggedAgent(evt);

  // 落とした点の地図のノード（選択子と分身の扱いは `useKizunaDrop` の `nodeAt`）。
  const node = kizunaDrop.nodeAt(dropPoint(evt.originalEvent));

  if (!node) {
    // リスト内（または地図でもノードでもない場所）で終わった drop。
    // 並びと所属を**1 回で**確定する（Spec 51 凍結 8）。座標が取れなかったときも
    // こちら = 既存挙動。保留が 1 つも無ければ何も動いていない。
    if (!Object.keys(pending).length || !source || !toSection) return;
    const { order, regroup } = commitDrop(sections.value, pending, toSection.key, source.id);
    await orchestrator.commitDrop(order, regroup);
    return;
  }

  // 地図のノードで終わった drop — 並びも所属も確定しない。state を変えない
  // だけでは DOM が移動後の並びのまま残る（Spec 21 P0 実測 3）ので、
  // カードを元の箱の元の位置へ差し戻す（箱をまたいでいたら `evt.to` から外す）。
  if (Object.keys(pending).length && evt.item && evt.from && typeof evt.oldIndex === "number") {
    evt.item.parentElement?.removeChild(evt.item);
    evt.from.insertBefore(evt.item, evt.from.children[evt.oldIndex] ?? null);
  }

  if (!source) return;
  // 張る規則（判断役も受け側にできる）と、張れないときのパルスは `useKizunaDrop` の `tie`。
  await kizunaDrop.tie(source.id, node);
}
</script>

<template>
  <div class="agent-list flex h-full flex-col">
    <!--
      ヘッダの高さは 4 ペイン共通で 38px に固定する（タイトルバーと同じ）。
      **パディングで揃えない** — 中身の高さがペインごとに違う（ボタンを持つ側は
      テキストだけの側より 6px 高い）ので、padding を合わせても実効高は割れる。
    -->
    <header
      class="flex h-[38px] shrink-0 items-center gap-2 border-b border-line px-3 text-xs whitespace-nowrap"
    >
      <!-- 畳む矢印（2026-12-07）。畳むと稼働中のアイコンだけの縦バー（AgentRail）になる。 -->
      <PaneToggle pane="left" class="-ml-1" />
      <!-- 広いときは題と稼働数、狭いときは魂の印だけ（2026-12-23。下の `.agent-head-*`）。 -->
      <h2 class="agent-head-wide font-semibold tracking-wide">{{ $t("agentList.heading") }}</h2>
      <h2
        class="agent-head-narrow"
        :title="headingFull"
        :aria-label="headingFull"
        data-agent-heading-narrow
      >
        <svg
          class="size-4 shrink-0"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <path d="M12 3c1.2 2.6-.4 4.2 1.6 6.6C15.4 11.8 17 13.6 17 16a5 5 0 0 1-10 0c0-3 2.4-5 3.8-7.4C11.8 7 11.2 5 12 3z" />
          <path d="M14 16a2 2 0 1 1-2-2" />
        </svg>
      </h2>

      <!--
        一括起動 / 一括停止。対象は各カードのトグル（batchStart）で選ぶ。
        起こせる相手が居れば ▶、対象が全員動いていれば ■ へ役が変わる。
        規則は lib/batchStart.ts（純関数・単体テスト付き）。
      -->
      <button
        class="rounded border px-1.5 py-0.5 leading-none transition-colors disabled:opacity-40"
        :class="
          batch.mode === 'stop'
            ? 'border-line text-warn hover:border-warn'
            : 'border-line text-run hover:border-run'
        "
        :disabled="batch.mode === 'none'"
        :title="$t(batchView.titleKey, batchView.titleParams ?? {})"
        data-tour="start"
        @click="runBatch"
      >
        {{ batchView.icon }}
      </button>

      <span class="agent-head-wide text-ink-dim tabular-nums">{{ runningSummary }}</span>
      <button
        class="ml-auto flex items-center gap-1 rounded px-1 py-0.5 text-ink-dim transition-colors hover:text-accent focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-accent"
        :title="$t('agentList.manageTemplates')"
        :aria-label="$t('agentList.manageTemplates')"
        data-tour="models"
        @click="showTemplates = true"
      >
        <svg
          class="size-4"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          stroke-width="1.8"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <path d="M12 3a3.5 3.5 0 0 0-3.5 3.5c0 .7.2 1.4.6 2L12 12l2.9-3.5c.4-.6.6-1.3.6-2A3.5 3.5 0 0 0 12 3Z" />
          <path d="M8.5 8.5A3.5 3.5 0 0 0 5 12c0 .7.2 1.4.6 2L9 16.9l3-4.9" />
          <path d="M15.5 8.5A3.5 3.5 0 0 1 19 12c0 .7-.2 1.4-.6 2L15 16.9l-3-4.9" />
          <circle cx="12" cy="12" r="1.5" />
          <path d="M9 16.9 8.1 20 12 18.5l3.9 1.5-.9-3.1" />
        </svg>
        <span class="agent-list-action-label">{{ $t("agentList.modelRegistration") }}</span>
      </button>
      <button
        class="flex items-center gap-1 rounded px-1 py-0.5 text-ink-dim transition-colors hover:text-accent focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-accent"
        :title="$t('agentList.addServant')"
        :aria-label="$t('agentList.addServant')"
        data-tour="servant"
        @click="creating = !creating"
      >
        <svg
          class="size-4"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          aria-hidden="true"
        >
          <path d="M12 5v14M5 12h14" />
        </svg>
        <span class="agent-list-action-label">{{ $t("agentList.addServantLabel") }}</span>
      </button>
    </header>

    <form v-if="creating" class="border-b border-line p-3" @submit.prevent="submitNew">
      <input
        v-model="newName"
        :placeholder="$t('agentList.namePlaceholder')"
        autofocus
        class="w-full rounded border border-line bg-surface-1 px-2 py-1.5 outline-none focus:border-accent"
      />
      <!--
        役職（Spec 14）。選ぶと設定が入った状態で作られる。**選ばなくてもよい** —
        既定は「役職なし」で、それが今までどおりの作成経路。
        役職が 1 つも無い村では出さない（選べない選択肢を並べない）。
      -->
      <select
        v-if="state.roles.length"
        v-model="newRoleId"
        class="mt-1.5 w-full rounded border border-line bg-surface-1 px-2 py-1.5 outline-none focus:border-accent"
      >
        <option :value="null">{{ $t("agentList.noRole") }}</option>
        <option v-for="role in state.roles" :key="role.id" :value="role.id">
          {{ role.name }}
        </option>
      </select>
      <p v-if="!state.templates.length" class="mt-1.5 text-[11px] text-warn">
        {{ $t("agentList.noTemplates") }}
      </p>
      <div class="mt-2 flex justify-end gap-2">
        <button
          type="button"
          class="rounded px-2 py-1 text-ink-dim hover:text-ink"
          @click="creating = false"
        >
          {{ $t("agentList.cancel") }}
        </button>
        <button
          type="submit"
          class="rounded bg-accent px-3 py-1 font-medium text-surface-0 disabled:opacity-40"
          :disabled="!newName.trim()"
        >
          {{ $t("agentList.create") }}
        </button>
      </div>
    </form>

    <!--
      絞り込み（2026-10-27）。**体数に依らず常に出す** — 出たり消えたりすると置き場を覚えられない。
      問いは保存しない。`data-agent-search` は Alt+↑↓ の許容（`isNavigableFocus`）の印。
    -->
    <div class="shrink-0 border-b border-line px-3 py-1.5">
      <label
        class="flex items-center gap-1.5 rounded border border-line bg-surface-1 px-2 py-1 text-[11px] focus-within:border-accent"
      >
        <svg
          class="size-3.5 shrink-0 text-ink-dim"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          aria-hidden="true"
        >
          <circle cx="11" cy="11" r="6.5" />
          <path d="m20 20-4.2-4.2" />
        </svg>
        <input
          v-model="searchQuery"
          type="text"
          data-agent-search
          class="min-w-0 flex-1 bg-transparent outline-none"
          :placeholder="$t('agentList.searchPlaceholder')"
          :aria-label="$t('agentList.searchLabel')"
          :title="$t('agentList.searchHelp')"
          @keydown.escape="onSearchEscape"
        />
        <button
          v-if="searchQuery"
          type="button"
          class="shrink-0 rounded text-ink-dim hover:text-accent"
          :title="$t('agentList.searchClear')"
          :aria-label="$t('agentList.searchClear')"
          @click="clearSearch"
        >
          <svg class="size-3" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
            <path d="M6 6l12 12M18 6 6 18" />
          </svg>
        </button>
      </label>
    </div>

    <!--
      force-fallback を外さないこと。Tauri の既定 dragDropEnabled=true は
      Windows WebView2 でページ内のネイティブ DnD と衝突する報告があり、
      外すと並び替えごと動かなくなる（Spec 21。断定形への裏取りは P4 の実機で）。
      Spec 21 の絆 drop も fallback の座標を前提にしている。
      2026-11-16 に窓の dragDropEnabled を false にした（入力欄へのファイルの drop のため。lib/fileDrop.ts）が、
      **それでも外さない** — 絆の drop が fallback の座標と elementFromPoint に寄りかかっているのは変わらない。
    -->
    <!--
      区分けごとに 1 つの並び替えの箱（Spec 51 D6）。全部に同じ `group` 名を与えて
      箱をまたげるようにする。**1 本の箱に見出しを混ぜない** — Sortable の index は
      `draggable` な子だけを数えるので、見出しを配列に混ぜると splice の位置がずれる。
      グループが無い村では見出しを出さず、無所属の箱 1 つ = 今までの一覧。
    -->
    <!-- data-tour: 初回の案内が「ここから地図へ drop」として地図のキャンバスと束ねて照らす。 -->
    <div class="min-h-0 flex-1 overflow-y-auto p-3" data-tour="kizuna">
      <!--
        区分けを並べる外側の箱（見出しのドラッグ）。カードの箱とは別の group 名で、動かせるのは
        掴み手からだけ。絞り込み中とグループの無い村では止める。
      -->
      <VueDraggable
        :model-value="groupSections"
        tag="div"
        :group="SECTION_DRAG_GROUP"
        :disabled="searching || !hasGroups"
        handle="[data-group-handle]"
        draggable="[data-group-section]"
        :animation="150"
        :force-fallback="true"
        ghost-class="opacity-40"
        @update:model-value="onSectionsReordered"
      >
      <div
        v-for="{ section, shown } in shownSections"
        :key="section.key"
        class="mt-2 first:mt-0"
        :data-group-section="section.group ? 'true' : undefined"
      >
        <!-- Shift + クリックで地図の移動のための選択へ（mousedown で文字の範囲選択を止める）。 -->
        <div
          v-if="hasGroups"
          data-group-header
          class="mb-1 flex items-center gap-1.5 text-[11px] whitespace-nowrap"
          :class="section.group ? 'text-ink' : 'text-ink-dim'"
          :title="$t('agentList.groupMoveSelect')"
          @mousedown="(e: MouseEvent) => e.shiftKey && e.preventDefault()"
          @click="(e: MouseEvent) => onHeaderClick(section, e)"
        >
          <!-- 掴み手（グループの並び替え）。無所属は先頭に固定なので置かない。 -->
          <span
            v-if="section.group && !searching"
            data-group-handle
            class="-ml-1 cursor-grab rounded px-0.5 text-ink-dim hover:text-accent active:cursor-grabbing"
            :title="$t('agentList.groupDrag')"
            :aria-label="$t('agentList.groupDrag')"
          >
            <svg class="size-3" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
              <circle cx="9" cy="6" r="1.6" /><circle cx="15" cy="6" r="1.6" />
              <circle cx="9" cy="12" r="1.6" /><circle cx="15" cy="12" r="1.6" />
              <circle cx="9" cy="18" r="1.6" /><circle cx="15" cy="18" r="1.6" />
            </svg>
          </span>
          <!-- 目（表示/非表示）。無所属には置かない — 無所属は隠れない（凍結 6）。 -->
          <button
            v-if="section.group"
            class="rounded px-1 text-ink-dim hover:text-accent"
            :title="isCollapsed(section) ? $t('agentList.groupShow') : $t('agentList.groupHide')"
            :aria-label="isCollapsed(section) ? $t('agentList.groupShow') : $t('agentList.groupHide')"
            :aria-pressed="isCollapsed(section)"
            @click="hiddenGroups.toggle(section.group.id)"
          >
            <svg class="size-3.5" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M2 12s3.5-6 10-6 10 6 10 6-3.5 6-10 6-10-6-10-6Z" />
              <circle cx="12" cy="12" r="3" />
              <path v-if="isCollapsed(section)" d="M4 4l16 16" />
            </svg>
          </button>
          <!-- 幅が足りないときに縮むのは名前だけ（全文と数はホバー）。数やボタンは折り返さない。 -->
          <span class="truncate font-semibold" :title="sectionHover(section, shown)">
            {{ section.group?.name ?? $t("agentList.unassigned") }}
          </span>
          <!-- 絞り込み中は「当たった数 / 全員」。▶ と門は区分けの全員に効くまま。 -->
          <span class="agent-group-count tabular-nums text-ink-dim">{{ sectionCount(section, shown) }}</span>
          <span v-if="isCollapsed(section)" class="agent-group-hidden-label text-ink-dim">
            {{ $t("agentList.groupHidden") }}
          </span>
          <!-- 改名・削除はダイアログ（見出しから開く）。作成は一覧の最下段の点線エリア。 -->
          <button
            v-if="section.group"
            class="rounded px-1 text-ink-dim hover:text-accent"
            :title="$t('agentList.manageGroups')"
            :aria-label="$t('agentList.manageGroups')"
            @click="showGroups = true"
          >
            <svg class="size-3" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M12 20h9" />
              <path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z" />
            </svg>
          </button>
          <span class="flex-1" />
          <!-- 見出しの ▶/■。全体と同じ純関数に部分集合を渡す（凍結 7）。 -->
          <button
            class="rounded border px-1.5 py-0.5 leading-none transition-colors disabled:opacity-40"
            :class="
              sectionBatch(section).action.mode === 'stop'
                ? 'border-line text-warn hover:border-warn'
                : 'border-line text-run hover:border-run'
            "
            :disabled="sectionBatch(section).action.mode === 'none'"
            :title="sectionTitle(section)"
            @click="runSectionBatch(section)"
          >
            {{ sectionBatch(section).view.icon }}
          </button>
          <!-- 全体 ▶ の門。非表示とは独立（隠しても起きる）。無所属には無い。 -->
          <button
            v-if="section.group"
            type="button"
            role="switch"
            :aria-checked="section.group.batchStart"
            :title="$t('agentList.groupBatchGate') + ' — ' + $t('agentList.groupBatchGateHelp')"
            class="relative h-3.5 w-6 shrink-0 rounded-full transition-colors"
            :class="section.group.batchStart ? 'bg-accent' : 'bg-line'"
            @click="toggleGate(section.group)"
          >
            <!-- ノブはカードのトグル（AgentCard）と同じ書き方 — left で置く。translate で
                 動かした初版は ON でノブが消えた（2026-09-05 実機）。 -->
            <span
              class="absolute top-0.5 size-2.5 rounded-full bg-surface-0 transition-all"
              :class="section.group.batchStart ? 'left-3' : 'left-0.5'"
            />
          </button>
        </div>
        <VueDraggable
          :model-value="cardsOf(section, shown)"
          tag="div"
          :group="searching ? SEARCH_DRAG_GROUP : 'agents'"
          :sort="!searching"
          :data-section-key="section.key"
          class="space-y-2"
          :class="isCollapsed(section) ? 'min-h-2 rounded border border-dashed border-line/60' : hasGroups ? 'min-h-6' : ''"
          :animation="150"
          :force-fallback="true"
          ghost-class="opacity-40"
          chosen-class="agent-card--dragging"
          filter="button, input, textarea"
          :prevent-on-filter="false"
          @update:model-value="(v: AgentSnapshot[]) => holdReorder(section, v)"
          @start="onDragStart"
          @end="onDragEnd"
        >
          <AgentCard
            v-for="agent in cardsOf(section, shown)"
            :key="agent.id"
            :data-agent-id="agent.id"
            :agent="agent"
            :icon="state.icons[agent.id]"
            :last-tool="state.lastTool[agent.id]"
            :selected="agent.id === state.selectedAgentId"
            @select="orchestrator.select(agent.id)"
            @configure="configuring = agent.id"
            @toggle="(running) => orchestrator.toggleRunning(agent.id, running)"
            @batch-start="(included) => orchestrator.setBatchStart(agent.id, included)"
            @dismiss-error="orchestrator.dismissError(agent.id)"
          />
        </VueDraggable>
      </div>
      </VueDraggable>

      <p
        v-if="!agents.length"
        class="px-2 py-8 text-center text-[11px] leading-relaxed text-ink-dim"
      >
        {{ $t("agentList.emptyLine1") }}<br />
        {{ $t("agentList.emptyLine2") }}
      </p>
      <p
        v-else-if="searching && !shownSections.length"
        class="px-2 py-6 text-center text-[11px] text-ink-dim"
        data-agent-search-empty
      >
        {{ $t("agentList.searchNoMatch") }}
      </p>

      <!--
        グループの追加（2026-09-05 実機の裁定 — ヘッダのボタンではなく、一覧の最下段の
        点線エリア。押すと名前の入力に変わり、Enter で作られたグループの見出しが上に生える）。
      -->
      <form
        v-if="addingGroup"
        class="mt-2 rounded border border-dashed border-line p-2"
        @submit.prevent="submitGroup"
      >
        <input
          v-model="newGroupName"
          autofocus
          :placeholder="$t('agentList.addGroupPlaceholder')"
          class="w-full rounded border border-line bg-surface-1 px-2 py-1 text-[11px] outline-none focus:border-accent"
          @keydown.escape.prevent="addingGroup = false"
        />
        <div class="mt-1.5 flex justify-end gap-2 text-[11px]">
          <button type="button" class="rounded px-2 py-0.5 text-ink-dim hover:text-ink" @click="addingGroup = false">
            {{ $t("agentList.cancel") }}
          </button>
          <button
            type="submit"
            class="rounded bg-accent px-2 py-0.5 font-medium text-surface-0 disabled:opacity-40"
            :disabled="!newGroupName.trim()"
          >
            {{ $t("agentList.create") }}
          </button>
        </div>
      </form>
      <button
        v-else
        type="button"
        class="mt-2 w-full rounded border border-dashed border-line px-2 py-1.5 text-[11px] text-ink-dim transition-colors hover:border-accent hover:text-accent"
        @click="addingGroup = true"
      >
        {{ $t("agentList.addGroup") }}
      </button>

      <!-- 判断特化（Spec 62 D2）。サーヴァントの一覧の下。起動・一括起動・グループ・選択の外。 -->
      <JudgeList />
    </div>

    <!--
      一覧のフッター（Spec 29。**アプリのステータスバーとは別物** — この帯は
      左ペインの中に住む）。ヘッダと分けたのは置き場の都合ではなく**役の違い**:
      ヘッダの「モデル登録」「追加」は*作る・登録する*側、こちらは
      **既にいる個体をまとめて扱う**側（利用者裁定 2026-08-08）。
      一覧の直下にあるので、対象が目の前にある状態で押せる。
    -->
    <footer
      class="flex shrink-0 items-center gap-2 border-t border-line px-3 py-1.5 text-xs"
    >
      <button
        class="flex items-center gap-1 rounded px-1 py-0.5 text-ink-dim transition-colors hover:text-accent focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-accent"
        :title="$t('agentList.batchWorkDir')"
        :aria-label="$t('agentList.batchWorkDir')"
        data-tour="workdir"
        @click="showBatchWorkDir = true"
      >
        <svg
          class="size-4"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          stroke-width="1.8"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <path d="M3 7a2 2 0 0 1 2-2h3.5l2 2H19a2 2 0 0 1 2 2v3" />
          <path d="M3 7v11a2 2 0 0 0 2 2h8" />
          <path d="m16 19 2 2 4-4" />
        </svg>
        <span class="agent-list-action-label">{{ $t("agentList.batchWorkDir") }}</span>
      </button>
    </footer>

    <ModelTemplateDialog v-if="showTemplates" @close="showTemplates = false" />
    <GroupDialog v-if="showGroups" @close="showGroups = false" />
    <BatchWorkDirDialog v-if="showBatchWorkDir" @close="showBatchWorkDir = false" />
    <AgentSettingsDialog
      v-if="configuring"
      :agent-id="configuring"
      @close="configuring = null"
    />
  </div>
</template>

<style>
.agent-list {
  container-type: inline-size;
  container-name: agent-list;
}

/*
 * 見出し行（2026-12-23 利用者要望）。幅が足りないときは題と稼働数を外して魂の印だけにする。
 * 全文は印のホバーと読み上げに残す。**先に縮めるのは題の側**で、「モデル登録」「追加」の文字は
 * それでも足りない幅まで残す。2 桁の数で全部出した形の実測は 日本語 383px・英語 405px・中文 334px、
 * 題を外した形は 254 / 276 / 237px。短い中文だけを名指しし、長さの分からない言語は広い側
 * （`style.css` の `.kizuna-header` と同じ向き）。狭い側が既定。
 */
.agent-head-wide {
  display: none;
}

@container agent-list (min-width: 345px) {
  :root:lang(zh) .agent-head-wide {
    display: inline;
  }

  :root:lang(zh) .agent-head-narrow {
    display: none;
  }
}

@container agent-list (min-width: 410px) {
  .agent-head-wide {
    display: inline;
  }

  .agent-head-narrow {
    display: none;
  }
}

/*
 * 隠したグループの「非表示」の札。狭いと名前を押しつぶすので外す — 隠していることは
 * 目の印の斜線と、点線だけの中身でも分かる（2026-12-23）。
 */
@container agent-list (max-width: 299px) {
  .agent-group-hidden-label {
    display: none;
  }
}

/* さらに狭いときは数も外す（名前が 1 文字ほどになるため。数は名前のホバーに残る）。 */
@container agent-list (max-width: 249px) {
  .agent-group-count {
    display: none;
  }
}

@container agent-list (max-width: 279px) {
  .agent-list-action-label {
    display: none;
  }
}

.agent-card--dragging {
  border-color: var(--color-accent);
}

/*
 * カード drop の視覚応答（Spec 21）。対象は地図側の要素だが、効果の持ち主は
 * この画面の drop 経路なので、ここに置く（TopologyMap の style は scoped）。
 * 地図の矩形に入ったときの copy カーソルは、縦バーのアイコンの drop と共有するので
 * `style.css` の `body.kizuna-drop-target`（2026-12-07 に移した）。
 */

/* 張られなかった drop（接続済み・自分自身）への応答。無音にしない（D3）。 */
.kizuna-node.kizuna-pulse {
  animation: kizuna-pulse 0.4s ease-out;
}

@keyframes kizuna-pulse {
  0% {
    box-shadow: 0 0 0 0 var(--color-accent);
  }
  100% {
    box-shadow: 0 0 0 12px transparent;
  }
}
</style>
