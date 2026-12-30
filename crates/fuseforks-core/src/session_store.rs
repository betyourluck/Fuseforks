//! 会話の永続化とセッション管理の**純機構**（Spec 12 P1）。
//!
//! ここは `{workspace}/sessions.redb` を読み書きするだけの同期モジュールで、
//! オーケストレーターも Tokio も知らない。配線（`Shared::record` /
//! `push_exchange` の書き込み点・bootstrap での復元）は P2 の担当。
//!
//! ## なぜ 2 層あるのか（この村に固有の事情）
//!
//! | | 何を持つか | 形 |
//! |---|---|---|
//! | `Shared.log` | 村の会話ログ | [`AgentMessage`] |
//! | `AgentRecord.history` | エージェント個別のプロンプト履歴 | [`ChatMessage`] |
//!
//! **片方から他方を復元できない。** `history` には #45 の規律で「送った文字列
//! そのもの」（畳んだ可変文脈込み）が入り、その文字列は `log` のどこにも無い。
//! `log` には System 行や他人宛の発話があり、どの `history` にも入らない。
//! ゆえに会話ログだけ保存して再開すると、画面は正しいのに全エージェントが
//! 健忘症で始まり、**その 2 つは画面上区別が付かない**。
//! [`Record`] が `message` と `exchange` を別種別で持つのはこのため。
//!
//! ## 保存先を redb 1 ファイルにした理由
//!
//! rev1 の `JSONL + index.json` は**索引ファイルを置いた時点で真実が 2 つ**になり、
//! 原子性の破れと fork の孤児がその帰結だった。redb は機構を足すのではなく減らす —
//! `index.json`・temp+rename の自前実装・壊れた行の切り捨て・fork の 2 段階が
//! 全部消える（Spec 12 rev2 の R0）。
//!
//! ## 読める出口を機構の一部にする
//!
//! redb はバイナリなので、[`SessionStore::export_session`] で JSONL へ書き出せることを
//! **P1 の完了条件**にしてある。この企画の診断は grep に依存しており
//! （failures.md #47 は `concordia.log` の grep で解けた）、読めない保存先を作るなら
//! 出口は機構の一部でなければならない。

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use redb::{Database, DatabaseError, ReadableDatabase, ReadableTable, TableDefinition};
use serde::{Deserialize, Serialize};

use crate::error::{CoreError, CoreResult};
use crate::llm::ChatMessage;
use crate::model::{AgentId, AgentMessage, Endpoint, now_ms};
use crate::note;
use crate::world::exchange_pair;

/// セッションのメタデータ表。key = `session_id`、value = [`SessionMeta`] の JSON。
const SESSIONS: TableDefinition<&str, &[u8]> = TableDefinition::new("sessions");

/// レコード表。key = `(session_id, seq)`、value = [`Record`] の JSON。
///
/// **タプルキーの範囲走査**が「後ろから N 件」を O(log n + k) で返すことが、
/// 滑る窓の復元を索引なしで成立させている（実測 0.03 ms / 20,000 件）。
const RECORDS: TableDefinition<(&str, u64), &[u8]> = TableDefinition::new("records");

/// 次の候補の使用量（Spec 90 S90-10）。キーは `(session_id, 通し番号)`、値は [`NextStepsRecord`]。
const NEXT_STEPS: TableDefinition<(&str, u64), &[u8]> = TableDefinition::new("next_steps");

/// この数を超えたセッションがあると、開いたときに WARN を 1 行出す。**削除はしない。**
pub const SESSION_COUNT_WARN: usize = 200;

/// 1 セッションのレコード数がこれを超えたら WARN を出す（要約を促す）。
pub const RECORD_COUNT_WARN: u64 = 50_000;

/// 自動生成するタイトルの長さ（文字数。バイトではない）。
pub const TITLE_MAX_CHARS: usize = 30;

/// 利用者が付ける会話の名前の上限（Spec 79 D3。文字数。バイトではない）。
///
/// 自動の [`TITLE_MAX_CHARS`] は「先頭を切り取る」ための長さで、人が付ける名前の上限ではない。
pub const SESSION_TITLE_MAX_CHARS: usize = 80;

/// 会話一覧のプレビューに出す発話の数（Spec 79 D6）。
pub const PREVIEW_MESSAGES: usize = 8;

/// セッション 1 つの表題と系譜。
///
/// `parentId` / `forkedAtSeq` は [`SessionStore::fork_session`] で生まれたときだけ入る。
/// **「最新」の判定は `updatedAt` で行う** — `session_id` の辞書順に依存させない
/// （ID の時刻順は人が一覧を読むときの都合に留める）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMeta {
    /// 表題。最初の依頼（[`auto_title`]）の先頭 [`TITLE_MAX_CHARS`] 字から自動生成する。
    pub title: String,
    /// 作成時刻（UNIX エポックからのミリ秒）。
    pub created_at: u64,
    /// 最後にレコードを積んだ時刻。**一覧の並びと「最新」の判定はこれで行う。**
    pub updated_at: u64,
    /// 分岐元のセッション ID。分岐で生まれた場合だけ入る。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    /// 分岐した地点の `seq`（**この seq を含む**）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_at_seq: Option<u64>,
    /// 保持しているレコード数（全種別）。[`RECORD_COUNT_WARN`] が読む。**画面には出さない**（Spec 79 —
    /// 1 往復でおよそ 4 件増えるので、利用者の「件数」にならない）。
    pub record_count: u64,
    /// 会話に現れたサーヴァント（`Message` の `from` / `to` が `Endpoint::Agent` の個体。初出順。Spec 79 D4）。
    ///
    /// **`None` = まだ数えていない / `Some` = 全部数えた。** 欄の無い旧い会話と、発話 0 件の新しい会話を
    /// 区別するために `Option` で持つ — 非 `Option` + `serde(default)` だとどちらも空に読める。
    /// 欠けた会話は [`SessionStore::open`] の直後に埋める。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub participants: Option<Vec<AgentId>>,
    /// 発話の数（`Message` のうち `from` が `User` / `Agent` / `External` のもの。**System の行は数えない**）。
    /// `None` の意味は `participants` と同じ。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_count: Option<u64>,
}

impl SessionMeta {
    /// レコード 1 件を顔ぶれと発話数へ数え込む（Spec 79 改訂 2・3）。`Some` の欄にだけ足す。
    fn tally(&mut self, record: &Record) {
        tally_into(&mut self.participants, &mut self.message_count, record);
    }

    /// 2 欄のどちらかがまだ数えられていないか。
    fn needs_count(&self) -> bool {
        self.participants.is_none() || self.message_count.is_none()
    }
}

/// レコードを顔ぶれと発話数へ数え込む（Spec 79 改訂 2・3）。
///
/// **`Some` の欄にだけ足す** — `None` の会話へ足しても `None` のまま（途中から数えた値を
/// 「全部数えた値」と読ませない）。数えるのは `Message` だけ。顔ぶれは `from` / `to` が
/// `Endpoint::Agent` の個体を初出順に、発話数は `from` が System でないものを。
fn tally_into(participants: &mut Option<Vec<AgentId>>, count: &mut Option<u64>, record: &Record) {
    let Record::Message(message) = record else {
        return;
    };
    if let Some(participants) = participants.as_mut() {
        for endpoint in [&message.from, &message.to] {
            if let Endpoint::Agent { id } = endpoint
                && !participants.contains(id)
            {
                participants.push(id.clone());
            }
        }
    }
    if let Some(count) = count.as_mut()
        && !matches!(message.from, Endpoint::System)
    {
        *count = count.saturating_add(1);
    }
}

/// 空から数え直した顔ぶれと発話数（分岐と、欠けた会話の埋め直し）。
fn count_records<'a>(records: impl IntoIterator<Item = &'a Record>) -> (Vec<AgentId>, u64) {
    let mut participants = Some(Vec::new());
    let mut count = Some(0);
    for record in records {
        tally_into(&mut participants, &mut count, record);
    }
    (participants.unwrap_or_default(), count.unwrap_or_default())
}

/// 一覧の 1 行。ID とメタデータの対。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSummary {
    /// セッション ID。
    pub id: String,
    /// メタデータ。
    pub meta: SessionMeta,
}

/// ターンの終わり方（Spec 39 D1）。**閉じた列挙 7 値**で、`turn:` 行の `stop=` と
/// 後ろ 2 出口（`turn interrupted:` / `turn budget exhausted:`）を吸収する。
///
/// `BudgetExhausted` と `ReserveShort` を分けるのは Spec 38 D3 の帰結 —
/// 「使い切った」と「次の 1 呼び出しぶんを確保できなかった」は利用者の次の手が違う。
/// 呼ぶ関数は同じ（`finish_budget_exhausted`）で、理由を引数で運ぶ。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TurnStop {
    /// 完走（`stop=-`）。
    Completed,
    /// RepeatGuard がその周のツールを全部止めた（`stop=repeat:{tool}`）。
    Repeat {
        /// 止めたツール名。
        tool: String,
    },
    /// `max_tool_iterations` に到達（`stop=tool_limit`）。
    ToolLimit,
    /// `Err` で抜けた（`stop=failed:{CODE}`。`code` は [`crate::error::ErrorPayload`] のコード）。
    Failed {
        /// エラーのコード（`LLM_OUTPUT_TRUNCATED` 等）。
        code: String,
    },
    /// 利用者の指示で打ち切り（Spec 10）。
    Interrupted,
    /// 予算の残額 0（Spec 11）。
    BudgetExhausted,
    /// 残額はあるが次の 1 呼び出しの見積もりに届かない（Spec 38）。
    ReserveShort,
    /// `run` の承認待ちが出た周の終わりで閉じた（Spec 72。`stop=approval_pending`）。
    ///
    /// **払ったが答えが無い**ので [`Self::is_failure`] は真（統計の `failed` の定義どおり）。
    /// 作業状況のセルが注意色なのは別の分類（次の手が人）で、統計の色とは揃えない。
    /// **旧版（v0.6.4 以前）はこの `kind` を読めない** — 含む会話の統計は集計ごと失敗する
    /// （Spec 63 の `assist` と同じ形。利用者が負う条件）。
    ApprovalPending,
}

impl TurnStop {
    /// `turn:` 行の `stop=` に書く形。**行とレコードで同じ値を出す**ための 1 実装。
    #[must_use]
    pub fn log_label(&self) -> String {
        match self {
            Self::Completed => "-".to_owned(),
            Self::Repeat { tool } => format!("repeat:{tool}"),
            Self::ToolLimit => "tool_limit".to_owned(),
            Self::Failed { code } => format!("failed:{code}"),
            Self::Interrupted => "interrupted".to_owned(),
            Self::BudgetExhausted => "budget_exhausted".to_owned(),
            Self::ReserveShort => "reserve_short".to_owned(),
            Self::ApprovalPending => "approval_pending".to_owned(),
        }
    }

    /// 払ったが答えが無かった終わり方か（統計の `failed` の数え）。
    /// 完走の 3 値（`Completed` / `Repeat` / `ToolLimit`）は本文を返しているので偽。
    /// `ApprovalPending`（Spec 72）は真 — 承認画面を迂回して続けさせ続けると
    /// この数がそのぶん増えるのは意図した数え方（`stats.rs` のテストが留める）。
    #[must_use]
    pub fn is_failure(&self) -> bool {
        !matches!(self, Self::Completed | Self::Repeat { .. } | Self::ToolLimit)
    }
}

/// ターン 1 本の使用量（Spec 39 D1・`Record::Turn` の中身）。
///
/// **`turn:` 行と同じ構造体（`TurnSpend`）から 1 実装 `settle_turn` が書く** —
/// 行とレコードが食い違う形を構造で作らない。5 出口（完走 / 失敗 / 割り込み /
/// 予算 / 承認待ち = Spec 72）すべてで 1 件。**履歴の入力にはならない**（`restore_histories` /
/// `tail_messages` / `fork_points` はこの variant を読まない）。
///
/// 入れない欄: 予算の残額（因果ごと・プロセス寿命）/ 依頼文・本文（`exchange` が
/// 持つ。数字の記録に本文を混ぜない）/ セッション id（キーが持つ）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnRecord {
    /// ターンの主。
    pub agent_id: String,
    /// **開始**の壁時計（epoch ms。`AgentMessage.ts_ms` と同じ型）。並べ替えの鍵は
    /// 「いつ頼んだか」。
    pub ts_ms: u64,
    /// 受信した発話の hop。0 = 因果の根（利用者 / 予定 / 外部）。
    pub hop: u8,
    /// 実行ループの LLM 呼び出しの周回数（まとめ呼び出しは数えない）。
    /// 上限は入れない — 設定であって観測ではない。
    pub rounds: u32,
    /// このターンで撒いた波の数。
    pub waves: u32,
    /// 終わり方。
    pub stop: TurnStop,
    /// 入力トークン。
    pub prompt: u64,
    /// 入力のうちキャッシュから読んだぶん。
    pub cached: u64,
    /// 出力トークン。**書く側が `total − prompt` を 1 箇所で引く**（読む側は引き算をしない）。
    pub completion: u64,
    /// 出力のうち思考のぶん。**`completion` の内数**（Spec 32 D2）。
    pub reasoning: u64,
    /// 入力のうちキャッシュへ**書き込んだ**ぶん。**`prompt` の内数**（Spec 40）。
    ///
    /// **`cached` と重ならない** — 素の新規入力は
    /// `prompt - cached - cache_write`。実測ではこれが 1 ラウンドあたり数トークンで、
    /// **「未キャッシュ」の実体はほぼ全部が書き込み**だった（Spec 40 P2）。
    ///
    /// **`#[serde(default)]`** — `v0.1.8`〜`v0.1.9` に書かれたレコードはこの欄を
    /// 持たない。**古い記録は 0 として読む**（Spec 39 が凍結した互換の向き）。
    /// **0 は「書き込みが無かった」ではなく「記録していなかった」**なので、
    /// 画面はこの版より前の会話で内訳を主張しない。
    #[serde(default)]
    pub cache_write: u64,
    /// うち 1 時間 TTL のぶん。**`cache_write` の部分集合**（Spec 40 D6）。
    ///
    /// TTL 別の内訳を返すのは Anthropic だけ。**OpenAI 形では常に 0 で、
    /// それは相手の TTL についての観測ではない**（decode が 0 を焼いている）。
    #[serde(default)]
    pub cache_write_1h: u64,
    /// テンプレートのモデル名。`Option` ではない — テンプレートは段 1 で 4 出口の
    /// どれより先に解決され、引けなければターン自体が始まらない。
    pub model: String,
    /// ワイヤ名（`LlmBackend::name()`）。
    pub backend: String,
    /// 開始から出口までの経過。
    pub elapsed_ms: u64,
    /// このターンを始めた受信の `AgentMessage.id`（= ターンの識別子。Spec 80 凍結 1）。
    ///
    /// **Spec 80 の 7 欄はどれも `#[serde(default)]` の加算**（凍結 5）。省略 = 記録していない
    /// （この版より前のターン）。旧い版は知らない欄を読み飛ばす（`deny_unknown_fields` なし）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    /// 図の根のターンの id。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_id: Option<String>,
    /// このターンを生んだターンの id。根では `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    /// 渡り方。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<crate::causal::TurnVia>,
    /// `via` が Plan / Verify のとき、生んだターンの何番目の波か。既存の `waves`（自分が撒いた
    /// 波の数）とは別の欄。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_wave: Option<u32>,
    /// ツールの区間（凍結 6・7。上限 [`crate::causal::MAX_TOOL_SPANS`]）。
    #[serde(default)]
    pub tools: Vec<crate::causal::ToolSpan>,
    /// 上限で落とした区間の数。
    #[serde(default)]
    pub tools_dropped: u32,
    /// このターンが周の途中で取り込んだ利用者の発話の id（Spec 84・`steering_contract` 凍結 9。届いた順）。
    ///
    /// `#[serde(default)]` の加算で、空なら書かない — 作業中に発話を送らなかったターンの記録は 1 バイトも変わらない。
    /// 取り込まれずに次のターンになった発話はここに入らない（自分が根のターンの記録になる）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steered: Vec<String>,
    /// このターンが会話を転送して終わったとき、**配送できる見込みで渡した**相手の id（`tool_trace_contract`
    /// 凍結 9。渡した順）。`transfer_to_*` はツールの区間を持たないので、ここにしか残らない。
    ///
    /// `#[serde(default)]` の加算で、空なら書かない — 転送しなかったターンの記録は 1 バイトも変わらない。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub handed_to: Vec<String>,
    /// このターンのうち、**払いを見積もった呼び出しの数**（Spec 91・`hard_stop` 7）。
    ///
    /// 打ち切り（■）で往復の最中に落とした呼び出しは応答が無いので、入力を送ったバイト数から見積もって
    /// `prompt` に足してある（出力は 0）。この欄が 1 以上のターンの `prompt` は、そのぶん実測ではない。
    ///
    /// `#[serde(default)]` の加算で、0 なら書かない — 途中で止めなかったターンの記録は 1 バイトも変わらない。
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub estimated_calls: u32,
}

