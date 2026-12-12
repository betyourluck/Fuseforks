/**
 * スキル（Spec 83）の画面側の規則 — 選べるスキル・チェックの切り替え・入力欄の `/` の検出と送信時の切り出し。
 *
 * **純関数だけを置く。** IPC も DOM も知らない（`lib/pathComplete.ts` / `lib/quoteRef.ts` と同じ形）。
 * 検査（名前の規則・前付け）は**コアが持つ**。ここは `SkillEntry` の `meta` / `problem` を読むだけで、
 * 同じ検査を 2 箇所に書かない。本文も送らない — `/名前` で送るのは名前だけで、本文はコアが読む。
 */
import type { SkillEntry, SkillProblem } from "../types";

import { MAX_SUGGESTIONS } from "./pathComplete";

/** 説明の上限（`skills::DESCRIPTION_MAX_CHARS`。新規作成のフォームの表示に使う。検査はコア）。 */
export const DESCRIPTION_MAX_CHARS = 1024;

/**
 * 名前の規則（`skills::is_valid_name` と同じ）。**新規作成のボタンを押せるかの表示にだけ使う** —
 * 判定するのはコアで、ここが通してもコアが拒めば理由が出る。1〜64 字・ASCII の小文字英字と数字と
 * ハイフン・先頭と末尾のハイフンと `--` は不可。
 */
export function isValidSkillName(name: string): boolean {
  return (
    name.length >= 1 &&
    name.length <= 64 &&
    /^[a-z0-9-]+$/.test(name) &&
    !name.startsWith("-") &&
    !name.endsWith("-") &&
    !name.includes("--")
  );
}

/** 検査に通ったスキル（名前の順）。設定と役職のチェックに並べるのはこれ。 */
export function usableSkills(entries: readonly SkillEntry[]): SkillEntry[] {
  return entries.filter((e) => e.meta !== null).sort((a, b) => a.name.localeCompare(b.name));
}

/**
 * 選んでいるのに使えない名前（消したスキル・検査に落ちたスキル）。**個体には残す**ので
 * （`skills_contract` 4 — 作り直せば戻る）、チェックの一覧の下に「効いていない」として並べ、外せるようにする。
 */
export function unusableSelections(
  selected: readonly string[],
  entries: readonly SkillEntry[],
): string[] {
  const usable = new Set(entries.filter((e) => e.meta !== null).map((e) => e.name));
  return selected.filter((name) => !usable.has(name));
}

/**
 * チェックの切り替え。**並びは保つ**（付けたものは末尾へ・外すときは他を動かさない）—
 * 目録の並びはコアが選んだ順に組むので、保存のたびに並びが変わると安定部が書き直しになる。
 */
export function toggleSkill(selected: readonly string[], name: string, checked: boolean): string[] {
  if (checked) return selected.includes(name) ? [...selected] : [...selected, name];
  return selected.filter((n) => n !== name);
}

/**
 * 選んだスキルの目録の字数の目安（`skills_contract` — 上限は置かず字数を見せる）。
 * コアの 1 行 `- name: description`（説明の空白は 1 つへ畳む）を同じ形で数える。目録に出ない
 * `disable-model-invocation` のスキルは数えない。
 */
export function catalogChars(selected: readonly string[], entries: readonly SkillEntry[]): number {
  let total = 0;
  const seen = new Set<string>();
  for (const name of selected) {
    if (seen.has(name)) continue;
    seen.add(name);
    const meta = entries.find((e) => e.name === name)?.meta;
    if (!meta || meta.disableModelInvocation) continue;
    const description = meta.description.split(/\s+/).filter(Boolean).join(" ");
    total += [...`- ${name}: ${description}`].length + 1;
  }
  return total;
}

/** 検査に落ちた理由 → 辞書の鍵と差し込み（訳語は返さない。`reasonDisplay` と同じ形）。 */
export function problemDisplay(problem: SkillProblem): {
  key: string;
  params: Record<string, string | number>;
} {
  const key = `skills.problem.${problem.kind}`;
  switch (problem.kind) {
    case "unreadable":
    case "invalidYaml":
      return { key, params: { message: problem.message } };
    case "nameInvalid":
      return { key, params: { name: problem.name } };
    case "nameMismatch":
      return { key, params: { name: problem.name, dir: problem.dir } };
    case "descriptionTooLong":
      return { key, params: { chars: problem.chars, max: DESCRIPTION_MAX_CHARS } };
    default:
      return { key, params: {} };
  }
}

