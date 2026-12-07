/**
 * サーヴァントを絆の地図へ落として絆を張る経路の配線（Spec 21 + 2026-12-07 の縦バー）を機械で留める。
 *
 * 入口は一覧のカード（`AgentList.vue`）と縦バーのアイコン（`AgentRail.vue`）の 2 つで、地図の上の
 * 見た目・落ちたノード・張る規則と応答は `composables/useKizunaDrop.ts` の 1 箇所。**2 つ目の実装が
 * 入口の側に生えると**、片方だけ判断役を受け側にし忘れる・片方だけ張れないときに無音になる。
 */
import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";
// @ts-expect-error 同上
import { fileURLToPath } from "node:url";

function read(rel: string): string {
  return readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8");
}

/** コメントを落とす（散文の語を実装と読み違えないため）。 */
function code(src: string): string {
  return src.replace(/\/\*[\s\S]*?\*\//g, "").replace(/<!--[\s\S]*?-->/g, "").replace(/^\s*\/\/.*$/gm, "");
}

const shared = read("../composables/useKizunaDrop.ts");
const list = read("../components/AgentList.vue");
const rail = read("../components/AgentRail.vue");
const css = code(read("../style.css"));

/** `start` から `end` の最初の出現まで。 */
function between(src: string, start: string, end: string): string {
  const at = src.indexOf(start);
  expect(at, start).toBeGreaterThan(-1);
  return src.slice(at, src.indexOf(end, at + start.length));
}

describe("kizunaDrop: 共有の部分（useKizunaDrop）", () => {
  it("落ちたノードは自前の属性で引く（描画ライブラリのクラス名に寄りかからない）", () => {
    const nodeAt = between(shared, "nodeAt(", "\n    },");
    expect(nodeAt).toContain('closest("[data-kizuna-node]")');
    expect(code(nodeAt)).not.toMatch(/v-ng|vue-flow/);
  });

  it("張る規則は tieAddition で、判断役を受け側にできる・張れなければパルス", () => {
    const tie = between(shared, "async tie(", "\n    },");
    expect(tie).toContain("tieAddition(state.agents, sourceId, targetId, state.judges.map((j) => j.id))");
    expect(tie).toContain('node.classList.add("kizuna-pulse")');
    expect(tie).toContain("orchestrator.setConnections(sourceId, next)");
  });
});

describe("kizunaDrop: 一覧のカード", () => {
  it("始まりと終わりで共有の begin / end、落ちた点は nodeAt、張るのは tie", () => {
    expect(between(list, "function onDragStart", "\n}")).toContain("kizunaDrop.begin()");
    const end = between(list, "async function onDragEnd", "\n}");
    expect(end).toContain("kizunaDrop.end()");
    expect(end).toContain("kizunaDrop.nodeAt(dropPoint(evt.originalEvent))");
    expect(end).toContain("kizunaDrop.tie(source.id, node)");
  });

  it("一覧に 2 つ目の実装を持たない", () => {
    const script = code(list.slice(0, list.indexOf("</script>")));
    expect(script).not.toContain("elementFromPoint");
    expect(script).not.toContain("tieAddition(");
    expect(script).not.toContain("kizuna-drop-target");
  });
});

describe("kizunaDrop: 縦バーのアイコン", () => {
  it("アイコンのボタンにポインタのイベントが繋がっている", () => {
    const button = between(rail, ":data-rail-agent", ">");
    expect(button).toContain('@pointerdown="onPointerDown($event, agent)"');
    expect(button).toContain('@pointermove="onPointerMove($event, agent)"');
    expect(button).toContain('@pointerup="onPointerUp"');
    expect(button).toContain('@pointercancel="onPointerCancel"');
    expect(button).toContain('@click="onClick(agent)"');
  });

  it("閾値を超えてからドラッグを始め、離したら共有の end → nodeAt → tie", () => {
    const move = between(rail, "function onPointerMove", "\n}");
    expect(move).toContain("passedDragThreshold(press, now)");
    expect(move).toContain("kizunaDrop.begin()");
    const up = between(rail, "async function onPointerUp", "\n}");
    expect(up).toContain("if (!dragging) return;");
    expect(up).toContain("kizunaDrop.end()");
    expect(up).toContain("kizunaDrop.nodeAt({ x: event.clientX, y: event.clientY })");
    expect(up).toContain("kizunaDrop.tie(agentId, node)");
    expect(between(rail, "function onPointerCancel", "\n}")).toContain("kizunaDrop.end()");
  });

  it("ドラッグで離した直後のクリックは選択に化けない（次に押したときに必ず下ろす）", () => {
    expect(between(rail, "async function onPointerUp", "\n}")).toContain("swallowClick = true;");
    expect(between(rail, "function onPointerDown", "\n}")).toMatch(/^[^\n]*\n\s*swallowClick = false;/);
    const click = between(rail, "function onClick", "\n}");
    expect(click.indexOf("swallowClick")).toBeLessThan(click.indexOf("orchestrator.select(agent.id)"));
  });

  it("影は body へ出し、離した点の判定に当たらない", () => {
    const tpl = rail.slice(rail.indexOf("<template>"));
    const ghost = between(tpl, "<Teleport", "</Teleport>");
    expect(ghost).toContain('to="body"');
    expect(between(ghost, "<div", ">")).toContain("pointer-events-none");
    // アイコンの画像は掴めない（掴めると WebView の画像のドラッグが始まり、ポインタのイベントが切れる）。
    const img = between(between(tpl, ":data-rail-agent", "</button>"), "<img", "/>");
    expect(img).toContain("pointer-events-none");
    expect(img).toContain('draggable="false"');
  });

  it("縦バーにも 2 つ目の実装を持たない", () => {
    const script = code(rail.slice(0, rail.indexOf("</script>")));
    expect(script).not.toContain("elementFromPoint");
    expect(script).not.toContain("tieAddition(");
  });
});

describe("kizunaDrop: copy カーソル", () => {
  it("規則は style.css に 1 つ（2 つの入口が共有する）", () => {
    expect(css).toMatch(/body\.kizuna-drop-target,\s*body\.kizuna-drop-target \* \{\s*cursor: copy !important;/);
    expect(code(list)).not.toMatch(/body\.kizuna-drop-target/);
  });
});
