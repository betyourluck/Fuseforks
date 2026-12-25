//! OpenAI 互換 adapter（OpenAI / Grok / ローカル互換サーバ）。
//!
//! canonical ⇄ wire の **encode / decode 純関数**のみを持つ。
//! HTTP・認証・再試行は [`super::client`] が担当し、ここは形の翻訳だけを持つ。
//! 壊れるのは常に ser/de なので、この層をテストで固めることに意味がある。
//!
//! 由来: Kataribe `crates/llm_client/src/openai_compat.rs`。

use serde_json::Value;

use super::canonical::{
    ChatMessage, ChatRequest, ChatResponse, Effort, Finish, Grounding, Role, ToolCall, ToolChoice,
    Usage,
};
use super::error::LlmError;
use crate::attachment::AttachmentKind;
use super::wire;

/// canonical → OpenAI 互換 wire。
///
/// `use_tools == false` のときは tools を送らず、スキーマを載せた指示文を
/// system メッセージとして末尾に積む。`tool_choice` を実装していない互換サーバ
/// （ローカル推論サーバなど）でも構造化出力を得るためのフォールバック経路。
pub fn encode(req: &ChatRequest, use_tools: bool) -> wire::OaiRequest {
    let mut messages = encode_messages(&req.messages);

    let (tools, tool_choice) = if req.tools.is_empty() {
        (Vec::new(), None)
    } else if use_tools {
        let tools = req
            .tools
            .iter()
            .map(|t| wire::OaiTool {
                kind: wire::OaiToolKind::Function,
                function: wire::OaiFunctionDef {
                    name: t.name.clone(),
                    description: t.description.clone(),
                    parameters: t.parameters.clone(),
                },
            })
            .collect();

        let choice = match &req.tool_choice {
            // 明示の "none"。欠落は既定 auto なので「定義は見せるが使わせない」に
            // ならない（Anthropic 側と同じ理由。まとめ呼び出しが使う形）。
            ToolChoice::None => Some(wire::OaiToolChoice::Mode("none")),
            ToolChoice::Auto => Some(wire::OaiToolChoice::Mode("auto")),
            ToolChoice::Required => Some(wire::OaiToolChoice::Mode("required")),
            ToolChoice::Specific(name) => Some(wire::OaiToolChoice::Function {
                kind: wire::OaiToolKind::Function,
                function: wire::OaiToolChoiceFunction { name: name.clone() },
            }),
        };
        (tools, choice)
    } else {
        messages.push(wire::OaiMessage::text(
            wire::OaiRole::System,
            json_instruction(&req.tools[0].parameters),
        ));
        (Vec::new(), None)
    };

    // 出力上限は常に片方の欄だけで送る（欄名の選択は uses_max_completion_tokens）。
    let (max_tokens, max_completion_tokens) = if uses_max_completion_tokens(&req.model) {
        (None, Some(req.max_tokens))
    } else {
        (Some(req.max_tokens), None)
    };

    wire::OaiRequest {
        model: req.model.clone(),
        messages,
        temperature: req.temperature,
        max_tokens,
        max_completion_tokens,
        reasoning_effort: reasoning_effort(&req.model, req.effort, !tools.is_empty()),
        tools,
        tool_choice,
        // ローカルのモデルへ送るときだけ、送る側（`HttpLlmBackend`）が入れる。
        chat_template_kwargs: None,
    }
}

/// system を先頭の 1 本だけにする（`local_llm_contract` 26。**ローカルのモデルへの要求にだけ使う**）。
///
/// Qwen3.5 の会話の雛形は、先頭以外の system を `System message must be at the beginning.` で断り、
/// `llama-server` は 500 を返す。村が 2 本目を積むのは、つながりのある個体の毎ターン（人格 + 手順）・
/// ツールの上限に達した後のまとめ・下書きの補助の 3 箇所で、どれも積む側では直せない
/// （ほかの adapter は分かれた形に寄りかかる）ので、送る直前に畳む。
///
/// - 先頭に並ぶ system は 1 本にまとめる
/// - 途中と末尾の system は、直前が利用者の発話ならその末尾へ足し、そうでなければ（ツールの結果の後ろなど）
///   **その場所で**利用者の発話にする。前の発話へ戻して足すと、指示が効く位置と前方一致が変わる
pub fn fold_system_messages(messages: Vec<wire::OaiMessage>) -> Vec<wire::OaiMessage> {
    let mut out: Vec<wire::OaiMessage> = Vec::with_capacity(messages.len());
    for mut message in messages {
        if message.role != wire::OaiRole::System || out.is_empty() {
            out.push(message);
            continue;
        }
        let Some(wire::OaiContent::Text(text)) = &message.content else { continue };
        let only_head = out.len() == 1 && out[0].role == wire::OaiRole::System;
        match out.last_mut() {
            Some(last) if only_head || last.role == wire::OaiRole::User => match &mut last.content {
                Some(wire::OaiContent::Text(before)) => {
                    before.push_str("\n\n");
                    before.push_str(text);
                }
                Some(wire::OaiContent::Blocks(parts)) => {
                    parts.push(wire::OaiContentPart::Text { text: text.clone() });
                }
                None => last.content = message.content,
            },
            _ => {
                message.role = wire::OaiRole::User;
                out.push(message);
            }
        }
    }
    out
}

/// OpenAI の o 系推論モデルか（o1 / o3 / o4-mini ...）。
fn is_o_series(model: &str) -> bool {
    model.starts_with('o') && model.chars().nth(1).is_some_and(|c| c.is_ascii_digit())
}

/// OpenAI の gpt-5 以降の世代か（gpt-5.6-terra / gpt-6-sol ...）。
///
/// `gpt-` の直後の数字を世代として読む。接頭辞 `gpt-5` で判定していたので
/// gpt-6 系が漏れ、`max_tokens` を送って 400 になった（2026-09-30 Spec 63 P0、
/// gpt-6-sol）。**数字で読むのは次の世代で同じ穴を開けないため。**
/// `gpt-oss-120b` は直後が数字でないので世代を持たず、`gpt-4o` は 4 で外れる。
fn is_gpt5_or_later(model: &str) -> bool {
    model
        .strip_prefix("gpt-")
        .and_then(|rest| rest.split(|c: char| !c.is_ascii_digit()).next())
        .and_then(|major| major.parse::<u32>().ok())
        .is_some_and(|major| major >= 5)
}

