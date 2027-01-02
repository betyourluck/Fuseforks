//! ワイヤ型（プロバイダの生の JSON 形）。
//!
//! **ここが LLM との境界の唯一の真実。** 壊れるのは常にこの ser/de なので、
//! 単体テストで形を固定しておく。canonical 型との相互変換は adapter が担う。
//!
//! 応答側のフィールドには一律 `#[serde(default)]` と `Option` を敷いてある。
//! OpenAI 互換を名乗るサーバは実際には形がまちまちで、必須扱いにすると
//! 「動くはずのサーバで丸ごとパースに失敗する」壊れ方をするため。
//!
//! 由来: Kataribe `crates/llm_client/src/wire.rs`。

use serde::{Deserialize, Serialize};

// ============================================================================
// OpenAI 互換 chat/completions
// ============================================================================

/// OpenAI 互換のメッセージ役割。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OaiRole {
    /// システム。
    System,
    /// ユーザー。
    User,
    /// アシスタント。
    Assistant,
    /// ツール結果。
    Tool,
}

/// OpenAI 互換の送信メッセージの本文。
///
/// **添付が無ければ必ず [`Text`](Self::Text) を構築する**（Spec 23 P2）。
/// `#[serde(untagged)]` はシリアライズでは variant がそのまま形を決めるので、
/// `Text` は今日までの素の文字列と 1 バイトも変わらない。**危ないのは構築側** —
/// 「常に `Blocks` を作る」実装にすると添付ゼロの発話でも配列が出て、
/// 素の文字列しか受けない互換サーバで全ターンが落ちる。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OaiContent {
    /// 素の文字列（既定。添付が無い発話はすべてこちら）。
    Text(String),
    /// ブロック列（添付画像つきの発話だけ）。
    Blocks(Vec<OaiContentPart>),
}

impl OaiContent {
    /// 素の文字列なら参照を返す。ブロック列なら `None`。
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            Self::Blocks(_) => None,
        }
    }
}

/// ブロック列の 1 要素（`content` が配列のときの形）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OaiContentPart {
    /// テキスト。
    Text {
        /// 本文。
        text: String,
    },
    /// 画像（data URL）。
    ImageUrl {
        /// `image_url` オブジェクト。
        image_url: OaiImageUrl,
    },
    /// 音声（Spec 36）。**data URL ではなく生の base64 + 短い形式名**という
    /// 独自の形で、`image_url` と揃っていない（実測 2026-08-12）。
    InputAudio {
        /// `input_audio` オブジェクト。
        input_audio: OaiInputAudio,
    },
    /// ファイル（PDF。Spec 36）。こちらは data URL に戻る。
    File {
        /// `file` オブジェクト。
        file: OaiInputFile,
    },
}

/// 音声の中身（`{"data": "<base64>", "format": "wav"}`）。
///
/// **`format` は MIME ではなく裸の語**（`"wav"` / `"mp3"`）。同じ社の
/// `image_url` が data URL なのと形が揃っていないので、写し間違えると 400 になる。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OaiInputAudio {
    /// base64 済みの音声データ。
    pub data: String,
    /// `"wav"` / `"mp3"`。
    pub format: String,
}

/// ファイルの中身（`{"filename": "...", "file_data": "data:application/pdf;base64,..."}`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OaiInputFile {
    /// ファイル名。**省くと 400 になる**ので必ず入れる。
    pub filename: String,
    /// data URL。
    pub file_data: String,
}

/// 画像参照。`url` に `data:image/webp;base64,...` の data URL を入れる。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OaiImageUrl {
    /// data URL（または http URL。この村は data URL しか作らない）。
    pub url: String,
}

/// OpenAI 互換の送信メッセージ。
///
/// ツール往復では 2 通りの形を取る:
/// - assistant がツールを呼んだ発話: `content` は空になりうる。`tool_calls` を持つ
/// - ツール結果: `role: "tool"` + `tool_call_id` + 結果本文
///
/// `Eq` を持たないのは、[`OaiRequestToolCall::extra_content`] が
/// `serde_json::Value`（浮動小数を含みうるため `PartialEq` 止まり）だから。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OaiMessage {
    /// 役割。
    pub role: OaiRole,
    /// 本文。ツール呼び出しだけの発話では省く。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<OaiContent>,
    /// assistant がこの発話で呼んだツール。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<OaiRequestToolCall>,
    /// `role: "tool"` のとき、対応する呼び出しの ID。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

impl OaiMessage {
    /// 本文だけの発話。
    pub fn text(role: OaiRole, content: impl Into<String>) -> Self {
        Self {
            role,
            content: Some(OaiContent::Text(content.into())),
            tool_calls: Vec::new(),
            tool_call_id: None,
        }
    }
}

/// リクエスト側のツール呼び出し（履歴として送り返す形）。
///
/// `arguments` は **JSON 文字列**。応答で受け取ったときと同じ形へ戻す必要がある。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OaiRequestToolCall {
    /// 呼び出し ID。
    pub id: String,
    /// 常に `"function"`。
    #[serde(rename = "type")]
    pub kind: OaiToolKind,
    /// 関数呼び出しの中身。
    pub function: OaiRequestFunctionCall,
    /// プロバイダ固有の随伴データ。応答で受けた値を**そのまま**返す。
    ///
    /// Gemini の思考署名（`{"google":{"thought_signature":...}}`）が入る。
    /// 無いときはキーごと省く——署名を返さないサーバへ null や空オブジェクトを
    /// 送ると、未知キーに厳格なサーバで壊れる。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_content: Option<serde_json::Value>,
}

/// リクエスト側の関数呼び出し。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OaiRequestFunctionCall {
    /// 関数名。
    pub name: String,
    /// 引数（JSON 文字列）。
    pub arguments: String,
}

/// OpenAI 互換のリクエスト本体。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OaiRequest {
    /// モデル名。
    pub model: String,
    /// 会話履歴。
    pub messages: Vec<OaiMessage>,
    /// サンプリング温度。**明示設定時のみ送る。**
    /// 新しめのモデルは非対応で、送ると 400 を返す。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    /// 最大出力トークン数。**モデルにより欄名が割れる** — gpt-5 系と o 系は
    /// この欄を 400 `unsupported_parameter` で拒否し `max_completion_tokens` を
    /// 要求する。逆に互換サーバ（llama.cpp / vLLM 等）には新欄を知らないものが
    /// あるため、常にどちらか**片方だけ**を送る（選ぶのは
    /// [`super::openai_compat::uses_max_completion_tokens`]）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    /// 推論系モデル用の出力上限（思考トークン込み）。`max_tokens` と排他。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_completion_tokens: Option<u32>,
    /// ツール定義。空なら送らない。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<OaiTool>,
    /// ツール選択の強制。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<OaiToolChoice>,
    /// 推論制御。対象モデル以外には送らない（キーごと省略）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<&'static str>,
    /// 会話の雛形へ渡す値（`llama-server` の拡張）。**この端末のローカルのモデルへ送るときだけ入れる** —
    /// 知らない欄に厳格な互換サーバーは 400 で断りうる（`local_llm_contract` 25）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_template_kwargs: Option<OaiChatTemplateKwargs>,
}

/// [`OaiRequest::chat_template_kwargs`] の中身。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct OaiChatTemplateKwargs {
    /// 考えさせるか。考える機能の無いモデルの雛形はこの値を読まない。
    pub enable_thinking: bool,
}

/// 関数ツール定義。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OaiTool {
    /// 常に `"function"`。
    #[serde(rename = "type")]
    pub kind: OaiToolKind,
    /// 関数の定義。
    pub function: OaiFunctionDef,
}

/// ツール種別。現状は関数のみ。
///
/// `Deserialize` も持つのは、履歴として送り返す [`OaiRequestToolCall`] が
/// リクエスト型でありながら往復可能である必要があるため。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OaiToolKind {
    /// 関数呼び出し。
    Function,
}

/// 関数の定義本体。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OaiFunctionDef {
    /// 関数名。
    pub name: String,
    /// 説明。
    pub description: String,
    /// 引数の JSON Schema。
    pub parameters: serde_json::Value,
}

/// 特定関数の呼び出しを強制する指定。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum OaiToolChoice {
    /// `"auto"` / `"required"` / `"none"` の素の文字列。
    Mode(&'static str),
    /// `{"type":"function","function":{"name":...}}`。
    Function {
        /// 常に `"function"`。
        #[serde(rename = "type")]
        kind: OaiToolKind,
        /// 対象関数。
        function: OaiToolChoiceFunction,
    },
}

/// 強制対象の関数名。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OaiToolChoiceFunction {
    /// 関数名。
    pub name: String,
}

/// OpenAI 互換のレスポンス本体。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct OaiResponse {
    /// 応答候補。
    #[serde(default)]
    pub choices: Vec<OaiChoice>,
    /// 使用量。返さないサーバでも壊れないよう `Option`。
    #[serde(default)]
    pub usage: Option<OaiUsage>,
}

/// OpenAI 互換の使用量。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct OaiUsage {
    /// 入力トークン数。
    #[serde(default)]
    pub prompt_tokens: u64,
    /// 出力トークン数。
    #[serde(default)]
    pub completion_tokens: u64,
    /// 入力トークンの内訳。
    #[serde(default)]
    pub prompt_tokens_details: Option<OaiPromptTokensDetails>,
    /// 出力トークンの内訳（Spec 32）。
    ///
    /// **思考の「本文」は `/chat/completions` に来ないが、「数」は来ることがある。**
    /// 推論モデルがこの欄で `reasoning_tokens` を返す。欄が無ければ 0 に落ちる。
    #[serde(default)]
    pub completion_tokens_details: Option<OaiCompletionTokensDetails>,
}

