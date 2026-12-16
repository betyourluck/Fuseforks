/**
 * OS の通知を出す口（2026-12-07）。**出すかの判断はここに置かない**（`lib/osNotice.ts`）—
 * ここは権限を確かめて Rust の口を呼ぶだけで、テストでは走らない。
 *
 * **出すのはプラグインではなく Rust の口**（`show_os_notice` → `os_notice.rs`、2026-12-17）—
 * プラグインのデスクトップ実装は押されたことを捨てるので、押したら窓を前面へ戻せなかった。
 * 権限の確認だけはプラグインの口のまま。
 *
 * 権限は出す直前に確かめる。Windows と Linux は常に許可済みで、macOS は初回だけ OS が尋ねる。
 * **許可が取れたときだけ覚える** — 断られた答えを覚えると、後から OS の設定で許可しても
 * 再起動するまで鳴らない。失敗は画面の通知にしない（通知のための通知が積まれる）。
 */
import { isPermissionGranted, requestPermission } from "@tauri-apps/plugin-notification";
import { showOsNotice } from "./ipc";

let granted = false;

async function ensurePermission(): Promise<boolean> {
  if (granted) return true;
  granted = (await isPermissionGranted()) || (await requestPermission()) === "granted";
  return granted;
}

/** 通知を出す。見出しと本文は呼び手が組んだものだけ（本文は答えの先頭の平文 — `lib/osNotice.ts`）。 */
export async function sendOsNotice(title: string, body?: string): Promise<void> {
  try {
    if (await ensurePermission()) await showOsNotice(title, body ?? null);
  } catch (error) {
    console.warn("[osNotify] OS の通知を出せませんでした:", error);
  }
}
