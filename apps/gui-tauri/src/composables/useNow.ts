/**
 * 相対表示（「36 分前」）を進める、画面に 1 つだけの時計。
 *
 * # なぜ 1 つにまとめ、部品の側で読むのか
 *
 * 会話ペイン（`ChatPanel.vue`）は 1 部品で、テンプレートが「今の時刻」を読むと
 * 時計が進むたびに会話全体（Markdown の v-html を含む最大 500 行）が描き直される。
 * 時刻を出す小さな部品（`RelativeTime.vue`）だけがこの時計を読めば、
 * 進むたびに描き直すのは時刻の span だけで済む。
 *
 * # 動くのは読む部品があるときだけ
 *
 * 読んでいる部品の数を数え、最初の 1 つで動かし、最後の 1 つが外れたら止める。
 * 時刻を出す部品が画面に無い間（統計画面など）は 1 度も起きない。
 *
 * # 間隔
 *
 * 30 秒。表示の最小の刻みは分なので、分の境目から最大 30 秒遅れて切り替わる。
 * 毎回 `Date.now()` を読み直すので、`setInterval` の遅れは累積しない（StatusBar の時計と同じ）。
 */
import { onBeforeUnmount, readonly, ref, type Ref } from "vue";

export const NOW_TICK_MS = 30_000;

const now = ref(Date.now());
const shared = readonly(now);
let readers = 0;
let timer: ReturnType<typeof setInterval> | undefined;

/**
 * 時計を読み始める。最初の 1 人で動かす。必ず {@link releaseNowClock} と対で呼ぶ —
 * 部品からは {@link useNow} を使う（外れるときに自動で対になる）。
 */
export function acquireNowClock(): Readonly<Ref<number>> {
  readers += 1;
  if (readers === 1) {
    // 止まっていた間に古くなった値を、最初の描画より前に取り直す。
    now.value = Date.now();
    timer = setInterval(() => {
      now.value = Date.now();
    }, NOW_TICK_MS);
  }
  return shared;
}

/** 時計を読み終える。最後の 1 人が外れたら止める。余分に呼んでも負にはならない。 */
export function releaseNowClock(): void {
  readers = Math.max(0, readers - 1);
  if (readers === 0 && timer !== undefined) {
    clearInterval(timer);
    timer = undefined;
  }
}

/** 時計が動いているか（テスト用）。 */
export function nowClockRunning(): boolean {
  return timer !== undefined;
}

/** 今の時刻（ミリ秒）。部品の setup の中で呼ぶ。外れるときに自動で読み終える。 */
export function useNow(): Readonly<Ref<number>> {
  const clock = acquireNowClock();
  onBeforeUnmount(releaseNowClock);
  return clock;
}
