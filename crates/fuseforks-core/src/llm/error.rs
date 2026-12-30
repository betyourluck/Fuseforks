//! LLM 境界の失敗型。
//!
//! Kataribe `crates/llm_client/src/error.rs` の設計を継承している。要点は 3 つ:
//!
//! 1. **`Parse` は raw を保持する** — 却下理由と一緒にモデルへ差し戻して再生成させる燃料になる。
//!    raw を捨てると「JSON が壊れていた」以上のことが言えなくなり、自己修復が組めない。
//! 2. **`Blocked` を `EmptyResponse` から分離する** — 安全フィルタで弾かれた応答を
//!    200 + 空本文で返すプロバイダがあり、理由を捨てると一律「空の応答」になって診断不能になる。
//! 3. **`is_transient` が再試行の唯一の判断軸** — HTTP 障害 / 推論の空応答 / `Api` のうち
//!    [`crate::llm::retry::RetryClass`] の判定が Retry のもの（429 / 529 / 5xx。ただし
//!    `insufficient_quota` は 429 でも止める）だけが再試行対象。`Blocked` と `Parse` は
//!    同じ入力を再送しても回復しないので対象外。分類は `Api` 自身が持つ（Spec 52 D1 —
//!    `CoreError::is_retryable` から引数無しで呼ばれるので、材料を外から渡せない）。

use thiserror::Error;

/// LLM 呼び出しで発生しうる失敗。
#[derive(Debug, Error)]
pub enum LlmError {
    /// 設定不備（API キー未設定など）。ネットワークへ出る前に弾く。
    #[error("LLM 設定エラー: {0}")]
    Config(String),

    /// HTTP 層の失敗（接続不能・タイムアウト・TLS）。
    ///
    /// `detail` は **source 連鎖を平坦化した文面**。reqwest の
    /// "error sending request for url" は真因をラップして隠すため、
    /// "…: operation timed out" のような根本原因まで surface させる。
    #[error("HTTP エラー: {detail}")]
    Http {
        /// 元の reqwest エラー。
        #[source]
        source: reqwest::Error,
        /// source 連鎖を平坦化した詳細。
        detail: String,
        /// **こちらが待ち切れずに切った**ときの、その待ち時間（テンプレートの「タイムアウト(秒)」。2026-11-21）。
        ///
        /// 付けるのは秒数を知っている `HttpLlmBackend` だけ（[`LlmError::with_request_timeout`]）。
        /// reqwest のエラーから作った直後は `None` で、タイムアウトでない失敗（接続拒否・DNS・TLS）には
        /// 付かない。読むのは [`LlmError::timed_out_after`] → `ErrorPayload.timeout_secs` → 画面の
        /// `formatError`（表示の言語で「N 秒以内に応答がなかった・延ばすと通ることがある」を添える）。
        timeout: Option<std::time::Duration>,
    },

    /// API がエラーステータスを返した。再試行の可否は `class` が決める（Spec 52）。
    ///
    /// `class` / `retry_after` / `hint_src` は client が応答を受けた地点で 1 回だけ決める
    /// （status + adapter の `error_signal` → `retry::classify`、ヘッダと本文の待ち時間を
    /// マージ）。以後この error を読む側は JSON を見直さない。
    #[error("API エラー (status={status}): {body}")]
    Api {
        /// HTTP ステータスコード。
        status: u16,
        /// 応答本文（先頭のみ）。
        body: String,
        /// 再試行の分類。`is_transient` はこれだけを読む。
        class: crate::llm::retry::RetryClass,
        /// プロバイダの機械可読コード（先頭 40 字）。計器の `code=` に出すだけで、
        /// 判定は `class` が済ませている。
        code: Option<String>,
        /// サーバーが明示した待ち時間。ヘッダと本文の両方があれば大きいほう。
        retry_after: Option<std::time::Duration>,
        /// `retry_after` の出所（計器用）。
        hint_src: crate::llm::retry::HintSource,
    },

