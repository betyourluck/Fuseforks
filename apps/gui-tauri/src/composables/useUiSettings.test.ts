/**
 * この画面の設定（{@link useUiSettings}）の規律。
 *
 * ここで固定するのは 3 点:
 * - **既定は確認 ON** — settings_contract の凍結値。ON を知らずに失うと
 *   接続は元に戻せない
 * - **読むだけでは書かない** — 設定ダイアログを開いて触らず閉じても
 *   localStorage は書き換わらない（settings_contract の検証項目）
 * - **壊れた保存値・型違いは既定へ落とす** — boolean 以外を素通しにすると
 *   「真でも偽でもない値」が確認の分岐へ流れ込む
 */
import { afterEach, describe, expect, it, vi } from "vitest";
import { nextTick } from "vue";

const STORAGE_KEY = "fuseforks.settings.v1";

/** localStorage の代役。書き込み回数を数える。 */
function fakeStorage(initial?: Record<string, string>) {
  const map = new Map(Object.entries(initial ?? {}));
  return {
    writes: 0,
    getItem(key: string): string | null {
      return map.get(key) ?? null;
    },
    setItem(key: string, value: string): void {
      this.writes += 1;
      map.set(key, value);
    },
    dump(key: string): string | null {
      return map.get(key) ?? null;
    },
  };
}

/** モジュール単位の状態を持つので、テストごとに新品を読み込む。 */
async function freshModule(storage: ReturnType<typeof fakeStorage>) {
  vi.resetModules();
  vi.stubGlobal("localStorage", storage);
  return await import("./useUiSettings");
}

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("この画面の設定", () => {
  it("保存が無ければ既定は確認 ON で、読むだけでは書かない", async () => {
    const storage = fakeStorage();
    const { useUiSettings } = await freshModule(storage);

    const { settings } = useUiSettings();
    expect(settings.confirmEdgeDelete).toBe(true);

    await nextTick();
    expect(storage.writes).toBe(0);
  });

  it("保存された OFF を読み戻す", async () => {
    const storage = fakeStorage({
      [STORAGE_KEY]: JSON.stringify({ confirmEdgeDelete: false }),
    });
    const { useUiSettings } = await freshModule(storage);

    expect(useUiSettings().settings.confirmEdgeDelete).toBe(false);
  });

  it("壊れた JSON・boolean 以外の値は既定へ落とす", async () => {
    for (const raw of ["{壊れている", JSON.stringify({ confirmEdgeDelete: "yes" })]) {
      const storage = fakeStorage({ [STORAGE_KEY]: raw });
      const { useUiSettings } = await freshModule(storage);
      expect(useUiSettings().settings.confirmEdgeDelete).toBe(true);
    }
  });

  it("変えたときだけ保存され、保存形は契約のキー名を持つ", async () => {
    const storage = fakeStorage();
    const { useUiSettings } = await freshModule(storage);

    const { settings } = useUiSettings();
    settings.confirmEdgeDelete = false;
    await nextTick();

    expect(storage.writes).toBe(1);
    // **保存形は丸ごと固定する。** 鍵が 1 つ増えただけでここが赤くなるのは
    // 意図した網 — `settings_contract` は置き場の鍵を列挙しており、
    // **黙って増えると契約と実装が食い違う**（#67 の列挙の規律を機械で留めている）。
    expect(JSON.parse(storage.dump(STORAGE_KEY) ?? "{}")).toEqual({
      confirmEdgeDelete: false,
      confirmClose: true,
      showPresenceNotices: true,
      autoFitOnResize: false,
      osNotifications: true,
      proposalContinueSession: false,
      theme: "dark",
      statsClosingDay: "eom",
      chatZoom: 1,
    });
  });

  it("OS の通知は既定 ON で、OFF を読み戻し、壊れた値は既定へ落とす（2026-12-07）", async () => {
    // 既定 ON — 鳴るのは窓が前面に無いときだけなので、見え方は黙って変わらない。
    const fresh = await freshModule(fakeStorage());
    expect(fresh.useUiSettings().settings.osNotifications).toBe(true);

    const off = await freshModule(
      fakeStorage({ [STORAGE_KEY]: JSON.stringify({ osNotifications: false }) }),
    );
    expect(off.useUiSettings().settings.osNotifications).toBe(false);

    const broken = await freshModule(
      fakeStorage({ [STORAGE_KEY]: JSON.stringify({ osNotifications: "no" }) }),
    );
    expect(broken.useUiSettings().settings.osNotifications).toBe(true);
  });

  it("統計の締め日は既定が月末で、1..=28 か eom 以外は既定へ落とす（Spec 42）", async () => {
    const fresh = await freshModule(fakeStorage());
    expect(fresh.useUiSettings().settings.statsClosingDay).toBe("eom");

    const kept = await freshModule(
      fakeStorage({ [STORAGE_KEY]: JSON.stringify({ statsClosingDay: 25 }) }),
    );
    expect(kept.useUiSettings().settings.statsClosingDay).toBe(25);

    // 29〜31 は選ばせない（2 月に存在しない日を選ばせると規則がもう 1 つ要る）。
    // 文字列の "25" も通さない — v-model.number を使わないので、型で守る。
    for (const bad of [31, 0, "25", 2.5]) {
      const broken = await freshModule(
        fakeStorage({ [STORAGE_KEY]: JSON.stringify({ statsClosingDay: bad }) }),
      );
      expect(broken.useUiSettings().settings.statsClosingDay, String(bad)).toBe("eom");
    }
  });

  it("閉じる確認の既定は ON、壊れた値は既定へ落とす", async () => {
    // 既定 ON は他 6 種の破壊的操作と揃える判断（線の削除と同じ）。
    const fresh = await freshModule(fakeStorage());
    expect(fresh.useUiSettings().settings.confirmClose).toBe(true);

    for (const raw of ["{壊れている", JSON.stringify({ confirmClose: "yes" })]) {
      const storage = fakeStorage({ [STORAGE_KEY]: raw });
      const { useUiSettings } = await freshModule(storage);
      expect(useUiSettings().settings.confirmClose).toBe(true);
    }
  });

  it("OFF にした値は保存され、読み戻せる", async () => {
    // 既定と同じ値だけを検査すると、**読み込みを丸ごと消した実装でも緑になる**。
    const storage = fakeStorage({
      [STORAGE_KEY]: JSON.stringify({ confirmClose: false }),
    });
    const { useUiSettings } = await freshModule(storage);
    expect(useUiSettings().settings.confirmClose).toBe(false);
  });

  it("リサイズ後の自動フィットは既定 OFF で、ON を読み戻せる", async () => {
    // **既定 OFF はオプトイン**（既定を変えると既存の村の見え方が黙って変わる）。
    // 他の 2 つが既定 ON なので、ここだけ向きが逆であることを対で見る。
    const fresh = await freshModule(fakeStorage());
    expect(fresh.useUiSettings().settings.autoFitOnResize).toBe(false);

    const storage = fakeStorage({
      [STORAGE_KEY]: JSON.stringify({ autoFitOnResize: true }),
    });
    const { useUiSettings } = await freshModule(storage);
    expect(useUiSettings().settings.autoFitOnResize).toBe(true);
  });

  it("提案の「今の会話に続ける」は既定 OFF で、付けた状態を読み戻せる", async () => {
    const fresh = await freshModule(fakeStorage());
    expect(fresh.useUiSettings().settings.proposalContinueSession).toBe(false);

    const storage = fakeStorage({
      [STORAGE_KEY]: JSON.stringify({ proposalContinueSession: true }),
    });
    const { useUiSettings } = await freshModule(storage);
    expect(useUiSettings().settings.proposalContinueSession).toBe(true);
  });

  it("入退室の表示は既定 ON で、OFF を読み戻せる", async () => {
    // 既定 ON = これまでどおり出す。隠すほうがオプトインなのは、
    // 既定を変えると既存の村の画面が黙って変わるため。
    const fresh = await freshModule(fakeStorage());
    expect(fresh.useUiSettings().settings.showPresenceNotices).toBe(true);

    const storage = fakeStorage({
      [STORAGE_KEY]: JSON.stringify({ showPresenceNotices: false }),
    });
    const { useUiSettings } = await freshModule(storage);
    expect(useUiSettings().settings.showPresenceNotices).toBe(false);
  });
});

