/**
 * 目標の案（Spec 93）の画面の規則。**純関数だけ。**
 *
 * 案はサーヴァントが `suggest_goal` で出し、利用者が承認して初めて目標になる。帯に出す 1 件の選び方・
 * 「承認してから N 分後」の書き方・「直して承認」のフォーム ⇄ ワイヤ型の往復を、部品の外に置く。
 * 訳語は持たず、**辞書の鍵**を返す。
 */
import { emptyGoalForm, goalFormToDraft, goalFormValid, isOpen, type GoalForm } from "./goals";
import { msToOnceAt } from "./scheduleDraft";
import { dispatchHeadline } from "./systemDispatch";
import type { AgentSnapshot, EditedGoalSuggestion, GoalSuggestionView, GoalView } from "../types";

/** 承認で作る目標の累計の天井（コアの `goal_suggestion::DEFAULT_CEILING` と同じ値）。 */
export const SUGGESTED_CEILING = 2_000_000;

/** 最初の 1 回の範囲（分）と依頼文の上限（コアの `goal::{MIN,MAX}_PROPOSAL_MINUTES` / `MAX_PROPOSAL_CHARS`）。 */
export const FIRST_RUN_MINUTES = { min: 5, max: 43_200 } as const;
export const MAX_FIRST_RUN_CHARS = 2_000;

/** 会話ペインの帯。案の全部は `suggestion` から描く（`全文`）。 */
export interface SuggestionBanner {
  suggestion: GoalSuggestionView;
  /** 提案した個体の表示名（一覧に居なければ id）。 */
  owner: string;
  /** 目的と終わりの条件の先頭。 */
  objective: string;
  doneWhen: string;
  /** ほかに承認を待っている案の数。 */
  others: number;
}

/**
 * 帯に出す案（最も古い 1 件）。**次の回の提案が待っている間は出さない** — そちらには時刻がある。
 */
export function suggestionBanner(
  goals: readonly GoalView[],
  suggestions: readonly GoalSuggestionView[],
  agents: readonly AgentSnapshot[],
): SuggestionBanner | null {
  if (goals.some((goal) => goal.pendingProposal != null)) return null;
  const [first] = [...suggestions].sort((a, b) => a.suggestedAtMs - b.suggestedAtMs);
  if (first === undefined) return null;
  return {
    suggestion: first,
    owner: agents.find((agent) => agent.id === first.agentId)?.name ?? first.agentId,
    objective: dispatchHeadline(first.objective),
    doneWhen: dispatchHeadline(first.doneWhen),
    others: suggestions.length - 1,
  };
}

/** 置き換わった案で変わりうる所（知らせに並べる順）。 */
export const REPLACED_FIELDS = ["title", "objective", "doneWhen", "deadline", "firstRun"] as const;
export type ReplacedField = (typeof REPLACED_FIELDS)[number];
/** 案の id → 前の案から変わった所。**画面が前の案を見ていた間だけ分かる**（前の案は保存していない）。 */
export type ReplacedSuggestions = Record<string, ReplacedField[]>;

function changedFields(before: GoalSuggestionView, after: GoalSuggestionView): ReplacedField[] {
  const changed: Record<ReplacedField, boolean> = {
    title: before.title !== after.title,
    objective: before.objective !== after.objective,
    doneWhen: before.doneWhen !== after.doneWhen,
    deadline: (before.deadlineMs ?? null) !== (after.deadlineMs ?? null),
    firstRun:
      before.firstRun?.afterMinutes !== after.firstRun?.afterMinutes ||
      before.firstRun?.message !== after.firstRun?.message,
  };
  return REPLACED_FIELDS.filter((field) => changed[field]);
}

/** 一覧を取り直したときに、置き換わった案の変わった所を覚える。案が無くなれば（承認・却下）消える。 */
export function trackReplaced(
  known: ReplacedSuggestions,
  before: readonly GoalSuggestionView[],
  after: readonly GoalSuggestionView[],
): ReplacedSuggestions {
  const next: ReplacedSuggestions = {};
  for (const one of after) {
    const kept = known[one.id];
    const previous = before.find((old) => old.agentId === one.agentId && old.id !== one.id);
    if (kept) next[one.id] = kept;
    else if (one.replaced > 0 && previous) next[one.id] = changedFields(previous, one);
  }
  return next;
}

