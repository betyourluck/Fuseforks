<script setup lang="ts">
/**
 * 中央ペイン上部: サーヴァントの絆（旧「村の地図」）。
 *
 * **描画は `v-network-graph`**（2026-08-13 に Vue Flow から差し替えた試作）。
 * 選んだ理由は 2 つで、**1 つ目が決定的**:
 *
 * - **SVG で、ノードを Vue のスロットで描ける。** 色は CSS から引けるので
 *   「配色は `style.css` の 1 箇所」の規律が破れない。canvas（vis-network）だと
 *   描画コードが色の 2 箇所目になり、テーマの切り替えに自前で追従する羽目になる
 * - **`layouts.nodes` が `topologyPositions` と 1 対 1。** 既にある IPC と
 *   `world.json` の欄がそのまま使える
 *
 * **座標は人が置く**（`SimpleLayout`）。自動整列は入れていない —
 * 「なくてもよいかもしれない」が利用者の裁定で、規則的な配置は実機で
 * 2 度却下されている（円環・エゴ中心の放射とも「網ではなく図表に見える」）。
 * 埋めるのは**一度も置かれていない個体だけ**で、規則は `lib/kizunaSeed`。
 * 左下の「重なりをほどく」（2026-10-27）も並べ直しではなく、近すぎる組を離すだけ
 * （`lib/kizunaUntangle`）。押したときだけ動き、離れている個体の座標には触れない。
 *
 * **失ったものが 1 つある** — このライブラリには**辺をドラッグで作る機構が無い**
 * （イベントに接続系が無い）。Spec 21 の 3 経路のうち**ハンドル引きが消える**。
 * カードの drop と役職ダイアログのチェックは残るので、辺を作れなくはならない。
 * **2026-10-24 に地図の上の入口を足した** — ノードの右クリックメニュー「ここから絆を伸ばす」→
 * 行き先のノードをクリック（接続モード）。ドラッグはノードの配置の移動に使っているので、
 * 張る操作はクリック 2 回にした。規則は drop と同じ `tieAddition`。
 *
 * 辺の追加・削除はグラフ上の操作をそのままコアへ流す。
 * 自己ループと未登録先はコア側が拒否するので、ここでは事前検査しない
 * （検査を二重に持つと、片方だけ直したときに規則が食い違う）。接続モードで張るときだけは
 * カード drop と同じ `tieAddition` を通す — 接続済みの相手を「張れなかった」と光らせるため。
 */
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import {
  VNetworkGraph,
  defineConfigs,
  type Edges,
  type EventHandlers,
  type Layouts,
  type Nodes,
} from "v-network-graph";
import "v-network-graph/lib/style.css";

import { compactNumber } from "../lib/format";
import {
  JUDGE_MARKER_COLOR,
  drawDirection,
  edgeIsLit,
  edgeIsLive,
  edgeKey,
} from "../lib/kizunaEdges";
import { roleBadge } from "../lib/roleLabel";
import { fitMargin } from "../lib/kizunaFit";
import { visibleLayouts } from "../lib/kizunaSeed";
import { hasOverlap, untangle } from "../lib/kizunaUntangle";
import { visibleAgents, visibleEdges } from "../lib/agentGroups";
import { useActivityFocus } from "../composables/useActivityFocus";
import { useHiddenGroups } from "../composables/useHiddenGroups";
import { useJudgeDialog } from "../composables/useJudgeDialog";
import { judgeEdges, judgeStatusText, shownJudges } from "../lib/judges";
import { avatarHue, avatarInitial } from "../lib/avatar";
import { tieAddition } from "../lib/kizunaDrop";
import { canStartLink, edgeCutPlan, type EdgeCut } from "../lib/kizunaLink";
import { askChoice } from "../composables/useConfirm";
import PaneToggle from "./PaneToggle.vue";
import TieCutVisual from "./TieCutVisual.vue";
import { useOrchestrator } from "../composables/useOrchestrator";
import { useUiSettings } from "../composables/useUiSettings";
import { useMoveSelection } from "../composables/useMoveSelection";
import { isShiftKey } from "../lib/moveSelection";
import { STATUS_LABEL_KEYS, type AgentId } from "../types";

const { t } = useI18n();

const orchestrator = useOrchestrator();
const { state } = orchestrator;
const hiddenGroups = useHiddenGroups();
const { settings } = useUiSettings();
/** 移動のための複数選択（Shift の間だけ。会話の選択とは別物 — `lib/moveSelection.ts`）。 */
const { shiftHeld, selection: moveSelection, clear: clearMoveSelection } = useMoveSelection();
/** ドラッグ中に Shift を離しても、ドラッグが終わるまで選択を残す（途中で追従が外れないように）。 */
const dragging = ref(false);
const judgeDialog = useJudgeDialog();
/**
 * 作業状況の盤が触れている依頼（Spec 88 D7）。**光らせるだけ** — 読むのは輪のクラスと辺の太さの
 * 2 箇所で、視点・選択・配置・見えている個体には使わない。
 */
const { focus: activityFocus } = useActivityFocus();

const graph = ref<InstanceType<typeof VNetworkGraph> | null>(null);
const canvas = ref<HTMLElement | null>(null);

/** ノードの見た目の寸法（SVG 座標）。`configs` と slot の両方が読む。 */
const NODE_RADIUS = 26;

/**
 * ズームの上限。`configs.view.maxZoomLevel` と `fit()` の余白計算が同じ値を読む —
 * 2 箇所に書くと「Fit が上限を超えた zoom を要求して pan だけがずれる」（#122）が戻る。
 */
const MAX_ZOOM = 2;

/**
 * 「重なりをほどく」で離す中心どうしの距離。円だけなら直径 52 で足りるが、**名前は円の下に
 * 出る**（円の下端から 14 + 字 11）ので、縦に並ぶと名前が下の円へ届き、横に並ぶと
 * 8 字ほどの名前（約 88px）どうしがぶつかる。両方を避ける幅として 96。
 */
const UNTANGLE_GAP = NODE_RADIUS * 2 + 44;

/* ------------------------------------------------------------------ *
 * データ
 * ------------------------------------------------------------------ */

/**
 * 見えている個体（Spec 51）。隠したグループの個体はノードも辺も描かない —
 * **無所属は決して隠れない**。座標の真実は `state.topologyPositions`（`world.json`）に
 * あり、地図へ渡す `layouts` には**見えている個体だけ**を載せる（`visibleLayouts`）—
 * v-network-graph の Fit は `layouts` の全件で外接矩形を取るので、隠れた個体の座標を
 * 残すと Fit が関係ない位置へ寄る（実機 2026-09-08）。出し直せば置いた場所に戻る。
 */
const visible = computed(() => visibleAgents(state.agents, state.groups, hiddenGroups.hidden));

/**
 * 判断役（Spec 62 D9）。**グループには入らない。** ノードの形を変え（菱形・アバター無し）、
 * 押すと編集ダイアログが開く（選択状態は変えない）。`isJudge` は隠れているかを問わず
 * 「判断役の id か」の分類（`judgeIds` は全員）。
 */
const judgeIds = computed(() => new Set(state.judges.map((j) => j.id)));
const isJudge = (id: string) => judgeIds.value.has(id);
const judgeOf = (id: string) => state.judges.find((j) => j.id === id) ?? null;

/**
 * 地図に出す判断役（2026-11-29 利用者要望「非表示に連動する」）。連動先のグループを隠していれば
 * その判断役も隠す — **表示だけ**で、判断役の評価・配送・ツールの提示は変わらない（コアはこの
 * 欄を読まない）。連動しない・連動先が引けない判断役は常に見える（`shownJudges`）。
 */
const shownJudgeList = computed(() => shownJudges(state.judges, state.groups, hiddenGroups.hidden));

/** 地図に載る id（見えているサーヴァント + 出している判断役）。 */
const visibleIds = computed(
  () => new Set([...visible.value.map((a) => a.id), ...shownJudgeList.value.map((j) => j.id)]),
);

/**
 * 可視集合が変わったら地図の部品を**作り直す**（`:key`）。
 *
 * 目的は「隠した / 出した直後に、残った個体へ Fit し直す」こと — 作り直しの `view:load` が
 * `fit()` を呼ぶ。ライブラリの内部の写し（`layouts` を `Object.assign` で足すだけで、消した
 * 鍵が残る）を捨てる効果もあるが、Fit の矩形は描画の `getBBox()` から取るので
 * （`scalingObjects: true` の枝）、残った座標が Fit を狂わせていたわけではない —
 * #122 の真因はズームの clamp（`MAX_ZOOM` と `fit()` の余白を見よ）。
 */
