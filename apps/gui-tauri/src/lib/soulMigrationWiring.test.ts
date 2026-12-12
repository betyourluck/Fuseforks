/**
 * Soul.md への移行の案内（Spec 83 追補）の配線を**ソースの走査**で留める。型検査にも lint にも掛からない約束だけ:
 *
 * - 手順の辞書の鍵（`soulMigration.steps.${key}`）が 3 言語に在る（鍵を実行時に組むので `usedKeys.test.ts` の網に掛からない）
 * - 設定ダイアログの右の列が `relative` で、案内はエディタの後ろに置かれる（浮かせる先が無いとダイアログの外へ出る）
 * - ✕ はこの表示を閉じるだけで、どこにも保存しない（**旧 2 枚を消すまで毎回出る**）
 * - 有無はコアに訊く（IPC `list_legacy_soul_files` が登録されている）
 */
import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";
import ja from "../locales/ja.json";
import en from "../locales/en.json";
import zh from "../locales/zh-Hans.json";

const read = (path: string): string => readFileSync(new URL(path, import.meta.url), "utf8");
/** 行コメント・HTML コメント・ブロックコメントを落とす（走査はコメントも読むので、字面の約束はコードだけで見る）。 */
const code = (src: string): string =>
  src
    .replace(/<!--[\s\S]*?-->/g, "")
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/^\s*\/\/.*$/gm, "");

const card = code(read("../components/SoulMigrationCard.vue"));
const dialog = code(read("../components/AgentSettingsDialog.vue"));

function stepKeys(): string[] {
  const m = card.match(/STEP_KEYS = \[([^\]]*)\]/);
  expect(m).not.toBeNull();
  return [...m![1].matchAll(/"([^"]+)"/g)].map((x) => x[1]);
}

describe("移行の案内の辞書", () => {
  it("手順の鍵が 3 言語に在り、余りが無い", () => {
    const keys = stepKeys();
    expect(keys.length).toBe(4); // 走査が空振りしていないことの検定
    for (const dict of [ja, en, zh] as unknown as { soulMigration: { steps: Record<string, string> } }[]) {
      expect(Object.keys(dict.soulMigration.steps).sort()).toEqual([...keys].sort());
    }
  });
});

describe("設定ダイアログへの置き方", () => {
  it("右の列が relative で、案内はエディタの後ろに置かれる", () => {
    const column = dialog.match(/<div class="relative flex min-w-0 flex-1 flex-col">([\s\S]*?)<\/template>/);
    expect(column).not.toBeNull();
    const body = column![1];
    const editor = body.indexOf("<MarkdownEditor");
    const notice = body.indexOf("<SoulMigrationCard");
    expect(editor).toBeGreaterThanOrEqual(0);
    expect(notice).toBeGreaterThan(editor);
    expect(body).toMatch(/<SoulMigrationCard :agent-id="agentId" @open-folder="openFolder" \/>/);
  });
});

describe("閉じ方と有無の確かめ方", () => {
  it("✕ は表示を閉じるだけで、どこにも保存しない", () => {
    expect(card).toMatch(/data-soul-migration-close[\s\S]*?@click="dismissed = true"/);
    expect(card).not.toMatch(/localStorage|useUiSettings|ipc\.write|ipc\.set/);
  });

  it("有無はコアに訊き、ダイアログを開くたびに確かめ直す", () => {
    expect(card).toMatch(/ipc\.listLegacySoulFiles\(props\.agentId\)/);
    expect(card).toMatch(/watch\(\(\) => props\.agentId, refresh, \{ immediate: true \}\)/);
    expect(card).toMatch(/v-if="files\.length > 0 && !dismissed"/);
  });

  it("IPC が Tauri に登録されている", () => {
    const lib = read("../../src-tauri/src/lib.rs");
    expect(lib).toMatch(/commands::list_legacy_soul_files,/);
  });
});
