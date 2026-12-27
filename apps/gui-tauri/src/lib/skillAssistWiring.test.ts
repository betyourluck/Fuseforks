/**
 * スキルの下書きパネル（Spec 89 P2）の配線を**ソースの走査**で留める。規則は `skillDraft.test.ts`。
 */
import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";
// @ts-expect-error 同上
import { fileURLToPath } from "node:url";

import en from "../locales/en.json";
import ja from "../locales/ja.json";
import zh from "../locales/zh-Hans.json";

const read = (rel: string): string => readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8");
const panel = read("../components/SkillAssistPanel.vue");
const dialog = read("../components/SkillDialog.vue");

/** `name` 関数の本体（次のトップレベルの閉じ括弧まで）。 */
function body(src: string, name: string): string {
  const at = src.search(new RegExp(`(async )?function ${name}\\(`));
  expect(at, name).toBeGreaterThan(-1);
  return src.slice(at, src.indexOf("\n}\n", at));
}

describe("SkillAssistPanel", () => {
  it("書き込みは既存の 3 本だけで、保存と取り消しの規則を通る", () => {
    expect(panel.match(/ipc\.\w+/g)!.filter((c) => /write|delete|create|rename|import/i.test(c)).sort()).toEqual([
      "ipc.deleteSkillFile",
      "ipc.writeSkillFile",
    ]);
    expect(body(panel, "save")).toContain("await saveDraft(files.value, selected.value, io)");
    expect(body(panel, "undoLast")).toContain("await undoSave(undo.value, io)");
    // 分けて保存しても、前の分を戻せる。
    expect(body(panel, "save")).toContain("undo.value = [...undo.value, ...report.undo];");
    // 食い違いを無視して書く口を持たない。
    expect(panel).not.toContain('"any"');
  });

  it("保存した分は集合から外す（残すと、次に頼んだとき食い違いになる）", () => {
    expect(body(panel, "save")).toContain("files.value = files.value.filter((f) => !done.includes(f.path));");
  });

  it("集合を毎回送り返し、appended は中身を読まない", () => {
    expect(body(panel, "send")).toContain("files: files.value,");
    expect(panel).toContain("history.value = [...history.value, ...reply.appended];");
    expect(panel).not.toMatch(/appended(\[|\.(map|find|filter))/);
  });

  it("書いている間は送る・保存する・選ぶを止め、中止だけを出す", () => {
    expect(panel).toContain("const idle = computed(() => !busy.value && !saving.value);");
    for (const gate of ["canSend", "canForce", "canSave"]) {
      expect(panel).toMatch(new RegExp(`const ${gate} = computed\\(\\(\\) => idle\\.value &&`));
    }
    expect(panel).toMatch(/v-if="busy"\s+class="[^"]*"\s+:disabled="cancelling"\s+data-skill-assist-cancel/);
  });

  it("外されたら、返りを捨てて走っている下書きを止める", () => {
    const hook = panel.slice(panel.indexOf("onBeforeUnmount(() => {"));
    expect(hook.slice(0, hook.indexOf("});"))).toMatch(/seq \+= 1;\s+if \(busy\.value\) void ipc\.cancelAssistDraft\(props\.skill\)/);
  });

  it("覆いは bg-scrim で、ダイアログの上・確認の下", () => {
    expect(panel).toContain("fixed inset-0 z-50 flex items-center justify-center bg-scrim");
  });
});

describe("SkillDialog", () => {
  it("どのファイルを開いていても出し、未保存の編集を先に片付ける", () => {
    expect(dialog).toMatch(/<button\s+class="[^"]*"\s+:disabled="busy"\s+data-assist-open\s+@click="openAssist"/);
    const open = body(dialog, "openAssist");
    expect(open.indexOf("if (!(await mayLeave())) return;")).toBeLessThan(open.indexOf("assistOpen.value = true;"));
    expect(open.indexOf("if (!(await mayLeave())) return;")).toBeGreaterThan(0);
  });

  it("閉じたら、開いているファイルを読み直す", () => {
    expect(body(dialog, "closeAssist")).toContain("await loadFile(name, openPath.value ?? ROOT_SKILL_MD)");
  });
});

describe("進み", () => {
  it("イベントは recordProgress を通って投影に入る", () => {
    expect(read("../composables/useOrchestrator.ts")).toMatch(
      /case "assistProgress":\s*state\.assistProgress = recordProgress\(state\.assistProgress, event\);\s*break;/,
    );
  });
});

describe("実行時に組み立てる辞書の鍵", () => {
  it("終わり方の文が、コアの列挙の全部ぶん 3 言語にある", () => {
    const rust = read("../../../../crates/fuseforks-core/src/assist_files.rs");
    const variants = /pub enum DraftEnd \{([\s\S]*?)\n\}/.exec(rust)![1]!.match(/^ {4}(\w+),/gm)!;
    const ends = variants.map((v) => v.trim().replace(",", "").toLowerCase()).filter((v) => v !== "checked");
    expect(ends).toHaveLength(3);
    for (const dict of [ja, en, zh]) expect(Object.keys(dict.skillAssist.end).sort()).toEqual([...ends].sort());
  });
});