/// 0 の欄を書かない（`TurnRecord.estimated_calls`）。
#[allow(clippy::trivially_copy_pass_by_ref)] // serde の `skip_serializing_if` は `&T` を渡す。
fn is_zero_u32(value: &u32) -> bool {
    *value == 0
}

/// AI 下書き補助の LLM 呼び出し 1 回ぶんの使用量（Spec 63 D10・`Record::Assist` の中身）。
///
/// **`assist:` 行と同じ値から書く。** 統計画面の `StatsReport.assist` の原本。
/// **履歴の入力にはならない**（`restore_histories` / `tail_messages` / `fork_points` は
/// 読まない — `Turn` と同じ）。
///
/// 入れない欄: ヒアリングの会話・編集中の本文・下書き（数字の記録に本文を混ぜない。#71）/
/// 対象の id（使用量は対象ではなくテンプレートに付く。対象は `kind` だけ）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistRecord {
    /// 呼び出しの開始の壁時計（epoch ms）。統計の期間はこれで切る。
    pub ts_ms: u64,
    /// 何の下書きか。**欄名は `kind` にできない** — `Record` が `kind` を種別のタグに使っており、
    /// 同名の欄があると書けても読み戻しで `duplicate field kind` になる（P1 の結合テストで判明）。
    pub draft_kind: crate::assist::AssistKind,
    /// テンプレートのモデル名（単価を引く鍵）。
    pub model: String,
    /// 生成役に選んだテンプレート。
    pub template_id: String,
    /// 入力トークン。
    pub prompt: u64,
    /// 入力のうちキャッシュから読んだぶん。
    pub cached: u64,
    /// 入力のうちキャッシュへ書き込んだぶん（`prompt` の内数）。
    #[serde(default)]
    pub cache_write: u64,
    /// うち 1 時間 TTL のぶん（`cache_write` の部分集合）。
    #[serde(default)]
    pub cache_write_1h: u64,
    /// 出力トークン。
    pub completion: u64,
    /// 出力のうち思考のぶん（`completion` の内数）。
    pub reasoning: u64,
    /// この呼び出しの結末。
    pub outcome: crate::assist::AssistOutcome,
}

/// 次の候補の LLM 呼び出し 1 回ぶんの使用量（Spec 90 S90-10）。
///
/// **[`Record`] の種別にしない** — 種別を足すと、旧い版がその会話を読めなくなる。旧い版が
/// 知らない別のテーブル（[`NEXT_STEPS`]）へ書く。会話を消すと一緒に消え、分岐では写さず、
/// JSONL の書き出しにも入らない。候補の文は入れない（S90-8）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NextStepsRecord {
    /// 呼び出しの開始の壁時計（epoch ms）。統計の期間はこれで切る。
    pub ts_ms: u64,
    /// 答えたサーヴァント（払いの主ではない）。
    pub agent_id: String,
    /// テンプレートのモデル名（単価を引く鍵）。
    pub model: String,
    /// 設定で選んだテンプレート。
    pub template_id: String,
    /// 入力トークン。
    pub prompt: u64,
    /// 入力のうちキャッシュから読んだぶん。
    pub cached: u64,
    /// 入力のうちキャッシュへ書き込んだぶん（`prompt` の内数）。
    pub cache_write: u64,
    /// うち 1 時間 TTL のぶん（`cache_write` の部分集合）。
    pub cache_write_1h: u64,
    /// 出力トークン。
    pub completion: u64,
    /// 出力のうち思考のぶん（`completion` の内数）。
    pub reasoning: u64,
    /// 結末。
    pub outcome: crate::next_steps::NextStepsOutcome,
}

/// 保存されるレコード。**5 種別で閉じる**（Spec 39 P0 で `turn`、Spec 63 P1 で `assist` を加算。
/// 既存 3 種別のシリアライズは不変 — 新しい版は旧い `sessions.redb` をそのまま
/// 読める。旧い版で新しい村を開くのは非サポート）。
///
/// 3 種別より減らせないのは、上のモジュール解説にある「履歴が 2 層ある」事情による。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Record {
    /// 村の会話ログ 1 件。**[`AgentMessage`] 丸ごと**を持つ。
    ///
    /// `grounding` / `co_recipients` まで保存するのは、どちらも**再開後の表示に
    /// 要る**ため。出典の無表示は「出典が存在しない」という判定に見え、同報の
    /// 欠落は会話の読みを変える。
    Message(Box<AgentMessage>),

    /// エージェント個別の履歴 1 往復。
    #[serde(rename_all = "camelCase")]
    Exchange {
        /// 対象エージェント。
        agent_id: String,
        /// **実際に送った文字列そのもの**（#45 の規律を保存側へ延長）。
        ///
        /// 可変文脈（入退室通知・広場ログ・顔ぶれ）を畳んだ後の文字列であり、
        /// 会話ログの本文とは一致しない。ここで畳む前の文字列を保存すると、
        /// 再開後のプロンプトが保存前と食い違い、キャッシュの前方一致も切れる。
        sent: String,
        /// そのとき返った本文。
        replied: String,
    },

    /// 要約 1 本（Spec 12 P4 で書き込む。P1 は読み書きの機構だけ持つ）。
    #[serde(rename_all = "camelCase")]
    Summary {
        /// 対象エージェント。
        agent_id: String,
        /// 要約の本文。
        text: String,
        /// **この seq まで**を覆う要約であることを示す境界。
        ///
        /// 件数ではなくレコードの seq 境界。`coversUpToSeq < 自身の seq` が
        /// 不変条件で、これが単調増加するので要約の要約が循環しない。
        covers_up_to_seq: u64,
    },

    /// ターン 1 本の使用量（Spec 39）。統計画面の原本。
    Turn(Box<TurnRecord>),

    /// AI 下書き補助の LLM 呼び出し 1 回ぶんの使用量（Spec 63）。
    Assist(Box<AssistRecord>),
}

impl Record {
    /// 会話ログ 1 件のレコードを作る。
    pub fn message(message: AgentMessage) -> Self {
        Self::Message(Box::new(message))
    }

    /// ターン 1 本の使用量のレコードを作る。
    pub fn turn(record: TurnRecord) -> Self {
        Self::Turn(Box::new(record))
    }

    /// AI 下書き補助の使用量のレコードを作る。
    pub fn assist(record: AssistRecord) -> Self {
        Self::Assist(Box::new(record))
    }

    /// 履歴 1 往復のレコードを作る。
    pub fn exchange(agent_id: &AgentId, sent: impl Into<String>, replied: impl Into<String>) -> Self {
        Self::Exchange {
            agent_id: agent_id.as_str().to_owned(),
            sent: sent.into(),
            replied: replied.into(),
        }
    }

    /// 要約 1 本のレコードを作る。
    pub fn summary(agent_id: &AgentId, text: impl Into<String>, covers_up_to_seq: u64) -> Self {
        Self::Summary {
            agent_id: agent_id.as_str().to_owned(),
            text: text.into(),
            covers_up_to_seq,
        }
    }
}

/// 復元したエージェント別の文脈。
///
/// **要約は履歴の中に席を持たない。** 注入は既存の可変文脈の畳みに相乗りさせる
/// （次のターンの `context` へ差し、その結果できた `sent_user_turn` がそのまま
/// `exchange` として保存される）。ここで `histories` へ混ぜてしまうと、
/// 送信と保存が食い違って #45 の規律が破れるので、**型の上で分けてある**。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RestoredHistories {
    /// エージェント別のプロンプト履歴。滑る窓を適用済み。空のものは含めない。
    pub histories: BTreeMap<AgentId, Vec<ChatMessage>>,
    /// エージェント別の**最新の**要約本文。古い要約は痕跡として残るが現役ではない。
    pub summaries: BTreeMap<AgentId, String>,
}

/// 分岐できる地点（Spec 12 P3 — fork の UI が枝を切る位置を選ぶための投影）。
///
/// 候補を**ユーザー発話に限る**のは、それが人にとって会話の節目だから。
/// 全レコードを並べると入退室の System 行や往復の記録まで候補に出て、
/// 「どこで切ったのか」が読めなくなる。
///
/// **切るのはその発話の「直前」**（`at_seq` = 発話の seq − 1）。S4 は
/// 「ある地点までは同じで、そこから**別の頼み方**を試したい」なので、
/// 依頼そのものは複製先に残さず、[`Self::text`] を入力欄へ差し戻して
/// 書き換えられる状態にする。依頼を含めて複製すると、**返事の付かない依頼が
/// 宙に浮いたまま残る**（返事と `exchange` はその発話より後に書かれるため）。
/// 再実行の機構は無いので、その依頼は結局どのみち打ち直すことになる。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForkPoint {
    /// 複製の境界。[`SessionStore::fork_session`] へ**そのまま渡す**
    /// （この seq を含めて複製 = この依頼を出す直前の状態）。
    pub at_seq: u64,
    /// 一覧に出す 1 行（[`FORK_PREVIEW_CHARS`] 字・改行は空白へ潰す）。
    pub preview: String,
    /// 入力欄へ差し戻す**原文**（改行込み・切り詰めなし）。
    ///
    /// [`Self::preview`] と分けてあるのは、潰した文字列を入力欄へ差すと
    /// 改行が消えて別の依頼になるため。片方から他方を作ると必ずどちらかが壊れる。
    pub text: String,
    /// この依頼の宛先エージェント。宛先がエージェントでなければ `None`。
    ///
    /// 差し戻した文面を**別のサーヴァントへ送ってしまう**のを防ぐために持つ。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<AgentId>,
    /// 発話時刻（UNIX エポックからのミリ秒）。
    pub ts_ms: u64,
}

/// [`ForkPoint::preview`] の長さ（文字数）。
pub const FORK_PREVIEW_CHARS: usize = 60;

/// `{workspace}/sessions.redb` への読み書き。
///
/// **書き込みトランザクションを `await` を跨いで持たない。** redb は同期 API で
/// 書き込みは 1 本に直列化されるため、トランザクションを持ったまま LLM 呼び出しや
/// ファイル I/O を待つと村全体が固まる。このモジュールの各メソッドは
/// **1 呼び出しの中でトランザクションを開いて閉じる**ことでこれを構造的に守る。
#[derive(Debug)]
pub struct SessionStore {
    /// 開いているデータベース。
    db: Database,
    /// 診断メッセージに載せるパス。
    path: PathBuf,
}

