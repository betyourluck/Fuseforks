//! HTTP クライアント核。プロバイダ判定・認証・再試行を持ち、形の翻訳は adapter に委ねる。
//!
//! 責務の線引き（Kataribe から継承）:
//! - **adapter**: canonical ⇄ wire の純関数。ネットワークを知らない。
//! - **client 核**: URL 組み立て・ヘッダ・タイムアウト・指数バックオフ再試行。wire の中身を知らない。
//!
//! この分離があると、プロバイダを 1 つ足す作業が adapter 1 ファイルと
//! [`Provider`] への 1 バリアント追加に閉じる。

use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use super::canonical::{ChatRequest, ChatResponse, Effort};
use super::error::LlmError;
use super::{
    BackendResolution, LlmBackend, anthropic, gemini, meta_responses, openai_compat,
    openai_responses, perplexity_responses, wire, xai_responses,
};
use crate::model::{CredentialSource, ModelTemplate};
use crate::secret::SecretStore;

/// エラー応答本文をログ・UI に載せる際の最大**バイト数**（文字数ではない）。
/// プロバイダによっては HTML を丸ごと返すため、青天井にしない。
///
/// **切り詰めは表示のため**で、分類（`error_signal`）は切る前の本文で読む（Spec 77 #2 — Gemini の 429 は
/// `RetryInfo` が `details[]` の最後に来るので、先に切ると最初に失われるのが待ち時間だった）。
const MAX_ERROR_BODY: usize = 2_000;

/// エラー応答本文を読む上限（分類に使う）。エラー本文は先頭だけあれば足りるので、超えた分は
/// 読まずに捨てる（Spec 77 N5）。実測のエラー本文は最大 1,375 バイト（Gemini の 429）。
const MAX_ERROR_READ: usize = 64 * 1024;

/// 成功した応答本文を読む上限（Spec 77 N5）。超えたら残りを読まずに失敗にする — `text()` は
/// 全部読んでから返すので、送り終えない相手には待ちの上限まで止まり、桁外れの本文にはその大きさの
/// メモリを確保していた。応答は画像の写しや web 検索の結果を含んでも数 MB に収まる。
const MAX_RESPONSE_BODY: usize = 32 * 1024 * 1024;

/// `text` を `max` バイト以下に切る。**文字の途中では切らず、直前の文字の境界まで戻る。**
///
/// `String::truncate` は切る位置が UTF-8 の文字の途中だと panic する。2026-10-19 まではエラー本文を
/// それで切っていたので、2,000 バイト目が日本語などの多バイト文字の途中に来る本文で、エラーを返すはずの
/// 呼び出しが panic した（`tests/error_body_truncation.rs`）。`str::floor_char_boundary` は MSRV 1.89 では
/// 使えないので手で戻る（文字は最大 4 バイトなので高々 3 回）。
fn truncate_on_char_boundary(text: &mut String, max: usize) {
    if text.len() <= max {
        return;
    }
    let mut cut = max;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    text.truncate(cut);
}

/// LLM の話し方（ワイヤプロトコル）。
///
/// OpenAI 互換層はプロンプトキャッシュの指示を通せないため、Anthropic へは
/// ネイティブ Messages API を使う。マルチエージェントでは同じシステムプロンプトを
/// エージェント数ぶん毎ターン送るので、キャッシュの有無が運用コストを直接左右する。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    /// `POST {base_url}/chat/completions` + `Authorization: Bearer`。
    /// OpenAI / Grok / ローカル互換サーバ。
    OpenAiCompat,
    /// `POST {base_url}/messages` + `x-api-key` + `anthropic-version`。
    Anthropic,
    /// `POST {base_url}/models/{model}:generateContent` + `x-goog-api-key`。
    ///
    /// Gemini は OpenAI 互換の口も持っており、**関数呼び出しだけならそちらで足りる**。
    /// この経路が要るのは Google 検索による接地を使うときだけで、互換層は
    /// `google_search` を `400 Invalid tool type` で拒否する（実測 2026-07-29）。
    Gemini,
    /// `POST {base_url}/responses` + `Authorization: Bearer`（Spec 31）。
    ///
    /// xAI も OpenAI 互換の口を持っており、**関数呼び出しだけならそちらで足りる**。
    /// この経路が要るのは Grok の Live Search を使うときだけで、legacy の
    /// `search_parameters` は HTTP 410 Gone（実測 2026-08-09）。Gemini と同じ構図の 2 例目。
    XaiResponses,
    /// `POST {base_url}/responses` + `Authorization: Bearer`（Spec 34）。
    ///
    /// OpenAI も互換の口を持っており、**関数呼び出しだけならそちらで足りる**。
    /// この経路が要るのは 3 つ — 思考の**要約本文**（互換の口には来ない）/
    /// web 検索（一般の gpt-5 系では Responses 専用）/ `failures.md` #77 の代償
    /// （互換の口はツールと思考を併用できず `reasoning_effort: "none"` を
    /// 強制していた）。gemini / xai_responses と同じ構図の 3 例目。
    OpenAiResponses,
    /// `POST {base_url}/responses` + `Authorization: Bearer`（Spec 37）。
    ///
    /// Meta も OpenAI 互換の口を持っており、**関数呼び出しだけならそちらで足りる**。
    /// この経路が要るのは web 検索を使うときだけで、互換の口に検索は露出していない。
    /// gemini / xai_responses / openai_responses と同じ構図の 4 例目。
    ///
    /// **`tool_choice` は `"auto"` のみ**（実測）。強制ツール呼び出しは表現できない。
    MetaResponses,
    /// `POST {base_url}/responses` + `Authorization: Bearer`（Spec 45）。
    ///
    /// Perplexity Agent API（`/v1/agent`）の OpenAI 互換エイリアス。
    /// **Chat Completions の口を持たない**（`/v1/chat/completions` は 404 —
    /// 実測 2026-08-19。互換の口も持つ xAI / Meta / Gemini と逆）。
    /// この経路が要るのは 4 つ — 固有スキルのゲート / `*_results` 系の出典 /
    /// carries の差（PDF を運べない）/ `usage.cost`（Spec 45 D1）。
    PerplexityResponses,
}

impl Provider {
    /// 全ワイヤ。`carries` の表を横断して読むとき（案内文の組み立て・検査）に使う。
    pub const ALL: [Self; 7] = [
        Self::OpenAiCompat,
        Self::Anthropic,
        Self::Gemini,
        Self::XaiResponses,
        Self::OpenAiResponses,
        Self::MetaResponses,
        Self::PerplexityResponses,
    ];

