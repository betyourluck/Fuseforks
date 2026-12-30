/**
 * 「止めて送る」と、統計画面の見積もりの 1 行の配線（Spec 91 P2）。
 *
 * 純関数（`stopAndSend.ts`）は単体で見る。ここで留めるのは、部品をまたぐ字面 — 入力欄のキーと
 * ボタン、会話ペインから IPC までの旗、Rust の受け口、辞書 3 言語、統計画面の条件。どれも型検査に
 * 掛からない（旗を渡し忘れても、ふつうの送信として通る）。
 */
import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";
// @ts-expect-error 同上
import { fileURLToPath } from "node:url";

const read = (relative: string): string =>
  readFileSync(fileURLToPath(new URL(relative, import.meta.url)), "utf8");

/** 行コメントとブロックコメント・HTML コメントを落とす（字面がコメントにだけ在る形を通さない）。 */
function code(source: string): string {
  return source
    .replace(/<!--[\s\S]*?-->/g, "")
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/^\s*\/\/.*$/gm, "");
}

const input = code(read("../components/ChatInput.vue"));
const panel = code(read("../components/ChatPanel.vue"));
const stats = code(read("../components/StatsView.vue"));
const ipc = code(read("./ipc.ts"));
const orchestrator = code(read("../composables/useOrchestrator.ts"));
const commands = code(read("../../src-tauri/src/commands.rs"));

describe("入力欄", () => {
  it("Ctrl+Enter と Cmd+Enter の両方を受ける（片方だけ効く鍵にしない）", () => {
    expect(input).toContain('@keydown.enter.ctrl.exact="onModEnter"');
    expect(input).toContain('@keydown.enter.meta.exact="onModEnter"');
  });

  it("IME の変換 → 補完の候補 → 送信 の順で見る（Enter と同じ順）", () => {
    const start = input.indexOf("function onModEnter(");
    expect(start).toBeGreaterThan(-1);
    const body = input.slice(start, input.indexOf("\n}\n", start));
    const composing = body.indexOf("event.isComposing");
    const popup = body.indexOf("popupCaptures.value");
    const send = body.indexOf("void send(");
    expect(composing).toBeGreaterThan(-1);
    expect(popup).toBeGreaterThan(composing);
    expect(send).toBeGreaterThan(popup);
    expect(body).toContain("modEnterMode(props.targetBusy");
  });

  it("ボタンは処理中の宛先へ送れるときだけ出し、押すと止めて送る", () => {
    const start = input.indexOf("data-stop-and-send");
    expect(start).toBeGreaterThan(-1);
    const tag = input.slice(input.lastIndexOf("<button", start), input.indexOf(">", start));
    expect(tag).toContain('v-if="offersStop"');
    expect(tag).toContain('@click="send(true)"');
    expect(input).toContain("offersStopAndSend({ canSend: canSend.value, targetBusy: props.targetBusy");
  });

  it("送信の口へ旗を渡す", () => {
    expect(input).toMatch(/invoked\?\.skill \?\? null,\s*stopFirst,\s*\)/);
  });
});

describe("会話ペインから Rust まで", () => {
  it("会話ペインは宛先が処理中かを渡し、旗を送信へ運ぶ", () => {
    expect(panel).toContain(':target-busy="targetBusy"');
    expect(panel).toMatch(/skill \?\? undefined,\s*stopFirst,\s*\)/);
  });

  it("useOrchestrator と ipc が旗を落とさない", () => {
    expect(orchestrator).toMatch(/ipc\.sendUserMessage\(agentId, content, undefined, attachments, quoteIds, attachmentRefs, skill, stopFirst\)/);
    expect(ipc).toMatch(/skill,\s*stopFirst,\s*\}\)/);
  });

  it("Rust の受け口は旗で口を分け、止めて送るは同じ検査を通る口を呼ぶ", () => {
    expect(commands).toContain("stop_first: Option<bool>");
    // 字面の有無だけでは、条件を潰しても通る（変異で確かめた）。旗の分岐 → 止めて送る口 → else → ふつうの口 の順を見る。
    const gate = commands.indexOf("if stop_first.unwrap_or(false) {");
    const stop = commands.indexOf(".stop_and_send_user_message(", gate);
    const otherwise = commands.indexOf("} else {", stop);
    const plain = commands.indexOf(".send_user_message_with_skill(", otherwise);
    expect(gate).toBeGreaterThan(-1);
    expect(stop).toBeGreaterThan(gate);
    expect(otherwise).toBeGreaterThan(stop);
    expect(plain).toBeGreaterThan(otherwise);
  });
});

describe("統計画面", () => {
  it("見積もりの呼び出しが 1 回以上あるときだけ 1 行出す", () => {
    expect(stats).toContain('v-if="(report.estimatedCalls ?? 0) > 0"');
    expect(stats).toContain('"stats.estimatedCalls"');
  });
});

describe("辞書 3 言語", () => {
  const keys = [
    ["chatInput", "stopAndSend"],
    ["chatInput", "stopAndSendTitle"],
    ["stats", "estimatedCalls"],
    ["settings", "shortcuts", "item", "stopAndSend"],
  ];
  for (const lang of ["ja", "en", "zh-Hans"]) {
    it(`${lang} に鍵がある`, () => {
      const dict = JSON.parse(read(`../locales/${lang}.json`)) as Record<string, unknown>;
      for (const path of keys) {
        let node: unknown = dict;
        for (const part of path) node = (node as Record<string, unknown> | undefined)?.[part];
        expect(typeof node, `${lang}: ${path.join(".")}`).toBe("string");
      }
    });
  }
});
