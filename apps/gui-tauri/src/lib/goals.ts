/**
 * 目標（Spec 92）の画面の規則。**純関数だけ。**
 *
 * フォーム ⇄ ワイヤ型の往復・状態ごとに押せる操作・残りの計算・利用者の手番の数を、部品の外に置く
 * （`lib/scheduleDraft.ts` と同じ理由 — 変換が template に散らばると「新規では送れるのに編集で欄が落ちる」
 * 形が緑のまま入る）。訳語は持たず、**辞書の鍵**を返す。
 */
import { msToOnceAt, onceAtToMs } from "./scheduleDraft";
import { parseProbeArgs, probeFormValid } from "./scheduleProbe";
import type { GoalAction, GoalDraft, GoalStatus, GoalSuggestionView, GoalView } from "../types";

/** メモの上限（コアの `goal::MAX_MEMO_CHARS` と同じ値。超える保存はコアが断る）。 */
export const MAX_MEMO_CHARS = 20_000;

/** 目標のフォームの全欄。テキスト欄は未トリムのまま持ち、送信時に畳む。 */
export interface GoalForm {
  title: string;
  objective: string;
  owner: string;
  ceilingOn: boolean;
  /** 累計の天井（実効トークン）。 */
  ceiling: number;
  deadlineOn: boolean;
  /** 期限。時刻の入力欄の値（端末の時刻帯の `YYYY-MM-DDTHH:MM`）。 */
  deadlineAt: string;
  checkOn: boolean;
  checkCommand: string;
  /** 引数は 1 行 1 引数（前判定と同じ）。 */
  checkArgs: string;
  checkExpect: string;
  checkTimeout: number;
  checkCwd: string;
}

/**
 * 新規作成の初期値。天井は 2,000,000 から始める（`goal_contract` の P0 の決定 — 依頼 1 件の実効トークンの
 * 上位 25% が約 9 万で、その 20 回ぶん）。チェックを外すと天井なし。
 */
export function emptyGoalForm(): GoalForm {
  return {
    title: "",
    objective: "",
    owner: "",
    ceilingOn: true,
    ceiling: 2_000_000,
    deadlineOn: false,
    deadlineAt: "",
    checkOn: false,
    checkCommand: "",
    checkArgs: "",
    checkExpect: "",
    checkTimeout: 60,
    checkCwd: "",
  };
}

/** 保存済みの目標をフォームへ流し込む（編集の入口）。無い欄はワイヤに現れないので `undefined` を「無し」と読む。 */
export function goalFormFromView(goal: GoalView): GoalForm {
  const form = emptyGoalForm();
  form.title = goal.title;
  form.objective = goal.objective;
  form.owner = goal.owner;
  form.ceilingOn = goal.tokenCeiling != null;
  if (goal.tokenCeiling != null) form.ceiling = goal.tokenCeiling;
  form.deadlineOn = goal.deadlineMs != null;
  if (goal.deadlineMs != null) form.deadlineAt = msToOnceAt(goal.deadlineMs);
  if (goal.doneCheck) {
    form.checkOn = true;
    form.checkCommand = goal.doneCheck.command;
    form.checkArgs = goal.doneCheck.args.join("\n");
    form.checkExpect = goal.doneCheck.expect;
    form.checkTimeout = goal.doneCheck.timeoutSecs;
    form.checkCwd = goal.doneCheck.cwd ?? "";
  }
  return form;
}

/** フォーム → ワイヤ型。 */
export function goalFormToDraft(form: GoalForm): GoalDraft {
  return {
    title: form.title.trim(),
    objective: form.objective.trim(),
    owner: form.owner,
    tokenCeiling: form.ceilingOn ? Math.floor(form.ceiling) : null,
    deadlineMs: form.deadlineOn ? onceAtToMs(form.deadlineAt) : null,
    doneCheck: form.checkOn
      ? {
          command: form.checkCommand.trim(),
          args: parseProbeArgs(form.checkArgs),
          expect: form.checkExpect.trim(),
          timeoutSecs: Math.floor(form.checkTimeout),
          cwd: form.checkCwd.trim() || null,
        }
      : null,
  };
}

