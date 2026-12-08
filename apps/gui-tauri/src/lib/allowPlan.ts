/**
 * 「手分けを許す」（`allowPlan`・Spec 81）まわりの説明文をいつ出すか。
 *
 * 設定ダイアログには関連する説明文が 3 つあり、条件を部品に直書きすると食い違う —
 * 手分けを外しても確認の値は保つ（付け直すと確認つきへ戻る）ので、確認の説明を
 * `planReview` だけで出すと「使えません」と「撒く前に提案として止まります」が同時に出る。
 */
import type { AgentId } from "../types";

/**
 * 接続先のうちサーヴァントの数。
 *
 * `connectedAgents` にはサーヴァントと判断役の id が混ざる（設定ダイアログの接続先の一覧は
 * 両方を同じ配列へ入れる）。`plan` が出る条件（コアの `HandoffTools::offers_plan`）が数えるのは
 * サーヴァントだけなので、こちらも村のサーヴァントに居る id だけを数える。
 */
export function servantPeerCount(connected: readonly AgentId[], servantIds: readonly AgentId[]): number {
  const servants = new Set(servantIds);
  return connected.filter((id) => servants.has(id)).length;
}

export interface PlanHints {
  /** 手分けを外している（「この個体は手分けを使えません」）。 */
  off: boolean;
  /** 確認が効いている（「撒く前に提案として止まります」）。手分けを外している間は出さない。 */
  review: boolean;
  /** 手分けは許しているが、接続先のサーヴァントが 1 体以下で `plan` が出ない。 */
  needsTwo: boolean;
}

export function planHints(input: { allowPlan: boolean; planReview: boolean; servantPeers: number }): PlanHints {
  return {
    off: !input.allowPlan,
    review: input.allowPlan && input.planReview,
    needsTwo: input.allowPlan && input.servantPeers < 2,
  };
}
