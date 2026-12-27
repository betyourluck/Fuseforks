/**
 * スキルを複数ファイルで下書きする画面（Spec 89 P2）の規則。描くのは `SkillAssistPanel.vue`。
 *
 * - 行の差分（ディスクの今の中身 ↔ 下書き）
 * - どのファイルを選んでおくか
 * - 保存の順と、食い違ったときの扱い・元に戻す（IPC は引数で受ける）
 * - 進みの記録
 */
import type { DraftFile, SkillFileContent, SkillFileExpected, SkillFileWriteOutcome } from "../types";
import { ROOT_SKILL_MD, expectedOf, isRootSkillMd, normalizeNewlines } from "./skillFiles";

// ---- 差分 ----

export type DiffRow =
  | { kind: "same" | "add" | "remove"; text: string }
  /** 変わらない行をたたんだ所。 */
  | { kind: "gap"; count: number };

/** 変わった行の前後に残す行数。 */
export const DIFF_CONTEXT = 3;
/** 行の組み合わせがこれを超えたら、対応を探さずに「全部消して全部足す」にする（画面を固めない）。 */
const MAX_DIFF_CELLS = 4_000_000;

function splitLines(text: string): string[] {
  const body = normalizeNewlines(text);
  if (body === "") return [];
  return (body.endsWith("\n") ? body.slice(0, -1) : body).split("\n");
}

/** 行の差分。変わらない行は前後 {@link DIFF_CONTEXT} 行だけ残してたたむ。差が無ければ空。 */
export function diffRows(before: string, after: string): DiffRow[] {
  const a = splitLines(before);
  const b = splitLines(after);
  let head = 0;
  while (head < a.length && head < b.length && a[head] === b[head]) head += 1;
  let tail = 0;
  while (tail < a.length - head && tail < b.length - head && a[a.length - 1 - tail] === b[b.length - 1 - tail]) tail += 1;

  const rows: { kind: "same" | "add" | "remove"; text: string }[] = a
    .slice(0, head)
    .map((text) => ({ kind: "same", text }));
  rows.push(...diffMiddle(a.slice(head, a.length - tail), b.slice(head, b.length - tail)));
  rows.push(...a.slice(a.length - tail).map((text) => ({ kind: "same" as const, text })));
  return fold(rows);
}

/** 前後の同じ行を除いた真ん中。最長共通部分列で対応を取る。 */
function diffMiddle(a: string[], b: string[]): { kind: "same" | "add" | "remove"; text: string }[] {
  const n = a.length;
  const m = b.length;
  if (n * m > MAX_DIFF_CELLS) {
    return [
      ...a.map((text) => ({ kind: "remove" as const, text })),
      ...b.map((text) => ({ kind: "add" as const, text })),
    ];
  }
  const width = m + 1;
  const table = new Uint32Array((n + 1) * width);
  for (let i = n - 1; i >= 0; i -= 1) {
    for (let j = m - 1; j >= 0; j -= 1) {
      table[i * width + j] =
        a[i] === b[j]
          ? table[(i + 1) * width + j + 1]! + 1
          : Math.max(table[(i + 1) * width + j]!, table[i * width + j + 1]!);
    }
  }
  const out: { kind: "same" | "add" | "remove"; text: string }[] = [];
  let i = 0;
  let j = 0;
  while (i < n || j < m) {
    if (i < n && j < m && a[i] === b[j]) {
      out.push({ kind: "same", text: a[i]! });
      i += 1;
      j += 1;
    } else if (i < n && (j >= m || table[(i + 1) * width + j]! >= table[i * width + j + 1]!)) {
      out.push({ kind: "remove", text: a[i]! });
      i += 1;
    } else {
      out.push({ kind: "add", text: b[j]! });
      j += 1;
    }
  }
  return out;
}

function fold(rows: { kind: "same" | "add" | "remove"; text: string }[]): DiffRow[] {
  const keep = new Array<boolean>(rows.length).fill(false);
  rows.forEach((row, at) => {
    if (row.kind === "same") return;
    for (let k = Math.max(0, at - DIFF_CONTEXT); k <= Math.min(rows.length - 1, at + DIFF_CONTEXT); k += 1) keep[k] = true;
  });
  if (!keep.includes(true)) return [];
  const out: DiffRow[] = [];
  let hidden = 0;
  rows.forEach((row, at) => {
    if (!keep[at]) {
      hidden += 1;
      return;
    }
    if (hidden > 0) out.push({ kind: "gap", count: hidden });
    hidden = 0;
    out.push(row);
  });
  if (hidden > 0) out.push({ kind: "gap", count: hidden });
  return out;
}

// ---- 集合と選択 ----

/** 並べる順（`SKILL.md` が先頭、残りはパスの順）。 */
export function displayOrder(files: readonly DraftFile[]): DraftFile[] {
  return [...files].sort((x, y) => {
    const rank = Number(!isRootSkillMd(x.path)) - Number(!isRootSkillMd(y.path));
    return rank !== 0 ? rank : x.path < y.path ? -1 : 1;
  });
}

/** 今回書かれた（中身が変わったか、新しく入った）ファイルのパス。 */
export function writtenPaths(before: readonly DraftFile[], after: readonly DraftFile[]): string[] {
  const old = new Map(before.map((f) => [f.path, f.content]));
  return after.filter((f) => old.get(f.path) !== f.content).map((f) => f.path);
}

/** 選択。今回書かれたものは選び、前に外した変わらないものは外したままにする。 */
export function nextSelection(
  before: readonly DraftFile[],
  selected: ReadonlySet<string>,
  after: readonly DraftFile[],
): Set<string> {
  const written = new Set(writtenPaths(before, after));
  return new Set(after.map((f) => f.path).filter((p) => written.has(p) || selected.has(p)));
}