const visibleKey = computed(() => [...visibleIds.value].join(","));

const nodes = computed<Nodes>(() => {
  const result: Nodes = {};
  for (const agent of visible.value) {
    // **`selected` を載せるのは `configs` が読むため。** 選択で半径が変わるので、
    // ここを持たせないと辺の端が旧い半径のまま刺さる。
    result[agent.id] = { name: agent.name, selected: agent.id === state.selectedAgentId };
  }
  for (const judge of shownJudgeList.value) {
    result[judge.id] = { name: judge.name, selected: false, judge: true };
  }
  return result;
});

/**
 * 辺。**双方向の接続は 2 本ではなく、両端に矢を持つ 1 本にまとめる。**
 *
 * 2 本並べると、同じ 2 点を結ぶ線が重なって太い 1 本にしか見えないうえ、
 * 矢が両端に付いた状態と区別がつかない。だったら初めから 1 本で描いて、
 * 「双方向である」ことを形で示すほうが正しい。
 */
const edges = computed<Edges>(() => {
  const exists = (source: AgentId, target: AgentId) =>
    state.edges.some((e) => e.source === source && e.target === target);

  /** 左ペインでの並び順。**引けなければ末尾へ**（`NaN` を作らない）。 */
  const orderOf = (id: AgentId) =>
    state.agents.find((a) => a.id === id)?.order ?? Number.MAX_SAFE_INTEGER;

  const result: Edges = {};
  const seen = new Set<string>();

  // 両端が見えている辺だけ（Spec 51 D3）。片端だけ描くと宙に浮いた線になる。
  for (const edge of visibleEdges(state.edges, visibleIds.value)) {
    const bidirectional = exists(edge.target, edge.source);
    // サーヴァント → 判断役の絆は鍵の頭で印を付ける（色を CSS で塗り分けるため。`edgeKey`）。
    const touchesJudge = isJudge(edge.source) || isJudge(edge.target);
    const id = edgeKey(
      bidirectional
        ? [edge.source, edge.target].sort().join("<->")
        : `${edge.source}->${edge.target}`,
      touchesJudge,
    );
    if (seen.has(id)) continue;
    seen.add(id);

    const [source, target] = drawDirection(
      edge.source,
      edge.target,
      bidirectional,
      orderOf,
    );
    result[id] = { source, target, bidirectional, touchesJudge };
  }

  // 判断役 → サーヴァント（Spec 62 D9）。**正本は `judge.toml` の `to`** で、保存しない。
  // **有効な判断役からしか描かない**（`judgeEdges`）。破線にするのは、色が既に通常の辺を
  // 意味しているから。行き先が隠れたグループに居れば描かない（片端だけの線を作らない）。
  // 判断役そのものが隠れていれば（連動先のグループを隠した）線ごと出さない。
  for (const edge of judgeEdges(shownJudgeList.value)) {
    if (!visibleIds.value.has(edge.to)) continue;
    result[edgeKey(`${edge.from}->${edge.to}`, true)] = {
      source: edge.from,
      target: edge.to,
      bidirectional: false,
      judge: true,
      touchesJudge: true,
    };
  }

  return result;
});

/**
 * 見出しの「絆」の本数。**判断役 → サーヴァントの破線は数えない** — あれは人が引いた絆ではなく
 * `judge.toml` の `to` の写しで（Spec 62 D9）、見出しの「サーヴァント N」も判断役を数えていない。
 * サーヴァント → 判断役の線は `connected_agents` に保存された絆なので数える。
 */
const tieCount = computed(() => Object.values(edges.value).filter((e) => !e.judge).length);

/** 双方向にまとまった辺の本数。見出しの内訳に出す。 */
const bidirectionalCount = computed(
  () => Object.values(edges.value).filter((e) => e.bidirectional).length,
);

/** 見出しの全文。狭い見出し（件数は数だけ・題は「…」で切れる）のホバーと読み上げに使う。 */
const summaryFull = computed(() => {
  const head = `${t("map.heading")} ${t("map.summary", { nodes: visible.value.length, edges: tieCount.value })}`;
  return bidirectionalCount.value
    ? `${head} ${t("map.bidirectional", { count: bidirectionalCount.value })}`
    : head;
});

const running = (id: AgentId) =>
  state.agents.some((a) => a.id === id && a.status === "running");

/* ------------------------------------------------------------------ *
 * 配置（人が置く。埋めるのは未配置だけ）
 * ------------------------------------------------------------------ */

/**
 * 点描の背景を視点へ追従させるための値。
 *
 * **SVG の中へ矩形を敷く形は採れない。** `grid` より上のレイヤーは視点の変換が
 * 掛かるので追従はするが、**`fitToContents` が内容の外接矩形にその矩形を含めて
 * しまい、変な位置に収まる**（実機で踏んだ）。かといって `background` レイヤーは
 * 画面固定でパンに追従しない。**どちらの層でも成立しない。**
 *
 * so 点は容器の CSS 背景として描き、パンとズームを自分で反映する。
 * こうすると内容の外接矩形に一切影響しない。
 */
const zoom = ref(1);
const pan = ref({ x: 0, y: 0 });

/**
 * 点の間隔と大きさ。
 *
 * **間隔は旧 `<Background>` の 18 から広げた**（2026-08-13 実機。18 → 32 → 64。
 * 2 度詰まって見えたので、旧値の 3.5 倍まで開いた）。
 * 大きさは 1 のまま — 太らせると点が目立って地が騒がしくなる。
 * **間隔だけを動かす**のが、密度を変えつつ地の静けさを保つ側。
 */
const DOT_GAP = 64;
const DOT_RADIUS = 1;

const dotStyle = computed(() => {
  const gap = DOT_GAP * zoom.value;
  return {
    "--dot-r": `${DOT_RADIUS * zoom.value}px`,
    backgroundSize: `${gap}px ${gap}px`,
    backgroundPosition: `${pan.value.x}px ${pan.value.y}px`,
  };
});

const layouts = reactive<Layouts>({ nodes: {} });

/**
 * 保存済みの座標を写し、未配置だけを埋める。
 *
 * **`world.json` を真実として一方向に流す。** ドラッグの結果は
 * `node:dragend` でコアへ返し、コアの投影がここへ戻ってくる。
 */
function syncLayouts(): void {
  const next = visibleLayouts([...visibleIds.value], state.topologyPositions);

  // 消えた個体と**隠れた個体**の座標は落とす（残すと辺の無い幽霊が描かれ続け、
  // Fit の外接矩形にも入る）。隠れた個体の座標は `state.topologyPositions` に残る。
  for (const id of Object.keys(layouts.nodes)) {
    if (!(id in next)) delete layouts.nodes[id];
  }
  Object.assign(layouts.nodes, next);
}

watch(
  () => [visibleKey.value, state.topologyPositions] as const,
  syncLayouts,
  { immediate: true, deep: true },
);

/* ------------------------------------------------------------------ *
 * 見た目
 * ------------------------------------------------------------------ */

/**
 * **形と太さだけをここで決め、色は CSS に置く。**
 *
 * `configs` に色を書くと SVG の属性として焼き付き、テーマの切り替えに
 * 追従しない（`var()` は属性値では解決されない）。だから塗りは
 * `<style>` の `.v-ng-*` 側で当てる — **色の置き場を 1 箇所に保つ**。
 */
