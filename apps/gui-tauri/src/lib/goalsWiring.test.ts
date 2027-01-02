/**
 * 目標と 1 回きりの予定（Spec 92 P4）の配線の走査。
 *
 * 純関数の単体（`goals.test.ts` / `scheduleDraft.test.ts` / `osNotice.test.ts`）は規則を留めるが、
 * **部品がその規則を通っているか**は留めない。ここは型検査にも実行時にも掛からない食い違いを見る —
 * 実行時に組む辞書の鍵・Rust と TS の綴り・IPC の名前・共有状態の源。
 */
import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";
// @ts-expect-error 同上
import { fileURLToPath } from "node:url";

function read(rel: string): string {
  return readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8");
}

const goalsPane = read("../components/GoalsPane.vue");
const scheduleDialog = read("../components/ScheduleDialog.vue");
const titleBar = read("../components/TitleBar.vue");
const orchestrator = read("../composables/useOrchestrator.ts");
const ipcTs = read("./ipc.ts");
const typesTs = read("../types.ts");
const toolLabel = read("./toolLabel.ts");
const rustGoal = read("../../../../crates/fuseforks-core/src/goal.rs");
const rustError = read("../../../../crates/fuseforks-core/src/error.rs");
const rustCommands = read("../../src-tauri/src/commands.rs");
const rustLib = read("../../src-tauri/src/lib.rs");

type Dict = { [key: string]: string | Dict };
const locales = (["ja", "en", "zh-Hans"] as const).map(
  (name) => [name, JSON.parse(read(`../locales/${name}.json`)) as Dict] as const,
);

function at(dict: Dict, path: string): unknown {
  return path.split(".").reduce<unknown>((node, key) => (node as Dict | undefined)?.[key], dict);
}

/** Rust の enum の `#[serde(rename_all = "snake_case")]` の綴り。 */
function snakeVariants(source: string, name: string): string[] {
  const body = new RegExp(`pub enum ${name} \\{([\\s\\S]*?)\\n\\}`).exec(source);
  if (!body) throw new Error(`enum ${name} が見つからない`);
  return [...body[1].matchAll(/^ {4}([A-Z][A-Za-z]*)\b/gm)].map((m) =>
    m[1].replace(/([a-z])([A-Z])/g, "$1_$2").toLowerCase(),
  );
}

describe("実行時に組む辞書の鍵", () => {
  // `$t(\`goals.attention.${x}\`)` の形は `usedKeys.test.ts` の字面の網に掛からない。
  const dynamic: [string, string[]][] = [
    [
      "goals.status",
      ["active", "paused", "achievedCheck", "achievedUser", "stoppedBudget", "stoppedDeadline", "stoppedUser"],
    ],
    ["goals.attention", ["proposal", "ownerMissing", "checkUnapproved", "memoFull"]],
    ["goals.action", ["pause", "resume", "achieve", "stop"]],
    ["goals.confirm", ["achieveTitle", "achieveMessage", "stopTitle", "stopMessage", "deleteTitle", "deleteMessage"]],
    ["goals.checkOutcome", ["match", "no_match", "error", "timeout", "unapproved"]],
    ["goals.resumeHint", ["budget", "deadline"]],
    ["osNotice", ["goalProposed", "goalSuggested", "goalMemoFull", "goalAchieved", "goalStoppedBudget", "goalStoppedDeadline"]],
    ["errors", ["GOAL_NOT_FOUND", "INVALID_GOAL", "GOAL_STORE_BLOCKED", "GOAL_SUGGESTION_CHANGED"]],
    ["tools", ["goal", "suggest_goal"]],
    ["goals.suggestion", ["afterMinutes", "afterHours", "afterDays"]],
  ];
  for (const [name, dict] of locales) {
    it(`${name} に全部ある`, () => {
      for (const [prefix, keys] of dynamic) {
        for (const key of keys) {
          expect(typeof at(dict, `${prefix}.${key}`), `${name}: ${prefix}.${key}`).toBe("string");
        }
      }
    });
  }

  it("通知の文は、題を {title} で受ける（提案とメモは担当の名前も）", () => {
    for (const [name, dict] of locales) {
      for (const key of ["goalProposed", "goalMemoFull", "goalAchieved", "goalStoppedBudget", "goalStoppedDeadline"]) {
        expect(at(dict, `osNotice.${key}`), `${name}: ${key}`).toContain("{title}");
      }
      expect(at(dict, "osNotice.goalProposed"), name).toContain("{name}");
      expect(at(dict, "osNotice.goalMemoFull"), name).toContain("{name}");
    }
  });
});