/** 「承認してから N 分後」の書き方。割り切れるときだけ時間・日へ直す（日時は計算しない）。 */
export function afterApproval(minutes: number): { key: string; count: number } {
  if (minutes % 1_440 === 0) return { key: "goals.suggestion.afterDays", count: minutes / 1_440 };
  if (minutes % 60 === 0) return { key: "goals.suggestion.afterHours", count: minutes / 60 };
  return { key: "goals.suggestion.afterMinutes", count: minutes };
}

/** 「直して承認」のフォーム = 目標の作成欄 + 最初の 1 回。 */
export interface FirstRunForm {
  on: boolean;
  afterMinutes: number;
  message: string;
}

export function emptyFirstRun(): FirstRunForm {
  return { on: false, afterMinutes: 60, message: "" };
}

/** 案を作成欄へ流し込む。目的は終わりの条件をつないだ後の文（つなぐのはコアだけ）。 */
export function goalFormFromSuggestion(one: GoalSuggestionView): { form: GoalForm; firstRun: FirstRunForm } {
  const form = emptyGoalForm();
  form.title = one.title;
  form.objective = one.fullObjective;
  // 居ない担当を入れたままにすると、選択欄が空に見えるのに送れてしまう。
  form.owner = one.ownerExists ? one.agentId : "";
  form.ceiling = SUGGESTED_CEILING;
  form.deadlineOn = one.deadlineMs != null;
  if (one.deadlineMs != null) form.deadlineAt = msToOnceAt(one.deadlineMs);
  const firstRun = one.firstRun
    ? { on: true, afterMinutes: one.firstRun.afterMinutes, message: one.firstRun.message }
    : emptyFirstRun();
  return { form, firstRun };
}

/** フォーム → ワイヤ型。コアはこれだけで目標を作る（案の値とは混ぜない）。 */
export function toEditedSuggestion(form: GoalForm, firstRun: FirstRunForm): EditedGoalSuggestion {
  return {
    draft: goalFormToDraft(form),
    firstRun: firstRun.on
      ? { afterMinutes: Math.floor(firstRun.afterMinutes), message: firstRun.message.trim() }
      : null,
  };
}

/** 送信できる状態か。期限との前後はコアが見る。 */
export function acceptFormValid(form: GoalForm, firstRun: FirstRunForm): boolean {
  if (!goalFormValid(form)) return false;
  if (!firstRun.on) return true;
  const { afterMinutes, message } = firstRun;
  const chars = Array.from(message.trim()).length;
  return (
    Number.isFinite(afterMinutes) &&
    Math.floor(afterMinutes) >= FIRST_RUN_MINUTES.min &&
    Math.floor(afterMinutes) <= FIRST_RUN_MINUTES.max &&
    chars > 0 &&
    chars <= MAX_FIRST_RUN_CHARS
  );
}

/** 名前の比べ方（コアの `goal_suggestion::name_key` の写し）: 空白を除き、全角英数記号を半角にし、小文字に。 */
export function nameKey(title: string): string {
  return title
    .replace(/\s/gu, "")
    .replace(/[\uFF01-\uFF5E]/g, (c) => String.fromCharCode(c.charCodeAt(0) - 0xfee0))
    .toLowerCase();
}

/** 同じ名前の開いた目標を、その担当が既に持っているか（直して承認は通るので、注意だけ出す）。 */
export function hasSameName(form: GoalForm, goals: readonly GoalView[]): boolean {
  const key = nameKey(form.title);
  if (key === "" || !form.owner) return false;
  return goals.some((goal) => goal.owner === form.owner && isOpen(goal.status) && nameKey(goal.title) === key);
}

/** 目標のタブの 1 段目（担当）。案と目標の両方を持ちうる。案だけの個体の枝も出す。 */
export interface GoalBranch {
  agentId: string;
  name: string;
  suggestion: GoalSuggestionView | null;
  items: GoalView[];
}