    /// **この接続先は画像を受け付けない** — WebP の添付が 400 で拒否され、JPEG に替えて送り直しても 400 だった
    /// （Spec 23 D3 の JPEG フォールバック。OpenAI 互換の口だけ）。`body` は 2 回目の接続先の原文。
    ///
    /// 2026-10-20 までは `Api { status: 400 }` の本文を日本語固定の「この接続先は画像を受け付けません（WebP と
    /// JPEG の両方が拒否されました）。画像なしで送り直してください。…」へ差し替えて返していた。言語を知らない
    /// LLM の層で文を作ると英語の村の表示と失敗の注記に日本語が混ざるので、**事実だけをこの variant で運び、
    /// 文にするのは言語を知っている層**（画面の `formatError` / 失敗したターンの注記）。
    ///
    /// **表示と `code()` は 400 の `Api` と同じにしてある**（利用者から見ればどちらも接続先の 400 で、違いは
    /// 添える案内だけ）。再試行しない・個体を止める扱いも従来の 400 と同じ（`is_transient` が偽）。
    #[error("API エラー (status=400): {body}")]
    ImagesRejected {
        /// 2 回目（JPEG）の応答本文（先頭のみ）。
        body: String,
    },

    /// **この端末のローカルのモデルを使えない**（Spec 86・`local_llm_contract` 14）。サーバーが動いていない・
    /// 起こせない・モデルや実行ファイルが無い。
    ///
    /// 理由は閉じた値（[`crate::llm::local::LocalModelReason`]）で運び、**文にするのは画面**
    /// （`ErrorPayload.localModel` → `formatError`）。表示の文面は診断用の原文で、`detail` はホストが見た事実
    /// （`server.log` の 1 行など。鍵と URL は入れない）。非一過性（同じ状態のまま再送しても通らない）。
    #[error("ローカルのモデル {model} を使えません ({}): {detail}", reason.as_str())]
    LocalModel {
        /// `owner/name/file.gguf`。
        model: String,
        /// 閉じた理由。
        reason: crate::llm::local::LocalModelReason,
        /// 診断用の原文。
        detail: String,
    },

    /// 応答が空。理由が `length` 以外の場合（プロバイダが 200 + 空本文を返した等）。
    /// 再抽選で回復しうるため一過性として扱う。
    #[error("LLM が空の応答を返しました")]
    EmptyResponse,

    /// **出力上限に達して、本文もツール呼び出しも成立しなかった**（`finish = length`）。
    ///
    /// 2 種類の原因が同じワイヤ形になる — (a) 推論モデルが出力予算を思考に
    /// 使い切った、(b) 生成物（長い本文・大きなツール引数）が上限で切れた。
    /// **どちらも同じ入力を再送すれば同じ所で切れる**ので非一過性として扱う。
    ///
    /// 以前は [`Self::EmptyResponse`] に畳んで一過性としていたが、実機で
    /// 2 回連続の同一失敗を観測した（README 全文の英訳を 1 回のツール引数へ
    /// 載せようとして `max_output_tokens` の既定 4,096 を超えた。2026-07-31）。
    /// 再試行はバックオフと課金だけを増やし、画面には「空の応答」としか
    /// 出ないため、利用者が上限に当たったことに辿り着けなかった。
    ///
    /// **`usage` を運ぶ。** この失敗はプロバイダが 200 を返した後に**こちらが**
    /// `Err` へ変えるものなので、課金は起きている。以前は `limit` しか持たず、
    /// `?` で伝播した瞬間に usage が捨てられて**カードにも予算にも `turn:` 行にも
    /// 出なかった**（`failures.md` #103 — 上限を小さくした個体が失敗し続けると、
    /// 予算が減らないまま課金だけが増える）。`Err` に変換する地点で
    /// 「捨てている中身に後で数えたいものが入っていないか」を問い、入っていたので載せた。
    #[error(
        "出力上限に達し、応答が途中で切れました（{limit} トークン）。\
         モデルテンプレートの「最大出力トークン」を上げるか、依頼を分割してください"
    )]
    OutputTruncated {
        /// 適用されていた上限。次の一手（どこまで上げるか）の判断材料になる。
        limit: u32,
        /// 切れた応答が払った量。統計・予算・`turn:` 行へ**失敗しても**計上する。
        usage: crate::llm::Usage,
    },

    /// プロバイダが応答をブロックした（安全フィルタ・利用規約）。
    /// 同じ入力の再送では回復しないので非一過性。
    #[error("プロバイダが応答をブロックしました (理由: {reason})")]
    Blocked {
        /// プロバイダが示した理由。
        reason: String,
    },

    /// **往復の最中に、打ち切り（■）で呼び出しを落とした**（Spec 91・`hard_stop` 2）。
    ///
    /// 要求は送り始めていて、応答は受け取っていない。返すのは `chat_cancellable` だけで、token が
    /// 立ったときに限る。**再試行の待ちで切れたときはこの variant にならない** — あちらは
    /// 「いま受けた失敗」をそのまま返す（送り直していないので、払いを見積もる対象が無い）。
    ///
    /// 非一過性（再試行しない・JPEG の送り直しも画像を外した送り直しも起こさない）。`usage()` は `None` —
    /// 応答が無いので実測は無く、入力の見積もりは村の予算を知っているターンの層が作る。ターンの層は
    /// この variant を見て、打ち切りの場所を `cut=llm` と数える（失敗の本文は読まない）。
    #[error("打ち切りにより、応答を待たずに呼び出しをやめました")]
    CutInFlight,

    /// ツール呼び出しを強制したのに、tool_call も JSON 本文も得られなかった。
    #[error("構造化出力が得られませんでした (tool_call 不在かつ本文も JSON ではない)")]
    NoStructuredOutput,

    /// 構造化出力の JSON パースに失敗した。**`raw` を保持**して再生成に使えるようにする。
    #[error("構造化出力のパースに失敗しました: {source}")]
    Parse {
        /// 元のパースエラー。
        #[source]
        source: serde_json::Error,
        /// パースに失敗した生文字列。再生成プロンプトに添える。
        raw: String,
    },
}

