import { dispatchHeadline } from "./systemDispatch";
import type { AgentSnapshot, GoalView } from "../types";

/**
 * 会話ペインの入力欄の上に出す「次の回の提案」の帯（Spec 92 P6 の実機から）。
 *
 * 担当が `goal` ツールで出した提案は、利用者が承認するまで予定にならない。承認と却下の口は
 * スケジュールのダイアログの「目標」のタブにしか無く、会話ペインで担当と話している間は
 * ダイアログを開く手間が要った。帯は `state.goals`（`goalChanged` で取り直される）を読むだけで、
 * 新しい取り直しも IPC も作らない。
 *
 * **出すのは 1 件**（予定の時刻が最も早い提案）。残りは件数だけ出し、目標のタブで見る。
 * **帯に出す依頼文は先頭の 1 行**（`headline`）。全文は `message` で、帯の「全文」・ホバー・目標のタブで読める。
 */
export interface ProposalBanner {
  goalId: string;
  /** 目標の名前。 */
  title: string;
  /** 担当の表示名（一覧に居なければ id）。 */
  owner: string;
  /** 提案された日時（UTC の epoch ミリ秒）。 */
  atMs: number;
  /** 提案された時刻（置き換わったかの判定に使う）。 */
  proposedAtMs: number;
  /** 依頼文の全文。 */
  message: string;
  /** 依頼文の最初の空でない行（長ければ切る）。 */
  headline: string;
  /** ほかに利用者の手番があるもの（ほかの目標の提案 + 目標の案）の数。 */
  others: number;
}

/** 承認待ちの提案が 1 件も無ければ `null`（帯を出さない）。 */
export function proposalBanner(
  goals: readonly GoalView[],
  agents: readonly AgentSnapshot[],
  /** 承認を待っている目標の案の数（Spec 93。帯は 1 つなので、件数へ足す）。 */
  suggestionCount = 0,
): ProposalBanner | null {
  const waiting = goals
    .filter((goal) => goal.pendingProposal != null)
    .sort((a, b) => a.pendingProposal!.atMs - b.pendingProposal!.atMs);
  const first = waiting[0];
  if (first === undefined) return null;
  const proposal = first.pendingProposal!;
  return {
    goalId: first.id,
    title: first.title,
    owner: agents.find((agent) => agent.id === first.owner)?.name ?? first.owner,
    atMs: proposal.atMs,
    proposedAtMs: proposal.proposedAtMs,
    message: proposal.message,
    headline: dispatchHeadline(proposal.message),
    others: waiting.length - 1 + suggestionCount,
  };
}