/// 出力上限をどちらの欄名で送るかを決める（純関数）。
///
/// gpt-5 以降と o 系は思考トークンを含めて上限を管理する方式へ移っており、
/// 旧欄 `max_tokens` を送ると 400 `unsupported_parameter` で拒否する
/// （2026-08-06 実機 gpt-5.6-luna / 2026-09-30 実機 gpt-6-sol）。一方で互換サーバ
/// （llama.cpp / vLLM / gpt-oss 系）には新欄 `max_completion_tokens` を知らないものが
/// あるため、全面的な置き換えはできない。`reasoning_effort` と同じくモデル名で送り分ける。
pub fn uses_max_completion_tokens(model: &str) -> bool {
    is_gpt5_or_later(model) || is_o_series(model)
}

/// canonical の発話列を写す。**ツール結果の画像は利用者の発話へ回す**（Spec 70 D1 の代替）。
///
/// `role: "tool"` の本文は文字列のまま — ツール結果の中の画像は接続先しだいで通らない
/// （P0: Gemini の互換の口は 400 `Invalid content part type: image_url`、xAI の互換の口は通る）。
///
/// **画像を運ぶ発話は、続けて並ぶツール結果の後ろへまとめて置く。** 1 つの assistant が
/// 複数のツールを呼んだ周で、`role: "tool"` の並びの途中に利用者の発話を挟まない
/// （OpenAI の規則は「`tool_calls` の後には各呼び出しへの `tool` の発話が続く」。挟んだ形は
/// 測っていない — 並びを保つ側へ倒した）。周をまたいでは追記にしかならないので、
/// 入力キャッシュの前方一致は切れない（D3）。
fn encode_messages(messages: &[ChatMessage]) -> Vec<wire::OaiMessage> {
    let mut out = Vec::with_capacity(messages.len());
    let mut carriers: Vec<wire::OaiMessage> = Vec::new();
    for message in messages {
        if message.role != Role::Tool {
            out.append(&mut carriers);
        }
        out.push(encode_message(message));
        if message.role == Role::Tool {
            carriers.extend(tool_image_message(message));
        }
    }
    out.append(&mut carriers);
    out
}

/// ツール結果の画像を運ぶ利用者の発話（Spec 70 D1 の代替）。画像が無ければ `None`。
///
/// 画像はテキストより前（利用者の添付と同じ並び）。本文はターンの層が村の言語で組んだ
/// `attachment_caption` で、**adapter は文を書かない**（`failures.md` #149）— 本文が
/// 無ければ画像だけを送る。送り手封筒は付けない（利用者の発話ではなく、コアが組んだ運び台）。
fn tool_image_message(message: &ChatMessage) -> Option<wire::OaiMessage> {
    let mut parts: Vec<wire::OaiContentPart> = message
        .attachments
        .iter()
        .filter(|a| a.kind() == AttachmentKind::Image)
        .map(|a| wire::OaiContentPart::ImageUrl {
            image_url: wire::OaiImageUrl { url: a.data_url() },
        })
        .collect();
    if parts.is_empty() {
        return None;
    }
    if let Some(caption) = message.attachment_caption.as_deref().filter(|c| !c.is_empty()) {
        parts.push(wire::OaiContentPart::Text {
            text: caption.to_owned(),
        });
    }
    Some(wire::OaiMessage {
        role: wire::OaiRole::User,
        content: Some(wire::OaiContent::Blocks(parts)),
        tool_calls: Vec::new(),
        tool_call_id: None,
    })
}

/// canonical の 1 発話を OpenAI 互換の形へ写す。
///
/// ツール往復では 3 通りに分かれる:
/// - ツール結果 → `role: "tool"` + `tool_call_id`
/// - ツールを呼んだ assistant → `tool_calls` を持ち、`content` は空なら省く
/// - それ以外 → 本文だけ
fn encode_message(message: &ChatMessage) -> wire::OaiMessage {
    let role = match message.role {
        Role::System => wire::OaiRole::System,
        Role::User => wire::OaiRole::User,
        Role::Assistant => wire::OaiRole::Assistant,
        Role::Tool => wire::OaiRole::Tool,
    };

    if message.role == Role::Tool {
        return wire::OaiMessage {
            role,
            content: Some(wire::OaiContent::Text(message.content.clone())),
            tool_calls: Vec::new(),
            tool_call_id: message.tool_call_id.clone(),
        };
    }

    // 添付画像つきの発話だけブロック列にする（Spec 23 P2）。
    // **添付が無ければ必ず素の文字列** — 常にブロック列を作ると、配列の content を
    // 知らない互換サーバで添付ゼロの発話まで落ちる。画像はテキストより前。
    // 運べない種別（動画）はここで落ちる。**正面の門は送信入口の `carries`**
    // （Spec 36 D2）で、ここは最後の砦 — 2 つが食い違わないことは
    // `adapters_match_the_carries_table` が機械で留めている。
    let parts: Vec<wire::OaiContentPart> = message
        .attachments
        .iter()
        .filter_map(|a| match a.kind() {
            AttachmentKind::Image => Some(wire::OaiContentPart::ImageUrl {
                image_url: wire::OaiImageUrl { url: a.data_url() },
            }),
            AttachmentKind::Audio => a.media_type.audio_format().map(|format| {
                wire::OaiContentPart::InputAudio {
                    input_audio: wire::OaiInputAudio {
                        data: a.data.clone(),
                        format: format.to_owned(),
                    },
                }
            }),
            AttachmentKind::Pdf => Some(wire::OaiContentPart::File {
                file: wire::OaiInputFile {
                    filename: a.file_name_or_default(),
                    file_data: a.data_url(),
                },
            }),
            AttachmentKind::Video => None,
        })
        .collect();
    let content = if parts.is_empty() {
        // 本文が空のまま送ると `content` が必須のサーバで 400 になる。省くほうが安全。
        (!message.content.is_empty()).then(|| wire::OaiContent::Text(message.content.clone()))
    } else {
        let mut parts = parts;
        if !message.content.is_empty() {
            parts.push(wire::OaiContentPart::Text {
                text: message.content.clone(),
            });
        }
        Some(wire::OaiContent::Blocks(parts))
    };

    wire::OaiMessage {
        role,
        content,
        tool_calls: message
            .tool_calls
            .iter()
            .map(|call| wire::OaiRequestToolCall {
                id: call.id.clone(),
                kind: wire::OaiToolKind::Function,
                function: wire::OaiRequestFunctionCall {
                    name: call.name.clone(),
                    // 受け取ったときと同じ「JSON 文字列」へ戻す。
                    arguments: serde_json::to_string(&call.args).unwrap_or_else(|_| "{}".into()),
                },
                // Gemini の思考署名など。受けた値をそのまま返す（欠くと 400）。
                extra_content: call.extra.clone(),
            })
            .collect(),
        tool_call_id: None,
    }
}

