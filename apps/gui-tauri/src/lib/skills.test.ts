import { describe, expect, it } from "vitest";

import type { SkillEntry } from "../types";

import {
  applySlash,
  catalogChars,
  findSlashTrigger,
  isValidSkillName,
  problemDisplay,
  rankSlash,
  slashCandidates,
  splitSlash,
  toggleSkill,
  unusableSelections,
  usableSkills,
} from "./skills";

function skill(name: string, description: string, manualOnly = false): SkillEntry {
  return {
    name,
    path: `C:/v/skills/${name}`,
    meta: { name, description, disableModelInvocation: manualOnly, ignoredKeys: [], bodyChars: 10 },
    problem: null,
  };
}

function broken(name: string): SkillEntry {
  return { name, path: `C:/v/skills/${name}`, meta: null, problem: { kind: "descriptionMissing" } };
}

const ENTRIES = [skill("pdf", "PDF を読む"), skill("deploy", "本番へ出す", true), broken("old")];

describe("名前の規則", () => {
  it("コアと同じ規則で通す・落とす", () => {
    expect(isValidSkillName("pdf-reader")).toBe(true);
    expect(isValidSkillName("a")).toBe(true);
    for (const bad of ["", "PDF", "-a", "a-", "a--b", "a b", "a_b", "日本", "x".repeat(65)]) {
      expect(isValidSkillName(bad), bad).toBe(false);
    }
  });
});

describe("選べるスキル", () => {
  it("検査に通ったものだけを名前の順に", () => {
    expect(usableSkills(ENTRIES).map((e) => e.name)).toEqual(["deploy", "pdf"]);
  });

  it("選んでいるのに使えない名前を拾う（消した・壊れた）", () => {
    expect(unusableSelections(["pdf", "old", "gone"], ENTRIES)).toEqual(["old", "gone"]);
  });

  it("切り替えは並びを保つ", () => {
    expect(toggleSkill(["a", "b"], "c", true)).toEqual(["a", "b", "c"]);
    expect(toggleSkill(["a", "b", "c"], "b", false)).toEqual(["a", "c"]);
    expect(toggleSkill(["a"], "a", true)).toEqual(["a"]);
  });

  it("目録の字数は目録に出るスキルだけを数える", () => {
    // `- pdf: PDF を読む` = 14 字 + 改行。deploy は disable-model-invocation なので数えない。
    expect(catalogChars(["pdf", "deploy", "old"], ENTRIES)).toBe(15);
    expect(catalogChars([], ENTRIES)).toBe(0);
  });

  it("説明の空白はコアと同じく 1 つへ畳んで数える", () => {
    const e = [skill("a", "x\n\n  y")];
    expect(catalogChars(["a"], e)).toBe([..."- a: x y"].length + 1);
  });

  it("検査の理由は辞書の鍵で返す", () => {
    expect(problemDisplay({ kind: "nameMismatch", name: "x", dir: "y" })).toEqual({
      key: "skills.problem.nameMismatch",
      params: { name: "x", dir: "y" },
    });
    expect(problemDisplay({ kind: "descriptionTooLong", chars: 2000 }).params).toEqual({
      chars: 2000,
      max: 1024,
    });
  });
});

describe("入力欄の /", () => {
  it("先頭の / だけで開き、空白で閉じる", () => {
    expect(findSlashTrigger("/pd", 3)).toEqual({ query: "pd" });
    expect(findSlashTrigger("/", 1)).toEqual({ query: "" });
    expect(findSlashTrigger("a /pd", 5)).toBeNull();
    expect(findSlashTrigger("/pdf 7203", 9)).toBeNull();
    expect(findSlashTrigger("/pdf", 0)).toBeNull();
  });

  it("候補は宛先が選んだ検査済みのスキル（/ でだけ使えるものも入る）", () => {
    const c = slashCandidates(["deploy", "old", "pdf", "pdf"], ENTRIES);
    expect(c.map((x) => [x.name, x.manualOnly])).toEqual([
      ["deploy", true],
      ["pdf", false],
    ]);
  });

  it("照合は名前と説明の両方", () => {
    const c = slashCandidates(["pdf", "deploy"], ENTRIES);
    expect(rankSlash(c, "de").map((x) => x.name)).toEqual(["deploy"]);
    expect(rankSlash(c, "本番").map((x) => x.name)).toEqual(["deploy"]);
    expect(rankSlash(c, "").map((x) => x.name)).toEqual(["deploy", "pdf"]);
    expect(rankSlash(c, "zzz")).toEqual([]);
  });

  it("確定すると /名前 と空白を置き、打ちかけの語を置き換える", () => {
    expect(applySlash("/pd", 3, "pdf")).toEqual({ text: "/pdf ", caret: 5 });
    expect(applySlash("/pd 7203.pdf", 3, "pdf")).toEqual({ text: "/pdf 7203.pdf", caret: 5 });
  });

  it("送るときは選んだ名前だけをスキルとして切り出す", () => {
    expect(splitSlash("/pdf 7203.pdf を開く", ["pdf"])).toEqual({
      skill: "pdf",
      content: "7203.pdf を開く",
    });
    expect(splitSlash("/pdf", ["pdf"])).toEqual({ skill: "pdf", content: "" });
    expect(splitSlash("/pdf\n複数行\nの引数", ["pdf"])?.content).toBe("複数行\nの引数");
  });

  it("選んでいない名前・パスはそのまま本文として送る", () => {
    expect(splitSlash("/usr/bin を見て", ["pdf"])).toBeNull();
    expect(splitSlash("/deploy", ["pdf"])).toBeNull();
    expect(splitSlash("pdf を読んで", ["pdf"])).toBeNull();
  });
});
