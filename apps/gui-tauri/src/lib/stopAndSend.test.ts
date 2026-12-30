import { describe, expect, it } from "vitest";

import { modEnterMode, offersStopAndSend } from "./stopAndSend";

describe("「止めて送る」を出すか（Spec 91 D3）", () => {
  it("送れる下書きがあり、宛先が処理中のときだけ出す", () => {
    expect(offersStopAndSend({ canSend: true, targetBusy: true })).toBe(true);
    expect(offersStopAndSend({ canSend: true, targetBusy: false })).toBe(false);
    expect(offersStopAndSend({ canSend: false, targetBusy: true })).toBe(false);
    expect(offersStopAndSend({ canSend: false, targetBusy: false })).toBe(false);
  });
});

describe("Mod+Enter の意味", () => {
  it("宛先が処理中なら止めて送る", () => {
    expect(modEnterMode(true)).toBe("stopAndSend");
  });

  it("処理中でなければ、ふつうの送信と同じ", () => {
    expect(modEnterMode(false)).toBe("send");
  });
});
