/**
 * OS の通知を出すかの判断（2026-12-07 — 利用者要望「依頼が完了したら他のアプリのように通知を」）。
 *
 * 鳴らすのは 2 種類だけ。
 * - **答えが届いた** — サーヴァントから利用者宛ての発話。開いている会話（`messageSent`）でも
 *   開いていない会話（`sessionUpdated`）でも同じ。**サーヴァント同士のやり取り（委譲の途中）では
 *   鳴らさない** — ルナ → ジェミー → ルナと渡っても、鳴るのは最後に利用者へ返った 1 通だけ
 * - **利用者の手番になった** — コマンドの承認待ちで止まった（`approvalStopped` の立った側）と、
 *   計画の確認待ちになった（`planWaveProposed`）。気づかないとサーヴァントが止まったままになる
 *
 * - **目標の出来事**（Spec 92）— 担当が次の 1 回を提案した・メモがいっぱいで追記を断った・達成した・
 *   天井か期限で止まった（`goalChanged` の `notice`）。目標は利用者が見ていない間に進むので、
 *   止まったことと手番が来たことを知らせる。新しい目標を提案した（`goalSuggestionsChanged`。Spec 93）も同じ。一覧が変わっただけ（`notice` なし）では鳴らさない
 *
 * **窓が前面にある間は鳴らさない**（`isBackground`）。前面なら画面の中の表示で足りる。
 * 見出しは個体の名前と種類（辞書 `osNotice.*`）。**答えの通知だけは本文に答えの先頭を載せる**
 * （`noticeBody`。2026-12-07 利用者要望 —「どんな答えが返ってきたかも。先頭の 200 文字くらい。
 * markdown の記号は入らないように」）。それまでは本文を載せない形だった — 通知は通知センターに残り、
 * ロック画面や画面共有に映る。気になるときは通知そのものを切る（システム設定）。
 * **会話の表題は載せない**（表題は依頼文の先頭 30 字で、答えではない）。
 */
import { markdownToPlainText } from "./markdown";
import type { AgentId, AgentMessage, CoreEvent, GoalNotice } from "../types";

export type OsNoticeKind =
  | "answered"
  | "approval"
  | "planReview"
  | "goalProposed"
  | "goalSuggested"
  | "goalMemoFull"
  | "goalAchieved"
  | "goalStoppedBudget"
  | "goalStoppedDeadline";

export interface OsNotice {
  kind: OsNoticeKind;
  /** 名前を引く個体。 */
  agentId: AgentId;
  /** 目標の題（目標の知らせだけ）。見出しの `{title}` に入る。 */
  goalTitle?: string;
}

/** `goalChanged` の `notice` → 通知の種類。 */
const GOAL_NOTICE_KINDS = {
  proposed: "goalProposed",
  memo_full: "goalMemoFull",
  achieved: "goalAchieved",
  stopped_budget: "goalStoppedBudget",
  stopped_deadline: "goalStoppedDeadline",
} as const satisfies Record<GoalNotice, OsNoticeKind>;

/** このイベントで OS の通知を出すなら、その種類と個体。出さないなら `null`。 */
export function osNoticeFor(event: CoreEvent): OsNotice | null {
  switch (event.type) {
    case "messageSent": {
      const { from, to } = event.message;
      return from.kind === "agent" && to.kind === "user" ? { kind: "answered", agentId: from.id } : null;
    }
    case "sessionUpdated":
      return event.from.kind === "agent" && event.to.kind === "user"
        ? { kind: "answered", agentId: event.from.id }
        : null;
    case "approvalStopped":
      // 印が外れた側（続けさせた・承認した）では鳴らさない。
      return event.stopped ? { kind: "approval", agentId: event.agentId } : null;
    case "planWaveProposed":
      return { kind: "planReview", agentId: event.agentId };
    case "goalChanged":
      return event.notice === null
        ? null
        : { kind: GOAL_NOTICE_KINDS[event.notice], agentId: event.owner, goalTitle: event.title };
    case "goalSuggestionsChanged":
      // 新しい案を記録したときだけ（1 つの案につき 1 回。置き換えでは鳴らさない。Spec 93）。
      return event.notice === null
        ? null
        : { kind: "goalSuggested", agentId: event.agentId, goalTitle: event.title };
    default:
      return null;
  }
}

/** 窓が前面に無いか（隠している・最小化している・別のアプリを見ている）。 */
export function isBackground(doc: Pick<Document, "visibilityState" | "hasFocus"> | undefined): boolean {
  // 文書の無い環境（テスト）では鳴らさない側へ倒す。
  if (!doc) return false;
  return doc.visibilityState !== "visible" || !doc.hasFocus();
}

/** 種類ごとの辞書の鍵。 */
export function osNoticeKey(kind: OsNoticeKind): string {
  return `osNotice.${kind}`;
}

/** 答えの通知に載せる字数の上限（記号を落とした後の文字数。サロゲートペアは 1 字）。 */
export const ANSWER_PREVIEW_CHARS = 200;

/** 答えの本文を、記号を落とした平文の先頭 `limit` 字にする。切ったときは末尾に「…」。 */
export function answerPreview(content: string, limit: number = ANSWER_PREVIEW_CHARS): string {
  const chars = Array.from(markdownToPlainText(content));
  if (chars.length <= limit) return chars.join("");
  return `${chars.slice(0, limit).join("").trimEnd()}…`;
}

/**
 * 答えの通知の本文。答えでないイベント・本文が引けないとき・記号を落とすと何も残らないときは `undefined`
 * （見出しだけの通知になる）。
 *
 * 開いている会話の答えは `messageSent` が本文を運ぶ。**開いていない会話の答え（`sessionUpdated`）は
 * イベントが本文を運ばない**（Spec 75 の凍結 — 開くと読む）ので、その会話の末尾（`readSession` =
 * `session_preview`）から**その個体の利用者宛ての最後の発話**を引く。コアはイベントを出す前に保存するので、
 * 届いた答えは末尾に居る。
 */
export async function noticeBody(
  event: CoreEvent,
  readSession: (sessionId: string) => Promise<AgentMessage[]>,
): Promise<string | undefined> {
  const notice = osNoticeFor(event);
  if (notice?.kind !== "answered") return undefined;
  let content: string | undefined;
  if (event.type === "messageSent") {
    content = event.message.content;
  } else if (event.type === "sessionUpdated") {
    try {
      const messages = await readSession(event.sessionId);
      content = [...messages]
        .reverse()
        .find((m) => m.from.kind === "agent" && m.from.id === notice.agentId && m.to.kind === "user")?.content;
    } catch {
      return undefined;
    }
  }
  if (content === undefined) return undefined;
  const preview = answerPreview(content);
  return preview === "" ? undefined : preview;
}