    /// base URL からワイヤプロトコルを推定する。
    ///
    /// 明示設定があればそちらが優先で、これは未設定時の既定。
    /// 判定できないホスト（自前プロキシなど）は OpenAI 互換に落とす。
    /// 互換を名乗るサーバのほうが圧倒的に多く、外したときの傷が浅いため。
    ///
    /// **`generativelanguage.googleapis.com` を Gemini へ倒さないのは意図的。**
    /// 既存のテンプレートはその base URL を OpenAI 互換として使って動いており、
    /// 自動判定を変えると、設定を触っていない利用者のエージェントが黙って
    /// 別のワイヤへ移る。ネイティブ経路は明示選択でだけ有効になる。
    pub fn detect(base_url: &str) -> Self {
        if base_url.contains("api.anthropic.com") {
            Self::Anthropic
        } else if base_url.contains("api.perplexity.ai") {
            // Spec 45 D8。`generativelanguage` を Gemini へ倒さない判断（下）と
            // 逆に見えるが、前提が逆 — あちらは「互換で現に動いている」既存を
            // 守る側、こちらは互換の口が存在しない（404）ので、未指定 +
            // api.perplexity.ai は**既に壊れている構成**。倒すことは直す向きに
            // しか働かない。
            Self::PerplexityResponses
        } else {
            Self::OpenAiCompat
        }
    }

    /// **このワイヤがその種別の添付を運べるか**（Spec 36 D2。契約は
    /// `attachment_contract` の carries 表）。
    ///
    /// **全 20 マスを P0 の probe で観測して決めた表**（2026-08-12）。判定は
    /// HTTP 200 ではなく内容の照合で、`false` は 400 の受理集合列挙
    /// （OpenAI / Anthropic）か untagged enum の 422（xAI）による構造判定。
    ///
    /// **これは「ワイヤに書ける形があるか」だけを答える。**
    /// そのモデルが受理するかは別の層で、400 として画面へ出る
    /// （互換の口に `input_audio` は実在するが、音声非対応モデルは拒む）。
    /// 構造的に不可能なものと実行時拒否を同じ層で扱うと、画面で区別できなくなる。
    ///
    /// **表は provider ごとに 1 腕で書く。種別側にワイルドカードを使わない。**
    ///
    /// 初版は `match (self, kind)` に `(_, K::Image) => true` のような腕を並べて
    /// いたが、**それでは `Provider` に variant を足したときコンパイラが指さず、
    /// 新しいワイヤが既定値を黙って受け取る**（`variant_addition_sites` が
    /// 「ワイルドカード match は新 variant を黙って吸う」と書いている形そのもの。
    /// #62 と同族）。**新しいワイヤが 4 種別それぞれを運べるかは probe でしか
    /// 決まらない**のに、既定値が入ると「測っていない値」が表に載る。
    ///
    /// 並びは `[image, audio, video, pdf]` — **`tests/carries_table.rs` の
    /// 凍結表と同じ順序**にしてある（読み比べるときに並べ替えを挟まない）。
    pub fn carries(self, kind: crate::attachment::AttachmentKind) -> bool {
        use crate::attachment::AttachmentKind as K;
        let [image, audio, video, pdf] = match self {
            // 互換の口は音声の欄を持つ（受理はモデル次第 — gpt-5.6-luna は拒む）。
            Self::OpenAiCompat => [true, true, false, true],
            Self::Anthropic => [true, false, false, true],
            // 4 種別すべてを運ぶ唯一のワイヤ（Spec 36 D8 を覆した理由）。
            Self::Gemini => [true, true, true, true],
            // xAI の PDF は**公式文書に記述が無いのに通った**
            // （文書と実装の乖離 2 例目。1 例目は Spec 23 の WebP）。
            Self::XaiResponses => [true, false, false, true],
            Self::OpenAiResponses => [true, false, false, true],
            // **Gemini に次ぐ 2 本目の「4 種別すべて」**（Spec 37 P0 で内容照合まで）。
            // 動画まで通ったのは予測を覆した — openai_responses からの類推で
            // ✗ と書くところを、payload 無しの `input_video` が
            // 「video_url か file_id が要る」と名指しで 400 を返したので撃てた。
            Self::MetaResponses => [true, true, true, true],
            // Spec 45 の probe（2026-08-27）。**本家 open_ai_responses と PDF の
            // マスが割れている**（`invalid type "input_file"` の名指し拒否）—
            // 相乗りをやめて 7 本目を切った根拠の 1 つ。画像 ✓ はワイヤの層で、
            // **`perplexity/deepseek-v4-flash-0731` はモデル層で画像を拒否する**
            // （内容照合は gemini-3-flash-preview 経由。Spec 45 D11）。
            Self::PerplexityResponses => [true, false, false, false],
        };
        match kind {
            K::Image => image,
            K::Audio => audio,
            K::Video => video,
            K::Pdf => pdf,
        }
    }

    /// ログと計器に出す安定した名前。
    ///
    /// **`turn:` 行の `backend=`（Spec 34）と `attachment kind:` 行の
    /// `provider=`（Spec 36）が同じ語を使う** — 表を 2 箇所に持つと、
    /// 片方だけ直したときに同じログの中で別名になる。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenAiCompat => "openai-compat",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::XaiResponses => "xai-responses",
            Self::OpenAiResponses => "openai-responses",
            Self::MetaResponses => "meta-responses",
            Self::PerplexityResponses => "perplexity-responses",
        }
    }

    /// base URL に付けるパス。
    ///
    /// Gemini だけモデル名が URL に埋まるため `&'static str` を返せない。
    fn path(self, model: &str) -> String {
        match self {
            Self::OpenAiCompat => "/chat/completions".to_owned(),
            Self::Anthropic => "/messages".to_owned(),
            Self::Gemini => gemini::path(model),
            Self::XaiResponses
            | Self::OpenAiResponses
            | Self::MetaResponses
            | Self::PerplexityResponses => "/responses".to_owned(),
        }
    }
}