/// 入力トークンの内訳。`cached_tokens > 0` はプロンプト先頭がキャッシュから読まれたことを示す。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct OaiPromptTokensDetails {
    /// キャッシュから読まれたトークン数。
    #[serde(default)]
    pub cached_tokens: u64,
    /// キャッシュへ書き込まれたトークン数（Spec 40）。
    ///
    /// **OpenAI Responses では 2026-08-11 に実測 4,411**（Spec 34 P0a の S4）。
    /// 当時ワイヤ型に欄が無く、**7 日間 黙って落ちていた**。
    #[serde(default)]
    pub cache_write_tokens: u64,
}

/// 出力トークンの内訳。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct OaiCompletionTokensDetails {
    /// 思考に使われたトークン数。**`completion_tokens` の内数**。
    #[serde(default)]
    pub reasoning_tokens: u64,
}

/// 応答候補。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct OaiChoice {
    /// 応答メッセージ。
    #[serde(default)]
    pub message: OaiResponseMessage,
    /// 終了理由（`stop` / `tool_calls` / `length` ...）。返さないサーバでも壊れない。
    #[serde(default)]
    pub finish_reason: Option<String>,
}

/// 応答メッセージ。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct OaiResponseMessage {
    /// 本文。
    #[serde(default)]
    pub content: Option<String>,
    /// ツール呼び出し。
    #[serde(default)]
    pub tool_calls: Vec<OaiToolCall>,
}

/// ツール呼び出し。
#[derive(Debug, Clone, Deserialize)]
pub struct OaiToolCall {
    /// 呼び出し ID。返さないサーバは空扱い。
    #[serde(default)]
    pub id: Option<String>,
    /// 関数呼び出しの中身。
    pub function: OaiFunctionCall,
    /// プロバイダ固有の随伴データ（Gemini の思考署名など）。
    /// 中身は解釈せず、履歴再送時にそのまま返すためだけに保持する。
    #[serde(default)]
    pub extra_content: Option<serde_json::Value>,
}

/// 関数呼び出しの中身。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct OaiFunctionCall {
    /// 関数名。
    #[serde(default)]
    pub name: Option<String>,
    /// 引数。**JSON オブジェクトではなく JSON 文字列**である点に注意。
    /// decode 境界で 1 回だけ parse する。
    #[serde(default)]
    pub arguments: String,
}

// ============================================================================
// Anthropic Messages API
// ============================================================================

/// Anthropic Messages API のリクエスト本体。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AnthropicRequest {
    /// モデル名。
    pub model: String,
    /// 最大出力トークン数。Anthropic では必須。
    pub max_tokens: u32,
    /// システムプロンプト。ブロック配列で送ることで `cache_control` を打てる。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub system: Vec<AnthropicTextBlock>,
    /// 会話履歴（system を除く）。
    pub messages: Vec<AnthropicMessage>,
    /// サンプリング温度。明示設定時のみ送る。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    /// ツール定義。関数ツールのあとに、固有スキルのサーバー側ツールが末尾に並ぶ（Spec 71 D1）。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<AnthropicToolDef>,
    /// ツール選択の強制。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<AnthropicToolChoice>,
    /// 拡張思考の要求（Spec 33）。**5 世代のモデルにだけ送る。**
    ///
    /// `None` のときはキーごと省く — 旧世代へ送ると 400 になり、
    /// **省いた形は Spec 33 より前と 1 バイトも変わらない**。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking: Option<AnthropicThinking>,
}

/// システムプロンプトのテキストブロック。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AnthropicTextBlock {
    /// 常に `"text"`。
    #[serde(rename = "type")]
    pub kind: &'static str,
    /// 本文。
    pub text: String,
    /// キャッシュ指示。ここより前を再利用対象にする。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<AnthropicCacheControl>,
}

/// プロンプトキャッシュの指示。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AnthropicCacheControl {
    /// 常に `"ephemeral"`。
    #[serde(rename = "type")]
    pub kind: &'static str,
    /// 生存期間。省略時はプロバイダ既定の 5 分。
    ///
    /// **対話的な使い方では 5 分は短すぎる。** 人が読んで考えて次を打つまでの
    /// 間隔がそれを超えると、次のターンの 1 回目はまた書き込みになる。
    /// 書き込みは読み取りの 10 倍以上のコストなので、**1 回でも余計な書き込みが
    /// 減れば長い TTL のほうが得**（1h 書き込み 2.0× < 5m 書き込み 1.25× × 2 回）。
    /// **ただしツールの周で前へ進む境界は `None`（5 分）**（2026-11-08。読むのは数秒後の次の周だけ。
    /// `anthropic.rs` の `CACHE_TTL_ROUND`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ttl: Option<&'static str>,
}

/// Anthropic の会話メッセージ。`system` ロールは持てない。
///
/// 本文は常にブロック配列で送る。文字列と配列の両方を受ける API だが、
/// ツール往復では配列しか使えないので、**形を 1 つに揃えて場合分けを消す**。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AnthropicMessage {
    /// `"user"` または `"assistant"`。
    pub role: &'static str,
    /// 本文ブロック。
    pub content: Vec<AnthropicRequestBlock>,
}

/// リクエスト側のコンテンツブロック。
///
/// **ツール結果は `user` ロールのメッセージに載せる**のが Anthropic の形。
/// OpenAI 互換の `role: "tool"` とは構造が違うので、canonical から翻訳する。
///
/// どの種別も `cache_control` を持てる。**キャッシュの境界を増える側（履歴）へ
/// 置くために必要**で、system だけに打っていた頃はツールループが毎周
/// `messages` 全体を素の値段で送り直していた（failures.md #42）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AnthropicRequestBlock {
    /// テキスト。
    Text {
        /// 本文。
        text: String,
        /// キャッシュ指示。ここまでを再利用対象にする。
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_control: Option<AnthropicCacheControl>,
    },
    /// アシスタントが呼んだツール。履歴として送り返す。
    ToolUse {
        /// 呼び出し ID。
        id: String,
        /// 関数名。
        name: String,
        /// 引数（**オブジェクト**。文字列ではない）。
        input: serde_json::Value,
        /// キャッシュ指示。ここまでを再利用対象にする。
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_control: Option<AnthropicCacheControl>,
    },
    /// ツール実行の結果。
    ToolResult {
        /// 対応する `tool_use` の ID。
        tool_use_id: String,
        /// 結果本文。画像が無ければ素の文字列、あれば画像とテキストのブロック列（Spec 70）。
        content: AnthropicToolResultContent,
        /// キャッシュ指示。ここまでを再利用対象にする。
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_control: Option<AnthropicCacheControl>,
    },
    /// 添付画像（Spec 23）。**テキストより前に置く**（公式の推奨）。
    Image {
        /// 画像の実体（base64）。
        source: AnthropicBase64Source,
        /// キャッシュ指示。ここまでを再利用対象にする。
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_control: Option<AnthropicCacheControl>,
    },
    /// 添付 PDF（Spec 36）。**画像とは別の種別名**で、同じ source 形を使う。
    ///
    /// 音声・動画の variant はこのワイヤに存在しない — 誤った型を 1 つ送ると
    /// 400 が受理集合を列挙し、そこに音声も動画も無かった（実測 2026-08-12）。
    Document {
        /// PDF の実体（base64）。
        source: AnthropicBase64Source,
        /// キャッシュ指示。ここまでを再利用対象にする。
        #[serde(skip_serializing_if = "Option::is_none")]
        cache_control: Option<AnthropicCacheControl>,
    },
    /// 応答のブロックの写し（Spec 71 D3）。**受け取ったオブジェクトをそのまま送る** —
    /// `server_tool_use` / `web_search_tool_result` / 引用つきの `text` / `tool_use`。
    /// `type` は中身が持っているので、この variant だけタグを付けない。
    /// キャッシュの境界は `place_message_breakpoint` がオブジェクトへ鍵を書き足す。
    #[serde(untagged)]
    Raw(serde_json::Value),
}

/// `tool_result` の本文（Spec 70 D1 = ネイティブ）。
///
/// **画像が無ければ素の文字列** — Spec 70 の前と同じバイト列を保つ（`OaiContent` と同じ規律。
/// 常にブロック列を作ると、画像を一度も返さないツールの要求まで形が変わる）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum AnthropicToolResultContent {
    /// 素の文字列（既定）。
    Text(String),
    /// ブロック列（画像を返したツール結果だけ）。
    Blocks(Vec<AnthropicToolResultBlock>),
}

/// `tool_result` の中に置けるブロック（Spec 70）。
///
/// **`cache_control` を持たせない** — 境界は `tool_result` ブロック自身に打つ
/// （`place_message_breakpoint`）。中のブロックに打つ経路を作ると、境界が 2 段になる。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AnthropicToolResultBlock {
    /// テキスト。
    Text {
        /// 本文。
        text: String,
    },
    /// ツールが返した画像。
    Image {
        /// 画像の実体（base64）。
        source: AnthropicBase64Source,
    },
}

