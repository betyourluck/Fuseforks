<script setup lang="ts">
/**
 * 統計画面（Spec 39）— 3 ペインを丸ごと差し替える全画面。
 *
 * **数字はコアの集計（`sessionStats`）から出る唯一の経路**で、ここは描くだけ
 * （実効の重みも比も再計算しない — `stats_contract`）。取り直しは
 * `turnRecorded` の通知（`state.turnRecordedTick`）と、スコープ・会話の切り替え。
 * この画面は `v-if` で足されるので、閉じている間は誰も `sessionStats` を叩かない。
 *
 * **記録の無い会話は 0 の表を出さない**（D6）— この版より前の会話は `Turn` を
 * 持たず、0 は「払っていない」と読まれる。
 *
 * 描画はテーブル + SVG の棒 1 本。チャートライブラリは足さない — 色は
 * `style.css` の CSS 変数から引く規律で、SVG なら破れない（D8）。
 */

import { computed, ref, watch } from "vue";
import { useI18n } from "vue-i18n";

import { useOrchestrator } from "../composables/useOrchestrator";
import { formatError } from "../lib/errorText";
import { compactNumber, exactNumber } from "../lib/format";
import { sessionStats, toErrorPayload } from "../lib/ipc";
import {
  boundsOf,
  canGoBack,
  canGoForward,
  closingMonthOf,
  labelParamsOf,
  shift,
  type ClosingMonth,
} from "../lib/statsPeriod";
import { useUiSettings } from "../composables/useUiSettings";
import {
  STOP_LABEL_KEYS,
  formatDuration,
  formatPercent,
  inputBreakdown,
  seriesBars,
  statsNotice,
  stopTone,
} from "../lib/statsView";
import type { ErrorPayload, StatsReport, StatsScope, StatsSlice, StopCount } from "../types";

const emit = defineEmits<{ (e: "close"): void }>();

/**
 * キャッシュ率のホバー文（Spec 40 D4）。入力の内訳を 1 行で出す。
 *
 * **列を増やさない**代わりにここへ置く。数の組は `inputBreakdown` が作り、
 * 訳語はここで当てる（純関数は i18n を知らない）。
 */
function breakdownTitle(slice: StatsSlice): string {
  const b = inputBreakdown(slice);
  const parts = [
    t("stats.breakdown.cached", { n: exactNumber(b.cached) }),
    t("stats.breakdown.cacheWrite", { n: exactNumber(b.cacheWrite) }),
    t("stats.breakdown.fresh", { n: exactNumber(b.fresh) }),
  ];
  if (b.cacheWrite1h > 0) {
    parts.push(t("stats.breakdown.cacheWrite1h", { n: exactNumber(b.cacheWrite1h) }));
  }
  return parts.join(" / ");
}

const { t } = useI18n();
const { state } = useOrchestrator();
const { settings } = useUiSettings();

/** スコープの選択。既定は今の会話。 */
const scopeKind = ref<"session" | "all">("session");
const report = ref<StatsReport | null>(null);
const error = ref<ErrorPayload | null>(null);
/** 飛行中の取得を数える。古い応答が新しい応答を上書きしないよう、最後の 1 本だけ採る。 */
let fetchSeq = 0;

/**
 * 全会話の期間（Spec 42）。**状態は締め月 `{year, month}`** で持ち、境界 `[since, until)` は
 * 締め日と合わせて都度導く（`period` から締め日を逆算しない — `since = 1 日` は月末締めとも
 * 1 日締めとも読めて不定）。開いたときの既定は**今の期間**。時計は呼び出し側（ここ）で読む。
 */
const closingMonth = ref<ClosingMonth>(closingMonthOf(settings.statsClosingDay, new Date()));
/** 「全期間」トグル。ON で `period` を外す = Spec 42 より前の挙動。 */
const wholeHistory = ref(false);

/** 締め日を変えたら（設定ページはこの画面と同時に開ける）今の期間へ戻す。 */
watch(
  () => settings.statsClosingDay,
  (day) => {
    closingMonth.value = closingMonthOf(day, new Date());
  },
);

const scope = computed<StatsScope | null>(() => {
  if (scopeKind.value === "all") {
    if (wholeHistory.value) return { kind: "all" };
    return { kind: "all", period: boundsOf(settings.statsClosingDay, closingMonth.value) };
  }
  if (!state.currentSessionId) return null;
  return { kind: "session", sessionId: state.currentSessionId };
});

