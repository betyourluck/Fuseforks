import { describe, expect, it } from "vitest";

import type { AgentMessage, Endpoint } from "../types";
import { acceptOffer, afterMessage, type NextStepsOffer } from "./nextSteps";

const msg = (id: string, from: Endpoint, to: Endpoint = { kind: "agent", id: "a" }) =>
  ({ id, from, to, content: id, tokens: 0, tsMs: 0, hop: 0 }) as AgentMessage;
const user: Endpoint = { kind: "user" };
const agent: Endpoint = { kind: "agent", id: "a" };
const offer: NextStepsOffer = { sessionId: "s", messageId: "ans", agentId: "a", items: ["例を見せて"] };
const talk = [msg("ask", user), msg("ans", agent, user)];

describe("acceptOffer — 開いている会話の、答えのすぐ後に届いた候補だけを受け取る", () => {
  it("新しい候補が前の 1 組を置き換える", () => {
    const old = { ...offer, messageId: "old" };
    expect(acceptOffer(old, offer, "s", talk)).toEqual(offer);
  });

  it("保存先の無い村（会話の印が -）でも受け取る", () => {
    expect(acceptOffer(null, { ...offer, sessionId: "-" }, "s", talk)?.items).toEqual(["例を見せて"]);
  });

  it("別の会話・空・画面に無い答えは受け取らず、今の 1 組も消さない", () => {
    const now = { ...offer, messageId: "now" };
    expect(acceptOffer(now, offer, "other", talk)).toBe(now);
    expect(acceptOffer(now, { ...offer, items: [] }, "s", talk)).toBe(now);
    expect(acceptOffer(now, offer, "s", [msg("ask", user)])).toBe(now);
  });

  it("答えより後に利用者が話していたら受け取らない（入退室やサーヴァントの発話では落とさない）", () => {
    expect(acceptOffer(null, offer, "s", [...talk, msg("next", user)])).toBeNull();
    const others = [...talk, msg("sys", { kind: "system" }, user), msg("b", { kind: "agent", id: "b" }, user)];
    expect(acceptOffer(null, offer, "s", others)).toEqual(offer);
  });
});

describe("afterMessage — 利用者が何か送ったら消える", () => {
  it("利用者の発話で消え、ほかの発話では残る", () => {
    expect(afterMessage(offer, msg("x", user))).toBeNull();
    expect(afterMessage(offer, msg("x", agent, user))).toBe(offer);
    expect(afterMessage(offer, msg("x", { kind: "system" }, user))).toBe(offer);
  });
});