const configs = defineConfigs({
  view: {
    scalingObjects: true,
    minZoomLevel: 0.3,
    maxZoomLevel: MAX_ZOOM,
    // 読み込み時の Fit もこちらの `fit()`（`view:load`）で掛ける。ライブラリの
    // "fit-content" は上限を超える zoom を要求したとき pan がずれる（#122）。
    autoPanAndZoomOnLoad: false,
  },
  node: {
    // **Shift を押している間だけ選べる**（移動のための複数選択）。Shift なしのクリックで選択を
    // 作らせない — 作ってから消すと、ライブラリの `update:selectedNodes` が後から届いて戻る。
    selectable: () => shiftHeld.value,
    draggable: true,
    // **選択中は 1.5 倍。** ここで変えると辺の接続点も一緒に動く
    // （見た目だけ CSS で拡大すると、線がノードの内側へ食い込む）。
    normal: { type: "circle", radius: (node) => (node.selected ? NODE_RADIUS * 1.5 : NODE_RADIUS) },
    hover: { type: "circle", radius: (node) => (node.selected ? NODE_RADIUS * 1.5 : NODE_RADIUS) },
    // 名前はスロットで描くので、組み込みのラベルは出さない。
    label: { visible: false },
    focusring: { visible: false },
  },
  edge: {
    selectable: true,
    normal: {
      // 判断役 → サーヴァントは丸い点の列（下の dasharray / linecap と対）。点は線幅が直径に
      // なるので、細い 1.6 では見えない — 少しだけ太くする。
      // 盤が触れている依頼で使われた絆は太くする。**色は変えない**（色は辺の種類を既に意味する）。
      width: (edge) =>
        activityFocus.value && edgeIsLit(edge as never, activityFocus.value.ties)
          ? 4.5
          : edge.bidirectional
            ? 3
            : edge.judge
              ? 2.2
              : 1.6,
      // **稼働中の個体から出ている辺は動く破線**（旧実装の踏襲）。
      // `animate` だけでは足りない — 破線でない線を流しても見た目が変わらない
      // ので、`dasharray` と対で与える。実機で「動かない」と出たのがこれ。
      // 判断役 → サーヴァントは静止した破線（Spec 62 D9）。稼働中の辺の「動く破線」とは
      // 動きで分ける — 判断役は起動しないので、この線が流れることはない。
      // 判断役の線は「0 の長さの線 + 丸い端」= 点の列（2026-11-08。角張った破線は実機で硬く見えた）。
      dasharray: (edge) =>
        edge.judge ? "0 5" : edgeIsLive(edge as never, running) ? 6 : undefined,
      linecap: (edge) => (edge.judge ? "round" : "butt"),
      animate: (edge) => edgeIsLive(edge as never, running),
    },
    hover: { width: (edge) => (edge.bidirectional ? 4 : edge.judge ? 3 : 2.4) },
    marker: {
      source: {
        // 引数は [edge, stroke] の組（このライブラリの marker だけ形が違う）。
        type: ([edge]) => (edge.bidirectional ? "arrow" : "none"),
        width: 4,
        height: 4,
        // 判断役に触れる辺だけ別の色を渡し、別の矢印を作らせる（塗りは CSS。`JUDGE_MARKER_COLOR`）。
        color: ([edge]) => (edge.touchesJudge ? JUDGE_MARKER_COLOR : null),
      },
      target: {
        type: "arrow",
        width: 4,
        height: 4,
        color: ([edge]) => (edge.touchesJudge ? JUDGE_MARKER_COLOR : null),
      },
    },
  },
});

/** 移動のための選択は状態の色と重ねて付ける（拡大はしない — 半径は `selected` だけが変える）。 */
function ringClass(id: AgentId): string {
  const status = baseRingClass(id);
  const base = activityFocus.value?.agentIds.has(id) ? `${status} is-lit` : status;
  return moveSelection.value.includes(id) ? `${base} is-move-selected` : base;
}

function baseRingClass(id: AgentId): string {
  const judge = judgeOf(id);
  if (judge) return judge.status.kind === "active" ? "is-judge" : "is-judge is-judge-off";
  // 接続モードの起点。選択より先に見る — 起点が選択中の個体でも、いま何をしているかを示す。
  if (id === linkSource.value) return "is-link-source";
  if (id === state.selectedAgentId) return "is-selected";
  const agent = state.agents.find((a) => a.id === id);
  switch (agent?.status) {
    case "running":
      return "is-running";
    case "failed":
      return "is-failed";
    case "starting":
    case "stopping":
      return "is-warn";
    default:
      return "is-idle";
  }
}

function nameOf(id: AgentId): string {
  return state.agents.find((a) => a.id === id)?.name ?? judgeOf(id)?.name ?? id;
}

/**
 * 右上のパネルに出す個体。**マウスを載せている間だけ**（2026-08-13 利用者裁定）。
 *
 * 選択で出しっぱなしにしていたが、**常に何かが浮いている**状態になり、
 * 重ねる意味（要るときだけ見える）が薄れていた。ホバーなら「見たいときだけ」が
 * 操作そのもので表せる。
 *
 * **`state.agents` から引き直す**ので、載せたまま個体が消えてもパネルは
 * 自動で閉じる（id を持ったまま古い値を描き続けない）。
 */
const hovered = ref<AgentId | null>(null);
const detail = computed(
  () => state.agents.find((a) => a.id === hovered.value) ?? null,
);

/** 判断役のホバー（Spec 62 D9）。問いの文面は出さない — 状態と行き先の数だけ。 */
const judgeDetail = computed(() => {
  const judge = hovered.value ? judgeOf(hovered.value) : null;
  if (!judge) return null;
  const status = judgeStatusText(judge.status);
  return { judge, status: t(status.key, status.params), active: status.active };
});

/**
 * パネルに出す役職名。引けなければ `null` で**バッジごと描かない**
 * （`role_contract` 凍結 5 — 表示の解決は `roleLabel` の 1 実装を通す）。
 */
function roleOf(agent: { roleId: string | null }) {
  return roleBadge(agent.roleId, state.roles);
}

/* ------------------------------------------------------------------ *
 * 操作
 * ------------------------------------------------------------------ */

/** 宛先の表示。id と表示名の併記（Spec 06 の規律）。 */
function agentLabel(id: string): string {
  const agent = state.agents.find((a) => a.id === id);
  return agent ? t("map.agentLabel", { id, name: agent.name }) : id;
}

/**
 * 辺を切る。
 *
 * **双方向の線は、どの向きを切るかを選ばせる**（2026-10-24）—「両方切る / A → B だけ /
 * B → A だけ」。1 本で描いている以上、黙って両方切るのは見た目と一致するが、片方だけ残したい
 * ときに設定ダイアログへ回らせていた。**この選択は「線削除の確認」の OFF でも出す** — 確認ではなく
 * 向きの選択で、出さなければ何を切るかが決まらない。
 *
 * 片方向の線は今までどおり。線は棚卸しで**唯一、確認なしで消える破壊的操作**だった
 * （Spec 13 S4）ので、確認は既定 ON で、システム設定「線削除の確認」から切れる。
 */
async function removeEdge(edgeId: string): Promise<void> {
  const edge = edges.value[edgeId];
  if (!edge) return;

  const from = nameOf(edge.source as AgentId);
  const to = nameOf(edge.target as AgentId);
  const visual = (mode: "pair" | "both" | "one", a: string, b: string) => ({
    component: TieCutVisual,
    props: { mode, from: a, to: b, bidirectional: edge.bidirectional === true },
  });

  let cut: EdgeCut = "both";
  if (edge.bidirectional) {
    const choice = await askChoice({
      title: t("map.cutTitle"),
      message: `${agentLabel(edge.source)} ⇄ ${agentLabel(edge.target)}`,
      lead: visual("pair", edge.source, edge.target),
      choices: [
        {
          key: "both",
          label: t("map.cutBoth"),
          description: t("map.cutBothNote"),
          visual: visual("both", edge.source, edge.target),
          danger: true,
          emphasis: true,
        },
        {
          key: "forward",
          label: t("map.cutOne", { from, to }),
          description: t("map.cutOneNote", { from, to }),
          visual: visual("one", edge.source, edge.target),
          danger: true,
        },
        {
          key: "backward",
          label: t("map.cutOne", { from: to, to: from }),
          description: t("map.cutOneNote", { from: to, to: from }),
          visual: visual("one", edge.target, edge.source),
          danger: true,
        },
      ],
    });
    if (!choice) return;
    cut = choice as EdgeCut;
  } else if (settings.confirmEdgeDelete) {
    // 片方向の線も同じ札の形で確かめる（2026-10-24 利用者要望 — 見た目をそろえる）。
    // 見出しは「どの向きを〜」にしない。切れる向きは 1 つしかなく、問いの答えが 1 つになる。
    const choice = await askChoice({
      title: t("map.confirmDeleteTitle"),
      message: `${agentLabel(edge.source)} → ${agentLabel(edge.target)}`,
      lead: visual("pair", edge.source, edge.target),
      choices: [
        {
          key: "forward",
          label: t("map.cutSingle", { from, to }),
          description: t("map.cutSingleNote"),
          visual: visual("one", edge.source, edge.target),
          danger: true,
        },
      ],
    });
    if (!choice) return;
  }

  const drawn = { source: edge.source, target: edge.target, bidirectional: edge.bidirectional === true };
  for (const change of edgeCutPlan(state.agents, drawn, cut)) {
    await orchestrator.setConnections(change.id, change.connectedAgents);
  }
}

