/**
 * OS の通知の**配線**を機械で留める（2026-12-07）。
 *
 * 規則は `lib/osNotice.ts`。ここで留めるのは、部品（Rust のプラグイン・画面の権限・JS の口）と
 * イベントの受け口と設定がつながっていること。どれが欠けても**黙って鳴らない**（型検査は通る）。
 * 辞書の鍵は実行時に組む（`osNoticeKey`）ので、`usedKeys.test.ts` の字面の網には掛からない —
 * ここで 3 言語を突き合わせる。
 */
import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";
// @ts-expect-error 同上
import { fileURLToPath } from "node:url";

function read(rel: string): string {
  return readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8");
}

const cargo = read("../../src-tauri/Cargo.toml");
const libRs = read("../../src-tauri/src/lib.rs");
const capability = JSON.parse(read("../../src-tauri/capabilities/default.json")) as {
  permissions: unknown[];
};
const pkg = JSON.parse(read("../../package.json")) as { dependencies: Record<string, string> };
const orchestrator = read("../composables/useOrchestrator.ts");
const uiSettings = read("../composables/useUiSettings.ts");
const settingsDialog = read("../components/SettingsDialog.vue");
const locales = ["ja", "en", "zh-Hans"].map(
  (name) =>
    [name, JSON.parse(read(`../locales/${name}.json`)) as Record<string, Record<string, string>>] as const,
);

describe("OS の通知の配線", () => {
  it("Rust のプラグインを登録し、画面に通知の権限を渡している", () => {
    expect(cargo).toMatch(/^tauri-plugin-notification = "2"$/m);
    expect(libRs).toContain(".plugin(tauri_plugin_notification::init())");
    expect(capability.permissions).toContain("notification:default");
    expect(pkg.dependencies).toHaveProperty("@tauri-apps/plugin-notification");
  });

  it("イベントの受け口が全部のイベントを通知の判断へ通す", () => {
    const body = /function applyEvent\(event: CoreEvent\): void \{\n {2}notifyOs\(event\);/.exec(orchestrator);
    expect(body, "applyEvent の先頭で notifyOs を呼んでいない").not.toBeNull();
  });

  it("通知は設定が ON で、窓が前面に無いときだけ出す", () => {
    const fn = /function notifyOs\(event: CoreEvent\): void \{[\s\S]*?\n\}/.exec(orchestrator);
    expect(fn, "notifyOs が無い").not.toBeNull();
    expect(fn![0]).toContain("osNoticeFor(event)");
    expect(fn![0]).toContain("uiSettings.osNotifications");
    expect(fn![0]).toMatch(/isBackground\(typeof document === "undefined" \? undefined : document\)/);
    expect(fn![0]).toContain("sendOsNotice(");
    // 答えの本文は noticeBody が組み、開いていない会話の答えは session_preview から引く。
    expect(fn![0]).toMatch(/noticeBody\(event, ipc\.sessionPreview\)\.then\(\(body\) => sendOsNotice\(title, body\)\)/);
    // 先頭で全イベントを通すので、ここの例外が後ろの処理（発話・投影）を止めない形にする。
    expect(fn![0]).toMatch(/\{\n {2}try \{[\s\S]*\} catch \(error\) \{/);
  });

  it("通知を出す口は本文を Rust の口へ渡し、プラグインでは出さない", () => {
    const notify = read("./osNotify.ts");
    expect(notify).toContain("export async function sendOsNotice(title: string, body?: string)");
    expect(notify).toContain("await showOsNotice(title, body ?? null)");
    // プラグインの sendNotification は押されたことを捨てる（窓を前面へ戻せない）。
    expect(notify).not.toMatch(/\bsendNotification\b/);
    expect(read("./ipc.ts")).toContain('call<void>("show_os_notice", { title, body })');
  });

  it("通知を押したら窓を前面へ戻す（Windows と XDG）", () => {
    const rs = read("../../src-tauri/src/os_notice.rs");
    const win = /#\[cfg\(windows\)\]\nmod platform \{[\s\S]*?\n\}/.exec(rs);
    expect(win, "Windows の腕が無い").not.toBeNull();
    expect(win![0]).toMatch(/\.on_activated\(move \|_action\| \{\n\s*super::note_activated\("windows"\);\n\s*crate::tray::show_main\(&handle\);/);
    const xdg = /#\[cfg\(all\(unix, not\(target_os = "macos"\)\)\)\]\nmod platform \{[\s\S]*?\n\}/.exec(rs);
    expect(xdg, "XDG の腕が無い").not.toBeNull();
    expect(xdg![0]).toContain(".action(super::DEFAULT_ACTION, super::DEFAULT_ACTION)");
    expect(xdg![0]).toMatch(/if super::is_body_click\(action\) \{\n\s*super::note_activated\("xdg"\);\n\s*crate::tray::show_main\(&handle\);/);
    const lib = read("../../src-tauri/src/lib.rs");
    expect(lib).toContain("commands::show_os_notice,");
  });

  it("設定は既定 ON で、ユーザーインターフェースのページから切れる", () => {
    expect(uiSettings).toMatch(/const DEFAULTS: UiSettings = \{[\s\S]*?osNotifications: true,/);
    expect(settingsDialog).toContain('v-model="settings.osNotifications"');
  });

  it("3 言語に通知の文がある", () => {
    for (const [name, dict] of locales) {
      for (const key of ["answered", "approval", "planReview"]) {
        expect(dict.osNotice?.[key], `${name}: osNotice.${key}`).toMatch(/\{name\}/);
      }
    }
  });
});
