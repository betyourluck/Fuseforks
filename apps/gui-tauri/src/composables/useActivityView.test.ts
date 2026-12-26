/** 作業状況の盤の見え方（{@link useActivityView}）。 */
import { afterEach, describe, expect, it, vi } from "vitest";
import { nextTick } from "vue";

const CLEARED = "fuseforks.activityCleared.v1";
const ROWS = "fuseforks.activityRows.v1";

function fakeStorage(initial: Record<string, string> = {}) {
  const map = new Map(Object.entries(initial));
  return {
    getItem: (key: string) => map.get(key) ?? null,
    setItem: (key: string, value: string) => void map.set(key, value),
  };
}

/** モジュール単位の状態を持つので、テストごとに新品を読み込む。 */
async function fresh(storage = fakeStorage()) {
  vi.resetModules();
  vi.stubGlobal("localStorage", storage);
  return (await import("./useActivityView")).useActivityView();
}

const settled = (clearKey: string) => ({ clearKey, mark: null });

afterEach(() => vi.unstubAllGlobals());

describe("表示クリア", () => {
  it("終わった列だけを隠し、走っている列と確認待ちの列は残す", async () => {
    const view = await fresh();
    view.clear([settled("a:1"), { clearKey: "b:1", mark: "running" }, { clearKey: "c:1", mark: "person" }]);
    expect(view.isHidden(settled("a:1"))).toBe(true);
    // 押した後に終わった列は隠れない。
    expect(view.isHidden(settled("b:1"))).toBe(false);
    expect(view.isHidden(settled("c:1"))).toBe(false);
    view.restore();
    expect(view.isHidden(settled("a:1"))).toBe(false);
  });

  it("隠した列に確認待ちが付いたら、鍵が同じでも出す", async () => {
    const view = await fresh();
    view.clear([settled("a:1")]);
    expect(view.isHidden({ clearKey: "a:1", mark: "person" })).toBe(false);
  });

  it("保存して読み戻し、次のクリアで盤に居ない鍵を落とす", async () => {
    const storage = fakeStorage();
    const view = await fresh(storage);
    view.clear([settled("a:1"), settled("b:1")]);
    await nextTick();
    expect((await fresh(storage)).isHidden(settled("b:1"))).toBe(true);
    view.clear([settled("b:1")]);
    await nextTick();
    expect(JSON.parse(storage.getItem(CLEARED)!)).toEqual(["b:1"]);
  });

  it("壊れた保存値は空として読む", async () => {
    for (const broken of ["{", '{"a":1}', "[1,2]"]) {
      expect((await fresh(fakeStorage({ [CLEARED]: broken }))).isHidden(settled("a:1"))).toBe(false);
    }
  });
});

describe("行の出し方", () => {
  it("既定は動いた個体だけ。選んだ形を覚え、知らない値は既定へ落とす", async () => {
    const storage = fakeStorage();
    const view = await fresh(storage);
    expect(view.rowsMode()).toBe("used");
    view.toggleRows();
    await nextTick();
    expect(storage.getItem(ROWS)).toBe("all");
    expect((await fresh(storage)).rowsMode()).toBe("all");
    expect((await fresh(fakeStorage({ [ROWS]: "some" }))).rowsMode()).toBe("used");
  });
});
