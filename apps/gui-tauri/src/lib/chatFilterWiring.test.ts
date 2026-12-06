/**
 * 送信のあとに絞り込みを戻す**配線**を機械で留める（2026-12-06）。
 *
 * 規則は `lib/chatFilter.ts` の `filterAfterSend`。ここで留めるのは `ChatPanel.vue` の送信が
 * それを通ること — 外すと、絞り込みの外の相手へ送った発話・入力中・答えが黙って隠れる形へ戻る
 * （型検査は通る。`filterAgentId` を触らない送信でも型は合う）。
 */
import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";
// @ts-expect-error 同上
import { fileURLToPath } from "node:url";

function read(rel: string): string {
  return readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8");
}

/** コメントを落とす（走査テストはコメントも読むので、説明の字面に当たらないように）。 */
function stripComments(source: string): string {
  return source.replace(/\/\*[\s\S]*?\*\//g, "").replace(/^\s*\/\/.*$/gm, "");
}

const panel = stripComments(read("../components/ChatPanel.vue"));

/** `async function send(` から次の関数の手前まで。 */
function sendBody(): string {
  const start = panel.indexOf("async function send(");
  expect(start, "ChatPanel.vue に send が無い").toBeGreaterThanOrEqual(0);
  const end = panel.indexOf("\nfunction ", start + 1);
  const endAsync = panel.indexOf("\nasync function ", start + 1);
  const stops = [end, endAsync].filter((i) => i > start);
  return panel.slice(start, stops.length ? Math.min(...stops) : undefined);
}

describe("送信のあとの絞り込み", () => {
  it("ChatPanel は filterAfterSend を読み込む", () => {
    expect(panel).toMatch(/import \{ filterAfterSend(, type ChatFilter)? \} from "\.\.\/lib\/chatFilter";/);
  });

  it("送信が通ったときだけ、送った相手で絞り込みを決め直す", () => {
    const body = sendBody();
    // 送る前に宛先を控える（待っている間に一覧の選択が変わっても、送った相手で判定する）。
    expect(body).toMatch(/const to = state\.selectedAgentId;/);
    expect(body).toMatch(/if \(ok\) filterAgentId\.value = filterAfterSend\(filterAgentId\.value, to\);/);
  });
});