/// Anthropic の添付ソース（`image` と `document` が共有する形）。
///
/// この村は base64 だけを使う — URL は外部から到達できる場所へ実体を置くことに
/// なる（Spec 23 Notes 8。公式は url / file_id も持つ）。
///
/// **名前が「画像」を名乗らないのは Spec 36** — 同じ形を PDF が使うようになった
/// 時点で `AnthropicImageSource` は嘘になる（D13 と同じ規律）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AnthropicBase64Source {
    /// 常に `"base64"`。
    #[serde(rename = "type")]
    pub kind: &'static str,
    /// `image/webp` / `application/pdf` など。
    pub media_type: String,
    /// base64 エンコード済みデータ。
    pub data: String,
}

/// Anthropic のツール定義。引数スキーマのキー名が `input_schema` である点が OpenAI と異なる。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AnthropicTool {
    /// 関数名。
    pub name: String,
    /// 説明。
    pub description: String,
    /// 引数の JSON Schema。
    pub input_schema: serde_json::Value,
}

/// `tools` の 1 要素。関数ツールか、Anthropic のサーバー側ツール（Spec 71）。
///
/// タグを付けない — 関数ツールは `type` を持たず（送る形は Spec 71 の前と 1 バイトも
/// 変わらない）、サーバー側ツールは自分の `type` を持つ。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum AnthropicToolDef {
    /// こちらが実行する関数ツール。
    Function(AnthropicTool),
    /// サーバー側の web 検索（`web_search_20250305`）。
    WebSearch(AnthropicWebSearchTool),
}

/// サーバー側の web 検索の定義（Spec 71 D1）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AnthropicWebSearchTool {
    /// 版。常に `"web_search_20250305"`（基本版）。
    #[serde(rename = "type")]
    pub kind: &'static str,
    /// 常に `"web_search"`。
    pub name: &'static str,
    /// 1 要求あたりの検索回数の上限。超えた検索は 200 の中の `max_uses_exceeded` になる。
    pub max_uses: u32,
}

/// Anthropic のツール選択指定。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AnthropicToolChoice {
    /// `"auto"` / `"any"` / `"tool"`。
    #[serde(rename = "type")]
    pub kind: &'static str,
    /// `kind == "tool"` のときの対象名。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Anthropic Messages API のレスポンス本体。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AnthropicResponse {
    /// 応答コンテンツブロック列。各ブロックは**型に読んだ形と生のオブジェクトの両方**を持つ
    /// （生のほうは写し = Spec 71 D3 の材料）。
    #[serde(default)]
    pub content: Vec<AnthropicResponseBlock>,
    /// 終了理由（`end_turn` / `tool_use` / `max_tokens` ...）。
    #[serde(default)]
    pub stop_reason: Option<String>,
    /// 使用量。
    #[serde(default)]
    pub usage: Option<AnthropicUsage>,
}

/// 応答の 1 ブロック — 型に読んだ形（[`AnthropicContentBlock`]）と、受け取ったままの
/// オブジェクト（`raw`）の対（Spec 71 D3）。
///
/// 生のほうを持つのは、サーバー側ツールのブロックを**同じターンの次の周へ受け取った
/// まま送り返す**ため（`encrypted_content` が欠けるか変わると 400 — 公式文書）。
/// 型に読み直してから組み立てると、型に無い欄（`encrypted_content` / `encrypted_index` /
/// `caller` …）が落ちる。
#[derive(Debug, Clone)]
pub struct AnthropicResponseBlock {
    /// 型に読んだ形。
    pub block: AnthropicContentBlock,
    /// 受け取ったままのオブジェクト。
    pub raw: serde_json::Value,
}

impl<'de> Deserialize<'de> for AnthropicResponseBlock {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = serde_json::Value::deserialize(deserializer)?;
        let block = serde_json::from_value(raw.clone()).map_err(serde::de::Error::custom)?;
        Ok(Self { block, raw })
    }
}

/// 応答のコンテンツブロック。
///
/// `type` による判別共用体。未知の種別（thinking など）が来ても
/// 丸ごと失敗しないよう `Other` で受け止める。
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AnthropicContentBlock {
    /// テキスト。
    Text {
        /// 本文。**0 字で `citations` だけを持つブロックがある**（Spec 71 P0 (e0) で 7 件）。
        #[serde(default)]
        text: String,
        /// 引用（Spec 71）。web 検索の引用は `web_search_result_location`。
        #[serde(default)]
        citations: Vec<AnthropicCitation>,
    },
    /// ツール呼び出し。`input` は **JSON オブジェクト**（文字列ではない）。
    ToolUse {
        /// 呼び出し ID。
        #[serde(default)]
        id: String,
        /// 関数名。
        #[serde(default)]
        name: String,
        /// 引数オブジェクト。
        #[serde(default)]
        input: serde_json::Value,
    },
    /// 拡張思考。**答えの本文ではない**ので `text` へは混ぜないが、
    /// **要約として受け取る**（Spec 33）。落としたことも従来どおり数える —
    /// 実機で「出力 399 トークンあり・本文なし・ツール呼び出しなし」のターンが
    /// 出たとき、どの計器にも載らなかった。
    ///
    /// **`thinking` は 0 字のことがある** — `display` を送っていない要求
    /// （5 世代の既定は `"omitted"`）と、思考が短い回。`signature` は
    /// どちらの場合も 368〜16,328 字ある（実測）。
    Thinking {
        /// 思考の要約。**英語で返る**（問いが日本語でも。実測）。
        #[serde(default)]
        thinking: String,
    },
    /// 伏せられた拡張思考。扱いは [`Self::Thinking`] と同じ。
    RedactedThinking,
    /// サーバー側ツールの呼び出し（Spec 71）。`id` は `srvtoolu_` 始まり。
    /// **村の側では実行しない** — 結果は同じ応答の `web_search_tool_result` か、
    /// 村のツールと同じ周なら次の応答の先頭に来る（保留）。
    ServerToolUse {
        /// 呼び出し ID。
        #[serde(default)]
        id: String,
        /// ツール名（`web_search`）。
        #[serde(default)]
        name: String,
        /// 引数（`{"query": …}`）。
        #[serde(default)]
        input: serde_json::Value,
    },
    /// web 検索の結果（Spec 71）。`content` は `web_search_result` の**配列**か、
    /// 失敗の**オブジェクト**（`{"type": "web_search_tool_result_error", "error_code": …}`）。
    WebSearchToolResult {
        /// 対応する `server_tool_use` の ID。
        #[serde(default)]
        tool_use_id: String,
        /// 結果の配列か失敗のオブジェクト。
        #[serde(default)]
        content: serde_json::Value,
    },
    /// 未知の種別。将来のブロック種別で丸ごと壊れないための受け皿。
    #[serde(other)]
    Other,
}

/// 本文の引用 1 件（Spec 71）。**web 検索の引用は `web_search_result_location`**。
///
/// `cited_text` は 150 字 + `...` の 153 字まで、0 字のことがある（P0 で 5 件）。
/// この村が写すのは `url` と `title` だけで、`encrypted_index` は写しの側に残る。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AnthropicCitation {
    /// 引用の種別（`web_search_result_location` / 文書の `char_location` など）。
    #[serde(rename = "type", default)]
    pub kind: String,
    /// 引用元の URL（web 検索の引用だけが持つ）。
    #[serde(default)]
    pub url: String,
    /// 引用元の表題。
    #[serde(default)]
    pub title: String,
}

/// 拡張思考の要求（Spec 33）。
///
/// **`type: "adaptive"` は 5 世代のモデルにしか無い** — 旧世代へ送ると
/// `400 adaptive thinking is not supported on this model`（実測）。
/// 旧形式の `{"type":"enabled","budget_tokens":N}` は**送らない**
/// （旧世代は既定で思考しないので、送ることは*見せる*ことではなく
/// **思考を有効化してコストを増やす**ことになる）。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AnthropicThinking {
    /// 常に `"adaptive"`。
    #[serde(rename = "type")]
    pub kind: &'static str,
    /// 思考の返し方。`"summarized"` を送らないと 5 世代の既定
    /// `"omitted"` が効き、**`signature` だけで本文が 0 字**になる（実測）。
    pub display: &'static str,
}

/// Anthropic の使用量。キー名が OpenAI と全く異なるため adapter で正規化する。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AnthropicUsage {
    /// 入力トークン数（キャッシュ分を含まない）。
    #[serde(default)]
    pub input_tokens: u64,
    /// 出力トークン数。
    #[serde(default)]
    pub output_tokens: u64,
    /// キャッシュから読まれたトークン数。
    #[serde(default)]
    pub cache_read_input_tokens: u64,
    /// キャッシュ書き込みに要したトークン数（**TTL 別の合計**）。
    #[serde(default)]
    pub cache_creation_input_tokens: u64,
    /// キャッシュ書き込みの TTL 別内訳（Spec 40 D6）。
    ///
    /// **平坦な欄が合計、こちらが内訳**。返らない応答では `None` で、内訳は 0
    /// として扱う（合計だけが立つ）。
    ///
    /// **要求した TTL と、相手が実際に作った TTL は別**。この村は `CACHE_TTL = "1h"`
    /// を送るが、`EXTENDED_CACHE_BETA` を送らないと**`ttl` は黙って無視されて
    /// 5 分に戻る**（`anthropic.rs` の doc）。**要求が通っている保証は結果の側にしか
    /// 無い**ので、内訳を読む。
    #[serde(default)]
    pub cache_creation: Option<AnthropicCacheCreation>,
    /// 出力トークンの内訳（Spec 32 P4）。
    ///
    /// **`thinking` を送っていない要求の応答にも付く** — claude-sonnet-5 は
    /// 既定で思考するため（実測 2026-08-10。5/5 の応答に出た）。
    #[serde(default)]
    pub output_tokens_details: Option<AnthropicOutputTokensDetails>,
    /// サーバー側ツールの実行回数（Spec 71）。**検索を実行しなかった応答では欄ごと無い**
    /// （保留の応答・写しで続けた応答。P0 (c0)(d2)）。無ければ 0 と読む。
    #[serde(default)]
    pub server_tool_use: Option<AnthropicServerToolUsage>,
}

