/**
 * スキルの付属ファイル（Spec 85）の画面の配線を**ソースの走査**で留める。型検査にも lint にも掛からない約束だけ:
 *
 * - 画面側の規則の定数（`lib/skillFiles.ts`）が Rust の定数と同じ
 * - IPC が受けるのはスキルの名前と相対パスだけ（絶対パスの口が無い）。旧い `read_skill_text` /
 *   `write_skill_text` がどこにも残っていない
 * - 開いている本文を捨てうる経路がすべて `mayLeave` を通る
 * - 「AI で作成」はルートの `SKILL.md` のときだけ、「名前を変える」「ごみ箱へ」はそれ以外のときだけ
 * - 応答は要求したときの（スキル, パス）と今の選択を照合してから採る
 * - 理由の辞書の鍵（実行時に組むので `usedKeys.test.ts` の網に掛からない）が 3 言語に在る
 */
import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";

import en from "../locales/en.json";
import ja from "../locales/ja.json";
import zh from "../locales/zh-Hans.json";

import {
  FILE_NAME_MAX_BYTES,
  FORBIDDEN_NAME_CHARS,
  MAX_PATH_PARTS,
  RESERVED_NAMES,
  SKILL_FILE_MAX_BYTES,
  SKILL_TOOL_MAX_CHARS,
  type PathProblem,
} from "./skillFiles";

const read = (path: string): string => readFileSync(new URL(path, import.meta.url), "utf8");
/** 行コメントと HTML コメントとブロックコメントを落とす（字面の約束はコードだけで見る）。 */
const code = (src: string): string =>
  src
    .replace(/<!--[\s\S]*?-->/g, "")
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/^\s*\/\/.*$/gm, "");

const CORE = "../../../../crates/fuseforks-core/src";
const rust = read(`${CORE}/skill_files.rs`);
const fsRust = read(`${CORE}/tools/fs.rs`);
const dialog = code(read("../components/SkillDialog.vue"));

/** `async function name(` から次の `\n}\n` まで。 */
function body(name: string): string {
  const start = dialog.indexOf(`async function ${name}(`);
  expect(start, name).toBeGreaterThanOrEqual(0);
  const end = dialog.indexOf("\n}\n", start);
  expect(end, name).toBeGreaterThan(start);
  return dialog.slice(start, end);
}

describe("規則の定数が Rust と同じ", () => {
  it("部品の上限・名前の上限", () => {
    expect(rust).toContain(`pub const MAX_PATH_PARTS: usize = ${MAX_PATH_PARTS};`);
    expect(rust).toContain(`pub const FILE_NAME_MAX_BYTES: usize = ${FILE_NAME_MAX_BYTES};`);
  });

  it("禁止文字", () => {
    const m = rust.match(/pub const FORBIDDEN_NAME_CHARS: \[char; (\d+)\] = \[([^\]]+)\];/);
    expect(m).not.toBeNull();
    const chars = [...(m?.[2] ?? "").matchAll(/'(.)'/g)].map((x) => x[1]);
    expect(chars.length).toBe(Number(m?.[1]));
    expect(chars).toEqual(FORBIDDEN_NAME_CHARS);
  });

  it("予約名", () => {
    const m = rust.match(/pub const RESERVED_NAMES: \[&str; (\d+)\] = \[([\s\S]*?)\];/);
    expect(m).not.toBeNull();
    const names = [...(m?.[2] ?? "").matchAll(/"([a-z0-9]+)"/g)].map((x) => x[1]);
    expect(names.length).toBe(Number(m?.[1]));
    expect(names).toEqual(RESERVED_NAMES);
  });

  it("skill ツールの 12,000 字と、開ける大きさ 2 MiB", () => {
    expect(SKILL_TOOL_MAX_CHARS).toBe(12_000);
    expect(fsRust).toContain("pub(crate) const MAX_OUTPUT_CHARS: usize = 12_000;");
    expect(SKILL_FILE_MAX_BYTES).toBe(2 * 1024 * 1024);
    expect(fsRust).toContain("pub(crate) const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;");
  });
});

