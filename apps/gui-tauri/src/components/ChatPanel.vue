<script setup lang="ts">
/**
 * 右ペイン: 会話。吹き出し形式（LINE 型）で読む。
 *
 * # なぜ吹き出しか
 *
 * 前身は表形式のログだったが、**誰が誰に言ったか**を目で追う作業が重かった。
 * 吹き出しは左右で話者を分け、連続する発言をまとめられるので、
 * 会話としての流れがそのまま形になる。
 *
 * # ただし宛先は落とさない
 *
 * 一般的なチャット UI は 1 対 1 を前提にするが、ここは**オーケストレーション**の
 * 画面である。エージェント同士の発話は「誰から誰へ」が本質的な情報なので、
 * 吹き出しの外側に宛先と hop を残す。会話らしさのために情報を捨てない。
 */
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch } from "vue";
import { Translation as I18nT, useI18n } from "vue-i18n";
import { openUrl } from "@tauri-apps/plugin-opener";

import { isOpenableLink } from "../lib/links";

import ChatInput from "./ChatInput.vue";
import GroundingNote from "./GroundingNote.vue";
import ThinkingNote from "./ThinkingNote.vue";
import RelativeTime from "./RelativeTime.vue";
import { steeredRound } from "../lib/steerMark";
import { isLongPrompt } from "../lib/longPrompt";
import { dispatchHeadline, isSystemDispatch } from "../lib/systemDispatch";
import {
  findMatches,
  initialCurrent,
  isChatSearchKey,
  matchRanges,
  normalizeQuery,
  stepCurrent,
  type Searchable,
} from "../lib/chatSearch";
import { hasOpenOverlay } from "../lib/chatFocus";
import { roundBadge, type RoundBadge } from "../lib/typingRound";
import { isOpenSession } from "../lib/sessionScope";
import { isNearBottom } from "../lib/chatScroll";
import { filterAfterSend, type ChatFilter } from "../lib/chatFilter";
import { usePathMenu } from "../composables/usePathMenu";
import { approvalBanner } from "../lib/approvalBanner";
import { suggestionBanner } from "../lib/goalSuggestions";
import { proposalBanner } from "../lib/proposalBanner";
import GoalSuggestionBanner from "./GoalSuggestionBanner.vue";
import SessionDialog from "./SessionDialog.vue";
import CausalTimelineDialog from "./CausalTimelineDialog.vue";
import ImagePreview from "./ImagePreview.vue";
import { usageLines } from "../lib/agentUsage";
import { avatarHue as hueOfName, avatarInitial } from "../lib/avatar";
import {
  buildTimeline,
  collapseRows,
  formatToolArgs,
  groupToolRuns,
  isSystemNotice,
  reasonDisplay,
  sameEndpoint,
  type ChatRow,
  type DisplayEntry,
  type ReasonDisplay,
  type TimelineEntry,
  type ToolRun,
} from "../lib/chatRows";
import { groundingView, type GroundingView } from "../lib/grounding";
import { thinkingView, type ThinkingView } from "../lib/thinkingNote";
import { isPresenceNotice } from "../lib/presenceNotice";
import { toolLabel, type ToolLabel } from "../lib/toolLabel";
import { renderMarkdownCached } from "../lib/markdown";
import { askConfirm } from "../composables/useConfirm";
import { useChatClear } from "../composables/useChatClear";
import { useOrchestrator } from "../composables/useOrchestrator";
import { useToolCallDetails } from "../composables/useToolCallDetails";
import { useUiSettings } from "../composables/useUiSettings";
import { useHiddenGroups } from "../composables/useHiddenGroups";
import { visibleAgents } from "../lib/agentGroups";
import { getToolCall, readAttachment } from "../lib/ipc";
import { attachmentMime, kindOfFormat, type PendingAttachment } from "../lib/attachment";
import { canReattachFrom } from "../lib/attachmentList";
import { createAttachmentUrlCache } from "../lib/attachmentUrls";
import type { AttachmentKind } from "../lib/carries";
import type { Attachment } from "../types";
import type { AgentId, AgentMessage, AgentSnapshot, Endpoint, QuotedMessage } from "../types";

const { t } = useI18n();
const orchestrator = useOrchestrator();
const { state } = orchestrator;

/** 承認画面を開くのは親（タイトルバーの「コマンド承認」と同じ入口を開く）。 */
const emit = defineEmits<{
  (e: "open-command-approval"): void;
  /** スケジュールのダイアログを開く（提案があれば「目標」のタブから開く）。 */
  /** スケジュールのダイアログを開く。id があれば、その目標の案を直す欄から（Spec 93）。 */
  (e: "open-schedules", suggestionId?: string): void;
}>();

/**
 * コマンドの承認待ちの帯（2026-10-19）。入力欄の上に、承認待ちがある間だけ出す。
 * 件数は `run` が呼ばれるたびに取り直されている投影を読むだけ（`lib/approvalBanner.ts`）。
 */
const approval = computed(() => approvalBanner(state.commandRequests));

/**
 * 担当が出した「次の回」の提案の帯（Spec 92）。承認待ちの提案がある間だけ、入力欄の上に出す。
 * **帯の中で承認と却下を押せる**（提案は日時と依頼文だけなので帯に収まる。`lib/proposalBanner.ts`）。
 */
const proposal = computed(() => proposalBanner(state.goals, state.agents, state.goalSuggestions.length));
/** 「全文」を開いている提案（目標と提案した時刻の組。置き換わると閉じる）。 */
const proposalOpened = ref<string | null>(null);
const proposalKey = computed(() => (proposal.value ? `${proposal.value.goalId}:${proposal.value.proposedAtMs}` : ""));
/** 目標の案の帯（Spec 93）。帯は村全体で 1 つなので、次の回の提案がある間は出ない。 */
const suggestion = computed(() => suggestionBanner(state.goals, state.goalSuggestions, state.agents));
/** 承認か却下の IPC が走っている間（二度押しを止める）。 */
const proposalBusy = ref(false);

async function approveProposal(goalId: string): Promise<void> {
  if (proposalBusy.value) return;
  proposalBusy.value = true;
  try {
    await orchestrator.approveGoalProposal(goalId, settings.proposalContinueSession);
  } finally {
    proposalBusy.value = false;
  }
}

async function rejectProposal(goalId: string): Promise<void> {
  if (proposalBusy.value) return;
  proposalBusy.value = true;
  try {
    await orchestrator.rejectGoalProposal(goalId);
  } finally {
    proposalBusy.value = false;
  }
}

