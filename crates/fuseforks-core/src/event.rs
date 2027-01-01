//! コア層が外へ押し出すイベント。
//!
//! GUI 層はこの型を `broadcast` チャネルで購読し、そのまま Tauri イベントとして
//! ウィンドウへ中継する。**コア層は Tauri を知らない**ため、この境界が唯一の接点になる。
//!
//! `broadcast` を選んだ理由は、購読者が 0 でも 2 でも送信側が変わらないこと。
//! GUI が閉じていてもオーケストレーターは動き続けられる。

use serde::{Deserialize, Serialize};

use crate::error::ErrorPayload;
use crate::model::{AgentId, AgentMessage, AgentStatus};
use crate::plan::PlanTaskState;

/// [`CoreEvent::GoalSuggestionsChanged`] で利用者に知らせる出来事。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalSuggestionNotice {
    /// 新しい案を記録した（利用者の手番）。
    Suggested,
}

/// UI へ通知する状態変化。
///
/// `type` タグつきの判別共用体としてシリアライズされるので、
/// TypeScript 側では discriminated union としてそのまま扱える。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum CoreEvent {
    /// エージェントのライフサイクル状態が変わった。
    #[serde(rename_all = "camelCase")]
    AgentStatusChanged {
        /// 対象エージェント。
        agent_id: AgentId,
        /// 新しい状態。
        status: AgentStatus,
    },

    /// 稼働統計が更新された。稼働中のエージェントについて定期的に流れる。
    ///
    /// キャッシュ率の材料（入力・キャッシュ読み取り）も**この便で**運ぶ。
    /// 以前は合計だけを載せており、率の分母と分子は `refreshAll`（起動時と
    /// 設定変更時）でしか届かなかった — 再起動後に会話だけしていると、
    /// 合計は生で増えるのに率は 0 除算で欄ごと消える。表示は実装していても、
    /// データの通り道が偶然にしか通らないなら出ないのと同じ（failures.md #33）。
    #[serde(rename_all = "camelCase")]
    AgentStatsUpdated {
        /// 対象エージェント。
        agent_id: AgentId,
        /// いまの稼働の秒数。
        uptime_secs: u64,
        /// いまの稼働で使ったトークン数。
        total_tokens: u64,
        /// うち入力トークン数（キャッシュ率の分母）。
        prompt_tokens: u64,
        /// うちキャッシュから読まれた入力トークン数（キャッシュ率の分子）。
        cached_tokens: u64,
        /// 直近の LLM 呼び出し 1 回ぶんの入力トークン（Spec 49。輪の分子）。
        /// 乗せないと輪の更新が `refreshAll` 頼みになる（上の 2 欄と同じ理由）。
        last_prompt_tokens: Option<u64>,
    },

    /// 発話が 1 件確定した。中央ペインのログに追記される。
    ///
    /// 接地の来歴（`AgentMessage.grounding`）もこの経路で運ぶ。**専用の
    /// イベントを立てない**のは、来歴が発話に添う情報だからで、別便にすると
    /// (1) フロントが発話 ID との対応を自前で持つ必要があり、(2) 起動時の
    /// `list_messages` による再投影で来歴だけが消える。発話に載せておけば
    /// どちらも起きない。
    #[serde(rename_all = "camelCase")]
    MessageSent {
        /// 確定した発話。
        message: AgentMessage,
    },

    /// 接続関係が変わった。グラフの再描画が必要。
    #[serde(rename_all = "camelCase")]
    TopologyChanged,

    /// エージェントの実行が失敗した。
    ///
    /// 失敗はコマンドの戻り値としてではなく、この経路でも流す。
    /// エージェントの実行はコマンド呼び出しと非同期に進むため、
    /// 起動コマンドの `Result` だけでは 3 分後の失敗を UI へ届けられない。
    #[serde(rename_all = "camelCase")]
    AgentFailed {
        /// 対象エージェント。
        agent_id: AgentId,
        /// 失敗内容。
        error: ErrorPayload,
    },

    /// 設定不備のため、要求されたモデルではなく代替バックエンドへ退避した。
    ///
    /// 退避しても応答自体は返るため、通知しないと「動いているのに設定が効いていない」
    /// 状態が延々と続く。実際に、環境変数がプロセスへ渡っていないだけの状態で
    /// エコー応答が返り続け、原因に辿り着けなくなった。
    #[serde(rename_all = "camelCase")]
    BackendDegraded {
        /// 退避したモデルテンプレート。
        model_template_id: crate::model::ModelTemplateId,
        /// 退避の理由（欠けている環境変数名など）。
        reason: String,
    },

    /// 会話がリセットされた（新規チャット。Spec 03）。
    ///
    /// 消えるのは会話ログと各エージェントの履歴だけで、稼働状態・統計・
    /// Memory.md・個別 MCP 接続は残る。フロントはこれを受けて表示中の
    /// メッセージ（`Shared.log` の投影）を空にする。
    #[serde(rename_all = "camelCase")]
    ConversationCleared,

    /// 開いているセッションが変わった（Spec 12 — 会話の永続化）。
    ///
    /// **加算的変更。** [`CoreEvent::ConversationCleared`] の意味は変えない
    /// （「会話ペインを空にせよ」という表示指示のまま）。意味を変えると既存 UI が
    /// 誤動作するので、開いたセッションの告知は別のイベントにしてある。
    ///
    /// 新規チャット・`resume_session`・`fork_session`・`continue_latest` の
    /// **すべて**がこれを出す（「今どのセッションを見ているか」の唯一の通知路）。
    /// 順序は `ConversationCleared` → `SessionSwitched` で固定。
    #[serde(rename_all = "camelCase")]
    SessionSwitched {
        /// 開いたセッションの ID。
        session_id: String,
    },

    /// ターンの使用量が `Record::Turn` として保存された（Spec 39。4 出口すべて）。
    ///
    /// **id だけを運び、数字を運ばない** — 数字は `session_stats` が集計から出す
    /// 1 経路に留める（イベントで運ぶと 2 経路目になる）。受け手は統計画面だけで、
    /// 開いていない間は読み捨てる。コストは `AgentStatsUpdated`（稼働中の個体ごとに
    /// 毎秒）の 1/数十以下。**加算的変更** — 既存 variant の意味は変えない。
    #[serde(rename_all = "camelCase")]
    TurnRecorded {
        /// ターンの主。
        agent_id: AgentId,
        /// 保存先の会話。
        session_id: String,
    },

    /// エージェントが受信した発話の処理を始めた / 終えた（入力中表示用）。
    ///
    /// 応答の生成には LLM 呼び出しとツール実行が含まれ、数十秒かかりうる。
    /// この間 UI に何も出ないと「届いていないのか、考えているのか」を
    /// 区別できない。処理の開始と終了を対で流し、UI は「入力中…」を出す。
    /// `active: false` は成功・失敗を問わず必ず流れる（出しっぱなしにしない）。
    #[serde(rename_all = "camelCase")]
    AgentTyping {
        /// 対象エージェント。
        agent_id: AgentId,
        /// true = 処理開始、false = 処理終了。
        active: bool,
        /// そのターンの根の会話（Spec 75 凍結 8・10。保存先の無い村では `-`）。
        /// 予定の後処理は個体と会話の両方が一致したときだけ発火し、画面は開いている会話の
        /// ターンだけ入力中のバブルを出す。
        session_id: String,
    },

    /// ツールを実行した。
    ///
    /// エージェントが何をしたかは会話ログに現れない（結果はプロンプトの中で消える）。
    /// **黙って副作用だけ起きる状態を作らない**ために、実行そのものを通知する。
    ///
    /// **Spec 27 で `reason` を足した。** それまでこの欄が運んでいたのは
    /// 名前と成否だけで、**置いた目的に対して運んでいる情報が足りていなかった** —
    /// `grep` が 5 回走ったことは分かっても、何を探したのかも、
    /// なぜ探したのかも読めない。**埋めたのは「なぜ」。**
    ///
    /// **「何を」（引数）と結果の本文は、今もこのイベントでは運ばない**（Spec 57）。
    /// 運ぶのは `call_id` だけで、中身はコアのリング
    /// [`crate::tool_calls::ToolCallStore`] に置き、画面が行を開いたときに引く。
    /// 載せない理由は 3 つ — Tauri への橋は `Lagged` を捨てて続行するので
    /// 取りこぼした本文は復元できない / `broadcast` は購読者ごとに複製する /
    /// 開かれない行が大半。引数と出力には利用者の秘密が入りうるので
    /// （`failures.md` #71）、ログにも `sessions.redb` にも残さない。
    #[serde(rename_all = "camelCase")]
    ToolInvoked {
        /// 実行したエージェント。
        agent_id: AgentId,
        /// ツール名。
        tool: String,
        /// **返り値が `Ok` で、ツールが失敗を型で申告していないか（MCP の `isError`）。
        /// 副作用が成功したかではない。**
        ///
        /// 同梱ツールは失敗を `Err` ではなく `Ok(<エラー文>)` で返すので
        /// （`failures.md` #41）、**`ok=true` のまま失敗している行が常態**。
        /// **これは監査証跡ではない** — UI のラベルも「成功 / 失敗」ではなく
        /// 「返った / エラーで返った」にしてある（Spec 27 D11）。
        ok: bool,
        /// モデルが書いた 1 行の意図（Spec 27）。
        ///
        /// **自己申告であって監査証跡ではない。** 4 値の意味は
        /// [`crate::tool_reason::ReasonState`] を見る。
        reason: crate::tool_reason::ReasonState,
        /// この呼び出しの中身を引く鍵（Spec 57）。1 始まり・単調増加・プロセス寿命。
        ///
        /// **発行より前にリングへ記録してある**ので、このイベントを受けた時点で
        /// 必ず引ける。引けなくなるのは押し出し（500 件）と会話の切り替えの後だけ。
        call_id: u64,
        /// この呼び出しが走った周回（1 始まり。ログの `tool:` 行の `round=` と同じ値。
        /// 2026-10-15）。会話ペインの入力中バブルが「ツール N 周目」を出すのに使う —
        /// ターンの進み具合はそれまでログにしか無く、画面は点の点滅だけだった。
        round: u8,
        /// そのターンの根の会話（Spec 75 凍結 10）。会話ペインは開いている会話の行だけ積む。
        session_id: String,
    },

    /// ツール実行の上限に達して打ち切った。
    #[serde(rename_all = "camelCase")]
    ToolLimitReached {
        /// 対象エージェント。
        agent_id: AgentId,
        /// 適用された上限値。
        max_iterations: u8,
    },

    /// 同じツール呼び出しの繰り返しを検出し、実行せずに打ち切った
    /// （failures.md #41 の処方 1）。
    ///
    /// ツール名 + 引数 + 結果本文が完全一致で続いた回数が上限に達した状態。
    /// 上限到達（[`CoreEvent::ToolLimitReached`]）とは**別の打ち切り**で、
    /// 直し方も違う（上限は設定で上げられるが、こちらは頼み方の側の問題）。
    #[serde(rename_all = "camelCase")]
    ToolRepeatBlocked {
        /// 対象エージェント。
        agent_id: AgentId,
        /// 繰り返されたツール名。
        tool: String,
        /// 同じ結果が続いた回数（この回数の次の呼び出しを実行しなかった）。
        repeats: u32,
    },

    /// 飛行中のターンが人の指示で打ち切られた（Spec 10 — 割り込み停止）。
    ///
    /// **飛行中の中断でだけ**流れる — 未着手封筒の畳み（出口 2b、Phase 2）では
    /// 流さない（ターンは中断されていない。始まらなかっただけ）。発行者は
    /// 切られたターン自身（検知時に 1 回）なので、二重割り込み・interrupt_all・
    /// 親トークン経由が重なっても 1 本になる。打ち切りは失敗ではない —
    /// [`CoreEvent::AgentFailed`] は流れず、ステータスも Running のまま。
    #[serde(rename_all = "camelCase")]
    TurnInterrupted {
        /// 打ち切られたターンの主。
        agent_id: AgentId,
        /// ターンの通し番号（プロセス内で単調増加）。割り込みの有効範囲は
        /// この seq に束縛される（`turn_interrupt` の不変条件 6）。
        turn_seq: u64,
    },

    /// 計画の確認を飛ばすスイッチが切り替わった（Spec 53 D3 — ステータスバー）。
    ///
    /// 状態はコアのメモリだけにあり保存しないので、画面は起動時に 1 回読んだ後は
    /// このイベントで追う（切り替えの入口が 1 つでも、投影の更新を戻り値だけに
    /// 頼らない — 他の画面が同じ状態を読むため）。
    #[serde(rename_all = "camelCase")]
    PlanReviewBypassChanged {
        /// 切り替え後の状態。
        on: bool,
    },

    /// コマンドの承認モードが切り替わった（Spec 61 — ステータスバー）。
    ///
    /// 計画の確認のスイッチと同じく、状態はコアのメモリだけにあり、画面は起動時に
    /// 1 回読んだ後はこのイベントで追う。
    #[serde(rename_all = "camelCase")]
    RunApprovalChanged {
        /// 切り替え後のモード。
        mode: crate::command::RunApproval,
    },

    /// `run` の承認待ちで止まった個体の印（`Shared.approval_stopped`）が**変わった**
    /// （Spec 72 D5）。立てる（周の終わりの出口）と外す（`handle_message` の先頭 /
    /// `resume_after_approval` の配送成功 / `stop_agent`・`delete_agent` /
    /// 保存先の無い村の新規チャット）の**両方で出す**（会話の切り替えでは外さない — Spec 75 凍結 5） — 外す側に無いと、
    /// 「続けさせる」を押した直後も押せるまま画面に残り、連打で 2 通目が出る
    /// （Spec 72 が直そうとしている症状そのもの）。
    ///
    /// 受け手は承認画面と帯（`refreshCommandRequests`）。印は `run.json` に無いので、
    /// `toolInvoked` の経路では動かない。加算的変更。ワイヤ形は `ipc_contract` が留める。
    #[serde(rename_all = "camelCase")]
    ApprovalStopped {
        /// 対象の個体。
        agent_id: AgentId,
        /// 立った（真）か外れた（偽）か。
        stopped: bool,
        /// 印の会話（Spec 75 凍結 5。印は（個体, 会話）で持つ）。
        session_id: String,
    },

    /// 目標が変わった（Spec 92）。受け手は目標の一覧の取り直しと、`notice` があるときの OS の通知。
    ///
    /// **本文（目的・メモ・提案の文）は運ばない** — 一覧を取り直して読む。題と担当は通知の 1 行のために運ぶ。
    /// 加算的変更。ワイヤ形は `ipc_contract` が留める。
    #[serde(rename_all = "camelCase")]
    GoalChanged {
        /// 対象の目標。
        goal_id: String,
        /// 目標の題。
        title: String,
        /// 担当の個体。
        owner: AgentId,
        /// 利用者に知らせる出来事。`None` は一覧が変わっただけ（利用者の操作・累計の加算）。
        notice: Option<crate::goal::GoalNotice>,
    },

    /// 承認を待っている目標の案が変わった（Spec 93）— 記録・置き換え・承認・却下。
    ///
    /// 本文は運ばない（一覧を取り直して読む）。[`CoreEvent::GoalChanged`] は `goalId` を必ず運ぶ形で
    /// 凍結してあり、案はまだ目標ではないので別にした。加算的変更。
    #[serde(rename_all = "camelCase")]
    GoalSuggestionsChanged {
        /// 提案した個体。
        agent_id: AgentId,
        /// 案の名前（通知の 1 行のため）。
        title: String,
        /// 利用者に知らせる出来事。新しく記録したときだけ値があり、置き換え・承認・却下では `None`。
        notice: Option<GoalSuggestionNotice>,
    },

    /// **開いていない会話**へ発話が書かれた（Spec 75 凍結 2・10）。
    ///
    /// 開いている会話への書き込みは [`CoreEvent::MessageSent`] が運ぶ。受け手は会話一覧の
    /// 引き直しと、サーヴァントの発話だったときのトースト（「開く」つき）。**本文は運ばない** —
    /// 開くと `SessionSwitched` → `list_messages` で読む。送り手はトーストの名前のために運ぶ。
    #[serde(rename_all = "camelCase")]
    SessionUpdated {
        /// 書かれた会話。
        session_id: String,
        /// 発話の送り手。
        from: crate::model::Endpoint,
        /// 発話の宛先（2026-12-07 加算）。OS の通知（画面側）が「利用者宛ての答え」だけで鳴るため —
        /// 開いていない会話の中のサーヴァント同士のやり取りでは鳴らさない。
        to: crate::model::Endpoint,
    },

    /// 処理中のターンが、利用者の発話を次の周の入力へ取り込んだ（Spec 84・`steering_contract` 凍結 4・10）。
    ///
    /// 取り込んだ周に 1 通。発話そのものは届いた時点の [`CoreEvent::MessageSent`] が運んでいる。
    /// 受け手は会話ペインの印（メモリだけ）。**取り込まれずに次のターンになった発話では出ない** —
    /// 利用者から見て「答えが 1 つか 2 つか」が変わる違いなので、起きた側だけを知らせる。
    #[serde(rename_all = "camelCase")]
    MessageSteered {
        /// 取り込んだ個体。
        agent_id: AgentId,
        /// そのターンの会話。
        session_id: String,
        /// 取り込んだ発話の id（届いた順）。
        message_ids: Vec<String>,
        /// 取り込んだ周（1 始まり。ログの `steer:` 行の `round=` と同じ値）。
        round: u8,
    },

    /// スキルの複数ファイルの下書きが 1 つ進んだ（Spec 89 S89-8）。本文は運ばない。
    ///
    /// 呼び出しを始めるとき（`path` なし）と、ファイルを 1 つ受け取ったときに出る。
    #[serde(rename_all = "camelCase")]
    AssistProgress {
        /// スキルの名前。
        skill: String,
        /// 何回目の呼び出しか（1 始まり）。
        round: u32,
        /// 受け取ったファイルの相対パス。
        path: Option<String>,
    },

    /// 利用者へ返した答えに、次の頼み方の候補ができた（Spec 90 S90-6〜S90-8）。
    ///
    /// **候補の文を運ぶのはこの 1 通だけ** — 会話にも保存先にもログにも残らないので、
    /// 取りこぼしたら出ないだけで、引き直す口は無い。
    #[serde(rename_all = "camelCase")]
    NextStepsOffered {
        /// 答えの会話（保存先の無い村では `-`）。
        session_id: String,
        /// 答えの発話の id。
        message_id: String,
        /// 答えたサーヴァント（押したときの宛先）。
        agent_id: AgentId,
        /// 候補 1〜3 個。ありそうな順。
        items: Vec<String>,
    },

    /// 転送上限に達して発話の連鎖を打ち切った。
    ///
    /// 相互接続されたエージェントは放置すると無限に往復する。打ち切りを
    /// 黙って行うと「なぜ会話が止まったか」が UI から見えなくなるため明示的に通知する。
    #[serde(rename_all = "camelCase")]
    HopLimitReached {
        /// 打ち切られた時点の発話元。
        agent_id: AgentId,
        /// 適用された上限値。
        max_hops: u8,
    },

    /// plan の 1 波が配送された（Spec 08 — 波ペイン）。
    ///
    /// 配送ゼロの plan（静的差し戻し・hop 上限）では流れない — 波は
    /// 「配送が起きた単位」。順序保証は **per planId のみ**
    /// （Started → Resolved* → Finished）。再投影との突き合わせは
    /// `list_plan_waves` + planId upsert（data_contract の projection_rule）。
    #[serde(rename_all = "camelCase")]
    PlanWaveStarted {
        /// 波の同定子（プロセス内で単調増加・1 始まり）。
        plan_id: u64,
        /// 進行役。
        agent_id: AgentId,
        /// ターン内連番（stderr の `wave=` と同じ値）。
        wave: u32,
        /// 撒いたタスク（入力順）。
        tasks: Vec<crate::plan::PlanTaskAnnounced>,
        /// 波の開始時刻（epoch ms）。
        started_at_ms: u64,
        /// 波の会話（Spec 75 凍結 6。保存先の無い村では `-`）。
        session_id: String,
        /// 撒いたターンの図の根（Spec 88 凍結 6）。
        root_id: Option<String>,
        /// 撒いたターンの id（同上）。
        turn_id: Option<String>,
    },

    /// plan の 1 タスクが解決した（Spec 08）。波内の相互順序は解決順で、保証しない。
    #[serde(rename_all = "camelCase")]
    PlanTaskResolved {
        /// 波の同定子。
        plan_id: u64,
        /// 宛先。タスクの同一性は `(planId, to)`（同一宛先の重複は静的な不正）。
        to: AgentId,
        /// 解決分類。
        state: PlanTaskState,
        /// 配送からこのタスクの解決まで（相手のキュー待ちを含む）。
        elapsed_ms: u64,
    },

    /// plan の 1 波が完了し、束ねが依頼主へ返った（Spec 08）。
    #[serde(rename_all = "camelCase")]
    PlanWaveFinished {
        /// 波の同定子。
        plan_id: u64,
        /// 束ねの文字数。
        bundle_chars: u64,
        /// 波全体の所要（= キュー待ち込みの最遅 1 体分）。
        elapsed_ms: u64,
    },

    /// plan の提案が記録された（Spec 43 — 編集窓）。配送は起きていない。
    /// 人の承認（`dispatch_plan_wave` → `PlanWaveStarted`）か破棄
    /// （`discard_plan_wave` → `PlanWaveDiscarded`）がこの後に続く。
    #[serde(rename_all = "camelCase")]
    PlanWaveProposed {
        /// 波の同定子。
        plan_id: u64,
        /// 進行役。
        agent_id: AgentId,
        /// ターン内連番。
        wave: u32,
        /// 提案されたタスク（入力順・本文つき — 編集 UI が読む提案の真実）。
        tasks: Vec<crate::plan::PlanTaskInput>,
        /// 提示時刻（epoch ms）。
        started_at_ms: u64,
        /// 計画を提示した会話（Spec 75 凍結 6。保存先の無い村では `-`）。
        session_id: String,
        /// 提示したターンの図の根（Spec 88 凍結 6）。
        root_id: Option<String>,
        /// 提示したターンの id（同上）。
        turn_id: Option<String>,
    },

    /// plan の提案が破棄された（Spec 43）。配送は一度も起きていない。
    #[serde(rename_all = "camelCase")]
    PlanWaveDiscarded {
        /// 波の同定子。
        plan_id: u64,
    },

    /// 依頼の中のターンが始まった・終わった（Spec 88 — 作業状況の盤）。
    ///
    /// ターン 1 本につき 2 通（`turn.stop` が無い 1 通と、有る 1 通）。受け手は `(rootId, turnId)` で
    /// 上書きし、取りこぼしは `list_activity` の引き直しで埋める（`activity_contract` 凍結 5）。
    #[serde(rename_all = "camelCase")]
    ActivityChanged {
        /// 図の根のターンの id。
        root_id: String,
        /// 根の会話。保存先の無い村では `None`。
        session_id: Option<String>,
        /// 出どころ。
        origin: Option<crate::activity::ActivityOrigin>,
        /// 依頼文の頭（40 字まで）。
        label: Option<String>,
        /// 最初のターンが始まった時刻（epoch ms）。
        started_at_ms: u64,
        /// 変わったターン。
        turn: crate::activity::ActivityTurn,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_serialize_as_tagged_union() {
        let event = CoreEvent::AgentStatusChanged {
            agent_id: AgentId::from("agent_01"),
            status: AgentStatus::Running,
        };

        assert_eq!(
            serde_json::to_value(&event).unwrap(),
            serde_json::json!({
                "type": "agentStatusChanged",
                "agentId": "agent_01",
                "status": "running"
            })
        );
    }

    #[test]
    fn typing_event_serializes_with_camel_case_tag() {
        let event = CoreEvent::AgentTyping {
            agent_id: AgentId::from("agent_01"),
            active: true,
            session_id: "s1".to_owned(),
        };

        assert_eq!(
            serde_json::to_value(&event).unwrap(),
            serde_json::json!({
                "type": "agentTyping",
                "agentId": "agent_01",
                "active": true,
                "sessionId": "s1"
            })
        );
    }

    #[test]
    fn plan_events_serialize_with_camel_case_and_snake_case_state() {
        let event = CoreEvent::PlanTaskResolved {
            plan_id: 7,
            to: AgentId::from("agent_02"),
            state: PlanTaskState::HandedOff,
            elapsed_ms: 5210,
        };

        assert_eq!(
            serde_json::to_value(&event).unwrap(),
            serde_json::json!({
                "type": "planTaskResolved",
                "planId": 7,
                "to": "agent_02",
                // キーは camelCase、分類の値は snake_case (data_contract の enums の流儀)。
                "state": "handed_off",
                "elapsedMs": 5210
            })
        );
    }

    #[test]
    fn hop_limit_event_carries_the_applied_limit() {
        let event = CoreEvent::HopLimitReached {
            agent_id: AgentId::from("agent_02"),
            max_hops: 8,
        };
        let json = serde_json::to_value(&event).unwrap();

        assert_eq!(json["type"], "hopLimitReached");
        assert_eq!(json["maxHops"], 8);
    }
}
