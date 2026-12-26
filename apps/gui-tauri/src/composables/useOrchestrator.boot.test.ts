/**
 * 起動ハンドシェイク（boot_status 待ち）のテスト。
 *
 * バックエンドの初期化はバックグラウンドで走り、完了までは他のコマンドを
 * 呼んではいけない（状態未登録で失敗する）。init() が `ready` を確認するまで
 * 一切のデータ取得を始めないこと、失敗が BOOT_FAILED として表面化することを固定する。
 */
import { describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({
  bootStatus: vi.fn(),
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
  listMessages: vi.fn(async () => []),
  listActivity: vi.fn(async () => []),
  listPlanWaves: vi.fn(async () => []),
  workspacePath: vi.fn(async () => "C:\\workspace"),
  currentSession: vi.fn(async () => "session_1"),
  getLanguage: vi.fn(async () => "ja"),
  listCommandRequests: vi.fn(async () => []),
  getUserName: vi.fn(async () => null),
  getUserIcon: vi.fn(async () => null),
  // Spec 53。起動直後のスイッチは必ず OFF、既定の検証役は「なし」。
  getPlanReviewBypass: vi.fn(async () => false),
  getRunApproval: vi.fn(async () => "required"),
  setRunApproval: vi.fn(async () => undefined),
  getDefaultVerifier: vi.fn(async () => null),
  // 扉（Spec 25）。既定は OFF なので、起動直後の素の村はこの形。
  mcpHostStatus: vi.fn(async () => ({
    enabled: false,
    listening: false,
    port: 39641,
    token: null,
    blocked: null,
    lastError: null,
  })),
  // 外部クライアントの呼び名とアイコン（Spec 25）。既定はどちらも未設定。
  getExternalName: vi.fn(async () => null),
  getExternalIcon: vi.fn(async () => null),
  getStartupSettings: vi.fn(async () => ({ minimizeToTray: false, batchStartOnLaunch: false })),
  listSessions: vi.fn(async () => []),
  getAgentIcon: vi.fn(async () => null),
}));

vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));

vi.mock("../lib/ipc", () => ({
  ...h,
  toErrorPayload: (error: unknown) => error,
}));

import { useOrchestrator } from "./useOrchestrator";

describe("起動ハンドシェイク", () => {
  it("バックエンドの初期化失敗は BOOT_FAILED として表面化し、データ取得を始めない", async () => {
    h.bootStatus.mockResolvedValueOnce({
      ready: false,
      error: "MCP の設定が壊れています",
    });

    const orchestrator = useOrchestrator();
    await orchestrator.init();

    expect(orchestrator.state.ready).toBe(false);
    expect(orchestrator.state.initError?.code).toBe("BOOT_FAILED");
    expect(orchestrator.state.initError?.detail).toContain("MCP");
    expect(h.listAgents).not.toHaveBeenCalled();
  });

  // Spec 64 D3。村を別のプロセスが開いているときは「再起動してください」では直らないので、
  // errorCode の印で文言を変える。印の無い失敗は今までどおりの文言。
  it("VILLAGE_LOCKED の印があるときだけ「別のプロセスが開いています」の文言になる", async () => {
    h.bootStatus.mockResolvedValueOnce({
      ready: false,
      error: "この村は別のプロセスが開いています（Fuseforks の GUI か、fuseforks-cli）: C:\\ws\\.fuseforks.lock",
      errorCode: "VILLAGE_LOCKED",
    });

    const orchestrator = useOrchestrator();
    await orchestrator.init();

    expect(orchestrator.state.initError?.code).toBe("BOOT_FAILED");
    expect(orchestrator.state.initError?.message).toContain("別のプロセス");
    expect(orchestrator.state.initError?.message).not.toContain("再起動");
    expect(orchestrator.state.initError?.detail).toContain(".fuseforks.lock");
    expect(h.listAgents).not.toHaveBeenCalled();
  });

  it("ready が返るまで待ってから読み込みを始める", async () => {
    // 1 回目は準備中 → 2 回目で完了。ポーリングを 1 周は回す。
    h.bootStatus
      .mockResolvedValueOnce({ ready: false, error: null })
      .mockResolvedValue({ ready: true, error: null });

    const orchestrator = useOrchestrator();
    await orchestrator.init();

    expect(h.bootStatus.mock.calls.length).toBeGreaterThanOrEqual(2);
    expect(orchestrator.state.ready).toBe(true);
    expect(orchestrator.state.initError).toBeNull();
    expect(h.listAgents).toHaveBeenCalled();
  }, 10_000);
});