/** ヘッダのラベル「2026 年 8 月分（7/26〜8/25）」。 */
const periodLabel = computed(() =>
  t("stats.period.label", labelParamsOf(settings.statsClosingDay, closingMonth.value)),
);
/** ◀ は村で最初の記録を含む締め月で止まる（`oldestMs` は `all` のときだけ来る）。 */
const canPrev = computed(() =>
  canGoBack(settings.statsClosingDay, closingMonth.value, report.value?.scopeMeta.oldestMs),
);
/** ▶ は今の期間で止まる（未来の期間は開けない）。 */
const canNext = computed(() =>
  canGoForward(settings.statsClosingDay, closingMonth.value, new Date()),
);

function movePeriod(delta: -1 | 1): void {
  if (delta < 0 && !canPrev.value) return;
  if (delta > 0 && !canNext.value) return;
  closingMonth.value = shift(closingMonth.value, delta);
}

/** 全期間を OFF に戻したら今の期間へ（過去の月に留まったまま戻ると「戻った」に見えない）。 */
function toggleWholeHistory(): void {
  wholeHistory.value = !wholeHistory.value;
  if (!wholeHistory.value) {
    closingMonth.value = closingMonthOf(settings.statsClosingDay, new Date());
  }
}

/** 期間で切った全会話が空か（村に記録はあるが、この期間に無い）。 */
const periodEmpty = computed(
  () =>
    report.value?.scope.kind === "all" &&
    report.value.scope.period !== undefined &&
    report.value.scopeMeta.oldestMs !== null,
);

async function refresh(): Promise<void> {
  const target = scope.value;
  if (!target) {
    report.value = null;
    return;
  }
  const seq = ++fetchSeq;
  try {
    const next = await sessionStats(target);
    if (seq !== fetchSeq) return;
    report.value = next;
    error.value = null;
  } catch (err) {
    if (seq !== fetchSeq) return;
    error.value = toErrorPayload(err);
  }
}

// 開いた瞬間・スコープや会話が変わったとき・ターンが記録されたとき。
watch([scope, () => state.turnRecordedTick], () => void refresh(), { immediate: true });

const notice = computed(() => statsNotice(report.value));

/**
 * ターンではない呼び出しの表（AI 下書き補助・次の候補）。記録のあるものだけ出す。
 * 上のタイルには入らず、金額には入っている（どちらも同じ扱い）。
 */
const sideTables = computed(() =>
  [
    { key: "assist", title: t("stats.assist.title"), rows: report.value?.assist?.rows ?? [] },
    { key: "nextSteps", title: t("stats.nextSteps.title"), rows: report.value?.nextSteps?.rows ?? [] },
  ].filter((side) => side.rows.length > 0),
);

/** 上の 2 つの表のテンプレート名（Spec 63）。消えたテンプレートは id のまま。 */
function templateName(templateId: string): string {
  return state.templates.find((t) => t.id === templateId)?.name ?? templateId;
}

/** 個体の表示名（カードと同じ）。居なくなった個体は id のまま。 */
function agentName(agentId: string): string {
  return state.agents.find((a) => a.id === agentId)?.name ?? agentId;
}

function stopLabel(row: StopCount): string {
  const base = t(STOP_LABEL_KEYS[row.stop]);
  return row.code ? `${base}: ${row.code}` : base;
}

/** SVG の棒。描画領域は固定（横 720 / 縦 96）— `viewBox` で伸縮する。 */
const SERIES_W = 720;
const SERIES_H = 96;
const bars = computed(() =>
  report.value?.series ? seriesBars(report.value.series.points, SERIES_W, SERIES_H) : [],
);

const totals = computed(() => report.value?.totals ?? null);
</script>

