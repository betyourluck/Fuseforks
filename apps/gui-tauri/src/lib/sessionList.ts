/**
 * 会話一覧の並び（Spec 79 D2・D8）。画面は返った行を上から描くだけ。
 *
 * # 並べる単位は「系譜」
 *
 * 分岐の根の会話と、その子孫すべてを 1 つの塊として並べる。系譜の位置は**その中で最も新しい
 * `updatedAt`** で決める — 古い会話から今日分岐して話している会話は、親ごと「今日」へ上がる
 * （親の時刻で振ると、いま話している子が「それより前」の親の下に沈む）。
 *
 * - 系譜の中は根を先頭に深さ優先。兄弟は `updatedAt` の新しい順
 * - 字下げは 2 段まで（孫より深い会話も 2 段に揃える。左 320px で段を増やすと表題の幅が尽きる）
 * - 親が一覧に無い会話（親を消した）は、その会話を根とする系譜になる
 * - `parentId` が輪になっていても止まる（保存先が壊れていても一覧を描けなくしない）
 *
 * # 絞り込み
 *
 * 照合は表題と顔ぶれのサーヴァント名の部分一致。語の割り方と畳み方は `agentSearch.ts` と共有する
 * （NFKC + 小文字・空白区切りは AND）。当たった会話と**その祖先すべて**を出し、当たっていない祖先は
 * `dimmed`（薄く出すが選べる — 無効の印ではない）。当たった会話の子孫は、当たっていなければ出さない。
 */

import { fold, searchTokens } from "./agentSearch";
import type { AgentId, SessionSummary } from "../types";

/** 日付の見出し（端末のローカル日付で数える）。 */
export type DateBucket = "today" | "yesterday" | "week" | "older";

export const DATE_BUCKETS: readonly DateBucket[] = ["today", "yesterday", "week", "older"];

/** 字下げの上限（根 = 0 / 子 = 1 / 孫より深い = 2）。 */
export const MAX_DEPTH = 2;

export interface SessionRow {
  session: SessionSummary;
  /** 字下げの段（0〜{@link MAX_DEPTH}）。 */
  depth: number;
  /** 絞り込みで当たっていないが、当たった子孫の祖先なので出している。選べる。 */
  dimmed: boolean;
}

export interface SessionGroup {
  bucket: DateBucket;
  rows: SessionRow[];
}

export interface BuildOptions {
  /** いまの時刻（ms）。見出しを決める基準。内部で時計を読まない（テストを壁時計に依存させない）。 */
  now: number;
  /** 絞り込みの問い。空なら全部。 */
  query?: string;
  /** サーヴァントの表示名。消えた個体は id を返せばよい。 */
  nameOf?: (id: AgentId) => string;
}

/** 2 つの時刻の、端末のローカル日付での差（日）。`later` が新しい側。 */
function dayDiff(later: number, earlier: number): number {
  const a = new Date(later);
  const b = new Date(earlier);
  const ua = Date.UTC(a.getFullYear(), a.getMonth(), a.getDate());
  const ub = Date.UTC(b.getFullYear(), b.getMonth(), b.getDate());
  return Math.round((ua - ub) / 86_400_000);
}

/** 時刻が入る見出し。今日 / 昨日 / 過去 7 日 / それより前。未来の時刻は今日へ。 */
export function bucketOf(ms: number, now: number): DateBucket {
  const diff = dayDiff(now, ms);
  if (diff <= 0) return "today";
  if (diff === 1) return "yesterday";
  if (diff <= 7) return "week";
  return "older";
}

/** その会話が問いの語に全部当たるか。語が 0 個なら常に真。 */
export function matchesSession(
  session: SessionSummary,
  tokens: string[],
  nameOf: (id: AgentId) => string = (id) => id,
): boolean {
  if (tokens.length === 0) return true;
  const fields = [session.meta.title, ...(session.meta.participants ?? []).map(nameOf)].map(fold);
  return tokens.every((token) => fields.some((field) => field.includes(token)));
}

