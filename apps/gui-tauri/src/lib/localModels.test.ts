import { describe, expect, it } from "vitest";

import type { LocalDownload, LocalDownloadFailure, ModelTemplate } from "../types";
import {
  downloadPercent,
  failureText,
  formatSize,
  localTemplateDraft,
  parseModelUrl,
  placementText,
  RECOMMENDED,
} from "./localModels";
import { isTemplateDirty } from "./templateDraft";

const base = {
  id: "template",
  name: "新しいテンプレート",
  baseUrl: "https://api.openai.com/v1",
  model: "gpt-4o",
  contextLength: 128000,
  temperature: null,
  maxOutputTokens: 32000,
  useTools: true,
  requestTimeoutSecs: 300,
  maxRetries: 3,
} as unknown as ModelTemplate;
const model = { repo: "unsloth/Qwen3-0.6B-GGUF", file: "Qwen3-0.6B-IQ4_XS.gguf" };

describe("parseModelUrl", () => {
  it("ファイルのページとダウンロードの URL を割る", () => {
    for (const kind of ["blob", "resolve"]) {
      expect(parseModelUrl(` https://huggingface.co/${model.repo}/${kind}/main/${model.file}?download=true `)).toEqual(
        model,
      );
    }
  });
  it("ほかの枝・ほかのホスト・repo だけは受けない（黙って別のものを取らない）", () => {
    expect(parseModelUrl(`https://huggingface.co/${model.repo}/blob/v2/${model.file}`)).toBeNull();
    expect(parseModelUrl(`https://example.com/${model.repo}/blob/main/${model.file}`)).toBeNull();
    expect(parseModelUrl(`https://huggingface.co/${model.repo}`)).toBeNull();
    expect(parseModelUrl(model.repo)).toBeNull();
  });
});

describe("localTemplateDraft", () => {
  it("モデルを指し、待ち時間を延ばし、頭からのやり直しをしない", () => {
    const draft = localTemplateDraft(base, model, []);
    expect(draft).toMatchObject({
      id: "local_qwen3_0_6b_iq4_xs",
      localModel: model,
      requestTimeoutSecs: 1800,
      maxRetries: 1,
    });
    expect(draft.useTools, "ツールは使える").toBe(true);
    expect(draft.maxOutputTokens).toBeLessThan(draft.contextLength);
  });
  it("識別子が重ならない", () => {
    const taken = ["local_qwen3_0_6b_iq4_xs", "local_qwen3_0_6b_iq4_xs_2"];
    expect(localTemplateDraft(base, model, taken).id).toBe("local_qwen3_0_6b_iq4_xs_3");
  });
});

describe("未保存の判定（localModel は中身で比べる）", () => {
  const saved = localTemplateDraft(base, model, []);
  it("取り直した一覧の別の実体でも、同じモデルなら保存済み", () => {
    expect(isTemplateDirty(saved, { ...saved, localModel: { ...model } })).toBe(false);
  });
  it("別のモデル・無しとの違いは未保存", () => {
    expect(isTemplateDirty(saved, { ...saved, localModel: { ...model, file: "other.gguf" } })).toBe(true);
    expect(isTemplateDirty(saved, { ...saved, localModel: null })).toBe(true);
  });
  it("欄が無いことと null は同じ", () => {
    expect(isTemplateDirty(base, { ...base, localModel: null })).toBe(false);
  });
});

describe("進みと理由", () => {
  const running = (done: number, total: number | null): LocalDownload => ({
    model,
    step: "model",
    state: "running",
    done,
    total,
    failure: null,
  });
  const failed = (reason: LocalDownloadFailure["reason"], extra = {}): LocalDownloadFailure => ({
    reason,
    status: null,
    need: null,
    available: null,
    detail: null,
    ...extra,
  });
  it("終わるまで 100% と言わない", () => {
    expect(downloadPercent(running(999, 1000))).toBe(99);
    expect(downloadPercent(running(1000, 1000))).toBe(100);
    expect(downloadPercent(running(5, null))).toBeNull();
  });
  it("401 と 403 は次の手の分かる文、ほかは状態コードの文", () => {
    expect(failureText(failed("http", { status: 401 })).key).toBe("localModels.failure.http_denied");
    expect(failureText(failed("http", { status: 403 })).key).toBe("localModels.failure.http_denied");
    expect(failureText(failed("http", { status: 500 }))).toEqual({
      key: "localModels.failure.http",
      params: { status: 500 },
    });
  });
  it("空き容量は読める単位で", () => {
    expect(failureText(failed("no_space", { need: 2_270_751_840, available: 9e8 })).params).toEqual({
      need: "2.27 GB",
      available: "900 MB",
    });
    expect(formatSize(10)).toBe("1 MB");
  });
});

describe("どこで動いているか（Spec 87）", () => {
  it("全部載った・一部だけ・CPU・GPU で落ちた を書き分け、困る 2 つだけ注意色", () => {
    const gpu = (layers: number) => placementText({ device: "gpu", layers, total: 37 });
    expect(gpu(37)).toEqual({ key: "localModels.placement.gpu", params: { layers: 37, total: 37 }, tone: "run" });
    expect(gpu(28)).toEqual({ key: "localModels.placement.gpuPartial", params: { layers: 28, total: 37 }, tone: "warn" });
    expect(placementText({ device: "cpu", fellBack: false })).toMatchObject({ key: "localModels.placement.cpu", tone: "dim" });
    expect(placementText({ device: "cpu", fellBack: true })).toMatchObject({
      key: "localModels.placement.cpuFallback",
      tone: "warn",
    });
  });
  it("読めなかった・動いていない ときは何も言わない", () => {
    for (const none of [{ device: "unknown" } as const, null, undefined]) expect(placementText(none)).toBeNull();
  });
});

describe("推奨リスト", () => {
  it("小さい順で、ホストの名前の規則に収まる", () => {
    expect(RECOMMENDED.map((r) => r.bytes)).toEqual(RECOMMENDED.map((r) => r.bytes).sort((a, b) => a - b));
    for (const r of RECOMMENDED) {
      expect(r.repo).toMatch(/^[A-Za-z0-9][\w.-]*\/[A-Za-z0-9][\w.-]*$/);
      expect(r.file).toMatch(/^[A-Za-z0-9][\w.-]*\.gguf$/);
      expect(r.file).not.toMatch(/-\d+-of-\d+\.gguf$/);
    }
  });
});
