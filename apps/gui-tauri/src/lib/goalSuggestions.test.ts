import { describe, expect, it } from "vitest";

import {
  acceptFormValid,
  afterApproval,
  goalFormFromSuggestion,
  hasSameName,
  nameKey,
  suggestionBanner,
  toEditedSuggestion,
  trackReplaced,
} from "./goalSuggestions";
import { proposalBanner } from "./proposalBanner";
import { osNoticeFor } from "./osNotice";
import { goalTree } from "./scheduleTree";
import type { AgentSnapshot, GoalSuggestionView, GoalView } from "../types";

function one(id: string, agentId: string, at: number, extra: Partial<GoalSuggestionView> = {}): GoalSuggestionView {
  return {
    id,
    agentId,
    title: `案 ${id}`,
    objective: "\n目的の 1 行目\n2 行目",
    doneWhen: "条件",
    sessionId: "s",
    suggestedAtMs: at,
    replaced: 0,
    ownerExists: true,
    fullObjective: "目的の 1 行目\n終わりの条件: 条件",
    ...extra,
  };
}

function goal(id: string, owner: string, extra: Partial<GoalView> = {}): GoalView {
  return { id, title: `目標 ${id}`, owner, status: { kind: "active" }, ...extra } as GoalView;
}

const agents = [
  { id: "a", name: "ザリ", order: 0 },
  { id: "b", name: "ルナ", order: 1 },
] as AgentSnapshot[];
const proposal = { atMs: 5, message: "続き", proposedAtMs: 1 };

describe("帯に出す案", () => {
  it("古いほうから 1 件を出し、残りを数える", () => {
    const banner = suggestionBanner([], [one("new", "b", 9), one("old", "a", 3)], agents);
    expect(banner).toMatchObject({ owner: "ザリ", objective: "目的の 1 行目", doneWhen: "条件", others: 1 });
    expect(banner?.suggestion.id).toBe("old");
    expect(suggestionBanner([], [], agents)).toBeNull();
  });

  it("次の回の提案が待っている間は出さず、そちらの件数に入る", () => {
    const goals = [goal("g", "a", { pendingProposal: proposal })];
    expect(suggestionBanner(goals, [one("s", "b", 1)], agents)).toBeNull();
    expect(proposalBanner(goals, agents, 1)?.others).toBe(1);
  });
});

describe("案が新しくなった知らせ", () => {
  const old = one("old", "a", 1, { deadlineMs: 10, firstRun: { afterMinutes: 10, message: "聞く" } });

  it("同じ個体の、置き換えた案にだけ、変わった所を付ける", () => {
    const next = one("new", "a", 2, { ...old, id: "new", deadlineMs: 20, replaced: 1 });
    expect(trackReplaced({}, [one("b1", "b", 1), old], [next, one("b1", "b", 1)])).toEqual({ new: ["deadline"] });
    const message = { ...next, deadlineMs: 10, firstRun: { afterMinutes: 10, message: "別の依頼" } };
    expect(trackReplaced({}, [old], [message]).new).toEqual(["firstRun"]);
    const all = {
      ...next, title: "別", objective: "別", doneWhen: "別", firstRun: { afterMinutes: 11, message: "聞く" },
    };
    expect(trackReplaced({}, [old], [all]).new).toEqual(["title", "objective", "doneWhen", "deadline", "firstRun"]);
    expect(trackReplaced({}, [old], [{ ...next, deadlineMs: 10, firstRun: null }]).new).toEqual(["firstRun"]);
  });

  it("取り直しても消えず、承認か却下で案が無くなると消える", () => {
    const next = one("new", "a", 2, { replaced: 1 });
    const known = { new: ["deadline" as const] };
    expect(trackReplaced(known, [next], [next])).toEqual(known);
    expect(trackReplaced(known, [next], [])).toEqual({});
  });

  it("前の案を知らない（再起動の後）・却下の後の新しい案には付けない", () => {
    expect(trackReplaced({}, [], [one("new", "a", 2, { replaced: 1 })])).toEqual({});
    expect(trackReplaced({}, [old], [one("fresh", "a", 2)])).toEqual({});
  });
});

describe("承認してから N 分後", () => {
  it("割り切れるときだけ時間・日に直す", () => {
    const of = (n: number) => [afterApproval(n).key.split(".").pop(), afterApproval(n).count];
    expect([5, 60, 90, 1_440, 43_200].map(of)).toEqual([
      ["afterMinutes", 5],
      ["afterHours", 1],
      ["afterMinutes", 90],
      ["afterDays", 1],
      ["afterDays", 30],
    ]);
  });
});

describe("直して承認", () => {
  const filled = () =>
    goalFormFromSuggestion(one("s", "a", 1, { firstRun: { afterMinutes: 30, message: "一覧を作る" } }));

  it("つないだ後の目的と、天井 2,000,000・最初の 1 回を入れて開く", () => {
    const { form, firstRun } = filled();
    expect(acceptFormValid(form, firstRun)).toBe(true);
    expect(toEditedSuggestion(form, firstRun)).toEqual({
      draft: {
        title: "案 s",
        objective: "目的の 1 行目\n終わりの条件: 条件",
        owner: "a",
        tokenCeiling: 2_000_000,
        deadlineMs: null,
        doneCheck: null,
      },
      firstRun: { afterMinutes: 30, message: "一覧を作る" },
    });
  });

  it("最初の 1 回は外せる。範囲の外と空の依頼文では送れない", () => {
    const { form, firstRun } = filled();
    expect(toEditedSuggestion(form, { ...firstRun, on: false }).firstRun).toBeNull();
    for (const bad of [{ afterMinutes: 4 }, { afterMinutes: 43_201 }, { afterMinutes: NaN }, { message: " " }, { message: "あ".repeat(2_001) }]) {
      expect(acceptFormValid(form, { ...firstRun, ...bad }), JSON.stringify(bad).slice(0, 40)).toBe(false);
    }
  });

  it("居ない担当は入れない（選ばないと送れない）", () => {
    const { form, firstRun } = goalFormFromSuggestion(one("s", "gone", 1, { ownerExists: false }));
    expect(form.owner).toBe("");
    expect(acceptFormValid(form, firstRun)).toBe(false);
  });

  it("同じ名前の開いた目標があれば注意を出す（空白・全角・大小は無視）", () => {
    const { form } = goalFormFromSuggestion(one("s", "a", 1, { title: "ＡＰＩ の移行" }));
    expect(nameKey("ＡＰＩ の移行")).toBe("apiの移行");
    expect(hasSameName(form, [goal("g", "a", { title: "api の 移行" })])).toBe(true);
    expect(hasSameName(form, [goal("g", "b", { title: "api の移行" })])).toBe(false);
    expect(hasSameName(form, [goal("g", "a", { title: "api の移行", status: { kind: "stopped", reason: "user" } })])).toBe(false);
  });
});

describe("目標のタブの木", () => {
  it("案だけを持つ個体の枝も作る", () => {
    const tree = goalTree([goal("g", "a")], [one("s", "b", 1)], agents);
    expect(tree.map((b) => [b.agentId, b.suggestion?.id ?? null, b.items.length])).toEqual([
      ["a", null, 1],
      ["b", "s", 0],
    ]);
  });
});

describe("通知", () => {
  it("新しく記録したときだけ鳴らす", () => {
    const event = { type: "goalSuggestionsChanged", agentId: "a", title: "移行" } as const;
    expect(osNoticeFor({ ...event, notice: "suggested" })).toEqual({ kind: "goalSuggested", agentId: "a", goalTitle: "移行" });
    expect(osNoticeFor({ ...event, notice: null })).toBeNull();
  });
});