/// 1 バックエンド分の接続設定。
///
/// [`ModelTemplate`] は「ユーザーが GUI で編集する設定」、こちらは
/// 「API キーを解決した実行時の設定」。秘密の解決点をここ 1 箇所に閉じている。
#[derive(Debug, Clone)]
pub struct LlmConfig {
    /// 例: `https://api.openai.com/v1`。末尾のスラッシュは除去される。
    pub base_url: String,
    /// 解決済みの API キー。
    pub api_key: String,
    /// モデル名。
    pub model: String,
    /// サンプリング温度。`None` なら送らない。
    pub temperature: Option<f32>,
    /// 最大出力トークン数。
    pub max_tokens: u32,
    /// 1 リクエストのタイムアウト。
    pub request_timeout: Duration,
    /// 最大試行回数（初回を含む）。
    pub max_retries: u32,
    /// ツール呼び出しを使うか。`false` ならプロンプトで JSON 出力を指示する。
    /// `Provider::Anthropic` では無視される（ネイティブ経路は常にツールを使う）。
    pub use_tools: bool,
    /// ワイヤプロトコル。
    pub provider: Provider,
    /// 推論の深さ。`None` なら送らない。
    pub effort: Option<Effort>,
    /// Google 検索による接地を有効にするか。[`Provider::Gemini`] でのみ効く。
    pub google_search: bool,
    /// Grok の Live Search（web 検索）。[`Provider::XaiResponses`] でのみ効く。
    /// 値は [`ModelTemplate::xai_web_search_active`] の判定済み（AND 述語の 1 実装）。
    pub xai_web_search: bool,
    /// Grok の Live Search（X 検索）。[`Provider::XaiResponses`] でのみ効く。
    pub xai_x_search: bool,
    /// OpenAI の web 検索。[`Provider::OpenAiResponses`] でのみ効く。
    /// 値は [`ModelTemplate::openai_web_search_active`] の判定済み。
    pub openai_web_search: bool,
    /// OpenAI の Pro 推論モード（`reasoning.mode = "pro"`）。
    /// [`Provider::OpenAiResponses`] でのみ効く。
    pub openai_reasoning_pro: bool,
    /// Meta の web 検索（Spec 37）。[`Provider::MetaResponses`] でのみ効く。
    /// 値は [`ModelTemplate::meta_web_search_active`] の判定済み。
    pub meta_web_search: bool,
    /// Perplexity の web 検索（Spec 45）。[`Provider::PerplexityResponses`] でのみ効く。
    /// 値は [`ModelTemplate::perplexity_web_search_active`] の判定済み。
    pub perplexity_web_search: bool,
    /// Perplexity の金融検索（Spec 45）。ON なら encode が `max_steps: 5` を対で送る。
    pub perplexity_finance_search: bool,
    /// Perplexity の人物検索（Spec 45）。
    pub perplexity_people_search: bool,
    /// Perplexity の URL 取得（Spec 45）。
    pub perplexity_fetch_url: bool,
    /// Gemini の URL context（Spec 48）。[`Provider::Gemini`] でのみ効く。
    /// 値は [`ModelTemplate::gemini_url_context_active`] の判定済み。
    pub gemini_url_context: bool,
    /// Anthropic の web 検索（Spec 71）。[`Provider::Anthropic`] でのみ効く。
    /// 値は [`ModelTemplate::anthropic_web_search_active`] の判定済み。
    pub anthropic_web_search: bool,
}

impl LlmConfig {
    /// GUI が保持する [`ModelTemplate`] から実行時設定を解決する。
    ///
    /// テンプレートは秘密を持たず、「どこから取るか」だけを持つ。実値はここで
    /// [`SecretStore`] から解決し、失敗した場合はネットワークへ出る前に弾く。
    ///
    /// 秘密が生きるのはこの関数の戻り値から HTTP ヘッダまでの区間だけで、
    /// 設定ファイルにもイベントにもエラーメッセージにも現れない。
    pub fn from_template(
        template: &ModelTemplate,
        secrets: &dyn SecretStore,
    ) -> Result<Self, LlmError> {
        let api_key = match template.credential {
            // 未設定のまま送らない。認証ヘッダ無しで外部へ出すと、ローカルで
            // 捕まえられるはずの設定不備がサーバー側の 401 になり、原因が遠くなる。
            CredentialSource::Unset => {
                return Err(LlmError::Config(format!(
                    "モデルテンプレート `{}` の API キーが未登録です\
                     （「モデルテンプレートを管理」の画面でキーを登録するか、\
                     認証不要であればその旨を指定してください）",
                    template.name
                )));
            }
            // 認証不要だとユーザーが明示した場合のみ、空キーで送る。
            CredentialSource::NotRequired => String::new(),
            CredentialSource::Keyring => secrets
                .get(template.id.as_str())
                .map_err(|err| LlmError::Config(err.to_string()))?
                .ok_or_else(|| {
                    LlmError::Config(format!(
                        "モデルテンプレート `{}` の API キーが資格情報ストアに見つかりません\
                         （「モデルテンプレートを管理」の画面から登録し直してください）",
                        template.name
                    ))
                })?,
        };

        let provider = template.effective_provider();

        Ok(Self {
            base_url: template.base_url.trim_end_matches('/').to_owned(),
            api_key,
            model: template.model.clone(),
            temperature: template.temperature,
            max_tokens: template.max_output_tokens,
            request_timeout: Duration::from_secs(template.request_timeout_secs.into()),
            max_retries: template.max_retries,
            use_tools: template.use_tools,
            provider,
            effort: template.effort,
            google_search: template.google_search,
            // フラグそのものではなく AND 述語を通した値を持つ。ワイヤ側は
            // XaiResponses でしか読まないが、判定の実装を 2 箇所にしない (Spec 31 D4)。
            xai_web_search: template.xai_web_search_active(),
            xai_x_search: template.xai_x_search_active(),
            openai_web_search: template.openai_web_search_active(),
            openai_reasoning_pro: template.openai_reasoning_pro_active(),
            meta_web_search: template.meta_web_search_active(),
            perplexity_web_search: template.perplexity_web_search_active(),
            perplexity_finance_search: template.perplexity_finance_search_active(),
            perplexity_people_search: template.perplexity_people_search_active(),
            perplexity_fetch_url: template.perplexity_fetch_url_active(),
            gemini_url_context: template.gemini_url_context_active(),
            anthropic_web_search: template.anthropic_web_search_active(),
        })
    }
}

/// reqwest を使う実バックエンド。
pub struct HttpLlmBackend {
    config: LlmConfig,
    http: reqwest::Client,
    /// この端末の `llama-server` へ送るか（[`Self::new_direct`]）。考えさせるかを要求ごとに伝える。
    local: bool,
}

impl HttpLlmBackend {
    /// 設定から HTTP バックエンドを組み立てる。
    pub fn new(config: LlmConfig) -> Result<Self, LlmError> {
        let http = reqwest::Client::builder()
            .timeout(config.request_timeout)
            .build()
            .map_err(LlmError::from)?;
        Ok(Self { config, http, local: false })
    }

    /// **プロキシを通さない**クライアントで組む（Spec 86 — 端末の中のローカルのサーバーへ送る経路）。
    ///
    /// reqwest の既定のクライアントはシステムのプロキシ設定に従うので、`127.0.0.1` へ向かう要求でも
    /// プロキシへ送りうる — そのとき要求と鍵が端末の外へ出る（`local_llm_contract` 15）。
    pub fn new_direct(config: LlmConfig) -> Result<Self, LlmError> {
        let http = reqwest::Client::builder()
            .timeout(config.request_timeout)
            .no_proxy()
            .build()
            .map_err(LlmError::from)?;
        Ok(Self { config, http, local: true })
    }

    /// 1 回ぶんの往復。再試行は [`HttpLlmBackend::chat`] 側が担う。
    ///
    /// タイムアウトで切れた失敗には、切った待ち時間（テンプレートの「タイムアウト(秒)」）を付けて返す
    /// （2026-11-21）。秒数を知っているのはこの層だけで、画面はそれを読んで「延ばすと通ることがある」と
    /// 案内する。送信と応答の本文の読み取りのどちらで切れても同じ出口を通る。
    async fn attempt(&self, req: &ChatRequest) -> Result<ChatResponse, LlmError> {
        self.send_and_decode(req)
            .await
            .map_err(|err| err.with_request_timeout(self.config.request_timeout))
    }