/* ------------------------------------------------------------------ *
 * 地図の上で絆を張る（2026-10-24）— 右クリックメニュー →「ここから絆を伸ばす」→
 * 行き先のノードをクリック。ポインタを追う線は描かない（毎フレームの描画は Spec 21 の
 * D2 で 60fps を割って見送った前例がある）。起点の輪と見出しの案内で状態を示す。
 * ------------------------------------------------------------------ */

/** 右クリックメニュー。座標は地図の枠（`canvas`）の中の位置。 */
const menu = ref<{ id: AgentId; x: number; y: number } | null>(null);
const menuEl = ref<HTMLElement | null>(null);

/** 接続モードの起点。`null` なら通常のクリック（選択）。 */
const linkSource = ref<AgentId | null>(null);

/** メニューのおおよその大きさ。枠の右端・下端で切れないように寄せるためだけに使う。 */
const MENU_SIZE = { width: 184, height: 40 };

function openMenu(id: AgentId, event: MouseEvent): void {
  const box = canvas.value?.getBoundingClientRect();
  if (!box) return;
  menu.value = {
    id,
    x: Math.max(0, Math.min(event.clientX - box.left, box.width - MENU_SIZE.width)),
    y: Math.max(0, Math.min(event.clientY - box.top, box.height - MENU_SIZE.height)),
  };
}

function startLink(id: AgentId): void {
  menu.value = null;
  linkSource.value = id;
}

function cancelLink(): void {
  linkSource.value = null;
}

/** 張れなかったノードを短く光らせる（drop と同じ合図 — 「届いたが張られなかった」）。 */
function pulse(id: AgentId): void {
  const node = canvas.value?.querySelector(`[data-kizuna-node="${CSS.escape(id)}"]`);
  if (!node) return;
  node.classList.add("kizuna-pulse");
  window.setTimeout(() => node.classList.remove("kizuna-pulse"), 400);
}

/**
 * 接続モードで行き先をクリックした。**1 本張ったら終わる。** 起点をもう一度押せば取り消し。
 * 張れない相手（接続済み・自分自身）は光らせて、モードは続ける — 別の相手を選び直せる。
 */
async function finishLink(target: AgentId): Promise<void> {
  const source = linkSource.value;
  if (!source) return;
  if (target === source) {
    cancelLink();
    return;
  }
  const next = tieAddition(state.agents, source, target, state.judges.map((j) => j.id));
  if (!next) {
    pulse(target);
    return;
  }
  cancelLink();
  await orchestrator.setConnections(source, next);
}

/** Esc で接続モードとメニューを閉じる。 */
function onKeydown(event: KeyboardEvent): void {
  if (isShiftKey(event)) {
    shiftHeld.value = true;
    return;
  }
  if (event.key !== "Escape") return;
  if (menu.value) menu.value = null;
  else if (linkSource.value) cancelLink();
}

/** Shift を離したら移動のための選択を消す。ドラッグ中ならドラッグの終わりまで待つ。 */
function releaseShift(): void {
  shiftHeld.value = false;
  if (!dragging.value) clearMoveSelection();
}

function onKeyup(event: KeyboardEvent): void {
  if (isShiftKey(event)) releaseShift();
}

/** メニューの外を押したら閉じる。 */
function onPointerdown(event: PointerEvent): void {
  if (!menu.value) return;
  if (menuEl.value && event.target instanceof Node && menuEl.value.contains(event.target)) return;
  menu.value = null;
}

// 起点やメニューの個体が見えなくなったら（グループを隠した・削除した）閉じる。
watch(visibleIds, (ids) => {
  if (linkSource.value && !ids.has(linkSource.value)) cancelLink();
  if (menu.value && !ids.has(menu.value.id)) menu.value = null;
  // 隠れた個体は動かせないので、移動のための選択からも外す（連動して隠れた判断役も同じ）。
  const kept = moveSelection.value.filter((id) => ids.has(id as AgentId));
  if (kept.length !== moveSelection.value.length) moveSelection.value = kept;
});

const handlers: EventHandlers = {
  // 接続モードの間は、クリックを行き先の選択に使う（選択状態も判断役のダイアログも変えない）。
  // 判断役は会話の相手ではないので選択状態に入れず、編集ダイアログを開く（Spec 62 D10）。
  "node:click": ({ node, event }) => {
    // Shift を押したクリックは移動のための選択だけ（ライブラリが選択を足し引きした後に来る）。
    // 会話の選択も判断役のダイアログも変えない。
    if (event.shiftKey && !linkSource.value) return;
    if (linkSource.value) {
      clearMoveSelection();
      void finishLink(node as AgentId);
      return;
    }
    void (isJudge(node) ? judgeDialog.open(node as AgentId) : orchestrator.select(node as AgentId));
  },
  // 右クリックメニュー。**OS のメニューは止める**（配布ビルドは main.ts が止めているが、
  // 開発ビルドでは出る）。起点にできない個体（判断役）では開かない。
  "node:contextmenu": ({ node, event }) => {
    event.preventDefault();
    if (!canStartLink(state.agents, node as AgentId)) return;
    cancelLink();
    openMenu(node as AgentId, event);
  },
  // 何も無いところのクリックで接続モードを取り消す。
  "view:click": () => {
    menu.value = null;
    cancelLink();
  },
  "node:pointerover": ({ node }) => {
    hovered.value = node as AgentId;
  },
  "node:pointerout": () => {
    hovered.value = null;
  },
  // 初回と `:key` の作り直しの両方で、見えている個体へ収める（#122）。
  "view:load": () => {
    fit();
  },
  // 点描は容器の CSS 背景なので、視点の変化をこちらで写す。
  // メニューは地図の枠に固定で置くので、視点が動いたら閉じる（ノードから離れたまま残さない）。
  "view:zoom": (level) => {
    zoom.value = level;
    menu.value = null;
  },
  "view:pan": (position) => {
    pan.value = { x: position.x, y: position.y };
    menu.value = null;
  },
  // まとめ表示のときは `edge` が無く `edges` が来るので、単体のときだけ切る。
  // 判断役 → サーヴァントの線は `judge.toml` が正本なので、地図から切らない。
  // 接続モードの間に線を押したら、切らずにモードを取り消す（張るつもりの操作で線を消さない）。
  "edge:click": ({ edge }) => {
    if (linkSource.value) {
      cancelLink();
      return;
    }
    if (edge && !edges.value[edge]?.judge) void removeEdge(edge);
  },
  // ドラッグの結果を `world.json` へ返す。**移動した個体だけ**を書く。
  // 複数を動かしたときは 1 回でまとめて保存する（「重なりをほどく」と同じ IPC）。1 体ずつ呼ぶと
  // 書き込みと地図の取り直しが体数ぶん走り、動かしている途中の配置が出る。
  "node:dragstart": () => {
    dragging.value = true;
  },
  "node:dragend": (positions) => {
    dragging.value = false;
    const entries = Object.entries(positions);
    if (entries.length > 1) {
      void orchestrator.setTopologyPositions(positions as Record<AgentId, { x: number; y: number }>);
    } else {
      for (const [id, position] of entries) {
        void orchestrator.setTopologyPosition(id as AgentId, position);
      }
    }
    if (!shiftHeld.value) clearMoveSelection();
  },
};

/* ------------------------------------------------------------------ *
 * ペインの大きさが変わった後に Fit を掛け直す（2026-08-08 利用者要望）
 * ------------------------------------------------------------------ */

let observer: ResizeObserver | null = null;
let settle: ReturnType<typeof setTimeout> | null = null;

/**
 * 見えている個体へ収める。**余白で zoom を上限の内側に留める**（#122）。
 *
 * `fitToContents` は内容が小さいと上限を超える zoom を計算し、zoom だけを丸めて pan は
 * 丸める前の値のまま当てる — 2 体だけの地図が左上へ寄る。余白を辺ごとに広げて要求 zoom を
 * 上限ちょうどにすれば clamp が起きず、ライブラリ自身の pan が正しい
 * （再現ページで `matrix(2,0,0,2,…)`・内容の中心 = ペインの中心を実測）。
 */
