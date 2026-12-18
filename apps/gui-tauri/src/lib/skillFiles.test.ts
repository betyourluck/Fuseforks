import { describe, expect, it } from "vitest";

import {
  NEW_FILE_PREFIX,
  SKILL_TOOL_MAX_CHARS,
  charCount,
  exceedsToolLimit,
  expectedOf,
  fileRows,
  formatBytes,
  hasCarriageReturn,
  isRootSkillMd,
  languageOf,
  normalizeNewlines,
  pathProblem,
} from "./skillFiles";

const existing = ["SKILL.md", "references/records.md", "references/Vocab.md", "scripts/run.py"];

describe("isRootSkillMd", () => {
  it("ルートの SKILL.md を字句で決め、大文字小文字を区別しない", () => {
    expect(isRootSkillMd("SKILL.md")).toBe(true);
    expect(isRootSkillMd("skill.MD")).toBe(true);
    expect(isRootSkillMd("references/SKILL.md")).toBe(false);
    expect(isRootSkillMd("SKILL.md.bak")).toBe(false);
  });
});

describe("pathProblem", () => {
  it("規則に合う新しいパスは通す", () => {
    expect(pathProblem("references/definitions.md", existing)).toBeNull();
    expect(pathProblem("notes.txt", existing)).toBeNull();
    expect(pathProblem("a/b/c/d/e/f/g/h.md", existing)).toBeNull();
  });

  it("「ファイルを追加」の既定の値はそのままでは押せない", () => {
    expect(pathProblem(NEW_FILE_PREFIX, existing)).toBe("slashes");
  });

  it("字句の誤りを理由ごとに分ける", () => {
    expect(pathProblem("", existing)).toBe("empty");
    expect(pathProblem("references\\x.md", existing)).toBe("backslash");
    expect(pathProblem("/x.md", existing)).toBe("slashes");
    expect(pathProblem("a//x.md", existing)).toBe("slashes");
    expect(pathProblem("./x.md", existing)).toBe("dots");
    expect(pathProblem("a/../x.md", existing)).toBe("dots");
    expect(pathProblem("a/b/c/d/e/f/g/h/i.md", existing)).toBe("tooDeep");
  });

  it("名前の規則を理由ごとに分ける", () => {
    expect(pathProblem("a:b.md", existing)).toBe("nameChars");
    expect(pathProblem("what?.md", existing)).toBe("nameChars");
    expect(pathProblem("tab\there.md", existing)).toBe("nameChars");
    expect(pathProblem(" lead.md", existing)).toBe("nameSpaces");
    expect(pathProblem("trail.md ", existing)).toBe("nameSpaces");
    expect(pathProblem("dir /x.md", existing)).toBe("nameSpaces");
    expect(pathProblem("ends.", existing)).toBe("nameDot");
    expect(pathProblem("con.md", existing)).toBe("reserved");
    expect(pathProblem("LPT1", existing)).toBe("reserved");
    expect(pathProblem(`${"あ".repeat(86)}.md`, existing)).toBe("nameLength");
    expect(pathProblem(`${"あ".repeat(84)}.md`, existing)).toBeNull();
  });

  it("規則の外の名前でも、一覧にあるフォルダの中には作れる", () => {
    expect(pathProblem("con/x.md", ["con/readme.md"])).toBeNull();
    expect(pathProblem("con/x.md", [])).toBe("reserved");
  });

  it("大文字小文字だけ違う相手は「既にある」", () => {
    expect(pathProblem("references/records.md", existing)).toBe("exists");
    expect(pathProblem("references/vocab.md", existing)).toBe("exists");
    expect(pathProblem("References/new.md", existing)).toBe("exists");
    // 同じ名前のフォルダがある / 途中の部品がファイルに当たる。
    expect(pathProblem("references", existing)).toBe("exists");
    expect(pathProblem("scripts/run.py/x.md", existing)).toBe("exists");
  });

  it("SKILL.md の綴り違いは宛先にできず、無ければ SKILL.md は作れる", () => {
    expect(pathProblem("skill.md", [])).toBe("skillMd");
    expect(pathProblem("Skill.MD", existing)).toBe("skillMd");
    expect(pathProblem("SKILL.md", [])).toBeNull();
    expect(pathProblem("SKILL.md", existing)).toBe("exists");
  });
});

describe("fileRows", () => {
  it("コアの並びのまま、フォルダの部分を分ける", () => {
    const rows = fileRows({
      files: [
        { path: "SKILL.md", bytes: 10 },
        { path: "references/deep/x.md", bytes: 3 },
      ],
      skillMdMissing: false,
      truncated: false,
      skipped: 0,
    });
    expect(rows.map((r) => [r.dir, r.base, r.missing])).toEqual([
      ["", "SKILL.md", false],
      ["references/deep/", "x.md", false],
    ]);
  });

  it("ルートの SKILL.md が無ければ、無い印の行を先頭に足す", () => {
    const rows = fileRows({
      files: [{ path: "references/x.md", bytes: 3 }],
      skillMdMissing: true,
      truncated: false,
      skipped: 0,
    });
    expect(rows[0]).toEqual({ path: "SKILL.md", dir: "", base: "SKILL.md", bytes: null, missing: true });
    expect(rows).toHaveLength(2);
  });
});

describe("改行と字数", () => {
  it("CRLF と CR を LF に揃え、BOM と末尾の改行は変えない", () => {
    expect(normalizeNewlines("a\r\nb\r\n")).toBe("a\nb\n");
    expect(normalizeNewlines("a\rb")).toBe("a\nb");
    expect(normalizeNewlines("﻿a\nb\n\n")).toBe("﻿a\nb\n\n");
    expect(hasCarriageReturn("a\r\nb")).toBe(true);
    expect(hasCarriageReturn("a\nb")).toBe(false);
  });

  it("字数はコードポイントで数える", () => {
    expect(charCount("あいう")).toBe(3);
    expect(charCount("a😀b")).toBe(3);
    expect(exceedsToolLimit("あ".repeat(SKILL_TOOL_MAX_CHARS))).toBe(false);
    expect(exceedsToolLimit("あ".repeat(SKILL_TOOL_MAX_CHARS + 1))).toBe(true);
  });
});

describe("表示の補助", () => {
  it("拡張子からエディタの言語を決める", () => {
    expect(languageOf("SKILL.md")).toBe("markdown");
    expect(languageOf("references/Data.JSON")).toBe("json");
    expect(languageOf("scripts/run.py")).toBe("plain");
    expect(languageOf("Makefile")).toBe("plain");
  });

  it("大きさを単位つきで出す", () => {
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(2048)).toBe("2.0 KB");
    expect(formatBytes(3 * 1024 * 1024)).toBe("3.0 MB");
  });
});

describe("expectedOf", () => {
  it("指紋があればそれ、無いはずなら absent、上書きを選んだ後だけ any", () => {
    expect(expectedOf("abc", false)).toEqual({ kind: "stamp", stamp: "abc" });
    expect(expectedOf(null, false)).toEqual({ kind: "absent" });
    expect(expectedOf("abc", true)).toEqual({ kind: "any" });
    expect(expectedOf(null, true)).toEqual({ kind: "any" });
  });
});