impl SessionStore {
    /// 保存先を開く（無ければ作る）。
    ///
    /// 起動時に 1 回だけ呼ぶ。テーブルが無い状態で読み取りトランザクションを
    /// 開くと `TableDoesNotExist` になるため、ここで全部のテーブルを作ってから返す。
    ///
    /// セッション数が [`SESSION_COUNT_WARN`] を超えていれば WARN を 1 行出す。
    /// **削除はしない** — 消していいかを機械が決める場面ではない。
    ///
    /// # Errors
    /// 親フォルダを作れない、ファイルを開けない、初期化に失敗した場合。
    pub fn open(path: impl Into<PathBuf>) -> CoreResult<Self> {
        let path = path.into();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| CoreError::SessionStore {
                path: parent.display().to_string(),
                operation: "作成",
                reason: err.to_string(),
            })?;
            restrict_to_owner(parent, 0o700);
        }

        // **別のプロセスが開いている印だけを別の variant で返す**（Spec 64 D3）。
        // redb 自身が `File::try_lock` で守っており、同じプロセスの別ハンドルでも
        // 別プロセスでも同じ `DatabaseAlreadyOpen` が返る（P0 実測）。`bootstrap` は
        // これだけを起動の失敗にし、壊れたファイル・権限は WARN で続ける。
        let db = Database::create(&path).map_err(|err| match err {
            DatabaseError::DatabaseAlreadyOpen => CoreError::SessionStoreLocked {
                path: path.display().to_string(),
            },
            err => CoreError::SessionStore {
                path: path.display().to_string(),
                operation: "開く",
                reason: err.to_string(),
            },
        })?;
        restrict_to_owner(&path, 0o600);

        let store = Self { db, path };

        // 空のテーブルを実体化しておく。読み取り側に「まだ無い」の場合分けを持たせない。
        let txn = store.db.begin_write().map_err(|e| store.err("開始", e))?;
        {
            txn.open_table(SESSIONS).map_err(|e| store.err("初期化", e))?;
            txn.open_table(RECORDS).map_err(|e| store.err("初期化", e))?;
            txn.open_table(NEXT_STEPS).map_err(|e| store.err("初期化", e))?;
        }
        txn.commit().map_err(|e| store.err("確定", e))?;

        store.fill_missing_counts();
        store.fill_missing_titles();

        let count = store.list_sessions()?.len();
        if count > SESSION_COUNT_WARN {
            note!(
                "WARN session store: 保存されている会話が {count} 件あります（目安 {SESSION_COUNT_WARN} 件）— \
                 会話ペインの一覧から不要な会話を削除すると、起動時の読み込みが軽くなります"
            );
        }

        Ok(store)
    }

    /// 開いているファイルのパス。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 新しいセッションを開く。ID は `{epoch_ms}-{短い乱数}` で時刻順に並ぶ。
    ///
    /// `title` を省略すると空のまま始まり、**最初の依頼**（[`auto_title`]）が積まれた時点で
    /// その先頭 [`TITLE_MAX_CHARS`] 字から自動生成される。
    ///
    /// # Errors
    /// 書き込みに失敗した場合。
    pub fn create_session(&self, title: Option<&str>) -> CoreResult<String> {
        let now = now_ms();
        let id = format!("{now}-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        let meta = SessionMeta {
            title: title.unwrap_or_default().to_owned(),
            created_at: now,
            updated_at: now,
            parent_id: None,
            forked_at_seq: None,
            record_count: 0,
            // 新しい会話は最初から数える（Spec 79 改訂 3）。
            participants: Some(Vec::new()),
            message_count: Some(0),
        };
        self.put_meta(&id, &meta)?;
        Ok(id)
    }

    /// レコードを 1 件積み、採番した `seq` を返す。
    ///
    /// **採番・レコード追加・メタデータ更新は 1 トランザクション**で行う。
    /// 分けると「レコードはあるが件数が古い」状態が作れてしまい、
    /// それは真実が 2 つある状態と同じ意味になる。
    ///
    /// レコード数が [`RECORD_COUNT_WARN`] を跨いだ 1 回だけ WARN を出す
    /// （毎回出すと、要約を促す行が要約を邪魔する量になる）。
    ///
    /// # Errors
    /// セッションが存在しない、または書き込みに失敗した場合。
    pub fn append(&self, session_id: &str, record: &Record) -> CoreResult<u64> {
        let payload = serde_json::to_vec(record)?;
        let txn = self.db.begin_write().map_err(|e| self.err("開始", e))?;
        let seq;
        {
            let mut sessions = txn.open_table(SESSIONS).map_err(|e| self.err("書き込み", e))?;
            let mut meta = {
                let guard = sessions
                    .get(session_id)
                    .map_err(|e| self.err("読み込み", e))?
                    .ok_or_else(|| CoreError::SessionNotFound(session_id.to_owned()))?;
                serde_json::from_slice::<SessionMeta>(guard.value())?
            };

            let mut records = txn.open_table(RECORDS).map_err(|e| self.err("書き込み", e))?;
            seq = {
                let mut range = records
                    .range((session_id, 0u64)..=(session_id, u64::MAX))
                    .map_err(|e| self.err("読み込み", e))?;
                match range.next_back() {
                    Some(entry) => {
                        let (key, _) = entry.map_err(|e| self.err("読み込み", e))?;
                        key.value().1.saturating_add(1)
                    }
                    None => 0,
                }
            };
            records
                .insert((session_id, seq), payload.as_slice())
                .map_err(|e| self.err("書き込み", e))?;

            meta.updated_at = now_ms();
            meta.record_count = meta.record_count.saturating_add(1);
            meta.tally(record);
            if meta.title.is_empty()
                && let Some(title) = auto_title(record)
            {
                meta.title = title;
            }
            if meta.record_count == RECORD_COUNT_WARN.saturating_add(1) {
                note!(
                    "WARN session store: 会話 `{session_id}` のレコードが {RECORD_COUNT_WARN} 件を超えました — \
                     会話ペインの「要約して続ける」を押すと、以後のプロンプトが短くなります"
                );
            }
            let encoded = serde_json::to_vec(&meta)?;
            sessions
                .insert(session_id, encoded.as_slice())
                .map_err(|e| self.err("書き込み", e))?;
        }
        txn.commit().map_err(|e| self.err("確定", e))?;
        Ok(seq)
    }

    /// セッションのメタデータを引く。存在しなければ `None`。
    ///
    /// # Errors
    /// 読み込みに失敗した場合。
    pub fn session_meta(&self, session_id: &str) -> CoreResult<Option<SessionMeta>> {
        let txn = self.db.begin_read().map_err(|e| self.err("開始", e))?;
        let sessions = txn.open_table(SESSIONS).map_err(|e| self.err("読み込み", e))?;
        let guard = sessions.get(session_id).map_err(|e| self.err("読み込み", e))?;
        match guard {
            Some(guard) => Ok(Some(serde_json::from_slice(guard.value())?)),
            None => Ok(None),
        }
    }

    /// 全セッションを `updatedAt` の新しい順で返す。
    ///
    /// 並びを ID に依存させないのは、ID の時刻部分が**作成時刻**であって
    /// 最終更新ではないため。古い会話を再開したら一覧の先頭に来るのが正しい。
    ///
    /// # Errors
    /// 読み込みに失敗した場合。
    pub fn list_sessions(&self) -> CoreResult<Vec<SessionSummary>> {
        let txn = self.db.begin_read().map_err(|e| self.err("開始", e))?;
        let sessions = txn.open_table(SESSIONS).map_err(|e| self.err("読み込み", e))?;
        let mut out = Vec::new();
        for entry in sessions.iter().map_err(|e| self.err("読み込み", e))? {
            let (key, value) = entry.map_err(|e| self.err("読み込み", e))?;
            out.push(SessionSummary {
                id: key.value().to_owned(),
                meta: serde_json::from_slice(value.value())?,
            });
        }
        out.sort_by(|a, b| {
            b.meta
                .updated_at
                .cmp(&a.meta.updated_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        Ok(out)
    }

    /// 最後に更新されたセッションの ID。1 件も無ければ `None`。
    ///
    /// 起動時の既定はこれを開く。**読めない・0 件なら呼び出し側が新規を作る** —
    /// 起動が止まる経路は作らない（Spec 12 D1）。
    ///
    /// # Errors
    /// 読み込みに失敗した場合。
    pub fn latest_session(&self) -> CoreResult<Option<String>> {
        Ok(self.list_sessions()?.into_iter().next().map(|s| s.id))
    }

    /// `except` を除いて最後に更新されたセッション（Spec 75 — 開いている会話を消す前に
    /// 移る先。消す前に移るので、消す会話自身を選ばないようにする）。
    ///
    /// # Errors
    /// 読み込みに失敗した場合。
    pub fn latest_session_except(&self, except: &str) -> CoreResult<Option<String>> {
        Ok(self
            .list_sessions()?
            .into_iter()
            .map(|s| s.id)
            .find(|id| id != except))
    }

    /// セッションのレコードを seq 昇順で全部返す。
    ///
    /// 索引を作らない根拠がここ — 20,000 件の全走査が 11 ms で、索引が要るのは
    /// その 1 桁上から。
    ///
    /// # Errors
    /// セッションが存在しない、または読み込みに失敗した場合。
    pub fn records(&self, session_id: &str) -> CoreResult<Vec<(u64, Record)>> {
        self.ensure_exists(session_id)?;
        let txn = self.db.begin_read().map_err(|e| self.err("開始", e))?;
        let records = txn.open_table(RECORDS).map_err(|e| self.err("読み込み", e))?;
        let mut out = Vec::new();
        for entry in records
            .range((session_id, 0u64)..=(session_id, u64::MAX))
            .map_err(|e| self.err("読み込み", e))?
        {
            let (key, value) = entry.map_err(|e| self.err("読み込み", e))?;
            out.push((key.value().1, serde_json::from_slice(value.value())?));
        }
        Ok(out)
    }

    /// 会話ログの末尾 `limit` 件を古い順で返す。
    ///
    /// `Shared.log` の 5,000 件は**メモリ上の上限であって保存の上限ではない**。
    /// ファイルには全量が残り、起動時に読むのはここで切った末尾だけになる。
    ///
    /// # Errors
    /// セッションが存在しない、または読み込みに失敗した場合。
    pub fn tail_messages(&self, session_id: &str, limit: usize) -> CoreResult<Vec<AgentMessage>> {
        self.tail_messages_where(session_id, limit, |_| true)
    }

    /// 末尾から **System 以外の発話**を `limit` 件、古い順で返す（Spec 79 D6 — 会話一覧のプレビュー）。
    ///
    /// 画面で System を落とす形は採らない — 入退室や予定の告知の行が続くと、発話のある会話の
    /// プレビューが空になる。
    ///
    /// # Errors
    /// セッションが存在しない、または読み込みに失敗した場合。
    pub fn tail_utterances(&self, session_id: &str, limit: usize) -> CoreResult<Vec<AgentMessage>> {
        self.tail_messages_where(session_id, limit, |message| {
            !matches!(message.from, Endpoint::System)
        })
    }

    /// 末尾から `keep` を満たす発話を `limit` 件集め、古い順で返す（走査は 1 実装）。
    fn tail_messages_where(
        &self,
        session_id: &str,
        limit: usize,
        keep: impl Fn(&AgentMessage) -> bool,
    ) -> CoreResult<Vec<AgentMessage>> {
        self.ensure_exists(session_id)?;
        if limit == 0 {
            return Ok(Vec::new());
        }
        let txn = self.db.begin_read().map_err(|e| self.err("開始", e))?;
        let records = txn.open_table(RECORDS).map_err(|e| self.err("読み込み", e))?;
        let mut out = Vec::new();
        let range = records
            .range((session_id, 0u64)..=(session_id, u64::MAX))
            .map_err(|e| self.err("読み込み", e))?;
        for entry in range.rev() {
            let (_, value) = entry.map_err(|e| self.err("読み込み", e))?;
            if let Record::Message(message) = serde_json::from_slice::<Record>(value.value())?
                && keep(&message)
            {
                out.push(*message);
                if out.len() >= limit {
                    break;
                }
            }
        }
        out.reverse();
        Ok(out)
    }

    /// エージェント別の履歴を組み直す。
    ///
    /// **滑る窓はロード時に再適用する。** レコードには全 `exchange` が残っており、
    /// ここで `history_turns` 往復に切る。保存時に切ると、設定を広げても過去は
    /// 戻らない（切り落とした文字列はもう無い）。
    ///
    /// 要約がある場合は「**最新の summary** ＋ `coversUpToSeq` **より後**の
    /// exchange」で組む。要約の本文は [`RestoredHistories::summaries`] へ分けて返し、
    /// 履歴の中には入れない（上の型解説を見よ）。
    ///
    /// # Errors
    /// セッションが存在しない、または読み込みに失敗した場合。
    pub fn restore_histories(
        &self,
        session_id: &str,
        history_turns: usize,
    ) -> CoreResult<RestoredHistories> {
        let mut latest_summary: BTreeMap<AgentId, (u64, String, u64)> = BTreeMap::new();
        let mut exchanges: BTreeMap<AgentId, Vec<(u64, String, String)>> = BTreeMap::new();

        for (seq, record) in self.records(session_id)? {
            match record {
                // 会話ログと使用量は履歴の入力ではない（Spec 39 D2 — `Turn` を
                // 読むと統計の記録が履歴へ混ざり、送信と保存が食い違う）。
                Record::Message(_) | Record::Turn(_) | Record::Assist(_) => {}
                Record::Exchange {
                    agent_id,
                    sent,
                    replied,
                } => exchanges
                    .entry(AgentId::new(agent_id))
                    .or_default()
                    .push((seq, sent, replied)),
                Record::Summary {
                    agent_id,
                    text,
                    covers_up_to_seq,
                } => {
                    let agent = AgentId::new(agent_id);
                    // 同じエージェントに複数あれば seq の大きいほうが現役。
                    let replace = latest_summary
                        .get(&agent)
                        .is_none_or(|(current, _, _)| seq > *current);
                    if replace {
                        latest_summary.insert(agent, (seq, text, covers_up_to_seq));
                    }
                }
            }
        }

        let mut restored = RestoredHistories::default();
        for (agent, mut turns) in exchanges {
            let covered = latest_summary
                .get(&agent)
                .map_or(0, |(_, _, covers)| covers.saturating_add(1));
            turns.retain(|(seq, _, _)| *seq >= covered);
            if turns.len() > history_turns {
                turns.drain(..turns.len() - history_turns);
            }
            if history_turns == 0 || turns.is_empty() {
                continue;
            }
            let mut history = Vec::with_capacity(turns.len() * 2);
            for (_, sent, replied) in turns {
                history.extend(exchange_pair(&sent, &replied));
            }
            restored.histories.insert(agent, history);
        }
        for (agent, (_, text, _)) in latest_summary {
            restored.summaries.insert(agent, text);
        }
        Ok(restored)
    }

    /// 最後に採番された `seq`。レコードが 1 件も無ければ `None`。
    ///
    /// 要約（Spec 12 P4）が `coversUpToSeq` を決めるのに使う。**要約を書く前に**
    /// 取ること — 書いた後だと自分自身を覆う要約になり、
    /// 「`coversUpToSeq` < 自身の seq」の不変条件が破れる。
    ///
    /// # Errors
    /// セッションが存在しない、または読み込みに失敗した場合。
    pub fn last_seq(&self, session_id: &str) -> CoreResult<Option<u64>> {
        self.ensure_exists(session_id)?;
        let txn = self.db.begin_read().map_err(|e| self.err("開始", e))?;
        let records = txn.open_table(RECORDS).map_err(|e| self.err("読み込み", e))?;
        let mut range = records
            .range((session_id, 0u64)..=(session_id, u64::MAX))
            .map_err(|e| self.err("読み込み", e))?;
        match range.next_back() {
            Some(entry) => {
                let (key, _) = entry.map_err(|e| self.err("読み込み", e))?;
                Ok(Some(key.value().1))
            }
            None => Ok(None),
        }
    }

    /// その個体の**最後の** `Record::Turn`（Spec 82 凍結 2 — 次のターンの節の材料）。
    ///
    /// 後ろから走査して、`agent_id` の一致する最初の 1 件で止まる。個体のターンは直列なので、
    /// 次のターンを組むときに引くとそれが直前のターン。他の個体・他の会話のターンは拾わない。
    ///
    /// # Errors
    /// セッションが存在しない、または読み込みに失敗した場合。
    pub fn last_turn_of(&self, session_id: &str, agent_id: &str) -> CoreResult<Option<TurnRecord>> {
        self.ensure_exists(session_id)?;
        let txn = self.db.begin_read().map_err(|e| self.err("開始", e))?;
        let records = txn.open_table(RECORDS).map_err(|e| self.err("読み込み", e))?;
        let range = records
            .range((session_id, 0u64)..=(session_id, u64::MAX))
            .map_err(|e| self.err("読み込み", e))?;
        for entry in range.rev() {
            let (_, value) = entry.map_err(|e| self.err("読み込み", e))?;
            if let Record::Turn(turn) = serde_json::from_slice::<Record>(value.value())?
                && turn.agent_id == agent_id
            {
                return Ok(Some(*turn));
            }
        }
        Ok(None)
    }

    /// 会話の中の発話を id で引く（Spec 90 — 図の根の依頼文）。後ろから探して最初の 1 件で止まる。
    ///
    /// # Errors
    /// セッションが存在しない、または読み込みに失敗した場合。
    pub fn message(&self, session_id: &str, message_id: &str) -> CoreResult<Option<AgentMessage>> {
        self.find_message_back(session_id, |message| (message.id == message_id).then(|| message.clone()))
    }

    /// その発話より後に利用者の発話があるか（Spec 90 S90-6）。**順は `seq`**（時刻ではない）。
    /// 発話が見つからなければ真。
    ///
    /// # Errors
    /// セッションが存在しない、または読み込みに失敗した場合。
    pub fn user_spoke_after(&self, session_id: &str, message_id: &str) -> CoreResult<bool> {
        let met = self.find_message_back(session_id, |message| {
            if message.id == message_id {
                Some(false)
            } else {
                (message.from == Endpoint::User).then_some(true)
            }
        })?;
        Ok(met.unwrap_or(true))
    }

    /// 発話を新しい順に見て、`pick` が値を返した最初の 1 件で止まる。
    fn find_message_back<T>(
        &self,
        session_id: &str,
        mut pick: impl FnMut(&AgentMessage) -> Option<T>,
    ) -> CoreResult<Option<T>> {
        self.ensure_exists(session_id)?;
        let txn = self.db.begin_read().map_err(|e| self.err("開始", e))?;
        let records = txn.open_table(RECORDS).map_err(|e| self.err("読み込み", e))?;
        let range = records
            .range((session_id, 0u64)..=(session_id, u64::MAX))
            .map_err(|e| self.err("読み込み", e))?;
        for entry in range.rev() {
            let (_, value) = entry.map_err(|e| self.err("読み込み", e))?;
            if let Record::Message(message) = serde_json::from_slice::<Record>(value.value())?
                && let Some(found) = pick(&message)
            {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    /// 次の候補の使用量を 1 件積む（Spec 90 S90-10）。会話のメタデータ（更新時刻・件数）は動かさない。
    ///
    /// # Errors
    /// セッションが存在しない（消えた会話の行を残さない）、または書き込みに失敗した場合。
    pub fn append_next_steps(&self, session_id: &str, record: &NextStepsRecord) -> CoreResult<()> {
        let payload = serde_json::to_vec(record)?;
        let txn = self.db.begin_write().map_err(|e| self.err("開始", e))?;
        {
            // 存在の確認と書き込みを 1 トランザクションで（間に会話が消えると孤児になる）。
            let sessions = txn.open_table(SESSIONS).map_err(|e| self.err("読み込み", e))?;
            if sessions.get(session_id).map_err(|e| self.err("読み込み", e))?.is_none() {
                return Err(CoreError::SessionNotFound(session_id.to_owned()));
            }
            let mut rows = txn.open_table(NEXT_STEPS).map_err(|e| self.err("書き込み", e))?;
            let next = {
                let mut range = rows
                    .range((session_id, 0u64)..=(session_id, u64::MAX))
                    .map_err(|e| self.err("読み込み", e))?;
                match range.next_back() {
                    Some(entry) => entry.map_err(|e| self.err("読み込み", e))?.0.value().1.saturating_add(1),
                    None => 0,
                }
            };
            rows.insert((session_id, next), payload.as_slice()).map_err(|e| self.err("書き込み", e))?;
        }
        txn.commit().map_err(|e| self.err("確定", e))
    }

    /// 会話の「次の候補」の使用量を古い順で全部返す（統計の材料）。
    ///
    /// # Errors
    /// 読み込みに失敗した場合。
    pub fn next_steps(&self, session_id: &str) -> CoreResult<Vec<NextStepsRecord>> {
        let txn = self.db.begin_read().map_err(|e| self.err("開始", e))?;
        let rows = txn.open_table(NEXT_STEPS).map_err(|e| self.err("読み込み", e))?;
        let mut out = Vec::new();
        for entry in rows
            .range((session_id, 0u64)..=(session_id, u64::MAX))
            .map_err(|e| self.err("読み込み", e))?
        {
            let (_, value) = entry.map_err(|e| self.err("読み込み", e))?;
            out.push(serde_json::from_slice(value.value())?);
        }
        Ok(out)
    }

    /// 分岐できる地点を古い順で返す（Spec 12 P3）。
    ///
    /// 候補は**ユーザー発話だけ**。返る [`ForkPoint::at_seq`] は
    /// **その発話の直前**（seq − 1）で、[`Self::fork_session`] へそのまま渡すと
    /// 「この依頼を出す直前の状態」が複製される。依頼そのものは
    /// [`ForkPoint::text`] で返し、入力欄へ差し戻して書き換えてもらう。
    ///
    /// **seq 0 の発話は候補にしない** — その手前まで複製すると空の会話になり、
    /// それは「新規チャット」と同じ操作になる。同じ結果へ 2 つの入口を作らない。
    ///
    /// # Errors
    /// セッションが存在しない、または読み込みに失敗した場合。
    pub fn fork_points(&self, session_id: &str) -> CoreResult<Vec<ForkPoint>> {
        let mut out = Vec::new();
        for (seq, record) in self.records(session_id)? {
            let Record::Message(message) = record else {
                continue;
            };
            if !matches!(message.from, Endpoint::User) {
                continue;
            }
            let Some(at_seq) = seq.checked_sub(1) else {
                continue;
            };
            let flattened = message
                .content
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            out.push(ForkPoint {
                at_seq,
                preview: flattened.chars().take(FORK_PREVIEW_CHARS).collect(),
                text: message.content.clone(),
                to: message.to.agent_id().cloned(),
                ts_ms: message.ts_ms,
            });
        }
        Ok(out)
    }

    /// `at_seq` **までを含めて**複製した新しいセッションを作る。
    ///
    /// **seq は振り直さない。** 振り直すと `summary.coversUpToSeq` が指す境界が
    /// ずれ、複製した側だけ要約の覆う範囲が変わる。元のセッションは不変のまま残る。
    ///
    /// # Errors
    /// 分岐元が存在しない、または書き込みに失敗した場合。
    pub fn fork_session(&self, source_id: &str, at_seq: u64) -> CoreResult<String> {
        let now = now_ms();
        let new_id = format!("{now}-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);

        let txn = self.db.begin_write().map_err(|e| self.err("開始", e))?;
        {
            let mut sessions = txn.open_table(SESSIONS).map_err(|e| self.err("書き込み", e))?;
            let source = {
                let guard = sessions
                    .get(source_id)
                    .map_err(|e| self.err("読み込み", e))?
                    .ok_or_else(|| CoreError::SessionNotFound(source_id.to_owned()))?;
                serde_json::from_slice::<SessionMeta>(guard.value())?
            };

            let mut records = txn.open_table(RECORDS).map_err(|e| self.err("書き込み", e))?;
            // 走査と書き込みを同じテーブルで交互にはできないので、いったん持ち上げる。
            // 実測で 10,000 件の複製が 55 ms（1 トランザクション）。
            let copied: Vec<(u64, Vec<u8>)> = {
                let range = records
                    .range((source_id, 0u64)..=(source_id, at_seq))
                    .map_err(|e| self.err("読み込み", e))?;
                let mut buf = Vec::new();
                for entry in range {
                    let (key, value) = entry.map_err(|e| self.err("読み込み", e))?;
                    buf.push((key.value().1, value.value().to_vec()));
                }
                buf
            };
            let record_count = copied.len() as u64;
            // 顔ぶれと発話数は写した範囲で数え直す（親と範囲が違う。Spec 79 改訂 3）。
            let decoded = copied
                .iter()
                .map(|(_, payload)| serde_json::from_slice::<Record>(payload))
                .collect::<Result<Vec<_>, _>>()?;
            let (participants, message_count) = count_records(&decoded);
            for (seq, payload) in copied {
                records
                    .insert((new_id.as_str(), seq), payload.as_slice())
                    .map_err(|e| self.err("書き込み", e))?;
            }

            let meta = SessionMeta {
                title: source.title,
                created_at: now,
                updated_at: now,
                parent_id: Some(source_id.to_owned()),
                forked_at_seq: Some(at_seq),
                record_count,
                participants: Some(participants),
                message_count: Some(message_count),
            };
            let encoded = serde_json::to_vec(&meta)?;
            sessions
                .insert(new_id.as_str(), encoded.as_slice())
                .map_err(|e| self.err("書き込み", e))?;
        }
        txn.commit().map_err(|e| self.err("確定", e))?;
        Ok(new_id)
    }

    /// セッションとそのレコードを消す。存在しなければ何もしない。
    ///
    /// メタデータとレコードを**同じトランザクション**で消す。分けると
    /// 「メタは消えたがレコードが残る」孤児が作れる（rev1 の fork がその形だった）。
    ///
    /// # Errors
    /// 書き込みに失敗した場合。
    pub fn delete_session(&self, session_id: &str) -> CoreResult<()> {
        let txn = self.db.begin_write().map_err(|e| self.err("開始", e))?;
        {
            let mut sessions = txn.open_table(SESSIONS).map_err(|e| self.err("書き込み", e))?;
            sessions
                .remove(session_id)
                .map_err(|e| self.err("書き込み", e))?;
            let mut records = txn.open_table(RECORDS).map_err(|e| self.err("書き込み", e))?;
            records
                .retain_in((session_id, 0u64)..=(session_id, u64::MAX), |_, _| false)
                .map_err(|e| self.err("書き込み", e))?;
            let mut next_steps = txn.open_table(NEXT_STEPS).map_err(|e| self.err("書き込み", e))?;
            next_steps
                .retain_in((session_id, 0u64)..=(session_id, u64::MAX), |_, _| false)
                .map_err(|e| self.err("書き込み", e))?;
        }
        txn.commit().map_err(|e| self.err("確定", e))?;
        Ok(())
    }

    /// セッションを JSONL で書き出し、書いたレコード数を返す。
    ///
    /// 1 行目はセッションのメタデータ（`{"session":{...}}`）、2 行目以降は
    /// `{"seq":N,"kind":"...",...}` の 1 レコード 1 行。**`kind` は 4 種別のまま**で、
    /// ヘッダ行は `kind` を持たない — `"kind":"message"` の grep が
    /// ヘッダに引っかからないようにするため。
    ///
    /// これが P1 の完了条件。redb はバイナリなので、この出口が無いと
    /// 診断が grep できなくなる。
    ///
    /// # Errors
    /// セッションが存在しない、読み込みに失敗した、または書き出しに失敗した場合。
    pub fn export_session(&self, session_id: &str, out: &mut dyn Write) -> CoreResult<u64> {
        let meta = self
            .session_meta(session_id)?
            .ok_or_else(|| CoreError::SessionNotFound(session_id.to_owned()))?;

        let header = serde_json::json!({
            "session": { "id": session_id, "meta": meta },
        });
        writeln!(out, "{header}").map_err(|e| self.err("書き出し", e))?;

        let mut written = 0u64;
        for (seq, record) in self.records(session_id)? {
            let line = serde_json::to_string(&ExportLine { seq, record: &record })?;
            writeln!(out, "{line}").map_err(|e| self.err("書き出し", e))?;
            written += 1;
        }
        Ok(written)
    }

    /// [`Self::export_session`] の結果をファイルへ書く。
    ///
    /// **存在を確かめてからファイルを作る**（2026-10-30 の監査 5）。先に `File::create` すると、
    /// 居ないセッションでも空のファイルを作り、既存のファイルなら 0 バイトに切り詰めてから
    /// `SessionNotFound` を返す — 失敗する呼び出しがディスクに触っていた。
    ///
    /// # Errors
    /// セッションが存在しない、またはファイルを作れない・書けない場合。
    pub fn export_session_to_file(&self, session_id: &str, path: impl AsRef<Path>) -> CoreResult<u64> {
        self.ensure_exists(session_id)?;
        let path = path.as_ref();
        let mut file = std::fs::File::create(path).map_err(|err| CoreError::SessionStore {
            path: path.display().to_string(),
            operation: "書き出し",
            reason: err.to_string(),
        })?;
        self.export_session(session_id, &mut file)
    }

    /// 会話の名前を書き換え、書いた結果の表題を返す（Spec 79 D3・改訂 6）。
    ///
    /// 前後の空白を落とした結果が空でなければその名前を書く — [`SESSION_TITLE_MAX_CHARS`] 字
    /// （`chars().count()`）を超えるか改行を含めば [`CoreError::InvalidSessionTitle`] で何も書かない。
    /// 空なら**レコードから自動の表題を組み直す**（[`auto_title`] の規則で最初の依頼。まだ無ければ空）。
    ///
    /// **`updatedAt` は変えない** — 整理のための改名で一覧の先頭へ上がらないように。
    /// 「手で付けたか」の印は持たない（`append` の自動の表題は `title` が空のときだけ動くので、
    /// 手で付けた名前は上書きされない）。
    ///
    /// # Errors
    /// 名前が検査に落ちた、セッションが存在しない、または書き込みに失敗した場合。
    pub fn rename_session(&self, session_id: &str, title: &str) -> CoreResult<String> {
        let trimmed = title.trim();
        let chars = trimmed.chars().count();
        let has_newline = trimmed.contains(['\n', '\r']);
        if has_newline || chars > SESSION_TITLE_MAX_CHARS {
            return Err(CoreError::InvalidSessionTitle {
                chars,
                max: SESSION_TITLE_MAX_CHARS,
                has_newline,
            });
        }
        let txn = self.db.begin_write().map_err(|e| self.err("開始", e))?;
        let written;
        {
            let mut sessions = txn.open_table(SESSIONS).map_err(|e| self.err("書き込み", e))?;
            let mut meta = {
                let guard = sessions
                    .get(session_id)
                    .map_err(|e| self.err("読み込み", e))?
                    .ok_or_else(|| CoreError::SessionNotFound(session_id.to_owned()))?;
                serde_json::from_slice::<SessionMeta>(guard.value())?
            };
            meta.title = if trimmed.is_empty() {
                let records = txn.open_table(RECORDS).map_err(|e| self.err("読み込み", e))?;
                self.first_auto_title(&records, session_id)?
            } else {
                trimmed.to_owned()
            };
            written = meta.title.clone();
            let encoded = serde_json::to_vec(&meta)?;
            sessions
                .insert(session_id, encoded.as_slice())
                .map_err(|e| self.err("書き込み", e))?;
        }
        txn.commit().map_err(|e| self.err("確定", e))?;
        Ok(written)
    }

    /// レコードを頭から読み、[`auto_title`] が最初に表題を返したものを使う。無ければ空。
    fn first_auto_title<T: ReadableTable<(&'static str, u64), &'static [u8]>>(
        &self,
        records: &T,
        session_id: &str,
    ) -> CoreResult<String> {
        let range = records
            .range((session_id, 0u64)..=(session_id, u64::MAX))
            .map_err(|e| self.err("読み込み", e))?;
        for entry in range {
            let (_, value) = entry.map_err(|e| self.err("読み込み", e))?;
            if let Some(title) = auto_title(&serde_json::from_slice::<Record>(value.value())?) {
                return Ok(title);
            }
        }
        Ok(String::new())
    }

    /// 表題が空のまま依頼を持つ会話に表題を付ける。[`Self::open`] の直後に 1 回。
    ///
    /// 2026-12-04 より前の [`auto_title`] は `from = User` の発話しか見ず、予定（System → Agent）や
    /// MCP の扉（External → Agent）から始まった会話は名前が付かないまま残った。**空の表題は「自動」の
    /// 意味**（改名で空に戻すとレコードから組み直す）なので、ここで埋めてよい。手で付けた名前は
    /// 空ではないので触らない。対象はレコードを持つ空の表題の会話だけで、依頼を 1 件も持たない会話は
    /// 起動のたびに読み直す（数は少なく、読み直すほうが「読んだか」の印を持つより単純）。
    /// **失敗した会話は WARN 1 行で空のまま残し、起動は止めない。**
    fn fill_missing_titles(&self) {
        let pending: Vec<String> = match self.list_sessions() {
            Ok(list) => list
                .into_iter()
                .filter(|summary| summary.meta.title.is_empty() && summary.meta.record_count > 0)
                .map(|summary| summary.id)
                .collect(),
            Err(err) => {
                note!("WARN session store: 表題を付ける前に会話の一覧を読めませんでした — {err}");
                return;
            }
        };
        let mut titled = 0usize;
        for id in &pending {
            match self.fill_title(id) {
                Ok(true) => titled += 1,
                Ok(false) => {}
                Err(err) => note!(
                    "WARN session store: 会話 `{id}` に表題を付けられませんでした（次に開くとき付け直します）— {err}"
                ),
            }
        }
        if titled > 0 {
            note!("session store: titled sessions={titled}/{}", pending.len());
        }
    }

    /// 1 つの会話の表題をレコードから組み、空でなければ書く。書いたら `true`。
    fn fill_title(&self, session_id: &str) -> CoreResult<bool> {
        let txn = self.db.begin_write().map_err(|e| self.err("開始", e))?;
        {
            let mut sessions = txn.open_table(SESSIONS).map_err(|e| self.err("書き込み", e))?;
            let mut meta = {
                let guard = sessions
                    .get(session_id)
                    .map_err(|e| self.err("読み込み", e))?
                    .ok_or_else(|| CoreError::SessionNotFound(session_id.to_owned()))?;
                serde_json::from_slice::<SessionMeta>(guard.value())?
            };
            if !meta.title.is_empty() {
                return Ok(false);
            }
            let records = txn.open_table(RECORDS).map_err(|e| self.err("読み込み", e))?;
            let title = self.first_auto_title(&records, session_id)?;
            if title.is_empty() {
                return Ok(false);
            }
            meta.title = title;
            let encoded = serde_json::to_vec(&meta)?;
            sessions
                .insert(session_id, encoded.as_slice())
                .map_err(|e| self.err("書き込み", e))?;
        }
        txn.commit().map_err(|e| self.err("確定", e))?;
        Ok(true)
    }

    /// 顔ぶれと発話数を持たない会話を数えて埋める（Spec 79 改訂 4）。[`Self::open`] の直後に 1 回。
    ///
    /// 欄の無い会話は 2 種類 — この版より前に作られた会話と、旧版（v0.7.4 以前）が `append` で
    /// メタを書き直して欄を消した会話。どちらも数え直せる値なので、レコードから組み直す。
    /// **失敗した会話は WARN 1 行で `None` のまま残し、起動は止めない**（次に開くとき数え直す）。
    fn fill_missing_counts(&self) {
        let pending: Vec<String> = match self.list_sessions() {
            Ok(list) => list
                .into_iter()
                .filter(|summary| summary.meta.needs_count())
                .map(|summary| summary.id)
                .collect(),
            Err(err) => {
                note!("WARN session store: 顔ぶれと発話数を数える前に会話の一覧を読めませんでした — {err}");
                return;
            }
        };
        if pending.is_empty() {
            return;
        }
        let mut filled = 0usize;
        for id in &pending {
            match self.fill_counts(id) {
                Ok(()) => filled += 1,
                Err(err) => note!(
                    "WARN session store: 会話 `{id}` の顔ぶれと発話数を数えられませんでした（次に開くとき数え直します）— {err}"
                ),
            }
        }
        note!("session store: counted sessions={filled}/{}", pending.len());
    }

    /// 1 つの会話の顔ぶれと発話数をレコードから数え、メタへ書く（読みと書きは同じトランザクション）。
    fn fill_counts(&self, session_id: &str) -> CoreResult<()> {
        let txn = self.db.begin_write().map_err(|e| self.err("開始", e))?;
        {
            let mut sessions = txn.open_table(SESSIONS).map_err(|e| self.err("書き込み", e))?;
            let mut meta = {
                let guard = sessions
                    .get(session_id)
                    .map_err(|e| self.err("読み込み", e))?
                    .ok_or_else(|| CoreError::SessionNotFound(session_id.to_owned()))?;
                serde_json::from_slice::<SessionMeta>(guard.value())?
            };
            if !meta.needs_count() {
                return Ok(());
            }
            let records = txn.open_table(RECORDS).map_err(|e| self.err("読み込み", e))?;
            let mut decoded = Vec::new();
            for entry in records
                .range((session_id, 0u64)..=(session_id, u64::MAX))
                .map_err(|e| self.err("読み込み", e))?
            {
                let (_, value) = entry.map_err(|e| self.err("読み込み", e))?;
                decoded.push(serde_json::from_slice::<Record>(value.value())?);
            }
            let (participants, message_count) = count_records(&decoded);
            meta.participants = Some(participants);
            meta.message_count = Some(message_count);
            let encoded = serde_json::to_vec(&meta)?;
            sessions
                .insert(session_id, encoded.as_slice())
                .map_err(|e| self.err("書き込み", e))?;
        }
        txn.commit().map_err(|e| self.err("確定", e))?;
        Ok(())
    }

    /// メタデータを丸ごと差し替える（新規作成にも使う）。
    fn put_meta(&self, session_id: &str, meta: &SessionMeta) -> CoreResult<()> {
        let encoded = serde_json::to_vec(meta)?;
        let txn = self.db.begin_write().map_err(|e| self.err("開始", e))?;
        {
            let mut sessions = txn.open_table(SESSIONS).map_err(|e| self.err("書き込み", e))?;
            sessions
                .insert(session_id, encoded.as_slice())
                .map_err(|e| self.err("書き込み", e))?;
        }
        txn.commit().map_err(|e| self.err("確定", e))?;
        Ok(())
    }

    /// 存在しないセッションを読もうとしたら、空ではなく失敗として返す。
    fn ensure_exists(&self, session_id: &str) -> CoreResult<()> {
        if self.session_meta(session_id)?.is_none() {
            return Err(CoreError::SessionNotFound(session_id.to_owned()));
        }
        Ok(())
    }

    /// 保存先の失敗を、どの段で落ちたかを添えて包む。
    fn err(&self, operation: &'static str, reason: impl std::fmt::Display) -> CoreError {
        CoreError::SessionStore {
            path: self.path.display().to_string(),
            operation,
            reason: reason.to_string(),
        }
    }
}

/// 書き出し 1 行の形。`seq` の後ろに [`Record`] を平らに展開する。
#[derive(Serialize)]
struct ExportLine<'a> {
    /// レコードの seq。
    seq: u64,
    /// レコード本体。`kind` を含めて同じ階層へ展開される。
    #[serde(flatten)]
    record: &'a Record,
}

/// 会話の最初の依頼から表題を作る。依頼でなければ `None`。
///
/// 依頼 = 利用者の発話（`from = User`）・MCP の扉の依頼（`from = External`）・サーヴァントへ届いた
/// System の配送（予定・承認の続行。`from = System, to = Agent`）。**System → User の通知（入退室・
/// エラー）とサーヴァントの発話は依頼ではない**ので表題にしない。2026-12-04 までは `User` だけを
/// 見ており、予定から始まった会話は発話があっても名前が付かなかった。
///
/// 改行は空白へ潰す。一覧は 1 行で並ぶので、改行が入ると表題が崩れる。
fn auto_title(record: &Record) -> Option<String> {
    let Record::Message(message) = record else {
        return None;
    };
    let is_request = matches!(
        (&message.from, &message.to),
        (Endpoint::User | Endpoint::External { .. }, _) | (Endpoint::System, Endpoint::Agent { .. })
    );
    if !is_request {
        return None;
    }
    let flattened = message.content.split_whitespace().collect::<Vec<_>>().join(" ");
    if flattened.is_empty() {
        return None;
    }
    Some(flattened.chars().take(TITLE_MAX_CHARS).collect())
}

/// unix でだけ所有者専用の権限へ絞る。
///
/// **Windows では何もしない。** `{workspace}` は `%APPDATA%` 配下で既にユーザー私有の
/// ACL 下にあり、POSIX 権限の API も無い。ここで chmod しようとするほうがバグになる。
/// 失敗しても保存は続ける — 権限を絞れないことは、会話を保存しない理由にならない。
#[cfg(unix)]
fn restrict_to_owner(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
}

/// unix 以外では何もしない。
#[cfg(not(unix))]
fn restrict_to_owner(_path: &Path, _mode: u32) {}

#[cfg(test)]
mod tests {
    /// **この版より前に書かれた `turn` レコードが読める**（Spec 40 P3）。
    ///
    /// `cache_write` / `cache_write_1h` は `v0.1.8`〜`v0.1.9` のレコードに無い。
    /// `#[serde(default)]` が無ければ**その会話の統計が丸ごと開けなくなる**
    /// （Spec 39 が凍結した互換の向き — 新しい版は古い記録を読めること）。
    ///
    /// **0 は「書き込みが無かった」ではなく「記録していなかった」。** 画面が
    /// この版より前の会話で内訳を主張しないのは、この 0 の意味が違うから。
    #[test]
    fn a_turn_record_written_before_this_version_still_deserializes() {
        let old = r#"{
            "agentId": "agent_1", "tsMs": 1, "hop": 0, "rounds": 1, "waves": 0,
            "stop": { "kind": "completed" },
            "prompt": 100, "cached": 80, "completion": 20, "reasoning": 0,
            "model": "m", "backend": "b", "elapsedMs": 5
        }"#;
        let rec: super::TurnRecord = serde_json::from_str(old).expect("旧レコードが読めること");
        assert_eq!(rec.prompt, 100);
        assert_eq!(rec.cache_write, 0, "欄が無ければ 0");
        assert_eq!(rec.cache_write_1h, 0);
    }

    use super::*;
    use crate::llm::Role;

    /// **開いている保存先をもう一度開くと `SessionStoreLocked`**（Spec 64 D3）。
    /// 同じプロセスの別ハンドルでも別プロセスと同じ値が返る（redb は区別しない —
    /// P0 実測）。相手が閉じれば開ける。
    #[test]
    fn opening_an_open_store_again_is_locked_not_failed() {
        let dir = TempDir::new();
        let path = dir.0.join("sessions.redb");
        let first = SessionStore::open(&path).expect("1 回目は開ける");
        let second = SessionStore::open(&path);
        let err = second.expect_err("2 回目は開けない");
        assert!(
            matches!(err, CoreError::SessionStoreLocked { .. }),
            "別の variant で返る: {err}"
        );
        assert_eq!(err.code(), "SESSION_STORE_LOCKED");
        drop(first);
        SessionStore::open(&path).expect("相手が閉じれば開ける");
    }

    /// テスト用の一時フォルダ。redb のファイルを開いたまま消せないので、
    /// `SessionStore` を先に落としてから片付ける。
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "fuseforks-session-{}",
                uuid::Uuid::new_v4().simple()
            ));
            std::fs::create_dir_all(&path).expect("一時フォルダを作れること");
            Self(path)
        }

        fn db(&self) -> PathBuf {
            self.0.join("sessions.redb")
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn user_message(text: &str) -> AgentMessage {
        AgentMessage::new(
            Endpoint::User,
            Endpoint::Agent {
                id: AgentId::new("agent_01"),
            },
            text,
            0,
        )
    }

    fn agent() -> AgentId {
        AgentId::new("agent_01")
    }

    #[test]
    fn seq_starts_at_zero_and_increases_monotonically() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).expect("開けること");
        let id = store.create_session(None).expect("作れること");

        let first = store
            .append(&id, &Record::message(user_message("最初")))
            .expect("積めること");
        let second = store
            .append(&id, &Record::exchange(&agent(), "送った", "返った"))
            .expect("積めること");

        assert_eq!(first, 0, "seq は 0 から始まる");
        assert_eq!(second, 1, "種別が違っても同じ採番を共有する");
        assert_eq!(
            store.session_meta(&id).unwrap().unwrap().record_count,
            2,
            "件数はレコードと同じトランザクションで更新される"
        );
    }

    /// 表題は最初の**ユーザー**発話から採る。エージェント同士の発話では変わらない。
    #[test]
    fn title_comes_from_the_first_user_message_only() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).expect("開けること");
        let id = store.create_session(None).expect("作れること");

        let from_agent = AgentMessage::new(
            Endpoint::Agent { id: agent() },
            Endpoint::User,
            "エージェントの独り言",
            0,
        );
        store.append(&id, &Record::message(from_agent)).unwrap();
        assert_eq!(
            store.session_meta(&id).unwrap().unwrap().title,
            "",
            "ユーザー発話でなければ表題は付かない"
        );

        store
            .append(&id, &Record::message(user_message("あいうえお".repeat(10).as_str())))
            .unwrap();
        let title = store.session_meta(&id).unwrap().unwrap().title;
        assert_eq!(title.chars().count(), TITLE_MAX_CHARS, "文字数で切る（バイトではない）");

        store
            .append(&id, &Record::message(user_message("2 回目の発話")))
            .unwrap();
        assert_eq!(
            store.session_meta(&id).unwrap().unwrap().title,
            title,
            "一度決まった表題は後の発話で上書きしない"
        );
    }

    /// 利用者が一度も話していない会話も、サーヴァントへ届いた最初の依頼から表題が付く
    /// （予定の配送 = System → Agent / MCP の扉 = External → Agent）。System → User の通知は
    /// 依頼ではないので表題にしない。
    #[test]
    fn title_comes_from_the_first_request_to_a_servant() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).expect("開けること");

        let scheduled = store.create_session(None).unwrap();
        store
            .append(&scheduled, &Record::message(AgentMessage::new(
                Endpoint::System,
                Endpoint::User,
                "ザリが入室しました",
                0,
            )))
            .unwrap();
        assert_eq!(store.session_meta(&scheduled).unwrap().unwrap().title, "", "通知は表題にしない");
        store
            .append(&scheduled, &Record::message(AgentMessage::new(
                Endpoint::System,
                Endpoint::Agent { id: agent() },
                "【定期実行: 朝の確認】\n株価を調べて",
                0,
            )))
            .unwrap();
        assert_eq!(
            store.session_meta(&scheduled).unwrap().unwrap().title,
            "【定期実行: 朝の確認】 株価を調べて"
        );

        let external = store.create_session(None).unwrap();
        store
            .append(&external, &Record::message(AgentMessage::new(
                Endpoint::External { client: "claude-code".to_owned() },
                Endpoint::Agent { id: agent() },
                "外からの依頼",
                0,
            )))
            .unwrap();
        assert_eq!(store.session_meta(&external).unwrap().unwrap().title, "外からの依頼");
    }

    /// 規則を広げる前に書かれた会話（表題が空のまま依頼を持つ）は、開いた直後に埋まる。
    /// 空の表題は「自動」の意味なので（改名で空に戻すと組み直す）、埋めてよい。
    #[test]
    fn an_untitled_conversation_with_a_request_is_titled_on_open() {
        let dir = TempDir::new();
        let id;
        {
            let store = SessionStore::open(dir.db()).unwrap();
            id = store.create_session(None).unwrap();
            store
                .append(&id, &Record::message(AgentMessage::new(
                    Endpoint::System,
                    Endpoint::Agent { id: agent() },
                    "【定期実行: 検収】 確かめて",
                    0,
                )))
                .unwrap();
            let mut meta = store.session_meta(&id).unwrap().unwrap();
            meta.title = String::new();
            store.put_meta(&id, &meta).unwrap();
        }
        let store = SessionStore::open(dir.db()).unwrap();
        assert_eq!(store.session_meta(&id).unwrap().unwrap().title, "【定期実行: 検収】 確かめて");
    }

    fn sample_turn(stop: TurnStop) -> TurnRecord {
        TurnRecord {
            agent_id: "agent_01".to_owned(),
            ts_ms: 1_000,
            hop: 0,
            rounds: 1,
            waves: 0,
            stop,
            prompt: 10,
            cached: 3,
            completion: 4,
            reasoning: 1,
            cache_write: 0,
            cache_write_1h: 0,
            model: "mock-model".to_owned(),
            backend: "plain".to_owned(),
            elapsed_ms: 12,
            message_id: None,
            root_id: None,
            parent_id: None,
            via: None,
            plan_wave: None,
            tools: Vec::new(),
            tools_dropped: 0,
            steered: Vec::new(),
            handed_to: Vec::new(),
            estimated_calls: 0,
        }
    }

    /// その個体の最後のターンだけを引く（Spec 82 凍結 2）。他の個体のターンと、
    /// ターンの後に書かれた発話・往復を飛ばす。
    #[test]
    fn last_turn_of_returns_the_latest_turn_of_that_agent_only() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).expect("開けること");
        let id = store.create_session(None).expect("作れること");
        assert_eq!(store.last_turn_of(&id, "agent_01").unwrap(), None, "ターンが無ければ None");

        let mut first = sample_turn(TurnStop::Completed);
        first.model = "1 回目".to_owned();
        store.append(&id, &Record::turn(first)).unwrap();
        let mut second = sample_turn(TurnStop::Completed);
        second.model = "2 回目".to_owned();
        store.append(&id, &Record::turn(second)).unwrap();
        let mut other = sample_turn(TurnStop::Completed);
        other.agent_id = "agent_02".to_owned();
        store.append(&id, &Record::turn(other)).unwrap();
        store
            .append(&id, &Record::exchange(&agent(), "送った", "返った"))
            .unwrap();
        store.append(&id, &Record::message(user_message("次"))).unwrap();

        let latest = store.last_turn_of(&id, "agent_01").unwrap().expect("ある");
        assert_eq!(latest.model, "2 回目");
        assert_eq!(store.last_turn_of(&id, "agent_02").unwrap().unwrap().agent_id, "agent_02");
        assert_eq!(store.last_turn_of(&id, "agent_03").unwrap(), None);

        let other_session = store.create_session(None).expect("作れること");
        assert_eq!(
            store.last_turn_of(&other_session, "agent_01").unwrap(),
            None,
            "別の会話のターンは拾わない"
        );
    }

    /// **`Turn` は履歴の入力にならない**（Spec 39 D2）。復元・末尾の会話ログ・
    /// 分岐点のどれにも現れず、seq は他の種別と同じ列で振られ、fork は seq 込みで
    /// 複製する（分岐先にも分岐点までの turn が残る — その会話の文脈を作った費用）。
    #[test]
    fn turn_records_are_stored_but_never_enter_histories_or_fork_points() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).expect("開けること");
        let id = store.create_session(None).expect("作れること");

        store.append(&id, &Record::message(user_message("依頼"))).unwrap();
        store
            .append(&id, &Record::exchange(&agent(), "送った", "返った"))
            .unwrap();
        let turn_seq = store
            .append(&id, &Record::turn(sample_turn(TurnStop::Completed)))
            .unwrap();
        assert_eq!(turn_seq, 2, "seq は 4 種別で 1 つの列");
        store
            .append(
                &id,
                &Record::turn(sample_turn(TurnStop::Failed {
                    code: "LLM_OUTPUT_TRUNCATED".into(),
                })),
            )
            .unwrap();

        store.append(&id, &Record::message(user_message("2 回目"))).unwrap();

        let restored = store.restore_histories(&id, 8).unwrap();
        assert_eq!(
            restored.histories[&agent()].len(),
            2,
            "履歴は exchange 1 往復 = 2 メッセージだけ（turn は入らない）"
        );
        assert_eq!(store.tail_messages(&id, 10).unwrap().len(), 2, "会話ログは message だけ");
        let forks = store.fork_points(&id).unwrap();
        assert_eq!(forks.len(), 1, "分岐点は 2 通目のユーザー発話だけ（先頭は分岐点にならず、turn も加わらない）");
        assert_eq!(forks[0].at_seq, 3, "直前 = 2 つ目の turn の seq。turn は候補ではないが座標には数える");

        // 保存はされている（5 件）。読み戻しで型が保たれる。
        let records = store.records(&id).unwrap();
        assert_eq!(records.len(), 5);
        let turns: Vec<&TurnRecord> = records
            .iter()
            .filter_map(|(_, r)| match r {
                Record::Turn(t) => Some(t.as_ref()),
                _ => None,
            })
            .collect();
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].stop, TurnStop::Completed);
        assert_eq!(
            turns[1].stop,
            TurnStop::Failed {
                code: "LLM_OUTPUT_TRUNCATED".into()
            }
        );

        // fork は seq 込みで複製する（inclusive）。
        let forked = store.fork_session(&id, 2).unwrap();
        let forked_records = store.records(&forked).unwrap();
        assert_eq!(forked_records.len(), 3, "seq 0..=2 = message / exchange / turn");
        assert!(
            matches!(forked_records[2].1, Record::Turn(_)),
            "分岐先にも分岐点までの turn が残る"
        );

        // ワイヤ形（JSON）: kind タグと camelCase。旧い 3 種別の形は変えない。
        let json = serde_json::to_value(Record::turn(sample_turn(TurnStop::Repeat {
            tool: "grep".into(),
        })))
        .unwrap();
        assert_eq!(json["kind"], "turn");
        assert_eq!(json["agentId"], "agent_01");
        assert_eq!(json["elapsedMs"], 12);
        assert_eq!(json["stop"]["kind"], "repeat");
        assert_eq!(json["stop"]["tool"], "grep");
    }

    /// Spec 80 の 7 欄（凍結 5）— 旧い記録は欄なしで読め（省略 = 記録していない）、新しい記録は
    /// 欄を知らない型（v0.7.5 の `TurnRecord` の写し）でも読め、`fork_session` の後も欄が残る。
    #[test]
    fn causal_fields_are_additive_and_survive_a_fork() {
        use crate::causal::{ToolSpan, ToolSpanState, TurnVia};
        // 旧い記録（欄なし）。
        let old = r#"{
            "agentId": "agent_1", "tsMs": 1, "hop": 0, "rounds": 1, "waves": 0,
            "stop": { "kind": "completed" },
            "prompt": 1, "cached": 0, "completion": 1, "reasoning": 0,
            "model": "m", "backend": "b", "elapsedMs": 5
        }"#;
        let rec: TurnRecord = serde_json::from_str(old).unwrap();
        assert_eq!((rec.message_id, rec.root_id, rec.via), (None, None, None));
        assert!(rec.tools.is_empty());
        assert_eq!(rec.tools_dropped, 0);

        let mut turn = sample_turn(TurnStop::Completed);
        turn.message_id = Some("m1".into());
        turn.root_id = Some("m0".into());
        turn.parent_id = Some("m0".into());
        turn.via = Some(TurnVia::Plan);
        turn.plan_wave = Some(2);
        turn.tools = vec![ToolSpan {
            name: "plan".into(),
            round: 1,
            start_ms: 3,
            elapsed_ms: 40,
            state: ToolSpanState::Ok,
            children: vec!["c1".into(), "c2".into()],
        }];
        turn.tools_dropped = 1;

        // 欄を知らない型（v0.7.5 の写し。`deny_unknown_fields` を持たない）で読める。
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        #[allow(dead_code)]
        struct V075Turn {
            agent_id: String,
            ts_ms: u64,
            elapsed_ms: u64,
        }
        let json = serde_json::to_string(&turn).unwrap();
        let older: V075Turn = serde_json::from_str(&json).expect("旧い版の型で読めること");
        assert_eq!(older.agent_id, "agent_01");
        assert!(json.contains("\"via\":\"plan\"") && json.contains("\"planWave\":2"));

        // 書いて、分岐して、欄が残る。
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).unwrap();
        let id = store.create_session(None).unwrap();
        store.append(&id, &Record::turn(turn.clone())).unwrap();
        let forked = store.fork_session(&id, 0).unwrap();
        let back: Vec<TurnRecord> = store
            .records(&forked)
            .unwrap()
            .into_iter()
            .filter_map(|(_, r)| match r {
                Record::Turn(t) => Some(*t),
                _ => None,
            })
            .collect();
        assert_eq!(back, vec![turn]);
    }

    /// `TurnStop::log_label` は `turn:` 行の `stop=` と 1 対 1（行とレコードで同じ値）。
    #[test]
    fn turn_stop_log_labels_match_the_turn_line() {
        assert_eq!(TurnStop::Completed.log_label(), "-");
        assert_eq!(TurnStop::Repeat { tool: "fd".into() }.log_label(), "repeat:fd");
        assert_eq!(TurnStop::ToolLimit.log_label(), "tool_limit");
        assert_eq!(
            TurnStop::Failed { code: "X".into() }.log_label(),
            "failed:X"
        );
        assert!(!TurnStop::Completed.is_failure());
        assert!(!TurnStop::ToolLimit.is_failure());
        assert!(TurnStop::Failed { code: "X".into() }.is_failure());
        assert!(TurnStop::Interrupted.is_failure());
        assert!(TurnStop::ReserveShort.is_failure());
    }

    /// 滑る窓はロード時に適用する。**窓を広げたら過去が戻る**ことがこの設計の要点。
    #[test]
    fn sliding_window_is_reapplied_at_load_time() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).expect("開けること");
        let id = store.create_session(None).expect("作れること");
        for i in 0..10 {
            store
                .append(
                    &id,
                    &Record::exchange(&agent(), format!("送信 {i}"), format!("応答 {i}")),
                )
                .unwrap();
        }

        let narrow = store.restore_histories(&id, 2).unwrap();
        let history = &narrow.histories[&agent()];
        assert_eq!(history.len(), 4, "2 往復 = 4 メッセージ");
        assert_eq!(history[0].content, "送信 8", "残るのは新しいほう");

        let wide = store.restore_histories(&id, 8).unwrap();
        assert_eq!(
            wide.histories[&agent()].len(),
            16,
            "窓を広げると過去が戻る（保存時に切っていない証拠）"
        );

        let none = store.restore_histories(&id, 0).unwrap();
        assert!(none.histories.is_empty(), "窓 0 は履歴なし（push_exchange と同じ）");
    }

    /// 復元は「最新の summary ＋ coversUpToSeq **より後**の exchange」で組む。
    #[test]
    fn restore_uses_the_latest_summary_and_only_later_exchanges() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).expect("開けること");
        let id = store.create_session(None).expect("作れること");

        for i in 0..4 {
            store
                .append(&id, &Record::exchange(&agent(), format!("古い {i}"), "はい"))
                .unwrap();
        }
        // seq 4 の要約が seq 0〜3 を覆う。
        let summary_seq = store
            .append(&id, &Record::summary(&agent(), "前半の要約", 3))
            .unwrap();
        assert!(3 < summary_seq, "coversUpToSeq は自身の seq より小さい");
        for i in 0..2 {
            store
                .append(&id, &Record::exchange(&agent(), format!("新しい {i}"), "はい"))
                .unwrap();
        }

        let restored = store.restore_histories(&id, 8).unwrap();
        let history = &restored.histories[&agent()];
        assert_eq!(history.len(), 4, "要約が覆った 4 往復は履歴に入らない");
        assert_eq!(history[0].content, "新しい 0");
        assert_eq!(
            restored.summaries[&agent()], "前半の要約",
            "要約は履歴ではなく別の口から返る"
        );
        assert!(
            history.iter().all(|m| m.content != "前半の要約"),
            "履歴に summary 専用の席を作らない（#45 の規律）"
        );
    }

    /// 要約の要約: 新しいほうだけが現役で、古い要約は痕跡として残る。
    #[test]
    fn only_the_newest_summary_is_used_for_restore() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).expect("開けること");
        let id = store.create_session(None).expect("作れること");

        store.append(&id, &Record::exchange(&agent(), "1 番目", "はい")).unwrap();
        store.append(&id, &Record::summary(&agent(), "古い要約", 0)).unwrap();
        store.append(&id, &Record::exchange(&agent(), "2 番目", "はい")).unwrap();
        store.append(&id, &Record::summary(&agent(), "新しい要約", 2)).unwrap();
        store.append(&id, &Record::exchange(&agent(), "3 番目", "はい")).unwrap();

        let restored = store.restore_histories(&id, 8).unwrap();
        assert_eq!(restored.summaries[&agent()], "新しい要約");
        assert_eq!(restored.histories[&agent()][0].content, "3 番目");
        assert_eq!(
            store.records(&id).unwrap().len(),
            5,
            "古い要約もレコードとしては消えない"
        );
    }

    /// 空の発言は復元時も目印へ置き換える（failures.md #29 の保存側）。
    #[test]
    fn empty_utterances_become_placeholders_on_restore() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).expect("開けること");
        let id = store.create_session(None).expect("作れること");
        store.append(&id, &Record::exchange(&agent(), "  ", "")).unwrap();

        let restored = store.restore_histories(&id, 8).unwrap();
        let history = &restored.histories[&agent()];
        assert_eq!(history[0].content, "（発言なし）");
        assert_eq!(history[1].content, "（発言なし）");
        assert_eq!(history[0].role, Role::User);
        assert_eq!(history[1].role, Role::Assistant);
    }

    /// 飛行中に落ちた形（message はあるが exchange が無い）は**正しい記録**。
    #[test]
    fn a_message_without_an_exchange_shows_but_does_not_enter_history() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).expect("開けること");
        let id = store.create_session(None).expect("作れること");
        store
            .append(&id, &Record::message(user_message("返事が返らなかった依頼")))
            .unwrap();

        assert_eq!(store.tail_messages(&id, 100).unwrap().len(), 1, "画面には出す");
        assert!(
            store.restore_histories(&id, 8).unwrap().histories.is_empty(),
            "履歴には入れない"
        );
    }

    /// 会話ログの末尾だけを読む。exchange / summary は混ざらない。
    #[test]
    fn tail_messages_returns_the_newest_in_chronological_order() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).expect("開けること");
        let id = store.create_session(None).expect("作れること");
        for i in 0..5 {
            store
                .append(&id, &Record::message(user_message(&format!("発話 {i}"))))
                .unwrap();
            store.append(&id, &Record::exchange(&agent(), "送信", "応答")).unwrap();
        }

        let tail = store.tail_messages(&id, 2).unwrap();
        assert_eq!(tail.len(), 2);
        assert_eq!(tail[0].content, "発話 3", "古い順で返る");
        assert_eq!(tail[1].content, "発話 4");
    }

    /// fork は `at_seq` を**含めて**複製し、元は不変のまま残る。seq も振り直さない。
    #[test]
    fn fork_copies_up_to_and_including_at_seq_and_leaves_the_source_untouched() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).expect("開けること");
        let id = store.create_session(None).expect("作れること");
        for i in 0..5 {
            store
                .append(&id, &Record::exchange(&agent(), format!("送信 {i}"), "はい"))
                .unwrap();
        }

        let forked = store.fork_session(&id, 2).expect("分岐できること");
        let copied = store.records(&forked).unwrap();
        assert_eq!(copied.len(), 3, "at_seq を含めて 0・1・2 の 3 件");
        assert_eq!(copied[2].0, 2, "seq は振り直さない（要約の覆う境界がずれる）");

        let meta = store.session_meta(&forked).unwrap().unwrap();
        assert_eq!(meta.parent_id.as_deref(), Some(id.as_str()));
        assert_eq!(meta.forked_at_seq, Some(2));

        assert_eq!(store.records(&id).unwrap().len(), 5, "元は不変");
        let next = store
            .append(&forked, &Record::exchange(&agent(), "分岐後", "はい"))
            .unwrap();
        assert_eq!(next, 3, "分岐先の採番は複製した末尾の次から続く");
        assert_eq!(store.records(&id).unwrap().len(), 5, "分岐先へ積んでも元は増えない");
    }

    /// 分岐点の候補はユーザー発話だけ。System 行や往復の記録は出さない。
    #[test]
    fn fork_points_list_user_messages_only() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).expect("開けること");
        let id = store.create_session(None).unwrap();

        let system = AgentMessage::new(
            Endpoint::System,
            Endpoint::User,
            "agent_01（PlannerAgent）が稼働を開始しました",
            0,
        );
        store.append(&id, &Record::message(system)).unwrap();
        let first = store
            .append(&id, &Record::message(user_message("最初の依頼\nです")))
            .unwrap();
        store.append(&id, &Record::exchange(&agent(), "送信", "応答")).unwrap();
        let second = store
            .append(&id, &Record::message(user_message("次の依頼")))
            .unwrap();

        let points = store.fork_points(&id).unwrap();
        assert_eq!(points.len(), 2, "System 行と exchange は候補にしない");
        assert_eq!(points[0].at_seq, first - 1, "切るのは発話の直前");
        assert_eq!(points[0].preview, "最初の依頼 です", "一覧は改行を空白へ潰す");
        assert_eq!(points[0].text, "最初の依頼\nです", "差し戻すのは原文のまま");
        assert_eq!(points[0].to.as_ref(), Some(&agent()), "宛先も返す");
        assert_eq!(points[1].at_seq, second - 1);
    }

    /// 分岐すると、選んだ依頼は**複製先に残らない**（入力欄へ差し戻す前提）。
    ///
    /// 依頼を含めて複製すると、返事の付かない依頼が宙に浮いたまま残る —
    /// 返事と exchange はその発話より後に書かれるため。
    #[test]
    fn forking_at_a_point_leaves_the_request_out_of_the_copy() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).expect("開けること");
        let id = store.create_session(None).unwrap();

        store
            .append(&id, &Record::message(user_message("合言葉はアルファ")))
            .unwrap();
        store
            .append(&id, &Record::message(user_message("合言葉はブラボー")))
            .unwrap();
        store
            .append(&id, &Record::exchange(&agent(), "合言葉はアルファ", "覚えました"))
            .unwrap();

        let points = store.fork_points(&id).unwrap();
        let bravo = points
            .iter()
            .find(|p| p.text == "合言葉はブラボー")
            .expect("候補にあること");

        let forked = store.fork_session(&id, bravo.at_seq).unwrap();
        let messages = store.tail_messages(&forked, 10).unwrap();
        assert_eq!(messages.len(), 1, "直前までしか複製しない");
        assert_eq!(messages[0].content, "合言葉はアルファ");
        assert!(
            !messages.iter().any(|m| m.content == "合言葉はブラボー"),
            "選んだ依頼は複製先に残らない（入力欄へ差し戻す）"
        );
    }

    /// 先頭の発話は候補にしない（その手前まで = 空の会話 = 新規チャットと同じ）。
    #[test]
    fn the_very_first_record_is_not_a_fork_point() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).expect("開けること");
        let id = store.create_session(None).unwrap();
        store
            .append(&id, &Record::message(user_message("いきなり最初の依頼")))
            .unwrap();

        assert!(
            store.fork_points(&id).unwrap().is_empty(),
            "seq 0 の発話は分岐点にしない（同じ結果へ 2 つの入口を作らない）"
        );
    }

    /// 分岐先で要約の覆う境界が生きていること（seq を振り直さない理由の実証）。
    #[test]
    fn fork_keeps_summary_coverage_valid() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).expect("開けること");
        let id = store.create_session(None).expect("作れること");
        store.append(&id, &Record::exchange(&agent(), "古い", "はい")).unwrap();
        store.append(&id, &Record::summary(&agent(), "要約", 0)).unwrap();
        store.append(&id, &Record::exchange(&agent(), "新しい", "はい")).unwrap();

        let forked = store.fork_session(&id, 2).unwrap();
        let restored = store.restore_histories(&forked, 8).unwrap();
        assert_eq!(restored.summaries[&agent()], "要約");
        assert_eq!(restored.histories[&agent()].len(), 2, "覆われた往復は復活しない");
        assert_eq!(restored.histories[&agent()][0].content, "新しい");
    }

    /// 新規セッションは前の会話を消さない（Spec 03 の改訂 = S3 の保存側）。
    /// 次の候補の使用量（Spec 90 S90-10）は別のテーブルに住み、会話のレコードを動かさない。
    #[test]
    fn next_steps_rows_live_beside_the_records() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).unwrap();
        let id = store.create_session(None).unwrap();
        let first = user_message("頼み");
        let answer = AgentMessage::new(Endpoint::Agent { id: agent() }, Endpoint::User, "答え", 1);
        store.append(&id, &Record::message(first.clone())).unwrap();
        store.append(&id, &Record::message(answer.clone())).unwrap();
        let before = store.session_meta(&id).unwrap();

        let row = |ts_ms| NextStepsRecord {
            ts_ms,
            agent_id: "a".into(),
            model: "m".into(),
            template_id: "t".into(),
            prompt: 3,
            cached: 1,
            cache_write: 0,
            cache_write_1h: 0,
            completion: 2,
            reasoning: 0,
            outcome: crate::next_steps::NextStepsOutcome::None,
        };
        store.append_next_steps(&id, &row(1)).unwrap();
        store.append_next_steps(&id, &row(2)).unwrap();
        assert_eq!(store.next_steps(&id).unwrap(), [row(1), row(2)], "積んだ順");
        assert_eq!(store.records(&id).unwrap().len(), 2, "会話のレコードには入らない");
        assert_eq!(store.session_meta(&id).unwrap(), before, "更新時刻も件数も動かない");

        let copy = store.fork_session(&id, 1).unwrap();
        assert!(store.next_steps(&copy).unwrap().is_empty(), "分岐では写さない（二重に数えない）");
        store.append_next_steps(&copy, &row(9)).unwrap();
        store.delete_session(&id).unwrap();
        assert!(store.next_steps(&id).unwrap().is_empty(), "会話を消すと行も消える");
        assert_eq!(store.next_steps(&copy).unwrap(), [row(9)], "ほかの会話の行は残る");
        assert!(matches!(store.append_next_steps(&id, &row(3)), Err(CoreError::SessionNotFound(_))));

        assert_eq!(store.message(&copy, &first.id).unwrap().unwrap().content, "頼み");
        assert_eq!(store.message(&copy, "nobody").unwrap(), None);
        assert!(!store.user_spoke_after(&copy, &answer.id).unwrap());
        assert!(store.user_spoke_after(&copy, "nobody").unwrap(), "答えが無ければ出さない側");
        store.append(&copy, &Record::message(user_message("次"))).unwrap();
        assert!(store.user_spoke_after(&copy, &answer.id).unwrap());
    }

    #[test]
    fn creating_a_session_does_not_touch_the_previous_one() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).expect("開けること");
        let first = store.create_session(Some("前の会話")).unwrap();
        store.append(&first, &Record::message(user_message("前の話"))).unwrap();

        let second = store.create_session(None).unwrap();
        store.append(&second, &Record::message(user_message("次の話"))).unwrap();

        assert_eq!(store.records(&first).unwrap().len(), 1, "前の会話は残る");
        assert_eq!(store.list_sessions().unwrap().len(), 2);
        assert_eq!(
            store.latest_session().unwrap().as_deref(),
            Some(second.as_str()),
            "最新は updatedAt で決まる"
        );
    }

    /// 一覧の並びは ID ではなく `updatedAt`。古い会話を再開したら先頭に来る。
    #[test]
    fn list_is_ordered_by_updated_at_not_by_id() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).expect("開けること");
        let old = store.create_session(Some("古い")).unwrap();
        let new = store.create_session(Some("新しい")).unwrap();

        let mut meta = store.session_meta(&old).unwrap().unwrap();
        meta.updated_at = u64::MAX;
        store.put_meta(&old, &meta).unwrap();

        let listed = store.list_sessions().unwrap();
        assert_eq!(listed[0].id, old, "後から更新された古い会話が先頭へ来る");
        assert_eq!(listed[1].id, new);
    }

    /// 削除はメタデータとレコードを同時に消す（孤児を作らない）。
    #[test]
    fn delete_removes_meta_and_records_together() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).expect("開けること");
        let doomed = store.create_session(None).unwrap();
        let kept = store.create_session(None).unwrap();
        store.append(&doomed, &Record::message(user_message("消える"))).unwrap();
        store.append(&kept, &Record::message(user_message("残る"))).unwrap();

        store.delete_session(&doomed).unwrap();

        assert!(store.session_meta(&doomed).unwrap().is_none());
        assert!(matches!(
            store.records(&doomed),
            Err(CoreError::SessionNotFound(_))
        ));
        assert_eq!(store.records(&kept).unwrap().len(), 1, "隣は巻き添えにしない");
    }

    /// 書き出した JSONL から同じ会話を組み直せること（P1 の完了条件）。
    #[test]
    fn export_writes_jsonl_that_reconstructs_the_conversation() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).expect("開けること");
        let id = store.create_session(None).unwrap();
        store.append(&id, &Record::message(user_message("依頼です"))).unwrap();
        store.append(&id, &Record::exchange(&agent(), "送った文字列", "返った")).unwrap();
        store.append(&id, &Record::summary(&agent(), "要約", 1)).unwrap();

        let mut buf = Vec::new();
        let written = store.export_session(&id, &mut buf).unwrap();
        let text = String::from_utf8(buf).expect("UTF-8 で書かれること");
        let mut lines = text.lines();

        assert_eq!(written, 3);
        let header: serde_json::Value = serde_json::from_str(lines.next().unwrap()).unwrap();
        assert_eq!(header["session"]["id"], id.as_str());
        assert_eq!(header["session"]["meta"]["title"], "依頼です");
        assert!(header.get("kind").is_none(), "ヘッダ行は kind を持たない");

        let rest: Vec<serde_json::Value> =
            lines.map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(rest[0]["kind"], "message");
        assert_eq!(rest[0]["seq"], 0);
        assert_eq!(rest[0]["content"], "依頼です", "AgentMessage は平らに展開される");
        assert_eq!(rest[1]["kind"], "exchange");
        assert_eq!(rest[1]["sent"], "送った文字列");
        assert_eq!(rest[2]["kind"], "summary");
        assert_eq!(rest[2]["coversUpToSeq"], 1);

        // 行を Record として読み戻せる = 会話が再構成できる。
        let decoded: Record = serde_json::from_str(lines_record(&rest[1])).unwrap();
        assert_eq!(
            decoded,
            Record::exchange(&agent(), "送った文字列", "返った")
        );
    }

    /// 書き出し行から `seq` を落として [`Record`] の形へ戻す（テスト補助）。
    fn lines_record(value: &serde_json::Value) -> &'static str {
        // serde_json::Value から &'static str は作れないので、Box::leak で寿命を伸ばす。
        // テスト内の 1 回だけの割り当てで、プロセス終了まで持てば足りる。
        let mut object = value.clone();
        object.as_object_mut().unwrap().remove("seq");
        Box::leak(object.to_string().into_boxed_str())
    }

    /// 閉じて開き直しても全部残っている（S1 の保存側）。
    #[test]
    fn reopening_the_file_keeps_sessions_and_records() {
        let dir = TempDir::new();
        let id = {
            let store = SessionStore::open(dir.db()).expect("開けること");
            let id = store.create_session(None).unwrap();
            store.append(&id, &Record::message(user_message("再起動前"))).unwrap();
            store
                .append(&id, &Record::exchange(&agent(), "送った文字列そのもの", "はい"))
                .unwrap();
            id
        };

        let store = SessionStore::open(dir.db()).expect("開き直せること");
        assert_eq!(store.latest_session().unwrap().as_deref(), Some(id.as_str()));
        assert_eq!(store.tail_messages(&id, 100).unwrap()[0].content, "再起動前");
        let restored = store.restore_histories(&id, 8).unwrap();
        assert_eq!(
            restored.histories[&agent()][0].content,
            "送った文字列そのもの",
            "履歴は log からではなく exchange から戻る"
        );
    }

    /// 存在しないセッションへの操作は、空ではなく失敗として返す。
    #[test]
    fn operations_on_an_unknown_session_fail_loudly() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).expect("開けること");

        let appended = store.append("居ない", &Record::message(user_message("宛先なし")));
        assert!(matches!(appended, Err(CoreError::SessionNotFound(_))));
        assert!(matches!(
            store.fork_session("居ない", 0),
            Err(CoreError::SessionNotFound(_))
        ));
        assert!(matches!(
            store.export_session("居ない", &mut Vec::new()),
            Err(CoreError::SessionNotFound(_))
        ));
        assert!(store.session_meta("居ない").unwrap().is_none(), "問い合わせは None");

        // 書き出しは**存在を確かめてからファイルを作る**（2026-10-30 の監査 5）。
        // 旧実装は `File::create` が先で、居ないセッションでも空のファイルを作って（既存なら
        // 0 バイトに切り詰めて）から SessionNotFound を返していた。
        let out = dir.0.join("never.jsonl");
        assert!(matches!(
            store.export_session_to_file("居ない", &out),
            Err(CoreError::SessionNotFound(_))
        ));
        assert!(!out.exists(), "居ないセッションの書き出しはディスクに触らない");
        store.delete_session("居ない").expect("削除は冪等");
    }

    // ---- Spec 79 — 顔ぶれ・発話数・改名・プレビュー ------------------------------------------

    fn message(from: Endpoint, to: Endpoint, text: &str) -> Record {
        Record::message(AgentMessage::new(from, to, text, 0))
    }

    fn agent_ep(id: &str) -> Endpoint {
        Endpoint::Agent { id: AgentId::new(id) }
    }

    /// 欄を外したメタを書く（旧版が `append` で書き直した会話・この版より前の会話の形）。
    fn strip_counts(store: &SessionStore, id: &str) {
        let mut meta = store.session_meta(id).unwrap().unwrap();
        meta.participants = None;
        meta.message_count = None;
        store.put_meta(id, &meta).unwrap();
    }

    /// 改訂 2 — 数えるのは Message だけ。顔ぶれは from / to の Agent を初出順に、
    /// 発話数は System 以外。exchange・System の行は数えない。
    #[test]
    fn participants_and_message_count_follow_the_messages() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).unwrap();
        let id = store.create_session(None).unwrap();
        let fresh = store.session_meta(&id).unwrap().unwrap();
        assert_eq!(fresh.participants, Some(Vec::new()), "新しい会話は最初から数える");
        assert_eq!(fresh.message_count, Some(0));

        store.append(&id, &message(Endpoint::User, agent_ep("agent_02"), "頼む")).unwrap();
        store.append(&id, &message(agent_ep("agent_02"), agent_ep("agent_01"), "訊く")).unwrap();
        store.append(&id, &message(Endpoint::System, Endpoint::User, "入室")).unwrap();
        store.append(&id, &Record::exchange(&agent(), "送った", "返った")).unwrap();
        store.append(&id, &message(agent_ep("agent_01"), Endpoint::User, "答え")).unwrap();

        let meta = store.session_meta(&id).unwrap().unwrap();
        assert_eq!(
            meta.participants,
            Some(vec![AgentId::new("agent_02"), AgentId::new("agent_01")]),
            "初出順・重複なし・User と System は入らない"
        );
        assert_eq!(meta.message_count, Some(3), "System の行と exchange は数えない");
        assert_eq!(meta.record_count, 5, "レコード数は全種別のまま");
    }

    /// 改訂 3 — まだ数えていない会話へ足しても None のまま（途中から数えた値を作らない）。
    /// 改訂 4 — 開き直すとレコードから数え直して埋まる。
    #[test]
    fn an_uncounted_conversation_stays_uncounted_until_reopened() {
        let dir = TempDir::new();
        let id;
        {
            let store = SessionStore::open(dir.db()).unwrap();
            id = store.create_session(None).unwrap();
            store.append(&id, &message(Endpoint::User, agent_ep("agent_01"), "1")).unwrap();
            strip_counts(&store, &id);
            store.append(&id, &message(agent_ep("agent_01"), Endpoint::User, "2")).unwrap();
            let meta = store.session_meta(&id).unwrap().unwrap();
            assert_eq!(meta.participants, None);
            assert_eq!(meta.message_count, None);
        }
        let store = SessionStore::open(dir.db()).unwrap();
        let meta = store.session_meta(&id).unwrap().unwrap();
        assert_eq!(meta.participants, Some(vec![AgentId::new("agent_01")]));
        assert_eq!(meta.message_count, Some(2));
    }

    /// 改訂 1 — 欄の無いメタ（旧版の JSON）が None に読め、開き直すと埋まる。
    /// 発話 0 件の新しい会話は欄を持って書かれる（「まだ数えていない」と区別できる）。
    #[test]
    fn a_meta_without_the_fields_is_filled_on_open() {
        let dir = TempDir::new();
        let (old_id, empty_id);
        {
            let store = SessionStore::open(dir.db()).unwrap();
            old_id = store.create_session(None).unwrap();
            store.append(&old_id, &message(Endpoint::User, agent_ep("agent_03"), "古い")).unwrap();
            empty_id = store.create_session(None).unwrap();
            // 旧版の形（欄そのものが無い JSON）を生で書く。
            let raw = r#"{"title":"古い","createdAt":1,"updatedAt":2,"recordCount":1}"#;
            let txn = store.db.begin_write().unwrap();
            {
                let mut sessions = txn.open_table(SESSIONS).unwrap();
                sessions.insert(old_id.as_str(), raw.as_bytes()).unwrap();
            }
            txn.commit().unwrap();
            let read = store.session_meta(&old_id).unwrap().unwrap();
            assert_eq!(read.message_count, None, "欄が無ければ None に読む（0 ではない）");

            let empty_raw =
                serde_json::to_string(&store.session_meta(&empty_id).unwrap().unwrap()).unwrap();
            assert!(
                empty_raw.contains("\"messageCount\":0") && empty_raw.contains("\"participants\":[]"),
                "発話 0 件の新しい会話は欄を持つ: {empty_raw}"
            );
        }
        let store = SessionStore::open(dir.db()).unwrap();
        let old = store.session_meta(&old_id).unwrap().unwrap();
        assert_eq!(old.participants, Some(vec![AgentId::new("agent_03")]));
        assert_eq!(old.message_count, Some(1));
        assert_eq!(old.updated_at, 2, "埋め直しは updatedAt を動かさない");
    }

    /// 改訂 3 — 分岐は写した範囲で数え直し、表題（手で付けた名前も）を写す。
    #[test]
    fn a_fork_recounts_its_copied_range_and_keeps_the_title() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).unwrap();
        let id = store.create_session(None).unwrap();
        store.append(&id, &message(Endpoint::User, agent_ep("agent_01"), "一つ目")).unwrap();
        let cut = store
            .append(&id, &message(agent_ep("agent_01"), Endpoint::User, "答え"))
            .unwrap();
        store.append(&id, &message(Endpoint::User, agent_ep("agent_02"), "二つ目")).unwrap();
        store.rename_session(&id, "手で付けた名前").unwrap();

        let forked = store.fork_session(&id, cut).unwrap();
        let meta = store.session_meta(&forked).unwrap().unwrap();
        assert_eq!(meta.title, "手で付けた名前");
        assert_eq!(
            meta.participants,
            Some(vec![AgentId::new("agent_01")]),
            "agent_02 は範囲の外"
        );
        assert_eq!(meta.message_count, Some(2));
    }

    /// 改訂 6 — 改名は次の発話で上書きされず、updatedAt を動かさない。空に戻すと
    /// 最初のユーザー発話から組み直す。
    #[test]
    fn a_renamed_title_survives_and_an_empty_name_restores_the_auto_title() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).unwrap();
        let id = store.create_session(None).unwrap();
        store
            .append(&id, &message(agent_ep("agent_01"), Endpoint::User, "エージェントが先"))
            .unwrap();
        store
            .append(&id, &message(Endpoint::User, agent_ep("agent_01"), "最初の\n依頼です"))
            .unwrap();
        let before = store.session_meta(&id).unwrap().unwrap();

        assert_eq!(store.rename_session(&id, "  名前  ").unwrap(), "名前", "前後の空白を落とす");
        let renamed = store.session_meta(&id).unwrap().unwrap();
        assert_eq!(renamed.updated_at, before.updated_at, "改名では updatedAt が動かない");
        store.append(&id, &message(Endpoint::User, agent_ep("agent_01"), "次")).unwrap();
        assert_eq!(store.session_meta(&id).unwrap().unwrap().title, "名前", "発話で上書きされない");

        assert_eq!(
            store.rename_session(&id, "   ").unwrap(),
            "最初の 依頼です",
            "最初のユーザー発話から組み直す"
        );
        let blank = store.create_session(None).unwrap();
        assert_eq!(store.rename_session(&blank, "").unwrap(), "", "発話が無ければ空");
    }

    /// 改訂 6 — 上限は文字数で 80（日本語 80 字は通る）。81 字と改行は断り、何も書かない。
    #[test]
    fn a_name_over_80_chars_or_with_a_newline_is_refused() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).unwrap();
        let id = store.create_session(Some("元の名前")).unwrap();

        let eighty = "あ".repeat(SESSION_TITLE_MAX_CHARS);
        assert_eq!(store.rename_session(&id, &eighty).unwrap(), eighty, "80 字（240 バイト）は通る");

        for bad in [
            "い".repeat(SESSION_TITLE_MAX_CHARS + 1),
            "一行目\n二行目".to_owned(),
            "a\rb".to_owned(),
        ] {
            let err = store.rename_session(&id, &bad).expect_err("断る");
            assert_eq!(err.code(), "INVALID_SESSION_TITLE", "{bad:?}");
        }
        assert_eq!(store.session_meta(&id).unwrap().unwrap().title, eighty, "断ったら書かない");
        assert_eq!(
            store.rename_session("居ない", "名前").unwrap_err().code(),
            "SESSION_NOT_FOUND"
        );
    }

    /// D6 — System の行が続いた後でも、プレビューは発話を 8 件返す（古い順）。
    #[test]
    fn the_preview_skips_system_lines_and_keeps_eight_utterances() {
        let dir = TempDir::new();
        let store = SessionStore::open(dir.db()).unwrap();
        let id = store.create_session(None).unwrap();
        for i in 0..10 {
            store
                .append(&id, &message(Endpoint::User, agent_ep("agent_01"), &format!("発話{i}")))
                .unwrap();
        }
        for i in 0..20 {
            store
                .append(&id, &message(Endpoint::System, Endpoint::User, &format!("告知{i}")))
                .unwrap();
        }
        let preview = store.tail_utterances(&id, PREVIEW_MESSAGES).unwrap();
        let texts: Vec<&str> = preview.iter().map(|m| m.content.as_str()).collect();
        assert_eq!(
            texts,
            vec!["発話2", "発話3", "発話4", "発話5", "発話6", "発話7", "発話8", "発話9"]
        );
        assert_eq!(
            store.tail_messages(&id, 3).unwrap().len(),
            3,
            "tail_messages は今どおり System も返す"
        );
    }
}