function fit(): void {
  const g = graph.value;
  const box = canvas.value?.getBoundingClientRect();
  if (!g || !box || box.width === 0 || box.height === 0) return;
  const margin = fitMargin(
    Object.values(layouts.nodes),
    NODE_RADIUS,
    { width: box.width, height: box.height },
    MAX_ZOOM,
  );
  void g.fitToContents({ margin });
}

/**
 * 重なっている組があるか。**押せないときはボタンを `disabled` にする**（押しても何も
 * 起きないボタンを押させない）。見るのは地図に載っている個体だけ — 隠したグループの
 * 個体は `layouts` に居ないので、動かす対象にも重なりの相手にもならない。
 */
const canUntangle = computed(() => hasOverlap(layouts.nodes, UNTANGLE_GAP));

/**
 * 近すぎる組だけを離す（2026-10-27）。**動いた個体だけを 1 回で保存する** —
 * 1 体ずつ `setTopologyPosition` を呼ぶと、書き込みと地図の取り直しが体数ぶん走り、
 * ほどいている途中の配置が出る。先に `layouts` へ当てて画面を待たせない
 * （保存に失敗したら `mutate` の取り直しが元の座標へ戻す）。
 */
async function untangleNodes(): Promise<void> {
  const moved = untangle(layouts.nodes, UNTANGLE_GAP);
  if (Object.keys(moved).length === 0) return;
  Object.assign(layouts.nodes, moved);
  await orchestrator.setTopologyPositions(moved);
}

/**
 * 落ち着いてから 1 回だけ掛ける。**仕切りのドラッグ中は毎フレーム発火する**ので、
 * そのたびに掛けると視点が追いかけ続けて操作感が悪くなる（利用者の言葉も
 * 「大きさが変わった**後**に」）。
 */
function scheduleFit(): void {
  if (!settings.autoFitOnResize) return;
  if (settle) clearTimeout(settle);
  settle = setTimeout(() => {
    settle = null;
    fit();
  }, 120);
}

onMounted(() => {
  window.addEventListener("keydown", onKeydown);
  window.addEventListener("keyup", onKeyup);
  // 窓の外で Shift を離すと keyup が来ないので、窓がフォーカスを失ったら離したものとして扱う。
  window.addEventListener("blur", releaseShift);
  window.addEventListener("pointerdown", onPointerdown, true);
  if (typeof ResizeObserver !== "function" || !canvas.value) return;
  observer = new ResizeObserver(scheduleFit);
  observer.observe(canvas.value);
});

onBeforeUnmount(() => {
  window.removeEventListener("keydown", onKeydown);
  window.removeEventListener("keyup", onKeyup);
  window.removeEventListener("blur", releaseShift);
  window.removeEventListener("pointerdown", onPointerdown, true);
  observer?.disconnect();
  if (settle) clearTimeout(settle);
});
</script>