/// サーバー側ツールの実行回数（Spec 71）。**課金の単位**（1,000 検索 $10）で、
/// 失敗した検索は数えない（P0 (h)）。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AnthropicServerToolUsage {
    /// web 検索の実行回数。
    #[serde(default)]
    pub web_search_requests: u64,
    /// web fetch の実行回数（この村は web fetch を使わないので 0）。
    #[serde(default)]
    pub web_fetch_requests: u64,
}

/// Anthropic のキャッシュ書き込みの TTL 別内訳（Spec 40）。
///
/// 課金の倍率が TTL で違う（5 分 1.25× / 1 時間 2.0×）ので、合計だけでは外の
/// 単価表が掛け分けられない。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AnthropicCacheCreation {
    /// 5 分 TTL で書かれたトークン数。
    #[serde(default)]
    pub ephemeral_5m_input_tokens: u64,
    /// 1 時間 TTL で書かれたトークン数。
    #[serde(default)]
    pub ephemeral_1h_input_tokens: u64,
}

/// Anthropic の出力トークンの内訳。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AnthropicOutputTokensDetails {
    /// 思考に使われたトークン数。**`output_tokens` の内数**。
    ///
    /// 実測で `output_tokens == thinking_tokens == max_tokens` の応答
    /// （本文が 1 ブロックも無いターン）を観測している — `failures.md` #72 の
    /// 「出力トークンだけがあって本文が無い」の正体。
    #[serde(default)]
    pub thinking_tokens: u64,
}

// ============================================================================
// Gemini ネイティブ generateContent
// ============================================================================
//
// OpenAI 互換層（`/chat/completions`）とは**別の口**。互換層は
// `tools: [{"type":"google_search"}]` を `400 Invalid tool type` で拒否するため、
// Google 検索による接地を使うにはネイティブ経路が要る（実測 2026-07-29）。
//
// 形の要点:
// - system は `contents` に混ぜず `systemInstruction` へ分ける
// - role は `user` / `model` の 2 値。ツール結果も `user` ロールの part として積む
// - part は `type` タグを持たず、**どのキーがあるか**で種別が決まる判別共用体
// - `functionCall`（こちらが実行する）と `toolCall`（Google が実行済み）は別物

/// Gemini のリクエスト。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiRequest {
    /// 会話履歴。system は含めない。
    pub contents: Vec<GeminiContent>,
    /// システム指示。`contents` とは別枠。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_instruction: Option<GeminiContent>,
    /// 提示するツール。空なら送らない。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<GeminiTool>,
    /// ツール選択方針。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_config: Option<GeminiToolConfig>,
    /// 生成パラメータ。
    pub generation_config: GeminiGenerationConfig,
}

/// 1 ロール分の発話（送る側）。応答の側は [`GeminiResponseContent`]。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GeminiContent {
    /// `"user"` / `"model"`。`systemInstruction` では省く。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// 中身。
    pub parts: Vec<GeminiRequestPart>,
}

/// 送る側の 1 part — 組み立てた part と、受け取ったままの写し。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum GeminiRequestPart {
    /// 組み立てた part（`Box` は 2 つの variant の大きさを揃えるため。直列化は中身のまま）。
    Part(Box<GeminiPart>),
    /// 応答の part の写し（`failures.md` #162）。**受け取ったオブジェクトをそのまま送る** —
    /// 署名を持つ `toolCall` / `toolResponse` / 思考 / 本文。型に読み直すと型に無い欄が落ちる。
    Raw(serde_json::Value),
}

impl From<GeminiPart> for GeminiRequestPart {
    fn from(part: GeminiPart) -> Self {
        Self::Part(Box::new(part))
    }
}

/// 応答の中身（`candidates[].content`）。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct GeminiResponseContent {
    /// 中身。
    #[serde(default)]
    pub parts: Vec<GeminiResponsePart>,
}

/// 応答の 1 part — 型に読んだ形（[`GeminiPart`]）と、受け取ったままのオブジェクト（`raw`）の対
/// （`failures.md` #162。Anthropic の [`AnthropicResponseBlock`] と同じ形）。
///
/// 生のほうを持つのは、関数呼び出しの署名が**別の part（並列に出た組み込みツールの `toolCall`）に
/// 付いた応答**を、同じターンの次の周へ受け取ったまま送り返すため。
#[derive(Debug, Clone)]
pub struct GeminiResponsePart {
    /// 型に読んだ形。
    pub part: GeminiPart,
    /// 受け取ったままのオブジェクト。
    pub raw: serde_json::Value,
}

impl<'de> Deserialize<'de> for GeminiResponsePart {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = serde_json::Value::deserialize(deserializer)?;
        let part = serde_json::from_value(raw.clone()).map_err(serde::de::Error::custom)?;
        Ok(Self { part, raw })
    }
}

/// 発話の構成要素。
///
/// **`type` タグが無い判別共用体**なので、enum ではなく全フィールド `Option` の
/// 構造体で受ける。未知のキーが増えても既知の部分は読めるという性質が、
/// 応答側フィールドを緩く取る本モジュールの方針と一致する。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiPart {
    /// 本文。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// 添付の実体（Spec 36 D8。`{"mimeType": ..., "data": <base64>}`）。
    ///
    /// **このワイヤだけが 4 種別すべてを運ぶ** — 音声と動画を受けるのは
    /// Gemini ネイティブだけで、それが Spec 23 D8（ネイティブに添付を
    /// 実装しない）を覆した理由。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inline_data: Option<GeminiInlineData>,
    /// 思考ブロックであることの印。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thought: Option<bool>,
    /// 思考署名。**受けた値をそのまま返す**（ラウンドトリップ専用、中身は解釈しない）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thought_signature: Option<String>,
    /// **こちらが実行する**関数呼び出し。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function_call: Option<GeminiFunctionCall>,
    /// 関数実行の結果（履歴として送る側）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function_response: Option<GeminiFunctionResponse>,
    /// **Google 側が実行済み**の組み込みツール呼び出し（検索など）。
    ///
    /// `functionCall` と取り違えると、実行済みのものを二重に実行しにいく。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call: Option<GeminiServerToolCall>,
    /// 組み込みツールの結果。中身は解釈しない。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_response: Option<serde_json::Value>,
}

/// Gemini の添付の実体（Spec 36）。
///
/// **`mimeType` の許容リストに 4 種別すべてが並ぶ**唯一のワイヤ
/// （`image/webp` / `audio/wav` / `audio/mpeg` / `video/mp4` / `application/pdf`）。
/// インラインは**要求全体で 20MB** — 種別ごとの上限を最狭のここに合わせている
/// （`attachment_contract` の D4）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiInlineData {
    /// MIME 型。
    pub mime_type: String,
    /// base64 エンコード済みデータ。
    pub data: String,
}

/// 関数呼び出し。`args` は **JSON オブジェクト**（OpenAI 系の文字列方言ではない）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GeminiFunctionCall {
    /// 呼び出し ID。返さないモデルもあるので `Option`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// 関数名。
    #[serde(default)]
    pub name: String,
    /// 引数オブジェクト。
    #[serde(default)]
    pub args: serde_json::Value,
}

/// 関数実行の結果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GeminiFunctionResponse {
    /// 対応する呼び出しの ID。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// 関数名。
    pub name: String,
    /// 結果オブジェクト。文字列を直に置けないので `{"result": ...}` で包む。
    pub response: serde_json::Value,
    /// ツールが返した画像（Spec 70 D1 = ネイティブ。`inlineData` だけを持つ part の列）。
    ///
    /// **空なら欄ごと出さない** — 画像を返さないツールの結果は Spec 70 の前と同じバイト列。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<GeminiPart>,
}

/// Google 側が実行した組み込みツールの記録。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiServerToolCall {
    /// 種別（例: `GOOGLE_SEARCH_WEB`）。
    #[serde(default)]
    pub tool_type: String,
    /// 引数。検索なら `{"queries": [...]}`。
    #[serde(default)]
    pub args: serde_json::Value,
    /// 呼び出し ID。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// 提示するツール 1 件。
///
/// 組み込みツールと関数宣言は**同じ配列に別要素として**並べる。
/// キー名は実測で通った綴り（`google_search` / `functionDeclarations`）に合わせる。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct GeminiTool {
    /// Google 検索による接地。有効化は空オブジェクトを置くことで表す。
    #[serde(rename = "google_search", skip_serializing_if = "Option::is_none")]
    pub google_search: Option<serde_json::Value>,
    /// URL context（Spec 48 D3）。依頼文に書かれた URL を Google 側が取得して
    /// 答えに使う。有効化は空オブジェクト。**綴りは camelCase**（`google_search` は
    /// snake_case で通る綴りだが、こちらは `urlContext` で実測 200 — 2026-09-03）。
    #[serde(rename = "urlContext", skip_serializing_if = "Option::is_none")]
    pub url_context: Option<serde_json::Value>,
    /// 関数宣言。
    #[serde(
        rename = "functionDeclarations",
        skip_serializing_if = "Option::is_none"
    )]
    pub function_declarations: Option<Vec<GeminiFunctionDeclaration>>,
}