/**
 * 配色（2026-08-05）。**選ぶまでは OS に追従し、保存もしない。**
 *
 * 言語（Spec 13）の「初回に確定して再判定しない」とは規律が違う — あちらは
 * `world.json` に住み System 行として会話ログへ焼き付くので、後から解釈が
 * 変わると保存済みの内容と食い違う。配色は端末側の見た目だけなので、
 * 選ぶまで OS に従うほうが「一般はライトを好む」という実態に合う。
 */
describe("配色", () => {
  /** `matchMedia` の代役。テスト環境（node）には無い。 */
  function stubOs(prefersLight: boolean) {
    vi.stubGlobal("matchMedia", (query: string) => ({
      matches: prefersLight && query.includes("light"),
    }));
  }

  it("保存が無ければ OS の設定に従い、読むだけでは書かない", async () => {
    for (const [prefersLight, expected] of [
      [true, "light"],
      [false, "dark"],
    ] as const) {
      const storage = fakeStorage();
      stubOs(prefersLight);
      const { useUiSettings } = await freshModule(storage);

      expect(useUiSettings().settings.theme).toBe(expected);
      await nextTick();
      expect(storage.writes, "選ぶまでは保存しない").toBe(0);
    }
  });

  it("`matchMedia` が無い環境ではダークへ倒す（これまでの見た目）", async () => {
    const storage = fakeStorage();
    const { useUiSettings } = await freshModule(storage);
    expect(useUiSettings().settings.theme).toBe("dark");
  });

  it("選んだ値は読み戻し、OS より優先する", async () => {
    const storage = fakeStorage({
      [STORAGE_KEY]: JSON.stringify({ confirmEdgeDelete: true, theme: "light" }),
    });
    stubOs(false); // OS はダークでも、選択が勝つ
    const { useUiSettings } = await freshModule(storage);

    expect(useUiSettings().settings.theme).toBe("light");
  });

  it("2 値のどちらでもない保存値は OS へ戻す（既定の定数へ落とさない）", async () => {
    // 定数へ落とすと、手編集で壊れた設定が「利用者はダークを選んだ」状態になる。
    const storage = fakeStorage({
      [STORAGE_KEY]: JSON.stringify({ theme: "solarized" }),
    });
    stubOs(true);
    const { useUiSettings } = await freshModule(storage);

    expect(useUiSettings().settings.theme).toBe("light");
  });
});
