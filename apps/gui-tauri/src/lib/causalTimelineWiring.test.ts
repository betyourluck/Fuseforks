/**
 * 因果の図（Spec 80 P2）の配線を字面で留める。部品をマウントする土台が無いので、並べ方は
 * `causalTimeline.test.ts` の純関数、部品がその純関数を使っていることと、IPC と辞書の突き合わせはここで見る。
 *
 * - 「この依頼の流れ」は `causal_roots` に居る発話にだけ出す（全部の発話に出さない）
 * - 根の写しの取り直しは会話の切り替えと `turnRecorded`（ターンが記録されるたび）
 * - ダイアログは body へ出す（会話ペインの container query に閉じ込めない — Spec 79 P3）
 * - 位置は `layoutTimeline`、光らせる先は `highlighted` の純関数から（部品で座標を測らない）
 * - IPC の名前は Rust の `#[tauri::command]` と登録、渡り方の 9 値は Rust の `TurnVia` と一致
 * - 渡り方の辞書の鍵は 3 言語すべてにある（鍵を実行時に引くので、字面の網には掛からない）
 */
import { describe, expect, it } from "vitest";

import { VIA_LABEL_KEYS } from "./causalTimeline";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";
// @ts-expect-error 同上
import { fileURLToPath } from "node:url";

function source(path: string): string {
  return readFileSync(fileURLToPath(new URL(path, import.meta.url)), "utf8");
}

/** コメントを落とす（走査テストはコメントも読むので、注記の字面で当たらないように）。 */
function code(text: string): string {
  return text
    .replace(/<!--[\s\S]*?-->/g, "")
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/^\s*\/\/.*$/gm, "");
}

const panel = code(source("../components/ChatPanel.vue"));
const dialog = code(source("../components/CausalTimelineDialog.vue"));
const ipc = code(source("./ipc.ts"));
const commands = source("../../src-tauri/src/commands.rs");
const register = source("../../src-tauri/src/lib.rs");
const causalRs = source("../../../../crates/fuseforks-core/src/causal.rs");

function locale(lang: string): Record<string, unknown> {
  return JSON.parse(source(`../locales/${lang}.json`)) as Record<string, unknown>;
}

function lookup(tree: Record<string, unknown>, key: string): unknown {
  return key.split(".").reduce<unknown>((node, part) => (node as Record<string, unknown> | undefined)?.[part], tree);
}

describe("会話ペインの入口（Spec 80 D5）", () => {
  it("アイコンは図の根の発話にだけ出す", () => {
    const marker = panel.indexOf("data-causal-open");
    expect(marker).toBeGreaterThan(0);
    const button = panel.slice(panel.lastIndexOf("<button", marker), marker);
    expect(button).toContain('v-if="causalRootIds.has(entry.row.message.id)"');
  });

  it("根の写しは会話の切り替えと turnRecorded で取り直す", () => {
    const at = panel.indexOf("const causalRootIds");
    const watcher = panel.slice(at, at + 900);
    expect(watcher).toContain("state.currentSessionId");
    expect(watcher).toContain("state.turnRecordedTick");
    expect(watcher).toContain("orchestrator.causalRoots(");
  });

  it("ダイアログは開いているときだけ置く", () => {
    expect(panel).toMatch(/<CausalTimelineDialog\s+v-if="causalOpen"/);
  });
});

describe("図のダイアログ", () => {
  it("body へ出す", () => {
    expect(dialog).toContain('<Teleport to="body">');
  });

  it("位置と光らせる先は純関数から（座標を測らない）", () => {
    expect(dialog).toContain("layoutTimeline(");
    expect(dialog).toContain("highlighted(");
    expect(dialog).not.toContain("getBoundingClientRect");
  });

  it("開いている間は turnRecorded で取り直す", () => {
    expect(dialog).toContain("state.turnRecordedTick");
    expect(dialog).toContain("orchestrator.causalTimeline(");
  });
});

describe("IPC と Rust の突き合わせ", () => {
  it("コマンドの名前が Rust と一致し、登録されている", () => {
    for (const name of ["causal_roots", "causal_timeline"]) {
      expect(ipc).toContain(`"${name}"`);
      expect(commands).toContain(`pub async fn ${name}(`);
      expect(register).toContain(`commands::${name},`);
    }
  });

  it("渡り方の 9 値が Rust の TurnVia と一致する", () => {
    const labels = [...causalRs.matchAll(/Self::\w+ => "(\w+)",/g)].map((m) => m[1]);
    expect([...labels].sort()).toEqual(Object.keys(VIA_LABEL_KEYS).sort());
  });
});

describe("辞書", () => {
  it("渡り方の鍵が 3 言語すべてにある", () => {
    for (const lang of ["ja", "en", "zh-Hans"]) {
      const tree = locale(lang);
      for (const key of Object.values(VIA_LABEL_KEYS)) {
        expect(typeof lookup(tree, key), `${lang}: ${key}`).toBe("string");
      }
    }
  });
});