    /// 要求を組んで送り、応答を canonical へ読む（[`HttpLlmBackend::attempt`] の本体）。
    async fn send_and_decode(&self, req: &ChatRequest) -> Result<ChatResponse, LlmError> {
        let url = format!(
            "{}{}",
            self.config.base_url,
            self.config.provider.path(&self.config.model)
        );

        let builder = match self.config.provider {
            Provider::OpenAiCompat => {
                let mut body = openai_compat::encode(req, self.config.use_tools);
                if self.local {
                    body.messages = openai_compat::fold_system_messages(body.messages);
                    // **省くと考えさせる側へ倒れる** — `llama-server` は対応モデルで考えさせるのが既定で、
                    // あいさつ 1 つに 800 トークン使う（Spec 87 P0）。未指定なら切る（契約 25）。
                    body.chat_template_kwargs = Some(super::wire::OaiChatTemplateKwargs {
                        enable_thinking: req.effort.is_some(),
                    });
                }
                let mut b = self.http.post(&url).json(&body);
                if !self.config.api_key.is_empty() {
                    b = b.bearer_auth(&self.config.api_key);
                }
                b
            }
            Provider::Anthropic => {
                let body = anthropic::encode(
                    req,
                    anthropic::AnthropicSkills {
                        web_search: self.config.anthropic_web_search,
                    },
                );
                self.http
                    .post(&url)
                    .header("x-api-key", &self.config.api_key)
                    .header("anthropic-version", "2023-06-01")
                    // 5 分を超えるキャッシュ TTL の要求に必要。無いと ttl が
                    // 黙って無視され、既定の 5 分に戻る（指定したのに命中率が
                    // 伸びない、という気づきにくい形で表面化する）。
                    .header("anthropic-beta", anthropic::EXTENDED_CACHE_BETA)
                    .json(&body)
            }
            Provider::Gemini => {
                let body = gemini::encode(
                    req,
                    gemini::GeminiSkills {
                        google_search: self.config.google_search,
                        url_context: self.config.gemini_url_context,
                    },
                );
                self.http
                    .post(&url)
                    .header(gemini::AUTH_HEADER, &self.config.api_key)
                    .json(&body)
            }
            Provider::XaiResponses => {
                let body = xai_responses::encode(
                    req,
                    self.config.use_tools,
                    self.config.xai_web_search,
                    self.config.xai_x_search,
                );
                let mut b = self.http.post(&url).json(&body);
                if !self.config.api_key.is_empty() {
                    b = b.bearer_auth(&self.config.api_key);
                }
                b
            }
            Provider::OpenAiResponses => {
                let body = openai_responses::encode(
                    req,
                    self.config.use_tools,
                    self.config.openai_web_search,
                    self.config.openai_reasoning_pro,
                );
                let mut b = self.http.post(&url).json(&body);
                if !self.config.api_key.is_empty() {
                    b = b.bearer_auth(&self.config.api_key);
                }
                b
            }
            Provider::MetaResponses => {
                // **`stream` は送らない。** 提示された curl には
                // `"stream": true` + `Accept: text/event-stream` が入っていたが、
                // どちらも省いて 200 が返る（実測 2026-08-13）。この村に SSE は
                // 1 行も無いので、必須なら規模が桁で変わっていた。
                let body =
                    meta_responses::encode(req, self.config.use_tools, self.config.meta_web_search);
                let mut b = self.http.post(&url).json(&body);
                if !self.config.api_key.is_empty() {
                    b = b.bearer_auth(&self.config.api_key);
                }
                b
            }
            Provider::PerplexityResponses => {
                let body = perplexity_responses::encode(
                    req,
                    self.config.use_tools,
                    perplexity_responses::Tools {
                        web_search: self.config.perplexity_web_search,
                        finance_search: self.config.perplexity_finance_search,
                        people_search: self.config.perplexity_people_search,
                        fetch_url: self.config.perplexity_fetch_url,
                    },
                );
                let mut b = self.http.post(&url).json(&body);
                if !self.config.api_key.is_empty() {
                    b = b.bearer_auth(&self.config.api_key);
                }
                b
            }
        };

        let response = builder.send().await.map_err(LlmError::from)?;
        let status = response.status();

        if !status.is_success() {
            // Spec 52 D2: サーバーが明示した待ち時間の出所は 2 つ。(a) ヘッダは本文を
            // 読む前に取る（`text()` が response を消費する）。(b) 本文は adapter の純関数が
            // 読む（client は JSON を解釈しない — decode と同じく `Provider` で振り分ける）。
            // **マージはここ 1 箇所**: 両方あれば大きいほう、出所は `hint_src` へ畳む。
            let header_hint = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| {
                    super::retry::parse_retry_after(v, std::time::SystemTime::now())
                });
            let mut response = response;
            let mut body = String::from_utf8_lossy(
                &crate::http_body::read_prefix(&mut response, MAX_ERROR_READ).await,
            )
            .into_owned();
            let signal = match self.config.provider {
                Provider::OpenAiCompat
                | Provider::XaiResponses
                | Provider::OpenAiResponses
                | Provider::MetaResponses
                | Provider::PerplexityResponses => openai_compat::error_signal(&body),
                Provider::Anthropic => anthropic::error_signal(&body),
                Provider::Gemini => gemini::error_signal(&body),
            };
            let body_hint = signal.retry_after;
            let retry_after = match (header_hint, body_hint) {
                (Some(h), Some(b)) => Some(h.max(b)),
                (h, b) => h.or(b),
            };
            let hint_src =
                super::retry::HintSource::from_presence(header_hint.is_some(), body_hint.is_some());
            let class = super::retry::classify(status.as_u16(), signal.code.as_deref());
            // 計器用に先頭 40 字だけ残す（本文は `turn failed` 行が運ぶ。#71 の規律）。
            let code = signal.code.map(|c| c.chars().take(40).collect::<String>());
            // 表示へ運ぶ本文だけを切る（分類は上で切る前の本文から読んだ）。
            truncate_on_char_boundary(&mut body, MAX_ERROR_BODY);
            return Err(LlmError::Api {
                status: status.as_u16(),
                body,
                class,
                code,
                retry_after,
                hint_src,
            });
        }