<template>
  <div class="flex h-full flex-col">
    <!-- 高さは 4 ペイン共通の 38px 固定（AgentList のコメント参照）。 -->
    <header
      class="kizuna-header flex h-[38px] shrink-0 items-center gap-2 border-b border-line px-3 text-xs whitespace-nowrap text-ink-dim"
    >
      <!-- 畳む矢印（2026-12-07）。絆と下段（黒板・作業状況）をまとめて畳む。戻す口は会話ペインの左端の付箋のタブ。 -->
      <PaneToggle pane="center" class="-ml-1" />
      <!-- 狭いときは件数の文を数だけに替え、それでも足りなければ題を「…」で縮める（`style.css` の `.kizuna-header`）。 -->
      <span class="min-w-0 truncate font-medium text-ink" :title="summaryFull">{{ $t("map.heading") }}</span>
      <span class="kizuna-head-wide">
        {{ $t("map.summary", { nodes: visible.length, edges: tieCount }) }}
        <span v-if="bidirectionalCount" class="text-ink">
          {{ $t("map.bidirectional", { count: bidirectionalCount }) }}
        </span>
      </span>
      <span
        class="kizuna-head-narrow tabular-nums"
        :title="summaryFull"
        :aria-label="summaryFull"
        data-kizuna-summary-narrow
      >
        <span aria-hidden="true">{{ visible.length }} / {{ tieCount }}<template v-if="bidirectionalCount"> ({{ bidirectionalCount }})</template></span>
      </span>
      <!-- 接続モードの案内。起点の輪と対で、いま何を待っているかを示す。 -->
      <span v-if="linkSource" class="min-w-0 truncate text-accent" data-kizuna-link-hint>
        {{ $t("map.linkHint", { name: nameOf(linkSource) }) }}
      </span>

    </header>

    <div
      ref="canvas"
      class="kizuna relative min-h-0 flex-1"
      :class="{ 'is-linking': linkSource }"
      :style="dotStyle"
      data-tour="kizuna"
    >
      <!--
        ノードの右クリックメニュー（2026-10-24）。**地図の枠の中に absolute で置く** — 視点が動くと
        閉じる（`view:pan` / `view:zoom`）。外を押す・Esc でも閉じる。項目は「ここから絆を伸ばす」だけ。
      -->
      <div
        v-if="menu"
        ref="menuEl"
        class="kizuna-menu absolute z-20 min-w-44 overflow-hidden rounded border border-line bg-surface-1 py-1 text-[12px] shadow-lg"
        :style="{ left: `${menu.x}px`, top: `${menu.y}px` }"
        role="menu"
      >
        <button
          type="button"
          role="menuitem"
          class="block w-full px-3 py-1 text-left whitespace-nowrap text-ink transition hover:bg-accent/10 hover:text-accent"
          @click="startLink(menu.id)"
        >
          {{ $t("map.linkFrom") }}
        </button>
      </div>

      <!--
        選択中の個体の詳細。**ノードから外した 3 つ（役職・モデル・トークン）の
        行き先**で、地図の上に重ねる（2026-08-13 利用者要望）。

        **選んでいなければ出さない。**「未選択です」と書くと、常に何かが浮いて
        いる状態になり、重ねる意味（要るときだけ見える）が消える。

        擦りガラスは `@` 補完の候補と同じ作法 — トークンにアルファを掛けるので
        `color-mix` へ展開され、**ライトテーマの上書きに実行時で追従する**。

        `pointer-events-none` にするのは、**下のノードを掴む邪魔をしないため**。
        右上はノードが来うる場所で、情報のために操作を殺すのは交換として合わない。
      -->
      <aside
        v-if="detail"
        class="kizuna-hud pointer-events-none absolute right-2 top-2 z-10 w-60"
      >
        <div class="kizuna-hud-edge">
          <div class="kizuna-hud-body">
            <!--
              **見出しは訳さない**（利用者裁定 2026-08-13 —「英語でも日本語でも同じ」）。
              版番号を訳さないのと同じ線引きで、**これは語ではなく計器の銘板**。
            -->
            <div class="kizuna-hud-title">SERVANT_PROFILE</div>

            <div class="kizuna-hud-head">
              <span class="kizuna-hud-tick" />
              <span class="kizuna-hud-name">{{ detail.name }}</span>
              <!-- 役職バッジ。引けなければ**バッジごと描かない**。 -->
              <span
                v-if="roleOf(detail)"
                class="kizuna-hud-role"
                :style="
                  roleOf(detail)!.color
                    ? { borderColor: roleOf(detail)!.color, color: roleOf(detail)!.color }
                    : undefined
                "
              >
                {{ roleOf(detail)!.name }}
              </span>
            </div>

            <div class="kizuna-hud-id">{{ detail.id }}</div>

            <!--
              **項目名は英字の略号で固定**（同裁定）。訳さないのは、これが
              名前ではなく**欄の番地**だから — 計器の目盛りに language は無い。
              **値は訳す**（状態は「停止中」で読ませる。そこは語）。
            -->
            <div class="kizuna-hud-section">[AGENT_STATUS]</div>
            <dl class="kizuna-hud-rows">
              <dt>MDL</dt>
              <dd>{{ detail.model }}</dd>

              <dt>STS</dt>
              <dd>
                [{{ $t(STATUS_LABEL_KEYS[detail.status as keyof typeof STATUS_LABEL_KEYS]) }}]
              </dd>

              <dt>TKN</dt>
              <dd class="tabular-nums">{{ compactNumber(detail.totalTokens) }}</dd>

              <dt>CON</dt>
              <dd class="tabular-nums">{{ detail.connectedAgents.length }}</dd>

              <dt>RAG</dt>
              <dd class="tabular-nums">{{ detail.ragSources.length }}</dd>
            </dl>
          </div>
        </div>
      </aside>

      <aside
        v-else-if="judgeDetail"
        class="kizuna-hud pointer-events-none absolute right-2 top-2 z-10 w-60"
      >
        <div class="kizuna-hud-edge">
          <div class="kizuna-hud-body">
            <div class="kizuna-hud-title">JUDGE_PROFILE</div>
            <div class="kizuna-hud-head">
              <span class="kizuna-hud-tick" />
              <span class="kizuna-hud-name">{{ judgeDetail.judge.name }}</span>
            </div>
            <div class="kizuna-hud-id">{{ judgeDetail.judge.id }}</div>
            <div class="kizuna-hud-section">[JUDGE_STATUS]</div>
            <dl class="kizuna-hud-rows">
              <dt>STS</dt>
              <dd :title="judgeDetail.status">[{{ judgeDetail.status }}]</dd>
              <dt>DST</dt>
              <dd class="tabular-nums">{{ judgeDetail.judge.targets.length }}</dd>
              <!-- 概形（Spec 62 D9）。ファイルが読めないときは出さない — 0 と書くと「規則が無い」に読める。 -->
              <template v-if="judgeDetail.judge.outline">
                <dt>RUL</dt>
                <dd class="tabular-nums">{{ judgeDetail.judge.outline.rules }}</dd>
              </template>
            </dl>
            <!--
              問いの名前と型。**型は `judge.toml` の `type` の語のまま**（訳さない — 規則の式や
              ファイルと突き合わせる識別子で、語ではない。HUD の略号と同じ扱い）。
            -->
            <template v-if="judgeDetail.judge.outline?.questions.length">
              <div class="kizuna-hud-section">[QUESTIONS]</div>
              <dl class="kizuna-hud-rows" data-judge-questions>
                <template v-for="(q, i) in judgeDetail.judge.outline.questions" :key="q.name">
                  <dt>Q{{ i + 1 }}</dt>
                  <dd :title="`${q.name} · ${q.kind}`">{{ q.name }} <span class="text-ink-dim">· {{ q.kind }}</span></dd>
                </template>
              </dl>
            </template>
          </div>
        </div>
      </aside>

      <!--
        表示の操作（左下）。**Vue Flow の `Controls` と同じ位置と作法**に戻した
        （2026-08-13 利用者要望）。ヘッダへ文字のボタンとして置いていたが、
        あそこは村の要約を出す場所で、操作を混ぜると読む面と押す面が混ざる。

        自動 Fit が Fit の**下**なのは元と同じ並び。ボタンを増やす判断は
        「操作ボタンは地図の面積を奪う」と逆向きに見えるが、これは**操作ではなく
        状態の切り替え**で、押した後は押さないもの。

        「重なりをほどく」（2026-10-27）は操作のボタンだが、**ほかに入口が無い**
        （重なったノードは 1 体ずつドラッグで戻すしかなかった）ので面積を払う。
        重なりが無い間は `disabled`。
      -->
      <div
        class="kizuna-controls absolute bottom-2 left-2 z-10 flex flex-col overflow-hidden rounded border border-line bg-surface-1/80 backdrop-blur"
      >
        <button type="button" :title="$t('map.fitTitle')" @click="fit">
          <!-- 四隅へ広げる = 全体を入れる。 -->
          <svg viewBox="0 0 20 20" fill="currentColor" aria-hidden="true">
            <path
              d="M3 7.75A.75.75 0 0 1 2.25 7V4A1.75 1.75 0 0 1 4 2.25h3a.75.75 0 0 1 0 1.5H4a.25.25 0 0 0-.25.25v3A.75.75 0 0 1 3 7.75Zm14 0a.75.75 0 0 1-.75-.75V4a.25.25 0 0 0-.25-.25h-3a.75.75 0 0 1 0-1.5h3A1.75 1.75 0 0 1 17.75 4v3a.75.75 0 0 1-.75.75Zm-14 4.5a.75.75 0 0 1 .75.75v3c0 .138.112.25.25.25h3a.75.75 0 0 1 0 1.5H4A1.75 1.75 0 0 1 2.25 16v-3a.75.75 0 0 1 .75-.75Zm14 0a.75.75 0 0 1 .75.75v3A1.75 1.75 0 0 1 16 17.75h-3a.75.75 0 0 1 0-1.5h3a.25.25 0 0 0 .25-.25v-3a.75.75 0 0 1 .75-.75Z"
            />
          </svg>
        </button>
        <button
          type="button"
          :class="{ 'is-on': settings.autoFitOnResize }"
          :title="$t('map.autoFit')"
          @click="settings.autoFitOnResize = !settings.autoFitOnResize"
        >
          <!--
            利用者提供の SVG。**`fill` は `currentColor` へ直してある** — 原本は
            `#212121` 固定で、ライトでもダークでも同じ黒になり `is-on` の accent も
            効かなかった（絵文字を恒久要素に使わない理由と同じ線引き）。
          -->
          <svg viewBox="0 0 20 20" fill="currentColor" aria-hidden="true">
            <path
              d="M15.0027 4.49838L15.7121 5.23289C15.9998 5.53084 16.4746 5.53911 16.7726 5.25137C17.0705 4.96362 17.0788 4.48882 16.7911 4.19087L14.9701 2.30532C14.577 1.89823 13.9246 1.89823 13.5315 2.30532L11.7105 4.19087C11.4228 4.48882 11.431 4.96362 11.729 5.25137C12.0269 5.53911 12.5017 5.53084 12.7895 5.23289L13.5027 4.49433V7.25C13.5027 7.66421 13.8385 8 14.2527 8C14.667 8 15.0027 7.66421 15.0027 7.25V4.49838ZM3 5C3 3.89543 3.89543 3 5 3H9.25C9.66421 3 10 3.33579 10 3.75C10 4.16421 9.66421 4.5 9.25 4.5H5C4.72386 4.5 4.5 4.72386 4.5 5V15C4.5 15.2761 4.72386 15.5 5 15.5H9.25C9.66421 15.5 10 15.8358 10 16.25C10 16.6642 9.66421 17 9.25 17H5C3.89543 17 3 16.1046 3 15V5ZM15.7121 14.7671L15.0027 15.5016V12.75C15.0027 12.3358 14.667 12 14.2527 12C13.8385 12 13.5027 12.3358 13.5027 12.75V15.5057L12.7895 14.7671C12.5017 14.4692 12.0269 14.4609 11.729 14.7486C11.431 15.0364 11.4228 15.5112 11.7105 15.8091L13.5315 17.6947C13.9246 18.1018 14.577 18.1018 14.9701 17.6947L16.7911 15.8091C17.0788 15.5112 17.0705 15.0364 16.7726 14.7486C16.4746 14.4609 15.9998 14.4692 15.7121 14.7671Z"
            />
          </svg>
        </button>
        <button
          type="button"
          data-kizuna-untangle
          :disabled="!canUntangle"
          :title="canUntangle ? $t('map.untangleTitle') : $t('map.untangleNone')"
          :aria-label="$t('map.untangle')"
          @click="untangleNodes"
        >
          <!-- 2 つの円と、外へ向かう矢 = 重なった組を離す。 -->
          <svg
            viewBox="0 0 20 20"
            fill="none"
            stroke="currentColor"
            stroke-width="1.6"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <circle cx="6.5" cy="8" r="3" />
            <circle cx="13.5" cy="8" r="3" />
            <path d="M7.5 15.5h-5m0 0 1.8-1.8m-1.8 1.8 1.8 1.8M12.5 15.5h5m0 0-1.8-1.8m1.8 1.8-1.8 1.8" />
          </svg>
        </button>
      </div>

      <VNetworkGraph
        ref="graph"
        :key="visibleKey"
        :nodes="nodes"
        :edges="edges"
        :layouts="layouts"
        v-model:selected-nodes="moveSelection"
        :configs="configs"
        :event-handlers="handlers"
      >
        <defs>
          <clipPath id="kizuna-avatar" clipPathUnits="objectBoundingBox">
            <circle cx="0.5" cy="0.5" r="0.5" />
          </clipPath>

        </defs>


        <!--
          ノードの見た目。**運ぶのは「誰か」「選ばれているか」「動いているか」の
          3 つだけ。** モデル名・役職・トークンは左のカードに全部載っているので、
          ここに出すのは重複だった。

          **`data-kizuna-node` を自分で付ける。** Spec 21 の drop はこれを
          `closest` で辿る — ライブラリのクラス名を選択子に書くと、描画を
          差し替えたときに黙って壊れる（今回まさにそれを踏んだ）。
        -->
        <!--
          **当たり判定は下の CSS が与える**（`.kizuna-node { pointer-events: all }`）。
          ライブラリの既定ノードは、スロットへ渡ってくる `class`
          （`{ draggable, selectable }`）で `pointer-events` を得る作りだが、
          **その `class` は型宣言（`NodeSlotProps`）に載っていない** — 実行時には
          渡っているのに宣言が漏れている。宣言に無いものへ寄りかかると
          版が上がったときに黙って壊れるので、自分の CSS で与える。
          ドラッグとクリックのハンドラは**ライブラリが外側の `<g>` に付けている**
          ので、こちらが当たりさえすればイベントは届く。
        -->
        <template #override-node="{ nodeId, scale, config }">
          <!-- 判断役（Spec 62 D9）。菱形・アバター無し。drop の当たりは同じ属性で取る。 -->
          <g
            v-if="isJudge(nodeId)"
            :data-kizuna-node="nodeId"
            :data-judge-node="nodeId"
            :class="['kizuna-node', ringClass(nodeId as AgentId)]"
          >
            <polygon
              class="kizuna-ring"
              :points="`0,${-config.radius * scale} ${config.radius * scale},0 0,${config.radius * scale} ${-config.radius * scale},0`"
            />
            <text
              class="kizuna-judge-mark"
              text-anchor="middle"
              dominant-baseline="central"
              :font-size="14 * scale"
            >
              ?
            </text>
            <text
              class="kizuna-name"
              text-anchor="middle"
              :y="(config.radius + 14) * scale"
              :font-size="11 * scale"
            >
              {{ nameOf(nodeId as AgentId) }}
            </text>
          </g>
          <g v-else :data-kizuna-node="nodeId" :class="['kizuna-node', ringClass(nodeId as AgentId)]">
            <circle class="kizuna-ring" :r="config.radius * scale" />

            <image
              v-if="state.icons[nodeId as AgentId]"
              :href="state.icons[nodeId as AgentId]!"
              :x="-config.radius * scale"
              :y="-config.radius * scale"
              :width="config.radius * 2 * scale"
              :height="config.radius * 2 * scale"
              clip-path="url(#kizuna-avatar)"
              preserveAspectRatio="xMidYMid slice"
            />
            <template v-else>
              <circle
                :r="(config.radius - 2) * scale"
                :fill="avatarHue(nameOf(nodeId as AgentId))"
              />
              <text
                class="kizuna-initial"
                text-anchor="middle"
                dominant-baseline="central"
                :font-size="18 * scale"
              >
                {{ avatarInitial(nameOf(nodeId as AgentId)) }}
              </text>
            </template>

            <!-- 稼働中の印。**色ではなく点**（状態色と選択色の競合を避ける）。 -->
            <circle
              v-if="running(nodeId as AgentId)"
              class="kizuna-live"
              :cx="config.radius * 0.72 * scale"
              :cy="-config.radius * 0.72 * scale"
              :r="5 * scale"
            />

            <text
              class="kizuna-name"
              text-anchor="middle"
              :y="(config.radius + 14) * scale"
              :font-size="11 * scale"
            >
              {{ nameOf(nodeId as AgentId) }}
            </text>
          </g>
        </template>
      </VNetworkGraph>
    </div>
  </div>
