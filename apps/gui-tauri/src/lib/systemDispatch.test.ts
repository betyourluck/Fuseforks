/**
 * Fuseforks（コア）がサーヴァントへ送った依頼文を、会話ペインで畳む規則（2026-12-31 利用者要望）。
 */
import { describe, expect, it } from "vitest";

import { dispatchHeadline, isSystemDispatch } from "./systemDispatch";
import type { Endpoint } from "../types";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";
// @ts-expect-error 同上
import { fileURLToPath } from "node:url";

const panel: string = readFileSync(fileURLToPath(new URL("../components/ChatPanel.vue", import.meta.url)), "utf8");

const system: Endpoint = { kind: "system" };
const user: Endpoint = { kind: "user" };
const agent: Endpoint = { kind: "agent", id: "agent_2" };

describe("isSystemDispatch", () => {
  it("コアからサーヴァント宛ての発話だけが対象", () => {
    expect(isSystemDispatch({ from: system, to: agent })).toBe(true);
  });

  it("告知（コアから利用者宛て）・利用者の依頼・サーヴァントの発話は対象外", () => {
    expect(isSystemDispatch({ from: system, to: user })).toBe(false);
    expect(isSystemDispatch({ from: user, to: agent })).toBe(false);
    expect(isSystemDispatch({ from: agent, to: user })).toBe(false);
    expect(isSystemDispatch({ from: agent, to: agent })).toBe(false);
  });
});

describe("dispatchHeadline", () => {
  it("最初の空でない行を見出しにする（予定の前置きがそのまま出る）", () => {
    expect(dispatchHeadline("【定期実行: 1 分ごと】\n【目標: 移行】\n目的: 終わらせる\n\nたのんだ")).toBe(
      "【定期実行: 1 分ごと】",
    );
    expect(dispatchHeadline("\n\n  【コマンド承認】 \n承認しました。続けてください")).toBe("【コマンド承認】");
  });

  it("長い 1 行は 60 字で切って「…」を付ける（文字は code point で数える）", () => {
    const long = "あ".repeat(80);
    expect(dispatchHeadline(long)).toBe(`${"あ".repeat(60)}…`);
    expect(dispatchHeadline("😀".repeat(61))).toBe(`${"😀".repeat(60)}…`);
    expect(dispatchHeadline("あ".repeat(60))).toBe("あ".repeat(60));
  });

  it("本文が空なら空の見出し", () => {
    expect(dispatchHeadline("  \n ")).toBe("");
  });
});

describe("会話ペインの配線", () => {
  it("コアの依頼文は見出しのチップを出し、開くまで吹き出しを描かない", () => {
    expect(panel).toMatch(/v-if="isSystemDispatch\(entry\.row\.message\)"[\s\S]{0,500}data-dispatch-chip/);
    expect(panel).toContain("dispatchHeadline(entry.row.message.content)");
    expect(panel).toMatch(/v-else-if="\s*!isFoldedDispatch\(entry\.row\.message\) &&/);
    expect(panel).toMatch(
      /function isFoldedDispatch\(message: AgentMessage\): boolean \{\s*return isSystemDispatch\(message\) && !expandedPrompts\.value\.has\(message\.id\);/,
    );
  });

  it("畳んだ札は枠を持たず、ツール行と同じ小さい字で、アンテナの印を出す", () => {
    const chip = /<button\s+v-if="isSystemDispatch\(entry\.row\.message\)"[\s\S]*?<\/button>/.exec(panel);
    expect(chip).not.toBeNull();
    const classes = /class="([^"]*)"/.exec(chip![0])![1];
    expect(classes).toContain("text-[10px]");
    expect(classes).not.toMatch(/ring-|rounded-2xl|bg-surface/);
    expect(chip![0]).toContain("data-dispatch-icon");
  });

  it("畳みは高さを測らない（会話ペインは zoom の場所）", () => {
    const chip = /data-dispatch-chip[\s\S]*?<\/button>/.exec(panel);
    expect(chip).not.toBeNull();
    expect(chip![0]).not.toMatch(/getBoundingClientRect|offsetHeight|scrollHeight/);
  });
});
