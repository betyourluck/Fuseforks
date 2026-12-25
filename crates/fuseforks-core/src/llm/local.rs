//! この端末へ取ったローカルのモデル（Spec 86・`data_contract.yaml` の `local_llm_contract`）。
//!
//! # 形
//!
//! モデルは端末の棚にある GGUF で、推論はホストが子プロセスで起こした llama.cpp の `llama-server` が担う。
//! ワイヤは今の OpenAI 互換（[`Provider::OpenAiCompat`]）のまま — **新しいのは URL と鍵の引き方だけ**。
//!
//! サーバーは起こすたびにポートと鍵が変わるので、テンプレートから組んだ時点で URL を決められない。
//! そこで [`LocalLlmBackend`] は**呼び出しのたびに** [`LocalModelHost::endpoint`] で URL と鍵を引き、その値で組んだ
//! [`HttpLlmBackend`] へ委ねる（`local_llm_contract` 2 — 差し込む口はここ 1 箇所。接続テストも同じ口を通る）。
//!
//! # コアが知らないこと
//!
//! サーバーを起こす・止める・ポートを選ぶ・鍵を作る・モデルのファイルの場所は**ホストの仕事**で、コアは
//! [`LocalModelHost`] の向こう側を知らない。GUI なしの起動（`fuseforks-cli`）は実装を渡さないので、
//! ローカルのテンプレートは [`LocalModelReason::NotRunning`] で止まる（起動前検査が先に拒む — 契約 16）。
//!
//! # 文は書かない
//!
//! 使えないときの理由は閉じた値 [`LocalModelReason`] で運び、**文にするのは画面**（`ErrorPayload.localModel` →
//! `formatError`。契約 14・`failures.md` #149）。[`LlmError::LocalModel`] の `detail` は診断用の原文
//! （ホストが見た事実。鍵と URL は入れない）。

use std::any::Any;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use super::canonical::{ChatRequest, ChatResponse};
use super::client::{HttpLlmBackend, LlmConfig, Provider};
use super::{LlmBackend, LlmError};
use crate::model::{CredentialSource, LocalModelRef, ModelTemplate};
use crate::secret::SecretStore;

/// ローカルのモデルを使えない理由（`local_llm_contract` 14）。**閉じた値** — 画面はこの値で文を選ぶ。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalModelReason {
    /// サーバーが動いていない（この起動ではサーバーを起こせない — GUI なしの起動など）。
    NotRunning,
    /// サーバーを起こしたが、`/health` が 200 を返す前に終わった・待ちの上限を超えた。
    StartFailed,
    /// 推論サーバーの実行ファイルがこの端末に無い（まだ取得していない）。
    MissingRuntime,
    /// テンプレートが指すモデルのファイルがこの端末に無い（別の端末から移した村など）。
    MissingModel,
    /// サーバーが必要とするシステムのライブラリが無い（Linux の `libgomp.so.1` など — P0 実測）。
    MissingLibrary,
}

impl LocalModelReason {
    /// 計器とエラーの原文に書く綴り（serde と同じ）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotRunning => "not_running",
            Self::StartFailed => "start_failed",
            Self::MissingRuntime => "missing_runtime",
            Self::MissingModel => "missing_model",
            Self::MissingLibrary => "missing_library",
        }
    }
}

/// 起こしたサーバーへの入口。**メモリの表にだけ住む**（ディスク・テンプレート・資格情報ストアに書かない — 契約 10）。
#[derive(Clone, PartialEq, Eq)]
pub struct LocalEndpoint {
    /// `http://127.0.0.1:<port>/v1`（末尾のスラッシュなし）。
    pub base_url: String,
    /// 起こすたびに作る乱数の鍵。`Authorization: Bearer` で送る。
    pub api_key: String,
}

impl std::fmt::Debug for LocalEndpoint {
    // 鍵をログ・panic の文に出さない（`{:?}` で 1 度でも出すと守りが崩れる）。
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalEndpoint")
            .field("base_url", &self.base_url)
            .field("api_key", &"<redacted>")
            .finish()
    }
}

/// 1 回の呼び出しのために引いた入口と、**使っている印**（契約 27）。
pub struct LocalConnection {
    /// 送り先。
    pub endpoint: LocalEndpoint,
    /// 使っている印。**答えを受け取り終わるまで落とさない** — 持っている間、ホストはこのサーバーを
    /// 別のコンテキスト長や装置で起こし直さず、使う個体が居なくなっても止めない（アプリの終了だけは待たない）。
    /// 中身はホストの都合で、コアは持って落とすだけ。
    pub lease: Box<dyn Any + Send + Sync>,
}

/// 使えなかった理由。`detail` はホストが見た事実（`server.log` の 1 行など）で、**鍵と URL を入れない**。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalModelUnavailable {
    /// 閉じた理由。
    pub reason: LocalModelReason,
    /// 診断用の原文。
    pub detail: String,
}

impl LocalModelUnavailable {
    /// 理由と原文から作る。
    pub fn new(reason: LocalModelReason, detail: impl Into<String>) -> Self {
        Self {
            reason,
            detail: detail.into(),
        }
    }
}