/** 提案の日時（目標のタブと同じ書式）。 */
function proposalTime(ms: number): string {
  return new Date(ms).toLocaleString("ja-JP", {
    month: "numeric",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}
const { settings } = useUiSettings();
const chatClear = useChatClear();

const scroller = ref<HTMLElement | null>(null);
/** 会話の絞り込み（見出しの右端）。空文字は「すべて」。絞り込みの外へ送ると戻る（`send`）。 */
const filterAgentId = ref<ChatFilter>("");

/**
 * 末尾が見えているか（2026-11-08）。**最新へ飛ぶボタンはこれが偽のときだけ出る。**
 * 判定は新しい行への追従と同じ `isNearBottom`（`lib/chatScroll.ts`）— ボタンが出ていることと
 * 追従が止まっていることを一致させる。スクロールのたびと、行の出入りの後に取り直す。
 */
const atBottom = ref(true);

const pathMenu = usePathMenu();
/** 発言した個体の作業フォルダ（投影から）。個体でない・作業フォルダが無いなら `null`。 */
function workDirOfSender(message: AgentMessage): string | null {
  if (message.from.kind !== "agent") return null;
  const id = message.from.id;
  return state.agents.find((a) => a.id === id)?.workDir ?? null;
}
function syncAtBottom(): void {
  const el = scroller.value;
  if (el) atBottom.value = isNearBottom(el);
}
function jumpToLatest(): void {
  const el = scroller.value;
  if (el) el.scrollTo({ top: el.scrollHeight, behavior: "smooth" });
}

/** 送信の宛先。左ペインまたはサーヴァントの絆で選んだ 1 体。 */
const hiddenGroups = useHiddenGroups();
/**
 * 絞り込みの選択肢（Spec 51 D3）。隠したグループの個体は出さない —
 * 宛先も一覧の選択なので、見えていない相手は選べない。**会話の行は隠さない**
 * （名前解決は `state.agents` のまま。委譲・転送で隠れた個体の発話は普通に出る）。
 */
const filterableAgents = computed(() =>
  visibleAgents(state.agents, state.groups, hiddenGroups.hidden),
);

const targetAgent = computed(
  () => state.agents.find((a) => a.id === state.selectedAgentId) ?? null,
);

/** 送信可能か。停止中のエージェントへは投げられない。 */
const canSend = computed(() => targetAgent.value?.status === "running");

/**
 * 宛先のテンプレート（Spec 49 の輪の分母 `contextLength` を引くため）。
 * `state.templates` から `modelTemplateId` で引く — IPC は要らない。引けなければ
 * `null` で、輪は出ない（`model: "<unknown>"` の作法と同じ。無いものを 0% にしない）。
 */
const targetTemplate = computed(() => {
  const agent = targetAgent.value;
  if (!agent) return null;
  return state.templates.find((t) => t.id === agent.modelTemplateId) ?? null;
});

/** 送信できない理由。押せないボタンに理由を添えないと、故障と区別がつかない。 */
const blockedReason = computed(() => {
  if (!targetAgent.value) return t("chat.selectTarget");
  return t("chat.notRunning", { name: targetAgent.value.name });
});

/** 入力欄のプレースホルダ。 */
const placeholder = computed(() =>
  targetAgent.value
    ? t("chat.sendTo", { name: targetAgent.value.name })
    : t("chat.selectTarget"),
);

/** エンドポイントの表示名。 */
function label(endpoint: Endpoint): string {
  switch (endpoint.kind) {
    case "user":
      // 呼び名（Spec 19）を設定していればそれを出す。**設定したら言語に追従しない** —
      // サーヴァントが読む封筒と画面で同じ送り手が違う名前になると、会話が噛み合わない。
      // 未設定のときだけ言語に追従する（`chat.you`）。
      return state.userName ?? t("chat.you");
    case "system":
      // 「システム」ではなくアプリ名を名乗る。入退室通知などは
      // 匿名の機械音声ではなく、場（Fuseforks）そのものの声として出す。
      return "Fuseforks";
    case "agent":
      return state.agents.find((a) => a.id === endpoint.id)?.name ?? endpoint.id;
    case "external":
      // 外部の MCP クライアント（Spec 25）。人が呼び名を設定していればそれ、
      // 無ければ**呼び出し側の名乗り**へ落ちる（コアの `external_label` と
      // 同じ規則 — 封筒と画面で違う名前になると会話が噛み合わない）。
      // 種別はバッジが示すので、名前を二重に飾らない。
      return state.externalName ?? endpoint.client;
  }
}

/**
 * 外部の LLM からの依頼か（Spec 25）。
 *
 * **利用者の発話と見分けが付く必要がある** — 会話ログを後から読む人にとって、
 * 「自分が頼んだこと」と「外の道具が頼んだこと」は別の出来事。
 */
function isExternal(message: AgentMessage): boolean {
  return message.from.kind === "external";
}

/** アバターに出す 1 文字。 */
function initial(endpoint: Endpoint): string {
  return avatarInitial(label(endpoint));
}

/** アバターの色。規則は 3 画面共通（lib/avatar.ts）。 */
function avatarHue(endpoint: Endpoint): string {
  return hueOfName(label(endpoint));
}

/** サーヴァントのアイコンのホバー。名前の下に、起動してからのトークンを並べる。 */
function agentTitle(agent: AgentSnapshot): string {
  return [agent.name, ...usageLines(agent).map((line) => t(line.key, line.params))].join("\n");
}

/** 発言のアイコンのホバー。数字を持つのはサーヴァントだけで、ほかは名前だけ。 */
function avatarTitle(endpoint: Endpoint): string {
  if (endpoint.kind !== "agent") return label(endpoint);
  const agent = state.agents.find((a) => a.id === endpoint.id);
  return agent ? agentTitle(agent) : label(endpoint);
}

/** 設定されたアイコン。無ければ頭文字の円にフォールバックする。 */
function iconFor(endpoint: Endpoint): string | null {
  switch (endpoint.kind) {
    case "agent":
      return state.icons[endpoint.id] ?? null;
    // 利用者のアイコン（Spec 19）。置き場は違う（`user/icon.webp`）が、
    // 表示側の扱いはエージェントと同じ object URL。
    case "user":
      return state.userIcon;
    // Fuseforks（場そのものの声）にはアイコンを持たせない。
    case "system":
      return null;
    // 外部クライアントは**専用の**アイコン（Spec 25）。**利用者のアイコンを
    // 流用しない** — 流用すると、外の道具が頼んだことが自分の依頼に見える。
    // 専用に持たせるのは逆で、区別を強くする側に働く。
    case "external":
      return state.externalIcon;
  }
}

/**
 * 表示クリアの境界（2026-08-08）。**この時刻以前は出さない。**
 * 中身は消していないので、`state.messages` は素通しのまま。
 */
const clearedAt = computed(() => chatClear.clearedAt(state.currentSessionId));

/** クリアで隠れている発話の数。0 なら案内の行ごと出さない。 */
const hiddenByClear = computed(
  () => state.messages.filter((m) => m.tsMs <= clearedAt.value).length,
);

const visible = computed(() =>
  state.messages.filter((m) => {
    // 3 つは直交する。絞り込みは宛先、クリアは時刻、入退室は種別で切る。
    if (m.tsMs <= clearedAt.value) return false;
    if (!settings.showPresenceNotices && isPresenceNotice(m)) return false;
    if (!filterAgentId.value) return true;
    return (
      (m.from.kind === "agent" && m.from.id === filterAgentId.value) ||
      (m.to.kind === "agent" && m.to.id === filterAgentId.value)
    );
  }),
);

/**
 * 表示クリアを実行する。**境界は「いま見えている最後の行の時刻」** で、
 * `Date.now()` は使わない — 壁時計だと押した瞬間に届いた発話が境界の
 * どちら側に落ちるか実行のたびに変わる。
 *
 * 発話とツール実行の両方を見るのは、時間軸に両方が並んでいるから
 * （片方だけで境界を決めると、もう片方が 1 件だけ残る）。
 */
function clearChatView(): void {
  const last = Math.max(
    0,
    ...state.messages.map((m) => m.tsMs),
    ...state.toolRuns.map((run) => run.tsMs),
  );
  if (last > 0) chatClear.clear(state.currentSessionId, last);
}

/**
 * 表示行。同報・fan-out で複製された発話は 1 行に畳まれる。
 * 規則は lib/chatRows.ts（純関数、単体テスト付き）。
 */
const rows = computed<ChatRow[]>(() => collapseRows(visible.value));

/**
 * 表示中のツール実行。エージェント絞り込みに追従させる。
 *
 * 発話だけを見ていると、エージェントが何をしたかは分からない —
 * ツールの結果はプロンプトの中で消えるので、会話ログには現れない。
 * 「黙って副作用だけ起きた」状態と区別できるようにするための行。
 */
const visibleToolRuns = computed(() =>
  state.toolRuns.filter(
    (run) =>
      // 発話と同じ境界で切る。片方だけ残ると、消したはずの周のツール行が
      // 宙に浮いて並ぶ。
      run.tsMs > clearedAt.value &&
      (!filterAgentId.value || run.agentId === filterAgentId.value),
  ),
);

/** 発話とツール実行を時系列に混ぜた 1 本の並び。規則は lib/chatRows.ts。 */
const timeline = computed<TimelineEntry[]>(() =>
  buildTimeline(rows.value, visibleToolRuns.value),
);

/**
 * 開いているまとまりの鍵（Spec 57 D8）。保存しない — 既定は畳んだ状態で、
 * 開いたまとまりは鍵（先頭の行の `callId`）が変わらない限り開いたまま。
 */
const openedGroups = ref(new Set<string>());

/**
 * いま処理中の個体。**絞り込みに関わらず全員を見る** — 束ねの規則 2
 * （処理中の個体の行は畳まない）は、その個体の行が画面にあるかどうかとは独立。
 */
const busyAgents = computed(
  () => new Set<AgentId>(Object.keys(state.typing).filter((id) => state.typing[id])),
);

/**
 * 実際に描く並び。連続するツール行を束ねた後の形（規則は lib/chatRows.ts）。
 * 畳んでいるまとまりの行はここに居らず、開いているまとまりの行は見出しの後ろに並ぶ。
 */
const display = computed<DisplayEntry[]>(() =>
  groupToolRuns(timeline.value, busyAgents.value, openedGroups.value),
);

/** まとまりを開く / 畳む。 */
function toggleGroup(key: string): void {
  if (!openedGroups.value.delete(key)) openedGroups.value.add(key);
}

/** ツール行の中身（Spec 57 D7）。開閉と 4 状態は composable が持つ。 */
const toolCalls = useToolCallDetails(getToolCall);

/** 開いた行の中身の状態。閉じている行は `null`。 */
function callDetail(run: ToolRun) {
  if (!toolCalls.expanded.has(run.callId)) return null;
  return toolCalls.details.get(run.callId) ?? null;
}

// 会話を切り替えると `toolRuns` が空になる（`conversationCleared`）。コアの
// リングも同じ時に空になるので、開閉と引いた中身を持ち続けない。
watch(
  () => state.toolRuns.length,
  (length) => {
    if (length > 0) return;
    toolCalls.reset();
    openedGroups.value.clear();
  },
);

/** 字数の表示。**言語に追従させない** — ログの `args_chars` と目で突き合わせる数。 */
function formatCount(count: number): string {
  return count.toLocaleString("en-US");
}

/** 画面に出している字数（code point）。切った後の長さをコアは別に運ばないので数える。 */
function shownChars(text: string): number {
  return Array.from(text).length;
}

/** 直前の発話と同じ話者・同じ宛先か（描く並びの上の位置で見る）。 */
function continuesTimeline(index: number): boolean {
  const current = display.value[index];
  if (current.kind !== "message") return false;
  // 直前の発話行を探す。間にツール行・束ねの見出しが挟まっても連続とみなす。
  for (let i = index - 1; i >= 0; i -= 1) {
    const previous = display.value[i];
    if (previous.kind !== "message") continue;
    const a = previous.row.message.from;
    const b = current.row.message.from;
    if (a.kind !== b.kind) return false;
    const sameFrom = a.kind !== "agent" || (b.kind === "agent" && a.id === b.id);
    // 宛先が変わったら名前行を省かない。宛先ごとに文面が違う fan-out は
    // 連続する別々の吹き出しになり、送り手だけで判定すると 2 通目以降の
    // 「→ 宛先」が画面から消える（実機の plan で発生。この画面は
    // 「宛先を落とさない」が方針なのに、ここで落ちていた）。
    return sameFrom && sameEndpoint(previous.row.message.to, current.row.message.to);
  }
  return false;
}

/**
 * ツール実行の主体名。**判断役の名前も引く**（Spec 62 D7 — `judge_*` の表示で判断役の
 * 表示名を解決する経路。ツール行の主語は呼び出し元のサーヴァントのまま）。
 */
function toolActor(agentId: AgentId): string {
  return (
    state.agents.find((a) => a.id === agentId)?.name ??
    state.judges.find((j) => j.id === agentId)?.name ??
    agentId
  );
}

/** ツール名の表示指示（2026-08-08）。委譲の宛先は表示名へ、引けなければ id のまま。 */
function toolLabelOf(run: ToolRun): ToolLabel {
  return toolLabel(run.tool, (id) => toolActor(id as AgentId));
}

/** 画面に出すツール名。外部は識別子のまま、それ以外は辞書から引く。 */
function toolName(run: ToolRun): string {
  const label = toolLabelOf(run);
  return label.kind === "external" ? label.id : t(label.key, { name: label.target ?? "" });
}

/**
 * 理由の行に何を出すか（Spec 27）。`null` なら行そのものを出さない。
 *
 * **判定は純関数に任せて、ここでは訳語だけを引く** — `kind` による分岐を
 * テンプレートへ持ち込むと、規則がテストの外へ出る。
 */
function reasonOf(run: ToolRun): ReasonDisplay {
  return reasonDisplay(run.reason);
}

/** 理由の表示文字列。本文はそのまま、それ以外は辞書から引く。 */
function reasonText(run: ToolRun): string {
  const display = reasonOf(run);
  if (!display) return "";
  return display.kind === "text" ? display.text : t(display.key);
}

/**
 * 省略された理由の全文をホバーで出す。
 *
 * 上限 60 字で切り詰めているのは**コア側**なので、ここに出せるのも
 * 切り詰め後の文字列 — **`title` に全文が入るわけではない**。
 * それでも付けるのは、幅の都合で `truncate` された分がここで読めるため。
 */
function reasonTitle(run: ToolRun): string {
  return reasonText(run);
}

/**
 * 応答を作っている最中のエージェント。末尾に「入力中…」バブルを出す。
 * エージェントで絞り込んでいる間は、その相手の分だけを出す。
 *
 * **開いている会話のターンだけ**（Spec 75 D10）。別の会話のターンの答えはその会話へ書かれるので、
 * ここにバブルを出すと、待っても答えの来ない「入力中」が残る。
 */
const typingAgents = computed(() =>
  state.agents.filter(
    (a) =>
      state.typing[a.id] &&
      isOpenSession(state.typingSession[a.id], state.currentSessionId) &&
      (!filterAgentId.value || a.id === filterAgentId.value),
  ),
);

/**
 * 入力中バブルの周回数（2026-10-15）。`toolInvoked` の `round` を `useOrchestrator` が
 * 個体ごとに写し、ターンの終わりで消す。ツールを 1 本も呼んでいないターンでは空。
 * 分母は個体の `maxToolIterations`。**未設定（`null`）なら分母を出さない** —
 * 既定値はコアの設定にあり、画面はそれを知らない（知っているふりの数字を書かない）。
 */
function typingRoundText(agent: AgentSnapshot): string {
  const round = state.toolRound[agent.id];
  if (!round) return "";
  return agent.maxToolIterations
    ? t("chat.typingRoundOf", { round, max: agent.maxToolIterations })
    : t("chat.typingRound", { round });
}

/**
 * バッジに出す形（2026-10-15 利用者裁定 — ミニマル・バッジ型）。普段は数だけ、上限の 8 割から
 * 「N / 上限」と警告色。規則は `lib/typingRound.ts`。全文（「ツール N 周目」）は `title` に残す。
 */
function roundBadgeOf(agent: AgentSnapshot): RoundBadge {
  return roundBadge(state.toolRound[agent.id] ?? 0, agent.maxToolIterations);
}

/** 宛先の表示。同報は「〇〇 他X名」。 */
function toLabel(row: ChatRow): string {
  const first = label(row.message.to);
  if (!row.extraTargets.length) return first;
  return t("chat.toOthers", { name: first, count: row.extraTargets.length });
}

/** 同報の全宛先（hover で確認できるように）。 */
function toTitle(row: ChatRow): string {
  if (!row.extraTargets.length) return "";
  return [row.message.to, ...row.extraTargets].map(label).join(t("chat.nameSeparator"));
}

/** 自分（ユーザー）の発言か。右寄せにする。 */
function isMine(message: AgentMessage): boolean {
  return message.from.kind === "user";
}

/**
 * 送信済みの自分の発言を畳む（2026-09-14 利用者要望）。規則は `lib/longPrompt.ts`。
 *
 * 開いた発言の id を持つ。**保存しない** — 開いたかどうかは「いま読みたいか」で、
 * 会話を開き直したら畳んだ状態から始まるほうが一覧として読める。
 */
const expandedPrompts = ref(new Set<string>());

function isCollapsiblePrompt(message: AgentMessage): boolean {
  return isMine(message) && isLongPrompt(message.content);
}

/**
 * コアがサーヴァントへ送った依頼文（予定の発火・承認の続行・束ね）を畳むか（2026-12-31 利用者要望）。
 * 規則は `lib/systemDispatch.ts`。行（アイコンと宛先）は残し、吹き出しだけを見出し 1 行のチップへ畳む。
 * 開いた発話の id は長い自分の発言と同じ集合で持つ（保存しない — 開き直すと畳んだ状態から）。
 */
function isFoldedDispatch(message: AgentMessage): boolean {
  return isSystemDispatch(message) && !expandedPrompts.value.has(message.id);
}

function togglePrompt(id: string): void {
  const next = new Set(expandedPrompts.value);
  if (next.has(id)) next.delete(id);
  else next.add(id);
  expandedPrompts.value = next;
}

/**
 * エージェントの発言だけ Markdown で描画する。
 * ユーザー発言・システム通知は入力どおりのプレーン表示を保つ —
 * 「自分が打った文字列」が描画で変形すると、送った内容の確認ができなくなる。
 */
function isRenderedAsMarkdown(message: AgentMessage): boolean {
  return message.from.kind === "agent";
}

/**
 * 描画済み Markdown（ID キャッシュ付き。発話は不変なので安全）。
 * コードブロックには「コードをコピー」のボタンを添える（2026-10-15）— ラベルは
 * ここで訳して渡す（`renderMarkdown` は i18n を知らない）。
 */
function markdownOf(message: AgentMessage): string {
  return renderMarkdownCached(message.id, message.content, {
    codeCopyLabel: t("chat.codeCopy"),
  });
}

/**
 * コードブロック単位のコピー（2026-10-15 利用者要望）。
 *
 * ボタンは `renderMarkdown` が HTML に埋めた `data-code-copy` で、**Vue の管理外**
 * （`v-html`）。だから押した合図も DOM を直に書く — 1.4 秒だけ ✓ にして戻す
 * （発話全体のコピーと同じ長さ）。写すのは `<pre><code>` の `textContent` =
 * フェンスの中身そのままで、Markdown の記法も言語名も含まない。末尾の改行 1 つは落とす
 * （markdown-it がフェンスの閉じの前に必ず 1 つ残す — 貼り付け先で空行になる）。
 */
async function copyCodeBlock(button: HTMLElement): Promise<void> {
  const code = button.closest(".code-block")?.querySelector("pre code")?.textContent ?? "";
  await copyText(code.replace(/\n$/, ""));
  const label = button.dataset.label ?? button.getAttribute("aria-label") ?? "";
  button.dataset.label = label;
  button.dataset.copied = "";
  button.textContent = "✓";
  button.setAttribute("aria-label", t("chat.copied"));
  button.setAttribute("title", t("chat.copied"));
  setTimeout(() => {
    delete button.dataset.copied;
    button.textContent = "⧉";
    button.setAttribute("aria-label", label);
    button.setAttribute("title", label);
  }, 1400);
}

/**
 * Markdown 内のクリックを横取りする — コードブロックのコピー、リンクは外部ブラウザへ。
 *
 * webview 内でそのまま遷移するとアプリ画面ごとリンク先へ置き換わる。
 * `renderMarkdown` が `target="_blank"` を付けているため既定では何も
 * 起きないが、それでは「押しても無反応」なので、ここで opener へ渡す。
 * 開くのは http / https のみ（LLM 出力由来のリンクを信頼しない。述語は `lib/links.ts` の
 * 1 実装で、黒板ペインも同じものを読む）。
 */
function onMarkdownClick(event: MouseEvent, message: AgentMessage): void {
  const target = event.target as HTMLElement;
  const copyButton = target.closest<HTMLElement>("button[data-code-copy]");
  if (copyButton) {
    event.preventDefault();
    void copyCodeBlock(copyButton);
    return;
  }
  // 発話の中のファイルの位置（2026-11-08）。相対パスは発言した個体の作業フォルダから解決する。
  const pathMark = target.closest<HTMLElement>("[data-path]");
  if (pathMark) {
    event.preventDefault();
    pathMenu.open(event, pathMark.dataset.path ?? "", workDirOfSender(message));
    return;
  }
  const anchor = target.closest("a");
  if (!anchor) return;
  event.preventDefault();
  const href = anchor.getAttribute("href") ?? "";
  if (isOpenableLink(href)) {
    void openUrl(href);
  }
}

/**
 * 発話に添える接地の来歴（Spec 05 Phase 4）。規則は lib/grounding.ts。
 * 接地していない発話では null になり、欄ごと出ない。
 */
function grounding(message: AgentMessage): GroundingView | null {
  return groundingView(message);
}

/**
 * 思考の要約。規則は lib/thinkingNote.ts、見た目は ThinkingNote.vue。
 *
 * **接地とは別の枠**（Spec 33 D6）— 出典は検証できる外部の指し先、
 * 要約は検証できない内部の申告で、同じ枠だと後者に前者の信用が乗る。
 */
function thinking(message: AgentMessage): ThinkingView | null {
  return thinkingView(message);
}

/** コピー直後の合図を出している発話 ID。1.4 秒で戻す。 */
const copiedId = ref<string | null>(null);
let copiedTimer: ReturnType<typeof setTimeout> | undefined;

/**
 * 文字列をクリップボードへ写す。発話全体のコピーとコードブロックのコピーが共有する 1 実装。
 *
 * クリップボード API を WebView が拒否した場合は textarea 経由の旧手法へ
 * 退避する（プラグイン依存を増やさないための二段構え）。
 */
async function copyText(text: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    const area = document.createElement("textarea");
    area.value = text;
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.select();
    try {
      document.execCommand("copy");
    } finally {
      area.remove();
    }
  }
}

/**
 * 発話の本文をクリップボードへコピーする。
 *
 * コピーするのは描画前の**生テキスト**（Markdown ソース）。見た目の HTML を
 * 渡すと、貼り付け先（エディタ・チャット）で再利用できない。
 */
async function copyMessage(message: AgentMessage): Promise<void> {
  await copyText(message.content);
  copiedId.value = message.id;
  clearTimeout(copiedTimer);
  copiedTimer = setTimeout(() => (copiedId.value = null), 1400);
}

watch(
  // 入力中バブルの出入りでも追従する。バブルが末尾に生えた瞬間に
  // 見切れると、「入力中」という一番知りたい情報が見えない。
  // 次の候補（Spec 90）は答えの後から届くので、これも見る。**足し合わせずに並べる** — 発話が増えるのと
  // 候補が消えるのは同時に起き、合計だと打ち消し合って気づかない。
  () => [rows.value.length, typingAgents.value.length, state.nextSteps?.messageId],
  async () => {
    const el = scroller.value;
    if (!el) return;
    // 追従するのは、ユーザーが既に末尾を見ているときだけ。
    // 無条件に追従させると、過去を読んでいる最中に引きずり戻されて読めなくなる。
    const follow = isNearBottom(el);
    await nextTick();
    if (follow) el.scrollTop = el.scrollHeight;
    // 行が減った（表示クリア・会話の切り替え）ときはスクロールが起きないことがあるので、ここでも取り直す。
    syncAtBottom();
  },
);

/**
 * 送信。**成否を返す** — 入力欄は送る前に下書きを消しているので、`false` なら
 * 文面・添付・参照を入力欄へ戻す（Spec 58 D3）。
 *
 * 通ったら絞り込みを決め直す（2026-12-06。規則は `lib/chatFilter.ts`）— 絞り込みの外の相手へ
 * 送ると、送った発話も相手の入力中も答えも黙って隠れていた。宛先は送る前に控える
 * （待っている間に一覧の選択が変わっても、送った相手で判定する）。
 */
/**
 * 宛先がいまターンを処理中か（Spec 91 D3 —「止めて送る」を出す条件）。**開いている会話で絞らない** —
 * 止めるのは宛先の今のターンで、別の会話のターンでも止まる（■ と同じ）。
 */
const targetBusy = computed(() => {
  const to = state.selectedAgentId;
  return !!to && !!state.typing[to];
});

async function send(
  content: string,
  attachments: PendingAttachment[],
  quoteIds: string[],
  attachmentRefs: string[],
  skill: string | null,
  stopFirst = false,
): Promise<boolean> {
  const to = state.selectedAgentId;
  if (!canSend.value || !to) return false;
  const ok = await orchestrator.send(
    to,
    content,
    // IPC には変換済みの base64 だけを載せる（寸法などの表示情報はコアが
    // 保存時に自分で読み直す — 2 つの真実を作らない）。
    attachments.map((a) => ({ fileName: a.fileName, dataBase64: a.dataBase64 })),
    // 会話の参照（Spec 58）。運ぶのは発話 ID だけ。
    quoteIds,
    // 渡し直す過去の添付（Spec 73 D5）。これも ID だけ。
    attachmentRefs,
    // `/名前` で呼んだスキル（Spec 83）。名前だけ — 本文はコアが読む。
    skill ?? undefined,
    stopFirst,
  );
  if (ok) filterAgentId.value = filterAfterSend(filterAgentId.value, to);
  return ok;
}

/**
 * 過去の添付を入力欄へ渡し直す（Spec 73 D5 の「入力欄へ」）。宛先は**いま選んでいる
 * サーヴァント**（入力欄の宛先）で、元の発話の宛先ではない — 別の個体に見せ直すのが
 * この操作の主な用途。送信はしない（チップとして載せるだけ）。
 */
function reattach(att: Attachment): void {
  void input.value?.addAttachmentRef(att, attachmentKindOf(att));
}

// ---- 会話の検索（2026-10-15） ------------------------------------------------

/**
 * 検索の状態。**保存しない**し、会話を切り替えたら閉じる — 問いは「いま読みたいもの」で、
 * 開き直した会話に前の問いが残っていると、何も光らない理由が読めない。
 * 規則は `lib/chatSearch.ts`、ここは配線と DOM だけ。
 */
const search = reactive({ open: false, query: "", current: -1 });
const searchInput = ref<HTMLInputElement | null>(null);
const panelRoot = ref<HTMLElement | null>(null);
/** 開く前にフォーカスしていた要素。閉じたら戻す（入力欄で Ctrl+F → Esc で入力欄へ）。 */
let searchReturnFocus: HTMLElement | null = null;

/**
 * 検索の対象 = **いま画面に出ている発話**（絞り込み・表示クリアを通った後の `rows`）。
 * 照合するのは Markdown の**原文**（`message.content`）で、光らせるのは描画後の文字。
 * `**` のような記法で探すと行は当たるが光らない — 原文で照合するのは、純関数で
 * 留められる側を正とするため。
 */
const searchables = computed<Searchable[]>(() =>
  rows.value.map((row) => ({ id: row.message.id, text: row.message.content })),
);

const searchMatches = computed(() =>
  search.open ? findMatches(searchables.value, search.query) : [],
);
const searchHits = computed(() => new Set(searchMatches.value));
const searchCurrentId = computed(() => searchMatches.value[search.current] ?? null);

/** 件数の表示。問いが空なら何も出さず、一致が無ければ数ではなく言葉で言う（`0 / 0` は読めない）。 */
const searchCountText = computed(() => {
  if (!normalizeQuery(search.query)) return "";
  const total = searchMatches.value.length;
  if (!total) return t("chat.search.none");
  return t("chat.search.count", { current: search.current + 1, total });
});

// 一致の列が変わったら現在位置を直す。**同じ発話が残っていればそこに留まる**（問いを
// 1 文字足して絞ったとき・新着が末尾に増えたとき）。消えていれば末尾（最も新しい一致）へ。
watch(searchMatches, (matches, previous) => {
  const previousId = previous?.[search.current];
  const kept = previousId === undefined ? -1 : matches.indexOf(previousId);
  search.current = kept >= 0 ? kept : initialCurrent(matches.length);
});

/**
 * Ctrl+F / Cmd+F。窓ごと聴く（Alt+↑↓ と同じ）が、奪うのは会話ペインが見えていて
 * 覆いの層が無いときだけ。**エディタの中の Ctrl+F は CodeMirror が先に受けて
 * `defaultPrevented` を立てる**ので、ここでは拾わない（エディタはどれもダイアログの
 * 中なので覆いの判定でも落ちる — 二重の網）。統計画面では会話ペインが `v-show` で
 * 隠れており `offsetParent` が `null` になる。
 */
function onSearchHotkey(event: KeyboardEvent): void {
  if (!isChatSearchKey(event)) return;
  if (event.defaultPrevented) return;
  const root = panelRoot.value;
  if (!root || root.offsetParent === null) return;
  if (hasOpenOverlay(document)) return;
  event.preventDefault();
  openSearch();
}

function openSearch(): void {
  if (!search.open) {
    const active = document.activeElement;
    searchReturnFocus =
      active instanceof HTMLElement && active !== searchInput.value ? active : null;
    search.open = true;
  }
  void nextTick(() => {
    searchInput.value?.focus();
    searchInput.value?.select();
  });
}

function closeSearch(): void {
  if (!search.open) return;
  search.open = false;
  const back = searchReturnFocus;
  searchReturnFocus = null;
  if (back?.isConnected) back.focus();
}

function moveSearch(delta: 1 | -1): void {
  search.current = stepCurrent(search.current, searchMatches.value.length, delta);
}

/** 検索欄の鍵。Enter = 次（新しい側）、Shift+Enter = 前、Esc = 閉じる。IME の確定は奪わない。 */
function onSearchInputKey(event: KeyboardEvent): void {
  if (event.isComposing) return;
  if (event.key === "Escape") {
    event.preventDefault();
    closeSearch();
    return;
  }
  if (event.key === "Enter") {
    event.preventDefault();
    moveSearch(event.shiftKey ? -1 : 1);
  }
}

/** 行に付ける印。一致した行は枠、現在位置はアクセントの枠。 */
function searchRowClass(id: string): string {
  if (!search.open || !searchHits.value.has(id)) return "";
  return id === searchCurrentId.value ? "chat-search-row chat-search-row-current" : "chat-search-row";
}

function searchRowElement(id: string): HTMLElement | null {
  return scroller.value?.querySelector<HTMLElement>(`[data-chat-row="${CSS.escape(id)}"]`) ?? null;
}

/**
 * 一致した文字を光らせる — **CSS Custom Highlight API**（`CSS.highlights`）。DOM を
 * 書き換えないので、`v-html` の Markdown も連続発言の畳みも触らず、座標計算も要らない
 * （会話ペインは `zoom` の場所。矩形を測る API を持ち込まない）。
 * 対応しない WebView では行の枠だけが出る（光らないが壊れない）。
 */
const SEARCH_HIGHLIGHT = "chat-search";
const SEARCH_HIGHLIGHT_CURRENT = "chat-search-current";

function highlightRegistry(): HighlightRegistry | null {
  return typeof CSS !== "undefined" && "highlights" in CSS ? CSS.highlights : null;
}

function clearSearchHighlights(): void {
  const registry = highlightRegistry();
  if (!registry) return;
  registry.delete(SEARCH_HIGHLIGHT);
  registry.delete(SEARCH_HIGHLIGHT_CURRENT);
}

function collectTextRanges(element: Element, query: string, out: Range[]): void {
  const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const text = node as Text;
    for (const [start, end] of matchRanges(text.data, query)) {
      const range = new Range();
      range.setStart(text, start);
      range.setEnd(text, end);
      out.push(range);
    }
  }
}