describe("IPC", () => {
  const commands = read("../../src-tauri/src/commands.rs");
  const lib = read("../../src-tauri/src/lib.rs");
  const ipc = read("./ipc.ts");
  const names = ["list_skill_files", "read_skill_file", "write_skill_file", "create_skill_file", "rename_skill_file", "delete_skill_file"];

  it("6 本が登録されている", () => {
    for (const name of names) {
      expect(commands, name).toContain(`pub async fn ${name}(`);
      expect(lib, name).toContain(`commands::${name},`);
      expect(ipc, name).toContain(`"${name}"`);
    }
  });

  it("受けるのは文字列の名前と相対パス（と本文・読んだときの状態）だけ", () => {
    for (const name of names) {
      const start = commands.indexOf(`pub async fn ${name}(`);
      const signature = commands.slice(start, commands.indexOf(")", start));
      const args = [...signature.matchAll(/^\s*(\w+): ([^,\n]+),?$/gm)]
        .map((m) => `${m[1]}: ${m[2]}`)
        .filter((a) => !a.startsWith("state:"));
      for (const arg of args) {
        expect(
          /^(name|path|from|to|text): String$/.test(arg) ||
            arg === "expected: fuseforks_core::skill_files::SkillFileExpected",
          `${name} の引数 ${arg}`,
        ).toBe(true);
      }
      expect(signature).not.toContain("PathBuf");
      expect(signature).not.toContain("AppHandle");
    }
  });

  it("旧い 2 本の名前がどこにも残っていない", () => {
    const sources: Record<string, string> = {
      "commands.rs": commands,
      "lib.rs": lib,
      "ipc.ts": ipc,
      "SkillDialog.vue": read("../components/SkillDialog.vue"),
      "config_store.rs": read(`${CORE}/config_store.rs`),
      "settings.rs": read(`${CORE}/orchestrator/settings.rs`),
    };
    const old = /read_skill_text|write_skill_text|readSkillText|writeSkillText/;
    const left = Object.keys(sources).filter((file) => old.test(sources[file] ?? ""));
    expect(left).toEqual([]);
  });
});

