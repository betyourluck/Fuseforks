/**
 * 会話一覧（Spec 79）の配線を字面で留める。部品をマウントする土台が無いので、規則は純関数の単体
 * （`sessionList.test.ts` / `sessionBusy.test.ts`）、部品がその規則を使っていることはここで見る。
 *
 * - 削除の `disabled` と「処理中」の印は `list_busy_sessions` の写し（`busyIds`）**だけ**から作る。
 *   `typingSession` から作ると、受信箱で待つ依頼や確認待ちの計画を数えず、印が無いのに断られる
 * - 取り直しは一覧が開いている間だけ（開いたら始め、閉じたら止める）
 * - 一覧の組み立ては `buildSessionList` の 1 実装（部品の中で並べ直さない）
 * - 行のクリックは選ぶだけで、開くのはダブルクリックか「開く」
 */
import { describe, expect, it } from "vitest";

import { DATE_BUCKETS } from "./sessionList";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";
// @ts-expect-error 同上
import { fileURLToPath } from "node:url";

function source(path: string): string {
  return readFileSync(fileURLToPath(new URL(path, import.meta.url)), "utf8");
}

/** コメントを落とす（走査テストはコメントも読むので、注記の字面で当たらないように）。 */
function code(text: string): string {
  return text
    .replace(/<!--[\s\S]*?-->/g, "")
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/^\s*\/\/.*$/gm, "");
}

const dialog = code(source("../components/SessionDialog.vue"));

describe("会話一覧の配線（Spec 79）", () => {
  it("処理中の材料に typingSession を使わない", () => {
    expect(dialog).not.toContain("typingSession");
  });

  it("削除ボタンの disabled は busyIds から作る", () => {
    const marker = dialog.indexOf("data-session-delete");
    expect(marker).toBeGreaterThan(0);
    const block = dialog.slice(dialog.lastIndexOf("<button", marker), marker);
    expect(block).toContain(':disabled="busy || isBusy(selected.id)"');
    expect(dialog).toMatch(/function isBusy\(sessionId: string\): boolean \{\s*return busyIds\.value\.has\(sessionId\);/);
  });

  it("busyIds を書くのは取り直しの結果だけ", () => {
    const writes = dialog.match(/busyIds\.value\s*=/g) ?? [];
    expect(writes).toHaveLength(1);
    expect(dialog).toMatch(/startBusyPolling\(\s*\(\) => orchestrator\.busySessions\(\),\s*\(ids\) => \{\s*busyIds\.value = ids;/);
  });

  it("取り直しは開いたら始め、閉じたら止める", () => {
    const mounted = dialog.slice(dialog.indexOf("onMounted("), dialog.indexOf("onUnmounted("));
    expect(mounted).toContain("startBusyPolling(");
    const unmounted = dialog.slice(dialog.indexOf("onUnmounted("));
    expect(unmounted.slice(0, 120)).toContain("poller?.stop()");
  });

  it("一覧は buildSessionList で組み、行のクリックは選ぶだけ", () => {
    expect(dialog).toContain("buildSessionList(sessions.value");
    const row = dialog.slice(dialog.indexOf("data-session-row"), dialog.indexOf("data-session-row") + 200);
    expect(row).toContain('@click="select(row.session.id)"');
    expect(row).toContain('@dblclick="open(row.session.id)"');
  });

  it("プレビューは一覧に居る会話だけ読む（消した直後に SESSION_NOT_FOUND を出さない）", () => {
    // 削除は一覧を取り直してから戻る。選択の付け替えはその後なので、間に watch が
    // 「選択は同じ id・updatedAt だけが消えた」として動き、消えた会話を読みに行っていた。
    const start = dialog.indexOf("orchestrator.sessionPreview(");
    expect(start).toBeGreaterThan(0);
    const watchBody = dialog.slice(dialog.lastIndexOf("watch(", start), start);
    expect(watchBody).toContain("previewTarget(id, sessions.value)");
    expect(dialog.slice(start, start + 60)).toContain("orchestrator.sessionPreview(target)");
  });

  it("body へ出す（会話ペインの container query が fixed の基準を作り、880px が切れる）", () => {
    expect(dialog).toContain('<Teleport to="body">');
  });

  it("busySessions は guard を通さない（2 秒ごとの失敗で通知を積まない）", () => {
    const orchestrator = code(source("../composables/useOrchestrator.ts"));
    const body = orchestrator.slice(orchestrator.indexOf("busySessions(): Promise<string[]>"));
    expect(body.slice(0, 120)).toContain("return ipc.listBusySessions();");
  });
});

describe("日付の見出しの辞書（実行時に組む鍵なので字面の網に掛からない）", () => {
  it.each(["ja", "en", "zh-Hans"])("%s: 見出し 4 つの鍵がある", (lang) => {
    const dict = JSON.parse(source(`../locales/${lang}.json`)) as {
      session: { bucket: Record<string, string> };
    };
    expect(Object.keys(dict.session.bucket).sort()).toEqual([...DATE_BUCKETS].sort());
  });
});
