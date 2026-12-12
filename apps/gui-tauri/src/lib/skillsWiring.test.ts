/**
 * スキル（Spec 83）の画面の配線を**ソースの走査**で留める。型検査にも lint にも掛からない約束だけ:
 *
 * - 検査に落ちた理由の辞書の鍵（`skills.problem.${kind}`）が、Rust の `SkillProblem` の全種別ぶん 3 言語に在る
 *   （鍵を実行時に組むので `usedKeys.test.ts` の網に掛からない）
 * - スキルのチェックはサーヴァントの設定と役職で**同じ部品**を使う（片方だけ使えない名前を落とす形を作らない）
 * - 取り込みは**パスを渡さない**（フォルダの選択は Rust 側で開く）
 * - 入力欄の「スキルを添えて送ります」の表示と送信が**同じ切り出し**（`splitSlash` と宛先の `skills`）を読む
 * - 個体の設定ファイルのタブに SKILL.md / Construct.md が戻っていない
 */
import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";

import en from "../locales/en.json";
import ja from "../locales/ja.json";
import zh from "../locales/zh-Hans.json";
import { CONFIG_FILE_LABELS } from "../types";

const read = (path: string): string => readFileSync(new URL(path, import.meta.url), "utf8");
/** 行コメントと HTML コメントを落とす（走査はコメントも読むので、字面の約束はコードだけで見る）。 */
const code = (src: string): string => src.replace(/<!--[\s\S]*?-->/g, "").replace(/^\s*\/\/.*$/gm, "");

/** Rust の `SkillProblem` の種別（serde の camelCase）。 */
function rustProblemKinds(): string[] {
  const src = read("../../../../crates/fuseforks-core/src/skills.rs");
  const start = src.indexOf("pub enum SkillProblem {");
  const body = src.slice(start, src.indexOf("\n}\n", start));
  const names = [...body.matchAll(/^ {4}([A-Z][A-Za-z]+)\b/gm)].map((m) => m[1]);
  return names.map((n) => n[0].toLowerCase() + n.slice(1));
}

describe("検査の理由の辞書", () => {
  it("Rust の SkillProblem の全種別が 3 言語に在る", () => {
    const kinds = rustProblemKinds();
    // 走査が空振りしていないことの検定。
    expect(kinds.length).toBe(10);
    for (const dict of [ja, en, zh] as unknown as { skills: { problem: Record<string, string> } }[]) {
      expect(Object.keys(dict.skills.problem).sort()).toEqual([...kinds].sort());
    }
  });
});

describe("スキルのチェック", () => {
  it("設定ダイアログと役職ダイアログが同じ部品を使う", () => {
    expect(code(read("../components/AgentSettingsDialog.vue"))).toContain('<SkillChecklist v-model="draft.skills" />');
    expect(code(read("../components/RoleDialog.vue"))).toContain('<SkillChecklist v-model="roleSkills" />');
  });

  it("設定の dirty にスキルが入っている（スキルだけを変えても保存できる）", () => {
    expect(read("../components/AgentSettingsDialog.vue")).toContain(
      "current.skills.join() !== source.skills.join()",
    );
  });

  it("投影からの組み立てがスキルを写す（写さないと保存のたびに空へ戻る）", () => {
    expect(read("./agentSpec.ts")).toContain("skills: [...snapshot.skills],");
  });
});

describe("スキルのダイアログ", () => {
  it("取り込みはパスを渡さない（フォルダの選択は Rust 側）", () => {
    expect(read("./ipc.ts")).toContain('export const importSkill = () => call<string | null>("import_skill");');
    expect(code(read("../components/SkillDialog.vue"))).toContain("await ipc.importSkill();");
    expect(read("../../src-tauri/src/commands.rs")).toMatch(
      /pub async fn import_skill\(app: tauri::AppHandle, state: State<'_, AppState>\)/,
    );
  });

  it("タイトルバーの役職の右に入口があり、App が開く", () => {
    const bar = code(read("../components/TitleBar.vue"));
    expect(bar.indexOf("emit('open-skills')")).toBeGreaterThan(bar.indexOf("emit('open-roles')"));
    expect(read("../App.vue")).toContain('<SkillDialog v-if="skillsOpen" @close="skillsOpen = false" />');
  });
});

describe("入力欄の /", () => {
  const input = code(read("../components/ChatInput.vue"));

  it("表示と送信が同じ切り出しを読む", () => {
    expect(input).toContain("splitSlash(text.value, targetSkills.value)");
    expect(input).toContain("const invoked = splitSlash(failed.text, targetSkills.value);");
    // 候補も宛先が選んだスキルから組む。
    expect(input).toContain("slashCandidates(targetSkills.value, orchestrator.state.skills)");
  });

  it("下書きを戻すときは /名前 を含む元の文面へ戻す", () => {
    // 送る本文は切り出した残りだが、`failed` に控えるのは元の文面（restoreDraft が読む）。
    expect(input).toContain("const failed = { text: text.value, attachments: attachments.value, quotes: quotes.value };");
  });
});

describe("個体の設定ファイル", () => {
  it("タブは Soul / Memory / mcp / run の 4 つ（SKILL.md と Construct.md は撤去）", () => {
    expect(Object.values(CONFIG_FILE_LABELS)).toEqual(["Soul.md", "Memory.md", "mcp.json", "run.json"]);
  });
});