function applySearchHighlights(): void {
  const registry = highlightRegistry();
  if (!registry) return;
  const all: Range[] = [];
  const current: Range[] = [];
  for (const id of searchHits.value) {
    const row = searchRowElement(id);
    if (!row) continue;
    const bucket = id === searchCurrentId.value ? current : all;
    for (const element of row.querySelectorAll("[data-chat-text]")) {
      collectTextRanges(element, search.query, bucket);
    }
  }
  registry.set(SEARCH_HIGHLIGHT, new Highlight(...all));
  registry.set(SEARCH_HIGHLIGHT_CURRENT, new Highlight(...current));
}

// 開閉・問い・現在位置・描く並びのどれが変わっても、描画の後に光と位置を直す。
watch(
  [() => search.open, () => search.query, searchCurrentId, display],
  async () => {
    await nextTick();
    if (!search.open) {
      clearSearchHighlights();
      return;
    }
    applySearchHighlights();
    const id = searchCurrentId.value;
    if (id) searchRowElement(id)?.scrollIntoView({ block: "center" });
  },
  { flush: "post" },
);

// 会話を切り替えたら閉じる（問いは「いま読みたいもの」）。
watch(
  () => state.currentSessionId,
  () => closeSearch(),
);

onMounted(() => window.addEventListener("keydown", onSearchHotkey));
onBeforeUnmount(() => {
  window.removeEventListener("keydown", onSearchHotkey);
  clearSearchHighlights();
});

