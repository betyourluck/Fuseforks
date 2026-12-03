/**
 * 会話一覧の並び（Spec 79 D2・D8）。規則ごとにテストを分け、`toEqual` で行の全欄を固定しない
 * （1 つの規則を見るテストが他の規則に寄りかからないように — failures.md #87）。
 */
import { describe, expect, it } from "vitest";

import {
  avatarSlice,
  bucketOf,
  buildSessionList,
  lineageOf,
  matchesSession,
  previewTarget,
  type SessionGroup,
} from "./sessionList";
import { searchTokens } from "./agentSearch";
import type { SessionSummary } from "../types";

/** 端末のローカル日付で組む（見出しはローカル日付で数えるので、UTC で組むとずれる）。 */
function at(day: number, hour = 12): number {
  return new Date(2026, 11, day, hour, 0, 0).getTime();
}

const NOW = at(3, 15);

function session(
  id: string,
  updatedAt: number,
  extra: { parentId?: string; title?: string; participants?: string[] } = {},
): SessionSummary {
  return {
    id,
    meta: {
      title: extra.title ?? id,
      createdAt: updatedAt,
      updatedAt,
      parentId: extra.parentId,
      forkedAtSeq: extra.parentId ? 3 : undefined,
      recordCount: 4,
      participants: extra.participants,
      messageCount: 2,
    },
  };
}

function ids(groups: SessionGroup[]): string[] {
  return groups.flatMap((g) => g.rows.map((r) => r.session.id));
}

function rowOf(groups: SessionGroup[], id: string) {
  const row = groups.flatMap((g) => g.rows).find((r) => r.session.id === id);
  if (!row) throw new Error(`row ${id} not found`);
  return row;
}

describe("bucketOf", () => {
  it("ローカル日付で今日 / 昨日 / 過去 7 日 / それより前に分ける", () => {
    expect(bucketOf(at(3, 0), NOW)).toBe("today");
    expect(bucketOf(at(2, 23), NOW)).toBe("yesterday");
    expect(bucketOf(at(1), NOW)).toBe("week");
    expect(bucketOf(new Date(2026, 10, 26, 12).getTime(), NOW)).toBe("week");
    expect(bucketOf(new Date(2026, 10, 25, 12).getTime(), NOW)).toBe("older");
  });

  it("未来の時刻（端末の時計がずれた）は今日へ入れる", () => {
    expect(bucketOf(at(5), NOW)).toBe("today");
  });
});

describe("buildSessionList: 系譜", () => {
  it("古い親から今日分岐した子があると、系譜ごと今日へ上がる", () => {
    const groups = buildSessionList(
      [
        session("old-parent", new Date(2026, 9, 1).getTime()),
        session("child", at(3, 10), { parentId: "old-parent" }),
        session("yesterday-root", at(2)),
      ],
      { now: NOW },
    );
    expect(groups[0]!.bucket).toBe("today");
    expect(groups[0]!.rows.map((r) => r.session.id)).toEqual(["old-parent", "child"]);
    expect(groups[1]!.bucket).toBe("yesterday");
  });

  it("系譜どうしは系譜の中の最も新しい時刻の順", () => {
    const groups = buildSessionList(
      [
        session("a", at(3, 9)),
        session("b", at(3, 8)),
        session("b-child", at(3, 11), { parentId: "b" }),
      ],
      { now: NOW },
    );
    expect(ids(groups)).toEqual(["b", "b-child", "a"]);
  });

  it("兄弟は新しい順で、親の直後に深さ優先で並ぶ", () => {
    const groups = buildSessionList(
      [
        session("root", at(3, 1)),
        session("older-child", at(3, 2), { parentId: "root" }),
        session("newer-child", at(3, 5), { parentId: "root" }),
        session("grandchild", at(3, 3), { parentId: "older-child" }),
      ],
      { now: NOW },
    );
    expect(ids(groups)).toEqual(["root", "newer-child", "older-child", "grandchild"]);
  });

  it("孫より深い会話も字下げは 2 段に揃う", () => {
    const groups = buildSessionList(
      [
        session("d0", at(3, 1)),
        session("d1", at(3, 2), { parentId: "d0" }),
        session("d2", at(3, 3), { parentId: "d1" }),
        session("d3", at(3, 4), { parentId: "d2" }),
      ],
      { now: NOW },
    );
    expect(["d0", "d1", "d2", "d3"].map((id) => rowOf(groups, id).depth)).toEqual([0, 1, 2, 2]);
  });

  it("親が一覧に無い会話（親を消した）は根になる", () => {
    const groups = buildSessionList([session("orphan", at(3), { parentId: "gone" })], {
      now: NOW,
    });
    expect(rowOf(groups, "orphan").depth).toBe(0);
  });

  it("parentId が輪になっていても全部の会話を 1 回ずつ出す", () => {
    const groups = buildSessionList(
      [
        session("x", at(3, 1), { parentId: "y" }),
        session("y", at(3, 2), { parentId: "x" }),
      ],
      { now: NOW },
    );
    expect(ids(groups).sort()).toEqual(["x", "y"]);
  });

  it("見出しの続く系譜は同じ見出しへまとめる", () => {
    const groups = buildSessionList([session("a", at(3, 1)), session("b", at(3, 2))], {
      now: NOW,
    });
    expect(groups.map((g) => g.bucket)).toEqual(["today"]);
  });
});

