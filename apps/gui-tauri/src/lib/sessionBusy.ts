/**
 * 会話一覧の「処理中」の取り直し（Spec 79 D5）。
 *
 * 材料はコアの `list_busy_sessions`（削除を `SESSION_BUSY` で断るのと同じ `SessionRefs` の表）**だけ**。
 * 画面が持つ `typingSession` は返事を生成している最中しか数えず、受信箱で待つ依頼や確認待ちの計画を
 * 落とすので、ここからは作らない（印が無いのに断られる形になる）。
 *
 * 参照を手放す経路の多くはイベントを出さないので、イベントでは拾わず**一覧が開いている間だけ**
 * 一定の間隔で取り直す。閉じたら `stop` で止める（開いていない画面のために IPC を叩き続けない）。
 */

/** 取り直す間隔。終わった処理の印が外れるまでの遅れの上限。 */
export const BUSY_POLL_MS = 2000;

export interface BusyPoller {
  /** すぐに 1 回取り直す（開いた直後・削除が断られた直後）。 */
  refresh(): Promise<void>;
  /** 取り直しを止める。2 回呼んでもよい。 */
  stop(): void;
}

/**
 * 取り直しを始める。始めた時点で 1 回取り、以後 `intervalMs` ごとに取る。
 *
 * - 取り直しが重ならない（前の 1 回が返るまで次を投げない）
 * - 失敗した回は前の写しを残す（2 秒ごとの失敗で通知を積まない — 呼び出し側は失敗を伝えない口を渡す）
 * - `stop` の後に返った結果は捨てる
 */
export function startBusyPolling(
  fetch: () => Promise<string[]>,
  onUpdate: (ids: Set<string>) => void,
  intervalMs: number = BUSY_POLL_MS,
): BusyPoller {
  let stopped = false;
  let inFlight: Promise<void> | null = null;

  const refresh = (): Promise<void> => {
    if (stopped) return Promise.resolve();
    if (inFlight) return inFlight;
    inFlight = (async () => {
      try {
        const ids = await fetch();
        if (!stopped) onUpdate(new Set(ids));
      } catch {
        // 前の写しを残す。
      } finally {
        inFlight = null;
      }
    })();
    return inFlight;
  };

  const timer = setInterval(() => void refresh(), intervalMs);
  void refresh();

  return {
    refresh,
    stop() {
      stopped = true;
      clearInterval(timer);
    },
  };
}