/** 一覧を見出しごとの行へ組む。見出しは新しい順で、行の無い見出しは返さない。 */
export function buildSessionList(
  sessions: readonly SessionSummary[],
  options: BuildOptions,
): SessionGroup[] {
  const nameOf = options.nameOf ?? ((id: AgentId) => id);
  const byId = new Map(sessions.map((s) => [s.id, s]));

  // 親が一覧にある会話だけを子として繋ぐ（親を消した会話は根になる）。
  const children = new Map<string, SessionSummary[]>();
  const roots: SessionSummary[] = [];
  for (const session of sessions) {
    const parent = session.meta.parentId;
    if (parent && parent !== session.id && byId.has(parent)) {
      const list = children.get(parent) ?? [];
      list.push(session);
      children.set(parent, list);
    } else {
      roots.push(session);
    }
  }
  for (const list of children.values()) {
    list.sort((a, b) => b.meta.updatedAt - a.meta.updatedAt);
  }

  // 絞り込み: 当たった会話と、その祖先。
  const tokens = searchTokens(options.query ?? "");
  const filtering = tokens.length > 0;
  const matched = new Set<string>();
  const visible = new Set<string>();
  if (filtering) {
    for (const session of sessions) {
      if (!matchesSession(session, tokens, nameOf)) continue;
      matched.add(session.id);
      let cursor: SessionSummary | undefined = session;
      const seen = new Set<string>();
      while (cursor && !seen.has(cursor.id)) {
        seen.add(cursor.id);
        visible.add(cursor.id);
        const parent: string | undefined = cursor.meta.parentId;
        cursor = parent ? byId.get(parent) : undefined;
      }
    }
  }

  // 系譜ごとに深さ優先で並べ、系譜の中で最も新しい時刻を取る。輪は `placed` で止める。
  const placed = new Set<string>();
  const lineages: { latest: number; rows: SessionRow[] }[] = [];
  const walk = (root: SessionSummary) => {
    const rows: SessionRow[] = [];
    let latest = -Infinity;
    const visit = (session: SessionSummary, depth: number) => {
      if (placed.has(session.id)) return;
      placed.add(session.id);
      latest = Math.max(latest, session.meta.updatedAt);
      if (!filtering || visible.has(session.id)) {
        rows.push({
          session,
          depth: Math.min(depth, MAX_DEPTH),
          dimmed: filtering && !matched.has(session.id),
        });
      }
      for (const child of children.get(session.id) ?? []) visit(child, depth + 1);
    };
    visit(root, 0);
    if (rows.length > 0) lineages.push({ latest, rows });
  };
  for (const root of roots) walk(root);
  // 輪の中にだけ居た会話（どれも根にならない）は、自分を根として拾う。
  for (const session of sessions) {
    if (!placed.has(session.id)) walk(session);
  }

  lineages.sort((a, b) => b.latest - a.latest);
  const groups: SessionGroup[] = [];
  for (const lineage of lineages) {
    const bucket = bucketOf(lineage.latest, options.now);
    const last = groups[groups.length - 1];
    if (last && last.bucket === bucket) last.rows.push(...lineage.rows);
    else groups.push({ bucket, rows: [...lineage.rows] });
  }
  return groups;
}

/** 右ペインの系譜の欄（Spec 79 D1）。 */
export interface Lineage {
  /** 分岐元の会話。一覧に居れば入る。 */
  parent: SessionSummary | null;
  /** 分岐で生まれたが、元の会話が一覧に無い（削除済み）。 */
  parentMissing: boolean;
  /** この会話から分岐した会話の数。 */
  childCount: number;
}

export function lineageOf(sessions: readonly SessionSummary[], session: SessionSummary): Lineage {
  const parentId = session.meta.parentId;
  const parent = parentId ? (sessions.find((s) => s.id === parentId) ?? null) : null;
  return {
    parent,
    parentMissing: Boolean(parentId) && parent === null,
    childCount: sessions.filter((s) => s.meta.parentId === session.id).length,
  };
}

/**
 * プレビューを読みに行く会話。選んでいても一覧に居なければ `null`（読みに行かない）。
 *
 * 削除は一覧を取り直してから戻り、選択の付け替えはその後になる。その間、選んでいる id は
 * 消えた会話を指したままなので、そのまま読みに行くと保存先が `SESSION_NOT_FOUND` を返す。
 */
export function previewTarget(
  selectedId: string | null,
  sessions: readonly SessionSummary[],
): string | null {
  if (!selectedId) return null;
  return sessions.some((s) => s.id === selectedId) ? selectedId : null;
}

/** 一覧の行に出すアバターの上限（4 体目からは「+N」）。 */
export const AVATAR_LIMIT = 3;

/** 行に出す顔ぶれ（先頭 {@link AVATAR_LIMIT} 体）と、出し切れなかった数。 */
export function avatarSlice(participants: readonly AgentId[] | undefined): {
  shown: AgentId[];
  more: number;
} {
  const list = participants ?? [];
  return { shown: list.slice(0, AVATAR_LIMIT), more: Math.max(0, list.length - AVATAR_LIMIT) };
}