describe("スキルのダイアログ", () => {
  it("本文を捨てうる経路はすべて mayLeave を通る", () => {
    for (const name of ["open", "openFile", "startCreate", "importFolder", "startPathForm", "close"]) {
      expect(body(name), name).toContain("await mayLeave()");
    }
  });

  it("スキルと開くファイルを切り替えるのは showSkill / loadFile だけ", () => {
    // `selected.value = ` と `openPath.value = ` の代入が、この 2 つと resetFile の外に無い。
    const outside = dialog
      .replace(body("showSkill"), "")
      .replace(body("loadFile"), "")
      .replace(/function resetFile\(\): void \{[\s\S]*?\n\}\n/, "");
    expect(outside).not.toMatch(/selected\.value = /);
    expect(outside).not.toMatch(/openPath\.value = /);
  });

  it("消えていた付属ファイルは空のエディタで開かず、知らせて SKILL.md へ戻る", () => {
    const load = body("loadFile");
    const gone = load.indexOf('if (content.kind === "absent" && !isRootSkillMd(path)) {');
    expect(gone).toBeGreaterThan(-1);
    expect(gone).toBeLessThan(load.indexOf("applyContent(content);"));
    expect(load).toContain('t("skills.files.gone", { path })');
    expect(body("onWindowFocus")).toContain('content.kind === "absent" && (opened.stamp === null || !isRootSkillMd(path))');
  });

  it("応答は要求したときの（スキル, パス）と照合してから採る", () => {
    expect(body("loadFile")).toContain('if (selected.value !== name || openPath.value !== path) return;\n    if (content.kind === "absent"');
    expect(body("refreshFiles")).toContain("if (selected.value === name) files.value = list;");
    expect(body("save")).toContain("if (selected.value !== name || openPath.value !== path) return;");
    expect(body("onWindowFocus")).toContain(
      "if (selected.value !== name || openPath.value !== path || dirty.value) return;",
    );
  });

  it("保存・改名・ごみ箱は、押した時点の値を控えてから待つ", () => {
    const save = body("save");
    expect(save.indexOf("const body = text.value;")).toBeLessThan(save.indexOf("await guard("));
    expect(save).toContain("await ipc.writeSkillFile(name, path, body, expected);");
    const submit = body("submitPath");
    expect(submit.indexOf("const to = form.value;")).toBeLessThan(submit.indexOf("await guard("));
    expect(body("trashFile")).toContain("await ipc.deleteSkillFile(name, path);");
  });

  it("上書きを送るのは、食い違いの確認のボタンだけ", () => {
    expect(dialog.match(/save\(true\)/g)).toHaveLength(1);
    const conflict = dialog.slice(dialog.indexOf("data-skill-conflict"));
    expect(conflict.indexOf('@click="save(true)"')).toBeGreaterThan(0);
    expect(body("save")).toContain("const expected = expectedOf(opened.stamp, overwrite);");
  });

  it("改名とごみ箱は、ルートの SKILL.md 以外のときだけ", () => {
    const guarded = dialog.slice(dialog.indexOf('<template v-if="openPath !== null && !isRoot">'));
    const block = guarded.slice(0, guarded.indexOf("</template>"));
    expect(block).toContain("data-skill-file-rename");
    expect(block).toContain("data-skill-file-trash");
    expect(dialog.match(/data-skill-file-(rename|trash)/g)).toHaveLength(2);
    // ボタンを出さないだけでなく、関数の側でも断る。
    expect(body("trashFile")).toContain("isRootSkillMd(path)");
    expect(body("startPathForm")).toContain('if (mode === "rename" && (openPath.value === null || isRoot.value)) return;');
  });

  it("読んだ本文は改行を揃えてから、読んだときの本文と編集中の本文の両方へ入れる", () => {
    expect(dialog).toContain("text.value = original.value = normalizeNewlines(content.text);");
  });

  it("窓が前面に戻ったとき、未保存の本文には触らない", () => {
    const focus = body("onWindowFocus");
    expect(focus).toContain("if (dirty.value || pathForm.value !== null || conflict.value !== null) return;");
    // 下書きのパネルを開いている間も触らない（読み直しがパネルを閉じてしまう）。
    expect(focus).toContain("creating.value || assistOpen.value) return;");
    expect(dialog).toContain('window.addEventListener("focus", onWindowFocus)');
    expect(dialog).toContain('window.removeEventListener("focus", onWindowFocus)');
  });
});

describe("辞書", () => {
  const problems: PathProblem[] = [
    "empty",
    "backslash",
    "slashes",
    "dots",
    "tooDeep",
    "nameLength",
    "nameChars",
    "nameSpaces",
    "nameDot",
    "reserved",
    "skillMd",
    "exists",
  ];

  it("パスの理由と食い違いの文が 3 言語に在る", () => {
    // 型の列挙とこの表が同じ長さであること（理由を足したら辞書も足す）。
    const union = read("./skillFiles.ts").match(/export type PathProblem =([\s\S]*?);/)?.[1] ?? "";
    expect([...union.matchAll(/"(\w+)"/g)].map((m) => m[1])).toEqual(problems);
    type Files = { pathProblem: Record<string, string>; conflict: Record<string, string> };
    for (const dict of [ja, en, zh] as unknown as { skills: { files: Files } }[]) {
      expect(Object.keys(dict.skills.files.pathProblem).sort()).toEqual([...problems].sort());
      expect(Object.keys(dict.skills.files.conflict).sort()).toEqual(
        ["appeared", "changed", "keep", "missing", "overwrite", "reload"].sort(),
      );
    }
  });
});