// ---- 会話の参照の表示（Spec 58） ---------------------------------------------

/**
 * 開いている参照（`発話 ID:原本の ID`）。押すと、渡した写しが下に開く。
 * データは `message.quotes` に在るので IPC は要らない。
 */
const openQuotes = reactive(new Set<string>());

function quoteKey(messageId: string, quote: QuotedMessage): string {
  return `${messageId}:${quote.messageId}`;
}

function toggleQuote(messageId: string, quote: QuotedMessage): void {
  const key = quoteKey(messageId, quote);
  if (openQuotes.has(key)) openQuotes.delete(key);
  else openQuotes.add(key);
}

/** 参照の送り手の表示名。削除済みなら id。 */
function quoteFromName(quote: QuotedMessage): string {
  if (quote.from.kind !== "agent") return "";
  const id = quote.from.id;
  return state.agents.find((a) => a.id === id)?.name ?? id;
}

// ---- スキルの表示（Spec 83） -------------------------------------------------

/** 開いているスキルの写し（発話 ID）。`/名前` で添えた本文を、参照と同じく押すと開く。 */
const openSkills = reactive(new Set<string>());

function toggleSkill(messageId: string): void {
  if (openSkills.has(messageId)) openSkills.delete(messageId);
  else openSkills.add(messageId);
}

// ---- 添付画像の表示（Spec 23） ----------------------------------------------

/**
 * 添付 id → object URL の投影キャッシュ（規則は `lib/attachmentUrls.ts`）。
 * `null` = 実体が無い（GC 済み。D9 のプレースホルダを出す）、キー不在 = 未取得。
 *
 * **読むのは画像だけ**（N12）、**会話を切り替えたらまとめて解放する**（#20a。下の watch）。
 * MIME は**保存してある形式から**引く — サーヴァントの返事に付く生成画像の写しは JPEG のことがある
 * （Spec 76 S76-1）。
 */
const attachmentUrls = reactive<Record<string, string | null>>({});
const attachmentCache = createAttachmentUrlCache(attachmentUrls, {
  read: readAttachment,
  create: (bytes, att) =>
    URL.createObjectURL(new Blob([new Uint8Array(bytes)], { type: attachmentMime(att.format) })),
  revoke: (url) => URL.revokeObjectURL(url),
});

/** 描画用: 画像の添付の現在の状態。undefined = 読み込み中。**画像以外では呼ばない**（本体を読まない）。 */
function attachmentUrl(att: Attachment): string | null | undefined {
  return attachmentCache.url(att);
}

/**
 * 添付の種別（Spec 36）。**形式欄の無い古いレコードは画像**
 * （Spec 23 の時代の添付はすべて WebP の画像だった — コアの既定と対）。
 */
function attachmentKindOf(att: Attachment): AttachmentKind {
  return kindOfFormat(att.format);
}

/** インラインで描けるのは画像だけ。 */
function isImageAttachment(att: Attachment): boolean {
  return attachmentKindOf(att) === "image";
}

/**
 * 大きく見ている画像（Spec 76 P2 の実機の要望）。`null` = 閉じている。
 * URL は投影キャッシュの object URL をそのまま渡す — プレビューのために読み直さないし、捨てもしない。
 */
const preview = ref<{
  /** 添付の id（拡大表示の「保存…」が保存元を引く）。 */
  id: string;
  src: string;
  name: string;
  width?: number;
  height?: number;
} | null>(null);

function openPreview(att: Attachment): void {
  const src = attachmentUrl(att);
  if (!src) return;
  preview.value = { id: att.id, src, name: att.fileName, width: att.width, height: att.height };
}

// 会話を切り替えたら添付の object URL をまとめて解放する（#20a）。会話ペインはアプリの寿命まで
// unmount されないので、解放しないと見た会話の数だけ Blob が溜まる。合図は `conversationCleared`
// （会話ログの投影が空の配列に差し替わる。新規チャット・開き直し・分岐のどれでも、保存先の無い村の
// 新規チャットでも飛ぶ）。発話が積まれるのは同じ配列への追加なので、この watch は鳴らない。
// 大きく見ている画像だけは残す（開いている間に消すと絵が消える。次の切り替えで解放される）。
watch(
  () => state.messages,
  (messages) => {
    if (messages.length === 0) attachmentCache.releaseAll(preview.value?.src ?? null);
  },
);

/** 会話一覧ダイアログを開いているか（Spec 12）。 */
const sessionsOpen = ref(false);

/**
 * 開いている会話の図の根（Spec 80 D5・凍結 11）。根の発話（利用者 / 予定 / 外部依頼）のうち、
 * ここに id が居るものだけに「この依頼の流れ」を出す — 旧い発話（記録に因果が無い）には出ない。
 *
 * 取り直すのは会話の切り替えと `turnRecorded` の通知（ターンが記録されるたび）。根の 1 ターン目が
 * 終わるまで記録が無いので、走っている最中の依頼にはまだ出ない。失敗したら前の写しを残す
 * （保存先の無い村では常に失敗する — 何も出さないのが正しい）。
 */
const causalRootIds = ref<Set<string>>(new Set());
watch(
  () => [state.currentSessionId, state.turnRecordedTick] as const,
  async ([sessionId], previous) => {
    if (previous && previous[0] !== sessionId) causalRootIds.value = new Set();
    if (!sessionId) return;
    try {
      const roots = await orchestrator.causalRoots(sessionId);
      // 取り直しの間に会話が切り替わっていたら捨てる（遅れて返った別の会話の根を混ぜない）。
      if (sessionId === state.currentSessionId) {
        causalRootIds.value = new Set(roots.map((root) => root.messageId));
      }
    } catch {
      /* 前の写しを残す */
    }
  },
  { immediate: true },
);

/** 開いている因果の図（Spec 80）。会話は開いた時点の会話に固定する。 */
const causalOpen = ref<{ sessionId: string; rootId: string } | null>(null);
function openCausal(rootId: string): void {
  causalOpen.value = { sessionId: state.currentSessionId, rootId };
}
const input = ref<InstanceType<typeof ChatInput> | null>(null);

/**
 * 分岐したので、選んだ依頼を入力欄へ戻す（Spec 12）。
 *
 * 宛先も一緒に戻す — 差し戻した文面を**別のサーヴァントへ送ってしまう**のは、
 * 元の会話を再現するつもりの操作としては一番痛い間違いになる。
 * 送信はしない（書き換えるための差し戻しなので）。
 */
/** 要約の呼び出し中。二重に押させない（1 体につき 1 回 LLM を呼ぶ）。 */
const summarizing = ref(false);

/**
 * 要約して続ける（Spec 12 P4）。**押した時点でトークンを使う**ので確認を出す。
 *
 * 自動では走らない。要約は LLM 呼び出しで、トークン予算の天井と競合する。
 */
async function summarize(): Promise<void> {
  if (summarizing.value) return;
  const ok = await askConfirm({
    title: t("chat.summarizeConfirmTitle"),
    message: t("chat.summarizeConfirmMessage"),
    confirmLabel: t("chat.summarizeConfirmLabel"),
  });
  if (!ok) return;
  summarizing.value = true;
  try {
    await orchestrator.summarize();
  } finally {
    summarizing.value = false;
  }
}

async function prefill(payload: { text: string; to: string | null }): Promise<void> {
  if (payload.to && state.agents.some((agent) => agent.id === payload.to)) {
    orchestrator.select(payload.to);
  }
  await nextTick();
  await input.value?.fill(payload.text);
}

/** 送った（送っている）候補の元の答え。二度押しで 2 通送らないため。候補そのものは `messageSent` が消す。 */
const sentNextStep = ref<string | null>(null);

/** 候補を送れるか。宛先は一覧の選択ではなく、候補の元の答えを書いたサーヴァント。 */
const canSendNextStep = computed(() => {
  const offer = state.nextSteps;
  if (!offer || sentNextStep.value === offer.messageId) return false;
  return state.agents.some((agent) => agent.id === offer.agentId && agent.status === "running");
});

/**
 * 次の候補を、答えたサーヴァントへそのまま送る（Spec 90 D5 の改訂・2026-12-28）。
 *
 * 押すのが送信の操作なので、**ボタンには候補の全文を出す**（途中で切ると、読んでいない文を送らせる）。
 * 入力欄の書きかけと一覧の選択には触れない — 選択を替えると、書きかけの宛先まで替わる。
 */
async function sendNextStep(item: string): Promise<void> {
  const offer = state.nextSteps;
  if (!offer || !canSendNextStep.value) return;
  sentNextStep.value = offer.messageId;
  const ok = await orchestrator.send(offer.agentId, item);
  if (ok) filterAgentId.value = filterAfterSend(filterAgentId.value, offer.agentId);
  else sentNextStep.value = null;
}

/**
 * 候補を押した。**Shift を押しながらなら送らず、入力欄へ入れる**（直してから送るため。宛先も答えたサーヴァントへ替わる）。
 * 書きかけがある間は入れない — `fill` は上書きで、宛先も替わる。理由はボタンの `title` に出す。
 */
async function pickNextStep(event: MouseEvent, item: string): Promise<void> {
  if (!event.shiftKey) return sendNextStep(item);
  const offer = state.nextSteps;
  if (!offer || input.value?.hasDraft) return;
  await prefill({ text: item, to: offer.agentId });
}

/**
 * 新規チャット。今の会話を閉じて新しい会話を開く（Spec 12 で意味が変わった）。
 *
 * **確認は残すが文言を変えた**（Spec 12 の D9）。捨てないので「復元できません」は
 * 嘘になり、警告色も外してある。それでも確認を出すのは、画面が白紙になるのが
 * 意図しない操作だったときに戻す手間が要るため。
 */
async function newChat(): Promise<void> {
  if (!rows.value.length) return;
  const ok = await askConfirm({
    title: t("chat.newChatConfirmTitle"),
    message: t("chat.newChatConfirmMessage"),
    confirmLabel: t("chat.newChatConfirmLabel"),
  });
  if (!ok) return;
  await orchestrator.newChat();
}
</script>

