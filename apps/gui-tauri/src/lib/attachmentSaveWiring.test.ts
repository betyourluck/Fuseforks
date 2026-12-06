/**
 * 会話ペインの「保存…」の**配線**を機械で留める（2026-12-07）。
 *
 * 守りたいのは 2 つ。
 * 1. **保存先のパスは画面を通らない** — IPC `save_attachment_as` は id と表示名だけを受け、
 *    保存ダイアログは Rust 側で開く。引数にパスが生えると、画面から任意の場所へ書ける口になる
 *    （型検査は通る）。
 * 2. 会話ペインの添付の下と拡大表示の両方が同じ 1 本（`orchestrator.saveAttachment`）を呼ぶ。
 */
import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";
// @ts-expect-error 同上
import { fileURLToPath } from "node:url";

function read(rel: string): string {
  return readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8");
}

const commands = read("../../src-tauri/src/commands.rs");
const libRs = read("../../src-tauri/src/lib.rs");
const ipc = read("./ipc.ts");
const orchestrator = read("../composables/useOrchestrator.ts");
const panel = read("../components/ChatPanel.vue");
const preview = read("../components/ImagePreview.vue");

describe("添付の「保存…」の配線", () => {
  it("IPC は id と表示名だけを受け、パスを受け取らない", () => {
    const signature = /pub async fn save_attachment_as\(([\s\S]*?)\) -> CoreResult<AttachmentSaveOutcome>/.exec(
      commands,
    );
    expect(signature, "commands.rs に save_attachment_as が無い").not.toBeNull();
    // 引数は 1 行に 1 つ（型の中のカンマ `State<'_, AppState>` で割らない）。
    const params = [...signature![1].matchAll(/^\s*(\w+):/gm)].map((m) => m[1]);
    expect(params).toEqual(["app", "state", "id", "file_name"]);
    // 保存ダイアログを Rust 側で開いている。
    expect(commands).toMatch(/\.dialog\(\)\s*\.file\(\)[\s\S]*?\.save_file\(/);
    expect(libRs).toContain("commands::save_attachment_as,");
    expect(ipc).toMatch(/call<AttachmentSaveOutcome>\("save_attachment_as", \{ id, fileName \}\)/);
  });

  it("orchestrator.saveAttachment が結果を通知へ写す（保存した / 削除済み / 取り消しは黙る）", () => {
    const body = /async saveAttachment\([\s\S]*?\n {4}\},/.exec(orchestrator);
    expect(body, "useOrchestrator に saveAttachment が無い").not.toBeNull();
    expect(body![0]).toContain("ipc.saveAttachmentAs(id, fileName)");
    expect(body![0]).toMatch(/outcome === "saved"[\s\S]*?pushToast\("info"/);
    expect(body![0]).toMatch(/outcome === "missing"[\s\S]*?chat\.attachmentDeleted/);
    expect(body![0]).not.toMatch(/cancelled[\s\S]*?pushToast/);
  });

  it("会話ペインの添付の下に「保存…」がある", () => {
    expect(panel).toMatch(/data-attachment-save[\s\S]*?@click="orchestrator\.saveAttachment\(att\.id, att\.fileName\)"/);
  });

  it("拡大表示にも「保存…」があり、同じ 1 本を呼ぶ", () => {
    expect(preview).toMatch(/data-image-preview-save[\s\S]*?@click="emit\('save'\)"/);
    expect(panel).toMatch(/@save="orchestrator\.saveAttachment\(preview\.id, preview\.name\)"/);
  });

  /** `marker` を持つ <button …> から </button> まで。 */
  function buttonOf(source: string, marker: string): string {
    const at = source.indexOf(marker);
    expect(at, `${marker} が無い`).toBeGreaterThanOrEqual(0);
    const start = source.lastIndexOf("<button", at);
    return source.slice(start, source.indexOf("</button>", at));
  }

  it("「入力欄へ」と「保存」は 1 つの行に並ぶ（2026-12-07 実機）", () => {
    const row = panel.indexOf("data-attachment-actions");
    expect(row, "並びの行が無い").toBeGreaterThanOrEqual(0);
    const rowEnd = panel.indexOf("</div>", panel.indexOf("data-attachment-save", row));
    const inside = panel.slice(row, rowEnd);
    expect(inside).toContain("data-reattach");
    expect(inside).toContain("data-attachment-save");
  });

  it("「保存」はアイコンだけで、名前は aria-label が持つ（会話ペインと拡大表示の両方）", () => {
    for (const button of [
      buttonOf(panel, "data-attachment-save"),
      buttonOf(preview, "data-image-preview-save"),
    ]) {
      expect(button).toContain(`:aria-label="$t('chat.saveAttachment')"`);
      expect(button).not.toContain("{{");
    }
  });
});
