/**
 * ローカルのモデル（Spec 86 P2）の配線。どれも型検査に掛からない形で壊れる —
 * - 取得が「押したとき」以外から始まると、押していないのに外へ出る（`local_llm_contract` 3・15）
 * - 理由の辞書の鍵は実行時に組むので、欠けても通る。Rust の列挙と片方だけ増えても通る
 * - イベント名は Rust と TS の 2 か所の字面
 * - ローカルのテンプレートで接続先・プロトコル・鍵の欄が出ると、選んだ値が黙って捨てられる（コアが固定する）
 */
import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";

import { LOCAL_DOWNLOAD_EVENT } from "../composables/useLocalModels";
import en from "../locales/en.json";
import ja from "../locales/ja.json";
import zhHans from "../locales/zh-Hans.json";
import { DOWNLOAD_FAILURES, LOCAL_MODEL_REASONS, RECOMMENDED, START_REFUSALS } from "./localModels";

const read = (rel: string): string => readFileSync(new URL(rel, import.meta.url), "utf8");
/** コメントを落とす（説明文に名前を書くのは自由）。 */
const code = (source: string): string =>
  source
    .replace(/<!--[\s\S]*?-->/g, "")
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/^\s*\/\/.*$/gm, "");

const pane = code(read("../components/LocalModelsPane.vue"));
const dialog = code(read("../components/ModelTemplateDialog.vue"));
const app = code(read("../App.vue"));
const composable = code(read("../composables/useLocalModels.ts"));
const manage = read("../../../../crates/fuseforks-host/src/local_llm/manage.rs");
const coreLocal = read("../../../../crates/fuseforks-core/src/llm/local.rs");
const guiState = read("../../src-tauri/src/state.rs");
const guiCommands = read("../../src-tauri/src/commands.rs");
const hostBoot = read("../../../../crates/fuseforks-host/src/boot.rs");
const dicts = { ja, en, "zh-Hans": zhHans } as const;

/** Rust の `impl <型>` の中の `=> "綴り"` を集める。 */
function spellings(source: string, type: string): string[] {
  const start = source.indexOf(`impl ${type} {`);
  expect(start, `impl ${type}`).toBeGreaterThan(-1);
  const body = source.slice(start, source.indexOf("\n}\n", start));
  return [...body.matchAll(/=> "([a-z_]+)"/g)].map((m) => m[1]).sort();
}

describe("押したときだけ取りに行く", () => {
  it("取得を始める呼び出しは 1 か所で、そこへ来るのはボタンの click だけ", () => {
    expect(pane.match(/ipc\.startLocalDownload\(/g)?.length).toBe(1);
    // 定義・自由入力の関数・推奨のボタン・推論サーバーのボタン。
    expect(pane.match(/\bstart\(/g)?.length).toBe(4);
    expect(pane.match(/@click="start\(/g)?.length).toBe(2);
    expect(pane.match(/\bstartTyped\b/g)?.length, "定義と @click").toBe(2);
    expect(pane).toContain('@click="startTyped"');
    for (const other of [dialog, app, composable]) expect(other).not.toContain("startLocalDownload");
  });
  it("Rust の側で取得を始めるのは IPC の 1 か所だけ", () => {
    expect(hostBoot).not.toMatch(/local_models[^\n]*\.start\(/);
    expect(guiState).not.toContain(".start(");
    expect(guiCommands.match(/local_models\(&state\)\?\.start\(/g)?.length).toBe(1);
  });
});

describe("Rust と TS の字面", () => {
  it("止まった理由と、サーバーを使えない理由が同じ集合", () => {
    expect([...DOWNLOAD_FAILURES].sort()).toEqual(spellings(manage, "FailureReason"));
    expect([...LOCAL_MODEL_REASONS].sort()).toEqual(spellings(coreLocal, "LocalModelReason"));
  });
  it("イベント名が同じ", () => {
    expect(guiState).toContain(`LOCAL_DOWNLOAD_EVENT: &str = "${LOCAL_DOWNLOAD_EVENT}"`);
  });
});

describe("実行時に組む辞書の鍵", () => {
  for (const [locale, dict] of Object.entries(dicts)) {
    it(`${locale} に過不足なくある`, () => {
      expect(Object.keys(dict.localModels.failure).sort()).toEqual([...DOWNLOAD_FAILURES, "http_denied"].sort());
      expect(Object.keys(dict.localModels.start).sort()).toEqual([...START_REFUSALS].sort());
      expect(Object.keys(dict.errors.localModel).sort()).toEqual([...LOCAL_MODEL_REASONS].sort());
    });
  }
});

describe("画面", () => {
  it("速さの目安を出し、その数字は測った 3 点（Spec 86 の P0 実測記録）", () => {
    expect(pane).toContain("data-local-speed");
    expect(pane).toContain('$t("localModels.speed")');
    for (const dict of Object.values(dicts)) {
      for (const n of ["0.6B", "4,000", "24", "16,000", "5", "38,000", "22"]) {
        expect(dict.localModels.speed).toContain(n);
      }
    }
  });
  it("0.6B にだけ、会話には足りないと添える（Spec 86 P4 の実機）", () => {
    expect(RECOMMENDED.filter((r) => r.trialOnly).map((r) => r.label)).toEqual(["Qwen3 0.6B"]);
    expect(pane).toContain('v-if="r.trialOnly"');
    expect(pane).toContain('$t("localModels.trialOnly")');
  });

  it("ローカルのテンプレートでは接続先・プロトコル・鍵の欄を出さない", () => {
    const form = dialog.slice(dialog.indexOf("<template>"));
    for (const [what, field] of [
      ["接続先", 'v-model="draft.baseUrl"'],
      ["鍵", 'v-model="secretInput"'],
    ] as const) {
      const before = form.slice(0, form.indexOf(field));
      const openTag = before.lastIndexOf('<div v-if="!draft.localModel">');
      const label = before.lastIndexOf('<label v-if="!draft.localModel"');
      const anyLabel = before.lastIndexOf("<label ");
      expect(label, `${what}のラベル`).toBe(anyLabel);
      expect(openTag, `${what}の枠はラベルの直後`).toBeGreaterThan(label);
    }
    expect(form).toMatch(/<select\s+v-if="!draft\.localModel"\s+:value="draft\.provider"/);
    expect(form).toContain('<label v-if="!draft.localModel" class="text-ink-dim">{{ $t("modelTemplate.protocol") }}');
  });
  it("取得の進みは App が聴き、閉じる確認が読む", () => {
    expect(app).toContain("void listenLocalDownloads()");
    expect(app).toContain("unlistenLocalDownloads?.();");
    expect(app).toContain("downloading: downloading.value");
  });
});