<template>
  <div class="chat-panel flex h-full flex-col" ref="panelRoot">
    <!-- 高さは 4 ペイン共通の 38px 固定（AgentList のコメント参照）。 -->
    <header
      class="flex h-[38px] shrink-0 items-center gap-2 border-b border-line px-3 text-xs text-ink-dim"
    >
      <h2 class="font-semibold tracking-wide text-ink">{{ $t("chat.heading") }}</h2>
      <span class="tabular-nums">{{ $t("chat.count", { count: rows.length }) }}</span>
      <button
        class="chat-action grid size-6 place-items-center rounded text-ink-dim transition-colors hover:text-accent focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-accent disabled:opacity-40"
        :disabled="!rows.length"
        :title="$t('chat.newChatTitle')"
        :aria-label="$t('chat.newChat')"
        @click="newChat"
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
          <path d="M5 4h10a3 3 0 0 1 3 3v4" />
          <path d="M5 4a3 3 0 0 0-3 3v10a3 3 0 0 0 3 3h7" />
          <path d="M7 9h6M7 13h4M18 15v6M15 18h6" />
        </svg>
        <span class="chat-action-label">{{ $t("chat.newChat") }}</span>
      </button>
      <!--
        会話一覧（Spec 12）。開く・分岐・書き出し・削除はここに畳む —
        38px のヘッダに 4 つ足すと、どれも押しにくくなる。
      -->
      <button
        class="chat-action grid size-6 place-items-center rounded text-ink-dim transition-colors hover:text-accent focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-accent"
        :title="$t('chat.sessionsTitle')"
        :aria-label="$t('chat.sessions')"
        @click="sessionsOpen = true"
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
          <circle cx="12" cy="12" r="9" />
          <path d="M12 7v5l3 2M7 4 4 7" />
        </svg>
        <span class="chat-action-label">{{ $t("chat.sessions") }}</span>
      </button>
      <!--
        要約して続ける（Spec 12 P4）。**自動では走らない** — 要約は LLM 呼び出しで、
        トークン予算の天井と競合する。押した人が費用を承知している状態でだけ走る。
      -->
      <button
        class="chat-action grid size-6 place-items-center rounded transition-colors focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-accent disabled:opacity-40"
        :class="summarizing ? 'cursor-wait text-warn' : 'text-ink-dim hover:text-accent'"
        :disabled="!rows.length || summarizing"
        :title="summarizing ? $t('chat.summarizingTitle') : $t('chat.summarizeTitle')"
        :aria-label="summarizing ? $t('chat.summarizingAria') : $t('chat.summarize')"
        @click="summarize"
      >
        <svg
          v-if="!summarizing"
          class="size-4"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          stroke-width="1.8"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <path d="M5 4h14v16H5zM8 8h8M8 12h5M8 16h3" />
          <path d="m14 16 2 2 4-5" />
        </svg>
        <svg
          v-else
          class="size-4 animate-spin"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          aria-hidden="true"
        >
          <path d="M20 12a8 8 0 1 1-2.3-5.7" />
          <path d="M20 4v5h-5" />
        </svg>
        <span class="chat-action-label">{{ summarizing ? $t("chat.summarizingShort") : $t("chat.summarize") }}</span>
      </button>
      <!--
        全体停止（Spec 10）。飛行中のターンを全部打ち切る。誰も飛んでいなければ
        押せない — 押しても何も起きないボタンを活性で見せない。
        押せるかは**村全体の処理中**（`busyAgents` = `state.typing`）で決める（Spec 75 D10）。
        入力中のバブル（`typingAgents`）は開いている会話で絞るので、それで決めると
        別の会話のターンが走っている間に止める手段が消える。
        稼働は降ろさない（■ の一括停止とは別物）。

        色は**意味トークン `fail`** を使う（生の `red-500` ではない）。配色は
        style.css の `@theme` 1 箇所で決まっている状態を保つ — ここだけ生の
        パレットを混ぜると、テーマを変えたときにこのボタンだけ取り残される。
        ホバーは `fail-hot`（ネオン寄りの赤）＋淡い光。他のボタンのように
        淡い下地（`bg-fail/10`）にしなかったのは、24px のアイコンでは
        面積が小さすぎて変化が見えないため（実機で確認）。
      -->
      <button
        class="chat-action chat-action-danger grid size-6 place-items-center rounded text-fail transition focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-fail disabled:opacity-40"
        :disabled="!busyAgents.size"
        :title="$t('chat.interruptAllTitle')"
        :aria-label="$t('chat.interruptAll')"
        @click="orchestrator.interruptAll()"
      >
        <svg
          class="size-3.5"
          viewBox="0 0 24 24"
          fill="currentColor"
          aria-hidden="true"
        >
          <circle cx="12" cy="12" r="8" fill="none" stroke="currentColor" stroke-width="2.3" />
          <path d="m7 7 10 10" fill="none" stroke="currentColor" stroke-width="2.3" stroke-linecap="round" />
        </svg>
        <span class="chat-action-label">{{ $t("chat.interruptAll") }}</span>
      </button>
      <select
        v-model="filterAgentId"
        class="ml-auto min-w-0 rounded border border-line bg-surface-1 px-1.5 py-0.5 outline-none focus:border-accent"
      >
        <option value="">{{ $t("chat.filterAll") }}</option>
        <option v-for="agent in filterableAgents" :key="agent.id" :value="agent.id">
          {{ agent.name }}
        </option>
      </select>
    </header>

    <!--
      会話の検索（Ctrl+F / Cmd+F。2026-10-15）。見出し行とは別の 1 行にする — 見出しは
      4 ペイン共通の 38px で、入力欄を押し込むと隣と高さが揃わない。**倍率は掛けない**
      （見出し行と同じ理由。`chatZoomWiring.test.ts` の「2 つ」の外）。
      件数は「現在 / 総数」。一致が無いときは数ではなく言葉で言う（`0 / 0` は読めない）。
    -->
    <div
      v-if="search.open"
      class="flex shrink-0 items-center gap-1.5 border-b border-line bg-surface-1 px-3 py-1 text-[11px] text-ink-dim"
      data-chat-search
    >
      <input
        ref="searchInput"
        v-model="search.query"
        type="text"
        spellcheck="false"
        class="min-w-0 flex-1 rounded border border-line bg-surface-0 px-1.5 py-0.5 text-ink outline-none focus:border-accent"
        :placeholder="$t('chat.search.placeholder')"
        :aria-label="$t('chat.search.placeholder')"
        @keydown="onSearchInputKey"
      />
      <span class="shrink-0 tabular-nums">{{ searchCountText }}</span>
      <button
        type="button"
        class="chat-search-button"
        :disabled="!searchMatches.length"
        :title="$t('chat.search.prev')"
        :aria-label="$t('chat.search.prev')"
        @click="moveSearch(-1)"
      >
        <svg class="size-3" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="m4 10 4-4 4 4" />
        </svg>
      </button>
      <button
        type="button"
        class="chat-search-button"
        :disabled="!searchMatches.length"
        :title="$t('chat.search.next')"
        :aria-label="$t('chat.search.next')"
        @click="moveSearch(1)"
      >
        <svg class="size-3" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="m4 6 4 4 4-4" />
        </svg>
      </button>
      <button
        type="button"
        class="chat-search-button"
        :title="$t('chat.search.close')"
        :aria-label="$t('chat.search.close')"
        @click="closeSearch"
      >
        <svg class="size-3" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
          <path d="m4 4 8 8M12 4l-8 8" />
        </svg>
      </button>
    </div>

    <!--
      overflow-x-hidden は保険。中身は下の折り返し規則（wrap-anywhere /
      md-body の overflow-wrap: anywhere）で必ず折れるので、通常ここで
      何かが隠れることはない。長い URL やパスが 1 トークンで来たとき、
      会話全体に横スクロールバーが生える事故だけを構造で封じる。
    -->
    <div
      ref="scroller"
      class="chat-zoom chat-measure min-h-0 flex-1 space-y-1.5 overflow-x-hidden overflow-y-auto px-3 py-3"
      @scroll.passive="syncAtBottom"
    >
      <!--
        表示クリアの案内。**消していないことを画面で言い、そこから戻せる。**
        黙って消すと、押した人は会話ごと失われたと読む（実際は残っている）。
        件数を出すのは「何がどれだけ隠れているか」が唯一の手掛かりだから。
      -->
      <p
        v-if="hiddenByClear"
        class="flex items-center justify-center gap-2 py-1 text-[10px] text-ink-dim"
      >
        <span>{{ $t("chat.clearedNote", { count: hiddenByClear }) }}</span>
        <button
          type="button"
          class="rounded border border-line px-1.5 py-0.5 hover:border-accent hover:text-accent"
          @click="chatClear.restore(state.currentSessionId)"
        >
          {{ $t("chat.clearedRestore") }}
        </button>
      </p>

      <template v-for="(entry, index) in display" :key="entry.key">
      <!--
        束ねの見出し（Spec 57 D8）。ターンを終えた個体の、連続 3 本以上のツール行を
        1 行へ畳む。押すと見出しの後ろに今までと同じ行が並ぶ。
        **エラーの本数は出さない** — 束ねたまとまりは `ok = false` を含まず、
        しかも `ok` は「成功したか」ではない（規則は lib/chatRows.ts）。
      -->
      <button
        v-if="entry.kind === 'toolGroup'"
        type="button"
        class="flex w-full items-center gap-1.5 pl-5 text-left text-[10px] text-ink-dim hover:text-ink"
        :aria-expanded="entry.open"
        @click="toggleGroup(entry.key)"
      >
        <svg
          class="size-2.5 shrink-0 transition-transform"
          :class="entry.open ? 'rotate-90' : ''"
          viewBox="0 0 16 16"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <path d="m6 4 4 4-4 4" />
        </svg>
        <span class="inline-block size-1.5 shrink-0 rounded-full bg-run" />
        <span>{{ $t("chat.toolGroup", { name: toolActor(entry.agentId), count: entry.count }) }}</span>
      </button>
      <!--
        ツール実行の 1 行。発話ではないので吹き出しにせず、淡色の細い行にする。

        出す理由は、**エージェントが何をしたかが会話ログに現れない**こと。
        ツールの結果はプロンプトの中で消えるので、発話だけを見ていると
        「黙って副作用だけ起きた」状態と区別がつかない。時系列に混ぜるのは、
        「調べて」と頼まれた個体が grep を 3 回叩いてから答えた、という
        因果がそこにしか現れないため。
      -->
      <div v-else-if="entry.kind === 'tool'">
      <!--
        行を押すと中身が開く（Spec 57）。**高さは測らない** — 会話ペインは
        `zoom` を掛ける場所で座標計算を持たない前提なので、開いた節の高さは
        CSS の `max-height` だけで決める。
      -->
      <button
        type="button"
        class="flex w-full items-center gap-1.5 pl-5 text-left text-[10px] text-ink-dim hover:text-ink"
        :aria-expanded="toolCalls.expanded.has(entry.run.callId)"
        @click="toolCalls.toggle(entry.run.callId)"
      >
        <svg
          class="size-2.5 shrink-0 transition-transform"
          :class="toolCalls.expanded.has(entry.run.callId) ? 'rotate-90' : ''"
          viewBox="0 0 16 16"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <path d="m6 4 4 4-4 4" />
        </svg>
        <span
          class="inline-block size-1.5 shrink-0 rounded-full"
          :class="entry.run.ok ? 'bg-run' : 'bg-fail'"
          :title="t('chat.toolOkTitle')"
        />
        <I18nT
          :keypath="entry.run.ok ? 'chat.toolRan' : 'chat.toolRanFailed'"
          tag="span"
          class="shrink-0"
          scope="global"
        >
          <template #name>{{ toolActor(entry.run.agentId) }}</template>
          <template #tool>
            <!--
              **外部（MCP）は識別子のまま等幅で出す** — 名付けたのは接続先で、
              訳語を当てると何が走ったかについて嘘になる。**書体が出自を示す。**
              `title` に識別子を残すのは、撮った画面から `fuseforks.log` の
              `name=` を引けるようにするため。
            -->
            <span
              :class="
                toolLabelOf(entry.run).kind === 'external' ? 'font-mono text-ink' : 'text-ink'
              "
              :title="entry.run.tool"
              >{{ toolName(entry.run) }}</span
            >
          </template>
        </I18nT>
        <!--
          理由（Spec 27）。**モデルの自己申告であって監査証跡ではない** ——
          「意図」として成否から視覚的に分ける（成否のドットは左端、理由はこちら）。
          `excluded`（ask / plan など）は行そのものを出さない。
        -->
        <span
          v-if="reasonOf(entry.run)"
          class="min-w-0 truncate"
          :title="reasonTitle(entry.run)"
        >
          <!--
            **前置きの語は置かない**（利用者判断 2026-08-07）— 「意図:」のような
            標識を足すと、**1 行しかない帯の幅を説明で食う**。理由は
            `font-semibold` + `text-ink` で、書かれなかった側は斜体の淡色。
            **書式そのものが種別を示すので、語で言い直さない。**
          -->
          <span
            :class="
              reasonOf(entry.run)?.kind === 'text'
                ? 'font-semibold text-ink'
                : 'italic'
            "
            >{{ reasonText(entry.run) }}</span
          >
        </span>
        <RelativeTime class="ml-auto shrink-0 tabular-nums" :ms="entry.run.tsMs" />
      </button>
      <!--
        開いた中身。**引数と出力はコアのメモリにだけ在り、ここが唯一の出口** —
        ログにも保存先にも書き出しにも残らない（`failures.md` #71）。
      -->
      <div
        v-if="callDetail(entry.run)"
        class="mt-1 ml-9 space-y-1 rounded border border-line bg-surface-0 p-2 text-[10px] text-ink-dim"
      >
        <template v-for="detailState in [callDetail(entry.run)!]" :key="detailState.status">
          <p v-if="detailState.status === 'loading'">{{ $t("chat.toolDetail.loading") }}</p>
          <p v-else-if="detailState.status === 'gone'">{{ $t("chat.toolDetail.gone") }}</p>
          <p v-else-if="detailState.status === 'failed'" class="text-fail">
            {{ $t("chat.toolDetail.failed") }}
          </p>
          <template v-else>
            <p>
              {{ $t("chat.toolDetail.input") }}
              <span class="tabular-nums">{{ $t("chat.toolDetail.chars", { count: formatCount(detailState.detail.argsChars) }) }}</span>
            </p>
            <pre
              class="max-h-40 overflow-auto rounded bg-surface-1 p-1.5 font-mono break-all whitespace-pre-wrap text-ink select-text"
            >{{ formatToolArgs(detailState.detail.args, detailState.detail.argsTruncated) }}</pre>
            <p v-if="detailState.detail.argsTruncated" class="text-warn">
              {{
                $t("chat.toolDetail.truncated", {
                  shown: formatCount(shownChars(formatToolArgs(detailState.detail.args, true))),
                  total: formatCount(detailState.detail.argsChars),
                })
              }}
            </p>
            <p>
              {{ $t("chat.toolDetail.output") }}
              <span class="tabular-nums">{{ $t("chat.toolDetail.chars", { count: formatCount(detailState.detail.bodyChars) }) }}</span>
            </p>
            <pre
              class="max-h-64 overflow-auto rounded bg-surface-1 p-1.5 font-mono break-all whitespace-pre-wrap text-ink select-text"
            >{{ detailState.detail.body || $t("chat.toolDetail.empty") }}</pre>
            <p v-if="detailState.detail.bodyTruncated" class="text-warn">
              {{
                $t("chat.toolDetail.truncated", {
                  shown: formatCount(shownChars(detailState.detail.body)),
                  total: formatCount(detailState.detail.bodyChars),
                })
              }}
            </p>
          </template>
        </template>
      </div>
      </div>

      <!--
        場からの告知（起動・停止・役職変更・打ち切り・予算切れ・要約）。
        ツール実行と同じ細い行にする — **これは誰かの発言ではなく出来事の記録**で、
        吹き出しにすると発言と同じ重さで並び、会話そのものが読みにくくなる。
        判定は `isSystemNotice`（宛先が User = 配送されない告知）。
        予定の発火は System → Agent なので、ここには落ちず吹き出しのまま。
      -->
      <div
        v-else-if="entry.kind === 'message' && isSystemNotice(entry.row.message)"
        class="flex items-center gap-1.5 pl-9 text-[10px] text-ink-dim"
        :class="searchRowClass(entry.row.message.id)"
        :data-chat-row="entry.row.message.id"
      >
        <span class="inline-block size-1.5 shrink-0 rounded-full bg-accent" />
        <span class="selectable truncate" data-chat-text>{{ entry.row.message.content }}</span>
        <RelativeTime class="ml-auto shrink-0 tabular-nums" :ms="entry.row.message.tsMs" />
      </div>

      <div
        v-else
        class="flex gap-2"
        :class="[
          isMine(entry.row.message) ? 'flex-row-reverse' : 'flex-row',
          searchRowClass(entry.row.message.id),
        ]"
        :data-chat-row="entry.row.message.id"
      >
        <!-- アバター。連続発言では場所だけ空けて揃える。
             画像が設定されていればそれを、無ければ頭文字の円を出す。
             Fuseforks 発（入退室通知など）はブランドマークを出す —
             エージェントの発言ではなく、場そのものの声だと一目で分かるように。 -->
        <div class="w-7 shrink-0">
          <template v-if="!continuesTimeline(index)">
            <img
              v-if="iconFor(entry.row.message.from)"
              :src="iconFor(entry.row.message.from)!"
              class="size-7 rounded-full object-cover ring-1 ring-line"
              :title="avatarTitle(entry.row.message.from)"
              :alt="label(entry.row.message.from)"
            />
            <div
              v-else-if="entry.row.message.from.kind === 'system'"
              class="flex size-7 items-center justify-center rounded-full bg-surface-2 ring-1 ring-line"
              :title="label(entry.row.message.from)"
            >
              <!-- TitleBar と同じブランドマーク（3 ノードの三角形）。 -->
              <svg
                width="16"
                height="16"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                stroke-width="1.8"
                class="text-accent"
                aria-hidden="true"
              >
                <circle cx="12" cy="5" r="2.4" />
                <circle cx="5" cy="18" r="2.4" />
                <circle cx="19" cy="18" r="2.4" />
                <path d="M10.6 7 6.4 16M13.4 7l4.2 9M7.4 18h9.2" />
              </svg>
            </div>
            <div
              v-else
              class="flex size-7 items-center justify-center rounded-full text-[11px] font-semibold text-surface-0"
              :style="{ backgroundColor: avatarHue(entry.row.message.from) }"
              :title="avatarTitle(entry.row.message.from)"
            >
              {{ initial(entry.row.message.from) }}
            </div>
          </template>
        </div>

        <div
          class="flex min-w-0 max-w-[78%] flex-col"
          :class="isMine(entry.row.message) ? 'items-end' : 'items-start'"
        >
          <!-- 誰から誰へ。オーケストレーション画面なので宛先を落とさない。
               同報は「〇〇 他X名」に畳み、全宛先は hover で出す。 -->
          <p
            v-if="!continuesTimeline(index)"
            class="mb-0.5 flex gap-1 px-0.5 text-[10px] text-ink-dim"
            :title="toTitle(entry.row)"
          >
            <span class="font-medium text-ink">{{ label(entry.row.message.from) }}</span>
            <!-- 外の LLM からの依頼だと一目で分かるようにする（Spec 25 D6）。
                 **名前だけでは足りない** — 呼び名は利用者が自由に付けられるので、
                 送り手名だけでは「そういう呼び名の人間」と読めてしまう。 -->
            <span
              v-if="isExternal(entry.row.message)"
              class="rounded-sm bg-surface-2 px-1 text-[9px] text-ink-dim ring-1 ring-line"
            >
              {{ $t("chat.externalBadge") }}
            </span>
            <span>→ {{ toLabel(entry.row) }}</span>
          </p>

          <!--
            エージェント発言は Markdown 描画（md で返すことが多い）。
            renderMarkdown は html:false で生 HTML をエスケープするので、
            LLM 出力を v-html へ挿しても任意タグは注入されない。

            折り返しは wrap-anywhere（overflow-wrap: anywhere）。break-words では
            足りない — バブルは shrink-to-fit（列が items-start/end）なので幅の
            算出が min-content を基準に走り、break-word は min-content を
            「単語全体の幅」のまま縮めないため、URL やパスのような長い 1 トークンが
            バブルごと列の外へ押し広げる。anywhere は任意の位置を折り返し候補に
            数えるので min-content が縮み、幅の算出段階から収まる。
            min-w-0 は flex item の暗黙の min-width:auto（= min-content）を外し、
            max-w-full は親列（max-w-[78%]）を超えない上限。三点で 1 セット。
          -->
          <!-- 添付画像（Spec 23）。実体は attachments/ のファイルで、ここは
               参照から object URL を引いて出す。実体が消えていたら（D9 の GC）
               プレースホルダの枠 — 何も出さないと「添付したはずの画像が
               無かったことになる」ので、消えたことを消えたと言う。 -->
          <template v-for="att in entry.row.message.attachments ?? []" :key="att.id">
            <!-- 画像だけがインラインで見える。音声・動画・PDF は
                 **枠とファイル名で存在を示す**（Spec 36）— プレイヤーや
                 ビューアを内蔵すると、画面が「添付を扱う場所」に化ける。 -->
            <!-- 押すと大きく見る（Spec 76 P2 の実機の要望。利用者の画像も生成画像の写しも同じ）。
                 **画像は w-auto / h-auto で縦横比のまま縮める** — 幅と高さの属性（元の寸法）だけだと、
                 幅は会話の幅いっぱい・高さだけ max-h で抑えられ、縦長の絵が横に広い枠の中央に寄って
                 まわりの空白を ring が囲む（実機の指摘）。属性は残す — 読み込み前の縦横比の予約に使われる。
                 ボタンも w-fit で絵の大きさに揃える（押せる範囲を空白へ広げない）。 -->
            <button
              v-if="isImageAttachment(att) && attachmentUrl(att)"
              type="button"
              class="mb-1 block w-fit max-w-full cursor-zoom-in rounded-2xl"
              :title="$t('chat.imagePreviewHint', { name: att.fileName })"
              data-image-preview-open
              @click="openPreview(att)"
            >
              <img
                :src="attachmentUrl(att)!"
                :alt="att.fileName"
                class="h-auto max-h-64 w-auto max-w-full rounded-2xl object-contain ring-1 ring-line"
                :width="att.width"
                :height="att.height"
              />
            </button>
            <!-- 音声・動画・PDF はファイル名を出すだけなので、本体を読まない（N12 — 最大 12 MB を読んで
                 持ち続けていた）。代わりに保持期間で消えたかは分からず、消えていても名前の行が出る
                 （「入力欄へ」を押したときに入力欄が読んで確かめ、消えていれば断る）。 -->
            <div
              v-else-if="!isImageAttachment(att)"
              class="mb-1 inline-flex max-w-full items-center gap-2 rounded-2xl bg-surface-2 px-3 py-2 text-[11px] ring-1 ring-line"
            >
              <span class="shrink-0 rounded bg-surface-1 px-1 text-[10px] text-ink-dim">
                {{ $t(`chatInput.attachKind.${attachmentKindOf(att)}`) }}
              </span>
              <span class="truncate text-ink" :title="att.fileName">{{ att.fileName }}</span>
            </div>
            <div
              v-else-if="attachmentUrl(att) === null"
              class="mb-1 rounded-2xl bg-surface-2 px-3 py-2 text-[11px] text-ink-dim ring-1 ring-line"
            >
              {{ $t("chat.attachmentDeleted") }}
            </div>
            <!-- 「入力欄へ」（Spec 73 D5）。過去の添付を、いま選んでいるサーヴァントへ
                 渡し直す。出すのは**利用者とサーヴァントの発話**の添付（サーヴァントの返事には
                 生成画像の写しが付く — Spec 76 S76-3。コアの `find_reattachable` と同じ集合）で、
                 画像はファイルが消えていれば出さない（画像以外は本体を読まないので消えたかが分からず、
                 押したときに入力欄が確かめる）。送信はしない。
                 「入力欄へ」と「保存」は 1 行に並べる（2026-12-07 実機 — 2 段に積むと画像の下が間延びする）。
                 行の条件は「保存」と同じ（画像は消えていれば出さない）。 -->
            <div
              v-if="!isImageAttachment(att) || attachmentUrl(att)"
              class="mb-1 flex items-center gap-1"
              data-attachment-actions
            >
            <button
              v-if="canReattachFrom(entry.row.message) && (!isImageAttachment(att) || attachmentUrl(att))"
              type="button"
              class="inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-[10px] text-ink-dim transition hover:text-accent disabled:cursor-not-allowed disabled:opacity-40"
              :disabled="!canSend"
              :title="canSend ? $t('chat.reattachHint') : $t('chat.reattachBlocked')"
              data-reattach
              @click="reattach(att)"
            >
              <svg
                viewBox="0 0 24 24"
                class="size-3 shrink-0"
                fill="none"
                stroke="currentColor"
                stroke-width="2"
                stroke-linecap="round"
                stroke-linejoin="round"
                aria-hidden="true"
              >
                <path d="M9 14 4 9l5-5" />
                <path d="M4 9h10.5a5.5 5.5 0 0 1 0 11H11" />
              </svg>
              {{ $t("chat.reattach") }}
            </button>
            <!-- 「保存」（2026-12-07）。写しを人が選んだ場所へコピーする。保存ダイアログはコア側
                 （Rust）で開き、保存先のパスは画面を通らない。画像以外は本体を読まないので、消えていたら
                 押したときに通知で言う。**アイコンだけ**（実機 — 下向きの矢印で分かる）。名前は
                 `aria-label` とホバーの説明が持つ。 -->
            <button
              type="button"
              class="inline-flex items-center rounded p-1 text-ink-dim transition hover:text-accent"
              :title="$t('chat.saveAttachmentHint')"
              :aria-label="$t('chat.saveAttachment')"
              data-attachment-save
              @click="orchestrator.saveAttachment(att.id, att.fileName)"
            >
              <svg
                viewBox="0 0 24 24"
                class="size-3 shrink-0"
                fill="none"
                stroke="currentColor"
                stroke-width="2"
                stroke-linecap="round"
                stroke-linejoin="round"
                aria-hidden="true"
              >
                <path d="M12 4v11" />
                <path d="m7 10 5 5 5-5" />
                <path d="M5 20h14" />
              </svg>
            </button>
            </div>
          </template>

          <!-- 会話の参照（Spec 58）。利用者が `@@` で添えた発話を、チップで示す。
               **押すと渡した写しが開く** — 個体が何を読んだかを、画面で確かめられる。
               写しは `message.quotes` に在るので IPC は要らない。高さは測らない
               （会話ペインは `zoom` の場所 — 座標計算を足さない）。 -->
          <template
            v-for="quote in entry.row.message.quotes ?? []"
            :key="quoteKey(entry.row.message.id, quote)"
          >
            <button
              type="button"
              class="mb-1 inline-flex max-w-full items-center gap-1.5 rounded-2xl bg-surface-2 px-3 py-1.5 text-left text-[11px] ring-1 ring-line transition hover:ring-accent/60"
              :aria-expanded="openQuotes.has(quoteKey(entry.row.message.id, quote))"
              :title="$t('chat.quote.toggle')"
              data-quote-chip
              @click="toggleQuote(entry.row.message.id, quote)"
            >
              <svg
                viewBox="0 0 24 24"
                class="size-3 shrink-0 text-ink-dim transition-transform"
                :class="openQuotes.has(quoteKey(entry.row.message.id, quote)) ? 'rotate-90' : ''"
                fill="none"
                stroke="currentColor"
                stroke-width="2"
                stroke-linecap="round"
                stroke-linejoin="round"
                aria-hidden="true"
              >
                <path d="m9 6 6 6-6 6" />
              </svg>
              <span class="truncate text-ink">
                {{ $t("chat.quote.label", { name: quoteFromName(quote) }) }}
              </span>
              <span class="shrink-0 text-[10px] text-ink-dim tabular-nums">
                <RelativeTime :ms="quote.tsMs" /> ·
                {{ $t("chat.toolDetail.chars", { count: formatCount(quote.totalChars) }) }}
              </span>
            </button>
            <div
              v-if="openQuotes.has(quoteKey(entry.row.message.id, quote))"
              class="mb-1 w-full max-w-full rounded-lg bg-surface-2 p-2 text-[10px] text-ink-dim ring-1 ring-line"
            >
              <pre
                class="max-h-64 overflow-auto rounded bg-surface-1 p-1.5 font-sans break-all whitespace-pre-wrap text-ink select-text"
              >{{ quote.text }}</pre>
              <p v-if="quote.truncated" class="mt-1 text-warn">
                {{
                  $t("chat.toolDetail.truncated", {
                    shown: formatCount(shownChars(quote.text)),
                    total: formatCount(quote.totalChars),
                  })
                }}
              </p>
            </div>
          </template>

          <!-- スキル（Spec 83）。利用者が `/名前` で添えた手順を、参照と同じチップで示す。
               押すと送った本文の写しが開く（写しは `message.skill` に在る）。 -->
          <template v-if="entry.row.message.skill">
            <button
              type="button"
              class="mb-1 inline-flex max-w-full items-center gap-1.5 rounded-2xl bg-surface-2 px-3 py-1.5 text-left text-[11px] ring-1 ring-line transition hover:ring-accent/60"
              :aria-expanded="openSkills.has(entry.row.message.id)"
              :title="$t('chat.skill.toggle')"
              data-skill-chip
              @click="toggleSkill(entry.row.message.id)"
            >
              <svg
                viewBox="0 0 24 24"
                class="size-3 shrink-0 text-ink-dim transition-transform"
                :class="openSkills.has(entry.row.message.id) ? 'rotate-90' : ''"
                fill="none"
                stroke="currentColor"
                stroke-width="2"
                stroke-linecap="round"
                stroke-linejoin="round"
                aria-hidden="true"
              >
                <path d="m9 6 6 6-6 6" />
              </svg>
              <span class="truncate text-ink">
                {{ $t("chat.skill.label", { name: entry.row.message.skill.name }) }}
              </span>
              <span class="shrink-0 text-[10px] text-ink-dim tabular-nums">
                {{ $t("chat.toolDetail.chars", { count: formatCount(shownChars(entry.row.message.skill.text)) }) }}
              </span>
            </button>
            <div
              v-if="openSkills.has(entry.row.message.id)"
              class="mb-1 w-full max-w-full rounded-lg bg-surface-2 p-2 text-[10px] text-ink-dim ring-1 ring-line"
            >
              <pre
                class="max-h-64 overflow-auto rounded bg-surface-1 p-1.5 font-sans break-all whitespace-pre-wrap text-ink select-text"
              >{{ entry.row.message.skill.text }}</pre>
            </div>
          </template>

          <!-- コアからサーヴァントへの依頼文は、見出し 1 行のチップに畳む（lib/systemDispatch.ts）。
               予定が短い間隔で回ると、同じ依頼文の吹き出しが会話を埋めるため。押すと下の吹き出しが開く。 -->
          <button
            v-if="isSystemDispatch(entry.row.message)"
            type="button"
            class="flex max-w-full items-center gap-1.5 py-0.5 text-left text-[10px] text-ink-dim hover:text-ink"
            :aria-expanded="expandedPrompts.has(entry.row.message.id)"
            :title="$t('chat.dispatch.toggle')"
            data-dispatch-chip
            @click="togglePrompt(entry.row.message.id)"
          >
            <!-- 並びはツール行と同じ（開閉の矢印 → 印 → 文）。枠は付けない — 吹き出しに見えると、畳んだ意味が薄れる。 -->
            <svg
              class="size-2.5 shrink-0 transition-transform"
              :class="expandedPrompts.has(entry.row.message.id) ? 'rotate-90' : ''"
              viewBox="0 0 16 16"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
            >
              <path d="m6 4 4 4-4 4" />
            </svg>
            <!-- アンテナ。ツール行の成否の丸の席に置く（コアが送った文で、成否を持たない）。 -->
            <svg
              class="size-3 shrink-0 text-accent"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="1.8"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
              data-dispatch-icon
            >
              <circle cx="12" cy="9" r="1.5" />
              <path d="M12 10.5V21" />
              <path d="M8.5 12.5a5 5 0 0 1 0-7M15.5 5.5a5 5 0 0 1 0 7" />
              <path d="M5.5 15.5a9.5 9.5 0 0 1 0-13M18.5 2.5a9.5 9.5 0 0 1 0 13" />
            </svg>
            <span class="truncate">{{ dispatchHeadline(entry.row.message.content) }}</span>
            <span class="shrink-0 tabular-nums">
              {{ $t("chat.toolDetail.chars", { count: formatCount(shownChars(entry.row.message.content)) }) }}
            </span>
          </button>

          <div
            v-if="isRenderedAsMarkdown(entry.row.message)"
            class="md-body selectable min-w-0 max-w-full rounded-2xl rounded-tl-sm bg-surface-2 px-3 py-2 text-[12px] leading-relaxed wrap-anywhere text-ink"
            data-chat-text
            @click="onMarkdownClick($event, entry.row.message)"
            v-html="markdownOf(entry.row.message)"
          />
          <div
            v-else-if="
              !isFoldedDispatch(entry.row.message) &&
              (entry.row.message.content ||
                (!entry.row.message.attachments?.length &&
                  !entry.row.message.quotes?.length &&
                  !entry.row.message.skill))
            "
            class="selectable min-w-0 max-w-full px-3 py-2 text-[12px] leading-relaxed wrap-anywhere whitespace-pre-wrap"
            :class="
              isMine(entry.row.message)
                ? 'rounded-2xl rounded-tr-sm bg-accent text-surface-0'
                : 'rounded-2xl rounded-tl-sm bg-surface-2 text-ink'
            "
            data-chat-text
          >
            <!-- 行数の制限は内側の要素に掛ける。吹き出し（余白 py-2 を持つ側）に掛けると、
                 overflow が隠すのは余白の外側なので、7 行目の上半分が下の余白に描かれる
                 （2026-09-14 実機で観測、headless Edge の再現で確認）。 -->
            <div
              :class="
                isCollapsiblePrompt(entry.row.message) &&
                !expandedPrompts.has(entry.row.message.id)
                  ? 'line-clamp-6'
                  : ''
              "
            >{{ entry.row.message.content }}</div>
          </div>
          <!-- 長い自分の発言だけ畳む（lib/longPrompt.ts）。畳むのは見え方だけで、
               コピーは下の行のボタンが全文を写す。 -->
          <button
            v-if="isCollapsiblePrompt(entry.row.message)"
            type="button"
            class="mt-0.5 px-0.5 text-[10px] text-ink-dim hover:text-ink"
            :aria-expanded="expandedPrompts.has(entry.row.message.id)"
            @click="togglePrompt(entry.row.message.id)"
          >
            {{
              expandedPrompts.has(entry.row.message.id)
                ? $t("chat.collapsePrompt")
                : $t("chat.expandPrompt")
            }}
          </button>

          <!-- 接地の来歴。規則は lib/grounding.ts、見た目は GroundingNote.vue。
               接地していない発話（大多数）では null になり、欄ごと出ない。 -->
          <GroundingNote v-if="grounding(entry.row.message)" :view="grounding(entry.row.message)!" />

          <!-- 思考の要約。**接地とは別の枠**（Spec 33 D6）。要約が返らない回は
               普通にあり（ツールループの回がほぼそれ）、そこでは欄ごと出ない。
               出ないことは「思考しなかった」ではない — 量は turn: 行が持つ。 -->
          <ThinkingNote v-if="thinking(entry.row.message)" :view="thinking(entry.row.message)!" />

          <!-- hop（転送回数）は常時表示から時刻の hover へ退避した。
               診断情報であって日常の閲覧には要らない（情報は消さず場所を変える）。
               空いた席にコピーを置く。コピーするのは生テキスト。 -->
          <p class="mt-0.5 flex items-center gap-1.5 px-0.5 text-[10px] text-ink-dim tabular-nums">
            <RelativeTime
              :ms="entry.row.message.tsMs"
              :extra-title="$t('chat.hopTitle', { hop: entry.row.message.hop })"
            />
            <!-- 作業中に送って、今のターンの次の周に入った発話の印（Spec 84 D7）。次のターンになった発話には
                 付かない — 答えが 1 つか 2 つかの違いを、送った発話の側で読めるようにする。メモリだけ。 -->
            <span
              v-if="steeredRound(state.steerMarks, entry.row.message.id) !== null"
              data-steer-mark
              class="rounded border border-accent/40 px-1 leading-tight text-accent"
              :title="$t('chat.steeredTitle', { round: steeredRound(state.steerMarks, entry.row.message.id) })"
            >{{ $t("chat.steered") }}</span>
            <span v-if="entry.row.message.tokens">{{ $t("chat.tokens", { count: entry.row.message.tokens }) }}</span>
            <button
              type="button"
              class="rounded px-0.5 leading-none transition-colors"
              :class="
                copiedId === entry.row.message.id
                  ? 'text-run'
                  : 'text-ink-dim hover:text-accent'
              "
              :title="
                copiedId === entry.row.message.id ? $t('chat.copied') : $t('chat.copy')
              "
              @click.stop="copyMessage(entry.row.message)"
            >
              {{ copiedId === entry.row.message.id ? "✓" : "⧉" }}
            </button>
            <!-- この依頼の流れ（Spec 80 D5）。図の根の発話にだけ出す（`causalRootIds`）。 -->
            <button
              v-if="causalRootIds.has(entry.row.message.id)"
              type="button"
              class="rounded px-0.5 leading-none text-ink-dim transition-colors hover:text-accent"
              :title="$t('causal.open')"
              :aria-label="$t('causal.open')"
              data-causal-open
              @click.stop="openCausal(entry.row.message.id)"
            >
              <svg
                viewBox="0 0 16 16"
                class="size-3"
                fill="none"
                stroke="currentColor"
                stroke-width="1.6"
                stroke-linecap="round"
                aria-hidden="true"
              >
                <path d="M2 3.5h7M4.5 8h8M7 12.5h6.5" />
              </svg>
            </button>
          </p>

          <!-- 次の候補（Spec 90）。元になった答えの下にだけ出す。押すとそのまま送るので、文は切らずに全部見せる。
               Shift を押しながらなら入力欄へ（mousedown を止めるのは、Shift + クリックが文字の選択を伸ばすため）。 -->
          <div
            v-if="state.nextSteps?.messageId === entry.row.message.id"
            class="mt-1.5 flex flex-col items-start gap-1"
            role="group"
            :aria-label="$t('chat.nextSteps.label')"
            data-next-steps
          >
            <button
              v-for="item in state.nextSteps.items"
              :key="item"
              type="button"
              class="max-w-full rounded-lg border border-line bg-surface-1 px-2.5 py-1 text-left text-[11px] wrap-anywhere text-ink transition-colors hover:border-accent hover:text-accent disabled:opacity-40 disabled:hover:border-line disabled:hover:text-ink"
              :disabled="!canSendNextStep"
              :title="$t(input?.hasDraft ? 'chat.nextSteps.sendWithDraft' : 'chat.nextSteps.send', { name: label(entry.row.message.from) })"
              @mousedown.shift.prevent
              @click="pickNextStep($event, item)"
            >
              {{ item }}
            </button>
          </div>
        </div>
      </div>
      </template>

      <!-- 入力中バブル。応答の生成中（LLM 呼び出し + ツール実行）に出す。 -->
      <div v-for="agent in typingAgents" :key="`typing-${agent.id}`" class="flex gap-2">
        <div class="w-7 shrink-0">
          <img
            v-if="state.icons[agent.id]"
            :src="state.icons[agent.id]!"
            class="size-7 rounded-full object-cover ring-1 ring-line"
            :title="agentTitle(agent)"
            :alt="agent.name"
          />
          <div
            v-else
            class="flex size-7 items-center justify-center rounded-full text-[11px] font-semibold text-surface-0"
            :style="{ backgroundColor: hueOfName(agent.name) }"
            :title="agentTitle(agent)"
          >
            {{ avatarInitial(agent.name) }}
          </div>
        </div>
        <div
          class="typing-bubble rounded-2xl rounded-tl-sm bg-surface-2 px-3 py-2.5"
          :title="$t('chat.typingTitle', { name: agent.name })"
        >
          <span class="typing-dot" /><span class="typing-dot" /><span class="typing-dot" />
          <!--
            周回数のバッジ（2026-10-15）。ツールを呼んだターンでだけ点の右に出る — 分単位の
            ターンで、画面の変化が点の点滅だけだと止まっているのか進んでいるのかが読めない。
            **普段は数だけ**（回る矢印 + N）。上限の 8 割からだけ「N / 上限」と警告色
            （規則は lib/typingRound.ts）。全文は title で読める。アイコンは要約ボタンと同じ
            SVG — 絵文字の ⟳ は字形と大きさが環境ごとに変わり、色も継承しない。
          -->
          <span
            v-if="state.toolRound[agent.id]"
            class="typing-round"
            :class="roundBadgeOf(agent).nearLimit ? 'typing-round-near' : ''"
            :title="typingRoundText(agent)"
            :aria-label="typingRoundText(agent)"
          >
            <svg
              class="typing-round-icon size-3"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="2.2"
              stroke-linecap="round"
              aria-hidden="true"
            >
              <path d="M20 12a8 8 0 1 1-2.3-5.7" />
              <path d="M20 4v5h-5" />
            </svg>
            <span class="tabular-nums">{{ roundBadgeOf(agent).label }}</span>
          </span>
        </div>
        <!--
          ターンの打ち切り（Spec 10）。切りたくなるのは「考え込んでいる相手」を
          見ているときなので、入力中バブルの隣が最短。検知は周回境界（飛行中の
          LLM 呼び出しは完走する）ので、押してから止まるまで間がある —
          その間は「停止要求中…」で「押せている」ことを見せる。
        -->
        <button
          v-if="!state.interruptPending[agent.id]"
          class="self-center rounded border border-line px-1.5 py-0.5 text-[10px] text-ink-dim transition hover:border-warn hover:text-warn"
          :title="$t('chat.interruptTurnTitle', { name: agent.name })"
          :aria-label="$t('chat.interruptTurnAria', { name: agent.name })"
          @click="orchestrator.interruptTurn(agent.id)"
        >
          {{ $t("chat.interruptTurn") }}
        </button>
        <span v-else class="self-center text-[10px] text-ink-dim">
          {{ $t("chat.interruptPending") }}
        </span>
      </div>

      <p v-if="!rows.length && !typingAgents.length" class="py-10 text-center text-[11px] text-ink-dim">
        {{ $t("chat.empty") }}
      </p>

      <!--
        最新へ飛ぶボタン（2026-11-08）。末尾が見えていないときだけ出る（`atBottom`）。
        流れる側の最後に高さ 0 の sticky の行を置き、その下端の中央にボタンを浮かせる — 流れる側を
        別の要素で包まず、要素の座標も測らない。応答を作っている個体がいる間は ↓ の代わりに
        入力中バブルと同じ三点が波打つ（押せば同じく末尾へ）。
      -->
      <div v-if="!atBottom" class="pointer-events-none sticky bottom-0 h-0" data-jump-latest>
        <button
          class="chat-jump pointer-events-auto absolute bottom-1 left-1/2 flex -translate-x-1/2 size-8 items-center justify-center rounded-full border border-line bg-surface-2 text-ink-dim shadow-md transition hover:border-accent hover:text-accent"
          :title="typingAgents.length ? $t('chat.jumpToLatestBusy') : $t('chat.jumpToLatest')"
          :aria-label="typingAgents.length ? $t('chat.jumpToLatestBusy') : $t('chat.jumpToLatest')"
          @click="jumpToLatest"
        >
          <span v-if="typingAgents.length" class="chat-jump-dots" aria-hidden="true">
            <span class="typing-dot" /><span class="typing-dot" /><span class="typing-dot" />
          </span>
          <svg
            v-else
            class="size-4"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <path d="M12 5v14M6 13l6 6 6-6" />
          </svg>
        </button>
      </div>
    </div>

    <!--
      コマンドの承認待ち（2026-10-19）。会話の途中に行として挿さず、入力欄の上に置く —
      承認すると消えるものを会話の流れに混ぜると、行が途中から消えるか古い行が残る。
      会話の表示倍率は掛けない（見出し行と同じく、ペインの枠の側の要素）。
    -->
    <div
      v-if="approval"
      class="flex shrink-0 items-center gap-2 border-t border-warn/40 bg-warn/10 px-3 py-1.5 text-[11px] text-warn"
      role="status"
    >
      <span class="min-w-0 truncate" :title="$t(approval.key, approval.params)">
        {{ $t(approval.key, approval.params) }}
      </span>
      <button
        class="ml-auto shrink-0 rounded border border-warn/60 px-1.5 py-0.5 text-[10px] transition hover:bg-warn/20"
        @click="emit('open-command-approval')"
      >
        {{ $t("chat.approvalOpen") }}
      </button>
    </div>

    <!--
      担当が出した「次の回」の提案（Spec 92）。承認待ちの帯と同じく入力欄の上に置き、会話の流れには挿さない。
      承認と却下はここで押せる。依頼文は先頭の 1 行だけ出し、「全文」でその場に開く（ホバーと目標のタブでも読める）。
    -->
    <div
      v-if="proposal"
      class="flex shrink-0 flex-wrap items-center gap-x-2 gap-y-1 border-t border-accent/40 bg-accent/10 px-3 py-1.5 text-[11px] text-ink"
      role="status"
      data-proposal-banner
    >
      <span class="min-w-0 flex-1 basis-48 truncate" :title="proposal.message">
        {{
          $t("chat.proposalBanner", {
            name: proposal.owner,
            title: proposal.title,
            time: proposalTime(proposal.atMs),
          })
        }}
        <span class="text-ink-dim">{{ proposal.headline }}</span>
      </span>
      <button
        v-if="proposal.others > 0"
        class="shrink-0 text-[10px] text-ink-dim underline hover:text-ink"
        @click="emit('open-schedules')"
      >
        {{ $t("chat.proposalMore", { count: proposal.others }) }}
      </button>
      <button
        class="shrink-0 rounded border border-line px-1.5 py-0.5 text-[10px] transition hover:border-accent hover:text-accent"
        :aria-expanded="proposalOpened === proposalKey"
        data-proposal-full
        @click="proposalOpened = proposalOpened === proposalKey ? null : proposalKey"
      >
        {{ $t("chat.proposalFull") }}
      </button>
      <label
        class="flex shrink-0 items-center gap-1 text-[10px] text-ink-dim"
        :title="$t('goals.proposalContinueHint')"
      >
        <input v-model="settings.proposalContinueSession" type="checkbox" />
        {{ $t("goals.proposalContinue") }}
      </label>
      <button
        class="shrink-0 rounded border border-line px-1.5 py-0.5 text-[10px] transition hover:border-fail hover:text-fail disabled:opacity-40"
        :disabled="proposalBusy"
        @click="rejectProposal(proposal.goalId)"
      >
        {{ $t("goals.proposalReject") }}
      </button>
      <button
        class="shrink-0 rounded bg-accent px-1.5 py-0.5 text-[10px] font-medium text-surface-0 disabled:opacity-40"
        :disabled="proposalBusy"
        @click="approveProposal(proposal.goalId)"
      >
        {{ $t("chat.proposalApprove") }}
      </button>
      <p
        v-if="proposalOpened === proposalKey"
        class="selectable max-h-64 w-full overflow-y-auto whitespace-pre-wrap rounded border border-line bg-surface-0 p-2"
      >{{ proposal.message }}</p>
    </div>

    <GoalSuggestionBanner
      v-if="suggestion"
      :banner="suggestion"
      @edit="emit('open-schedules', $event)"
      @more="emit('open-schedules')"
    />

    <ChatInput
      ref="input"
      class="chat-zoom"
      :disabled="!canSend"
      :placeholder="placeholder"
      :blocked-reason="blockedReason"
      :agent-id="targetAgent?.id ?? null"
      :work-dir="targetAgent?.workDir ?? null"
      :can-clear="timeline.length > 0"
      :context-length="targetTemplate?.contextLength ?? null"
      :last-prompt-tokens="targetAgent?.lastPromptTokens ?? null"
      :target-busy="targetBusy"
      :submit="send"
      @clear-view="clearChatView"
    />

    <SessionDialog
      v-if="sessionsOpen"
      @close="sessionsOpen = false"
      @prefill="prefill"
    />

    <CausalTimelineDialog
      v-if="causalOpen"
      :session-id="causalOpen.sessionId"
      :root-id="causalOpen.rootId"
      @close="causalOpen = null"
    />

    <ImagePreview
      v-if="preview"
      :src="preview.src"
      :name="preview.name"
      :width="preview.width"
      :height="preview.height"
      @close="preview = null"
      @save="orchestrator.saveAttachment(preview.id, preview.name)"
    />
  </div>