/// ローカルのモデルのサーバーを持つ側（ホスト）。コアはこの口だけを知る。
#[async_trait]
pub trait LocalModelHost: Send + Sync {
    /// そのモデルのサーバーへの入口を返す。**動いていなければ起こす**（起こす・待つ・落ちていれば 1 回だけ
    /// 起こし直す — 契約 13）。`context_length` は起こすときの `-c`（テンプレートの値）。
    ///
    /// 同じモデルを別の設定で使っている要求があれば、**答え終わるのを待ってから**起こし直す（契約 27）。
    /// 待ちは長くなりうるので、呼び手は待つのをやめてよい（この future を落としても安全なこと）。
    ///
    /// # Errors
    /// 起こせない・モデルや実行ファイルが無い場合。理由は閉じた値で返す。
    async fn endpoint(
        &self,
        model: &LocalModelRef,
        context_length: u32,
    ) -> Result<LocalConnection, LocalModelUnavailable>;
}

/// 呼び出しのたびに URL と鍵を引くバックエンド（`local_llm_contract` 2）。
pub struct LocalLlmBackend {
    /// URL と鍵を除いた設定（テンプレートから解決済み）。
    base: LlmConfig,
    model: LocalModelRef,
    context_length: u32,
    host: Arc<dyn LocalModelHost>,
    /// 直近に組んだ HTTP バックエンド。入口（URL と鍵）が変わらなければ使い回す — 毎回 reqwest の
    /// クライアントを組まない。サーバーを起こし直すと入口が変わり、そこで組み直す。
    cached: Mutex<Option<(LocalEndpoint, Arc<HttpLlmBackend>)>>,
}

impl LocalLlmBackend {
    /// ローカルのテンプレートから組む。`template.local_model` が `None` なら `Err`（呼ぶ側の取り違え）。
    ///
    /// **保存された `baseUrl`・`credential`・`provider` は読まない** — 提供元は OpenAI 互換に固定し、鍵は
    /// ホストが起こしたサーバーのものを使う（契約 2）。
    ///
    /// # Errors
    /// `local_model` が無い場合。
    pub fn from_template(
        template: &ModelTemplate,
        host: Arc<dyn LocalModelHost>,
    ) -> Result<Self, LlmError> {
        let Some(model) = template.local_model.clone() else {
            return Err(LlmError::Config(format!(
                "モデルテンプレート `{}` はローカルのモデルを指していません",
                template.name
            )));
        };
        let mut fixed = template.clone();
        fixed.provider = Some(Provider::OpenAiCompat);
        fixed.credential = CredentialSource::NotRequired;
        fixed.base_url = crate::model::LOCAL_MODEL_BASE_URL.to_owned();
        // 鍵は読まないので、空のストアで足りる（NotRequired はストアに触れない）。
        let base = LlmConfig::from_template(&fixed, &NoSecrets)?;
        Ok(Self {
            base,
            model,
            context_length: template.context_length,
            host,
            cached: Mutex::new(None),
        })
    }

    /// いまの入口で組んだ HTTP バックエンドと、使っている印（**答えを受け取るまで持つ**）。
    async fn resolve(&self) -> Result<(Arc<HttpLlmBackend>, Box<dyn Any + Send + Sync>), LlmError> {
        let LocalConnection { endpoint, lease } = self
            .host
            .endpoint(&self.model, self.context_length)
            .await
            .map_err(|err| LlmError::LocalModel {
                model: self.model.label(),
                reason: err.reason,
                detail: err.detail,
            })?;
        {
            let cached = self.cached.lock().unwrap_or_else(|p| p.into_inner());
            if let Some((seen, backend)) = cached.as_ref()
                && *seen == endpoint
            {
                return Ok((Arc::clone(backend), lease));
            }
        }
        let mut config = self.base.clone();
        config.base_url = endpoint.base_url.trim_end_matches('/').to_owned();
        config.api_key = endpoint.api_key.clone();
        // プロキシを通さない — 要求は 127.0.0.1 にしか送らない（契約 15）。
        let backend = Arc::new(HttpLlmBackend::new_direct(config)?);
        *self.cached.lock().unwrap_or_else(|p| p.into_inner()) =
            Some((endpoint, Arc::clone(&backend)));
        Ok((backend, lease))
    }
}

#[async_trait]
impl LlmBackend for LocalLlmBackend {
    fn name(&self) -> &str {
        // `turn:` 行の backend= は互換のワイヤのまま読める（契約の計器 — ターンの行は今のまま）。
        Provider::OpenAiCompat.as_str()
    }

    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        let (backend, _lease) = self.resolve().await?;
        backend.chat(req).await
    }

    async fn chat_cancellable(
        &self,
        req: ChatRequest,
        cancel: Option<tokio_util::sync::CancellationToken>,
    ) -> Result<ChatResponse, LlmError> {
        // 入口を待つ間（サーバーの起動・ほかの要求の答え終わり）は、まだ何も送っていないので打ち切れる。
        let (backend, _lease) = match &cancel {
            Some(token) => tokio::select! {
                biased;
                () = token.cancelled() => {
                    return Err(LlmError::LocalModel {
                        model: self.model.label(),
                        reason: LocalModelReason::NotRunning,
                        detail: "サーバーを待つ間に打ち切られました".to_owned(),
                    });
                }
                resolved = self.resolve() => resolved?,
            },
            None => self.resolve().await?,
        };
        backend.chat_cancellable(req, cancel).await
    }

    async fn chat_once(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        let (backend, _lease) = self.resolve().await?;
        backend.chat_once(req).await
    }
}

/// 何も持たない秘密のストア（ローカルのテンプレートは鍵を読まない）。
struct NoSecrets;

impl SecretStore for NoSecrets {
    fn get(&self, _key: &str) -> crate::error::CoreResult<Option<String>> {
        Ok(None)
    }
    fn set(&self, _key: &str, _secret: &str) -> crate::error::CoreResult<()> {
        Ok(())
    }
    fn delete(&self, _key: &str) -> crate::error::CoreResult<()> {
        Ok(())
    }
}
