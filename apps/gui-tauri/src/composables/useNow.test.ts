import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { NOW_TICK_MS, acquireNowClock, nowClockRunning, releaseNowClock } from "./useNow";

describe("相対表示の時計", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date(2026, 11, 14, 10, 0, 0));
  });

  afterEach(() => {
    // 前のテストの読み手を残さない（時計は module に 1 つ）。
    while (nowClockRunning()) releaseNowClock();
    vi.useRealTimers();
  });

  it("読む部品が無い間は動かない", () => {
    expect(nowClockRunning()).toBe(false);
  });

  it("最初の読み手で動き、最後の読み手が外れたら止まる", () => {
    acquireNowClock();
    acquireNowClock();
    expect(nowClockRunning()).toBe(true);
    releaseNowClock();
    expect(nowClockRunning()).toBe(true);
    releaseNowClock();
    expect(nowClockRunning()).toBe(false);
  });

  it("間隔ごとに今の時刻へ進む", () => {
    const now = acquireNowClock();
    const start = now.value;
    vi.advanceTimersByTime(NOW_TICK_MS);
    expect(now.value).toBe(start + NOW_TICK_MS);
  });

  it("止まっていた間に古くなった値は、読み始めるときに取り直す", () => {
    const first = acquireNowClock();
    releaseNowClock();
    vi.setSystemTime(new Date(2026, 11, 14, 12, 0, 0));
    const again = acquireNowClock();
    expect(again.value).toBe(new Date(2026, 11, 14, 12, 0, 0).getTime());
    expect(first.value).toBe(again.value);
  });

  it("余分に読み終えても数は負にならない（次の読み手でまた動く）", () => {
    releaseNowClock();
    releaseNowClock();
    acquireNowClock();
    expect(nowClockRunning()).toBe(true);
  });
});