</template>

<style scoped>
.chat-panel {
  container-type: inline-size;
  container-name: chat-panel;
}

.chat-action-label {
  display: none;
}

/*
 * 全ターン停止だけ、触れた瞬間にネオン寄りの赤へ上げる。
 *
 * **押せるときだけ光らせる**（`:not(:disabled)`）。飛行中のターンが無いときは
 * 押しても何も起きないので、触れて反応すると「押せる」という嘘になる。
 * 光は色そのものの drop-shadow で、暗い下地でも輪郭が滲まない程度に留める。
 */
.chat-action-danger:hover:not(:disabled) {
  color: var(--color-fail-hot);
  filter: drop-shadow(0 0 5px color-mix(in oklab, var(--color-fail-hot) 55%, transparent));
}

@container chat-panel (min-width: 600px) {
  .chat-action {
    display: inline-flex;
    width: auto;
    gap: 4px;
    padding: 0 4px;
  }

  .chat-action-label {
    display: inline;
    font-size: 10px;
  }
}

/*
 * 会話の検索（2026-10-15）。一致した行は淡い枠、現在位置はアクセントの枠。
 * 文字そのものの光は style.css の `::highlight(chat-search)`（Highlight API はグローバル）。
 * 枠は `outline` で描く — 行の箱の大きさを変えない（`border` だと 1px 分だけ行が動く）。
 */
