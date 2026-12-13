/**
 * 会話ペインの時刻の相対表示（2026-12-14 利用者要望 —「36 分前 / 3 時間前 / 2 日前、ホバーで日時」）の
 * 配線を機械で留める。区分と文字列は `relativeTime.test.ts`、時計は `useNow.test.ts` が持つ。
 *
 * ここで留めるのは、型検査にも単体にも掛からない 4 つ:
 * - 会話ペインと `@@` のチップの時刻が、全部 `RelativeTime` を通ること（片方だけ「12:03」に残ると、
 *   チップの時刻を会話の中で目で探せなくなる）
 * - **時計を読むのは `RelativeTime.vue` だけ**（会話ペインが読むと、時計が進むたびに会話全体が描き直される）
 * - 発話の時刻に元から載っていた転送回数のホバーが消えていないこと
 * - ホバーの日時が `formatClock`（`fuseforks.log` と突き合わせる書式）であること
 */
import { describe, expect, it } from "vitest";
// @ts-expect-error @types/node を入れない方針のため（vite.config.ts と同じ扱い）
import { readFileSync, readdirSync } from "node:fs";
// @ts-expect-error 同上
import { fileURLToPath } from "node:url";

function read(rel: string): string {
  return readFileSync(fileURLToPath(new URL(rel, import.meta.url)), "utf8");
}

/** コメントを落とす — doc の散文に出る語を、実装の字面と読み違えないため。 */
function code(source: string): string {
  return source
    .replace(/<!--[\s\S]*?-->/g, "")
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/^\s*\/\/.*$/gm, "");
}

const panel = code(read("../components/ChatPanel.vue"));
const input = code(read("../components/ChatInput.vue"));
const quoteRef = code(read("./quoteRef.ts"));
const relative = code(read("../components/RelativeTime.vue"));

describe("会話ペインの時刻は相対表示", () => {
  it("会話ペインに時:分の整形が残っていない", () => {
    expect(panel).not.toMatch(/toLocaleTimeString/);
    expect(panel).not.toMatch(/\btimestamp\(/);
  });

  it("ツール行・告知の行・参照チップ・発話の 4 か所が RelativeTime を通る", () => {
    expect(panel).toMatch(/<RelativeTime[^>]*:ms="entry\.run\.tsMs"/);
    expect(panel).toMatch(/<RelativeTime[^>]*:ms="quote\.tsMs"/);
    const messages = panel.match(/<RelativeTime[\s\S]*?:ms="entry\.row\.message\.tsMs"/g) ?? [];
    expect(messages.length).toBe(2);
  });

  it("発話の時刻のホバーに転送回数が残る（日時の後ろへ並べる）", () => {
    expect(panel).toMatch(
      /<RelativeTime\s+:ms="entry\.row\.message\.tsMs"\s+:extra-title="\$t\('chat\.hopTitle'/,
    );
  });

  it("@@ のチップと候補も同じ部品（会話の中の時刻と同じ書式）", () => {
    expect(input).toMatch(/<RelativeTime :ms="chip\.tsMs" \/>/);
    expect(input).toMatch(/<RelativeTime :ms="item\.tsMs" \/>/);
    expect(input).not.toMatch(/shortTime/);
    expect(quoteRef).not.toMatch(/toLocaleTimeString/);
  });
});

describe("時計を読むのは RelativeTime だけ", () => {
  it("src の中で useNow / acquireNowClock を呼ぶのは RelativeTime.vue だけ", () => {
    const root = fileURLToPath(new URL("../", import.meta.url));
    const readers: string[] = [];
    const walk = (dir: string, rel: string) => {
      for (const entry of readdirSync(dir, { withFileTypes: true })) {
        const path = `${dir}/${entry.name}`;
        const name = rel ? `${rel}/${entry.name}` : entry.name;
        if (entry.isDirectory()) {
          walk(path, name);
          continue;
        }
        if (!/\.(ts|vue)$/.test(entry.name) || /\.test\.ts$/.test(entry.name)) continue;
        if (name === "composables/useNow.ts") continue;
        if (/\b(useNow|acquireNowClock)\(/.test(code(readFileSync(path, "utf8")))) readers.push(name);
      }
    };
    walk(root.replace(/[\\/]$/, ""), "");
    expect(readers).toEqual(["components/RelativeTime.vue"]);
  });

  it("ホバーの日時は formatClock、文字列は formatRelative", () => {
    expect(relative).toMatch(/formatClock\(new Date\(props\.ms\)\)/);
    expect(relative).toMatch(/formatRelative\(relativeParts\(props\.ms, now\.value\)/);
    expect(relative).toMatch(/t\("relativeTime\.justNow"\)/);
  });
});