<template>
  <section class="flex min-h-0 flex-1 flex-col overflow-hidden bg-surface-0" data-stats-view>
    <!-- 見出し行: 題・スコープ・戻る -->
    <header class="flex shrink-0 items-center gap-3 border-b border-line bg-surface-1 px-4 py-2">
      <h1 class="text-sm font-bold text-ink">{{ t("stats.title") }}</h1>
      <div class="flex items-center gap-1 rounded border border-line p-0.5 text-xs" role="tablist">
        <button
          type="button"
          class="scope-btn"
          :class="{ 'is-on': scopeKind === 'session' }"
          role="tab"
          :aria-selected="scopeKind === 'session'"
          @click="scopeKind = 'session'"
        >
          {{ t("stats.scope.session") }}
        </button>
        <button
          type="button"
          class="scope-btn"
          :class="{ 'is-on': scopeKind === 'all' }"
          role="tab"
          :aria-selected="scopeKind === 'all'"
          @click="scopeKind = 'all'"
        >
          {{ t("stats.scope.all") }}
        </button>
      </div>
      <!--
        全会話の期間ナビ（Spec 42 D5）。**全会話のときだけ**出る。**全期間 ON の間は
        ◀ ▶ とラベルを出さない**（無効化ではなく非表示 — 灰色の月名は「今その月を見ている」と
        読める）。トグルの見た目はスコープの切り替えと同じ。
      -->
      <div v-if="scopeKind === 'all'" class="flex items-center gap-1 text-xs" data-stats-period>
        <template v-if="!wholeHistory">
          <button
            type="button"
            class="nav-btn"
            :disabled="!canPrev"
            :title="t('stats.period.prev')"
            :aria-label="t('stats.period.prev')"
            data-stats-period-prev
            @click="movePeriod(-1)"
          >
            ◀
          </button>
          <span class="tabular-nums text-ink" data-stats-period-label>{{ periodLabel }}</span>
          <button
            type="button"
            class="nav-btn"
            :disabled="!canNext"
            :title="t('stats.period.next')"
            :aria-label="t('stats.period.next')"
            data-stats-period-next
            @click="movePeriod(1)"
          >
            ▶
          </button>
        </template>
        <button
          type="button"
          class="scope-btn ml-1 rounded border border-line"
          :class="{ 'is-on': wholeHistory }"
          :aria-pressed="wholeHistory"
          data-stats-whole-history
          @click="toggleWholeHistory"
        >
          {{ t("stats.period.wholeHistory") }}
        </button>
      </div>
      <p class="min-w-0 flex-1 truncate text-xs text-ink-dim">{{ t("stats.unitNote") }}</p>
      <!--
        村へ戻る。**字を持たず出口の図形だけ**（利用者判断 2026-08-16 — この面は
        表と数字ばかりで絵が少ない）。意味は `title` / `aria-label` が運ぶので、
        支援技術からは字のときと同じに読める。
      -->
      <button
        type="button"
        class="exit-btn"
        :title="t('stats.backToVillage')"
        :aria-label="t('stats.backToVillage')"
        @click="emit('close')"
      >
        <svg
          width="16"
          height="16"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          stroke-width="1.8"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4" />
          <path d="M16 17l5-5-5-5" />
          <path d="M21 12H9" />
        </svg>
      </button>
    </header>

    <div class="min-h-0 flex-1 overflow-auto p-4">
      <p v-if="error" class="mb-3 rounded border border-fail px-3 py-2 text-xs text-fail">
        {{ formatError(error) }}
      </p>

      <p v-if="notice === 'loading'" class="text-xs text-ink-dim">{{ t("stats.loading") }}</p>

      <!--
        記録が無い会話: 0 の表を出さず、1 行だけ（D6）。
        期間で切った全会話が空のときは語を分ける（Spec 42 D5）— 「この期間」に無いだけで
        村には記録がある。村に 1 件も無ければ（`oldestMs` が null）従来の文言。
      -->
      <p v-else-if="notice === 'empty'" class="text-sm text-ink-dim" data-stats-empty>
        {{
          scopeKind === "all"
            ? periodEmpty
              ? t("stats.period.empty")
              : t("stats.emptyAll")
            : t("stats.emptySession")
        }}
      </p>

      <template v-else-if="report && totals">
        <!--
          おおよその金額（Spec 41 D4）。**2 行に分ける** — 1 行目は金額と日付だけで
          `≈` の射程を閉じ、2 行目に被覆率を灰色の小字で置く。
          **被覆率を必ず一緒に出す**（これが無いと部分合計が全体の合計に見える）。
          **実効トークンと同じ行に並べない**（並べると「実効 = お金」と読まれる）。
          **単価が 1 行も引けなければ `cost` は null で、この塊ごと出ない**（0 と書かない）。
        -->
        <div v-if="report.cost" class="mb-4" data-stats-cost>
          <div class="text-lg font-semibold tabular-nums">
            {{ t("stats.cost.approx", { usd: report.cost.totalUsd.toFixed(2) }) }}
            <span class="ml-2 text-xs font-normal text-ink-dim">
              {{
                report.cost.asOf
                  ? t("stats.cost.asOf", { date: report.cost.asOf })
                  : t("stats.cost.asOfUnknown")
              }}
            </span>
          </div>
          <div class="text-xs text-ink-dim">
            {{
              t("stats.cost.coverage", {
                priced: report.cost.pricedRows,
                total: report.cost.totalRows,
                percent: formatPercent(
                  report.cost.totalTokens > 0
                    ? report.cost.pricedTokens / report.cost.totalTokens
                    : 0,
                ),
              })
            }}
          </div>
        </div>

        <!-- 合計タイル -->
        <div class="mb-4 grid grid-cols-2 gap-2 md:grid-cols-3 lg:grid-cols-6">
          <div class="tile">
            <div class="tile-label">{{ t("stats.tiles.turns") }}</div>
            <div class="tile-value">{{ exactNumber(totals.turns) }}</div>
            <div class="tile-sub" :class="{ 'text-warn': totals.failed > 0 }">
              {{ t("stats.tiles.failedOf", { count: exactNumber(totals.failed) }) }}
            </div>
          </div>
          <div class="tile">
            <div class="tile-label">{{ t("stats.tiles.effective") }}</div>
            <div class="tile-value" :title="exactNumber(totals.effective)">
              {{ compactNumber(totals.effective) }}
            </div>
            <div class="tile-sub">{{ t("stats.tiles.effectiveNote") }}</div>
          </div>
          <div class="tile">
            <div class="tile-label">{{ t("stats.tiles.prompt") }}</div>
            <div class="tile-value" :title="exactNumber(totals.prompt)">
              {{ compactNumber(totals.prompt) }}
            </div>
            <div class="tile-sub" :class="{ 'text-warn': totals.prompt > 0 && totals.cached === 0 }">
              {{ t("stats.tiles.cacheRate", { rate: formatPercent(totals.cacheRate) }) }}
            </div>
          </div>
          <div class="tile">
            <div class="tile-label">{{ t("stats.tiles.completion") }}</div>
            <div class="tile-value" :title="exactNumber(totals.completion)">
              {{ compactNumber(totals.completion) }}
            </div>
            <div class="tile-sub">
              {{ t("stats.tiles.reasoningOf", { count: compactNumber(totals.reasoning) }) }}
            </div>
          </div>
          <div class="tile">
            <div class="tile-label">{{ t("stats.tiles.avgTokens") }}</div>
            <div class="tile-value">{{ compactNumber(totals.avgTokensPerTurn) }}</div>
            <div class="tile-sub">
              {{ t("stats.tiles.outputShare", { rate: formatPercent(totals.outputShare) }) }}
            </div>
          </div>
          <div class="tile">
            <div class="tile-label">{{ t("stats.tiles.avgElapsed") }}</div>
            <div class="tile-value">{{ formatDuration(totals.avgElapsedMs) }}</div>
            <div class="tile-sub">{{ t("stats.tiles.perTurn") }}</div>
          </div>
        </div>

        <!-- 見積もりの呼び出し（Spec 91）。途中で止めた呼び出しは応答が無いので、入力を見積もって合計に
             入れてある。1 回以上あるときだけ出す。 -->
        <p
          v-if="(report.estimatedCalls ?? 0) > 0"
          class="-mt-2 mb-4 text-[11px] text-ink-dim"
          data-estimated-calls
        >
          {{ t("stats.estimatedCalls", { count: exactNumber(report.estimatedCalls ?? 0) }) }}
        </p>

        <!-- 時系列（session のみ）: ターンごとの実効トークン。 -->
        <div v-if="report.series" class="mb-4 rounded border border-line bg-surface-1 p-3">
          <div class="mb-1 flex items-baseline justify-between text-xs text-ink-dim">
            <span>{{ t("stats.series.title") }}</span>
            <span v-if="report.series.dropped > 0">
              {{ t("stats.series.dropped", { count: exactNumber(report.series.dropped) }) }}
            </span>
          </div>
          <svg
            class="block h-24 w-full"
            :viewBox="`0 0 ${SERIES_W} ${SERIES_H}`"
            preserveAspectRatio="none"
            role="img"
            :aria-label="t('stats.series.title')"
          >
            <rect
              v-for="bar in bars"
              :key="bar.point.tsMs + bar.point.agentId"
              :x="bar.x"
              :y="bar.y"
              :width="bar.width"
              :height="bar.height"
              :class="bar.tone === 'ok' ? 'fill-accent' : 'fill-fail'"
            >
              <title>
                {{ agentName(bar.point.agentId) }} · {{ exactNumber(bar.point.effective) }} ·
                {{ t(STOP_LABEL_KEYS[bar.point.stop.kind]) }}
              </title>
            </rect>
          </svg>
        </div>

        <!-- 会話ごとの合計（all の主役の表）。 -->
        <div v-if="scopeKind === 'all'" class="mb-4 overflow-x-auto rounded border border-line">
          <table class="stats-table">
            <thead>
              <tr>
                <th>{{ t("stats.sessions.title") }}</th>
                <th>{{ t("stats.sessions.forkedFrom") }}</th>
                <th class="num">{{ t("stats.columns.turns") }}</th>
                <th class="num">{{ t("stats.columns.effective") }}</th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="s in report.scopeMeta.sessions"
                :key="s.sessionId"
                :class="{ 'is-current': s.sessionId === state.currentSessionId }"
              >
                <td class="truncate" :title="s.sessionId">
                  {{ s.title || t("stats.sessions.untitled") }}
                </td>
                <td class="text-ink-dim">{{ s.forkedFrom ? t("stats.sessions.forked") : "" }}</td>
                <!-- 0 は「記録なし」— 払っていないのではなく、この版より前の会話。 -->
                <td class="num">{{ s.turns === 0 ? "—" : exactNumber(s.turns) }}</td>
                <td class="num">{{ s.turns === 0 ? "—" : compactNumber(s.effective) }}</td>
              </tr>
            </tbody>
          </table>
        </div>

        <!-- 個体別（promptfoo のプロバイダ見出しを表に写した形）。 -->
        <div class="mb-4 overflow-x-auto rounded border border-line">
          <table class="stats-table">
            <thead>
              <tr>
                <th>{{ t("stats.columns.agent") }}</th>
                <th>{{ t("stats.columns.model") }}</th>
                <th class="num">{{ t("stats.columns.turns") }}</th>
                <th class="num">{{ t("stats.columns.failed") }}</th>
                <th class="num">{{ t("stats.columns.effective") }}</th>
                <th class="num">{{ t("stats.columns.avgTokens") }}</th>
                <th class="num">{{ t("stats.columns.cacheRate") }}</th>
                <th class="num">{{ t("stats.columns.outputShare") }}</th>
                <th class="num">{{ t("stats.columns.avgElapsed") }}</th>
              </tr>
            </thead>
            <tbody>
              <!-- 鍵は (個体, モデル)。同じ個体がモデルごとに複数行を持つので id だけでは重複する。 -->
              <tr v-for="row in report.byAgent" :key="`${row.agentId}/${row.model}`">
                <td :title="row.agentId">{{ agentName(row.agentId) }}</td>
                <td class="font-mono text-xs text-ink-dim">{{ row.model }}</td>
                <td class="num">{{ exactNumber(row.turns) }}</td>
                <td class="num" :class="{ 'text-warn': row.failed > 0 }">{{ exactNumber(row.failed) }}</td>
                <td class="num" :title="exactNumber(row.effective)">{{ compactNumber(row.effective) }}</td>
                <td class="num">{{ compactNumber(row.avgTokensPerTurn) }}</td>
                <!-- 入力の内訳はホバーへ（D4 — 列は増やさない）。 -->
                <td
                  class="num"
                  :class="{ 'text-warn': row.prompt > 0 && row.cached === 0 }"
                  :title="breakdownTitle(row)"
                >
                  {{ formatPercent(row.cacheRate) }}
                </td>
                <td class="num">{{ formatPercent(row.outputShare) }}</td>
                <td class="num">{{ formatDuration(row.avgElapsedMs) }}</td>
              </tr>
            </tbody>
          </table>
        </div>

        <!--
          AI 下書き補助（Spec 63 D10）と次の候補（Spec 90 D7）。**上のタイルと個体の表には入らない**（ターンではない）が、
          金額（≈ $）には入っている。行は呼び出したテンプレート別で、「回数」は LLM 呼び出しの回数。
        -->
        <div
          v-for="side in sideTables"
          :key="side.key"
          class="mb-4 overflow-x-auto rounded border border-line"
          :data-stats-side="side.key"
        >
          <div class="border-b border-line bg-surface-1 px-3 py-1.5 text-xs text-ink-dim">
            {{ side.title }}
            <span class="ml-1">{{ t("stats.assist.note") }}</span>
          </div>
          <table class="stats-table">
            <thead>
              <tr>
                <th>{{ t("stats.assist.template") }}</th>
                <th>{{ t("stats.columns.model") }}</th>
                <th class="num">{{ t("stats.assist.calls") }}</th>
                <th class="num">{{ t("stats.columns.failed") }}</th>
                <th class="num">{{ t("stats.columns.effective") }}</th>
                <th class="num">{{ t("stats.columns.cacheRate") }}</th>
                <th class="num">{{ t("stats.columns.outputShare") }}</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="row in side.rows" :key="`${row.templateId}/${row.model}`">
                <td :title="row.templateId">{{ templateName(row.templateId) }}</td>
                <td class="font-mono text-xs text-ink-dim">{{ row.model }}</td>
                <td class="num">{{ exactNumber(row.turns) }}</td>
                <td class="num" :class="{ 'text-warn': row.failed > 0 }">{{ exactNumber(row.failed) }}</td>
                <td class="num" :title="exactNumber(row.effective)">{{ compactNumber(row.effective) }}</td>
                <td class="num" :title="breakdownTitle(row)">{{ formatPercent(row.cacheRate) }}</td>
                <td class="num">{{ formatPercent(row.outputShare) }}</td>
              </tr>
            </tbody>
          </table>
        </div>

        <!-- 終わり方の内訳。 -->
        <div class="rounded border border-line bg-surface-1 p-3">
          <div class="mb-2 text-xs text-ink-dim">{{ t("stats.stopsTitle") }}</div>
          <ul class="flex flex-wrap gap-2 text-xs">
            <li
              v-for="row in report.byStop"
              :key="row.stop + (row.code ?? '')"
              class="rounded border border-line px-2 py-1"
              :class="stopTone(row.stop) === 'ok' ? 'text-ink' : 'text-warn'"
            >
              {{ stopLabel(row) }}
              <span class="ml-1 font-mono">{{ exactNumber(row.count) }}</span>
            </li>
          </ul>
        </div>
      </template>
    </div>
  </section>
