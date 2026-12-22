import type {
  LocalDownload,
  LocalDownloadFailure,
  LocalModelRef,
  LocalPlacement,
  ModelTemplate,
  ModelTemplateId,
} from "../types";

/**
 * ローカルのモデル（Spec 86 P2）の画面側の規則。訳語ではなく**辞書の鍵**を返す（純関数は i18n を知らない）。
 */

/** 推奨のモデル 1 つ。 */
export interface RecommendedModel extends LocalModelRef {
  /** 表示名（モデルの呼び名なので訳さない）。 */
  label: string;
  /** 大きさ（バイト。2026-12-22 に Hugging Face の tree API で確かめた）。 */
  bytes: number;
  /** CPU だけで、入力 4,000 トークンの処理にかかった秒数（Spec 87 の「P2 実装記録」。開発機）。 */
  cpuSecondsPer4k: number;
  /** 8 GB の GPU で、入力 38,000 トークンの処理にかかった秒数（Spec 87 の「P0 実測記録」）。測っていなければ無い。 */
  gpuSecondsPer38k?: number;
  /** 動くことを確かめるための大きさで、会話には足りない（Spec 86 P4 の実機）。 */
  trialOnly?: boolean;
}

/**
 * 推奨リスト（小さい順）。**速さを測ったものだけ** — 測っていないモデルに目安の数字は書けない。
 * 4B と 9B は、記憶の要る量が Qwen3 の約 1/4.5 の Qwen3.5 にする（9B と長い入力が 8 GB の GPU に載る — Spec 87）。
 * sha256 はここに書かない（取るたびに tree API から引く — `local_llm_contract` 5）。
 */
export const RECOMMENDED: readonly RecommendedModel[] = [
  {
    label: "Qwen3 0.6B",
    repo: "unsloth/Qwen3-0.6B-GGUF",
    file: "Qwen3-0.6B-IQ4_XS.gguf",
    bytes: 367_804_096,
    cpuSecondsPer4k: 19,
    trialOnly: true,
  },
  {
    label: "Qwen3 1.7B",
    repo: "unsloth/Qwen3-1.7B-GGUF",
    file: "Qwen3-1.7B-IQ4_XS.gguf",
    bytes: 1_010_383_424,
    cpuSecondsPer4k: 35,
  },
  {
    label: "Qwen3.5 4B",
    repo: "unsloth/Qwen3.5-4B-GGUF",
    file: "Qwen3.5-4B-IQ4_XS.gguf",
    bytes: 2_477_053_088,
    cpuSecondsPer4k: 72,
    gpuSecondsPer38k: 18,
  },
  {
    label: "Qwen3.5 9B",
    repo: "unsloth/Qwen3.5-9B-GGUF",
    file: "Qwen3.5-9B-IQ4_XS.gguf",
    bytes: 5_168_653_536,
    cpuSecondsPer4k: 128,
    gpuSecondsPer38k: 26,
  },
];

/** 同じモデルか。 */
export function sameModel(a: LocalModelRef, b: LocalModelRef): boolean {
  return a.repo === b.repo && a.file === b.file;
}

/**
 * Hugging Face のファイルのページ（`/blob/`）かダウンロード（`/resolve/`）の URL を repo とファイル名へ割る。
 * 違う形なら `null`。取るのは常に `main` なので、ほかの枝の URL は受けない（黙って別の版を取らない）。
 */
