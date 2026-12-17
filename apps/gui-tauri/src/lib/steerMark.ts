/**
 * 「作業中に渡しました」の印（Spec 84 D7・`steering_contract` 凍結 10）。
 *
 * 処理中のサーヴァントへ送った発話は、**今のターンの次の周に入る**か、**次のターンになる**かの
 * どちらかになる。答えが 1 つか 2 つかが変わる違いなので、入った側の発話に印を付ける。
 *
 * - 印はコアの `messageSteered`（取り込んだ周に 1 通）から作る。**発話の送信時には付けない** —
 *   差し込み口に入っても、答えと競って次のターンになることがある
 * - **メモリだけ**（ツール行と同じ寿命）。会話を切り替えると消え、開き直しても戻らない。
 *   事実はターンの記録（`TurnRecord.steered`）に残る
 * - 開いている会話の分だけ持つ（ほかの会話の発話はこの画面に無い）
 */
import { isOpenSession } from "./sessionScope";

/** 発話の id → 取り込まれた周（1 始まり。ログの `steer:` 行の `round=` と同じ値）。 */
export type SteerMarks = Record<string, number>;

export interface SteeredEvent {
  sessionId: string;
  messageIds: string[];
  round: number;
}

/** イベントを印の表へ写す。開いていない会話の分は足さない。元の表は書き換えない。 */
export function recordSteered(marks: SteerMarks, event: SteeredEvent, currentSessionId: string): SteerMarks {
  if (!isOpenSession(event.sessionId, currentSessionId) || event.messageIds.length === 0) return marks;
  const next = { ...marks };
  for (const id of event.messageIds) next[id] = event.round;
  return next;
}

/** その発話が取り込まれた周。印が無ければ `null`（普通に届いた発話・次のターンになった発話）。 */
export function steeredRound(marks: SteerMarks, messageId: string): number | null {
  // 継承した鍵（`toString` など）を印と読まないよう、自分の鍵だけを見る。
  return Object.prototype.hasOwnProperty.call(marks, messageId) ? marks[messageId] : null;
}