/// reqwest エラーから [`LlmError::Http`] を作る。
///
/// source 連鎖を平坦化して `detail` に畳み込み、
/// "error sending request for url (...)" の下に隠れた timeout / connect / TLS の真因を見せる。
impl From<reqwest::Error> for LlmError {
    fn from(source: reqwest::Error) -> Self {
        let mut detail = source.to_string();
        let mut cause: Option<&(dyn std::error::Error + 'static)> =
            std::error::Error::source(&source);
        while let Some(inner) = cause {
            detail.push_str(": ");
            detail.push_str(&inner.to_string());
            cause = inner.source();
        }
        LlmError::Http {
            source,
            detail,
            timeout: None,
        }
    }
}

impl LlmError {
    /// 本文もヘッダも読まずに組む [`Self::Api`]（分類は status 既定・待ち時間なし）。
    /// テストと、文面を差し替えて返す経路（JPEG フォールバック）のための入口。
    pub fn api(status: u16, body: impl Into<String>) -> Self {
        Self::Api {
            status,
            body: body.into(),
            class: crate::llm::retry::classify(status, None),
            code: None,
            retry_after: None,
            hint_src: crate::llm::retry::HintSource::None,
        }
    }

    /// UI 側の分岐に使う安定コード。
    pub fn code(&self) -> &'static str {
        match self {
            Self::Config(_) => "LLM_CONFIG",
            Self::Http { .. } => "LLM_HTTP",
            // 画像の拒否も UI から見れば接続先の 400。違いは `images_rejected()` が運ぶ。
            Self::Api { .. } | Self::ImagesRejected { .. } => "LLM_API",
            Self::EmptyResponse => "LLM_EMPTY_RESPONSE",
            Self::OutputTruncated { .. } => "LLM_OUTPUT_TRUNCATED",
            Self::Blocked { .. } => "LLM_BLOCKED",
            Self::NoStructuredOutput => "LLM_NO_STRUCTURED_OUTPUT",
            Self::Parse { .. } => "LLM_PARSE",
            Self::LocalModel { .. } => "LLM_LOCAL_MODEL",
            Self::CutInFlight => "LLM_CUT_IN_FLIGHT",
        }
    }

    /// 接続先が **60 秒を超える待ち**を明示したので再試行をやめた失敗なら、その待ち時間（2026-10-19）。
    ///
    /// `chat_with_backoff` が `WaitPlan::StopHintTooLong` で返すのはちょうどこの形 — 分類が Retry で、
    /// 明示値（`retry_after`）が [`MAX_HONORED_RETRY_AFTER`](crate::llm::retry::MAX_HONORED_RETRY_AFTER) を
    /// 超える（判定は `plan_wait` と同じ厳密な大なり）。**経路ではなくエラーの形から決める**ので、
    /// 印の欄を足さずに済む。
    ///
    /// それまでは LLM の層が日本語固定の「プロバイダは N 秒後の再試行を求めています」を `body` の先頭へ
    /// 書き足していた。この層は村の言語を知らないので、英語の村のエラー表示と失敗の注記に日本語が
    /// 混ざった。**秒数はこの関数で読み、文にするのは言語を知っている層**（画面の `formatError` /
    /// 失敗したターンの注記）。`body` は接続先の原文のまま。
    pub fn retry_after_too_long(&self) -> Option<std::time::Duration> {
        use crate::llm::retry::{verdict, Verdict, MAX_HONORED_RETRY_AFTER};
        match self {
            Self::Api {
                class,
                retry_after: Some(hint),
                ..
            } if verdict(*class) == Verdict::Retry && *hint > MAX_HONORED_RETRY_AFTER => Some(*hint),
            _ => None,
        }
    }