        // 成功ステータスでも本文が期待の形とは限らないので、raw を保持して失敗させる。
        // 本文は上限を見ながら読む（Spec 77 N5）。
        let mut response = response;
        let raw = match crate::http_body::read_capped(&mut response, MAX_RESPONSE_BODY)
            .await
            .map_err(LlmError::from)?
        {
            crate::http_body::CappedBody::Complete(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            crate::http_body::CappedBody::Exceeded => {
                return Err(LlmError::Api {
                    status: status.as_u16(),
                    body: format!(
                        "応答本文が上限（{} MB）を超えたので、残りを読まずに打ち切りました",
                        MAX_RESPONSE_BODY / (1024 * 1024)
                    ),
                    class: super::retry::RetryClass::ClientError,
                    code: None,
                    retry_after: None,
                    hint_src: super::retry::HintSource::from_presence(false, false),
                });
            }
        };

        match self.config.provider {
            Provider::OpenAiCompat => {
                let parsed: wire::OaiResponse =
                    serde_json::from_str(&raw).map_err(|source| LlmError::Parse {
                        source,
                        raw: raw.clone(),
                    })?;
                let decoded = openai_compat::decode(parsed)?;
                openai_compat::reject_empty_reasoning(decoded, req.max_tokens)
            }
            Provider::Anthropic => {
                let parsed: wire::AnthropicResponse =
                    serde_json::from_str(&raw).map_err(|source| LlmError::Parse {
                        source,
                        raw: raw.clone(),
                    })?;
                let decoded = anthropic::decode(parsed)?;
                openai_compat::reject_empty_reasoning(decoded, req.max_tokens)
            }
            Provider::Gemini => {
                let parsed: wire::GeminiResponse =
                    serde_json::from_str(&raw).map_err(|source| LlmError::Parse {
                        source,
                        raw: raw.clone(),
                    })?;
                let decoded = gemini::decode(parsed)?;
                openai_compat::reject_empty_reasoning(decoded, req.max_tokens)
            }
            Provider::XaiResponses => {
                let parsed: wire::ResponsesResponse =
                    serde_json::from_str(&raw).map_err(|source| LlmError::Parse {
                        source,
                        raw: raw.clone(),
                    })?;
                let decoded = xai_responses::decode(parsed)?;
                openai_compat::reject_empty_reasoning(decoded, req.max_tokens)
            }
            // 応答の型は xAI と共有する（Spec 34 D2 rev6 — 11/11 発の serde 実測）。
            // 分けたのは encode と、トップレベルの要求構造体だけ。
            Provider::OpenAiResponses => {
                let parsed: wire::ResponsesResponse =
                    serde_json::from_str(&raw).map_err(|source| LlmError::Parse {
                        source,
                        raw: raw.clone(),
                    })?;
                let decoded = openai_responses::decode(parsed)?;
                openai_compat::reject_empty_reasoning(decoded, req.max_tokens)
            }
            Provider::MetaResponses => {
                let parsed: wire::ResponsesResponse =
                    serde_json::from_str(&raw).map_err(|source| LlmError::Parse {
                        source,
                        raw: raw.clone(),
                    })?;
                let decoded = meta_responses::decode(parsed)?;
                // **思考で使い切って本文ゼロ**は実測で踏んだ（`max_output_tokens`
                // 1,024 で空・2,048 で本文。既定の effort が high）。
                // 既存の #72 の網がそのまま当たるので、ここだけ独自の判定を持たない。
                openai_compat::reject_empty_reasoning(decoded, req.max_tokens)
            }
            // 応答の型は他の Responses 3 本と共有（Spec 45 P1 — probe 11 発の
            // 実測が全部 serde で通っている）。
            Provider::PerplexityResponses => {
                let parsed: wire::ResponsesResponse =
                    serde_json::from_str(&raw).map_err(|source| LlmError::Parse {
                        source,
                        raw: raw.clone(),
                    })?;
                let decoded = perplexity_responses::decode(parsed)?;
                openai_compat::reject_empty_reasoning(decoded, req.max_tokens)
            }
        }
    }
}

impl HttpLlmBackend {
    /// 指数バックオフつきの往復（JPEG フォールバックの内側）。Spec 52。
    ///
    /// 判断は全部 `retry.rs` の純関数に委ね、ここは順序と計器だけを持つ:
    /// 分類が Stop → 即返す（`llm retry stop:`）/ 明示値が天井超え → 本文は書き換えずに
    /// 返す（`llm retry stop: … reason=hint_too_long`。秒数は `retry_after` が運び、
    /// `LlmError::retry_after_too_long` で読む）/ それ以外 → `plan_wait` の時間だけ
    /// 待って再送（`llm retry:`）。最後の試行の失敗はそのまま返す（行は出ない —
    /// 「M 回試行 = M − 1 行」）。
    ///
    /// `cancel` があれば、**往復（`attempt`）と再試行の待ち（sleep）の両方**を `select!` で競わせる
    /// （Spec 91・`hard_stop` 1。Spec 52 D4 は待ちだけだった）。返し方は切れた場所で分ける:
    ///
    /// - **往復の最中** → [`LlmError::CutInFlight`]（送ったが応答は捨てた。ターンの層が入力を見積もる）
    /// - **待ちの最中** → いま受けた失敗をそのまま返す（送り直していない。見積もる対象が無い）
    ///
    /// どちらもターンループが `is_cancelled()` を見て `interrupted` へ落とす（打ち切りの分類は
    /// `turn.rs` の 1 箇所。ここは場所を型で渡すだけ）。
    async fn chat_with_backoff(
        &self,
        req: &ChatRequest,
        cancel: Option<&tokio_util::sync::CancellationToken>,
    ) -> Result<ChatResponse, LlmError> {
        use super::retry::{plan_wait, WaitPlan};

        let attempts = self.config.max_retries.max(1);
        let mut last_error: Option<LlmError> = None;

        for attempt in 0..attempts {
            // 呼び出しを先に poll する（`biased`）— 1 度は進めてから切る。応答が同時に届いていれば返す。
            let attempted = match cancel {
                Some(token) => {
                    tokio::select! {
                        biased;
                        result = self.attempt(req) => result,
                        () = token.cancelled() => return Err(LlmError::CutInFlight),
                    }
                }
                None => self.attempt(req).await,
            };
            let err = match attempted {
                Ok(resp) => return Ok(resp),
                Err(err) => err,
            };
            let facts = RetryFacts::of(&err);
            let stop = |reason: &str| {
                crate::note!(
                    "llm retry stop: model={} attempt={}/{} status={} class={} code={} hint={} src={}{}",
                    self.config.model,
                    attempt + 1,
                    attempts,
                    facts.status,
                    facts.class,
                    facts.code,
                    facts.hint,
                    facts.src,
                    reason,
                );
            };

            if !err.is_transient() {
                // 分類で止めるのは `Api` だけ計器に出す（Blocked / Parse / Config は
                // 再試行の問いに最初から入っていない）。
                if matches!(err, LlmError::Api { .. }) {
                    stop("");
                }
                return Err(err);
            }

            let hint = match &err {
                LlmError::Api { retry_after, .. } => *retry_after,
                _ => None,
            };
            // jitter の乱数は純関数の外で作る（D3）。時刻・試行番号・このバックエンドの
            // アドレス（個体ごとに 1 インスタンス = 波で同時に落ちても種が割れる）を畳む。
            let u = jitter_unit(std::time::SystemTime::now(), attempt, self as *const Self as usize);
            match plan_wait(attempt, hint, u) {
                // 天井を超えた明示値（D3）。**本文は書き換えずに返す**（2026-10-19）— 秒数は
                // `retry_after` に入っており、文にするのは村の言語を知っている層
                // （`LlmError::retry_after_too_long` を読む画面と失敗の注記）。この層で日本語の
                // 文を前置していた頃は、英語の村の表示と履歴に日本語が混ざった。
                WaitPlan::StopHintTooLong(_) => {
                    stop(" reason=hint_too_long");
                    return Err(err);
                }
                WaitPlan::Wait(_) if attempt + 1 >= attempts => return Err(err),
                WaitPlan::Wait(wait) => {
                    crate::note!(
                        "llm retry: model={} attempt={}/{} status={} class={} code={} hint={} src={} wait={}ms",
                        self.config.model,
                        attempt + 1,
                        attempts,
                        facts.status,
                        facts.class,
                        facts.code,
                        facts.hint,
                        facts.src,
                        wait.as_millis(),
                    );
                    match cancel {
                        Some(token) => {
                            tokio::select! {
                                _ = token.cancelled() => return Err(err),
                                _ = tokio::time::sleep(wait) => {}
                            }
                        }
                        None => tokio::time::sleep(wait).await,
                    }
                    last_error = Some(err);
                }
            }
        }

        Err(last_error.unwrap_or(LlmError::EmptyResponse))
    }