.chat-search-row {
  outline: 1px solid color-mix(in oklab, var(--color-accent) 35%, transparent);
  outline-offset: 2px;
  border-radius: 10px;
}
.chat-search-row-current {
  outline: 2px solid var(--color-accent);
}
.chat-search-button {
  display: grid;
  place-items: center;
  width: 20px;
  height: 20px;
  border-radius: 4px;
  color: var(--color-ink-dim);
  transition: color 0.12s;
}
.chat-search-button:hover:not(:disabled) {
  color: var(--color-accent);
}
.chat-search-button:disabled {
  opacity: 0.4;
}

/*
 * 周回数のバッジ（2026-10-15）。点の右に置く小さな丸い札。上限が近いときだけ警告色。
 * 矢印は点の波とは別の周期でゆっくり回す — 同じ周期にすると 1 つの模様に見えて
 * 「別の情報」だと読めない。
 */
.typing-round {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  margin-left: 6px;
  padding: 1px 6px 1px 4px;
  border: 1px solid var(--color-line);
  border-radius: 9999px;
  background-color: var(--color-surface-1);
  color: var(--color-ink-dim);
  font-size: 10px;
  line-height: 1.2;
}
.typing-round-near {
  color: var(--color-warn);
  border-color: color-mix(in oklab, var(--color-warn) 60%, transparent);
}
.typing-round-icon {
  animation: typing-spin 1.8s linear infinite;
}
@keyframes typing-spin {
  to {
    transform: rotate(360deg);
  }
}

/* 入力中バブルの 3 点アニメーション。位相を 1/6 周期ずつずらして波にする。 */
.typing-bubble {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}
.typing-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background-color: var(--color-ink-dim);
  animation: typing-wave 1.2s ease-in-out infinite;
}
.typing-dot:nth-child(2) {
  animation-delay: 0.2s;
}
.typing-dot:nth-child(3) {
  animation-delay: 0.4s;
}
/* 最新へ飛ぶボタンの中の三点。入力中バブルと同じ動きを、ボタンの大きさに合わせて小さく。 */
.chat-jump-dots {
  display: inline-flex;
  align-items: center;
  gap: 3px;
}
.chat-jump-dots .typing-dot {
  width: 4px;
  height: 4px;
  background-color: currentColor;
}
@keyframes typing-wave {
  0%,
  60%,
  100% {
    opacity: 0.35;
    transform: translateY(0);
  }
  30% {
    opacity: 1;
    transform: translateY(-3px);
  }
}
</style>