describe("Rust と TS の綴り", () => {
  it("知らせの種類（GoalNotice）が一致する", () => {
    const rust = snakeVariants(rustGoal, "GoalNotice");
    expect(rust).toEqual(["proposed", "memo_full", "achieved", "stopped_budget", "stopped_deadline"]);
    const ts = /export type GoalNotice =([\s\S]*?);/.exec(typesTs);
    expect([...ts![1].matchAll(/"([a-z_]+)"/g)].map((m) => m[1])).toEqual(rust);
  });

  it("状態を変える操作（GoalAction）が一致する", () => {
    const rust = snakeVariants(rustCommands, "GoalAction");
    const ts = /export type GoalAction = ([^;]+);/.exec(typesTs);
    expect([...ts![1].matchAll(/"([a-z_]+)"/g)].map((m) => m[1])).toEqual(rust);
  });

  it("エラーコード 3 つはコアが実際に返す名前", () => {
    for (const code of ["GOAL_NOT_FOUND", "INVALID_GOAL", "GOAL_STORE_BLOCKED"]) {
      expect(rustError).toContain(`"${code}"`);
    }
  });

  it("メモの上限はコアと同じ値", () => {
    expect(rustGoal).toMatch(/pub const MAX_MEMO_CHARS: usize = 20_000;/);
    expect(read("./goals.ts")).toMatch(/export const MAX_MEMO_CHARS = 20_000;/);
  });

  it("IPC の名前は Rust に登録されたコマンド", () => {
    const names = [...ipcTs.matchAll(/call<[^>]*>\("([a-z_]*goal[a-z_]*)"/g)].map((m) => m[1]);
    expect(names.sort()).toEqual(
      [
        "approve_goal_check",
        "approve_goal_proposal",
        "create_goal",
        "delete_goal",
        "get_goal_memo",
        "list_goals",
        "reject_goal_proposal",
        "set_goal_memo",
        "set_goal_status",
        "update_goal",
        "list_goal_suggestions",
        "accept_goal_suggestion",
        "dismiss_goal_suggestion",
      ].sort(),
    );
    for (const name of names) expect(rustLib, name).toContain(`commands::${name},`);
  });

  it("goal は自分たちのツールとして名前が出る（外部の扱いにしない）", () => {
    expect(toolLabel).toMatch(/"goal",/);
  });
});

describe("共有状態と入口", () => {
  it("目標の一覧は起動時と goalChanged で取り直す", () => {
    expect(orchestrator).toMatch(/state\.mcpHost = await ipc\.mcpHostStatus\(\);[\s\S]{0,200}void refreshGoals\(\);/);
    const arm = /case "goalChanged": \{([\s\S]*?)\n {4}\}/.exec(orchestrator);
    expect(arm, "goalChanged の腕が無い").not.toBeNull();
    expect(arm![1]).toContain("void refreshGoals();");
    // 窓が前面のときは OS の通知が鳴らないので、同じ文をトーストでも出す。
    expect(arm![1]).toContain("osNoticeFor(event)");
    expect(arm![1]).toContain("pushToast(");
  });

  it("目標が読めなくても起動は止めない", () => {
    const fn = /async function refreshGoals\(\): Promise<void> \{([\s\S]*?)\n\}/.exec(orchestrator);
    expect(fn![1]).toMatch(/try \{\s*state\.goals = await ipc\.listGoals\(\);\s*\} catch/);
  });

  it("タイトルバーとタブは、同じ関数で承認待ちの提案を数える", () => {
    expect(titleBar).toContain("pendingProposalCount(state.goals, state.goalSuggestions)");
    expect(titleBar).toMatch(/v-if="proposalCount > 0"[\s\S]{0,300}data-goal-proposals/);
    expect(scheduleDialog).toContain("pendingProposalCount(state.goals, state.goalSuggestions)");
    // 提案があれば「目標」のタブから開く。
    expect(scheduleDialog).toMatch(
      /const tab = ref<"schedules" \| "goals">\(\s*pendingProposalCount\(state\.goals, state\.goalSuggestions\) > 0 \? "goals" : "schedules",?\s*\)/,
    );
  });

  it("目標の一覧の源は共有状態の 1 つ（タブが自分で持たない）", () => {
    expect(goalsPane).toContain("const goals = computed(() => state.goals);");
    expect(goalsPane).not.toContain("ipc.listGoals(");
  });
});

describe("予定のフォーム", () => {
  it("1 回きりを選べて、日時の欄がある", () => {
    expect(scheduleDialog).toMatch(/<input v-model="draft\.kind" type="radio" value="once" \/>/);
    expect(scheduleDialog).toMatch(/v-model="draft\.onceAt"\s+type="datetime-local"/);
  });

  it("目標に結び付けると、宛先は担当に固定される", () => {
    expect(scheduleDialog).toMatch(/v-model="draft\.to"\s+:disabled="boundGoal !== null"/);
    expect(scheduleDialog).toMatch(/\(\) => boundGoal\.value\?\.owner,\s*\(owner\) => \{\s*if \(owner\) draft\.to = owner;/);
  });

  it("済みの 1 回きりは「済み」と出し、一時停止のボタンを出さない", () => {
    // 「済み」が最初（間に、目標が止まっている予定の「待機中」が入る）。
    expect(scheduleDialog).toMatch(/if \(task\.done\) return t\("schedule\.done"\);[\s\S]{0,400}if \(!task\.enabled\)/);
    expect(scheduleDialog).toMatch(/v-if="!task\.done"\s+:disabled="busy"\s+@click\.stop="toggleEnabled\(task\)"/);
  });
});

describe("目標のタブ", () => {
  it("押せる操作・状態・気づくべきことは純関数から引く", () => {
    expect(goalsPane).toContain('v-for="action in goalActions(selected.status)"');
    expect(goalsPane).toContain("$t(goalStatusKey(goal.status))");
    expect(goalsPane).toContain('v-for="attention in goalAttention(goal)"');
  });

  it("提案は日時と文を出してから、承認か却下を押させる", () => {
    const box = /data-goal-proposal([\s\S]*?)<\/div>\s*<\/div>/.exec(goalsPane);
    expect(box, "提案の枠が無い").not.toBeNull();
    expect(box![1]).toContain("dateTime(selected.pendingProposal.atMs)");
    expect(box![1]).toContain("selected.pendingProposal.message");
    expect(box![1]).toContain('@click="rejectProposal(selected)"');
    expect(box![1]).toContain('@click="approveProposal(selected)"');
  });

  it("承認の横で「今の会話に続ける」を選べる。既定は新しい会話で、付けた状態は端末に覚える", () => {
    const box = /data-goal-proposal([\s\S]*?)<\/div>\s*<\/div>/.exec(goalsPane);
    expect(box![1]).toMatch(/<input[^>]*v-model="settings\.proposalContinueSession"[^>]*type="checkbox"[^>]*data-proposal-continue/);
    expect(box![1]).toContain('$t("goals.proposalContinue")');
    // 付けた状態は端末に覚える（帯と同じ設定）。部品の中に別の状態を持たない。
    expect(goalsPane).not.toMatch(/continueSession = ref\(/);
    expect(ipcTs).toMatch(/call<void>\("approve_goal_proposal", \{ id, continueSession \}\)/);
    for (const [name, dict] of locales) {
      expect(at(dict, "goals.proposalContinue"), name).toBeTruthy();
      expect(at(dict, "goals.proposalContinueHint"), name).toBeTruthy();
    }
  });

  it("承認・削除・保存は予定の側も変えるので、親に取り直させる", () => {
    expect(goalsPane).toMatch(/run\(\(\) => ipc\.approveGoalProposal\(goal\.id, settings\.proposalContinueSession\), true\)/);
    expect(goalsPane).toMatch(/unbound = await ipc\.deleteGoal\(goal\.id\);\s*\}, true\)/);
    expect(goalsPane).toMatch(/updateGoal\(id, goalFormToDraft\(form\)\)\)\.movedSchedules;\s*\}, true\)/);
    expect(scheduleDialog).toMatch(/<GoalsPane[\s\S]{0,170}@changed="load"/);
  });

  it("完了の検査の承認は、コマンド行の原文を確認に出す", () => {
    const fn = /async function approveCheck\(goal: GoalView\): Promise<void> \{([\s\S]*?)\n\}/.exec(goalsPane);
    expect(fn![1]).toContain("doneCheckCommandLine(goal)");
    expect(fn![1]).toMatch(/if \(!ok\) return;\s*await run\(\(\) => ipc\.approveGoalCheck\(goal\.id\)\);/);
  });

  it("消した目標のメモは読みに行かない（読んでいる間に消えても、エラーを出さない）", () => {
    const watcher = /\(\) => selected\.value\?\.memoChars,([\s\S]*?)\n\);/.exec(goalsPane);
    expect(watcher![1]).toMatch(/\(chars\) => \{[\s\S]*?if \(chars === undefined\) return;[\s\S]*?loadMemo/);
    const load = /async function loadMemo[\s\S]*?\n\}/.exec(goalsPane);
    expect(load![0]).toMatch(/catch \(e\) \{[\s\S]*?if \(selectedId\.value !== id\) return;\s*error\.value/);
  });

  it("担当が追記しても、書きかけのメモは上書きしない", () => {
    expect(goalsPane).toMatch(/if \(selectedId\.value && !memoDirty\.value\) void loadMemo\(selectedId\.value\);/);
    expect(goalsPane).toMatch(/:disabled="busy \|\| !memoDirty \|\| memoChars > MAX_MEMO_CHARS"/);
  });
});

