/**
 * 会話一覧の「処理中」の取り直し（Spec 79 D5）。
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { startBusyPolling } from "./sessionBusy";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("startBusyPolling", () => {
  it("始めた時点で 1 回取り、以後は間隔ごとに取る", async () => {
    const fetch = vi.fn(async () => ["s1"]);
    const seen: Set<string>[] = [];
    const poller = startBusyPolling(fetch, (ids) => seen.push(ids), 2000);
    await vi.advanceTimersByTimeAsync(0);
    expect(fetch).toHaveBeenCalledTimes(1);
    expect([...seen[0]!]).toEqual(["s1"]);
    await vi.advanceTimersByTimeAsync(4000);
    expect(fetch).toHaveBeenCalledTimes(3);
    poller.stop();
  });

  it("止めたら取らず、止めた後に返った結果も捨てる", async () => {
    let release: (ids: string[]) => void = () => {};
    const fetch = vi.fn(
      () =>
        new Promise<string[]>((resolve) => {
          release = resolve;
        }),
    );
    const onUpdate = vi.fn();
    const poller = startBusyPolling(fetch, onUpdate, 2000);
    poller.stop();
    release(["late"]);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(onUpdate).not.toHaveBeenCalled();
  });

  it("前の 1 回が返るまで次を投げない", async () => {
    let release: (ids: string[]) => void = () => {};
    const fetch = vi.fn(
      () =>
        new Promise<string[]>((resolve) => {
          release = resolve;
        }),
    );
    const poller = startBusyPolling(fetch, () => {}, 2000);
    await vi.advanceTimersByTimeAsync(6000);
    expect(fetch).toHaveBeenCalledTimes(1);
    release([]);
    await vi.advanceTimersByTimeAsync(2000);
    expect(fetch).toHaveBeenCalledTimes(2);
    poller.stop();
  });

  it("失敗した回は前の写しを残す（onUpdate を呼ばない）", async () => {
    const fetch = vi
      .fn<() => Promise<string[]>>()
      .mockResolvedValueOnce(["s1"])
      .mockRejectedValueOnce(new Error("ipc"));
    const onUpdate = vi.fn();
    const poller = startBusyPolling(fetch, onUpdate, 2000);
    await vi.advanceTimersByTimeAsync(2000);
    expect(fetch).toHaveBeenCalledTimes(2);
    expect(onUpdate).toHaveBeenCalledTimes(1);
    poller.stop();
  });

  it("refresh はその場で取り直す", async () => {
    const fetch = vi.fn(async () => []);
    const poller = startBusyPolling(fetch, () => {}, 2000);
    await vi.advanceTimersByTimeAsync(0);
    await poller.refresh();
    expect(fetch).toHaveBeenCalledTimes(2);
    poller.stop();
  });
});