/// 関数の宣言。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GeminiFunctionDeclaration {
    /// 関数名。
    pub name: String,
    /// 説明。
    pub description: String,
    /// 引数のスキーマ。
    ///
    /// **JSON Schema そのものではなく OpenAPI 3.0 の部分集合**で、未知キー
    /// （`$schema` / `additionalProperties` 等）は 400 で拒否される。
    /// adapter 側で削ってから載せること。引数を取らない関数では `None`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parameters: Option<serde_json::Value>,
}

/// ツール選択方針。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiToolConfig {
    /// 関数呼び出しの制御。関数を 1 つも提示していないなら送らない。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub function_calling_config: Option<GeminiFunctionCallingConfig>,
    /// サーバー側ツールの実行記録を応答に含めるか。
    ///
    /// **組み込みツール（`google_search` / `urlContext`）と関数宣言を併用するなら必須。**
    /// 欠くと 400 で
    /// `Please enable tool_config.include_server_side_tool_invocations to use
    /// Built-in tools with Function calling.` と名指しで断られる（実測 2026-07-29。
    /// `urlContext` でも同じ文面 — 2026-09-03）。**関数宣言が無ければ送らない**
    /// （Spec 48 D3。組み込み単独は無くても 200 で、送ると `toolCall` / `toolResponse`
    /// の part が付くだけ）。
    ///
    /// 真にすると応答の parts に `toolCall` / `toolResponse` が現れる。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_server_side_tool_invocations: Option<bool>,
}

/// 関数呼び出しの制御。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiFunctionCallingConfig {
    /// `AUTO` / `ANY` / `NONE`。
    pub mode: &'static str,
    /// `ANY` のとき呼び出しを許す関数名。特定ツールの強制に使う。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_function_names: Option<Vec<String>>,
}

/// 生成パラメータ。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiGenerationConfig {
    /// サンプリング温度。**未設定ならキーごと省く**（OpenAI 系と同じ理由）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    /// 最大出力トークン数。
    pub max_output_tokens: u32,
    /// 思考の返し方（Spec 33）。
    pub thinking_config: GeminiThinkingConfig,
}

/// 思考の設定（Spec 33）。
///
/// **`include_thoughts` を送らないと `thought: true` の part がそもそも返らない**
/// （実測。既定では答えの part 1 つだけ）。**思考自体は送信の有無に関わらず
/// 起きており**（実測 `thoughtsTokenCount` 3,773）、この欄は返し方だけを変える。
///
/// **`include_thoughts` にモデルによるガードは要らない** — `gemini-3.5-flash-lite` と
/// `gemini-3.6-flash` の双方が 200 で受けた（Anthropic の `adaptive` は
/// 旧世代で 400 になるので、そちらだけガードがある）。**`thinking_level` にはガードが
/// 要る** — `gemini-2.5-flash-lite` が 400 `Thinking level is not supported for this
/// model` を返す（Spec 48 P0 (b')）。門は [`super::gemini::thinking_level`] が持つ。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiThinkingConfig {
    /// 思考の part を応答へ含めるか。
    pub include_thoughts: bool,
    /// 思考の深さ（Spec 48 D1）。`low` / `medium` / `high`。**未指定ならキーごと省く**
    /// （プロバイダ既定 = `medium`。既定を勝手に補わない）。`minimal` は
    /// [`super::canonical::Effort`] に無いので構造的に出ない。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_level: Option<&'static str>,
}

/// Gemini の応答。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiResponse {
    /// 候補。通常 1 件。
    #[serde(default)]
    pub candidates: Vec<GeminiCandidate>,
    /// 使用量。
    #[serde(default)]
    pub usage_metadata: Option<GeminiUsageMetadata>,
    /// 入力の判定の結果。**入力で止められたときは候補が 0 件で、理由はここにしか無い**
    /// （`blockReason` = `SAFETY` / `PROHIBITED_CONTENT` / `BLOCKLIST` / `OTHER` …）。
    #[serde(default)]
    pub prompt_feedback: Option<GeminiPromptFeedback>,
}

/// 入力の判定の結果（`promptFeedback`）。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiPromptFeedback {
    /// 入力を止めた理由。止めていなければ無い。
    #[serde(default)]
    pub block_reason: Option<String>,
}

/// 応答の候補。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiCandidate {
    /// 中身。
    #[serde(default)]
    pub content: Option<GeminiResponseContent>,
    /// 終了理由（`STOP` / `MAX_TOKENS` など）。
    ///
    /// **`STOP` は終了を意味しない。** 関数呼び出しを返したときも `STOP` が来る
    /// （実測 2026-07-29: `finishMessage: "Model generated function call(s)."`）。
    /// 終了判定は parts の中身で行うこと。
    #[serde(default)]
    pub finish_reason: Option<String>,
    /// 接地の来歴（参照した web ページ）。
    ///
    /// **モデルが「出典」として語る文字列を信じてはいけない。**
    /// 実在の URL はここにしか無く、ここが空なら出典は存在しない。
    /// 空のまま出典を求めると、モデルは引用らしく見える文字列を作る
    /// （実測 2026-07-29: ドメインのルート URL に記事の見出しが添えられた）。
    #[serde(default)]
    pub grounding_metadata: Option<GeminiGroundingMetadata>,
    /// URL context の取得記録（Spec 48 D3）。**画面には出さず `gemini tools:` 行へ**。
    /// 取得した本文そのものは `groundingChunks[].web` に実 URL として載る側で、
    /// ここに来るのは「どの URL をどう取りに行ったか」だけ。
    #[serde(default)]
    pub url_context_metadata: Option<GeminiUrlContextMetadata>,
}

/// URL context の取得記録（Spec 48）。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiUrlContextMetadata {
    /// URL ごとの結果。
    #[serde(default)]
    pub url_metadata: Vec<GeminiUrlMetadata>,
}

/// URL 1 件の取得結果。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiUrlMetadata {
    /// 取りに行った URL。
    #[serde(default)]
    pub retrieved_url: Option<String>,
    /// `URL_RETRIEVAL_STATUS_SUCCESS` など。閉じた列挙として扱わない（未知の値は
    /// そのままログへ出す — 増えたときに沈黙しない）。
    #[serde(default)]
    pub url_retrieval_status: Option<String>,
}

/// 接地の来歴。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiGroundingMetadata {
    /// 参照元。
    #[serde(default)]
    pub grounding_chunks: Vec<GeminiGroundingChunk>,
    /// モデルが実際に投げた検索語。
    #[serde(default)]
    pub web_search_queries: Vec<String>,
}

/// 参照元 1 件。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct GeminiGroundingChunk {
    /// web ページ。他の種別（検索以外の接地）では欠ける。
    #[serde(default)]
    pub web: Option<GeminiGroundingWeb>,
}

/// 参照した web ページ。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct GeminiGroundingWeb {
    /// URL。
    #[serde(default)]
    pub uri: Option<String>,
    /// ページ表題。
    #[serde(default)]
    pub title: Option<String>,
}

/// Gemini の使用量。キー名が OpenAI とも Anthropic とも違う。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiUsageMetadata {
    /// 入力トークン数。
    #[serde(default)]
    pub prompt_token_count: u64,
    /// 出力トークン数。
    #[serde(default)]
    pub candidates_token_count: u64,
    /// 思考に使われたトークン数。課金対象。
    #[serde(default)]
    pub thoughts_token_count: u64,
    /// キャッシュから読まれたトークン数。
    #[serde(default)]
    pub cached_content_token_count: u64,
    /// 組み込みツールが取ってきた本文のトークン数（Spec 48 D4）。URL context の
    /// 取得本文がここに載り、**`promptTokenCount` には入らない**（実測 32 + 8,999）。
    /// 入力単価で課金される。検索の注入分はここにも出ない（1 クエリ単位の課金）。
    /// **同じ要求で欄ごと省かれる回がある**（Spec 48 P0 (d)/(d2)）。
    #[serde(default)]
    pub tool_use_prompt_token_count: u64,
}

// ============================================================================
// xAI Responses（`/v1/responses`。Spec 31）
// ============================================================================
//
// OpenAI 互換層（`/chat/completions`）とは**別の口**。Grok の Live Search
// （Agent Tools の `web_search` / `x_search`）は互換層に存在せず、legacy の
// `search_parameters` は HTTP 410 Gone でサーバー自身が後継を名指しして断る
// （実測 2026-08-09）。検索を使うときだけこの経路が要る。
//
// 形の要点（すべて実 probe で確認。data_contract の `xai_responses` が正）:
// - リクエストは `messages` ではなく `input`（メッセージと関数往復の混在列）
// - `include: ["no_inline_citations"]` を常送 — 本文の `[[N]](url)` 汚染を防ぎ、
//   annotations が「参照した分」から「触れた全 URL」へ増える（2 → 18 件を実測）
// - 応答は `output` 配列。`message` / `reasoning` / 検索呼び出し / `function_call`
//   が interleave する。検索呼び出しの型名は 3 つ観測されうる
//   （`web_search_call` / `x_search_call` / `custom_tool_call`）
// - トップレベル `citations` 欄は生の REST に存在しない（SDK の集約属性）