    /// この接続先が画像を受け付けなかった（WebP も JPEG も 400）失敗か（2026-10-20）。読むのは画面
    /// （`ErrorPayload.images_rejected`）と失敗したターンの注記 — どちらも言語を知っている側で文にする。
    pub fn images_rejected(&self) -> bool {
        matches!(self, Self::ImagesRejected { .. })
    }

    /// 送信がタイムアウトで切れた失敗なら、切った待ち時間を付ける（2026-11-21）。それ以外は何も変えない。
    ///
    /// 呼ぶのは `HttpLlmBackend` の 1 往復の出口だけ — 何秒で切ったかを知っているのはそこしか無い。
    /// 判定は reqwest の `is_timeout()` で、接続拒否・DNS・TLS の失敗には付けない（付けると「延ばせば通る」と
    /// 誤った手を指す）。
    pub fn with_request_timeout(self, limit: std::time::Duration) -> Self {
        match self {
            Self::Http { source, detail, .. } if source.is_timeout() => Self::Http {
                source,
                detail,
                timeout: Some(limit),
            },
            other => other,
        }
    }

    /// こちらの待ち時間で切った失敗なら、その待ち時間（2026-11-21）。読むのは画面（`ErrorPayload.timeout_secs`）。
    ///
    /// 文にするのは言語を知っている画面の `formatError`（`retry_after_too_long` / `images_rejected` と同じ形）。
    /// 失敗したターンの注記には入れない — 待ち時間はモデルではなく利用者が変える設定なので。
    pub fn timed_out_after(&self) -> Option<std::time::Duration> {
        match self {
            Self::Http { timeout, .. } => *timeout,
            _ => None,
        }
    }

    /// 再試行で回復しうるか。
    ///
    /// 対象は HTTP 障害・理由不明の空応答・`Api` のうち分類が Retry のもの
    /// （[`crate::llm::retry::verdict`]。429 / 529 / 5xx、ただし `insufficient_quota` は止める）。
    /// `Blocked` / `Parse` / `Config` は同じ入力を再送しても回復しないため除外する。
    /// `OutputTruncated` も除外 — 上限は入力に対して決定的なので、再送すれば
    /// 同じ所で切れる（実機で 2 回連続の同一失敗を観測。2026-07-31）。
    pub fn is_transient(&self) -> bool {
        use crate::llm::retry::{verdict, Verdict};
        match self {
            Self::Http { source, .. } => {
                source.is_timeout() || source.is_connect() || source.is_request()
            }
            Self::Api { class, .. } => verdict(*class) == Verdict::Retry,
            Self::EmptyResponse => true,
            _ => false,
        }
    }

    /// **払ったことが分かっている失敗**が運ぶ使用量（`failures.md` #103）。
    ///
    /// エラーごとに「払ったか」が違うので一律には答えられない —
    /// 400（生成前・払っていない）/ 出力上限（払っている）/ タイムアウト
    /// （払ったかどうか分からない）/ DNS（払っていない）。**`Some` を返すのは
    /// プロバイダが 200 を返した後にこちらが `Err` へ変えた variant だけ**で、
    /// 今は [`Self::OutputTruncated`] のみ。「分からない」は `None`
    /// （楽観の 0 と同じ値になるが、ここで見積もりを捏造しない — 見積もりは
    /// 呼び出し側の規程 `usage_fallback` の仕事）。
    ///
    /// 読むのは `turn.rs` の飛行中台帳（`TurnSpend`）で、**成功と同じ経路で**
    /// 統計・予算の清算・`turn:` 行へ入れる。variant を増やして払いが分かる形に
    /// なったら、ここへ腕を足せば台帳側は 1 行も変わらない。
    pub fn usage(&self) -> Option<&crate::llm::Usage> {
        match self {
            Self::OutputTruncated { usage, .. } => Some(usage),
            _ => None,
        }
    }