describe("buildSessionList: 絞り込み", () => {
  const list = [
    session("root", at(3, 1), { title: "設計の相談" }),
    session("hit", at(3, 2), { parentId: "root", title: "API の調査", participants: ["agent_2"] }),
    session("miss-child", at(3, 3), { parentId: "hit", title: "雑談" }),
    session("other", at(3, 4), { title: "別件" }),
  ];
  const nameOf = (id: string) => (id === "agent_2" ? "ジェミー" : id);

  it("当たった会話の祖先は薄く残り、当たっていない子孫と他の系譜は消える", () => {
    const groups = buildSessionList(list, { now: NOW, query: "api", nameOf });
    expect(ids(groups)).toEqual(["root", "hit"]);
    expect(rowOf(groups, "root").dimmed).toBe(true);
    expect(rowOf(groups, "hit").dimmed).toBe(false);
  });

  it("顔ぶれのサーヴァント名でも当たる", () => {
    const groups = buildSessionList(list, { now: NOW, query: "ジェミー", nameOf });
    expect(rowOf(groups, "hit").dimmed).toBe(false);
  });

  it("問いが空なら薄い行は無い", () => {
    const groups = buildSessionList(list, { now: NOW, query: "  ", nameOf });
    expect(groups.flatMap((g) => g.rows).some((r) => r.dimmed)).toBe(false);
  });

  it("全角と大文字を畳み、空白区切りは AND", () => {
    const one = session("s", at(3), { title: "ＡＰＩ 設計" });
    expect(matchesSession(one, searchTokens("api 設計"))).toBe(true);
    expect(matchesSession(one, searchTokens("api 雑談"))).toBe(false);
  });

  it("顔ぶれを数えていない会話（欄が欠けている）は表題だけで照合する", () => {
    const one = session("s", at(3), { title: "表題" });
    expect(matchesSession(one, searchTokens("表題"))).toBe(true);
  });
});

describe("lineageOf", () => {
  it("分岐元・削除された分岐元・子の数を返す", () => {
    const list = [
      session("p", at(3, 1)),
      session("c1", at(3, 2), { parentId: "p" }),
      session("c2", at(3, 3), { parentId: "p" }),
      session("lost", at(3, 4), { parentId: "gone" }),
    ];
    expect(lineageOf(list, list[0]!).childCount).toBe(2);
    expect(lineageOf(list, list[1]!).parent?.id).toBe("p");
    expect(lineageOf(list, list[3]!).parentMissing).toBe(true);
    expect(lineageOf(list, list[0]!).parentMissing).toBe(false);
  });
});

describe("avatarSlice", () => {
  it("3 体まで出し、残りの数を返す", () => {
    expect(avatarSlice(["a", "b", "c", "d", "e"])).toEqual({ shown: ["a", "b", "c"], more: 2 });
    expect(avatarSlice(undefined)).toEqual({ shown: [], more: 0 });
  });
});

describe("previewTarget", () => {
  const listed = [session("a", at(3)), session("b", at(2))];

  it("一覧に居る会話はそのまま返す", () => {
    expect(previewTarget("a", listed)).toBe("a");
  });

  it("消えた会話（一覧に居ない）は読みに行かない", () => {
    expect(previewTarget("gone", listed)).toBeNull();
  });

  it("選んでいなければ読みに行かない", () => {
    expect(previewTarget(null, listed)).toBeNull();
  });
});