</template>

<style scoped>
/*
 * **色はここだけ。** `configs` へ書くと SVG の属性に焼き付いてテーマに
 * 追従しない（`var()` は属性値では解決されない）ので、塗りは CSS で当てる。
 * これが `v-network-graph`（SVG）を選んだ理由そのもの — canvas だと
 * この節が描画コードへ散る。
 */
/*
 * **これが無いと掴めない。** ライブラリの既定 CSS は
 * `.v-ng-node .draggable / .selectable` にだけ `pointer-events: all` を与える。
 * 自前のノードはそのクラスを持たないので、ここで自分に与える。
 * **見た目は正しいまま操作だけが死ぬ**種類の欠落で、実機でしか出ない。
 */
.kizuna :deep(.kizuna-node) {
  pointer-events: all;
  cursor: grab;
}
.kizuna :deep(.v-ng-canvas.dragging .kizuna-node) {
  cursor: grabbing;
}

.kizuna :deep(.kizuna-ring) {
  fill: var(--color-surface-1);
  stroke-width: 4;
  stroke: var(--color-line);
}
.kizuna :deep(.is-running .kizuna-ring) {
  stroke: var(--color-run);
}
.kizuna :deep(.is-failed .kizuna-ring) {
  stroke: var(--color-fail);
}
.kizuna :deep(.is-warn .kizuna-ring) {
  stroke: var(--color-warn);
}
/*
 * 作業状況の盤が触れている依頼に加わった個体（Spec 88 D7）。**輪の色は状態のまま**太くして、地の文字色の
 * 光を置く。選択（下の規則）はこれより後ろに書いてあり、太さも色もそのまま勝つ。
 */
.kizuna :deep(.is-lit .kizuna-ring) {
  stroke-width: 7;
  filter: drop-shadow(0 0 6px color-mix(in oklab, var(--color-ink) 75%, transparent));
}
/* 選択は**太さ + accent**。状態色が 4 種あるので、色だけで 5 つ目を足さない。 */
.kizuna :deep(.is-selected .kizuna-ring) {
  stroke: var(--color-accent);
  stroke-width: 8;
}
/*
 * 移動のための選択（Shift の間だけ）。**拡大しない・枠の色だけ変える**（2026-11-05 利用者要望）。
 * 会話の選択の accent から少しずらした色で、状態色（稼働・失敗・注意）と判断役の枠より手前に出す
 * （判断役の規則は後ろに書いてあるので、`.kizuna-node` を足して特異度で勝つ）。
 */
.kizuna :deep(.kizuna-node.is-move-selected .kizuna-ring) {
  stroke: color-mix(in oklch, var(--color-accent) 55%, var(--color-ink));
  stroke-width: 6;
}

/*
 * 接続モードの起点（2026-10-24）。**流れる破線の accent** — 選択（太い実線）とも、稼働中の辺の
 * 動く破線（辺の側）とも形で分かれる。行き先を待っている間だけ動く。
 */
.kizuna :deep(.is-link-source .kizuna-ring) {
  stroke: var(--color-accent);
  stroke-width: 6;
  stroke-dasharray: 6 4;
  animation: kizuna-link-dash 0.8s linear infinite;
}
@keyframes kizuna-link-dash {
  to {
    stroke-dashoffset: -20;
  }
}
/* 行き先を選んでいる間は、ノードの上で十字のカーソル（掴むカーソルのままだと配置の移動に見える）。 */
.kizuna.is-linking :deep(.kizuna-node) {
  cursor: crosshair;
}

/*
 * 選択したときの弾み。
 *
 * **大きさそのものは `configs.node.normal.radius` が 1.5 倍にしている** —
 * ここでやるのは行き過ぎて戻る演出だけ。半径を CSS の拡大で作ると
 * **辺の接続点が旧い半径のまま**になり、線がノードの内側へ食い込む。
 *
 * 起点を 0.667（= 1 / 1.5）にしてあるので、**前の大きさから膨らむ**ように見える。
 * 原点はノードの中心（スロットの (0,0) が中心）なので `transform-origin` は要らない。
 */
.kizuna :deep(.is-selected) {
  animation: kizuna-bounce 0.42s cubic-bezier(0.34, 1.56, 0.64, 1);
}
@keyframes kizuna-bounce {
  0% {
    transform: scale(0.667);
  }
  60% {
    transform: scale(1.1);
  }
  80% {
    transform: scale(0.97);
  }
  100% {
    transform: scale(1);
  }
}

/* 判断役（Spec 62）。有効なら judge の色の枠（線と同じ色で「判断役まわり」を 1 つの色にまとめる。
   2026-11-08）、無効なら warn の破線。アバターを持たない。 */