/** 送信できる状態か。本体の検証はコア（題・目的・担当・数値の範囲）。 */
export function goalFormValid(form: GoalForm): boolean {
  if (!form.title.trim() || !form.objective.trim() || !form.owner) return false;
  if (form.ceilingOn && !(form.ceiling >= 1)) return false;
  if (form.deadlineOn && onceAtToMs(form.deadlineAt) === null) return false;
  if (
    form.checkOn &&
    !probeFormValid({
      command: form.checkCommand,
      expect: form.checkExpect,
      timeoutSecs: form.checkTimeout,
    })
  ) {
    return false;
  }
  return true;
}

/** 動いているか一時停止か（予定を結び付けられる・ツールが提示される側）。 */
export function isOpen(status: GoalStatus): boolean {
  return status.kind === "active" || status.kind === "paused";
}

/** 状態の表示の鍵。止まった・達成した理由まで分ける（理由で次の手が違う）。 */
export function goalStatusKey(status: GoalStatus): string {
  switch (status.kind) {
    case "active":
      return "goals.status.active";
    case "paused":
      return "goals.status.paused";
    case "achieved":
      return status.by === "check" ? "goals.status.achievedCheck" : "goals.status.achievedUser";
    case "stopped":
      switch (status.reason) {
        case "budget":
          return "goals.status.stoppedBudget";
        case "deadline":
          return "goals.status.stoppedDeadline";
        case "user":
          return "goals.status.stoppedUser";
      }
  }
}

/**
 * その状態で利用者が押せる操作（コアの遷移の規則の写し）。
 * 終わった目標から出せるのは「再開」だけ — 天井か期限で止まったものは、直してから。
 */
export function goalActions(status: GoalStatus): GoalAction[] {
  switch (status.kind) {
    case "active":
      return ["pause", "achieve", "stop"];
    case "paused":
      return ["resume", "achieve", "stop"];
    case "achieved":
    case "stopped":
      return ["resume"];
  }
}

/**
 * 止まった目標を戻す手順の案内の鍵。天井か期限で止まった目標は、その欄を直して保存してから「再開」。
 * 直さずに「再開」を押すとコアが断る。手動で止めた目標・達成した目標は「再開」だけで戻るので案内しない。
 */
export function resumeHintKey(goal: GoalView): string | null {
  if (goal.status.kind !== "stopped") return null;
  if (goal.status.reason === "budget") return "goals.resumeHint.budget";
  if (goal.status.reason === "deadline") return "goals.resumeHint.deadline";
  return null;
}

/** 残り（天井 − 累計 − 走っている発火の取り置き）。天井が無ければ `null`。0 より下へは行かない。 */
export function goalRemaining(goal: GoalView): number | null {
  if (goal.tokenCeiling == null) return null;
  return Math.max(0, goal.tokenCeiling - goal.spent - goal.reserved);
}

/**
 * 利用者の手番の数 = 次の回の提案を持つ目標 + 承認を待っている目標の案（Spec 93）。
 * タイトルバーのバッジ・タブの印・ダイアログをどちらのタブで開くかが、同じ関数で数える。
 */
export function pendingProposalCount(
  goals: readonly GoalView[],
  suggestions: readonly GoalSuggestionView[],
): number {
  return goals.filter((goal) => goal.pendingProposal != null).length + suggestions.length;
}

/**
 * その目標で利用者が気づくべきこと（一覧の行と右ペインが同じ並びで出す）。鍵は `goals.attention.*`。
 * 並びは「放っておくと何も進まない」ものから。
 */
export type GoalAttention = "proposal" | "ownerMissing" | "checkUnapproved" | "memoFull";

export function goalAttention(goal: GoalView): GoalAttention[] {
  const found: GoalAttention[] = [];
  if (goal.pendingProposal != null) found.push("proposal");
  if (!goal.ownerExists) found.push("ownerMissing");
  if (!goal.doneCheckApproved) found.push("checkUnapproved");
  if (goal.memoFull) found.push("memoFull");
  return found;
}

/** 完了の検査のコマンド行（承認の確認に原文を出す）。検査が無ければ空。 */
export function doneCheckCommandLine(goal: GoalView): string {
  if (!goal.doneCheck) return "";
  return [goal.doneCheck.command, ...goal.doneCheck.args].join(" ");
}
