import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";
// @ts-expect-error 同上
import { fileURLToPath } from "node:url";
import { cacheRate, usageLines } from "./agentUsage";

const usage = (totalTokens: number, promptTokens: number, cachedTokens: number) => ({
  totalTokens,
  promptTokens,
  cachedTokens,
});

describe("cacheRate", () => {
  it("分母は入力だけ（合計ではない）", () => {
    expect(cacheRate(usage(2000, 1000, 780))).toBe(78);
  });

  it("喋っていなければ null（0% と区別する）", () => {
    expect(cacheRate(usage(0, 0, 0))).toBeNull();
    expect(cacheRate(usage(10, 10, 0))).toBe(0);
  });
});

describe("usageLines", () => {
  it("合計の行と、入力・出力・キャッシュの行", () => {
    expect(usageLines(usage(1_200_000, 1_150_000, 897_000))).toEqual([
      { key: "chat.avatarTokens", params: { total: "1.2M" } },
      {
        key: "chat.avatarTokensDetail",
        params: { input: "1,150,000", output: "50,000", rate: 78 },
      },
    ]);
  });

  it("喋っていなければ合計の 0 だけ", () => {
    expect(usageLines(usage(0, 0, 0))).toEqual([
      { key: "chat.avatarTokens", params: { total: "0" } },
    ]);
  });
});

describe("配線", () => {
  const read = (rel: string): string =>
    readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8");
  const chat = read("../components/ChatPanel.vue");

  it("発言のアイコンは画像でも頭文字でも avatarTitle を出す", () => {
    expect(chat.split(':title="avatarTitle(entry.row.message.from)"').length - 1).toBe(2);
  });

  it("入力中のアイコンも画像と頭文字の両方で出す", () => {
    expect(chat.split(':title="agentTitle(agent)"').length - 1).toBe(2);
  });

  it("数字を足すのはサーヴァントだけ", () => {
    expect(chat).toContain('if (endpoint.kind !== "agent") return label(endpoint);');
  });

  it("カードの割合も同じ関数から引く", () => {
    expect(read("../components/AgentCard.vue")).toContain("cacheRateOf(props.agent)");
  });

  it.each(["ja", "en", "zh-Hans"])("%s の辞書に文がある", (locale) => {
    const messages = JSON.parse(read(`../locales/${locale}.json`));
    expect(messages.chat.avatarTokens).toContain("{total}");
    for (const name of ["{input}", "{output}", "{rate}"]) {
      expect(messages.chat.avatarTokensDetail).toContain(name);
    }
  });
});
