import { describe, expect, it } from "vitest";

import type { DraftFile, SkillFileContent, SkillFileExpected } from "../types";
import {
  type DraftIo,
  diffRows,
  displayOrder,
  isStale,
  leftBehind,
  nextSelection,
  rebase,
  recordProgress,
  saveDraft,
  undoSave,
  writtenPaths,
} from "./skillDraft";

const file = (path: string, content: string, base: string | null = null): DraftFile => ({ path, content, base });

/** メモリの上のフォルダ。指紋は中身そのもの（`#` を付ける）。 */
function folder(initial: Record<string, string>) {
  const disk = new Map(Object.entries(initial));
  const calls: string[] = [];
  const stamp = (text: string) => `#${text}`;
  const io: DraftIo = {
    async read(path): Promise<SkillFileContent> {
      const text = disk.get(path);
      return text === undefined ? { kind: "absent" } : { kind: "text", text, stamp: stamp(text) };
    },
    async write(path, text, expected: SkillFileExpected) {
      calls.push(`write ${path}`);
      if (path.includes("denied")) throw new Error("denied");
      const now = disk.get(path);
      if (expected.kind === "absent" && now !== undefined) return { kind: "conflict", now: "appeared" };
      if (expected.kind === "stamp" && now === undefined) return { kind: "conflict", now: "missing" };
      if (expected.kind === "stamp" && stamp(now!) !== expected.stamp) return { kind: "conflict", now: "changed" };
      disk.set(path, text);
      return { kind: "saved", stamp: stamp(text) };
    },
    async trash(path) {
      calls.push(`trash ${path}`);
      disk.delete(path);
    },
  };
  return { disk, calls, io };
}

describe("diffRows", () => {
  it("変わった行だけを、前後 3 行をつけて出し、残りをたたむ", () => {
    const before = ["1", "2", "3", "4", "5", "x", "7", "8", "9", "10", "11"].join("\n");
    expect(diffRows(before, before.replace("x", "y"))).toEqual([
      { kind: "gap", count: 2 },
      { kind: "same", text: "3" },
      { kind: "same", text: "4" },
      { kind: "same", text: "5" },
      { kind: "remove", text: "x" },
      { kind: "add", text: "y" },
      { kind: "same", text: "7" },
      { kind: "same", text: "8" },
      { kind: "same", text: "9" },
      { kind: "gap", count: 2 },
    ]);
  });

  it("途中に足した行だけが足した行になる", () => {
    expect(diffRows("a\nb\nc\n", "a\nb\nnew\nc\n").filter((r) => r.kind !== "same")).toEqual([{ kind: "add", text: "new" }]);
  });

  it("新しいファイルは全部足した行、改行の種類だけの違いは差にしない", () => {
    expect(diffRows("", "a\nb\n")).toEqual([
      { kind: "add", text: "a" },
      { kind: "add", text: "b" },
    ]);
    expect(diffRows("a\r\nb\r\n", "a\nb\n")).toEqual([]);
  });

  it("差分から前と後の本文を組み直せる", () => {
    const before = "p\nq\nr\nq\ns".split("\n");
    const after = "q\nr\nt\ns\nq".split("\n");
    const rows = diffRows(before.join("\n"), after.join("\n"));
    const pick = (kind: string) => rows.flatMap((r) => (r.kind === "same" || r.kind === kind ? [(r as { text: string }).text] : []));
    expect(pick("remove")).toEqual(before);
    expect(pick("add")).toEqual(after);
  });

  it("行の組み合わせが多すぎても、全部消して全部足す形で返す", () => {
    const lines = (tag: string) => Array.from({ length: 2_100 }, (_, i) => `${tag}${i}`).join("\n");
    const rows = diffRows(lines("a"), lines("b"));
    expect(rows).toHaveLength(4_200);
    expect(rows[0]).toEqual({ kind: "remove", text: "a0" });
  });
});

describe("集合と選択", () => {
  it("SKILL.md が先頭", () => {
    expect(displayOrder([file("assets/a.md", ""), file("SKILL.md", ""), file("A.md", "")]).map((f) => f.path)).toEqual([
      "SKILL.md",
      "A.md",
      "assets/a.md",
    ]);
  });

  it("今回書かれたものは選び、前に外したものは変わるまで外したまま", () => {
    const before = [file("SKILL.md", "1"), file("a.md", "1"), file("b.md", "1")];
    const after = [file("SKILL.md", "1"), file("a.md", "2"), file("b.md", "1"), file("c.md", "1")];
    expect(writtenPaths(before, after)).toEqual(["a.md", "c.md"]);
    expect([...nextSelection(before, new Set(["SKILL.md"]), after)]).toEqual(["SKILL.md", "a.md", "c.md"]);
  });

  it("選んだ SKILL.md が指す、選んでいない新しいファイルを名指しする", () => {
    const files = [file("SKILL.md", "references/new.md と references/old.md", "#s"), file("references/new.md", ""), file("references/old.md", "", "#o")];
    expect(leftBehind(files, new Set(["SKILL.md"]))).toEqual(["references/new.md"]);
    expect(leftBehind(files, new Set(["references/old.md"]))).toEqual([]);
  });

  it("書いた後にディスクが変わったかは、指紋で決める", () => {
    const disk: SkillFileContent = { kind: "text", text: "x", stamp: "#x" };
    expect(isStale(file("a", "", "#x"), disk)).toBe(false);
    expect(isStale(file("a", "", "#w"), disk)).toBe(true);
    expect(isStale(file("a", ""), disk)).toBe(true);
    expect(isStale(file("a", ""), { kind: "absent" })).toBe(false);
    expect(isStale(file("a", "", "#x"), { kind: "absent" })).toBe(true);
    expect(rebase(file("a", "new", "#w"), disk)).toEqual(file("a", "new", "#x"));
    expect(rebase(file("a", "new", "#w"), { kind: "notText" })).toBeNull();
  });
});