// ---- 入力欄の `/` ------------------------------------------------------------

/** 入力欄の先頭の `/` のクエリ。 */
export interface SlashTrigger {
  /** `/` の直後からカーソルまで。 */
  query: string;
}

/**
 * 入力欄の**先頭**の `/` を検出する（`skills_contract` 9）。
 *
 * 先頭だけにするのは、本文の途中の `/`（パス・分数・`and/or`）で補完が開くと邪魔になるから。
 * 空白を打ったら閉じる（`@` と同じ — 名前に空白は入らないので、空白の後ろは引数）。
 */
export function findSlashTrigger(text: string, caret: number): SlashTrigger | null {
  if (!text.startsWith("/")) return null;
  const head = text.slice(1, caret);
  if (caret < 1 || /\s/.test(head)) return null;
  return { query: head };
}

/** `/` の候補 1 件。 */
export interface SlashCandidate {
  name: string;
  description: string;
  /** 目録に出ない（`/` でだけ使える）スキル。 */
  manualOnly: boolean;
}

/**
 * `/` の候補 = **宛先が選んだ検査済みのスキル**。`disable-model-invocation` のスキルも入る
 * （`/` でだけ使える、がその欄の意味）。
 */
export function slashCandidates(
  selected: readonly string[],
  entries: readonly SkillEntry[],
): SlashCandidate[] {
  const out: SlashCandidate[] = [];
  for (const name of new Set(selected)) {
    const meta = entries.find((e) => e.name === name)?.meta;
    if (!meta) continue;
    out.push({ name, description: meta.description, manualOnly: meta.disableModelInvocation });
  }
  return out;
}

/**
 * 候補の絞り込み。照合は名前と説明の両方（日本語の説明で引ける）。名前の前方一致 → 名前の部分一致 →
 * 説明の部分一致の順で、同点は名前の順。
 */
export function rankSlash(candidates: readonly SlashCandidate[], query: string): SlashCandidate[] {
  const q = query.toLowerCase();
  const rank = (c: SlashCandidate): number => {
    const name = c.name.toLowerCase();
    if (q === "" || name.startsWith(q)) return 0;
    if (name.includes(q)) return 1;
    if (c.description.toLowerCase().includes(q)) return 2;
    return -1;
  };
  return candidates
    .map((c) => ({ c, r: rank(c) }))
    .filter((x) => x.r >= 0)
    .sort((a, b) => a.r - b.r || a.c.name.localeCompare(b.c.name))
    .slice(0, MAX_SUGGESTIONS)
    .map((x) => x.c);
}

/** 候補を確定したときの本文（`/名前 ` + 先頭の語の後ろ）とカーソル位置。 */
export function applySlash(text: string, caret: number, name: string): { text: string; caret: number } {
  const inserted = `/${name} `;
  const rest = text.slice(caret).replace(/^\S*/, "").replace(/^\s+/, "");
  return { text: `${inserted}${rest}`, caret: inserted.length };
}

/**
 * 送るときの切り出し。本文が `/名前` で始まり、その名前を**宛先が選んでいる**なら、スキルの名前と
 * 残りの本文（`$ARGUMENTS` へ入る）に割る。選んでいない名前・`/` で始まらない本文はそのまま送る
 * （`/usr/bin` のようなパスで始まる依頼を横取りしない）。
 *
 * 選んでいるが使えない名前（消した・検査に落ちた）もスキルとして送る — コアが理由つきで断り、
 * 入力欄は下書きを戻す。黙って本文として送ると、スキルが効かなかったことに気づけない。
 */
export function splitSlash(
  text: string,
  selected: readonly string[],
): { skill: string; content: string } | null {
  const m = /^\/([^\s]+)(?:\s+([\s\S]*))?$/.exec(text.trimEnd());
  if (!m) return null;
  const name = m[1];
  if (!selected.includes(name)) return null;
  return { skill: name, content: (m[2] ?? "").trim() };
}