/// `reasoning_effort` を送るかどうかと、その値を決める（純関数）。
///
/// 推論制御を持つモデルにだけ送る。他モデルへ送るとキーを解釈できず 400 になる。
/// canonical の 5 段階のうちプロバイダが受け付けない値は、ここで丸める。
///
/// 推論モデルに対して明示しない場合、プロバイダ側の既定（常時深い思考）が適用され、
/// 思考が出力予算を食い潰して空応答になることがある。既定を持つのは adapter の責務。
///
/// `sends_function_tools` は**この周で `tools` を実際に送るか**。gpt-5 系は
/// `/v1/chat/completions` で「function tools と思考の併用」を拒否するため、
/// その周だけ `none` で固定する（下の分岐を参照）。
pub fn reasoning_effort(
    model: &str,
    effort: Option<Effort>,
    sends_function_tools: bool,
) -> Option<&'static str> {
    // gpt-5 系は `/v1/chat/completions` で function tools と思考を併用できず、
    // 400 `Function tools with reasoning_effort are not supported` を返す
    // （2026-08-06 実機 gpt-5.6-luna）。**キーを省いても回避できない** —
    // 省くとサーバ側の既定の思考が効き、同じ 400 になる。エラー本文が挙げる
    // 2 つの逃げ道（`/v1/responses` へ移る / `none` を明示する）のうち後者を採る。
    // 前者は Chat Completions とは別 API で、ワイヤを丸ごともう 1 本持つことになる。
    //
    // **ツールを送らない周では触らない。** 制約は併用に掛かっており思考自体では
    // ないので、一律に止めるとツールを持たない個体の思考まで殺す。
    //
    // gpt-6 系も同じ扱いにする。**ただし gpt-6 でこの 400 を見たことは無い** —
    // 2026-09-30 の実機は `max_tokens` の 400 で先に止まった（400 は 1 つずつしか
    // 教えない）。同じ世代の推論モデルとして同じ制約だと推定している。
    if is_gpt5_or_later(model) {
        return sends_function_tools.then_some("none");
    }

    let is_grok_reasoning = model.starts_with("grok-4.3") || model.starts_with("grok-4.5");

    if !is_grok_reasoning && !is_o_series(model) {
        return None;
    }

    Some(match effort {
        // 未指定時の既定。grok-4.3 のみ `none`（思考の完全停止）を許す。
        None => {
            if model.starts_with("grok-4.3") {
                "none"
            } else {
                "low"
            }
        }
        Some(Effort::Low) => "low",
        Some(Effort::Medium) => "medium",
        // xhigh / max を受け付けないプロバイダ向けに high へ丸める。
        Some(Effort::High) | Some(Effort::XHigh) | Some(Effort::Max) => "high",
    })
}

/// OpenAI 互換 wire → canonical。
///
/// `tool_calls[].function.arguments` は **JSON 文字列**なので、ここで 1 回だけ parse して
/// 以後はオブジェクトとして運ぶ。二重エンコードと未パースの取り違えを境界で断つ。
/// 壊れた arguments は **raw を保持した** [`LlmError::Parse`] にする（再生成の燃料）。
pub fn decode(resp: wire::OaiResponse) -> Result<ChatResponse, LlmError> {
    let usage = resp
        .usage
        .as_ref()
        .map(|u| Usage {
            prompt: u.prompt_tokens,
            completion: u.completion_tokens,
            cache_read: u
                .prompt_tokens_details
                .as_ref()
                .map_or(0, |d| d.cached_tokens),
            // **`/chat/completions` の口では未測定**（Spec 40 D2）。Responses の口では
            // 2026-08-11 に 4,411 を実測しているが、こちらは撃っていない。
            cache_write: u
                .prompt_tokens_details
                .as_ref()
                .map_or(0, |d| d.cache_write_tokens),
            // TTL 別の内訳は OpenAI 形に無い。
            cache_write_1h: 0,
            // 思考の**本文**はこの口に来ないが、**数**は来ることがある
            // （推論モデルが completion_tokens_details で返す）。Spec 32 D4 の
            // 「数えて結果を書く」はここ。欄が無い互換サーバでは 0 に落ちる。
            reasoning: u
                .completion_tokens_details
                .as_ref()
                .map_or(0, |d| d.reasoning_tokens),
        })
        .unwrap_or_default();

    let Some(choice) = resp.choices.into_iter().next() else {
        return Ok(ChatResponse {
            text: None,
            tool_calls: Vec::new(),
            finish: Finish::Other,
            usage,
            // このプロバイダは接地を代行しない。
            grounding: Grounding::default(),
            reasoning_summary: Vec::new(),
            replay: None,
        });
    };

    let finish = match choice.finish_reason.as_deref() {
        Some("stop") => Finish::Stop,
        Some("tool_calls") => Finish::ToolUse,
        Some("length") => Finish::Length,
        _ => Finish::Other,
    };

    let mut tool_calls = Vec::with_capacity(choice.message.tool_calls.len());
    for call in choice.message.tool_calls {
        let raw = call.function.arguments;
        let args: Value = serde_json::from_str(&raw).map_err(|source| LlmError::Parse {
            source,
            raw: raw.clone(),
        })?;
        tool_calls.push(ToolCall {
            id: call.id.unwrap_or_default(),
            name: call.function.name.unwrap_or_default(),
            args,
            extra: call.extra_content,
        });
    }

    Ok(ChatResponse {
        text: choice.message.content,
        tool_calls,
        finish,
        usage,
        // このプロバイダは接地を代行しない。
        grounding: Grounding::default(),
        reasoning_summary: Vec::new(),
        replay: None,
    })
}