    /// `chat` と `chat_cancellable` の共通部（JPEG フォールバックの外側）。
    async fn chat_inner(
        &self,
        req: ChatRequest,
        cancel: Option<&tokio_util::sync::CancellationToken>,
    ) -> Result<ChatResponse, LlmError> {
        match self.chat_with_backoff(&req, cancel).await {
            Err(LlmError::Api {
                status: 400, body, ..
            }) if self.config.provider == Provider::OpenAiCompat
                && has_webp_attachments(&req) =>
            {
                let Some(jpeg_req) = with_jpeg_attachments(&req) else {
                    return Err(LlmError::api(400, body));
                };
                crate::note!(
                    "attachment fallback: model={} retrying with jpeg after 400",
                    self.config.model,
                );
                match self.chat_with_backoff(&jpeg_req, cancel).await {
                    Ok(resp) => Ok(resp),
                    // 両形式とも拒否 = この接続先は画像を受け付けない。
                    // 生の 400 本文だけでは利用者が「画像が原因」へ辿り着けないので、事実を
                    // variant で運ぶ。**本文は接続先の原文のまま**（2026-10-20。それまでは
                    // 日本語固定の案内へ差し替えており、英語の村に日本語が混ざった）。
                    Err(LlmError::Api {
                        status: 400,
                        body: second,
                        ..
                    }) => Err(LlmError::ImagesRejected { body: second }),
                    Err(other) => Err(other),
                }
            }
            other => other,
        }
    }
}

/// 計器 `llm retry:` / `llm retry stop:` の欄。文字列に畳んで持つだけ。
struct RetryFacts {
    status: String,
    class: String,
    code: String,
    hint: String,
    src: &'static str,
}

impl RetryFacts {
    /// `-` は「その欄に値が無い」（他の計器と同じ作法）。`code=` は先頭 40 字まで —
    /// 本文は `turn failed` 行が既に運んでいる（#71 の規律。ここでは出さない）。
    fn of(err: &LlmError) -> Self {
        use super::retry::RetryClass;
        match err {
            LlmError::Api {
                status,
                class,
                code,
                retry_after,
                hint_src,
                ..
            } => Self {
                status: status.to_string(),
                class: class.as_str().to_owned(),
                code: code.clone().unwrap_or_else(|| "-".to_owned()),
                hint: retry_after.map_or_else(|| "-".to_owned(), |d| format!("{}s", d.as_secs())),
                src: hint_src.as_str(),
            },
            LlmError::Http { source, .. } => Self {
                status: "-".to_owned(),
                class: if source.is_timeout() {
                    RetryClass::Timeout
                } else {
                    RetryClass::Network
                }
                .as_str()
                .to_owned(),
                code: "-".to_owned(),
                hint: "-".to_owned(),
                src: "-",
            },
            other => Self {
                status: "-".to_owned(),
                class: match other {
                    LlmError::EmptyResponse => "empty_response".to_owned(),
                    _ => other.code().to_ascii_lowercase(),
                },
                code: "-".to_owned(),
                hint: "-".to_owned(),
                src: "-",
            },
        }
    }
}

/// jitter の乱数 `u ∈ [0, 1]`（D3）。`rand` を足さず、FNV-1a で 3 つの材料を畳む。
///
/// 時刻だけだと、波で同時に落ちた個体がナノ秒まで近い値で並び `%` が同じ側へ寄る。
/// 試行番号とインスタンスのアドレス（個体ごとに 1 つ）を混ぜて割る（busbar の
/// `cell_id` と同じ役）。
fn jitter_unit(now: std::time::SystemTime, attempt: u32, instance: usize) -> f64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;
    let nanos = now
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut h = FNV_OFFSET;
    for part in [nanos, u64::from(attempt), instance as u64] {
        for byte in part.to_le_bytes() {
            h ^= u64::from(byte);
            h = h.wrapping_mul(FNV_PRIME);
        }
    }
    (h % 1001) as f64 / 1000.0
}

/// WebP の添付を JPEG へ再エンコードしたリクエストを作る（Spec 23 D3 の純関数）。
///
/// 変換できない添付が 1 つでもあれば `None` — 半分だけ変換した形で
/// 再送しても、拒否された WebP が残っている限り同じ 400 が返る。
///
/// **画像以外は触らない**（Spec 36）。音声・PDF に画像デコーダを当てても
/// 失敗するだけで、その `None` が**画像の再送まで道連れにする**。
fn with_jpeg_attachments(req: &ChatRequest) -> Option<ChatRequest> {
    use base64::Engine as _;
    let engine = base64::engine::general_purpose::STANDARD;
    let mut converted = req.clone();
    let mut any = false;
    for message in &mut converted.messages {
        for attachment in &mut message.attachments {
            if attachment.media_type != super::canonical::PromptMediaType::Webp {
                continue;
            }
            let bytes = engine.decode(&attachment.data).ok()?;
            let decoded =
                image::load_from_memory_with_format(&bytes, image::ImageFormat::WebP).ok()?;
            // JPEG はアルファを持てないので RGB へ落としてから書く。
            let rgb = image::DynamicImage::ImageRgb8(decoded.to_rgb8());
            let mut jpeg = std::io::Cursor::new(Vec::new());
            rgb.write_to(&mut jpeg, image::ImageFormat::Jpeg).ok()?;
            attachment.data = engine.encode(jpeg.into_inner());
            attachment.media_type = super::canonical::PromptMediaType::Jpeg;
            any = true;
        }
    }
    any.then_some(converted)
}

/// リクエストに WebP の添付が載っているか（D3 の発火条件の半分）。
fn has_webp_attachments(req: &ChatRequest) -> bool {
    req.messages.iter().any(|m| {
        m.attachments
            .iter()
            .any(|a| a.media_type == super::canonical::PromptMediaType::Webp)
    })
}

#[async_trait]
impl LlmBackend for HttpLlmBackend {
    fn name(&self) -> &str {
        self.config.provider.as_str()
    }