/**
 * 選んだ `SKILL.md` が名前を出しているのに、選んでいない**新しい**ファイル。保存すると、無いファイルを
 * 指す `SKILL.md` ができる（止めはしない — 分けて保存したいことがある）。
 */
export function leftBehind(files: readonly DraftFile[], selected: ReadonlySet<string>): string[] {
  const root = files.find((f) => isRootSkillMd(f.path) && selected.has(f.path));
  if (!root) return [];
  return files
    .filter((f) => f.base === null && !selected.has(f.path) && root.content.includes(f.path))
    .map((f) => f.path);
}

/** 下書きを書いた後に、ディスクの中身が変わっているか（保存すると断られる）。 */
export function isStale(file: DraftFile, disk: SkillFileContent | undefined): boolean {
  if (disk === undefined) return false;
  if (file.base === null) return disk.kind !== "absent";
  return disk.kind !== "text" || disk.stamp !== file.base;
}

/** いまのディスクの中身を元に付け替える（利用者が差分を見直したうえで保存できるようにする）。 */
export function rebase(file: DraftFile, disk: SkillFileContent): DraftFile | null {
  if (disk.kind === "text") return { ...file, base: disk.stamp };
  if (disk.kind === "absent") return { ...file, base: null };
  return null;
}

// ---- 保存と取り消し ----

/** 保存に要る IPC（既存の 3 本。新しい書き込み経路は作らない）。 */
export interface DraftIo {
  read(path: string): Promise<SkillFileContent>;
  write(path: string, text: string, expected: SkillFileExpected): Promise<SkillFileWriteOutcome>;
  trash(path: string): Promise<void>;
}

export type SaveResult =
  | { kind: "saved" }
  | { kind: "conflict"; now: "changed" | "missing" | "appeared" }
  | { kind: "failed"; error: unknown }
  /** 付属ファイルが保存できなかったので、`SKILL.md` は書かなかった。 */
  | { kind: "held" };

/** 保存した 1 件（元に戻すための材料）。 */
export interface UndoEntry {
  file: DraftFile;
  /** 保存する前の本文。新しいファイルなら `null`。 */
  before: string | null;
  /** 保存した中身の指紋。 */
  stamp: string;
}

export interface SaveReport {
  results: Map<string, SaveResult>;
  undo: UndoEntry[];
}

/**
 * 選んだファイルを保存する。**付属ファイル → `SKILL.md` の順**で、付属が 1 つでも書けなければ `SKILL.md` は
 * 書かない（無いファイルを指す `SKILL.md` を残さない）。指紋が食い違うファイルは書かれない。
 */
export async function saveDraft(
  files: readonly DraftFile[],
  selected: ReadonlySet<string>,
  io: DraftIo,
): Promise<SaveReport> {
  const chosen = displayOrder(files.filter((f) => selected.has(f.path)));
  const order = [...chosen.filter((f) => !isRootSkillMd(f.path)), ...chosen.filter((f) => isRootSkillMd(f.path))];
  const results = new Map<string, SaveResult>();
  const undo: UndoEntry[] = [];
  let missed = false;
  for (const file of order) {
    if (isRootSkillMd(file.path) && missed) {
      results.set(file.path, { kind: "held" });
      continue;
    }
    try {
      // 元に戻すための本文。食い違いの判定はコアが書く直前にもう一度する。
      const disk = await io.read(file.path);
      const outcome = await io.write(file.path, normalizeNewlines(file.content), expectedOf(file.base, false));
      if (outcome.kind === "saved") {
        undo.push({ file, before: disk.kind === "text" ? disk.text : null, stamp: outcome.stamp });
        results.set(file.path, { kind: "saved" });
        continue;
      }
      results.set(file.path, { kind: "conflict", now: outcome.now });
    } catch (error) {
      results.set(file.path, { kind: "failed", error });
    }
    missed = true;
  }
  return { results, undo };
}

/**
 * 直前の保存を元に戻す（逆の順 = `SKILL.md` から）。**保存した後に変わったファイルには触らない。**
 * 戻した分は下書きとして返す（もう一度保存できる）。`left` は戻せなかったパス。
 */
export async function undoSave(
  undo: readonly UndoEntry[],
  io: DraftIo,
): Promise<{ restored: DraftFile[]; left: string[] }> {
  const restored: DraftFile[] = [];
  const left: string[] = [];
  for (const { file, before, stamp } of [...undo].reverse()) {
    try {
      if (before !== null) {
        const outcome = await io.write(file.path, before, { kind: "stamp", stamp });
        if (outcome.kind === "saved") restored.push({ ...file, base: outcome.stamp });
        else left.push(file.path);
        continue;
      }
      const disk = await io.read(file.path);
      if (disk.kind !== "text" || disk.stamp !== stamp || file.path === ROOT_SKILL_MD) {
        left.push(file.path);
        continue;
      }
      await io.trash(file.path);
      restored.push({ ...file, base: null });
    } catch {
      left.push(file.path);
    }
  }
  return { restored, left };
}

// ---- 進み ----

/** 走っている下書きの進み（イベント `assistProgress` から）。 */
export interface SkillDraftProgress {
  skill: string;
  round: number;
  /** この依頼で書けたファイル（書いた順）。 */
  written: string[];
}

export function recordProgress(
  previous: SkillDraftProgress | null,
  event: { skill: string; round: number; path: string | null },
): SkillDraftProgress {
  // 1 回目の呼び出しの始まり（パスなし）で数え直す。
  const fresh = previous?.skill !== event.skill || (event.round === 1 && event.path === null);
  const written = fresh ? [] : previous!.written;
  return {
    skill: event.skill,
    round: event.round,
    written: event.path === null || written.includes(event.path) ? written : [...written, event.path],
  };
}