    /// 再生成プロンプトへ添えるための生文字列（保持している場合）。
    pub fn raw_output(&self) -> Option<&str> {
        match self {
            Self::Parse { raw, .. } => Some(raw),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transient_classification_matches_retry_policy() {
        assert!(LlmError::EmptyResponse.is_transient());
        assert!(LlmError::api(429, "").is_transient());
        assert!(LlmError::api(503, "").is_transient());
        assert!(LlmError::api(529, "").is_transient());
        assert!(!LlmError::api(400, "").is_transient());
        assert!(!LlmError::api(401, "").is_transient());
        // 分類が Stop なら 429 でも止まる（Spec 52 で変わった挙動の 1 つ）。
        let billing = LlmError::Api {
            status: 429,
            body: String::new(),
            class: crate::llm::retry::RetryClass::Billing,
            code: Some("insufficient_quota".into()),
            retry_after: None,
            hint_src: crate::llm::retry::HintSource::None,
        };
        assert!(!billing.is_transient(), "課金切れは再送しても回復しない");
        assert!(
            !LlmError::Blocked {
                reason: "SAFETY".into()
            }
            .is_transient()
        );
        assert!(!LlmError::Config("キー未設定".into()).is_transient());
    }

    /// 天井超えの判定は `plan_wait` と同じ境界（厳密な大なり）で、分類が Retry のときだけ。
    #[test]
    fn retry_after_too_long_matches_the_stop_on_a_long_hint() {
        use crate::llm::retry::{HintSource, RetryClass};
        use std::time::Duration;
        let with = |class: RetryClass, secs: u64| LlmError::Api {
            status: 429,
            body: String::new(),
            class,
            code: None,
            retry_after: Some(Duration::from_secs(secs)),
            hint_src: HintSource::Header,
        };
        // 60 秒は待つ側（StopHintTooLong にならない）。61 秒から止まる側。
        assert_eq!(with(RetryClass::RateLimit, 60).retry_after_too_long(), None);
        assert_eq!(
            with(RetryClass::RateLimit, 61).retry_after_too_long(),
            Some(Duration::from_secs(61))
        );
        // 分類が Stop（課金切れ）なら明示値があっても「待ちが長すぎて止めた」ではない。
        assert_eq!(with(RetryClass::Billing, 3600).retry_after_too_long(), None);
        // 明示値が無い失敗・Api 以外は None。
        assert_eq!(LlmError::api(429, "").retry_after_too_long(), None);
        assert_eq!(LlmError::EmptyResponse.retry_after_too_long(), None);
    }

    /// タイムアウトでない HTTP の失敗と HTTP 以外の失敗には、待ち時間を付けない（2026-11-21）。
    /// タイムアウトに付くことは `tests/request_timeout_guidance.rs` が実際に待ち切れない要求で確かめる。
    #[test]
    fn only_a_timeout_carries_the_request_timeout() {
        let limit = std::time::Duration::from_secs(120);
        let built = reqwest::Client::new().get("not a url").build().unwrap_err();
        assert!(!built.is_timeout(), "前提: タイムアウトではない reqwest の失敗");
        let err = LlmError::from(built).with_request_timeout(limit);
        assert_eq!(err.timed_out_after(), None);
        assert_eq!(err.code(), "LLM_HTTP");

        assert_eq!(LlmError::api(504, "").with_request_timeout(limit).timed_out_after(), None);
        assert_eq!(LlmError::EmptyResponse.with_request_timeout(limit).timed_out_after(), None);
    }

    /// 払ったことが分かる失敗だけが usage を運ぶ（#103）。
    ///
    /// 対照を同じテストで取る — 400 は生成前なので `None`。`OutputTruncated` だけ
    /// `Some` を返すことを見ないと、「常に None」の実装（= 修正前）と区別が付かない。
    #[test]
    fn only_paid_failures_carry_usage() {
        let paid = crate::llm::Usage {
            prompt: 23_440,
            completion: 64,
            cache_read: 12_000,
            cache_write: 0,
            cache_write_1h: 0,
            reasoning: 64,
        };
        let truncated = LlmError::OutputTruncated {
            limit: 64,
            usage: paid,
        };
        assert_eq!(truncated.usage(), Some(&paid), "上限切れは払った量を運ぶ");

        let rejected = LlmError::api(400, "");
        assert_eq!(rejected.usage(), None, "400 は生成前なので払っていない");
        assert_eq!(LlmError::EmptyResponse.usage(), None, "分からないものは None");
    }

    #[test]
    fn parse_error_preserves_raw_for_regeneration() {
        let raw = r#"{"broken": "#;
        let source = serde_json::from_str::<serde_json::Value>(raw).unwrap_err();
        let err = LlmError::Parse {
            source,
            raw: raw.to_owned(),
        };

        assert_eq!(err.raw_output(), Some(raw));
        assert!(!err.is_transient());
    }
}