/// 空応答の防御（純関数）。
///
/// **本文が空 かつ tool_calls が空 かつ `finish == Length`** のときだけ
/// [`LlmError::OutputTruncated`] にする。出力予算を使い切って何も成立しなかった
/// 状態で、原因は 2 通りある — 推論モデルが思考で使い切った場合と、生成物
/// （長い本文・大きなツール引数）が上限で切れた場合。**どちらも同じ入力では
/// 同じ所で切れる**ので、再試行には乗せず理由を返す（`is_transient` が偽）。
///
/// 以前は [`LlmError::EmptyResponse`] へ畳んで一過性としていたが、実機で
/// 2 回連続の同一失敗を観測して改めた（2026-07-31。failures.md #40）。
/// `limit` を載せるのは、利用者の次の一手が「いくつまで上げるか」だから —
/// 現在値が分からないと上げ幅を決められない。
///
/// `Length` 以外の空応答はここでは弾かない。通常の空応答は再送しても同じ結果になるため、
/// 呼び出し側へそのまま返して原因を見せるほうが正しい。
pub fn reject_empty_reasoning(resp: ChatResponse, limit: u32) -> Result<ChatResponse, LlmError> {
    let text_empty = resp.text.as_deref().is_none_or(|t| t.trim().is_empty());
    if text_empty && resp.tool_calls.is_empty() && resp.finish == Finish::Length {
        // **払ったトークンをここで 1 行残し、`Err` にも載せて返す**（#103）。
        //
        // 以前は `limit` だけの `Err` を返しており、`turn.rs` の
        // `backend.chat(...).await?` で即座に伝播して**加算（`tokens +=` /
        // 予約の清算）に 1 つも到達しなかった** — 課金は起きているのにカードの
        // 累計にも予算の消費にも `turn:` 行にも出ず、この 1 行だけが痕跡だった。
        // 今は `turn.rs` の飛行中台帳が `LlmError::usage()` を読んで**成功と同じ
        // 経路で**清算する。この行は「1 呼び出しの計器」として残す — `turn:` 行は
        // ターンの合計なので、どの呼び出しが切れたか（`limit` と対で）はここでしか読めない。
        crate::note!(
            "truncated: limit={} prompt={} cached={} completion={} reasoning={}",
            limit,
            resp.usage.prompt,
            resp.usage.cache_read,
            resp.usage.completion,
            resp.usage.reasoning,
        );
        return Err(LlmError::OutputTruncated {
            limit,
            usage: resp.usage,
        });
    }
    Ok(resp)
}

/// tools を送れないサーバ向けに、「スキーマに従う JSON だけを出せ」と指示する system 本文。
fn json_instruction(schema: &Value) -> String {
    format!(
        "重要: このサーバはツール呼び出し (function calling) に対応していません。\
         応答は次の JSON Schema に厳密に従う JSON オブジェクトを **1つだけ** 出力し、\
         前置き・説明・コードフェンスのラベル等、余計なテキストを一切含めないでください。\n\
         JSON Schema:\n{}",
        serde_json::to_string(schema).unwrap_or_default()
    )
}

