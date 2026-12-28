/**
 * 次の候補（Spec 90 P2）の**配線**を機械で留める。
 *
 * 規則は `lib/nextSteps.ts`。ここで留めるのは、コアの知らせ → 状態 → 会話ペイン → 送信と、
 * 設定・統計・辞書がつながっていること。どれが欠けても型検査は通り、**黙って候補が出ない**。
 */
import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";
// @ts-expect-error 同上
import { fileURLToPath } from "node:url";

function read(rel: string): string {
  return readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8");
}

/** コメントを落とす（字面の検査がコメントに当たらないように）。 */
function code(source: string): string {
  return source
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/<!--[\s\S]*?-->/g, "")
    .split("\n")
    .filter((line) => !line.trim().startsWith("//"))
    .join("\n");
}

const orchestrator = code(read("../composables/useOrchestrator.ts"));
const panel = code(read("../components/ChatPanel.vue"));
const input = code(read("../components/ChatInput.vue"));
const settings = code(read("../components/NextStepsSettings.vue"));
const stats = code(read("../components/StatsView.vue"));
const lib = read("../../src-tauri/src/lib.rs");
const commands = read("../../src-tauri/src/commands.rs");
const contract = read("../../../../crates/fuseforks-core/tests/ipc_contract.rs");

const caseOf = (name: string) => new RegExp(`case "${name}":[\\s\\S]*?break;`).exec(orchestrator)?.[0] ?? "";

describe("知らせ → 状態", () => {
  it("イベントの型は、コアの凍結したワイヤ形と同じ欄を持つ", () => {
    const frozen = /"type": "nextStepsOffered",([\s\S]*?)\}\),/.exec(contract);
    const wire = [...frozen![1].matchAll(/"(\w+)":/g)].map((m) => m[1]).sort();
    const union = /\{ type: "nextStepsOffered"; ([^}]*)\}/.exec(code(read("../types.ts")));
    expect([...union![1].matchAll(/(\w+):/g)].map((m) => m[1]).sort()).toEqual(wire);
    expect(wire).toEqual(["agentId", "items", "messageId", "sessionId"]);
  });

  it("届いたら規則に通し、発話のたびに決め直し、会話を空にするときに消す", () => {
    expect(caseOf("nextStepsOffered")).toContain(
      "state.nextSteps = acceptOffer(state.nextSteps, event, state.currentSessionId, state.messages);",
    );
    expect(caseOf("messageSent")).toContain("state.nextSteps = afterMessage(state.nextSteps, event.message);");
    expect(caseOf("conversationCleared")).toContain("state.nextSteps = null;");
  });
});

describe("会話ペイン → 送信", () => {
  const block = /<div\s+v-if="state\.nextSteps\?\.messageId === entry\.row\.message\.id"[\s\S]*?<\/div>/.exec(panel)?.[0] ?? "";

  it("元になった答えの下にだけ出し、送れない間は押せない", () => {
    expect(block).toContain("data-next-steps");
    expect(block).toContain(':disabled="!canSendNextStep"');
    expect(block).toContain('@click="pickNextStep($event, item)"');
  });

  it("押すとそのまま送るので、候補の文を切らずに見せる", () => {
    expect(block).toMatch(/\{\{ item \}\}/);
    expect(block).not.toMatch(/truncate|line-clamp|whitespace-nowrap/);
  });

  const send = /async function sendNextStep[\s\S]*?\n\}/.exec(panel)?.[0] ?? "";

  it("答えたサーヴァントへ送り、書きかけと一覧の選択には触れない", () => {
    expect(send).toContain("const ok = await orchestrator.send(offer.agentId, item);");
    expect(send).toContain("filterAgentId.value = filterAfterSend(filterAgentId.value, offer.agentId);");
    expect(send).not.toMatch(/prefill|fill\(|select/);
  });

  it("二度押しで 2 通送らず、失敗したらもう一度押せる", () => {
    expect(send).toMatch(/if \(!offer \|\| !canSendNextStep\.value\) return;\s+sentNextStep\.value = offer\.messageId;\s+const ok = await/);
    expect(send).toContain("else sentNextStep.value = null;");
    expect(panel).toContain("if (!offer || sentNextStep.value === offer.messageId) return false;");
    expect(panel).toContain('agent.id === offer.agentId && agent.status === "running"');
  });

  it("Shift を押しながらなら、送らずに入力欄へ入れる。書きかけがあれば入れず、理由を出す", () => {
    const pick = /async function pickNextStep[\s\S]*?\n\}/.exec(panel)?.[0] ?? "";
    expect(pick).toMatch(/if \(!event\.shiftKey\) return sendNextStep\(item\);\s+const offer/);
    expect(pick).toMatch(/if \(!offer \|\| input\.value\?\.hasDraft\) return;\s+await prefill\(\{ text: item, to: offer\.agentId \}\);/);
    expect(block).toContain("input?.hasDraft ? 'chat.nextSteps.sendWithDraft' : 'chat.nextSteps.send'");
    expect(input).toContain('const hasDraft = computed(() => text.value.trim() !== "");');
    expect(input).toMatch(/defineExpose\(\{[^}]*hasDraft[^}]*\}\)/);
  });

  it("後から届いても末尾への追従が効く（合計ではなく並びで見る）", () => {
    expect(panel).toContain("() => [rows.value.length, typingAgents.value.length, state.nextSteps?.messageId],");
  });
});

describe("設定と統計", () => {
  it("IPC 3 本が登録され、設定の部品が読む", () => {
    for (const name of ["get_next_steps_template", "set_next_steps_template", "get_next_steps_status"]) {
      expect(commands).toContain(`pub async fn ${name}(`);
      expect(lib).toContain(`commands::${name},`);
      expect(code(read("./ipc.ts"))).toContain(`"${name}"`);
    }
    for (const name of ["getNextStepsTemplate", "setNextStepsTemplate", "getNextStepsStatus"]) {
      expect(settings).toContain(`ipc.${name}(`);
    }
  });

  it("ユーザーインターフェースの独立したページに出し、ツールを使わないテンプレートは選べない", () => {
    const dialog = code(read("../components/SettingsDialog.vue"));
    expect(dialog.match(/<NextStepsSettings/g)).toHaveLength(1);
    expect(dialog).toContain(`<NextStepsSettings v-else-if="page === 'nextSteps'" />`);
    const uiMenu = dialog.slice(dialog.indexOf("settings.groupUi"), dialog.indexOf("</nav>"));
    expect(uiMenu).toContain(`@click="selectPage('nextSteps')"`);
    expect(settings).toContain(':disabled="!tpl.useTools"');
  });

  it("統計は 2 つの表を同じ形で出す", () => {
    expect(stats).toContain("rows: report.value?.assist?.rows ?? []");
    expect(stats).toContain("rows: report.value?.nextSteps?.rows ?? []");
    expect(stats).toContain('v-for="side in sideTables"');
  });

  it("実行時に組む結末の鍵が 3 言語に揃っている", () => {
    for (const name of ["ja", "en", "zh-Hans"]) {
      const dict = JSON.parse(read(`../locales/${name}.json`));
      expect(Object.keys(dict.settings.nextSteps.outcome).sort(), name).toEqual(["failed", "none", "offered", "stale"]);
      expect(dict.errors.INVALID_NEXT_STEPS_TEMPLATE, name).toBeTruthy();
    }
  });
});