/// xAI Responses へのリクエスト。
#[derive(Debug, Serialize)]
pub struct XaiRequest {
    /// モデル名。
    pub model: String,
    /// 会話とツール往復の混在列（`messages` に相当）。
    pub input: Vec<ResponsesInputItem>,
    /// 空なら欄ごと省く（`tools: []` を送る意味は無い）。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ResponsesTool>,
    /// 契約により `["no_inline_citations"]` 固定。
    pub include: Vec<&'static str>,
    /// 応答を接続先に保持させるか。**契約により常に `false`**（Spec 34 D3）。
    ///
    /// **`Option` にせず常送する。** `skip_serializing_if` を付けると
    /// 「送っている」ことがワイヤ形の凍結（encode golden）から読めなくなる。
    /// この欄は「村の会話を接続先に保持させない」という主張を支える側なので、
    /// **出力に現れるほうが正しい**。
    ///
    /// Spec 31 の時点ではこの欄を 1 度も送っておらず、xAI 側の既定に委ねたまま
    /// **それが何かを測っていなかった**（Spec 34 の起票時に発見）。
    /// 200 で受けることは実測済み。
    pub store: bool,
    /// 最大出力トークン数。
    pub max_output_tokens: u32,
    /// サンプリング温度。`None` なら送らない（canonical の規律）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    /// ツール選択方針。`required` / `{type: function, name}` のときだけ送る。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<serde_json::Value>,
}

/// OpenAI Responses（`/v1/responses`）へのリクエスト（Spec 34）。
///
/// **`XaiRequest` と共有しない。** 同じエンドポイント名でも送る側の欄が違う
/// （契約 `openai_responses` / Spec 34 D2 rev6）:
/// - `include` は**送らない** — stateless では `encrypted_content` が既定で
///   返るので要求の必要が無い。xAI は `["no_inline_citations"]` を常送する
/// - `reasoning` を**常送する** — xAI は要約が既定で来るので送らない
/// - **`temperature` の欄が存在しない** — gpt-5.6 系は 400
///   `Unsupported parameter: 'temperature'` を返す（実測。Spec 34 D11）。
///   **モデル名で送り分けるより、欄を持たないほうが強い**（送れる形が無い）
#[derive(Debug, Serialize)]
pub struct OpenAiResponsesRequest {
    /// モデル名。
    pub model: String,
    /// 会話とツール往復の混在列。**要素の型は xAI と共有する**（実測で同形）。
    pub input: Vec<ResponsesInputItem>,
    /// 空なら欄ごと省く。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ResponsesTool>,
    /// 契約により `["web_search_call.action.sources"]` 固定（Spec 34 D12）。
    ///
    /// **rev6 は「OpenAI へ include は送らない」と書いていた。** T1（stateless では
    /// `encrypted_content` が既定で返る）は正しかったが、**出典の全件はこの鍵で
    /// しか取れない**ことを実測で見落としていた。annotations は
    /// **モデルが引用した分だけ**で、引用しなければ 0 件になる。
    ///
    /// **空なら欄ごと省く**（Spec 45）。Perplexity は `action.sources` を
    /// 持たない（出典は `*_results` item 側）ので読む先の無い欄を送らない。
    /// OpenAI 経路は常に 1 要素なので、この skip で golden は 1 バイトも動かない。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<&'static str>,
    /// 思考の制御。契約により**常に送る**。
    pub reasoning: OpenAiReasoning,
    /// 応答を接続先に保持させるか。**契約により常に `false`**（Spec 34 D3）。
    pub store: bool,
    /// 最大出力トークン数。**この欄名の 1 名だけ** —
    /// `max_completion_tokens` を送ると `failures.md` #76 の逆向きを踏む。
    pub max_output_tokens: u32,
    /// ツール選択方針。`required` / `{type: function, name}` のときだけ送る。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<serde_json::Value>,
    /// Perplexity Agent API の step 予算（Spec 45 D2 / D4）。
    ///
    /// **OpenAI 経路では常に `None`** = 欄ごとワイヤに出ない（golden が
    /// バイト等価のまま緑であることが加算の機械証明）。Perplexity 経路では
    /// `finance_search` が ON のときだけ `Some(5)` — 送らないと skill 族の
    /// finance が `skill_loaded` だけ返して **200 のまま黙って空振りする**
    /// （実測 2026-08-27）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_steps: Option<u32>,
}

/// `reasoning` オブジェクト（Spec 34 D4）。
#[derive(Debug, Serialize)]
pub struct OpenAiReasoning {
    /// 推論の深さ。canonical が未指定なら送らない。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<&'static str>,
    /// 要約の粒度。**契約により常に `"detailed"`**。
    ///
    /// **`"auto"` は要約を 1 字も返さない**（実測 0 字 / 522 字）。
    /// auto を選ぶと「送っているのに何も出ない」という最も診断しにくい形になる
    /// （`reasoning_tokens` は出ているので払ってはいる）。
    pub summary: &'static str,
    /// 思考の参照範囲。**契約により常に `"current_turn"`**。
    ///
    /// gpt-5.6 系の既定は `all_turns` だが、この村は `previous_response_id` を
    /// 持たず思考を履歴へも積まない（`reasoning_summary` 凍結 1）ので
    /// **参照する先が存在しない**。**省略は「無効」ではなく「サーバ既定を採る」**
    /// （`failures.md` #77 の教訓の 2 例目）。
    pub context: &'static str,
    /// 実行モード。`Some("pro")` のときだけ送る（トグル）。
    ///
    /// **送らないのと `"standard"` は `input_tokens` が完全に一致する**
    /// （実測 20 / 20）ので、省略 ≡ standard。だから 2 状態で足りる。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<&'static str>,
}

/// Meta Responses（`api.meta.ai/v1/responses`）の要求（Spec 37）。
///
/// **OpenAI / xAI の要求構造体とは分ける**（Spec 34 D2 の規則 — 揃っているのは
/// 「相手が決める側」で、トップレベルは「自分が決める側」）。実際に割れる:
///
/// - **`tool_choice` を持たない** — `"auto"` 以外は 400（実測 2026-08-13）。
///   欄そのものを型から外すことで、**送れる形が無い**ようにする
///   （`failures.md` #77 の「送れる形が無いほうが強い」と同じ扱い）
/// - **`store` / `include` を送らない** — このワイヤで測っていない。
///   **未測定の欄を送らない**のがこの村の作法（測っていないものを既定で送ると、
///   400 が出たとき原因がこちらの欄か相手の仕様か分からなくなる）
/// - **`reasoning` は `effort` と `summary` の 2 欄** — `context` / `mode` は未測定。
///   `summary` は 2026-11-27 に測って足した（[`MetaReasoning`] を参照）
#[derive(Debug, Serialize)]
pub struct MetaResponsesRequest {
    /// モデル名。
    pub model: String,
    /// 会話とツール往復の混在列。**要素の型は 3 社で共有**（実測で同形）。
    pub input: Vec<ResponsesInputItem>,
    /// 空なら欄ごと省く。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ResponsesTool>,
    /// 思考の制御。**常に送る** — 要約を頼む欄があるので、思考段階を設定して
    /// いないテンプレートでも省かない（`effort` だけが省ける）。
    pub reasoning: MetaReasoning,
    /// 最大出力トークン数。
    pub max_output_tokens: u32,
    /// サンプリング温度。**明示時のみ送る**（`openai_compat` と同じ規律）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
}

/// Meta の思考の制御。**`effort` と `summary` の 2 欄**（Spec 37 + 2026-11-27）。
///
/// 他社の `OpenAiReasoning` を使い回さないのは、あちらが持つ
/// `context` / `mode` を**このワイヤで測っていない**から。
///
/// **`summary` は 2026-11-27 の実測で足した**（Spec 37 は未測定として送って
/// いなかった）。頼まないと `reasoning` item の `summary` は空配列で返り、
/// 思考は 1 字も画面に出ない。受理集合は `auto` / `concise` / `detailed`
/// （不正な値で 400 が列挙した）。`effort` なしで `summary` だけでも 200。
/// 返る要約は英語の 1〜2 行で、思考 1 トークンあたり 0.2〜0.3 字（xAI 並み）。
///
/// **`tools` に `web_search` を入れた要求では、頼んでも要約は空配列で返る**
/// （同日に実測 8 回。値を `auto` / `concise` に変えても空）。関数ツールだけなら返る。
#[derive(Debug, Serialize)]
pub struct MetaReasoning {
    /// `low` / `medium` / `high` / `xhigh`。**canonical をそのまま入れない** —
    /// `max` は受理されないので `meta_responses::meta_effort` で丸めてから入れる。
    /// 思考段階を設定していないテンプレートでは省く（Meta の既定の段階になる）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<&'static str>,
    /// 思考の要約の細かさ。`meta_responses::REASONING_SUMMARY` を常に送る。
    pub summary: &'static str,
}

/// `input` の 1 要素。メッセージと関数往復が同じ列に混在する。
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum ResponsesInputItem {
    /// 通常の発話。`type` 欄は省略可能（role で判別される）。
    Message {
        /// "system" / "user" / "assistant"。
        role: &'static str,
        /// 本文。**添付が無ければ素の文字列**（`OaiContent` と同じ規律 —
        /// 常にブロック列を作ると添付ゼロの発話まで形が変わる）。
        content: ResponsesContent,
    },
    /// 履歴として再送する assistant の関数呼び出し。
    FunctionCall {
        /// 常に `"function_call"`。
        #[serde(rename = "type")]
        kind: &'static str,
        /// 呼び出し ID（応答の `call_id` をそのまま返す）。
        call_id: String,
        /// 関数名。
        name: String,
        /// JSON 文字列（canonical の `args` オブジェクトを encode 時に文字列化）。
        arguments: String,
    },
    /// 関数実行の結果。
    FunctionCallOutput {
        /// 常に `"function_call_output"`。
        #[serde(rename = "type")]
        kind: &'static str,
        /// 対応する呼び出しの ID。
        call_id: String,
        /// 実行結果の本文。**画像が無ければ素の文字列**、あれば `input_text` と
        /// `input_image` の列（Spec 70 D1 = ネイティブ。4 社とも P0 で通った）。
        output: ResponsesContent,
    },
}

