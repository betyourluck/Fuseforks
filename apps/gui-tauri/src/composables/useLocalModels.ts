/**
 * ローカルのモデル（Spec 86 P2）の投影。真実はホストの `local_llm::manage` が持ち、ここは写し。
 *
 * 取得はダイアログを閉じても続くので、進みは**部品の外**に置く（閉じる確認と、開き直した画面が同じ値を読む）。
 */
import { listen } from "@tauri-apps/api/event";
import { computed, ref } from "vue";

import * as ipc from "../lib/ipc";
import type { LocalDownload, LocalLlmView } from "../types";

/** ホストが送るイベント名。Rust の `state.rs` の `LOCAL_DOWNLOAD_EVENT` と同じ（走査テストが突き合わせる）。 */
export const LOCAL_DOWNLOAD_EVENT = "local-llm://download";

const view = ref<LocalLlmView | null>(null);
const download = ref<LocalDownload | null>(null);
let latest = 0;

/** 手元の一覧を読み直す（外へ出ない）。追い越された古い応答は捨てる。 */
async function refresh(): Promise<void> {
  const mine = ++latest;
  const next = await ipc.getLocalLlm();
  if (mine !== latest) return;
  view.value = next;
  download.value = next.download;
}

/** イベント 1 つを写す。終わったら一覧も読み直す（モデルが増えた・推論サーバーが入った）。 */
export function applyLocalDownload(next: LocalDownload | null): void {
  const finished = download.value?.state === "running" && next?.state !== "running";
  download.value = next;
  if (finished) void refresh().catch(() => {});
}

/** 進みの購読を始める。戻り値は解除。`App.vue` が 1 回だけ呼ぶ。 */
export function listenLocalDownloads(): Promise<() => void> {
  return listen<LocalDownload | null>(LOCAL_DOWNLOAD_EVENT, (e) => applyLocalDownload(e.payload));
}

const downloading = computed(() => download.value?.state === "running");

export function useLocalModels() {
  return { view, download, downloading, refresh };
}
