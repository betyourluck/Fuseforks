/**
 * スケジュールのダイアログでは、サーヴァントを**表示名**で出す（2027-01-02 利用者要望 —
 * 「agent_ID は自動でつけられるもので愛着がわかない」）。表示名は村で重ならないので、id を添えなくても見分けられる。
 * id を出すのは、id でも探せる絞り込みの候補（薄い字）と、村に居ない個体だけ。
 */
import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync } from "node:fs";
// @ts-expect-error 同上
import { fileURLToPath } from "node:url";

function read(rel: string): string {
  return readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8");
}

const schedule = read("../components/ScheduleDialog.vue");
const goals = read("../components/GoalsPane.vue");
const filter = read("../components/AgentFilter.vue");

describe("スケジュールのサーヴァントの表示", () => {
  it("宛先と担当の選択欄は表示名だけ", () => {
    for (const source of [schedule, goals]) {
      expect(source).toMatch(
        /<option v-for="agent in agents" :key="agent\.id" :value="agent\.id">\s*\{\{ agent\.name \}\}\s*<\/option>/,
      );
    }
  });

  it("一覧と見出しも表示名で、村に居ない個体だけ id へ落ちる", () => {
    for (const source of [schedule, goals]) {
      expect(source).toMatch(/function agentLabel\(id: string\): string \{\s*return [^;]*\?\.name \?\? id;\s*\}/);
    }
  });

  it("絞り込みの欄は表示名、候補の id は薄い字で添える", () => {
    expect(filter).toContain('selected.value?.name ?? ""');
    expect(filter).toMatch(/\{\{ agent\.name \}\}/);
    expect(filter).toMatch(/class="[^"]*text-ink-dim[^"]*"[^>]*>\{\{ agent\.id \}\}/);
  });

  it("id を先に出す文言は使わない", () => {
    for (const source of [schedule, goals, filter]) expect(source).not.toContain("schedule.agentLabel");
  });
});