    /// 指数バックオフつきで往復する。
    ///
    /// 再試行するのは [`LlmError::is_transient`] が真のものだけ。
    /// 安全フィルタによる拒否やスキーマ不一致は、同じ入力を再送しても回復しないため
    /// 即座に呼び出し側へ返す。無駄な再試行は課金とレイテンシだけを増やす。
    ///
    /// **例外が 1 つ**（Spec 23 D3）: `OpenAiCompat` で WebP の添付つき
    /// リクエストが 400 で拒否されたときだけ、**JPEG へ再エンコードして
    /// 1 回だけ**再送する。互換サーバには WebP のデコーダを持たないものが
    /// あり（xAI は公式文書上 jpg/png のみ）、形式を変えれば通る可能性がある。
    /// それでも落ちたら [`LlmError::ImagesRejected`] で返す（本文は接続先の原文のまま。案内の文は
    /// 言語を知っている層が書く — 2026-10-20）。
    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        self.chat_inner(req, None).await
    }

    /// 再試行の輪を通らない 1 往復（Spec 68 D5。モデルテンプレートの接続テスト）。
    ///
    /// 中身は [`Self::attempt`] の 1 回だけ — 要求の組み立て・送信・ステータスと `error_signal` の読み取り・
    /// decode・`reject_empty_reasoning` は本番の 1 往復と同じ経路を通る（確認と本番で写しを割らない）。
    /// 通らないのは**待ち・再送・計器 `llm retry:` / `llm retry stop:`・JPEG の再送**だけ。429 の
    /// `retry_after` は 60 秒を超えても値のまま返る。
    async fn chat_once(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        self.attempt(&req).await
    }

    /// 打ち切りの token つき（Spec 52 D4 → Spec 91）。ターンループはこちらを呼ぶ。往復も待ちも切れる
    /// （返し分けは [`Self::chat_with_backoff`]）。
    async fn chat_cancellable(
        &self,
        req: ChatRequest,
        cancel: Option<tokio_util::sync::CancellationToken>,
    ) -> Result<ChatResponse, LlmError> {
        self.chat_inner(req, cancel.as_ref()).await
    }
}

/// テンプレートから実 HTTP バックエンドを組み立てるファクトリ。
///
/// 設定不備のときの扱いを 2 通りから選ぶ。GUI は
/// [`HttpBackendFactory::echo_on_failure`] を使い、キー未設定でもアプリが
/// 沈黙しないようにする。ただし退避したことと**その理由**は必ず表に出す。
pub struct HttpBackendFactory {
    secrets: std::sync::Arc<dyn SecretStore>,
    echo_on_failure: bool,
    /// ローカルのモデルのサーバーを持つ側（Spec 86）。`None` の起動（GUI なし）ではローカルのテンプレートは
    /// [`super::local::LocalModelReason::NotRunning`] で止まる。
    local: Option<std::sync::Arc<dyn super::local::LocalModelHost>>,
}

impl HttpBackendFactory {
    /// 設定不備を素直に失敗させるファクトリ。
    pub fn strict(secrets: std::sync::Arc<dyn SecretStore>) -> Self {
        Self {
            secrets,
            echo_on_failure: false,
            local: None,
        }
    }

    /// 設定不備のとき、理由を名乗るエコー応答へ退避するファクトリ。
    pub fn echo_on_failure(secrets: std::sync::Arc<dyn SecretStore>) -> Self {
        Self {
            secrets,
            echo_on_failure: true,
            local: None,
        }
    }

    /// ローカルのモデルのサーバーを持つ側を差し込む（Spec 86）。GUI の組み立てだけが呼ぶ。
    pub fn with_local_models(mut self, host: std::sync::Arc<dyn super::local::LocalModelHost>) -> Self {
        self.local = Some(host);
        self
    }

    /// テンプレートから組む（ローカルなら呼び出しのたびに入口を引くバックエンド — `local_llm_contract` 2）。
    fn build(&self, template: &ModelTemplate) -> Result<std::sync::Arc<dyn super::LlmBackend>, LlmError> {
        if let Some(model) = &template.local_model {
            let Some(host) = &self.local else {
                return Err(LlmError::LocalModel {
                    model: model.label(),
                    reason: super::local::LocalModelReason::NotRunning,
                    detail: "この起動ではローカルのモデルのサーバーを起こせません".to_owned(),
                });
            };
            let backend = super::local::LocalLlmBackend::from_template(template, std::sync::Arc::clone(host))?;
            return Ok(std::sync::Arc::new(backend));
        }
        let backend = LlmConfig::from_template(template, self.secrets.as_ref()).and_then(HttpLlmBackend::new)?;
        Ok(std::sync::Arc::new(backend))
    }
}

