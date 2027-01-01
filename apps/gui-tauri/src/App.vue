<script setup lang="ts">
/**
 * 3 ペインのルートレイアウト。
 *
 * 上: タイトルバー / 左: エージェント一覧 / 中央: サーヴァントの絆 / 右: 会話 /
 * 下: ステータスバー（時計）
 *
 * 左と中央は見出しの左端の矢印で畳める（2026-12-07）。左は稼働中のアイコンだけの縦バーになり、
 * 中央は列ごと消えて、会話ペインの左端に戻す付箋のタブが浮かぶ。規則は `lib/paneLayout.ts`。
 *
 * エージェントの設定は常駐ペインではなくモーダル（カードの鉛筆から開く）。
 * 設定は「たまに開いて書き換えるもの」で、会話やマップのように
 * 常に見ているものではない。常駐させると、いつも見るものの面積を奪う。
 *
 * # 行・列に `minmax(0, ...)` を使う理由
 *
 * `1fr` の**最小値は `auto`**、つまり中身の最小コンテンツ幅・高さである。
 * 中身が大きいとトラックが取り分を超えて伸び、グリッド全体が `h-full` を超過して
 * 下端や右端が画面外へ押し出される。実際に、会話が伸びると送信欄が画面外へ沈み、
 * 入力できなくなった。`minmax(0, 1fr)` で最小値を 0 に固定し、
 * はみ出しは各ペインの内部スクロールに引き受けさせる。
 */
