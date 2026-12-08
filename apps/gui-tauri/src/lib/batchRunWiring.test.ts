/**
 * 一括起動 / 一括停止のボタンの配線を機械で留める（2026-12-09 — 縦バーにも足した）。
 *
 * 入口は一覧の見出し（`AgentList.vue`）と縦バー（`AgentRail.vue`）の 2 つで、**対象と役の規則は
 * `useBatchRun` の 1 実装**。入口ごとに組むと、片方だけ対象の 2 段（個体のトグル × グループのスイッチ）を
 * 外す形が型検査に掛からずに入る。
 */
import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";
// @ts-expect-error 同上
import { fileURLToPath } from "node:url";

function read(rel: string): string {
  return readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8");
}

/** 行コメントを落とす（コメントの字面で通さない）。 */
function code(src: string): string {
  return src
    .split("\n")
    .filter((line) => !/^\s*(\/\/|\*|\/\*)/.test(line))
    .join("\n");
}

const batchRun = code(read("../composables/useBatchRun.ts"));
const list = read("../components/AgentList.vue");
const rail = read("../components/AgentRail.vue");

/** `marker` を含む開きタグ 1 つ（`<` から `>` まで）。 */
function tagWith(src: string, marker: string): string {
  const at = src.indexOf(marker);
  expect(at, marker).toBeGreaterThan(-1);
  const start = src.lastIndexOf("<", at);
  return src.slice(start, src.indexOf(">", at) + 1);
}

describe("batchRun: 規則は 1 実装", () => {
  it("対象は個体のトグルとグループのスイッチの 2 段、役は batchAction", () => {
    expect(batchRun).toContain("batchEligible(state.agents, state.groups)");
    expect(batchRun).toContain("gateBatch(batchAction(eligible.value), busy.value)");
    expect(batchRun).toContain("batchLabel(batch.value, eligible.value.length)");
  });

  it("押せないとき（none）は何も呼ばない", () => {
    const body = batchRun.slice(batchRun.indexOf("async function runBatch"));
    const guard = body.indexOf('if (batch.value.mode === "none") return;');
    expect(guard).toBeGreaterThan(-1);
    expect(guard).toBeLessThan(body.indexOf("runTargets("));
  });

  // 2026-12-09 利用者要望 —「一度押して、起動中は二度押し防止に非活性。停止の時も同じく」。
  // 個体の状態だけに頼ると、1 体ずつ順に叩く途中の取り直しで、まだ叩いていない個体が元の状態へ
  // 戻ってボタンが押せるようになる。
  describe("二度押しの防止", () => {
    it("走っている印は部品の外に 1 つ（一覧と縦バーが同じ印を読む）", () => {
      const flag = batchRun.indexOf("const busy = ref(false);");
      expect(flag).toBeGreaterThan(-1);
      expect(flag).toBeLessThan(batchRun.indexOf("export function useBatchRun"));
    });

    it("コアを叩くのは runTargets の 1 箇所で、印を立ててから叩き、終わり方に依らず下ろす", () => {
      expect(batchRun.split("orchestrator.runBatch(").length - 1).toBe(1);
      const body = batchRun.slice(batchRun.indexOf("async function runTargets"));
      const guard = body.indexOf("if (busy.value) return;");
      const raise = body.indexOf("busy.value = true;");
      const call = body.indexOf("orchestrator.runBatch(");
      const lower = body.indexOf("busy.value = false;");
      expect(guard).toBeGreaterThan(-1);
      expect(guard).toBeLessThan(raise);
      expect(raise).toBeLessThan(call);
      expect(lower).toBeGreaterThan(call);
      expect(body.slice(call, lower)).toContain("finally");
    });

    it("グループの見出しの ▶/■ も同じ印で封じ、同じ口から叩く", () => {
      const src = code(list);
      expect(src).toContain("gate(batchAction(section.agents))");
      expect(src).toContain("await runTargets(action.targets, action.mode === \"start\");");
      expect(src).not.toContain("orchestrator.runBatch(");
    });
  });

  it.each([
    ["一覧", list],
    ["縦バー", rail],
  ])("%s は useBatchRun を読み、対象を自分で組まない", (_name, src) => {
    expect(src).toMatch(/const \{ batch, batchView, runBatch(, gate, runTargets)? \} = useBatchRun\(\);/);
    expect(code(src)).not.toContain("batchEligible(");
    expect(code(src)).not.toContain("orchestrator.runBatch(batch");
  });
});

describe("batchRun: 縦バーのボタン", () => {
  const button = tagWith(rail, "data-rail-batch");

  it("押すと runBatch、押せないときは disabled", () => {
    expect(button).toContain('@click="runBatch"');
    expect(button).toContain(`:disabled="batch.mode === 'none'"`);
  });

  it("説明は一覧と同じ辞書の鍵（title と aria-label の両方）", () => {
    const label = '"$t(batchView.titleKey, batchView.titleParams ?? {})"';
    expect(button).toContain(`:title=${label}`);
    expect(button).toContain(`:aria-label=${label}`);
    expect(tagWith(list, 'data-tour="start"')).toContain(`:title=${label}`);
  });

  it("一覧へ戻す矢印の下、アイコンの並びの上に置く", () => {
    const toggleAt = rail.indexOf('<PaneToggle pane="left"');
    const buttonAt = rail.indexOf("data-rail-batch");
    const listAt = rail.indexOf("<ul");
    expect(toggleAt).toBeGreaterThan(-1);
    expect(toggleAt).toBeLessThan(buttonAt);
    expect(buttonAt).toBeLessThan(listAt);
  });

  it("案内の印は一覧の側の 1 つだけ（縦バーには付けない）", () => {
    expect(rail).not.toContain("data-tour=");
  });
});