export function parseModelUrl(text: string): LocalModelRef | null {
  const found = /^https:\/\/huggingface\.co\/([^/?#]+\/[^/?#]+)\/(?:blob|resolve)\/main\/([^/?#]+\.gguf)(?:[?#].*)?$/i.exec(
    text.trim(),
  );
  return found ? { repo: found[1], file: found[2] } : null;
}

/** 大きさ（10 進。Hugging Face の表示と同じ数え方）。 */
export function formatSize(bytes: number): string {
  if (bytes >= 1e9) return `${(bytes / 1e9).toFixed(2)} GB`;
  return `${Math.max(1, Math.round(bytes / 1e6))} MB`;
}

/**
 * 「このモデルでテンプレートを作る」の下書き。`base` は新規の下書き（`blank()`）で、変える欄だけを上書きする。
 *
 * - **コンテキスト長 16,384** — 大きくするほど最初に確保するメモリが増え、CPU では入力が長いほど遅い。プロンプトの
 *   小さいサーヴァント向けの値で、足りなければ利用者が上げる
 * - **タイムアウト 30 分** — 0.6B でも入力 16K の処理に約 5 分かかる（P0 実測）。外の接続先の既定 300 秒では、
 *   動いているのに切れる
 * - **試行 1 回** — 待ちきれずに切った要求を頭からやり直しても、同じだけ待つ
 *
 * 接続先・プロトコル・鍵は保存の入口（コア）が固定するので、ここでは決めない。
 */
export function localTemplateDraft(
  base: ModelTemplate,
  model: LocalModelRef,
  existingIds: readonly ModelTemplateId[],
): ModelTemplate {
  const stem = model.file.replace(/\.gguf$/i, "");
  const slug = stem.toLowerCase().replace(/[^a-z0-9]+/g, "_").replace(/^_+|_+$/g, "");
  const first = `local_${slug}`;
  let id = first;
  for (let n = 2; existingIds.includes(id); n += 1) id = `${first}_${n}`;
  return {
    ...base,
    id,
    name: stem,
    model: stem,
    localModel: { repo: model.repo, file: model.file },
    contextLength: 16_384,
    maxOutputTokens: 4_096,
    requestTimeoutSecs: 1_800,
    maxRetries: 1,
  };
}

/** 取得が止まった理由。ホストの `FailureReason::as_str` と同じ（走査テストが突き合わせる）。 */
export const DOWNLOAD_FAILURES = [
  "host_refused",
  "too_many_redirects",
  "http",
  "no_space",
  "sha_mismatch",
  "size_mismatch",
  "cancelled",
  "unexpected",
  "file_not_found",
  "network",
  "io",
  "unsupported",
  "bad_archive",
] as const;

/** 始められなかった理由（`StartOutcome` のうち `started` 以外）。 */
export const START_REFUSALS = ["busy", "bad_name", "unsupported"] as const;

/** サーバーを使えない理由。コアの `LocalModelReason::as_str` と同じ（走査テストが突き合わせる）。 */
export const LOCAL_MODEL_REASONS = [
  "not_running",
  "start_failed",
  "missing_runtime",
  "missing_model",
  "missing_library",
] as const;

/** 辞書の鍵と引数。 */
export interface LocalText {
  key: string;
  params: Record<string, string | number>;
}

/** どこで動いているかの文と色。 */
export interface PlacementText extends LocalText {
  tone: "run" | "warn" | "dim";
}

/**
 * どこで動いているかの文（Spec 87 D3）。**読めなかったときは何も言わない**（`null`）— サーバーのログの書式が
 * 変わっただけのときに、GPU とも CPU とも言わない。一部だけ載った形と、GPU で起こせなかった形だけが注意色。
 */
export function placementText(placement: LocalPlacement | null | undefined): PlacementText | null {
  if (!placement || placement.device === "unknown") return null;
  if (placement.device === "cpu") {
    return placement.fellBack
      ? { key: "localModels.placement.cpuFallback", params: {}, tone: "warn" }
      : { key: "localModels.placement.cpu", params: {}, tone: "dim" };
  }
  const params = { layers: placement.layers, total: placement.total };
  return placement.layers < placement.total
    ? { key: "localModels.placement.gpuPartial", params, tone: "warn" }
    : { key: "localModels.placement.gpu", params, tone: "run" };
}

/** 進みの割合（0〜100）。全体が分からなければ `null`。 */
export function downloadPercent(download: LocalDownload): number | null {
  if (!download.total) return null;
  return Math.min(100, Math.floor((download.done / download.total) * 100));
}

/**
 * 止まった理由の文。**401 と 403 は別の文にする** — Hugging Face は、同意の要るモデルだけでなく
 * **存在しない repo にも 401 を返す**（2026-12-22 に確かめた）ので、「HTTP 401」だけでは次の手が分からない。
 */
export function failureText(failure: LocalDownloadFailure): LocalText {
  switch (failure.reason) {
    case "http":
      return failure.status === 401 || failure.status === 403
        ? { key: "localModels.failure.http_denied", params: { status: failure.status } }
        : { key: "localModels.failure.http", params: { status: failure.status ?? "-" } };
    case "no_space":
      return {
        key: "localModels.failure.no_space",
        params: { need: formatSize(failure.need ?? 0), available: formatSize(failure.available ?? 0) },
      };
    default:
      return { key: `localModels.failure.${failure.reason}`, params: {} };
  }
}