import { computed, defineAsyncComponent, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";

import AgentList from "./components/AgentList.vue";
import AgentRail from "./components/AgentRail.vue";
import BlackboardPane from "./components/BlackboardPane.vue";
import ChatPanel from "./components/ChatPanel.vue";
import ErrorBoundary from "./components/ErrorBoundary.vue";
import JudgeDialog from "./components/JudgeDialog.vue";
import McpDialog from "./components/McpDialog.vue";
import OrdinanceDialog from "./components/OrdinanceDialog.vue";
import PlanWavePane from "./components/PlanWavePane.vue";
import ScheduleDialog from "./components/ScheduleDialog.vue";
import SettingsDialog from "./components/SettingsDialog.vue";
import StatsView from "./components/StatsView.vue";
import CommandApprovalDialog from "./components/CommandApprovalDialog.vue";
import RoleDialog from "./components/RoleDialog.vue";
import SkillDialog from "./components/SkillDialog.vue";
import { settleSelection, visibleAgents } from "./lib/agentGroups";
import { useHiddenGroups } from "./composables/useHiddenGroups";
import PaneSplitter from "./components/PaneSplitter.vue";
import StatusBar from "./components/StatusBar.vue";
import TitleBar from "./components/TitleBar.vue";
import ConfirmHost from "./components/ConfirmHost.vue";
import PathMenuHost from "./components/PathMenuHost.vue";
import ToastHost from "./components/ToastHost.vue";
import TopologyMap from "./components/TopologyMap.vue";
import { agentNavDelta, isNavigableFocus, nextAgentId } from "./lib/agentNav";
import { filterAgents } from "./lib/agentSearch";
import { useAgentSearch } from "./composables/useAgentSearch";
import { hasOpenOverlay, isEditableElement, isFocusChatKey } from "./lib/chatFocus";
import { isShortcutsKey } from "./lib/shortcuts";
import {
  TRAY_QUIT_EVENT,
  closeConfirmLines,
  hidesOnClose,
  singleExitConfirm,
} from "./lib/closeConfirm";
import { formatError } from "./lib/errorText";
import { centerTabLeft, paneColumns, visibleSplitters } from "./lib/paneLayout";
import { pendingWaveCount } from "./lib/wavesBadge";
import { TOUR_DONE_KEY, shouldShowTour } from "./lib/tour";
import { askConfirm } from "./composables/useConfirm";
import { useJudgeDialog } from "./composables/useJudgeDialog";
import { listenLocalDownloads, useLocalModels } from "./composables/useLocalModels";
import { useOrchestrator } from "./composables/useOrchestrator";
import { usePaneLayout } from "./composables/usePaneLayout";
import { useUiSettings } from "./composables/useUiSettings";
import type { BottomTab } from "./types";

/**
 * 初回起動のナビゲーション（2026-09-13）。初回にしか読まれないので動的 import（chunk 境界）。
 * 判定は `lib/tour.ts` の `shouldShowTour`（純関数）。
 */
const FirstRunTour = defineAsyncComponent(() => import("./components/FirstRunTour.vue"));

const { t } = useI18n();
const orchestrator = useOrchestrator();
const { state } = orchestrator;
const judgeDialog = useJudgeDialog();
const hiddenGroups = useHiddenGroups();
const agentSearch = useAgentSearch();

/**
 * 選択の落ち着き先（Spec 51 D3）。隠した瞬間に選択中だった個体は見えている先頭へ、
 * 可視 0 体なら `null`（= 空の村と同じ状態。宛先欄は「宛先を選択してください」）。
 * 個体・グループ・非表示の集合のどれが動いても同じ規則で数え直す —
 * `useOrchestrator` の「選択が一覧に無ければ先頭」を可視の集合に対して行う形。
 */
watch(
  () =>
    [
      state.agents.map((a) => `${a.id}:${a.groupId ?? ""}`).join(","),
      state.groups.map((g) => g.id).join(","),
      hiddenGroups.hidden.join(","),
    ] as const,
  () => {
    const visible = visibleAgents(state.agents, state.groups, hiddenGroups.hidden);
    const next = settleSelection(state.selectedAgentId, visible);
    if (next !== state.selectedAgentId) orchestrator.select(next);
  },
);
const { settings } = useUiSettings();

const { layout, collapse, resize, reset, expandAll, toggleCollapse } = usePaneLayout();

/**
 * 中央下段のタブ。既定は作業状況（タブ化以前からの表示を保つ）。
 * 保存しない — タブは「いま見たいもの」で、レイアウト寸法と違い次回も
 * 同じとは限らない。
 */
const bottomTab = ref<BottomTab>("waves");
/**
 * 全画面の切り替え（Spec 39 D4）。`"village"` = 3 ペイン / `"stats"` = 統計画面。
 * **保存しない**（`bottomTab` と同じ）— 起動は必ず村から。「開いただけで統計が
 * 出る」形にすると、次に来た人が村の状態を見る前に数字を見る。
 */
const view = ref<"village" | "stats">("village");

/** 村の条例ダイアログの表示状態。 */
const ordinanceOpen = ref(false);
/** 役職ダイアログの表示状態（Spec 14）。条例と同じ「村の内容物」の棚。 */
const rolesOpen = ref(false);
/** スキルのダイアログ（Spec 83）。役職の隣の棚。 */
const skillsOpen = ref(false);
const commandApprovalOpen = ref(false);
/** MCP サーバー管理ダイアログの表示状態。 */
const mcpOpen = ref(false);
/** 予定（スケジュール実行）ダイアログの表示状態。 */
const schedulesOpen = ref(false);
/** 会話ペインの帯の「直す」で開いた目標の案（Spec 93）。スケジュールのダイアログが作成欄を開く。 */
const editSuggestion = ref<string | null>(null);

function openSchedules(suggestionId?: string): void {
  editSuggestion.value = suggestionId ?? null;
  schedulesOpen.value = true;
}
/** システム設定ダイアログの表示状態（Spec 13）。 */
const settingsOpen = ref(false);
/**
 * 開くときのページ。タイトルバーからは目録の先頭（`undefined`）、「?」からは
 * ショートカット一覧。開くたびに入れ直すので、前に開いたページは引き継がない。
 */
const settingsPage = ref<"shortcuts" | undefined>(undefined);

function openSettings(page?: "shortcuts"): void {
  settingsPage.value = page;
  settingsOpen.value = true;
}

/**
 * 初回起動のナビゲーション。**`state.ready` が立ってから 1 回だけ判定する** —
 * `ready` は `refreshAll()` の後に立つので、テンプレートとサーヴァントの数は揃っている。
 * 立つ前に数えると空の村に見え、使い込んだ村にも案内が出る。
 */
const showTour = ref(false);
function decideTour(): void {
  let done = false;
  try {
    done = !!localStorage.getItem(TOUR_DONE_KEY);
  } catch {
    return; // storage が読めない環境では出さない（印も立てられないので毎回出てしまう）
  }
  showTour.value = shouldShowTour({
    done,
    templateCount: state.templates.length,
    agentCount: state.agents.length,
  });
  if (!showTour.value && !done) {
    // 既に使っている人には出さない。**印だけ立てる** — 次に空の村へ戻しても出さないため。
    try {
      localStorage.setItem(TOUR_DONE_KEY, "1");
    } catch {
      /* 書けなくても実害は無い */
    }
  }
}
watch(
  () => state.ready,
  (ready) => {
    if (ready) decideTour();
  },
  { immediate: true },
);

/** 案内をもう一度（システム設定 ＞ ユーザーインターフェース ＞ 案内）。**設定を閉じてから**出す — 対象の要素はダイアログの下に居る。 */
function replayTour(): void {
  settingsOpen.value = false;
  view.value = "village";
  showTour.value = true;
}

/**
 * 案内を出すときは畳んだペインを開く（2026-12-07）。案内は一覧の見出しのボタンや絆の地図を
 * 照らすので、畳んだままだと照らす要素が無い（印の無い歩は画面の中央に小さな丸が出るだけ）。
 * 初回の案内と呼び直しの 2 つの入口が同じ `showTour` を立てるので、ここ 1 箇所で開く。
 */
watch(showTour, (shown) => {
  if (shown) expandAll();
});

/**
 * 列は `lib/paneLayout.ts` の `paneColumns` が組む（2026-12-07 — 左と中央を畳めるようにした）。
 * 畳んだペインの隣の仕切りは `visibleSplitters` で消し、列もその分だけ減る（2 つは同じ規則の表裏）。
 */
const columns = computed(() => paneColumns(layout, collapse));
const splitters = computed(() => visibleSplitters(collapse));
/** 中央を戻す付箋のタブの左端 = 会話ペインの左端（列と同じ数から組む）。 */
const centerTabX = computed(() => centerTabLeft(layout, collapse));
// 畳んだ中央に計画の確認待ちがあれば、付箋のタブに件数の印を出す（2026-12-10）。編集パネルは中央の
// 下段に住むので、畳んでいる間は「作業状況」タブの印も見えない。数えるのは下段のタブと同じ 1 実装。
const centerTabPending = computed(() => pendingWaveCount(state.planWaves));
const centerTabTitle = computed(() =>
  centerTabPending.value > 0
    ? t("paneToggle.expandPending", { count: centerTabPending.value })
    : t("paneToggle.expand.center"),
);

/** 中央ペインの上下分割（Spec 08）。上段 = サーヴァントの絆 / 下段 = 黒板・作業状況のタブ。 */
const centerRows = computed(
  () => `minmax(0, 1fr) 2px ${layout.bottomHeight}px`,
);

/**
 * 閉じる前の確認（2026-08-08 利用者要望）。**既定 ON で、ON なら常に聞く。**
 *
 * `preventDefault()` のあと **`destroy()` を呼ぶ** — `close()` だと
 * 同じイベントがもう一度発火して**無限ループ**になる
 * （capability に `core:window:allow-destroy` を足したのはこのため）。
 *
 * ここに置くのは、**中身が村の状態を要る**から（稼働中の数・扉の開閉）。
 * 判定は純関数（`closeConfirmLines` / `hidesOnClose`）に出し、ここは訳語を引いて繋ぐだけ。
 *
 * **トレイ常駐（Spec 69）**: 「閉じるとトレイに隠れる」が ON で組み立て済みなら、✕ は窓を隠すだけで
 * 確認は出さない（何も止まらない）。**窓を隠すのはこの 1 箇所だけ**（`launch_exit_contract` 2）。
 * 確認はトレイの「終了」（`TRAY_QUIT_EVENT`）に掛かる。
 */
async function confirmExit(): Promise<boolean> {
  const lines = closeConfirmLines({
    runningAgents: state.agents.filter((a) => a.status === "running").length,
    mcpListening: state.mcpHost?.listening === true,
    downloading: downloading.value,
  });
  return askConfirm({
    title: t("closeConfirm.title"),
    message: lines.map((line) => t(line.key, line.params ?? {})).join("\n"),
    confirmLabel: t("closeConfirm.confirm"),
    cancelLabel: t("closeConfirm.cancel"),
    // **飛行中のターンは戻らない。** 初期フォーカスを取り消し側へ寄せる。
    danger: true,
  });
}

/**
 * 終了の確認（✕・OS の閉じる要求・トレイの「終了」が**この 1 つを共有する**。#21）。
 *
 * **確認を出している間は 2 回目を積まない**（`askConfirm` は待ち行列なので、積むと確認が 2 つ並ぶ）。
 * 2 回目は `null` で返る。他の確認が先に出ていれば、それに答えた後に出る — 他の確認を取り消すと、
 * 別の操作の答えを黙って「取り消し」に変えることになる。
 */
const confirmExitOnce = singleExitConfirm(confirmExit);

/** 閉じる要求の購読の解除（開発時の HMR で二重に登録しないため。トレイの「終了」と同じ扱い）。 */
let unlistenCloseRequested: (() => void) | null = null;

async function registerCloseGuard(): Promise<void> {
  const win = getCurrentWindow();
  unlistenCloseRequested = await win.onCloseRequested(async (event) => {
    if (
      hidesOnClose({
        minimizeToTray: state.startup?.minimizeToTray === true,
        ready: state.ready,
        failed: state.initError !== null,
      })
    ) {
      event.preventDefault();
      await win.hide();
      return;
    }
    if (!settings.confirmClose) return;
    // 答えを待つ前に止める。確認中（`null`）に返ったときも窓は閉じない。
    event.preventDefault();
    if ((await confirmExitOnce()) === true) await win.destroy();
  });
}

/**
 * トレイの「終了」（Spec 69 D2。Rust の `tray.rs` が窓を出してから送る）。
 * 確認は ✕ と同じ `confirmExitOnce` を通る — 確認を出している間に押されても 2 つ目を積まない。
 */
async function onTrayQuit(): Promise<void> {
  const win = getCurrentWindow();
  if (!settings.confirmClose) {
    await win.destroy();
    return;
  }
  if ((await confirmExitOnce()) === true) await win.destroy();
}

let unlistenTrayQuit: (() => void) | null = null;

/** ローカルのモデルの取得の進み（Spec 86）。閉じる確認が読むので、ダイアログを開いていなくても聴く。 */
const { downloading } = useLocalModels();
let unlistenLocalDownloads: (() => void) | null = null;

async function registerTrayQuit(): Promise<void> {
  unlistenTrayQuit = await listen(TRAY_QUIT_EVENT, () => void onTrayQuit());
}

/**
 * Alt + ↑↓ でサーヴァント一覧の選択を移す（マイルストーン 8）。
 *
 * **窓ごと聴くのは、入力欄にフォーカスがあるときも効かせるため**（利用者の要件 —
 * 「入力欄にフォーカスしている状態で切り替えられないと、あまり意味がない」）。
 * ゆえに**どこで効かせないか**は `isNavigableFocus` の閉じた許容が決める。
 *
 * 規則は `lib/agentNav.ts` の純関数 3 本で、ここは配線だけ。
 */
function onNavKey(event: KeyboardEvent): void {
  const delta = agentNavDelta(event);
  if (delta === null) return;
  if (!isNavigableFocus(document.activeElement)) return;

  // 隠したグループの個体は巡らない（Spec 51 D3。可視 0 体なら null で何もしない）。
  // 一覧を絞り込んでいる間は、当たった個体の中だけを巡る（画面に出ていない個体へ飛ばない）。
  const next = nextAgentId(
    filterAgents(
      visibleAgents(state.agents, state.groups, hiddenGroups.hidden),
      state.roles,
      agentSearch.query.value,
    ),
    state.selectedAgentId,
    delta,
  );
  if (next === null) return;
  // 入力欄では Alt+↑↓ が段落移動になる環境があるので、拾ったら必ず止める。
  event.preventDefault();
  orchestrator.select(next);
}

/**
 * 「/」で会話の入力欄へ移る（2026-09-14 利用者要望）。規則は `lib/chatFocus.ts`、ここは配線だけ。
 *
 * **奪ってよいのは、どこにも打ち込めない状態のときだけ** — 入力できる要素にフォーカスが
 * あるとき・覆いの層（ダイアログ・確認・案内）が出ているとき・統計画面のとき
 * （入力欄は `v-show` で隠れている）は、何もしない。
 */
function onFocusChatKey(event: KeyboardEvent): void {
  if (!isFocusChatKey(event)) return;
  if (view.value !== "village" || showTour.value) return;
  if (isEditableElement(document.activeElement)) return;
  if (hasOpenOverlay(document)) return;
  const input = document.querySelector<HTMLTextAreaElement>("textarea[data-chat-input]");
  // 宛先が無いと入力欄は disabled。フォーカスできないので「/」も奪わない。
  if (input === null || input.disabled) return;
  event.preventDefault();
  input.focus();
}

/**
 * 「?」でショートカット一覧（システム設定のページ）を開く（2026-10-27）。規則は `lib/shortcuts.ts`。
 *
 * **奪う条件は「/」と同じ** — 入力できる要素にフォーカスがあるときは文字として打たれる
 * べきで、覆いの層が出ているとき・統計画面のとき（タイトルバーの設定の入口が `disabled`）・
 * 案内の最中は何もしない。
 */
function onShortcutsKey(event: KeyboardEvent): void {
  if (!isShortcutsKey(event)) return;
  if (view.value !== "village" || showTour.value) return;
  if (isEditableElement(document.activeElement)) return;
  if (hasOpenOverlay(document)) return;
  event.preventDefault();
  openSettings("shortcuts");
}

onMounted(() => {
  void orchestrator.init();
  // 失敗しても画面は使える（確認が付かないだけ）。閉じられなくなるほうが害が大きい。
  void registerCloseGuard().catch(() => undefined);
  void registerTrayQuit().catch(() => undefined);
  void listenLocalDownloads()
    .then((stop) => (unlistenLocalDownloads = stop))
    .catch(() => undefined);
  window.addEventListener("keydown", onNavKey);
  window.addEventListener("keydown", onFocusChatKey);
  window.addEventListener("keydown", onShortcutsKey);
});

onBeforeUnmount(() => {
  unlistenCloseRequested?.();
  unlistenTrayQuit?.();
  unlistenLocalDownloads?.();
  window.removeEventListener("keydown", onNavKey);
  window.removeEventListener("keydown", onFocusChatKey);
  window.removeEventListener("keydown", onShortcutsKey);
});
</script>

<template>
  <div class="flex h-full flex-col overflow-hidden bg-surface-0 text-ink">
  <TitleBar
    :stats-active="view === 'stats'"
    @open-ordinance="ordinanceOpen = true"
    @open-roles="rolesOpen = true"
    @open-skills="skillsOpen = true"
    @open-command-approval="commandApprovalOpen = true"
    @open-mcp="mcpOpen = true"
    @open-schedules="openSchedules()"
    @open-settings="openSettings()"
  />
  <!--
    統計画面（Spec 39 D4）は 3 ペインを丸ごと差し替える。**グリッドは v-show で
    DOM に残す** — v-if で外すと入力欄の途中の文・スクロール位置・選択中の個体が
    捨てられる。StatsView は v-if（開いている間だけ sessionStats を叩く）。
  -->
  <StatsView v-if="view === 'stats'" @close="view = 'village'" />
  <div
    v-show="view === 'village'"
    class="grid relative min-h-0 flex-1 overflow-hidden"
    :style="{ gridTemplateColumns: columns }"
  >
    <!--
      各区画をエラー境界で包む。1 区画の描画失敗がアプリ全体を白紙にすると、
      再起動するまで何も読めなくなる（会話ログが消えて再起動が要る、という形で
      実際に起きた）。落ちた区画だけを差し替え、残りは生かす。
    -->

    <!--
      左ペイン: エージェント一覧。畳むと稼働中のアイコンだけの縦バー（2026-12-07）。
      **一覧は v-show で DOM に残す** — 外すと追加フォームの途中の名前や、ドラッグの部品が
      作り直しになる。縦バーは軽いので v-if。
    -->
    <aside class="min-w-0 overflow-hidden">
      <ErrorBoundary :label="$t('app.regions.agentList')">
        <AgentList v-show="!collapse.left" />
        <AgentRail v-if="collapse.left" />
      </ErrorBoundary>
    </aside>

    <!-- 畳んだペインの隣の仕切りは出さない（`visibleSplitters`。列も `paneColumns` が減らす）。 -->
    <PaneSplitter
      v-show="splitters.left"
      direction="col"
      :label="$t('app.splitters.left')"
      @delta="(px) => resize('leftWidth', px)"
      @reset="reset"
    />

    <!--
      中央ペイン: 上段 = サーヴァントの絆（空間の今）/ 下段 = タブ切り替え。
      下段は 黒板（共有作業メモ）と 作業状況（依頼の盤 — 時間の痕。Spec 88）。
    -->
    <!--
      中央を畳むと列ごと消える（2026-12-07。利用者裁定 — 戻す口は会話ペインの左端の付箋のタブ）。
      **絆の地図は v-show で残す**（視点と選択が作り直しにならない。統計画面と同じ扱い）。
      **下段は v-if で外す** — 黒板は表示中 10 秒ごとに読み直すので、見えない間は止める。
    -->
    <main
      v-show="!collapse.center"
      class="grid min-w-0 overflow-hidden"
      :style="{ gridTemplateRows: centerRows }"
    >
      <section class="min-h-0 overflow-hidden">
        <ErrorBoundary :label="$t('app.regions.map')">
          <TopologyMap />
        </ErrorBoundary>
      </section>

      <!-- 仕切りは下段ペインの上端にあるので、下へ動かすと高さが縮む。 -->
      <PaneSplitter
        direction="row"
        :label="$t('app.splitters.bottom')"
        @delta="(px) => resize('bottomHeight', px, -1)"
        @reset="reset"
      />

      <!-- data-tour: 初回の案内が黒板と作業状況をまとめて照らす。 -->
      <section v-if="!collapse.center" class="min-h-0 overflow-hidden" data-tour="board">
        <ErrorBoundary
          :label="bottomTab === 'waves' ? $t('app.regions.waves') : $t('app.regions.blackboard')"
        >
          <PlanWavePane
            v-if="bottomTab === 'waves'"
            :active-tab="bottomTab"
            @select-tab="bottomTab = $event"
          />
          <BlackboardPane
            v-else
            :active-tab="bottomTab"
            @select-tab="bottomTab = $event"
          />
        </ErrorBoundary>
      </section>
    </main>

    <!-- 右ペインは左端につまみがあるので、右へ動かすと幅が縮む。中央を畳んでいる間は残りを全部使うので出さない。 -->
    <PaneSplitter
      v-show="splitters.right"
      direction="col"
      :label="$t('app.splitters.right')"
      @delta="(px) => resize('rightWidth', px, -1)"
      @reset="reset"
    />

    <!-- 右ペイン: 会話 -->
    <aside class="min-w-0 overflow-hidden">
      <ErrorBoundary :label="$t('app.regions.chat')">
        <ChatPanel
          @open-command-approval="commandApprovalOpen = true"
          @open-schedules="openSchedules"
        />
      </ErrorBoundary>
    </aside>

    <!--
      畳んだ中央を戻す付箋のタブ（2026-12-07）。会話ペインの左端（`centerTabLeft`）に、見出し行（38px）の
      少し下へ浮かせる。**列を取らない**（`absolute`）ので、グリッドの列と子の対応には入らない。
      会話の行は読む幅（`.chat-measure`）で中央に寄るので、ペインが広い間は行に重ならない。
    -->
    <button
      v-if="collapse.center"
      type="button"
      class="center-tab absolute top-[50px] z-20 flex flex-col items-center gap-1.5 rounded-r-lg border border-l-0 bg-surface-2 px-1 py-2 text-[11px] shadow-md transition-colors hover:border-accent/60 hover:text-accent focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-accent"
      :class="centerTabPending > 0 ? 'border-accent/60 text-accent' : 'border-line text-ink-dim'"
      :style="{ left: `${centerTabX}px` }"
      :title="centerTabTitle"
      :aria-label="centerTabTitle"
      aria-expanded="false"
      :data-pending="centerTabPending > 0 ? centerTabPending : undefined"
      data-center-tab
      @click="toggleCollapse('center')"
    >
      <svg
        class="size-3.5 shrink-0 text-accent"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-width="2"
        stroke-linecap="round"
        stroke-linejoin="round"
        aria-hidden="true"
      >
        <path d="m6 17 5-5-5-5" />
        <path d="m13 17 5-5-5-5" />
      </svg>
      <span class="tracking-widest whitespace-nowrap [writing-mode:vertical-rl]" aria-hidden="true">{{
        $t("paneToggle.tabLabel")
      }}</span>
      <!-- 計画の確認待ちの件数。丸めない（下段の「作業状況」タブの印と同じ形）。 -->
      <span
        v-if="centerTabPending > 0"
        data-center-tab-pending
        class="rounded-full bg-accent px-1.5 text-[10px] font-semibold text-surface-0"
        aria-hidden="true"
      >{{ centerTabPending }}</span>
    </button>
  </div>

  <!--
    **全画面の層はグリッドの外に置く**（Spec 39 P3 の退行の処方）。
    トースト・確認ダイアログ・各ダイアログ・初期化の覆いはどれも `fixed` だが、
    **`display: none` の親の中では `fixed` でも描画されない** — 統計画面へ
    切り替えるとグリッドが `v-show` で消えるので、内側に置くと「開いたのに
    見えず、村へ戻ると現れる」になる。**確認ダイアログが出ないと窓が閉じられない**
    （`askConfirm` の Promise が解決しない）ので、実害はダイアログの見え方に留まらない。
  -->
  <ToastHost />
  <!-- 確認ダイアログ（はい／いいえ）。ブラウザの confirm() は使わない —
       WebView のネイティブダイアログは localhost を名乗る。 -->
  <ConfirmHost />
  <PathMenuHost />

  <OrdinanceDialog v-if="ordinanceOpen" @close="ordinanceOpen = false" />

  <RoleDialog v-if="rolesOpen" @close="rolesOpen = false" />
  <SkillDialog v-if="skillsOpen" @close="skillsOpen = false" />
  <CommandApprovalDialog
    v-if="commandApprovalOpen"
    @close="commandApprovalOpen = false"
  />

  <McpDialog v-if="mcpOpen" @close="mcpOpen = false" />

  <ScheduleDialog v-if="schedulesOpen" :edit-suggestion="editSuggestion" @close="schedulesOpen = false" />

  <SettingsDialog
    v-if="settingsOpen"
    :initial-page="settingsPage"
    @close="settingsOpen = false"
    @show-tour="replayTour"
  />

  <!-- 判断役の編集（Spec 62 D10）。入口は左ペインと地図の 2 つなので、ここに 1 つだけ置く。 -->
  <JudgeDialog v-if="judgeDialog.openId.value" :key="judgeDialog.openId.value" :judge-id="judgeDialog.openId.value" @close="judgeDialog.close()" />

  <!-- 初回起動のナビゲーション。z は 55（ダイアログ 40 の上・確認とトースト 60 の下）。 -->
  <FirstRunTour v-if="showTour" @close="showTour = false" />

  <!--
    初期化中の覆い。空の 3 ペインを見せて「壊れている」と誤解させない。
    バックエンドの初期化（MCP 接続を含む）はバックグラウンドで走っており、
    10 秒を超えることがある — その間ここがブロック画面として立つ。
    Vue がマウントするまでの最初の一瞬は index.html 側の同じ見た目の
    スプラッシュが出ており、継ぎ目なくこの覆いへ引き継がれる。

    ただし失敗したときは覆いのまま据え置かない。読み込み中と初期化失敗が
    同じ見た目になると、待てば直るのか壊れているのかを区別する手段が消える。
  -->
  <div
    v-if="!state.ready"
    class="fixed inset-0 z-50 flex flex-col items-center justify-center gap-3 bg-surface-0 px-8 text-center"
  >
    <template v-if="state.initError">
      <p class="font-medium text-fail">{{ $t("app.bootFailed") }}</p>
      <p class="selectable max-w-lg text-[12px] text-ink-dim">
        {{ formatError(state.initError) }}
      </p>
      <p
        v-if="state.initError.detail"
        class="selectable max-w-lg text-[11px] text-ink-dim opacity-70"
      >
        {{ state.initError.detail }}
      </p>
      <button
        v-if="state.initError.code !== 'BOOT_FAILED'"
        class="mt-2 rounded bg-accent px-4 py-1.5 text-[12px] font-medium text-surface-0"
        @click="orchestrator.init()"
      >
        {{ $t("app.retry") }}
      </button>
    </template>
    <template v-else>
      <span class="boot-spinner" aria-hidden="true" />
      <!-- index.html と同じ小さい 1 行（2026-09-19 利用者裁定）。色は標準色で、テーマに追従する。
           見える文字は英語だけ（起動画面は言語を選ばない裁定）、読み上げは表示言語。 -->
      <span
        class="font-mono text-[12px] text-accent"
        role="img"
        :aria-label="$t('app.booting')"
      >starting up...</span>
      <p class="text-[11px] text-ink-dim opacity-60">
        {{ $t("app.bootingHint") }}
      </p>
    </template>
  </div>

  <!--
    フッターのステータスバー。今は時計だけ。**グリッドの外**（flex 列の末尾）に
    置くのは、3 ペインの分割規則（`minmax(0, 1fr)` と仕切り）に巻き込まないため。
    `shrink-0` なので、縮むのは上のグリッド側。
  -->
  <StatusBar
    :stats-active="view === 'stats'"
    @toggle-stats="view = view === 'stats' ? 'village' : 'stats'"
  />
  </div>
</template>
