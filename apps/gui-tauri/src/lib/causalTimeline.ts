/**
 * 1 依頼の因果の図（Spec 80）の並べ方。**純関数だけ** — 画面（`CausalTimelineDialog.vue`）は
 * 返った位置と色調を描くだけで、座標を自分で計算しない。
 *
 * - 横軸は壁時計。図の左端はいちばん早く始まったターン、右端はいちばん遅く終わったターン
 * - ターンの棒は「開始から終わりまで」。ツールの区間は同じ横軸の上に重ねる（`startMs` は
 *   ターン開始からの経過なので、ターンの開始時刻に足す）
 * - 棒の中で区間に覆われていない時間は LLM の呼び出し（再試行の待ちを含む — 凍結 8）
 * - 区間の色調は終わり方 4 値と「子を生んだ区間（= 待ち）」の 5 種
 *
 * 訳語は持たない（辞書の鍵を返す — `statsView.ts` と同じ形。純関数は i18n を知らない）。
 */

import type { TimelineRowView, TimelineView, ToolSpan, TurnVia } from "../types";

/** 渡り方 → 辞書の鍵（`causal.via.*`）。閉じた列挙なので `Record` で網羅する。 */
export const VIA_LABEL_KEYS: Record<TurnVia, string> = {
  root: "causal.via.root",
  ask: "causal.via.ask",
  plan: "causal.via.plan",
  verify: "causal.via.verify",
  judge: "causal.via.judge",
  handoff: "causal.via.handoff",
  bundle: "causal.via.bundle",
  resume: "causal.via.resume",
  redeliver: "causal.via.redeliver",
};

/** 区間の色調。`wait` は子を生んだ区間（`ask` / `plan` / 判断役 — 待ちの相手が図の中に居る）。 */
export type SpanTone = "ok" | "failed" | "blocked" | "pending" | "wait";

/** 区間の色調。**子を持つ区間は終わり方より「待ち」を優先する**（子の行と結んで読む区間なので）。 */
export function spanTone(span: ToolSpan): SpanTone {
  if (span.children.length > 0) return "wait";
  switch (span.state) {
    case "ok":
      return "ok";
    case "failed":
      return "failed";
    case "blocked":
      return "blocked";
    case "approval_pending":
      return "pending";
  }
}

/** 細すぎて見えなくならないための最小の幅（%）。 */
export const MIN_WIDTH_PCT = 0.6;

export interface SpanBox {
  /** その行の中の区間の番号（ホバーの鍵）。 */
  index: number;
  leftPct: number;
  widthPct: number;
  tone: SpanTone;
  span: ToolSpan;
}

export interface LaidRow {
  /** 行の鍵 = ターンの id（旧い記録に混ざって id が無ければ並びの番号）。 */
  key: string;
  row: TimelineRowView;
  leftPct: number;
  widthPct: number;
  spans: SpanBox[];
}

export interface TimelineLayout {
  /** 図の左端（epoch ms）。 */
  startMs: number;
  /** 図の全体の長さ（ms）。 */
  totalMs: number;
  rows: LaidRow[];
}

function pct(value: number, total: number): number {
  return (value / total) * 100;
}

/** 図を並べる。行の順はコアの深さ優先のまま変えない。 */
export function layoutTimeline(view: TimelineView): TimelineLayout {
  const rows = view.rows;
  if (rows.length === 0) return { startMs: 0, totalMs: 0, rows: [] };
  const startMs = Math.min(...rows.map((r) => r.turn.tsMs));
  const endMs = Math.max(...rows.map((r) => r.turn.tsMs + r.turn.elapsedMs));
  // 全部が同じ瞬間に始まって 0 ms で終わる形でも割り算できるように 1 ms を床にする。
  const totalMs = Math.max(1, endMs - startMs);
  return {
    startMs,
    totalMs: endMs - startMs,
    rows: rows.map((row, i) => {
      const turnStart = row.turn.tsMs - startMs;
      return {
        key: row.turn.messageId ?? `row-${i}`,
        row,
        leftPct: pct(turnStart, totalMs),
        widthPct: Math.max(MIN_WIDTH_PCT, pct(row.turn.elapsedMs, totalMs)),
        spans: row.turn.tools.map((span, index) => ({
          index,
          leftPct: pct(turnStart + span.startMs, totalMs),
          widthPct: Math.max(MIN_WIDTH_PCT, pct(span.elapsedMs, totalMs)),
          tone: spanTone(span),
          span,
        })),
      };
    }),
  };
}

/** 触れている対象（区間か行）。 */
export type Hover = { kind: "span"; rowKey: string; index: number } | { kind: "row"; rowKey: string } | null;

/**
 * 触れている対象に結び付いたものを光らせる鍵の集合（Spec 80 D5）。
 *
 * - 区間に触れる → その区間の `children` の行
 * - 行に触れる → その行を生んだ区間（`rowKey:index`）。親の行のどの区間かは `children` で引く
 *   （時刻の重なりで推測しない — 凍結 6）
 */
export function highlighted(layout: TimelineLayout, hover: Hover): Set<string> {
  const out = new Set<string>();
  if (!hover) return out;
  if (hover.kind === "span") {
    const row = layout.rows.find((r) => r.key === hover.rowKey);
    for (const child of row?.spans[hover.index]?.span.children ?? []) out.add(child);
    return out;
  }
  const self = layout.rows.find((r) => r.key === hover.rowKey);
  const parentId = self?.row.turn.parentId;
  if (!parentId) return out;
  const parent = layout.rows.find((r) => r.key === parentId);
  for (const box of parent?.spans ?? []) {
    if (box.span.children.includes(hover.rowKey)) out.add(`${parent!.key}:${box.index}`);
  }
  return out;
}

/** およその金額の数字（`≈ $` の後ろ）。小さい額は桁を増やす（1 ターンは 1 セントに満たないことが多い）。 */
export function costDigits(usd: number): string {
  if (!Number.isFinite(usd) || usd < 0) return "—";
  if (usd === 0) return "0.00";
  if (usd < 0.01) return usd.toFixed(4);
  return usd.toFixed(2);
}

/** 図全体の合計（ターン数・実効トークン・金額）。金額は単価の無いターンがあれば `partial`。 */
export function totals(view: TimelineView): {
  turns: number;
  effective: number;
  costUsd: number | null;
  partial: boolean;
} {
  let effective = 0;
  let cost = 0;
  let priced = 0;
  for (const row of view.rows) {
    effective += row.effective;
    if (row.costUsd !== null) {
      cost += row.costUsd;
      priced += 1;
    }
  }
  return {
    turns: view.rows.length,
    effective,
    costUsd: priced > 0 ? cost : null,
    partial: priced > 0 && priced < view.rows.length,
  };
}