/// Responses の発話本文（Spec 36 D9）。
///
/// **添付が無ければ素の文字列**。`OaiContent` と同じ理由で untagged にする —
/// 「常にブロック列を作る」実装にすると、添付ゼロの発話まで形が変わる。
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum ResponsesContent {
    /// 素の文字列（既定）。
    Text(String),
    /// ブロック列（添付つきの発話だけ）。
    Parts(Vec<ResponsesInputPart>),
}

/// Responses のブロック（Spec 36 D9）。
///
/// **種別名が互換の口と違う** — あちらは `text` / `image_url` / `file` だが、
/// こちらは `input_` 接頭辞つき。同じ社の 2 本のワイヤで名前が揃っていないので、
/// 写すと 400 になる（実測 2026-08-12。400 が受理集合を列挙してくれる）。
#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ResponsesInputPart {
    /// テキスト。
    InputText {
        /// 本文。
        text: String,
    },
    /// 画像（data URL）。
    InputImage {
        /// data URL。
        image_url: String,
    },
    /// ファイル（PDF）。
    InputFile {
        /// ファイル名。省くと 400 になる。
        filename: String,
        /// data URL。
        file_data: String,
    },
    /// 音声（Spec 37。**Meta だけが持つ**）。
    ///
    /// **data URL ではなく生の base64 + 短い形式名** — 同じワイヤの
    /// `input_image` が data URL なのと形が揃っていない（実測 2026-08-13）。
    InputAudio {
        /// `{data, format}`。
        input_audio: ResponsesInputAudio,
    },
    /// 動画（Spec 37。**Meta だけが持つ**）。
    ///
    /// `video_url` に data URL を入れる。**`file_id` の経路もある**が、
    /// そちらは数値 ID で `/v1/files` への事前アップロードが要る
    /// （この村は事前アップロードを持たない — `attachment_contract` の D10）。
    InputVideo {
        /// data URL（または https URL）。
        video_url: String,
    },
}

/// Responses の音声の中身（`{"data": "<base64>", "format": "wav"}`）。
#[derive(Debug, Serialize)]
pub struct ResponsesInputAudio {
    /// base64 済みの音声データ。
    pub data: String,
    /// `"wav"` / `"mp3"`。
    pub format: String,
}

/// `tools` の 1 要素。サーバー側ツールと関数ツールが同居できる（実測 2026-08-10）。
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum ResponsesTool {
    /// サーバー側ツール（`web_search` / `x_search`）。
    Server {
        /// `"web_search"` / `"x_search"`。
        #[serde(rename = "type")]
        kind: &'static str,
    },
    /// 関数ツール。OpenAI 互換層と違い、`function` の入れ子ではなく flat。
    Function {
        /// 常に `"function"`。
        #[serde(rename = "type")]
        kind: &'static str,
        /// 関数名。
        name: String,
        /// モデルへ渡す説明。
        description: String,
        /// 引数の JSON Schema。
        parameters: serde_json::Value,
        /// 引数を schema に厳密に従わせるか。`None` はワイヤに出さない。
        ///
        /// **OpenAI だけが `Some(false)` を送る**（`failures.md` #171）。
        #[serde(skip_serializing_if = "Option::is_none")]
        strict: Option<bool>,
    },
}

/// xAI Responses の応答。
#[derive(Debug, Deserialize)]
pub struct ResponsesResponse {
    /// 応答の本体列。message / reasoning / 検索呼び出し / function_call が interleave する。
    #[serde(default)]
    pub output: Vec<ResponsesOutputItem>,
    /// "completed" / "incomplete" など。
    #[serde(default)]
    pub status: Option<String>,
    /// `status: "incomplete"` のときの理由。
    #[serde(default)]
    pub incomplete_details: Option<ResponsesIncompleteDetails>,
    /// 使用量。返さない応答でも壊れないよう `Option`。
    #[serde(default)]
    pub usage: Option<ResponsesUsage>,
}

#[derive(Debug, Deserialize)]
/// 打ち切りの理由（`max_output_tokens` なら Length へ写す）。
pub struct ResponsesIncompleteDetails {
    /// 理由の文字列。
    #[serde(default)]
    pub reason: Option<String>,
}

/// `output` の 1 要素。
///
/// `type` タグはあるが、腕を enum で閉じると未知種別で応答全体の parse が落ちる。
/// Gemini の part と同じく**全フィールド Option の構造体**で受け、`kind` 文字列で
/// 分岐する（未知種別は数えてから捨てる — #72）。
#[derive(Debug, Deserialize)]
pub struct ResponsesOutputItem {
    /// 種別。message / reasoning / web_search_call / x_search_call / custom_tool_call / function_call ほか。
    #[serde(rename = "type")]
    pub kind: String,
    /// `message` のとき。テキスト片と出典の列。
    #[serde(default)]
    pub content: Option<Vec<ResponsesContentPart>>,
    /// `function_call` のとき。呼び出し ID。
    #[serde(default)]
    pub call_id: Option<String>,
    /// `function_call` のとき。関数名。
    #[serde(default)]
    pub name: Option<String>,
    /// `function_call` のとき。JSON 文字列（decode 境界で 1 回だけ解く）。
    #[serde(default)]
    pub arguments: Option<String>,
    /// 検索呼び出しのとき。`query` が検索語を運ぶ（`web_search_call` の形）。
    #[serde(default)]
    pub action: Option<ResponsesSearchAction>,
    /// `custom_tool_call`（x_search の実体）のとき、引数の **JSON 文字列**。
    /// `{"query": "...", "limit": "5"}` の形で検索語が入る。`action` は無い。
    #[serde(default)]
    pub input: Option<String>,
    /// `reasoning` のとき、思考の要約（Spec 33）。
    ///
    /// **既定で入る** — `reasoning: {"summary":"auto"}` を送っても分布は変わらない
    /// （実測 4 対 4）。中身は 2 形あり、短形（129 字 = 問いの再掲だけ）と
    /// 長形（919〜1,367 字）。**どちらも「空」ではない**ので長さで切らない
    /// （`reasoning_summary` 契約の凍結 2）。
    #[serde(default)]
    pub summary: Option<Vec<ResponsesSummaryPart>>,
    /// Perplexity の `search_results` / `people_search_results` のとき、
    /// 検索語の列（Spec 45 D5）。
    #[serde(default)]
    pub queries: Option<Vec<String>>,
    /// Perplexity の `search_results` / `people_search_results` /
    /// `finance_results` のとき、結果の列（Spec 45 D5）。
    ///
    /// **3 種別が同じ `results` 鍵で違う形を運ぶ**ので、要素は全欄 Option の
    /// 1 型で受ける（この構造体自身と同じ判断 — enum で閉じると未知の形で
    /// parse ごと落ちる）。
    #[serde(default)]
    pub results: Option<Vec<PerplexityResultEntry>>,
    /// Perplexity の `fetch_url_results` のとき、取得したページの列（Spec 45 D5）。
    #[serde(default)]
    pub contents: Option<Vec<PerplexityFetchedContent>>,
}

/// `reasoning` item の要約 1 片。
#[derive(Debug, Deserialize)]
pub struct ResponsesSummaryPart {
    /// 片の種別。読むのは `summary_text` だけ。
    #[serde(rename = "type")]
    pub kind: String,
    /// 要約の本文。**英語で返る**（問いが日本語でも。実測）。
    #[serde(default)]
    pub text: Option<String>,
}

#[derive(Debug, Deserialize)]
/// `message` の中身 1 片（`output_text` など）。
pub struct ResponsesContentPart {
    /// 片の種別。読むのは `output_text` だけ。
    #[serde(rename = "type")]
    pub kind: String,
    /// 本文。
    #[serde(default)]
    pub text: Option<String>,
    /// 出典（`url_citation`）。
    #[serde(default)]
    pub annotations: Vec<ResponsesAnnotation>,
}

/// 出典 1 件。`no_inline_citations` では位置（start/end_index）が全部 0 なので
/// 位置は受けない — 印の座標であって主張の座標ではない（契約）。
#[derive(Debug, Deserialize)]
pub struct ResponsesAnnotation {
    /// 種別。読むのは `url_citation` だけ。
    #[serde(rename = "type")]
    pub kind: String,
    /// 出典 URL。
    #[serde(default)]
    pub url: Option<String>,
    /// 表題。URL の複製で返ることがある（decode 側が空へ落とす）。
    #[serde(default)]
    pub title: Option<String>,
}