describe("saveDraft", () => {
  it("選んだものだけを、付属 → SKILL.md の順で書く", async () => {
    const f = folder({ "SKILL.md": "old" });
    const files = [file("SKILL.md", "new", "#old"), file("references/a.md", "A"), file("references/b.md", "B")];
    const report = await saveDraft(files, new Set(["SKILL.md", "references/a.md"]), f.io);
    expect(f.calls).toEqual(["write references/a.md", "write SKILL.md"]);
    expect([...f.disk]).toEqual([["SKILL.md", "new"], ["references/a.md", "A"]]);
    expect(report.undo.map((u) => [u.file.path, u.before])).toEqual([["references/a.md", null], ["SKILL.md", "old"]]);
  });

  it("食い違った付属は書かず、SKILL.md も止める。ほかの付属は書く", async () => {
    const f = folder({ "SKILL.md": "old", "references/a.md": "外で変えた" });
    const files = [file("SKILL.md", "new", "#old"), file("references/a.md", "A", "#元"), file("references/b.md", "B")];
    const { results } = await saveDraft(files, new Set(files.map((x) => x.path)), f.io);
    expect(results.get("references/a.md")).toEqual({ kind: "conflict", now: "changed" });
    expect(results.get("references/b.md")).toEqual({ kind: "saved" });
    expect(results.get("SKILL.md")).toEqual({ kind: "held" });
    expect(f.disk.get("references/a.md")).toBe("外で変えた");
    expect(f.disk.get("SKILL.md")).toBe("old");
  });

  it("書き込みの失敗も 1 件の結果にし、残りを続ける", async () => {
    const f = folder({});
    const { results } = await saveDraft([file("denied.md", "x"), file("ok.md", "y")], new Set(["denied.md", "ok.md"]), f.io);
    expect(results.get("denied.md")?.kind).toBe("failed");
    expect(results.get("ok.md")).toEqual({ kind: "saved" });
  });
});

describe("undoSave", () => {
  it("変更は前の本文へ、新しいものはごみ箱へ。戻した分は下書きに返る", async () => {
    const f = folder({ "SKILL.md": "old\r\n" });
    const files = [file("SKILL.md", "new", "#old\r\n"), file("a.md", "A")];
    const { undo } = await saveDraft(files, new Set(["SKILL.md", "a.md"]), f.io);
    const { restored, left } = await undoSave(undo, f.io);
    expect([...f.disk]).toEqual([["SKILL.md", "old\r\n"]]);
    expect(left).toEqual([]);
    expect(restored).toEqual([file("SKILL.md", "new", "#old\r\n"), file("a.md", "A")]);
  });

  it("保存した後に変わったファイルには触らない", async () => {
    const f = folder({ "SKILL.md": "old" });
    const { undo } = await saveDraft([file("SKILL.md", "new", "#old"), file("a.md", "A")], new Set(["SKILL.md", "a.md"]), f.io);
    f.disk.set("SKILL.md", "人が直した");
    f.disk.set("a.md", "人が直した");
    const { restored, left } = await undoSave(undo, f.io);
    expect(restored).toEqual([]);
    expect(left).toEqual(["SKILL.md", "a.md"]);
    expect(f.disk.get("a.md")).toBe("人が直した");
  });
});

describe("recordProgress", () => {
  it("書けた順にためて、次の依頼の始まりで数え直す", () => {
    let p = recordProgress(null, { skill: "log", round: 1, path: null });
    p = recordProgress(p, { skill: "log", round: 1, path: "a.md" });
    p = recordProgress(p, { skill: "log", round: 2, path: null });
    p = recordProgress(p, { skill: "log", round: 2, path: "SKILL.md" });
    p = recordProgress(p, { skill: "log", round: 2, path: "a.md" });
    expect(p).toEqual({ skill: "log", round: 2, written: ["a.md", "SKILL.md"] });
    expect(recordProgress(p, { skill: "log", round: 1, path: null }).written).toEqual([]);
    expect(recordProgress(p, { skill: "other", round: 1, path: null })).toEqual({ skill: "other", round: 1, written: [] });
  });
});
