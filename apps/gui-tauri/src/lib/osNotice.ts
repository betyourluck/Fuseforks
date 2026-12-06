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
 * **窓が前面にある間は鳴らさない**（`isBackground`）。前面なら画面の中の表示で足りる。
 * 通知に載せるのは個体の名前と種類だけで、**答えの本文も会話の表題も載せない**（通知センターに残り、
 * ロック画面や画面共有に映る。表題は依頼文の先頭 30 字）。文の組み立ては辞書（`osNotice.*`）。
 */
import type { AgentId, CoreEvent } from "../types";

export type OsNoticeKind = "answered" | "approval" | "planReview";

export interface OsNotice {
  kind: OsNoticeKind;
  /** 名前を引く個体。 */
  agentId: AgentId;
}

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