</template>

<style scoped>
.exit-btn {
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 4px;
  border: 1px solid var(--color-line);
  border-radius: 3px;
  background: transparent;
  color: var(--color-ink-dim);
  cursor: pointer;
  transition:
    color 0.15s,
    background 0.15s;
}
.exit-btn:hover {
  color: var(--color-ink);
  background: color-mix(in oklab, currentColor 12%, transparent);
}
.scope-btn {
  padding: 2px 8px;
  border-radius: 3px;
  color: var(--color-ink-dim);
  background: transparent;
  border: none;
  cursor: pointer;
}
.scope-btn.is-on {
  color: var(--color-ink);
  background: color-mix(in oklab, var(--color-accent) 20%, transparent);
}
.nav-btn {
  padding: 2px 6px;
  border-radius: 3px;
  color: var(--color-ink-dim);
  background: transparent;
  border: 1px solid var(--color-line);
  cursor: pointer;
  line-height: 1;
}
.nav-btn:hover:not(:disabled) {
  color: var(--color-ink);
}
.nav-btn:disabled {
  opacity: 0.35;
  cursor: default;
}
.tile {
  border: 1px solid var(--color-line);
  background: var(--color-surface-1);
  border-radius: 4px;
  padding: 8px 10px;
}
.tile-label {
  font-size: 11px;
  color: var(--color-ink-dim);
}
.tile-value {
  font-size: 20px;
  font-weight: 700;
  color: var(--color-ink);
  font-variant-numeric: tabular-nums;
}
.tile-sub {
  font-size: 11px;
  color: var(--color-ink-dim);
}
.stats-table {
  width: 100%;
  border-collapse: collapse;
  font-size: 12px;
}
.stats-table th,
.stats-table td {
  padding: 4px 8px;
  border-bottom: 1px solid var(--color-line);
  text-align: left;
  white-space: nowrap;
}
.stats-table th {
  color: var(--color-ink-dim);
  font-weight: 600;
  background: var(--color-surface-1);
}
.stats-table td.num,
.stats-table th.num {
  text-align: right;
  font-variant-numeric: tabular-nums;
}
.stats-table tr.is-current td {
  background: color-mix(in oklab, var(--color-accent) 10%, transparent);
}
.fill-accent {
  fill: var(--color-accent);
}
.fill-fail {
  fill: var(--color-fail);
}
</style>