/// エラー本文から再試行の材料を取り出す（Spec 52 D1。純関数）。
///
/// OpenAI 系の封筒 `{"error": {"code": …, "type": …, "message": …}}`。**分類の表にある語を先に**
/// （[`super::retry::is_classified_code`]）、どちらも表に無ければ **`code` を優先し、無ければ `type`**。
/// 課金切れは `type: insufficient_quota` + `code: credit_balance_exhausted` で返ることがあり
/// （2026-09-24 の gpt-6-sol の実物）、code だけを見ると表に当たらず 429 の既定の rate_limit で
/// 再送していた（Spec 77 N8）。`context_length_exceeded` は `code` に出る。
/// Responses の 4 本（OpenAI / xAI / Meta / Perplexity）も同じ封筒なので共有する。
/// 本文に待ち時間は無い（OpenAI 系は `Retry-After` ヘッダ側）。JSON でなければ空。
pub fn error_signal(body: &str) -> super::retry::ErrorSignal {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
        return super::retry::ErrorSignal::default();
    };
    let error = &value["error"];
    let fields: Vec<&str> = ["code", "type"]
        .iter()
        .filter_map(|key| error[*key].as_str())
        .filter(|s| !s.is_empty())
        .collect();
    let code = fields
        .iter()
        .find(|field| super::retry::is_classified_code(field))
        .or_else(|| fields.first())
        .map(|field| (*field).to_owned());
    super::retry::ErrorSignal {
        code,
        retry_after: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::canonical::{ChatMessage, ToolSpec};
    use serde_json::json;

    fn tool() -> ToolSpec {
        ToolSpec {
            name: "emit_plan".into(),
            description: "計画を出力する".into(),
            parameters: json!({ "type": "object", "properties": { "steps": { "type": "array" } } }),
        }
    }

    fn req_with_tool(choice: ToolChoice) -> ChatRequest {
        ChatRequest {
            model: "gpt-4o".into(),
            messages: vec![ChatMessage::user("計画して")],
            tools: vec![tool()],
            tool_choice: choice,
            temperature: None,
            max_tokens: 512,
            effort: None,
            cacheable_prefix_len: 0,
        }
    }

    /// ツール定義を残したまま使用だけを禁じる形（まとめ呼び出しのワイヤ契約）。
    /// 欠落（= 既定 auto）に写すと「定義は見せるが使わせない」が表現できない。
    #[test]
    fn encode_sends_explicit_none_with_tools_kept() {
        let wire = encode(&req_with_tool(ToolChoice::None), true);
        let json = serde_json::to_value(&wire).unwrap();

        assert_eq!(json["tool_choice"], "none");
        assert_eq!(json["tools"][0]["function"]["name"], "emit_plan", "定義は残ること");
    }

    #[test]
    fn encode_forces_specific_tool() {
        let wire = encode(&req_with_tool(ToolChoice::Specific("emit_plan".into())), true);
        let json = serde_json::to_value(&wire).unwrap();

        assert_eq!(json["tool_choice"]["type"], "function");
        assert_eq!(json["tool_choice"]["function"]["name"], "emit_plan");
        assert_eq!(json["tools"][0]["function"]["name"], "emit_plan");
    }

    #[test]
    fn encode_falls_back_to_prompt_instruction_without_tool_support() {
        let wire = encode(&req_with_tool(ToolChoice::Specific("emit_plan".into())), false);

        assert!(wire.tools.is_empty(), "tools は送らない");
        assert!(wire.tool_choice.is_none());
        let last = wire.messages.last().expect("指示文が積まれること");
        assert_eq!(last.role, wire::OaiRole::System);
        assert!(
            last.content
                .as_ref()
                .and_then(wire::OaiContent::as_text)
                .unwrap_or_default()
                .contains("JSON Schema")
        );
    }

    /// **添付なしのエンコード結果はバイト等価**（Spec 23 P2 の凍結）。
    ///
    /// `content` を enum にしても、添付が無い発話は今日までの素の文字列と
    /// 1 バイトも変わらないこと。「常に Blocks を作る」実装への退行は
    /// ここで落ちる（配列の content を知らない互換サーバを守る）。
    #[test]
    fn encoding_without_attachments_matches_the_golden_bytes() {
        let req = ChatRequest::plain("gpt-4o", vec![ChatMessage::user("こんにちは")], 256);
        assert_eq!(
            serde_json::to_string(&encode(&req, true)).unwrap(),
            r#"{"model":"gpt-4o","messages":[{"role":"user","content":"こんにちは"}],"max_tokens":256}"#
        );
    }

    /// 添付つきはブロック列になり、画像が先・テキストが後（Spec 23 P2）。
    #[test]
    fn attachments_become_a_data_url_block_before_text() {
        use crate::llm::canonical::{PromptAttachment, PromptMediaType};
        let req = ChatRequest::plain(
            "gpt-4o",
            vec![ChatMessage::user_with_attachments(
                "何が見える？",
                vec![PromptAttachment::new(PromptMediaType::Webp, "QUJD")],
            )],
            256,
        );
        let json = serde_json::to_value(encode(&req, true)).unwrap();
        assert_eq!(
            json["messages"][0]["content"],
            serde_json::json!([
                {"type":"image_url","image_url":{"url":"data:image/webp;base64,QUJD"}},
                {"type":"text","text":"何が見える？"}
            ])
        );
    }

    /// ツール往復の形。`arguments` は**受け取ったときと同じ JSON 文字列**へ戻す。
    ///
    /// オブジェクトのまま送り返すと、サーバによっては黙って無視されるか 400 になる。
    #[test]
    fn tool_round_trip_restores_arguments_as_a_json_string() {
        let calls = vec![ToolCall {
            id: "call_1".into(),
            name: "remember".into(),
            args: serde_json::json!({ "note": "覚えること" }),
            extra: None,
        }];

        let req = ChatRequest {
            messages: vec![
                ChatMessage::user("覚えておいて"),
                ChatMessage::assistant_tool_calls("", calls),
                ChatMessage::tool_result("call_1", "remember", "書き留めました。"),
            ],
            ..req_with_tool(ToolChoice::Auto)
        };

        let json = serde_json::to_value(encode(&req, true)).unwrap();
        let messages = json["messages"].as_array().unwrap();

        // 呼び出しを積んだ assistant。本文が空なら content ごと省く。
        assert_eq!(messages[1]["role"], "assistant");
        assert!(messages[1].get("content").is_none());
        assert_eq!(messages[1]["tool_calls"][0]["id"], "call_1");
        assert_eq!(messages[1]["tool_calls"][0]["type"], "function");
        assert_eq!(
            messages[1]["tool_calls"][0]["function"]["arguments"],
            r#"{"note":"覚えること"}"#,
            "arguments は JSON 文字列へ戻す"
        );

        // 結果は role: "tool" + tool_call_id。
        assert_eq!(messages[2]["role"], "tool");
        assert_eq!(messages[2]["tool_call_id"], "call_1");
        assert_eq!(messages[2]["content"], "書き留めました。");
    }

    /// Gemini (OpenAI 互換) の思考署名がツール往復で保存されること。
    ///
    /// Gemini 3 系はツール呼び出しごとに `extra_content.google.thought_signature` を返し、
    /// 履歴として assistant の tool_calls を再送するとき、**同じ位置に同じ値**を
    /// 返すことを要求する。欠くと 400 INVALID_ARGUMENT
    /// (`Function call is missing a thought_signature`) で、ツールを 1 回でも
    /// 呼んだ会話の 2 周目が必ず落ちる。実機のジェミー (remember 呼び出し直後) で表面化。
    /// 一次資料: https://ai.google.dev/gemini-api/docs/thought-signatures
    #[test]
    fn gemini_thought_signature_round_trips_through_tool_calls() {
        let raw = r#"{
            "choices": [{
                "message": {
                    "tool_calls": [{
                        "id": "function-call-587",
                        "type": "function",
                        "extra_content": { "google": { "thought_signature": "CvcQAdHN2g==" } },
                        "function": { "name": "remember", "arguments": "{\"note\":\"呼称ルール\"}" }
                    }]
                },
                "finish_reason": "tool_calls"
            }]
        }"#;
        let resp = decode(serde_json::from_str(raw).unwrap()).unwrap();

        // オーケストレーターと同じ経路: 受けた呼び出しをそのまま履歴へ積んで再送する。
        let req = ChatRequest {
            messages: vec![
                ChatMessage::user("覚えておいて"),
                ChatMessage::assistant_tool_calls("", resp.tool_calls.clone()),
                ChatMessage::tool_result("function-call-587", "remember", "書き留めました。"),
            ],
            ..req_with_tool(ToolChoice::Auto)
        };
        let json = serde_json::to_value(encode(&req, true)).unwrap();

        assert_eq!(
            json["messages"][1]["tool_calls"][0]["extra_content"]["google"]["thought_signature"],
            "CvcQAdHN2g==",
            "署名は受け取った位置と同じ位置へそのまま戻す"
        );
    }

    /// 署名を返さないサーバ (OpenAI / Grok / ローカル互換) では `extra_content` を送らないこと。
    ///
    /// 無い所へ null や空オブジェクトを送ると、未知キーに厳格なサーバで壊れる。
    #[test]
    fn extra_content_is_omitted_when_the_server_did_not_send_one() {
        let calls = vec![ToolCall {
            id: "call_1".into(),
            name: "remember".into(),
            args: serde_json::json!({ "note": "覚えること" }),
            extra: None,
        }];
        let req = ChatRequest {
            messages: vec![ChatMessage::assistant_tool_calls("", calls)],
            ..req_with_tool(ToolChoice::Auto)
        };
        let json = serde_json::to_value(encode(&req, true)).unwrap();

        assert!(
            json["messages"][0]["tool_calls"][0].get("extra_content").is_none(),
            "署名の無い呼び出しに extra_content キーを生やさない"
        );
    }

    /// gpt-5 以降には `max_completion_tokens`、それ以外には `max_tokens` を送る。
    ///
    /// 旧欄は gpt-5 系 / o 系が 400 (`unsupported_parameter`) で拒否し、
    /// 新欄は知らない互換サーバがあるので、ワイヤには**常に片方だけ**現れる。
    #[test]
    fn token_limit_field_splits_by_model_family() {
        let mut req = req_with_tool(ToolChoice::Auto);
        req.model = "gpt-5.6-luna".into();
        let json = serde_json::to_value(encode(&req, true)).unwrap();
        assert_eq!(json["max_completion_tokens"], 512);
        assert!(json.get("max_tokens").is_none(), "旧欄を送ると 400 unsupported_parameter");

        req.model = "gpt-oss-120b".into();
        let json = serde_json::to_value(encode(&req, true)).unwrap();
        assert_eq!(json["max_tokens"], 512);
        assert!(json.get("max_completion_tokens").is_none(), "新欄を知らない互換サーバが落ちる");
    }

    #[test]
    fn uses_max_completion_tokens_targets_only_openai_new_families() {
        assert!(uses_max_completion_tokens("gpt-5.6-terra"));
        assert!(uses_max_completion_tokens("gpt-5.6-luna"));
        // 2026-09-30 実機: 接頭辞 `gpt-5` の判定から漏れて `max_tokens` で 400。
        assert!(uses_max_completion_tokens("gpt-6-sol"));
        assert!(uses_max_completion_tokens("gpt-6.1"));
        assert!(uses_max_completion_tokens("o3-mini"));
        assert!(!uses_max_completion_tokens("gpt-4o"));
        assert!(!uses_max_completion_tokens("gpt-4.1"));
        assert!(!uses_max_completion_tokens("grok-4.3"));
        assert!(!uses_max_completion_tokens("gpt-oss-120b"));
        assert!(!uses_max_completion_tokens("gemini-3.5-flash-lite"));
    }

    /// 思考の**本文**は `/chat/completions` に来ないが、**数**は来ることがある
    /// （推論モデルが `completion_tokens_details` で返す）。Spec 32 D4 の
    /// 「OpenAI 互換は 0 が正しい」は**内訳欄を持たない応答に限った話**で、
    /// 欄が来たら読む。
    #[test]
    fn reasoning_tokens_are_read_when_the_breakdown_is_present() {
        let raw = r#"{
            "choices": [{"message": {"role": "assistant", "content": "はい"}, "finish_reason": "stop"}],
            "usage": {
                "prompt_tokens": 100,
                "completion_tokens": 250,
                "completion_tokens_details": {"reasoning_tokens": 240}
            }
        }"#;
        let decoded = decode(serde_json::from_str::<wire::OaiResponse>(raw).unwrap()).unwrap();

        assert_eq!(decoded.usage.reasoning, 240);
        // 内数。外数で実装すると 590 になる。
        assert_eq!(decoded.usage.total(), 350);
    }

    /// 内訳欄を持たない互換サーバ（llama.cpp / vLLM ほか）では 0 に落ちる。
    /// **欄が無いことは失敗ではない。**
    #[test]
    fn a_compat_server_without_the_breakdown_reads_as_zero_reasoning() {
        let raw = r#"{
            "choices": [{"message": {"role": "assistant", "content": "はい"}, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": 100, "completion_tokens": 250}
        }"#;
        let decoded = decode(serde_json::from_str::<wire::OaiResponse>(raw).unwrap()).unwrap();

        assert_eq!(decoded.usage.reasoning, 0);
        assert_eq!(decoded.usage.completion, 250);
    }

    #[test]
    fn reasoning_effort_targets_only_reasoning_models() {
        assert_eq!(reasoning_effort("gpt-4o", Some(Effort::High), true), None);
        assert_eq!(reasoning_effort("gpt-oss-120b", Some(Effort::High), true), None);
        // gpt-6 系は gpt-5 系と同じ扱い（ツールを送る周だけ none・送らない周は触らない）。
        assert_eq!(reasoning_effort("gpt-6-sol", Some(Effort::High), true), Some("none"));
        assert_eq!(reasoning_effort("gpt-6-sol", Some(Effort::High), false), None);
        assert_eq!(reasoning_effort("grok-4.3-mini", None, true), Some("none"));
        assert_eq!(reasoning_effort("grok-4.5", None, true), Some("low"));
        // 未対応の段階は high へ丸める。
        assert_eq!(reasoning_effort("grok-4.5", Some(Effort::Max), true), Some("high"));
    }

    /// gpt-5 系へツール定義を送る周では `reasoning_effort: "none"` を**明示する**。
    ///
    /// 省略すると**サーバ側の既定**が効き、`/v1/chat/completions` は
    /// 「function tools と思考は併用できない」として 400 を返す
    /// （2026-08-06 実機 gpt-5.6-luna）。**送っていないから安全、にはならない。**
    #[test]
    fn gpt5_with_function_tools_must_pin_reasoning_effort_to_none() {
        let mut req = req_with_tool(ToolChoice::Auto);
        req.model = "gpt-5.6-luna".into();
        req.effort = Some(Effort::High);
        let json = serde_json::to_value(encode(&req, true)).unwrap();

        assert_eq!(json["tools"][0]["function"]["name"], "emit_plan");
        assert_eq!(
            json["reasoning_effort"], "none",
            "利用者が段階を選んでいても、ツールを送る周では none で固定するしかない"
        );
    }

    /// ツール定義を送らない周では触らない（サーバ既定の思考をそのまま使う）。
    ///
    /// 制約は「function tools との併用」に掛かっており、思考そのものではない。
    /// 一律に `none` を送ると、ツールを持たない個体の思考まで止めてしまう。
    #[test]
    fn gpt5_without_function_tools_keeps_the_server_default() {
        let mut req = req_with_tool(ToolChoice::Auto);
        req.model = "gpt-5.6-luna".into();
        req.tools.clear();
        let json = serde_json::to_value(encode(&req, true)).unwrap();

        assert!(json.get("tools").is_none());
        assert!(json.get("reasoning_effort").is_none(), "触らない");
    }

    /// **受け皿が配線されていることを、実機の前に確かめる**（Spec 40 P1）。
    ///
    /// この村の decode は**未知の欄を黙って落とす**（`deny_unknown_fields` を
    /// 1 箇所も使っていない）。だから実機で `cache_write=0` を見たとき、
    /// **「相手が返していない」と「こちらが読んでいない」は区別が付かない**。
    /// **このテストが後者を消す。**
    ///
    /// **`/chat/completions` の口で値が返るかは未測定** — Responses の口では
    /// 2026-08-11 に 4,411 を実測している（Spec 34 P0a）。ここで固定しているのは配線だけ。
    #[test]
    fn decode_reads_the_openai_cache_write_receptacle_when_present() {
        let raw = r#"{
            "choices": [{ "message": { "content": "ok" }, "finish_reason": "stop" }],
            "usage": { "prompt_tokens": 100, "completion_tokens": 5,
                       "prompt_tokens_details": { "cached_tokens": 8,
                                                  "cache_write_tokens": 40 } }
        }"#;
        let resp = decode(serde_json::from_str(raw).unwrap()).unwrap();

        assert_eq!(resp.usage.cache_write, 40, "欄が返れば読める");
        assert_eq!(resp.usage.cache_read, 8);
        // OpenAI 形は cached を prompt の内数として返すので、prompt は素のまま。
        assert_eq!(resp.usage.prompt, 100);
        assert_eq!(resp.usage.cache_write_1h, 0, "TTL 別の内訳は無い");
    }

    /// 欄が無い応答では 0（既存の互換サーバが壊れない）。
    ///
    /// **この 1 本だけでは配線を守れない** — 実装が死んでいても緑になる。
    /// 上の「返れば読める」と**対で**意味を持つ。
    #[test]
    fn decode_defaults_the_cache_write_receptacle_to_zero() {
        let raw = r#"{
            "choices": [{ "message": { "content": "ok" }, "finish_reason": "stop" }],
            "usage": { "prompt_tokens": 100, "completion_tokens": 5 }
        }"#;
        let resp = decode(serde_json::from_str(raw).unwrap()).unwrap();
        assert_eq!(resp.usage.cache_write, 0);
        assert_eq!(resp.usage.prompt, 100);
    }

    #[test]
    fn decode_parses_arguments_string_exactly_once() {
        let raw = r#"{
            "choices": [{
                "message": {
                    "tool_calls": [{
                        "id": "call_1",
                        "function": { "name": "emit_plan", "arguments": "{\"steps\":[\"a\"]}" }
                    }]
                },
                "finish_reason": "tool_calls"
            }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 5,
                       "prompt_tokens_details": { "cached_tokens": 8 } }
        }"#;
        let resp = decode(serde_json::from_str(raw).unwrap()).unwrap();

        assert_eq!(resp.finish, Finish::ToolUse);
        assert_eq!(resp.tool_calls.len(), 1);
        // 文字列ではなくオブジェクトとして運ばれている。
        assert_eq!(resp.tool_calls[0].args, json!({ "steps": ["a"] }));
        assert_eq!(resp.usage.cache_read, 8);
        assert_eq!(resp.usage.total(), 15);
    }

    #[test]
    fn decode_preserves_raw_on_broken_arguments() {
        let raw = r#"{"choices":[{"message":{"tool_calls":[
            {"function":{"name":"emit_plan","arguments":"{\"steps\": "}}]}}]}"#;
        let err = decode(serde_json::from_str(raw).unwrap()).unwrap_err();

        assert_eq!(err.raw_output(), Some(r#"{"steps": "#));
    }

    #[test]
    fn empty_reasoning_response_is_rejected_only_on_length() {
        let paid = Usage {
            prompt: 100,
            completion: 4_096,
            cache_read: 0,
            cache_write: 0,
            cache_write_1h: 0,
            reasoning: 4_096,
        };
        let base = ChatResponse {
            text: Some("  ".into()),
            tool_calls: Vec::new(),
            finish: Finish::Length,
            usage: paid,
            grounding: Grounding::default(),
            reasoning_summary: Vec::new(),
            replay: None,
        };
        let err = reject_empty_reasoning(base.clone(), 4_096).unwrap_err();
        // 一過性にしない — 上限は入力に対して決定的で、再送すれば同じ所で切れる。
        assert!(!err.is_transient(), "再試行に乗せないこと");
        assert_eq!(err.code(), "LLM_OUTPUT_TRUNCATED");
        // 次の一手が「いくつまで上げるか」なので、現在値を文言に載せる。
        assert!(err.to_string().contains("4096"), "{err}");
        // 払った量は `Err` に乗って呼び出し側へ届く（#103 — 捨てると計上できない）。
        assert_eq!(err.usage(), Some(&paid), "切れた応答の usage を運ぶこと");

        let normal_empty = ChatResponse {
            finish: Finish::Stop,
            ..base
        };
        assert!(reject_empty_reasoning(normal_empty, 4_096).is_ok());
    }

    #[test]
    fn error_signal_prefers_code_over_type_and_tolerates_junk() {
        let s = error_signal(
            r#"{"error":{"message":"quota","type":"insufficient_quota","code":"insufficient_quota"}}"#,
        );
        assert_eq!(s.code.as_deref(), Some("insufficient_quota"));
        assert_eq!(s.retry_after, None);
        let typed = error_signal(r#"{"error":{"type":"server_error","code":null}}"#);
        assert_eq!(typed.code.as_deref(), Some("server_error"), "code が無ければ type");
        assert_eq!(error_signal("not json").code, None);
        assert_eq!(error_signal(r#"{"error":{"code":""}}"#).code, None, "空文字は無し");
    }

    #[test]
    fn billing_is_found_in_type_when_the_code_is_not_in_the_table() {
        // 2026-09-24 の実物（gpt-6-sol・fuseforks.log）。code は分類の表に無い語で、
        // 課金切れであることは type にだけ書いてある（Spec 77 N8）。code だけを見ると
        // 429 の既定 = rate_limit に落ち、回復しない要求を 2 回再送していた。
        let body = r#"{
  "error": {
    "message": "You have no credits remaining. Add credits to continue using the API at https://platform.openai.com/settings/organization/billing/.",
    "type": "insufficient_quota",
    "param": null,
    "code": "credit_balance_exhausted"
  }
}"#;
        let s = error_signal(body);
        assert_eq!(
            crate::llm::retry::classify(429, s.code.as_deref()),
            crate::llm::retry::RetryClass::Billing,
            "code が表に無くても、type が表にあればそちらで分類する",
        );
    }

    fn camera_call(id: &str) -> ToolCall {
        ToolCall {
            id: id.into(),
            name: "camera".into(),
            args: json!({}),
            extra: None,
        }
    }

    /// 画像つきのツール結果（Spec 70）。`caption` が `None` なら代替の本文を持たない。
    fn image_result(id: &str, caption: Option<&str>) -> ChatMessage {
        use crate::llm::canonical::{PromptAttachment, PromptMediaType};
        let mut result = ChatMessage::tool_result(id, "camera", r#"{"width":8}"#);
        result.attachments = vec![PromptAttachment::new(PromptMediaType::Jpeg, "SU1H")];
        result.attachment_caption = caption.map(str::to_owned);
        result
    }

    /// `role: "tool"` は本文だけ、画像は直後の利用者の発話へ（Spec 70 D1 の代替）。
    /// **同じ周のツール結果の並びは途切れさせない** — 画像の発話は並びの後ろへ。
    #[test]
    fn tool_images_ride_on_a_user_message_after_the_tool_results() {
        let req = ChatRequest {
            messages: vec![
                ChatMessage::user("撮って"),
                ChatMessage::assistant_tool_calls("", vec![camera_call("a"), camera_call("b")]),
                image_result("a", Some("（camera の結果の画像 1 枚）")),
                ChatMessage::tool_result("b", "camera", "撮れませんでした"),
            ],
            ..req_with_tool(ToolChoice::Auto)
        };
        let json = serde_json::to_value(encode(&req, true)).unwrap();
        let messages = json["messages"].as_array().unwrap();
        let roles: Vec<&str> = messages.iter().map(|m| m["role"].as_str().unwrap()).collect();
        assert_eq!(roles, ["user", "assistant", "tool", "tool", "user"]);
        assert_eq!(messages[2]["content"], r#"{"width":8}"#, "tool の本文は文字列のまま");
        assert_eq!(
            messages[4]["content"],
            json!([
                {"type":"image_url","image_url":{"url":"data:image/jpeg;base64,SU1H"}},
                {"type":"text","text":"（camera の結果の画像 1 枚）"},
            ])
        );
    }

    /// 画像の発話は、ツール結果の並びが終わったところで出る（次の assistant より前）。
    #[test]
    fn a_carrier_is_flushed_before_the_next_turn_of_the_model() {
        let req = ChatRequest {
            messages: vec![
                ChatMessage::user("撮って"),
                ChatMessage::assistant_tool_calls("", vec![camera_call("a")]),
                image_result("a", Some("（camera の結果の画像 1 枚）")),
                ChatMessage::assistant("緑と赤です"),
            ],
            ..req_with_tool(ToolChoice::Auto)
        };
        let json = serde_json::to_value(encode(&req, true)).unwrap();
        let roles: Vec<&str> = json["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["role"].as_str().unwrap())
            .collect();
        assert_eq!(roles, ["user", "assistant", "tool", "user", "assistant"]);
    }

    /// 代替の本文が無ければ画像だけを送る（adapter は文を書かない — `failures.md` #149）。
    #[test]
    fn a_carrier_without_a_caption_sends_only_the_image() {
        let req = ChatRequest {
            messages: vec![
                ChatMessage::user("撮って"),
                ChatMessage::assistant_tool_calls("", vec![camera_call("a")]),
                image_result("a", None),
            ],
            ..req_with_tool(ToolChoice::Auto)
        };
        let json = serde_json::to_value(encode(&req, true)).unwrap();
        assert_eq!(
            json["messages"][3]["content"],
            json!([{"type":"image_url","image_url":{"url":"data:image/jpeg;base64,SU1H"}}])
        );
    }

    /// 画像の無いツール結果では発話を足さない（Spec 70 の前と同じ並び）。
    #[test]
    fn a_tool_result_without_images_adds_no_message() {
        let req = ChatRequest {
            messages: vec![
                ChatMessage::user("撮って"),
                ChatMessage::assistant_tool_calls("", vec![camera_call("a")]),
                ChatMessage::tool_result("a", "camera", r#"{"width":8}"#),
            ],
            ..req_with_tool(ToolChoice::Auto)
        };
        let json = serde_json::to_value(encode(&req, true)).unwrap();
        assert_eq!(json["messages"].as_array().unwrap().len(), 3);
    }
}