impl super::BackendFactory for HttpBackendFactory {
    fn create(&self, template: &ModelTemplate) -> Result<BackendResolution, LlmError> {
        match self.build(template) {
            Ok(backend) => Ok(BackendResolution::healthy(backend)),

            Err(err) if self.echo_on_failure => {
                // 退避先の応答そのものに理由を書く。会話ログを見ている人が
                // 別の画面を探さずに原因へ辿り着けるようにするため。
                // 「エコー応答」とだけ名乗る実装では、どの設定が欠けているのか
                // 分からず、キーを直したつもりのまま延々と偽の応答が続く。
                let reason = err.to_string();
                Ok(BackendResolution::degraded(
                    std::sync::Arc::new(super::EchoBackend::new(format!("[エコー応答 / {reason}]"))),
                    reason,
                ))
            }

            Err(err) => Err(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::BackendFactory;
    use crate::model::ModelTemplate;
    use crate::secret::InMemorySecretStore;

    #[test]
    fn truncate_on_char_boundary_never_cuts_inside_a_char() {
        // 上限より短ければ触らない。
        let mut short = "あい".to_owned();
        truncate_on_char_boundary(&mut short, 100);
        assert_eq!(short, "あい");

        // 上限がちょうど境界ならそこで切る。
        let mut exact = "abあ".to_owned();
        truncate_on_char_boundary(&mut exact, 2);
        assert_eq!(exact, "ab");

        // 3 バイト文字の途中（1 / 2 バイト目）なら直前の境界まで戻る。
        for max in [3, 4] {
            let mut mid = "abあい".to_owned();
            truncate_on_char_boundary(&mut mid, max);
            assert_eq!(mid, "ab", "max={max}");
        }

        // 4 バイト文字（絵文字）の 3 バイト目でも戻れる（戻るのは高々 3 回）。
        let mut emoji = "a😀".to_owned();
        truncate_on_char_boundary(&mut emoji, 4);
        assert_eq!(emoji, "a");
    }

    #[test]
    fn provider_detection_defaults_to_compat() {
        assert_eq!(
            Provider::detect("https://api.anthropic.com/v1"),
            Provider::Anthropic
        );
        assert_eq!(
            Provider::detect("https://api.openai.com/v1"),
            Provider::OpenAiCompat
        );
        // 判定不能なホストは互換に落とす（安全側）。
        assert_eq!(
            Provider::detect("http://localhost:8080/v1"),
            Provider::OpenAiCompat
        );
        // api.x.ai を XaiResponses へ倒さないのは意図的（Spec 31 P1 / 契約）。
        // 既存の互換運用の村（grok-* を open_ai_compat で回している個体）を
        // 黙って別のワイヤへ移さない。gemini と同じ理由の 2 例目。
        // **親切心でここへ自動判定を足すと、その村の全ターンが新ワイヤへ移る。**
        assert_eq!(
            Provider::detect("https://api.x.ai/v1"),
            Provider::OpenAiCompat
        );
    }

    fn keyring_template() -> ModelTemplate {
        let mut template = ModelTemplate::new("tpl_1", "テスト", "claude-sonnet-5");
        template.base_url = "https://api.anthropic.com/v1".into();
        template.credential = CredentialSource::Keyring;
        template
    }

    /// keyring 指定なのにストアが空 = 何らかの理由で消えた状態。
    /// 「未設定」とは別の文言にして、どちらの状況か区別できるようにする。
    #[test]
    fn a_missing_keyring_entry_fails_before_any_network_call() {
        let secrets = InMemorySecretStore::new();
        let err = LlmConfig::from_template(&keyring_template(), &secrets).unwrap_err();

        assert_eq!(err.code(), "LLM_CONFIG");
        assert!(err.to_string().contains("見つかりません"));
    }

    #[test]
    fn registered_credential_is_resolved_from_the_store() {
        let secrets = InMemorySecretStore::new();
        secrets.set("tpl_1", "resolved-secret").unwrap();

        let config = LlmConfig::from_template(&keyring_template(), &secrets).unwrap();
        assert_eq!(config.api_key, "resolved-secret");
        assert_eq!(config.provider, Provider::Anthropic);
    }

    #[test]
    fn explicitly_auth_free_templates_send_an_empty_key() {
        let mut template = ModelTemplate::new("tpl_local", "ローカル", "qwen3");
        template.base_url = "http://localhost:11434/v1/".into();
        template.credential = CredentialSource::NotRequired;

        let config = LlmConfig::from_template(&template, &InMemorySecretStore::new()).unwrap();
        assert_eq!(config.base_url, "http://localhost:11434/v1");
        assert_eq!(config.provider, Provider::OpenAiCompat);
        assert!(config.api_key.is_empty());
    }

    /// 未設定は「認証不要」と読み替えない。
    ///
    /// 読み替えると、キーを入れていないだけのテンプレートが認証ヘッダ無しで
    /// 外部へ送られ、サーバー側の 401 になる。実際にそれが起きた。
    #[test]
    fn an_unset_credential_is_refused_before_the_request_leaves() {
        let template = ModelTemplate::new("tpl", "既定", "claude-sonnet-5");
        assert_eq!(template.credential, CredentialSource::Unset);

        let err = LlmConfig::from_template(&template, &InMemorySecretStore::new()).unwrap_err();
        assert_eq!(err.code(), "LLM_CONFIG");
        assert!(err.to_string().contains("未登録"));
    }

    #[tokio::test]
    async fn degraded_fallback_names_the_cause_instead_of_going_quiet() {
        let secrets = std::sync::Arc::new(InMemorySecretStore::new());
        let template = keyring_template();

        // strict はそのまま失敗させる。
        assert!(
            HttpBackendFactory::strict(secrets.clone())
                .create(&template)
                .is_err()
        );

        let resolution = HttpBackendFactory::echo_on_failure(secrets)
            .create(&template)
            .expect("退避してでもバックエンドは返る");

        // 退避したことが戻り値の型に載っている。
        let reason = resolution
            .degraded_reason
            .as_deref()
            .expect("退避理由が付くこと");
        assert!(
            reason.contains("見つかりません"),
            "原因を名指しすること: {reason}"
        );

        // 応答本文自体にも理由が乗る。会話ログだけ見ていても原因に辿り着ける。
        let response = resolution
            .backend
            .chat(crate::llm::ChatRequest::plain(
                "claude-sonnet-5",
                vec![crate::llm::ChatMessage::user("やあ")],
                64,
            ))
            .await
            .unwrap();
        let text = response.text.unwrap_or_default();
        assert!(
            text.contains("見つかりません"),
            "応答が理由を名乗ること: {text}"
        );
    }

    #[test]
    fn a_working_template_is_not_reported_as_degraded() {
        let secrets = std::sync::Arc::new(InMemorySecretStore::new());
        secrets.set("tpl_1", "resolved-secret").unwrap();

        let resolution = HttpBackendFactory::echo_on_failure(secrets)
            .create(&keyring_template())
            .unwrap();

        assert!(resolution.degraded_reason.is_none());
        assert_eq!(resolution.backend.name(), "anthropic");
    }

    /// WebP の添付が JPEG へ再エンコードされること（Spec 23 D3 の変換部）。
    ///
    /// 実 WebP を image crate で作る — 手組みのヘッダだけではデコーダが
    /// 本文を要求して落ちる。変換後は media_type が jpeg になり、
    /// data は JPEG のマジック（FF D8）で始まる。
    #[test]
    fn jpeg_fallback_converts_webp_attachments() {
        use crate::llm::canonical::{ChatMessage, PromptAttachment, PromptMediaType};
        use base64::Engine as _;

        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            4,
            4,
            image::Rgb([255, 0, 0]),
        ));
        let mut webp = std::io::Cursor::new(Vec::new());
        img.write_to(&mut webp, image::ImageFormat::WebP).unwrap();
        let data = base64::engine::general_purpose::STANDARD.encode(webp.into_inner());

        let req = ChatRequest::plain(
            "gpt-x",
            vec![ChatMessage::user_with_attachments(
                "見て",
                vec![PromptAttachment::new(PromptMediaType::Webp, data)],
            )],
            64,
        );
        assert!(has_webp_attachments(&req));

        let jpeg = with_jpeg_attachments(&req).expect("変換できること");
        let att = &jpeg.messages[0].attachments[0];
        assert_eq!(att.media_type, PromptMediaType::Jpeg);
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&att.data)
            .unwrap();
        assert_eq!(&bytes[0..2], &[0xFF, 0xD8], "JPEG のマジックで始まること");
        // 元のリクエストは無傷（clone してから変換している）。
        assert_eq!(
            req.messages[0].attachments[0].media_type,
            PromptMediaType::Webp
        );
    }

    /// 添付の無いリクエストではフォールバックの発火条件が立たないこと。
    /// ここが崩れると、画像と無関係な 400（パラメータ誤りなど）まで
    /// もう 1 回課金して再送する。
    #[test]
    fn requests_without_webp_attachments_do_not_arm_the_fallback() {
        use crate::llm::canonical::ChatMessage;
        let req = ChatRequest::plain("gpt-x", vec![ChatMessage::user("hi")], 64);
        assert!(!has_webp_attachments(&req));
        assert!(with_jpeg_attachments(&req).is_none());
    }

    /// 秘密が拒否経路へ漏れないこと。
    #[test]
    fn a_resolved_secret_never_appears_in_error_text() {
        let secrets = InMemorySecretStore::new();
        secrets.set("tpl_1", "sk-ant-SUPER-SECRET").unwrap();

        let mut template = keyring_template();
        // タイムアウト 0 秒で reqwest の構築を失敗させ、エラー経路を通す。
        template.request_timeout_secs = 0;

        if let Err(err) = LlmConfig::from_template(&template, &secrets).and_then(HttpLlmBackend::new)
        {
            assert!(!err.to_string().contains("SUPER-SECRET"));
        }
    }
}