/// 検索呼び出しの中身。`query` が実際の検索語（`Grounding.queries` の原料）。
#[derive(Debug, Deserialize)]
pub struct ResponsesSearchAction {
    /// 行為の種別。**OpenAI では `search` / `open_page` / `find_in_page` の 3 種**で、
    /// 後 2 者は検索語を持たない（Spec 34 D9）。**`queries < calls` は正常**で、
    /// Spec 31 が xAI で使った `queries == calls` の等式をこちらへ写すと、
    /// ページを開いただけの周がある応答が常に不合格に見える。
    ///
    /// xAI の `web_search_call` では読まない（あちらは `search` しか出ない）。
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    /// 検索語。
    #[serde(default)]
    pub query: Option<String>,
    /// **その検索で触れた全ソース**（Spec 34 D12）。
    ///
    /// `include: ["web_search_call.action.sources"]` を送ったときだけ入る。
    /// annotations が**モデルが実際に引用した分だけ**なのに対し、こちらは
    /// **参照した完全な一覧**で、引用より多いのが普通。
    ///
    /// **URL とは限らない。** リアルタイムの外部フィードは
    /// `{"type":"api","name":"oai-finance"}` の形で現れる（実測。公式文書も
    /// `oai-sports` / `oai-weather` / `oai-finance` を名指ししている）。
    ///
    /// **xAI 側はこの欄を読まない**（`xai_responses` 契約）。あちらは
    /// `include: ["no_inline_citations"]` によって **annotations 自体が全件になる**
    /// ので、2 系統を足す理由が無い。**同じ「出典の正は 1 系統」という規律から、
    /// 社ごとに違う 1 系統が選ばれている。**
    #[serde(default)]
    pub sources: Vec<ResponsesSearchSource>,
}

/// Perplexity の `*_results` の結果 1 件（Spec 45 D5）。
///
/// `search_results` / `people_search_results` は `{url, title, snippet, …}`、
/// `finance_results` は `{category, content, sources, tickers}` で
/// **URL は `sources`（裸の文字列配列）にだけ入り、表題を持たない**
/// （実測 2026-08-27）。読まない欄（snippet / content / tickers …）は
/// 受けない — 出典に要るのは URL と表題だけ。
#[derive(Debug, Deserialize)]
pub struct PerplexityResultEntry {
    /// 出典 URL（search / people）。
    #[serde(default)]
    pub url: Option<String>,
    /// 表題（search / people）。
    #[serde(default)]
    pub title: Option<String>,
    /// 出典 URL の列（finance）。**平坦化して読む**（Spec 45 D6 の
    /// `sources=` の定義 — 二重配列のまま数えると件数が result 数になる）。
    #[serde(default)]
    pub sources: Option<Vec<String>>,
}

/// Perplexity の `fetch_url_results` の 1 件（Spec 45 D5）。
#[derive(Debug, Deserialize)]
pub struct PerplexityFetchedContent {
    /// 取得した URL。
    #[serde(default)]
    pub url: Option<String>,
    /// ページの表題。
    #[serde(default)]
    pub title: Option<String>,
}

/// 検索が触れたソース 1 件（Spec 34 D12）。
#[derive(Debug, Deserialize)]
pub struct ResponsesSearchSource {
    /// `url` か `api`。**`api` は URL を持たない。**
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    /// `type == "url"` のとき。
    #[serde(default)]
    pub url: Option<String>,
    /// `type == "api"` のとき（`oai-finance` など）。
    #[serde(default)]
    pub name: Option<String>,
}

/// 使用量。回数の欄は観測名（`server_side_tool_usage_details`）と公式文書名
/// （`server_side_tool_usage`）の**どちらで来ても読める**ようにする（契約）。
#[derive(Debug, Deserialize)]
pub struct ResponsesUsage {
    /// 入力トークン数（検索結果の注入込み）。
    #[serde(default)]
    pub input_tokens: u64,
    /// 出力トークン数（reasoning 込み）。
    #[serde(default)]
    pub output_tokens: u64,
    /// 入力トークンの内訳。
    #[serde(default)]
    pub input_tokens_details: Option<ResponsesInputTokensDetails>,
    /// 出力トークンの内訳。思考ぶんはここにしか出ない（Spec 32）。
    #[serde(default)]
    pub output_tokens_details: Option<ResponsesOutputTokensDetails>,
    /// 補助の生値。単位が未検証なので換算しない（契約）。
    #[serde(default)]
    pub cost_in_usd_ticks: Option<u64>,
    /// 回数の欄（観測名）。
    #[serde(default)]
    pub server_side_tool_usage_details: Option<serde_json::Value>,
    /// 回数の欄（公式文書名）。
    #[serde(default)]
    pub server_side_tool_usage: Option<serde_json::Value>,
    /// Perplexity の実額（USD。Spec 45 D6）。
    #[serde(default)]
    pub cost: Option<ResponsesCost>,
    /// Perplexity のツール呼び出し回数（Spec 45 D6）。
    ///
    /// **`BTreeMap` なのは計器の列挙順を決定的にするため**（HashMap だと
    /// `invocations=` の並びが走行ごとに揺れ、同じ応答のログが毎回違う）。
    /// **鍵名は enum で固定しない** — `people_search` の鍵は `search_people` で
    /// tool 型と揃っておらず（実測 2026-08-27）、生の写しなら綴りが直っても
    /// 未知のツールが増えてもサイレント欠損にならない。
    #[serde(default)]
    pub tool_calls_details:
        Option<std::collections::BTreeMap<String, ResponsesToolInvocations>>,
}

/// Perplexity の実額の内訳（Spec 45 D6）。
///
/// 読むのは `tool_calls_cost` だけ — `total_cost` は入出力トークン込みで、
/// `pplx tools:` 行に置くと誤読する。統計への写しは範囲外（Spec 45 D10）。
#[derive(Debug, Deserialize)]
pub struct ResponsesCost {
    /// ツール課金だけの合計（USD）。
    #[serde(default)]
    pub tool_calls_cost: Option<f64>,
}

/// ツール 1 種の呼び出し回数（Spec 45 D6）。
#[derive(Debug, Deserialize)]
pub struct ResponsesToolInvocations {
    /// 呼び出し回数。
    #[serde(default)]
    pub invocation: Option<u64>,
}

#[derive(Debug, Deserialize)]
/// 入力トークンの内訳。
pub struct ResponsesInputTokensDetails {
    /// キャッシュから読まれたトークン数。
    #[serde(default)]
    pub cached_tokens: u64,
    /// キャッシュへ書き込まれたトークン数（Spec 40）。
    ///
    /// **OpenAI Responses では 2026-08-11 に実測 4,411**（Spec 34 P0a の S4）。
    /// 当時ワイヤ型に欄が無く、**7 日間 黙って落ちていた**。
    #[serde(default)]
    pub cache_write_tokens: u64,
}

#[derive(Debug, Deserialize)]
/// 出力トークンの内訳。
pub struct ResponsesOutputTokensDetails {
    /// 思考に使われたトークン数。**`output_tokens` の内数**
    /// （実測 8/8 で差は本文のトークン数だった。Spec 32 P0）。
    #[serde(default)]
    pub reasoning_tokens: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temperature_is_omitted_when_unset() {
        let req = OaiRequest {
            model: "gpt-4o".into(),
            messages: vec![OaiMessage::text(OaiRole::User, "hi")],
            temperature: None,
            max_tokens: Some(256),
            max_completion_tokens: None,
            tools: Vec::new(),
            tool_choice: None,
            reasoning_effort: None,
            chat_template_kwargs: None,
        };
        let json = serde_json::to_value(&req).unwrap();

        assert!(json.get("temperature").is_none(), "temperature キーごと省略される");
        assert!(json.get("chat_template_kwargs").is_none(), "外の接続先へは送らない");
        assert!(json.get("tools").is_none(), "空の tools は送らない");
        assert!(json.get("reasoning_effort").is_none());
        assert!(json.get("max_completion_tokens").is_none(), "未使用側の上限欄は送らない");
    }

    #[test]
    fn response_parses_when_server_omits_optional_fields() {
        // usage も finish_reason も返さない互換サーバを想定する。
        let raw = r#"{"choices":[{"message":{"content":"ok"}}]}"#;
        let resp: OaiResponse = serde_json::from_str(raw).expect("欠落フィールドで壊れないこと");

        assert_eq!(resp.choices.len(), 1);
        assert_eq!(resp.choices[0].message.content.as_deref(), Some("ok"));
        assert!(resp.usage.is_none());
    }

    /// 本文以外のブロックが来ても壊れず、**種別を取り違えない**。
    ///
    /// `thinking` は 2026-08-06 に `Other` から専用の枝へ移した — 落とすのは
    /// 同じだが、**落とした種別をログへ出す**ために名前が要る（実機で
    /// 「出力トークンだけがあって本文が無い」ターンの原因が読めなかった）。
    #[test]
    fn anthropic_non_text_blocks_are_typed_not_lumped_together() {
        let raw = r#"{"content":[
            {"type":"thinking","thinking":"..."},
            {"type":"redacted_thinking","data":"..."},
            {"type":"some_future_block","x":1},
            {"type":"text","text":"ok"}
        ]}"#;
        let resp: AnthropicResponse = serde_json::from_str(raw).expect("未知ブロックを許容すること");

        assert_eq!(resp.content.len(), 4);
        // Spec 33: `thinking` の本文まで受ける（要約の受け取り）。
        assert!(matches!(
            &resp.content[0].block,
            AnthropicContentBlock::Thinking { thinking } if thinking == "..."
        ));
        assert!(matches!(resp.content[1].block, AnthropicContentBlock::RedactedThinking));
        // **本当に未知のものだけが `Other`。** thinking を一緒くたにすると、
        // ログの `kinds=` が「unknown」しか言えなくなる。
        assert!(matches!(resp.content[2].block, AnthropicContentBlock::Other));
        assert!(matches!(
            &resp.content[3].block,
            AnthropicContentBlock::Text { text, .. } if text == "ok"
        ));
        // 生のオブジェクトも持つ（Spec 71 D3 — 写しの材料）。未知の欄ごと残る。
        assert_eq!(resp.content[2].raw["x"], 1);
    }
}
