/**
 * 「作業中に渡しました」の印の**配線**を機械で留める（Spec 84 P2）。
 *
 * 規則は `lib/steerMark.ts`。ここで留めるのは、コアのイベント → 状態 → 会話ペイン → 辞書がつながっていること。
 * どれが欠けても**黙って印が出ない**（型検査は通る）— 利用者は、送った発話が今のターンに入ったのか
 * 次のターンになったのかを画面から読めなくなる。
 */
import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";
// @ts-expect-error 同上
import { fileURLToPath } from "node:url";

function read(rel: string): string {
  return readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8");
}

/** 行コメントとブロックコメントを落とす（字面の検査がコメントに当たらないように）。 */
function code(source: string): string {
  return source
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/<!--[\s\S]*?-->/g, "")
    .split("\n")
    .filter((line) => !line.trim().startsWith("//"))
    .join("\n");
}

const types = code(read("../types.ts"));
const orchestrator = code(read("../composables/useOrchestrator.ts"));
const panel = code(read("../components/ChatPanel.vue"));
const contract = read("../../../../crates/fuseforks-core/tests/ipc_contract.rs");
const locales = (["ja", "en", "zh-Hans"] as const).map(
  (name) => [name, JSON.parse(read(`../locales/${name}.json`)) as { chat: Record<string, string> }] as const,
);

describe("作業中に渡した発話の印の配線（Spec 84 P2）", () => {
  it("イベントの型は、コアの凍結したワイヤ形と同じ欄を持つ", () => {
    const frozen = /"type": "messageSteered",([\s\S]*?)\}\),/.exec(contract);
    expect(frozen, "ipc_contract.rs に messageSteered の凍結が無い").not.toBeNull();
    const wire = [...frozen![1].matchAll(/"(\w+)":/g)].map((m) => m[1]).sort();
    const union = /\{ type: "messageSteered"; ([^}]*)\}/.exec(types);
    expect(union, "types.ts の CoreEvent に messageSteered が無い").not.toBeNull();
    const fields = [...union![1].matchAll(/(\w+):/g)].map((m) => m[1]).sort();
    expect(fields).toEqual(wire);
    expect(wire).toEqual(["agentId", "messageIds", "round", "sessionId"]);
  });

  it("イベントの受け口が、開いている会話を渡して印を付ける", () => {
    expect(orchestrator).toMatch(
      /case "messageSteered":\s*state\.steerMarks = recordSteered\(state\.steerMarks, event, state\.currentSessionId\);\s*break;/,
    );
  });

  it("会話を空にするとき、印も消す", () => {
    const cleared = /case "conversationCleared":[\s\S]*?break;/.exec(orchestrator);
    expect(cleared, "conversationCleared の受け口が無い").not.toBeNull();
    expect(cleared![0]).toContain("state.steerMarks = {};");
  });

  it("会話ペインは、印のある発話にだけ印を出す", () => {
    const mark = /<span\s+v-if="steeredRound\(state\.steerMarks, entry\.row\.message\.id\) !== null"[\s\S]*?<\/span>/.exec(panel);
    expect(mark, "印の要素が無い（v-if が規則を通していない）").not.toBeNull();
    expect(mark![0]).toContain("data-steer-mark");
    expect(mark![0]).toContain('$t("chat.steered")');
    expect(mark![0]).toMatch(/\$t\('chat\.steeredTitle', \{ round: steeredRound\(state\.steerMarks, entry\.row\.message\.id\) \}\)/);
    expect(panel.match(/data-steer-mark/g)).toHaveLength(1);
  });

  it("3 言語に印の文があり、ホバーの文は周の番号を差し込む", () => {
    for (const [name, dict] of locales) {
      expect(dict.chat.steered, `${name}: chat.steered`).toBeTruthy();
      expect(dict.chat.steeredTitle, `${name}: chat.steeredTitle`).toMatch(/\{round\}/);
    }
  });
});