.kizuna :deep(.is-judge .kizuna-ring) {
  stroke: var(--color-judge);
  stroke-width: 3;
}
.kizuna :deep(.is-judge:not(.is-judge-off) .kizuna-judge-mark) {
  fill: var(--color-judge);
}
.kizuna :deep(.is-judge-off .kizuna-ring) {
  stroke: var(--color-warn);
  stroke-dasharray: 4 3;
}
.kizuna :deep(.kizuna-judge-mark) {
  fill: var(--color-ink-dim);
  font-weight: 600;
}

.kizuna :deep(.kizuna-initial) {
  fill: var(--color-surface-0);
  font-weight: 600;
}
.kizuna :deep(.kizuna-name) {
  fill: var(--color-ink);
  font-weight: 500;
}
.kizuna :deep(.kizuna-live) {
  fill: var(--color-run);
  stroke: var(--color-surface-0);
  stroke-width: 2;
}

/*
 * 情報パネル（HUD）。**計器の読み出し面として作る。**
 *
 * **生の色を 1 つも使わない。** ROG 系の記号として効いているのは色ではなく
 * **角の切り欠き・等幅・薄い走査線・片側の発光**なので、既存トークンだけで組める。
 * 生の緑や赤を入れると (a) 配色が `style.css` の外へ出て (b) ライトテーマで浮く。
 *
 * **角は削らない**（2026-08-13 利用者裁定 —「モロに ROG なのは避けたい」）。
 * 斜め切りは記号として強すぎて、他所から借りてきた面に見える。**角丸はアプリの
 * 既定に合わせる** — この村の面の言語に馴染ませるほうが、借り物感が消える。
 *
 * 枠は外側を accent の斜めグラデで塗って 1px はみ出させ、内側を地の色で覆う
 * 2 層。**片側だけが光る**面はこれで作っている（角を削らなくても残る性質）。
 *
 * **縦は内容で決まる**（利用者裁定 — 可変でよい）。行を足せば伸びる。
 */
.kizuna-hud-edge {
  padding: 1px;
  background: linear-gradient(
    160deg,
    var(--color-accent) 0%,
    color-mix(in oklab, var(--color-accent) 25%, transparent) 45%,
    color-mix(in oklab, var(--color-accent) 10%, transparent) 100%
  );
  border-radius: 6px;
  filter: drop-shadow(0 0 6px color-mix(in oklab, var(--color-accent) 22%, transparent));
}

.kizuna-hud-body {
  position: relative;
  overflow: hidden;
  padding: 8px 10px 10px;
  background: color-mix(in oklab, var(--color-surface-0) 82%, transparent);
  backdrop-filter: blur(6px);
  border-radius: 5px;
}

/* 走査線。**主張しない濃さに留める** — 読ませたいのは値であって装飾ではない。 */
.kizuna-hud-body::before {
  content: "";
  position: absolute;
  inset: 0;
  pointer-events: none;
  background: repeating-linear-gradient(
    to bottom,
    color-mix(in oklab, var(--color-ink) 6%, transparent) 0 1px,
    transparent 1px 3px
  );
}

/* 銘板。**訳さない**ので、字幅の揃う等幅で置く。 */
.kizuna-hud-title,
.kizuna-hud-section,
.kizuna-hud-id,
.kizuna-hud-rows {
  position: relative;
  font-family: ui-monospace, "Cascadia Mono", "Consolas", monospace;
}

.kizuna-hud-title {
  padding-bottom: 5px;
  border-bottom: 1px solid color-mix(in oklab, var(--color-line) 70%, transparent);
  font-size: 10px;
  letter-spacing: 0.12em;
  color: var(--color-ink-dim);
}

.kizuna-hud-head {
  position: relative;
  display: flex;
  align-items: center;
  gap: 5px;
  margin-top: 7px;
}

/* 名前の頭の小さな角。計器の「いま読んでいる行」の印。 */
.kizuna-hud-tick {
  width: 3px;
  height: 12px;
  flex: none;
  background: var(--color-accent);
}

/* **名前は小さいまま**（利用者裁定）。大きくすると読み出し面ではなく看板になる。 */
.kizuna-hud-name {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 13px;
  font-weight: 600;
  letter-spacing: 0.02em;
  color: var(--color-ink);
}

.kizuna-hud-role {
  flex: none;
  border: 1px solid var(--color-line);
  padding: 0 3px;
  font-size: 9px;
  line-height: 13px;
  letter-spacing: 0.04em;
  color: var(--color-ink-dim);
}

/* id は accent。**識別子は語ではない**ので等幅で、色で「機械の値」だと示す。 */
.kizuna-hud-id {
  margin-top: 3px;
  font-size: 11px;
  letter-spacing: 0.06em;
  color: var(--color-accent);
}

.kizuna-hud-section {
  margin-top: 9px;
  font-size: 10px;
  letter-spacing: 0.08em;
  color: var(--color-ink-dim);
}

/*
 * 読み出しの行。**左揃えの 2 列**（計器は桁を右へ寄せない — 番地と値が
 * 横に並んでいるほうが 1 行ずつ読める）。
 */
.kizuna-hud-rows {
  margin-top: 4px;
  display: grid;
  grid-template-columns: 2.6em 1fr;
  gap: 2px 6px;
  font-size: 11px;
}

.kizuna-hud-rows dt {
  color: color-mix(in oklab, var(--color-ink-dim) 85%, transparent);
}
.kizuna-hud-rows dt::after {
  content: ":";
}

.kizuna-hud-rows dd {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--color-ink);
}

/*
 * 点描の背景。位置と大きさは `dotStyle` が視点から与える
 * （間隔は `DOT_GAP` / 点の大きさは `DOT_RADIUS`）。
 */
.kizuna {
  background-image: radial-gradient(
    var(--color-line) var(--dot-r, 1px),
    transparent var(--dot-r, 1px)
  );
}

.kizuna :deep(.v-ng-edge) {
  stroke: var(--color-accent);
}
/*
 * 判断役に触れる辺（両方向）。鍵の頭 `judge:` は `JUDGE_EDGE_PREFIX`（lib/kizunaEdges.ts）。
 * 専用の `--color-judge`（彩度を抑えた紫。値と理由は style.css）。
 */
.kizuna :deep(.v-ng-edge[data-edge-id^="judge:"]) {
  stroke: var(--color-judge);
  /* 他の線と同じ太さのままでも目に留まるよう、色の近くにだけ薄い光を置く（線を太くしない）。 */
  filter: drop-shadow(0 0 2px color-mix(in oklab, var(--color-judge) 55%, transparent));
}
/*
 * 矢印。ライブラリは辺の既定色（#4466cc）で塗るので、線と同じ色へ塗り直す。
 * 判断役の辺の矢印は id に `JUDGE_MARKER_COLOR` の base64（`I2E0OGZlMA`）を持つ。
 */
.kizuna :deep(.v-ng-marker polygon) {
  fill: var(--color-accent);
}
.kizuna :deep(.v-ng-marker[id*="I2E0OGZlMA"] polygon) {
  fill: var(--color-judge);
}

/*
 * 左下の操作パネル。旧 `Controls` の寸法（24px 角）をそのまま踏襲する —
 * 位置も大きさも変わると、慣れた手が迷う。
 */
.kizuna-controls button {
  display: flex;
  align-items: center;
  justify-content: center;
  width: 24px;
  height: 24px;
  color: var(--color-ink);
}
.kizuna-controls button + button {
  border-top: 1px solid var(--color-line);
}
.kizuna-controls button:hover:not(:disabled) {
  background-color: var(--color-surface-2);
}
.kizuna-controls button:disabled {
  opacity: 0.4;
  cursor: default;
}
.kizuna-controls button svg {
  width: 14px;
  height: 14px;
}
/* 自動 Fit が入っているときだけ accent で示す（押した状態の印）。 */
.kizuna-controls button.is-on {
  color: var(--color-accent);
}

/* 張られなかった drop への応答（Spec 21 D3）。**SVG に box-shadow は効かない**
   ので、Vue Flow 時代の影ではなく輪の拡大で返す。 */
.kizuna :deep(.kizuna-node.kizuna-pulse .kizuna-ring) {
  animation: kizuna-pulse 0.4s ease-out;
}
@keyframes kizuna-pulse {
  0% {
    stroke: var(--color-accent);
    stroke-width: 2;
  }
  50% {
    stroke: var(--color-accent);
    stroke-width: 8;
  }
  100% {
    stroke-width: 2;
  }
}
</style>
