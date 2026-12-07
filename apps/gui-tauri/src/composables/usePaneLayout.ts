/**
 * 3 ペインの寸法と、左と中央を畳む状態。どちらも次回起動へ引き継がれる。
 * 寸法はドラッグで、畳む状態は各ペインの見出しの左端の矢印（`PaneToggle.vue`）で変える。
 *
 * 保存先を localStorage にしているのは、これが**表示の都合**であって
 * オーケストレーターの状態ではないから。`world.json` に混ぜると、
 * 設定を配布したときに相手の画面寸法まで押し付けることになる。
 */

import { reactive, watch } from "vue";

import {
  COLLAPSE_STORAGE_KEY,
  parseCollapse,
  type CollapsiblePane,
  type PaneCollapse,
} from "../lib/paneLayout";

const STORAGE_KEY = "fuseforks.layout.v1";

/**
 * 各寸法の下限と上限。これを外れると操作不能な画面ができる。
 *
 * 会話パネルの上限を広く取っているのは、ここが**読む場所**だから。
 * 吹き出しは横幅が無いと 1 行あたりの文字数が減り、縦に間延びして読みにくくなる。
 * サーヴァントの絆は全体の形が分かればよいので、幅を譲る側でよい。
 */
const BOUNDS = {
  leftWidth: { min: 220, max: 620 },
  rightWidth: { min: 280, max: 1100 },
  // 波ペイン（Spec 08）。min 80 で「ほぼ消す」が避難路。下段だけを畳む機構は持たない —
  // 左と中央を畳む状態（2026-12-07）は寸法とは別の値として `collapse` が持つ。
  bottomHeight: { min: 80, max: 480 },
} as const;

export interface PaneLayout {
  /** 左ペイン（エージェント一覧）の幅。 */
  leftWidth: number;
  /** 右ペイン（会話）の幅。 */
  rightWidth: number;
  /** 中央ペイン下段（波ペイン）の高さ。 */
  bottomHeight: number;
}

const DEFAULTS: PaneLayout = {
  leftWidth: 320,
  rightWidth: 520,
  bottomHeight: 160,
};

/** 値を下限・上限へ収める。 */
function clamp(value: number, key: keyof PaneLayout): number {
  const { min, max } = BOUNDS[key];
  return Math.min(Math.max(Math.round(value), min), max);
}

/** 保存済みの寸法を読む。壊れていたら既定値へ落とす。 */
function load(): PaneLayout {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return { ...DEFAULTS };

    const parsed = JSON.parse(raw) as Partial<PaneLayout>;
    return {
      leftWidth: clamp(parsed.leftWidth ?? DEFAULTS.leftWidth, "leftWidth"),
      rightWidth: clamp(parsed.rightWidth ?? DEFAULTS.rightWidth, "rightWidth"),
      // Spec 08 で追加。キーごとの補完なので、追加前の保存値からは既定へ落ちる
      // （鍵 v1 のままでよい根拠。全置換マージだとここが undefined のまま残る）。
      bottomHeight: clamp(parsed.bottomHeight ?? DEFAULTS.bottomHeight, "bottomHeight"),
    };
  } catch {
    // 壊れた保存値で画面が開けなくなるほうが害が大きい。
    return { ...DEFAULTS };
  }
}

const layout = reactive<PaneLayout>(load());

watch(layout, (next) => {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
  } catch {
    // 保存できなくても操作は続けられる。握り潰してよい唯一の経路。
  }
});

/** 読めない環境（storage が無効）では畳んでいない状態から始める。 */
function loadCollapse(): PaneCollapse {
  try {
    return parseCollapse(localStorage.getItem(COLLAPSE_STORAGE_KEY));
  } catch {
    return parseCollapse(null);
  }
}

/**
 * 左と中央を畳んでいるか（2026-12-07）。**寸法と別の鍵に保存する** — 畳んでも幅は覚えたままで、
 * 開いたときに前の幅へ戻す。次回の起動にも引き継ぐ（寸法と同じ端末の棚）。
 */
const collapse = reactive<PaneCollapse>(loadCollapse());

watch(collapse, (next) => {
  try {
    localStorage.setItem(COLLAPSE_STORAGE_KEY, JSON.stringify(next));
  } catch {
    // 寸法の保存と同じ扱い。
  }
});

export function usePaneLayout() {
  return {
    layout,
    collapse,

    /** 1 つのペインを畳む・開く。 */
    toggleCollapse(pane: CollapsiblePane): void {
      collapse[pane] = !collapse[pane];
    },

    /** 全部開く。初回の案内は畳んだペインの中の要素を照らすので、出す前に呼ぶ。 */
    expandAll(): void {
      collapse.left = false;
      collapse.center = false;
    },

    /**
     * つまみのドラッグ量を寸法へ反映する。
     *
     * `sign` は「つまみを右（下）へ動かしたときに値が増えるか」。
     * 右ペインは左端につまみがあるので、右へ動かすと幅は縮む。
     */
    resize(key: keyof PaneLayout, deltaPx: number, sign: 1 | -1 = 1): void {
      layout[key] = clamp(layout[key] + deltaPx * sign, key);
    },

    /** 既定値へ戻す。ドラッグで見失ったときの避難路。 */
    reset(): void {
      Object.assign(layout, DEFAULTS);
    },
  };
}
