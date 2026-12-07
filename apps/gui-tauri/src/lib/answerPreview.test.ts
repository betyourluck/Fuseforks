/**
 * 答えの通知に載せる本文（2026-12-07 — 利用者要望「どんな答えが返ってきたかも通知に。先頭の 200 文字くらい。
 * markdown の記号は入らないように」）。
 *
 * 平文化は描画と同じ解析器（`lib/markdown.ts`）を通す — 記号は解析の結果として落ち、
 * 文字どおりに書かれた記号（エスケープ・コードの中身）は本文として残る。
 */
import { describe, expect, it, vi } from "vitest";
import { markdownToPlainText } from "./markdown";
import { ANSWER_PREVIEW_CHARS, answerPreview, noticeBody } from "./osNotice";
import type { AgentMessage, CoreEvent, Endpoint } from "../types";

const luna: Endpoint = { kind: "agent", id: "agent_8" };
const jemmy: Endpoint = { kind: "agent", id: "agent_3" };
const user: Endpoint = { kind: "user" };

function message(from: Endpoint, to: Endpoint, content: string): AgentMessage {
  return { from, to, content } as unknown as AgentMessage;
}

describe("markdownToPlainText", () => {
  it("見出し・強調・取り消し線・コードの記号を落とす", () => {
    expect(markdownToPlainText("# 見出し\n\n**太字**と*斜体*と~~取り消し~~と`code`")).toBe(
      "見出し 太字と斜体と取り消しとcode",
    );
  });

  it("リスト・引用・区切り線の記号を落とし、塊の間は空白 1 つにする", () => {
    expect(markdownToPlainText("- 一つ目\n- 二つ目\n\n1. 三つ目\n\n> 引用\n\n---\n\n後")).toBe(
      "一つ目 二つ目 三つ目 引用 後",
    );
  });

  it("リンクは表示の文字だけを残し、素の URL は URL のまま残す", () => {
    expect(markdownToPlainText("[公式](https://example.com) を見て")).toBe("公式 を見て");
    expect(markdownToPlainText("https://example.com を見て")).toBe("https://example.com を見て");
  });

  it("表は罫線を落としてセルを空白で並べる", () => {
    expect(markdownToPlainText("| 名前 | 値 |\n|---|---|\n| a | 1 |")).toBe("名前 値 a 1");
  });

  it("コードブロックと数式は中身を残す", () => {
    expect(markdownToPlainText("例:\n\n```ts\nconst x = 1;\n```")).toBe("例: const x = 1;");
    expect(markdownToPlainText("質量は $E=mc^2$ です")).toBe("質量は E=mc^2 です");
  });

  it("エスケープした記号は本文として残す", () => {
    expect(markdownToPlainText("\\*そのまま\\*")).toBe("*そのまま*");
  });

  it("改行と連続する空白は空白 1 つに畳む", () => {
    expect(markdownToPlainText("一行目\n二行目\n\n\n三行目  の   空白")).toBe("一行目 二行目 三行目 の 空白");
  });
});

describe("answerPreview", () => {
  it("上限以内ならそのまま", () => {
    expect(answerPreview("**短い**答え")).toBe("短い答え");
  });

  it("上限を超えたら上限の字数で切って … を付ける", () => {
    const preview = answerPreview("あ".repeat(ANSWER_PREVIEW_CHARS + 50));
    expect(preview).toBe(`${"あ".repeat(ANSWER_PREVIEW_CHARS)}…`);
  });

  it("サロゲートペアを途中で割らない", () => {
    const preview = answerPreview("𠮷".repeat(ANSWER_PREVIEW_CHARS + 1));
    expect(Array.from(preview)).toHaveLength(ANSWER_PREVIEW_CHARS + 1);
    expect(preview.endsWith("𠮷…")).toBe(true);
  });

  it("記号を落とした後の字数で数える", () => {
    const body = "**" + "い".repeat(ANSWER_PREVIEW_CHARS) + "**";
    expect(answerPreview(body)).toBe("い".repeat(ANSWER_PREVIEW_CHARS));
  });
});

describe("noticeBody", () => {
  it("開いている会話の答えは、届いた発話の本文から作る", async () => {
    const read = vi.fn();
    const event: CoreEvent = { type: "messageSent", message: message(luna, user, "## 結果\n\n**完了**しました") };
    expect(await noticeBody(event, read)).toBe("結果 完了しました");
    expect(read).not.toHaveBeenCalled();
  });

  it("開いていない会話の答えは、その会話の末尾からその個体の利用者宛ての最後の発話を引く", async () => {
    const read = vi.fn(async () => [
      message(luna, user, "古い答え"),
      message(user, luna, "依頼"),
      message(luna, user, "新しい*答え*"),
      message(jemmy, luna, "委譲の途中"),
      // 答えの後に同じ個体が別の個体へ頼んだ発話は、答えではない。
      message(luna, jemmy, "次の委譲"),
    ]);
    const event: CoreEvent = { type: "sessionUpdated", sessionId: "s2", from: luna, to: user };
    expect(await noticeBody(event, read)).toBe("新しい答え");
    expect(read).toHaveBeenCalledWith("s2");
  });

  it("答えでないイベントでは本文を作らず、会話も読まない", async () => {
    const read = vi.fn();
    expect(await noticeBody({ type: "messageSent", message: message(luna, jemmy, "委譲") }, read)).toBeUndefined();
    expect(
      await noticeBody({ type: "sessionUpdated", sessionId: "s2", from: jemmy, to: luna }, read),
    ).toBeUndefined();
    expect(
      await noticeBody({ type: "approvalStopped", agentId: "agent_8", stopped: true, sessionId: "s" }, read),
    ).toBeUndefined();
    expect(read).not.toHaveBeenCalled();
  });

  it("会話を読めなければ本文なし（通知そのものは出す側が出す）", async () => {
    const read = vi.fn(async () => {
      throw new Error("消えた会話");
    });
    const event: CoreEvent = { type: "sessionUpdated", sessionId: "gone", from: luna, to: user };
    expect(await noticeBody(event, read)).toBeUndefined();
  });

  it("記号を落とすと何も残らない答えでは本文なし", async () => {
    const event: CoreEvent = { type: "messageSent", message: message(luna, user, "---") };
    expect(await noticeBody(event, vi.fn())).toBeUndefined();
  });
});
