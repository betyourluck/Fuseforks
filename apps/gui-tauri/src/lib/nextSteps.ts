/**
 * 次の候補（Spec 90 / `next_steps_contract`）— 画面が持つ 1 組の規則。
 *
 * - **持つのは新しい 1 組だけ**（S90-8）。会話にも端末にも保存しない。再起動と会話の切り替えで消える
 * - **答えより後に利用者の発話があれば受け取らない** — コアも同じ検査をするが（S90-6）、知らせを出した
 *   直後に利用者が送る隙が残るので、届いた側でも見る
 * - 人が押すまで送らない（S90-7）。答えには外から取ってきた文が入りうるので、ボタンに全文を出し、読んだ人が押す
 */
import type { AgentId, AgentMessage } from "../types";
import { isOpenSession } from "./sessionScope";

export interface NextStepsOffer {
  sessionId: string;
  /** 候補の元になった答えの発話。ボタンはこの下に出す。 */
  messageId: string;
  /** 答えたサーヴァント（押したときの宛先）。 */
  agentId: AgentId;
  items: string[];
}

/** 届いた候補を受け取る。受け取らないときは今の 1 組のまま。 */
export function acceptOffer(
  current: NextStepsOffer | null,
  offer: NextStepsOffer,
  currentSessionId: string,
  messages: readonly AgentMessage[],
): NextStepsOffer | null {
  if (!isOpenSession(offer.sessionId, currentSessionId) || offer.items.length === 0) return current;
  const at = messages.findIndex((m) => m.id === offer.messageId);
  if (at < 0 || messages.slice(at + 1).some((m) => m.from.kind === "user")) return current;
  const { sessionId, messageId, agentId, items } = offer;
  return { sessionId, messageId, agentId, items: [...items] };
}

/** 発話が 1 件増えた後の 1 組。利用者が何か送ったら消える（宛先は問わない）。 */
export function afterMessage(current: NextStepsOffer | null, message: AgentMessage): NextStepsOffer | null {
  return message.from.kind === "user" ? null : current;
}
