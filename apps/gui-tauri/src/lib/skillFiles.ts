/**
 * スキルの付属ファイル（Spec 85）の画面側の規則 — 一覧の行・パスの入力の検査・改行の揃え・字数・エディタの言語。
 *
 * **純関数だけを置く。** IPC も DOM も知らない。パスの検査は**コアが持つ**（`skill_files.rs` の
 * `split_relative` / `check_new_name` / `check_destination`）。ここは「追加」「名前を変える」の
 * ボタンを押せるかの表示と、入力の下に出す理由のためだけの写しで、ここが通してもコアが拒めば理由が出る。
 * 写しがずれないよう、定数は `skillFilesWiring.test.ts` が Rust のソースと突き合わせる。
 */
import type { SkillFile, SkillFileList } from "../types";

/** パスの部品の上限（`skill_files::MAX_PATH_PARTS`）。 */
export const MAX_PATH_PARTS = 8;
/** 名前 1 つの上限（`skill_files::FILE_NAME_MAX_BYTES`。UTF-8 のバイト数）。 */
export const FILE_NAME_MAX_BYTES = 255;
/** 名前に使えない文字（`skill_files::FORBIDDEN_NAME_CHARS`。ほかに制御文字）。 */
export const FORBIDDEN_NAME_CHARS = [":", "*", "?", '"', "<", ">", "|"];
/** Windows の予約名（`skill_files::RESERVED_NAMES`。拡張子を除いた名前を小文字にして比べる）。 */
export const RESERVED_NAMES = [
  "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt1",
  "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];
/** `skill` ツールが 1 回に返す字数（`tools::fs::MAX_OUTPUT_CHARS`。コードポイント）。 */
export const SKILL_TOOL_MAX_CHARS = 12_000;
/** 画面で開ける大きさ（`tools::fs::MAX_FILE_BYTES`）。 */
export const SKILL_FILE_MAX_BYTES = 2 * 1024 * 1024;
/** ルートの本文のファイル名。 */
export const ROOT_SKILL_MD = "SKILL.md";
/** 「ファイルを追加」の入力の既定の値。末尾が `/` なので、このままでは押せない。 */
export const NEW_FILE_PREFIX = "references/";

/**
 * ルートの `SKILL.md` か（`skill_files::is_root_skill_md` と同じ — 字句で決め、大文字小文字を区別しない）。
 * 「AI で作成」を出すか、「名前を変える」「ごみ箱へ」を出さないかの判定はこれ 1 つ。
 */
export function isRootSkillMd(path: string): boolean {
  return !path.includes("/") && path.toLowerCase() === ROOT_SKILL_MD.toLowerCase();
}

/** 入力の下に出す理由（辞書 `skills.files.pathProblem.*` の鍵）。 */
export type PathProblem =
  | "empty"
  | "backslash"
  | "slashes"
  | "dots"
  | "tooDeep"
  | "nameLength"
  | "nameChars"
  | "nameSpaces"
  | "nameDot"
  | "reserved"
  | "skillMd"
  | "exists";

function utf8Bytes(text: string): number {
  return new TextEncoder().encode(text).length;
}

function hasControl(text: string): boolean {
  for (const ch of text) {
    const code = ch.codePointAt(0) ?? 0;
    if (code < 0x20 || (code >= 0x7f && code <= 0x9f)) return true;
  }
  return false;
}

/** まだ実在しない部品に掛ける名前の規則（`skill_files::check_new_name` の写し）。 */
function nameProblem(part: string): PathProblem | null {
  if (utf8Bytes(part) > FILE_NAME_MAX_BYTES) return "nameLength";
  if (hasControl(part) || FORBIDDEN_NAME_CHARS.some((ch) => part.includes(ch))) return "nameChars";
  if (part !== part.trim()) return "nameSpaces";
  if (part.endsWith(".")) return "nameDot";
  const stem = (part.split(".")[0] ?? part).toLowerCase();
  if (RESERVED_NAMES.includes(stem)) return "reserved";
  return null;
}

/** 一覧のファイルから分かる、実在するフォルダの相対パス。 */
function knownFolders(existing: readonly string[]): Set<string> {
  const folders = new Set<string>();
  for (const path of existing) {
    const parts = path.split("/");
    for (let i = 1; i < parts.length; i++) folders.add(parts.slice(0, i).join("/"));
  }
  return folders;
}

/**
 * 作る・移す宛先のパスを検査する。`existing` は一覧のパス。通れば `null`。
 *
 * - 字句（空・`\`・先頭と末尾の `/` と `//`・`.` と `..`・深さ）は全体に掛ける
 * - 名前の規則は**一覧から実在すると分かるフォルダには掛けない**（規則の外の名前のフォルダが
 *   既にあるとき、その中には作れる — コアと同じ）
 * - 大文字小文字だけ違う相手は「既にある」（大文字小文字を区別しない OS で同じファイルを指す）
 */
export function pathProblem(path: string, existing: readonly string[]): PathProblem | null {
  if (path === "") return "empty";
  if (path.includes("\\")) return "backslash";
  if (path.includes("\0")) return "nameChars";
  const parts = path.split("/");
  if (parts.some((part) => part === "")) return "slashes";
  if (parts.some((part) => part === "." || part === "..")) return "dots";
  if (parts.length > MAX_PATH_PARTS) return "tooDeep";

  const folders = knownFolders(existing);
  for (let i = 0; i < parts.length; i++) {
    const isLast = i === parts.length - 1;
    if (!isLast && folders.has(parts.slice(0, i + 1).join("/"))) continue;
    const problem = nameProblem(parts[i] ?? "");
    if (problem) return problem;
  }

  if (parts.length === 1 && path !== ROOT_SKILL_MD && isRootSkillMd(path)) return "skillMd";

  const lower = path.toLowerCase();
  const taken = existing.some((other) => {
    const o = other.toLowerCase();
    return o === lower || o.startsWith(`${lower}/`);
  });
  if (taken) return "exists";
  // 途中の部品が、大文字小文字だけ違うフォルダか、同じ名前のファイルに当たる。
  for (let i = 1; i < parts.length; i++) {
    const prefix = parts.slice(0, i).join("/");
    if (folders.has(prefix)) continue;
    const p = prefix.toLowerCase();
    const clash = [...folders].some((f) => f.toLowerCase() === p) || existing.some((e) => e.toLowerCase() === p);
    if (clash) return "exists";
  }
  return null;
}

/** 一覧の 1 行。フォルダの部分（`dir`。末尾に `/`）は薄い字で出す。 */
export interface FileRow {
  path: string;
  dir: string;
  base: string;
  /** 大きさ。まだ無いルートの `SKILL.md` は `null`。 */
  bytes: number | null;
  /** ルートの `SKILL.md` が無い（行は出す — 開けば空のエディタで、保存で作られる）。 */
  missing: boolean;
}

function rowOf(file: SkillFile): FileRow {
  const cut = file.path.lastIndexOf("/");
  return {
    path: file.path,
    dir: cut < 0 ? "" : file.path.slice(0, cut + 1),
    base: cut < 0 ? file.path : file.path.slice(cut + 1),
    bytes: file.bytes,
    missing: false,
  };
}

/**
 * 一覧を行にする。並びはコアのまま（ルートの `SKILL.md` が先頭・残りは相対パスの文字列順）。
 * ルートの `SKILL.md` が無ければ、無い印の行を先頭に足す。
 */
export function fileRows(list: SkillFileList): FileRow[] {
  const rows = list.files.map(rowOf);
  if (!list.skillMdMissing) return rows;
  return [{ path: ROOT_SKILL_MD, dir: "", base: ROOT_SKILL_MD, bytes: null, missing: true }, ...rows];
}

/** CRLF か CR を含むか（「保存すると改行が LF に揃います」の 1 行を出すかの判定）。 */
export function hasCarriageReturn(text: string): boolean {
  return text.includes("\r");
}

/**
 * 改行を LF に揃える。エディタ（CodeMirror）は CRLF と CR を LF にして持つので、読んだ本文を
 * 揃えずに「読んだときの本文」へ入れると、開いただけ・破棄しただけで未保存になる（Spec 85 P0 の実測）。
 * 先頭の BOM と末尾の改行は変えない。
 */
export function normalizeNewlines(text: string): string {
  return text.replace(/\r\n?/g, "\n");
}

/** 字数（コードポイント。`skill` ツールの切り方と同じ数え方）。 */
export function charCount(text: string): number {
  let count = 0;
  for (const _ of text) count++;
  return count;
}

/** `skill` ツールが 1 回で返しきれない長さか。 */
export function exceedsToolLimit(text: string): boolean {
  return charCount(text) > SKILL_TOOL_MAX_CHARS;
}

/** エディタの言語。`.md` は markdown、`.json` は json、それ以外は色分けなし。 */
export function languageOf(path: string): "markdown" | "json" | "plain" {
  const lower = path.toLowerCase();
  if (lower.endsWith(".md") || lower.endsWith(".markdown")) return "markdown";
  return lower.endsWith(".json") ? "json" : "plain";
}

/** 大きさの表示（一覧の行と、開けないファイルの説明）。言語に追従しない。 */
export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

/**
 * 開いているファイルの状態（右ペインが何を出すかの 1 つの値）。
 * `text` = エディタ / `tooLarge`・`notText` = 理由だけ / `none` = 何も開いていない。
 */
export type OpenState =
  | { kind: "none" }
  | { kind: "loading" }
  | { kind: "text"; stamp: string | null; hadCarriageReturn: boolean }
  | { kind: "tooLarge"; bytes: number }
  | { kind: "notText" };

/**
 * 保存のときに渡す「読んだときの状態」。指紋を持っていればそれ、無いはずのファイル（`Absent` で
 * 開いたルートの `SKILL.md`）なら `absent`。`overwrite` は食い違いの確認で「上書きする」を選んだ後だけ。
 */
export function expectedOf(
  stamp: string | null,
  overwrite: boolean,
): { kind: "stamp"; stamp: string } | { kind: "absent" } | { kind: "any" } {
  if (overwrite) return { kind: "any" };
  return stamp === null ? { kind: "absent" } : { kind: "stamp", stamp };
}
