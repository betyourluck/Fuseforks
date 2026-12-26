/**
 * 作業状況の盤の見え方 — 表示クリアと、行の出し方（Spec 88）。
 *
 * **消すのは表示だけ。** 盤の写しの所有者はコアで、ここは画面の見え方だけを持つ（会話ペインの
 * `useChatClear` と同じ規律）。
 *
 * # 表示クリアは「押した時点で終わっていた依頼」を鍵で覚える
 *
 * 鍵は `rootId:最後のターンの id`。**隠した依頼に続き（承認の続行・検収の再依頼）が始まると、
 * 最後のターンが変わって鍵が合わなくなり、また出る** — 動いているものを見えなくしない。
 * 時刻の境界 1 つにしないのは、押した時点で走っていた古い依頼が、終わった瞬間に消えるため。
 *
 * 保存先は `localStorage`。端末の見え方であって、村の内容物ではない。
 */
import { reactive, watch } from "vue";

import type { Column } from "../lib/activityBoard";

const CLEARED_KEY = "fuseforks.activityCleared.v1";
const ROWS_KEY = "fuseforks.activityRows.v1";

/** `used` = 動いた個体だけ（既定） / `all` = 全員。 */
export type RowsMode = "used" | "all";

/** 保存済みの鍵を読む。壊れていたら空・文字列でない要素はそのぶんだけ捨てる。 */
function loadCleared(): string[] {
  try {
    const parsed = JSON.parse(localStorage.getItem(CLEARED_KEY) ?? "[]") as unknown;
    return Array.isArray(parsed) ? parsed.filter((key): key is string => typeof key === "string") : [];
  } catch {
    // 壊れた保存値でタブが開けなくなるほうが害が大きい。
    return [];
  }
}

function loadRows(): RowsMode {
  try {
    return localStorage.getItem(ROWS_KEY) === "all" ? "all" : "used";
  } catch {
    return "used";
  }
}

function save(key: string, value: string): void {
  try {
    localStorage.setItem(key, value);
  } catch {
    // 保存できなくてもその場では効く。
  }
}

const view = reactive<{ cleared: string[]; rows: RowsMode }>({
  cleared: loadCleared(),
  rows: loadRows(),
});

watch(() => view.cleared, (next) => save(CLEARED_KEY, JSON.stringify(next)));
watch(() => view.rows, (next) => save(ROWS_KEY, next));

type Clearable = Pick<Column, "clearKey" | "mark">;

export function useActivityView() {
  return {
    /** 表示から隠している列か。**走っている列と確認待ちの列は、鍵が合っても隠さない**。 */
    isHidden(column: Clearable): boolean {
      return column.mark === null && view.cleared.includes(column.clearKey);
    },

    /**
     * いま終わっている列をすべて隠す。集合は置き換える — 前に隠した列がまだ盤に居れば再び入り、
     * 押し出された依頼の鍵はここで落ちる（保存が育ち続けない）。
     */
    clear(columns: readonly Clearable[]): void {
      view.cleared = columns.filter((c) => c.mark === null).map((c) => c.clearKey);
    },

    /** 隠すのをやめる。 */
    restore(): void {
      view.cleared = [];
    },

    rowsMode(): RowsMode {
      return view.rows;
    },

    toggleRows(): void {
      view.rows = view.rows === "all" ? "used" : "all";
    },
  };
}
