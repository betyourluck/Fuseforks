/**
 * コマンド承認の投影（Spec 20）。
 *
 * 画面は `state.commandRequests` から一覧とバッジを描くので、**投影が古いまま
 * 残ると「承認したのに消えない」**、**失敗したのに消えると「却下できたように
 * 見える」**になる。どちらもコアのテストでは出ない（コアは正しく動いている）。
 *
 * **並び順は問わない。** 一覧の並びは実機の溜まり方を見てから決める（Spec の
 * Notes 2）ので、テストが先に順序を固定すると、決めた時点で壊れるのはテスト側。
 */
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { CommandPolicyView, CoreEvent } from "../types";

const view = (pending: string[], broken = false): CommandPolicyView => ({
  agentId: "agent_a",
  name: "ザリ",
  pending: pending.map((command) => ({
    command,
    args: ["log"],
    firstRequestedAtMs: 1,
    count: 1,
  })),
  broken,
  stoppedForApproval: false,
});

const h = vi.hoisted(() => ({
  bootStatus: vi.fn(async () => ({ ready: true, error: null })),
  listAgents: vi.fn(async () => []),
  listTopology: vi.fn(async () => []),
  listTopologyPositions: vi.fn(async () => ({})),
  listModelTemplates: vi.fn(async () => []),
  listRoles: vi.fn(async () => []),
  // Spec 51。refreshAll が list_groups も引くので、無いと起動の網に掛かる（意図した網）。
  listGroups: vi.fn(async () => []),
  listJudges: vi.fn(async () => []),
  listSkills: vi.fn(async () => []),
  listRagSources: vi.fn(async () => []),
  getAgentIcon: vi.fn(async () => null),
  listMessages: vi.fn(async () => []),
  listActivity: vi.fn(async () => []),
  listPlanWaves: vi.fn(async () => []),
  tokenUsage: vi.fn(async () => ({})),
  workspacePath: vi.fn(async () => "C:\workspace"),
  currentSession: vi.fn(async () => "session_1"),
  getLanguage: vi.fn(async () => "ja"),
  getUserName: vi.fn(async () => null),
  getUserIcon: vi.fn(async () => null),
  listSessions: vi.fn(async () => []),
  listCommandRequests: vi.fn(),
  approveCommand: vi.fn(),
  rejectCommand: vi.fn(),
  /** `listen` で捕まえたイベントハンドラ。ここへ流し込んで検証する。 */
  handler: null as ((e: { payload: CoreEvent }) => void) | null,
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (_name: string, cb: (e: { payload: CoreEvent }) => void) => {
    h.handler = cb;
    return () => {};
  }),
}));

vi.mock("../lib/ipc", () => ({
  ...h,
  toErrorPayload: (error: unknown) => ({
    code: "TEST",
    message: String(error),
    detail: null,
    agentId: null,
    retryable: false,
  }),
}));

import { useOrchestrator } from "./useOrchestrator";

describe("コマンド承認の投影", () => {
  beforeEach(async () => {
    vi.clearAllMocks();
    h.listCommandRequests.mockResolvedValue([view(["git", "curl"])]);
    // `listen` の登録は init() で起きる。イベント経路を検証するので通しておく。
    await useOrchestrator().init();
  });

  it("引き直すと一覧が投影に載る", async () => {
    const orchestrator = useOrchestrator();
    await expect(orchestrator.refreshCommandRequests()).resolves.toBe(true);
    expect(orchestrator.state.commandRequests[0].pending).toHaveLength(2);
  });

  it("承認すると一覧を引き直す（承認したものが消える）", async () => {
    const orchestrator = useOrchestrator();
    await orchestrator.refreshCommandRequests();

    h.approveCommand.mockResolvedValue("applied");
    h.listCommandRequests.mockResolvedValue([view(["curl"])]);

    await expect(
      orchestrator.approveCommand("agent_a", "git", ["log"], true),
    ).resolves.toBe("applied");
    expect(h.approveCommand).toHaveBeenCalledWith("agent_a", "git", ["log"], true);
    expect(orchestrator.state.commandRequests[0].pending).toHaveLength(1);
  });

  it("`notFound` はそのまま返る（画面が告げるため）", async () => {
    const orchestrator = useOrchestrator();
    h.approveCommand.mockResolvedValue("notFound");
    await expect(
      orchestrator.approveCommand("agent_a", "git", ["log"], false),
    ).resolves.toBe("notFound");
  });

  it("失敗したら null で、投影は引き直した内容のまま", async () => {
    const orchestrator = useOrchestrator();
    await orchestrator.refreshCommandRequests();

    h.rejectCommand.mockRejectedValueOnce(new Error("書けません"));
    await expect(
      orchestrator.rejectCommand("agent_a", "git", ["log"], false),
    ).resolves.toBeNull();
    // 失敗したのだから、判断待ちは消えていない。
    expect(orchestrator.state.commandRequests[0].pending).toHaveLength(2);
  });

  it("`run` が呼ばれたら引き直す（バッジが開かなくても動く）", async () => {
    const orchestrator = useOrchestrator();
    await orchestrator.refreshCommandRequests();
    h.listCommandRequests.mockClear();

    // 実機の指摘（2026-08-05）— 引き直しが起動時と承認後しか無かったので、
    // サーヴァントが積んでも件数が動かなかった。
    h.handler?.({
      payload: { type: "toolInvoked", agentId: "agent_a", tool: "run", ok: true, reason: { kind: "excluded" }, callId: 41, round: 1, sessionId: "s1" },
    });
    await Promise.resolve();
    expect(h.listCommandRequests).toHaveBeenCalledTimes(1);
  });

  it("`run` 以外のツールでは引き直さない（判断待ちは増えない）", async () => {
    const orchestrator = useOrchestrator();
    await orchestrator.refreshCommandRequests();
    h.listCommandRequests.mockClear();

    h.handler?.({
      payload: { type: "toolInvoked", agentId: "agent_a", tool: "grep", ok: true, reason: { kind: "excluded" }, callId: 42, round: 1, sessionId: "s1" },
    });
    await Promise.resolve();
    expect(h.listCommandRequests).not.toHaveBeenCalled();
  });

  it("ツール行は、中身を引く鍵 callId をイベントから写して持つ（Spec 57）", () => {
    const orchestrator = useOrchestrator();
    // 会話ペインのツール行は開いている会話の分だけ積む（Spec 75 D10）ので、開いている会話で撃つ。
    h.handler?.({
      payload: { type: "toolInvoked", agentId: "agent_a", tool: "grep", ok: true, reason: { kind: "omitted" }, callId: 77, round: 1, sessionId: orchestrator.state.currentSessionId },
    });
    // 写し忘れると、行は出るのに開いても何も引けない（型検査は `callId: 0` の直書きでも通る）。
    const runs = orchestrator.state.toolRuns;
    expect(runs[runs.length - 1]?.callId).toBe(77);
  });

  it("読めなかった個体は broken のまま運ぶ（既定で埋めない）", async () => {
    const orchestrator = useOrchestrator();
    h.listCommandRequests.mockResolvedValue([view([], true)]);
    await orchestrator.refreshCommandRequests();

    const [only] = orchestrator.state.commandRequests;
    expect(only.broken).toBe(true);
    expect(only.pending).toHaveLength(0);
  });
});