describe("サーヴァントで絞る", () => {
  const filter = read("../components/AgentFilter.vue");

  it("予定と目標は同じ 1 つの絞り込みを共有し、一覧は絞った側を描く", () => {
    expect(scheduleDialog).toContain('const filterAgent = ref("");');
    expect(scheduleDialog).toMatch(/<AgentFilter\s+v-model="filterAgent"/);
    expect(scheduleDialog).toMatch(/<GoalsPane[\s\S]{0,80}v-model:filter-agent="filterAgent"/);
    // 一覧は絞った後の予定から木を組んで描く（木の配線は scheduleTreeWiring.test.ts）。
    expect(scheduleDialog).toContain("agentScheduleTree(shownSchedules.value, state.goals, state.agents)");
    expect(scheduleDialog).toContain("onlyFor(schedules.value, filterAgent.value, (task) => task.to)");
    // 目標の一覧もサーヴァントごとに束ねる（担当 → 目標）。
    expect(goalsPane).toContain("goalTree(shownGoals.value, shownSuggestions.value, state.agents)");
    expect(goalsPane).toMatch(/<li v-for="group in goalGroups" :key="group\.agentId"[\s\S]{0,2600}<li v-for="goal in group\.items" :key="goal\.id">/);
    expect(goalsPane).toContain("onlyFor(goals.value, props.filterAgent, (goal) => goal.owner)");
    // 目標のタブは自分で状態を持たず、親へ返す。
    expect(goalsPane).toContain("@update:model-value=\"emit('update:filterAgent', $event)\"");
  });

  it("結び付いた予定の名指しと、予定のフォームの選択肢は絞らない（全体から引く）", () => {
    expect(goalsPane).toContain("props.schedules.filter((task) => task.goalId === goal.id)");
    expect(scheduleDialog).toContain("schedules.value.find((task) => task.id === selectedId.value)");
  });

  it("候補は前方一致の純関数から引き、画面全体を覆う層を作らない", () => {
    expect(filter).toContain("agentCandidates(props.agents, query.value)");
    expect(filter).not.toMatch(/fixed inset-0/);
    // 候補を押した瞬間に欄の blur が先に走ると、クリックが当たらない。
    expect(filter).toMatch(/role="listbox"[\s\S]{0,260}@mousedown\.prevent/);
    // 変換中の Enter と Esc は IME のもの。
    expect(filter).toMatch(/if \(event\.isComposing\) return;/);
  });

  it("村から消えた個体で絞ったままにしない", () => {
    expect(scheduleDialog).toMatch(/watch\(agents, \(list\) => \{\s*filterAgent\.value = keepSelection\(list, filterAgent\.value\);/);
  });
});

describe("実機の指摘から足した表示（2026-12-31）", () => {
  it("絞り込み中の新規作成は、その個体を宛先・担当に入れておく", () => {
    expect(scheduleDialog).toContain("Object.assign(draft, emptyDraft(), { to: filterAgent.value });");
    expect(goalsPane).toContain("Object.assign(form, emptyGoalForm(), { owner: props.filterAgent });");
  });

  it("目標が止まっている予定は、次回の時刻ではなく待機中と出す（済みの次・一時停止より前）", () => {
    expect(scheduleDialog).toMatch(
      /if \(task\.done\) return t\("schedule\.done"\);[\s\S]{0,260}if \(task\.enabled && goalBlocks\(task\)\) return t\("schedule\.goalHeld"\);\s*if \(!task\.enabled\)/,
    );
    expect(scheduleDialog).toMatch(/return goal !== undefined && goal\.status\.kind !== "active";/);
  });

  it("天井か期限で止まった目標に、戻す手順を出す", () => {
    expect(goalsPane).toMatch(/v-if="resumeHintKey\(selected\)"[^>]*data-goal-resume-hint/);
  });
});
