//! オーケストレーター。エージェントのライフサイクルとメッセージ配送を担う。
//!
//! # 並行モデル
//!
//! - エージェント 1 体につき Tokio タスクが 1 つ。受信箱（`mpsc`）を待ち受ける。
//! - 停止は `watch` チャネルで通知し、`select!` で受信と競わせる。
//!   タスクを `abort` しないのは、LLM 呼び出しの途中で切ると
//!   課金済みの応答を捨てたうえに統計も更新されないため。
//! - 状態変化は `broadcast` で押し出す。購読者が居なくても送信は失敗しない。
//! - CPU バウンドな部分（RAG 検索・集計）だけが [`crate::compute::spawn_rayon`] 経由で
//!   Rayon プールへ逃げる。
//!
//! # 会話の終わり方（2 層）
//!
//! 主要フレームワーク（OpenAI Agents SDK / AutoGen / LangGraph）はいずれも、
//! 会話の終了を **意味的な終了**と**機械的な上限**の 2 層で持つ。
//! 片方だけでは足りない（failures.md #11）。
//!
//! ## 層 1: 意味的な終了 — モデルが決める
//!
//! OpenAI Agents SDK の規則を採る:
//! **ツール呼び出しの無いテキスト出力が最終出力**。
//!
//! 接続先を持つエージェントには [`HANDOFF_TOOL`] を提示する。
//! - ツールを呼んだ → 指定された相手へ転送し、会話が続く
//! - 本文だけを返した → **会話はそこで終わり**、ユーザーへ返る
//!
//! ツール呼び出しを実装しないサーバ向けには、終了マーカー
//! [`TERMINATION_MARKER`] を用意する（AutoGen v0.2 の `is_termination_msg` 同型）。
//!
//! ## 層 2: 機械的な上限 — 安全網
//!
//! 各発話は `hop` を持ち、[`OrchestratorConfig::max_hops`] に達した時点で連鎖を打ち切る。
//! これは LangGraph の `recursion_limit` と同じ位置づけで、**終わり方ではなく燃料切れ**。
//! 打ち切りは [`CoreEvent::HopLimitReached`] で通知する。黙って止めると
//! 「なぜ会話が終わったのか」が UI から永久に分からなくなる。
//!
//! ## 収束の前提: 履歴
//!
//! 終了条件より先に、収束の条件が要る。エージェントは直近 N 往復の履歴を持ち、
//! 自分の発言も `assistant` として見る。履歴が無いと毎回コールドスタートになり、
//! 同じ入力に同じ出力を返し続けて原理的に収束しない（failures.md #12）。

mod bootstrap;
mod runtime;
mod settings;
mod lifecycle;
mod turn;
use turn::{connect_agent_mcp, handle_message, record_failed_turn};
// 依頼主が読む結果の文（ask / plan / 判断役のツール結果と Reply の本文）。村の言語で書く。
mod reply_text;
mod delegation;
use delegation::{HandoffTools, Outcome, ask_agent, deliver_and_wait, run_plan};
mod context;
use context::{
    compose_presence_notices, compose_room_log, omitted_tool_spec, read_room_log, room_log_tool_spec,
};
mod schedules;
use schedules::spawn_schedule_ticker;
mod goals;
mod goal_tool;
// 目標の案（Spec 93）。サーヴァントが出し、利用者が承認して初めて目標になる。
mod suggestions;
pub use suggestions::GoalSuggestionView;
mod judging;

// AI による下書き補助（Spec 63）。
mod assist;
mod assist_files;
// モデルテンプレートの接続テスト（Spec 68）。
mod template_probe;
pub use judging::JudgeTrial;
mod sessions;
// 会話への参照（Spec 75）。依頼の根の会話を封筒で運び、書き込みをそこへ向ける。
mod session_ref;
// 次の候補（Spec 90）。純機構は crate::next_steps。
mod next_steps;
use session_ref::{SessionRef, SessionRefs};
mod steer;
use steer::SteerSlot;

use std::collections::HashMap;
use std::collections::BTreeMap;
use std::sync::{Arc, Weak};
use std::time::Duration;

use tokio::sync::{Mutex, RwLock, broadcast, mpsc, watch};
use tokio::task::JoinHandle;

use crate::budget::BudgetPool;
use crate::compute;
use crate::command::{ApprovalOutcome, CommandPolicyView};
use crate::config_store::ConfigStore;
use crate::session_store::{ForkPoint, Record as SessionRecord, SessionStore, SessionSummary};
// 診断の 1 行はここを通す（stderr とログファイルの両方へ出る）。
use crate::note;
use crate::error::{CoreError, CoreResult, ErrorPayload};
use crate::event::CoreEvent;
use crate::llm::{
    BackendFactory, ChatMessage, ChatRequest, ChatResponse, LlmBackend, Role, ToolSpec,
};
use crate::model::{
    AgentId, AgentMessage, AgentRole, AgentRoleId, AgentSnapshot, AgentSpec, AgentStatus,
    ConfigFileKind, CredentialSource, Endpoint, ModelTemplate, ModelTemplateId, TopologyEdge,
    WorkDirListing,
};
use crate::plan::{PlanTaskAnnounced, PlanTaskState, PlanWaveRecord, PlanWaveStore};
use crate::schedule::{Recurrence, ScheduleOptions, ScheduledTask, Tick};
use crate::schedule_probe::{
    Judgement, ProbeError, ProbeOutcome, ScheduleProbe, SessionMode, compose_body, judge,
};
use crate::tool::{AgentTool, ToolContext, ToolRegistry};
use crate::secret::SecretStore;
use crate::world::{TopologyPosition, World};

/// 転送を要求するツールの名前。
///
/// このツールを呼ぶかどうかが、そのまま「会話を続けるか終えるか」の表明になる。
pub const HANDOFF_TOOL: &str = "handoff";

/// ツール呼び出しを実装しないサーバ向けの終了マーカー。
///
/// 本文の末尾にこれが現れたら、転送せず会話を終える。
/// AutoGen v0.2 の `is_termination_msg`（"TERMINATE" を含むか）と同型。
pub const TERMINATION_MARKER: &str = "[[END]]";

/// オーケストレーターの動作パラメータ。
#[derive(Debug, Clone)]
pub struct OrchestratorConfig {
    /// 1 つのユーザー入力から派生する転送の最大回数。
    ///
    /// **これは会話の終わり方ではなく安全網**。意味的な終了は
    /// [`HANDOFF_TOOL`] を呼ばないことで表明される。
    pub max_hops: u8,
    /// エージェントごとに保持する会話履歴の往復数。
    pub history_turns: usize,
    /// 1 回の発話処理で許すツール実行の回数。
    ///
    /// LangGraph の `recursion_limit` と同じ安全網。モデルが同じツールを
    /// 同じ引数で呼び続ける行き詰まりは実際に起きるので、上限が要る。
    /// その行き詰まりを上限より手前で切るのは [`RepeatGuard`] の側
    /// （回数の上限はコストの上限にならない。failures.md #41）。
    ///
    /// 旧既定 12。当初 6 だったが、**通常の調査委譲が 2 セッションで 3 回**
    /// この上限で溶けた（grep → 絞り込み → 読む、の往復は 6 では足りない）。
    /// 低い上限は節約ではなく浪費側に働く — 燃えたトークンの成果が出ないまま、
    /// 再依頼でもう一度同じだけ燃える（2026-07-30 実測）。
    ///
    /// **2026-11-21 に 36 へ上げた。** 12 のままの個体はほとんど無く、この村では 13 体中 12 体が
    /// 個別に 32〜64 を設定し、上限で止まったターン 23 回のうち 13 回が 16 で止まっていた。
    /// 費用の歯止めはこの回数ではなくトークンの天井（Spec 11）と RepeatGuard が持つ。
    pub max_tool_iterations: u8,
    /// エージェント 1 体あたりの受信箱容量。溢れたら送信側にエラーを返す（背圧）。
    pub mailbox_capacity: usize,
    /// イベントバッファの容量。UI の描画が遅れても、この範囲までは取りこぼさない。
    pub event_capacity: usize,
    /// 稼働統計を押し出す間隔。
    pub stats_interval: Duration,
    /// 予定の発火判定を回す間隔（Spec 07）。
    ///
    /// `stats_interval`（1 秒）とは**共用しない**。秒の予定は持たないので
    /// 30 秒で足りる — 「17:00 の予定が 17:00:29 に飛ぶ」は分単位の予定に
    /// とって十分な精度で、毎秒全予定を判定するのは無駄なだけ。
    pub schedule_interval: Duration,
    /// 保持するメッセージログの最大件数。超えた分は古いほうから捨てる。
    pub log_capacity: usize,
    /// プロンプトへ載せる「居合わせた会話」の件数（広場ログ）。
    ///
    /// 0 で無効。大きくすると場の見通しは良くなるが、**全エージェントの
    /// プロンプトが同じだけ膨らむ** — 人数分の乗算で効いてくるので、
    /// 会話の流れを追える最小限に留める。
    pub room_log_window: usize,
    /// 広場ログの 1 発話あたりの表示上限（文字数）。
    ///
    /// 長い発話 1 つでログ全体が埋まるのを防ぐ。要点だけ見えれば
    /// 「誰が何の話をしていたか」は伝わる。
    pub room_log_excerpt_chars: usize,
    /// 予定のティッカーを起こすか（Spec 64 D6）。
    ///
    /// 既定 true（GUI と `serve`）。`ask` と `check` は偽にする — その間に期限の来た予定が
    /// 同じプロセスで走ると、頼んでいない仕事が走る。偽でも消化の記録
    /// （`lastConsumedDueMs`）には触れないので、次に真で開いたときは今までどおり
    /// 「再開時に 1 回だけ」が働く。
    pub run_schedules: bool,
    /// 次の候補を作るか（Spec 90 S90-1）。**既定は偽** — 出す先の画面を持つ起動（GUI）だけが真にする。
    /// 真でも、村の設定でテンプレートが選ばれていなければ何も起きない。
    pub offer_next_steps: bool,
    /// 目標の提案（`suggest_goal`）を出すか（Spec 93 D8）。**既定は偽** — 利用者の発話と、承認する画面を持つ
    /// 起動（GUI）だけが真にする。真でも、許した個体（`AgentSpec::allow_goal_suggestions`）にしか出ない。
    pub offer_goal_suggestions: bool,
    // 委譲の待ち時間（旧 `ask_timeout`）は Spec 44 で `World::ask_timeout()` へ
    // 移した — 既定 600 秒はあちらの 1 箇所に住み、二重定義を作らない。
    // 輪の解放も時計の仕事ではなくなった（`Envelope.waiting` の構造検出）。
}

impl OrchestratorConfig {
    /// 0 のままでは使えない容量を 1 へ寄せる（Spec 77 #25e）。会話ログの押し出しは長さを超えて drain し、
    /// 受信箱とイベントの channel は 0 の容量で構築が panic する。組み立ての入口（`bootstrap`）で 1 回だけ掛ける。
    #[must_use]
    pub fn with_capacity_floors(mut self) -> Self {
        self.log_capacity = self.log_capacity.max(1);
        self.mailbox_capacity = self.mailbox_capacity.max(1);
        self.event_capacity = self.event_capacity.max(1);
        self
    }
}

impl Default for OrchestratorConfig {
    fn default() -> Self {
        Self {
            max_hops: 8,
            history_turns: 8,
            max_tool_iterations: 36,
            mailbox_capacity: 64,
            event_capacity: 1_024,
            stats_interval: Duration::from_secs(1),
            schedule_interval: Duration::from_secs(30),
            log_capacity: 5_000,
            room_log_window: 12,
            room_log_excerpt_chars: 200,
            run_schedules: true,
            offer_next_steps: false,
            offer_goal_suggestions: false,
        }
    }
}

/// 受信箱に入る 1 通。発話と、任意の返信路。
///
/// # なぜ返信路が要るのか
///
/// 転送（handoff）は制御ごと相手へ渡す機構で、相手の答えは**ユーザーへ**返る。
/// 電話の転送と同じで、渡した側は結果を知らない。だが「〇〇に聞いてきて」という
/// 依頼では、依頼主が答えを受け取って自分の話を続けたい。
/// この 2 つは別の機構であり、OpenAI Agents SDK も handoff と agent-as-tool を
/// 別に持っている。返信路の有無がその区別になる。
struct Envelope {
    /// 届いた発話。
    incoming: AgentMessage,
    /// 答えを返す先。`None` なら転送・通常配送（答えはユーザーへ）。
    reply_to: Option<tokio::sync::oneshot::Sender<Reply>>,
    /// 依頼元ターンのキャンセルの手掛かり（Spec 10 Phase 2）。
    ///
    /// `ask` / `plan` の配送だけが持つ（依頼元のターントークンの子）。
    /// 受信側はターン開始直後にこれを見て、キャンセル済みなら **LLM を
    /// 1 回も呼ばずに畳む**（出口 2b）。飛行中に切られる場合は、ここから
    /// さらに子を作った自ターンのトークンが周回境界で検知する — 親由来と
    /// 自分宛が 1 本に畳み込まれるので、検査箇所は増えない。
    cancel: Option<tokio_util::sync::CancellationToken>,
    /// 依頼の因果が共有するトークン予算（Spec 11）。**`cancel` と独立** —
    /// cancel を持たない配送（転送・予定発火）でも予算は運ぶ。
    ///
    /// 根（ユーザー発話の宛先ごと / 予定の発火ごと）で生まれ、因果内の
    /// 全配送が**同一の Arc** を指す。転送先・波の配送で新しいプールを
    /// 作ってはならない（天井が蒸発する — delegation-fanout race、
    /// `token_budget` 契約の pool）。`None` = 天井なしの村。
    budget: Option<Arc<BudgetPool>>,
    /// この因果で**待って答えを返し終えた**個体（Spec 28 の `summarizeAfter`）。
    ///
    /// 予算と同じ経路を運ばれるが、**予算とは別の Arc**。理由は
    /// **書き込む場所が違う**こと — 予算はどの配送でも消費されるのに対し、
    /// ここへ入るのは [`deliver_and_wait`] が**答えを受け取った**ときだけ。
    /// `handoff` は待たないので入らない（渡した先が終わったかを観測する点が
    /// 無いため、要約の対象にしない）。
    ///
    /// **予算プールに相乗りさせない。** `handoff` も同一の予算 Arc を継承する
    /// ので（`a_handoff_inherits_the_same_budget_pool` が凍結）、予算の伝播で
    /// 代用すると `handoff` 先まで対象に入る。
    ///
    /// `None` = 参加者を数える必要のない因果（利用者の発話・要約しない予定）。
    participants: Option<Participants>,
    /// この因果で**答えを待ってブロック中**の個体の連鎖（Spec 44 — 輪の検出）。
    ///
    /// **順序つき・末尾が直近の依頼主。** `ask` / `plan` の配送は自分を末尾に
    /// 追加し、転送は末尾を除き（`HandedOff` が配送より前にその待ちを解くため。
    /// 空なら空のまま）、新しい因果の根（利用者発話 / 予定の発火 /
    /// Spec 43 の dispatch / 束ねの配送）は空。
    ///
    /// **判定は [`delegation::deliver_and_wait`] の入口 1 箇所だけ** — 輪 =
    /// 待ちの循環はそこでしか生まれない。転送の配送では判定しない（転送は
    /// 待たない。判定を足すと、ブロック中の個体への健全な転送 = 受信箱で
    /// 順番を待つだけの形を壊す）。詳細は `ask_cycle_contract`。
    waiting: Vec<AgentId>,
    /// この因果では計画の確認（Spec 43）を開けない印（Spec 53 D1 / 凍結 11 (a)）。
    ///
    /// **真を立てるのはコードの 2 箇所だけ** — `deliver_scheduled`（予定の
    /// `autoApprovePlans` が真）と、その予定の検収の再依頼。`ask` / `plan` /
    /// 転送の配送は受信封筒の値を**写すだけ**で上書きしない。新しい根
    /// （利用者の発話 / dispatch / 束ねの配送 / 外部依頼）は偽。
    ///
    /// 予算と同じ経路で運ぶのは、委譲先・転送先の進行役が撒く計画も同じ
    /// 予定の中の作業だから（人が居ない前提は因果の全体に掛かる）。
    auto_approve_plans: bool,
    /// この因果の会話（Spec 75 D1・`session_binding_contract` 凍結 1）。
    ///
    /// 新しい根で決め、`ask` / `plan` / 転送 / 判断役の配送は**写す**。この因果の書き込み
    /// （発話・1 往復・ターンの記録）はこの会話へ行き、書き込んだ瞬間に開いている会話へは
    /// 行かない。複製を持っている間、その会話は消せない（凍結 11）。
    session: SessionRef,
    /// 図の因果（Spec 80 凍結 3）。**予算の根とは別物** — 承認の続行・計画の承認は新しい予算の根を
    /// 作るが、図の上では元の依頼の続き。封筒を組む 3 箇所（`deliver` / `deliver_and_wait` /
    /// 利用者の発話）が必ず決める（`Option` にしない）。
    cause: crate::causal::Cause,
}

/// 因果に参加して答えを返し終えた個体の集合（Spec 28）。
///
/// `std::sync::Mutex` なのは、入れるのが `await` を跨がない 1 行だから。
type Participants = Arc<std::sync::Mutex<std::collections::HashSet<AgentId>>>;

/// 送信時に受け取る添付画像の生データ（Spec 23）。
///
/// UI 層が WebP へ変換した後のバイト列で、検証と保存はコア側
/// （[`crate::attachment::AttachmentStore::save`]）がもう一度行う。
/// IPC から届くバイト列を検証なしでディスクへ書かないため。
#[derive(Debug, Clone)]
pub struct AttachmentUpload {
    /// 元ファイル名（表示用。パス解決には使わない）。
    pub file_name: String,
    /// WebP のバイト列。
    pub bytes: Vec<u8>,
}

/// ask / plan の返信路の積み荷（Spec 08 で素の `String` から拡張）。
///
/// `kind` は [`handle_message`] の Finish / Handoff 分岐が刻む — 転送は文字列と
/// しては普通の答えと同じ経路で返るため、型で刻まないと区別できない。
/// 文言 parse では取らない（文言を直した瞬間に黙って壊れる）。
/// 分類の刻み手をこの 1 箇所に固定するため、data_contract で凍結している。
struct Reply {
    /// 依頼主が読む本文。
    text: String,
    /// 解決分類。`Answered`（Finish）か `HandedOff`（Handoff）のどちらか。
    kind: PlanTaskState,
}

impl Envelope {
    /// 返信を求めない通常の配送。ユーザー発話・転送・予定の発火が使う —
    /// どれも「依頼元ターン」を持たないので、キャンセルの手掛かりは持たないが、
    /// **予算は持つ**（根で生まれたか、転送元のターンから引き継いだもの）。
    fn plain(
        incoming: AgentMessage,
        budget: Option<Arc<BudgetPool>>,
        participants: Option<Participants>,
        waiting: Vec<AgentId>,
        auto_approve_plans: bool,
        session: SessionRef,
        cause: crate::causal::Cause,
    ) -> Self {
        Self {
            incoming,
            reply_to: None,
            cancel: None,
            budget,
            participants,
            waiting,
            auto_approve_plans,
            session,
            cause,
        }
    }
}

/// 開いていない会話のプロンプトの材料（Spec 75 凍結 4）。[`Shared::stored_view`] が保存先から組む。
#[derive(Debug, Default)]
struct StoredView {
    /// その会話の会話ログの末尾（広場ログの抜粋・入退室の節・`room_log` の読みの材料）。
    log: Vec<AgentMessage>,
    /// その個体の履歴（滑る窓を適用済み）。
    history: Vec<ChatMessage>,
    /// その個体の現役の要約。
    summary: Option<String>,
}

/// 開いている会話の lock の read guard（Spec 75 D3・凍結 3）。
///
/// これを持っている間、開いている会話は切り替わらない。**「開いているか」で分岐して
/// メモリの写しへ積む書き手は、これを `world` / `log` / `summaries` より先に取る** —
/// 逆の順で取ると、切り替え（write を取ってから `world` を取る）と待ち合う。
/// `push_exchange` が引数でこれを要求するのは、取り忘れを型で止めるため。
type OpenGate<'a> = tokio::sync::RwLockReadGuard<'a, ()>;

/// タスク間で共有される状態。
struct Shared {
    world: RwLock<World>,
    /// 稼働中エージェントの受信箱。停止時に取り除かれるので、
    /// 「ここに居る = 送信できる」という不変条件が成り立つ。
    mailboxes: RwLock<HashMap<AgentId, mpsc::Sender<Envelope>>>,
    events: broadcast::Sender<CoreEvent>,
    factory: Arc<dyn BackendFactory>,
    /// テンプレート ID ごとの構築済みバックエンド。
    ///
    /// `reqwest::Client` は接続プールを抱えるので、発話ごとに作り直すと
    /// TLS ハンドシェイクをやり直すことになる。テンプレート更新時に破棄して整合を取る。
    backends: RwLock<HashMap<ModelTemplateId, Arc<dyn LlmBackend>>>,
    /// 秘密の保管先。設定ファイルとは別系統で、平文の `world.json` には触れない。
    secrets: Arc<dyn SecretStore>,
    /// リモート MCP の OAuth の認可の管理者（Spec 67 D5）。**プロセスに 1 つ**を共通と全個体の
    /// MCP 接続で共有する — 接続先ごとに `AuthClient` を 1 つにして、リフレッシュを取り合わせない。
    mcp_oauth: Arc<crate::mcp_oauth::McpOAuthRegistry>,
    store: ConfigStore,
    /// 添付画像の置き場（Spec 23）。`{workspace}/attachments/`。
    attachments: crate::attachment::AttachmentStore,
    log: RwLock<Vec<AgentMessage>>,
    /// 実行できるツール。同梱ツールと**共通** MCP サーバー由来のツールが同居する。
    tools: RwLock<ToolRegistry>,
    /// 接続中の共通 MCP サーバー。接続を保持し続けないと子プロセスが落ちる。
    mcp: RwLock<crate::mcp::McpManager>,
    /// エージェント別 MCP（Spec 02）。キーの有無 = 稼働中の個別接続の有無。
    ///
    /// 共有 registry には**入れない** — 入れると全員から見え、共通 MCP の
    /// 再接続（全入れ替え）とも衝突する。接続寿命はエージェントの稼働に
    /// 一致し、`stop_agent` は自分のエントリだけを畳む。状態は永続化しない
    /// （状態ファイルはプロセスが消えても「接続済み」を残して嘘をつく）。
    agent_mcp: RwLock<HashMap<AgentId, AgentMcpState>>,
    /// 時刻で発火する依頼（Spec 07）。**ここが唯一の所有者**で、
    /// `schedules.json` は常にこの内容の投影として書き出される。
    /// ticker（消化の記録）と UI（追加・削除）の書き手が 2 つあるため、
    /// ファイルを読み戻して書く形にすると片方の変更がもう片方に潰される。
    schedules: RwLock<Vec<ScheduledTask>>,
    /// 前判定の実行が端末で承認されているかを答える口（Spec 28）。
    ///
    /// **未設定なら 1 件も承認されていない扱い**（fail closed）。承認の実体は
    /// GUI 層が `{app_data_dir}` に持つので、コア単体（テスト・ヘッドレス）では
    /// 前判定つきの予定は走らない。**それが安全側**で、
    /// 「注入し忘れたら全部走る」の逆を選んである。
    probe_approvals: RwLock<Option<Arc<dyn ProbeApprovals>>>,
    /// この村の識別子（`{workspace}/village_id`）。承認鍵に混ざる。
    ///
    /// 起動時に 1 度だけ解決して持つ — **発火のたびにファイルを読むと、
    /// 途中で差し替えられた識別子で承認が通る窓**ができる。
    village_id: RwLock<String>,
    /// plan 実行の観測記録（Spec 08 — 波ペイン）。リングバッファでプロセス寿命。
    /// ファイルへは書かない — 再起動生存は別 Spec の管轄。
    plan_waves: RwLock<PlanWaveStore>,
    /// 作業状況の盤の写し（Spec 88 / `activity_contract`）。依頼ごとのターンの進み具合。
    /// ファイルへもログへも書かない。
    activity: std::sync::Mutex<crate::activity::ActivityStore>,
    /// 承認待ちの波を提示した会話（Spec 75 凍結 6。key = plan_id）。
    ///
    /// `PlanWaveStore` は純粋な記録なので会話への参照（`SessionRef`）を持たせず、ここで持つ。
    /// 入れるのは `run_plan` の提示、出すのは承認（`dispatch_plan_wave`）と破棄。
    /// 参照を持っている間、その会話は消せない（凍結 11）。
    plan_sessions: std::sync::Mutex<HashMap<u64, (SessionRef, Option<crate::causal::TurnLink>)>>,
    /// ツール呼び出しの中身（Spec 57）。リングバッファでプロセス寿命。
    ///
    /// **ファイルへもログへも書かない** — 引数と出力には利用者の秘密が入りうる
    /// （`failures.md` #71）。`std::sync::Mutex` なのは、記録も取得も `await` を
    /// 跨がない 1 行だから。会話を切り替える 2 箇所
    /// （`ConversationCleared` を出す所）で空にする。
    tool_calls: std::sync::Mutex<crate::tool_calls::ToolCallStore>,
    /// 承認済みの波の実行者（Spec 43 — **ターンの外の実行形**。凍結 8）。
    /// key = plan_id・値は (進行役, root cancel token)。
    ///
    /// `interrupt_turn`（進行役一致）と `interrupt_all` がここを切る —
    /// 波の実行者はターンではないので `turns` の網に掛からない。
    /// 完了時に実行者自身が自分を外す。
    wave_runs: Mutex<HashMap<u64, (AgentId, tokio_util::sync::CancellationToken)>>,
    /// 飛行中ターンの割り込みハンドル（Spec 10）。キーの有無 = 飛行中ターンの有無。
    ///
    /// `agent_loop` がターン開始時に入れ、終了時に**自分の seq を確かめてから**
    /// 外す（不変条件 6 — 割り込みの有効範囲はターン seq に束縛。エージェントに
    /// 紐づくフラグを置くと、ターン A への割り込みが直後のターン B へ漏れる）。
    /// 1 エージェント 1 飛行中ターン（不変条件 7 — mpsc の順次処理が根拠）なので
    /// エントリは高々 1 つ。
    turns: Mutex<HashMap<AgentId, Arc<TurnHandle>>>,
    /// ターンの通し番号の採番元。プロセス内で単調増加（エージェント間で共有 —
    /// 個々のエージェントから見ても単調なので seq 束縛の根拠には十分）。
    turn_seq: std::sync::atomic::AtomicU64,
    /// `schedules.json` 自体が JSON として読めなかったときの理由。
    ///
    /// この状態では予定の**書き込みを拒否する** — 読めなかったものを
    /// 上書きすると、利用者が直せば戻ったはずの予定を消すことになる。
    /// 起動は止めない（`mcp.json` と同じ判断: 直す画面へ到達できなくなる）。
    schedules_blocked: Option<String>,
    /// 目標の一覧と取り置き（Spec 92）。**ロックの順は `schedules` → `goals`。**
    goals: RwLock<goals::GoalBook>,
    /// `goals.json` が読めなかったときの理由。この状態では目標の書き込みを拒む（`schedules_blocked` と同じ）。
    goals_blocked: Option<String>,
    /// 目標の精算の係への送り口。目標に結び付いた財布が落ちるときに、使った分を送る。
    goal_settle_tx: mpsc::UnboundedSender<goals::GoalSettlement>,
    /// 会話の保存先（Spec 12）。開けなかった場合だけ `None`。
    ///
    /// **`None` でも村は普通に動く** — 保存できないことは会話を止める理由に
    /// ならない（起動が止まる経路は作らない、D1 と同じ規律）。その代わり
    /// 起動時に WARN を 1 行出す。
    sessions: Option<SessionStore>,
    /// エージェント別の**現役の**要約（Spec 12 P4）。手動要約のときだけ入る。
    ///
    /// **履歴（`AgentRecord.history`）の中には置かない。** 置くと、送った文字列と
    /// 保存した文字列が食い違う（#45）。ここに持って**可変文脈の畳みへ相乗り**
    /// させれば、できた `sent_user_turn` がそのまま `exchange` として保存される。
    /// 復元時は `restore_histories` が返す最新の要約で埋め直す。
    summaries: RwLock<BTreeMap<AgentId, String>>,
    /// いま開いているセッションの ID（Spec 12）。
    ///
    /// **`std::sync::RwLock` で持つ。** 中身は短い文字列で、ロックは clone するあいだしか
    /// 握らない。**書き換えるのは `open_session` だけで、`switch_gate` の write の下**
    /// （Spec 75 凍結 3）— だから `switch_gate` の read を持っている間はこの値が動かない。
    session_id: std::sync::RwLock<String>,
    /// 開いている会話の lock（Spec 75 D3・凍結 3）。中身は持たず、順序だけを守る。
    ///
    /// 切り替え（`open_session`）が write、「開いているか」で分岐する書き手と読み手が read。
    /// **順序は `switch_gate` → `world` → `log` → `summaries`**。
    switch_gate: tokio::sync::RwLock<()>,
    /// 会話への参照の表（Spec 75 凍結 1・11）。会話を消せるかはここで数える。
    session_refs: SessionRefs,
    /// 外部からの依頼の同時実行を 1 本に絞るゲート（Spec 25 D7）。
    ///
    /// **外部入口は新しい因果の根**で、hop は 0 から始まり予算プールも新品に
    /// なる。ゆえに `max_hops` もトークンの天井も**扉を通る閉路を塞げない**
    /// （通るたびにリセットされる）。同時 1 本にすると、村が自分自身を MCP
    /// サーバーとして登録した閉路は 2 周目で必ず busy に当たって切れ、窓口が
    /// 自分のターンの完了を待つデッドロックも即座に解ける。併走による予算の
    /// 二重消費も同じ 1 つの機構で消える。
    external_gate: tokio::sync::Semaphore,
    /// ステータスバーの「計画の確認を飛ばす」スイッチ（Spec 53 D3 / 凍結 11 (b)）。
    ///
    /// **メモリだけで、保存しない。起動時は必ず偽。** 付けっぱなしのまま
    /// 再起動すると、確認が要る村で黙って確認が消え続けるため。再起動を
    /// またいで無人で回すものは予定の `autoApprovePlans` が担う。
    /// 1 プロセス 1 村なので、スコープはプロセス全体 = その村。
    plan_review_bypass: std::sync::atomic::AtomicBool,
    /// ステータスバーのコマンド承認モード（Spec 61。[`crate::command::RunApproval::to_u8`]）。
    ///
    /// **メモリだけで、コアは保存しない。起動時は必ず `Required`。** 再起動をまたいで
    /// 戻すのは画面側（端末の `localStorage` から設定し直す。2026-09-27 利用者裁定）。
    /// 画面が居ない起動（将来の core 単独実行）では常に承認が必要なまま始まる。
    run_approval: std::sync::atomic::AtomicU8,
    /// `run` の承認待ちで止まった個体の印（Spec 72 D5）。
    ///
    /// **メモリだけ。再起動で消える。** 立てるのは周の終わりの出口
    /// `finish_approval_pending`、外すのは同じ会話の `handle_message` の先頭 / `resume_after_approval` の
    /// 配送成功 / `stop_agent`・`delete_agent`（会話を問わず全部）/ 保存先の無い村の新規チャット。
    /// 出し入れは [`Shared::set_approval_stopped`] の 1 実装で、**変わったときだけ**
    /// [`CoreEvent::ApprovalStopped`] を出す。ターンより長生きするが、予算・打ち切り・hop の
    /// 所有者ではない — `pending` が `run.json` に残るのと同じ「人の手番を待つ印」。
    ///
    /// **Spec 75 D5（凍結 5）で（個体, 会話 ID）の組にした。** 外すのは同じ会話の出来事だけで、
    /// 会話の切り替えでは外さない（止まった会話へ戻ったときに「続けさせる」を出すため）。
    /// 会話 ID は [`SessionRef::label`]（保存先の無い村では `-`）。
    ///
    /// **値は止まったターンの控え**（Spec 80 凍結 4）— 続行は止まったターンの根へ入る。
    approval_stopped: std::sync::Mutex<std::collections::HashMap<(AgentId, String), Option<crate::causal::TurnLink>>>,
    /// ツール結果の関連度を採点する器（Spec 59 D3 / `tool_prune_contract`）。
    ///
    /// **`None` が既定で、そのとき圧縮の機構は丸ごと存在しない** — ツール結果は
    /// 1 バイトも変わらず、`tool prune:` の行も 1 本も出ない。GUI 層が
    /// `{app_data_dir}/jev.json` と資格情報ストアの鍵から組んで差し込む。
    ///
    /// **コアは HTTP を知らない**（[`crate::prune`] も同じ）。ここが trait なのは、
    /// 結合テストが偽の採点器で圧縮の経路を丸ごと試せるようにするため。
    paragraph_scorer: tokio::sync::RwLock<Option<Arc<dyn crate::prune::ParagraphScorer>>>,
    /// 走っている複数ファイルの下書き（Spec 89。鍵 = スキルの名前）。中止の合図はここから届く。
    assist_cancels: std::sync::Mutex<HashMap<String, tokio_util::sync::CancellationToken>>,
    /// 次の候補の直近の結末（Spec 90 D8）。メモリだけ — 設定ページが「出ない」の理由を言うため。
    next_steps_status: std::sync::Mutex<Option<crate::next_steps::NextStepsStatus>>,
    /// 利用者の依頼が（個体, 会話）で次のターンになった回数（Spec 90 S90-6）。候補を作り始めた時の値と
    /// 比べて、答えの後に利用者の依頼が走り出したかを見る。メモリだけ。
    user_turns: std::sync::Mutex<HashMap<(AgentId, String), u64>>,
    /// 判断モデル（Spec 62 D11）。**`None` のとき判断役は全部無効**（ツールが生えない）。
    /// GUI 層が Spec 59 と同じ鍵から組んで差し込む。
    judge: tokio::sync::RwLock<Option<Arc<dyn crate::judge::Judge>>>,
    /// 判断役の `judge.toml` を読み込んで検査した結果（鍵が無い = ファイルが無い）。
    /// **呼び出しのたびには読まない** — 起動時と保存時に置き換える。
    judge_files: tokio::sync::RwLock<judging::JudgeFiles>,
    config: OrchestratorConfig,
}

/// スケジューラ層の実行時状態。**意図的に [`Shared`] の外に置く**（Spec 07 Notes 5）。
///
/// `Shared` に処理中フラグを足すと Spec 04 の進行役の状態管理と結合して
/// 複雑度が跳ねる。ここに居るのは「まだ働いている相手に積み増さない」ための
/// 軽いガードだけで、コアの正しさには関与しない。
#[derive(Default)]
struct ScheduleRuntime {
    /// 予定の配送先として現在ターン処理中のエージェント。
    ///
    /// 配送時に入れ、[`CoreEvent::AgentTyping`] の `active: false` で外す。
    /// イベントを取りこぼしたら**集合を空にする**（fail open）— 塞がったままに
    /// すると予定が二度と発火しない静かな停止になり、稀な二重発火より悪い。
    in_flight: Mutex<std::collections::HashSet<AgentId>>,
    /// **前判定が走行中の予定 ID**（Spec 28）。
    ///
    /// `timeoutSecs` の上限は 3600 秒あるので、5 分ごとの予定では probe が
    /// 次の予定時刻をまたぐ。走行中に来た発火は**消化せずスキップ**する
    /// （宛先が飛行中のときと同じ倒し方）。**これが無いとプロセスが積み上がり、
    /// 村ごと重くなる。**
    ///
    /// 粒度が予定 ID なのは、外す契機が probe の完了という**予定単位の事実**
    /// だから（`in_flight` が `AgentId` 単位なのは、外す契機に使える信号
    /// `AgentTyping` がエージェント単位でしか来ないため — 事情が逆）。
    probing: Mutex<std::collections::HashSet<String>>,
    /// 宛先が停止中で保留した 1 回きりの予定のうち、**知らせの行を書いたもの**（Spec 92）。
    ///
    /// 保留は消化しないので、何も覚えないと tick のたびに同じ行が会話へ出る。
    /// 鍵は（予定 ID, 予定時刻）— 時刻を直した予定は別の保留として 1 回知らせる。
    /// プロセスの寿命で、保存しない（再起動の後に 1 行出るのは、まだ保留中だという事実）。
    held_notified: Mutex<std::collections::HashSet<(String, u64)>>,
    /// 目標の門で止めた予定のうち、**ログの行を書いたもの**（Spec 92）。鍵は（予定 ID, 予定時刻, 理由）。
    ///
    /// 門で残した 1 回きりの予定は、目標が再開されるまで tick のたびに同じ門に当たる。
    /// 覚えないと `goal gate:` が tick の間隔で増え続ける。プロセスの寿命で、保存しない。
    gate_noted: Mutex<std::collections::HashSet<(String, u64, &'static str)>>,
    /// 根のターンの完了を待っている要約（Spec 28 の `summarizeAfter`）。
    ///
    /// キーは**発火の宛先**（因果の根）。`AgentTyping { active: false }` を
    /// 受けた時点で取り出し、集めた参加者ごと要約へ渡す。
    ///
    /// **`in_flight` と同じ合図に相乗りしている。** 別の完了検知を作ると、
    /// 片方だけが取りこぼす形が生まれる（イベントの取りこぼしで `in_flight` が
    /// fail open で空にされるとき、こちらだけ残ると要約が永遠に待つ）。
    /// ゆえに**取りこぼしでは一緒に捨てる** — 要約は次の発火でやり直せる。
    ///
    /// 値の 2 つ目は**根の会話**（Spec 75 凍結 7・8）。取り出すのは個体と会話の両方が一致した
    /// `AgentTyping { active: false }` だけで、要約はこの会話から読みこの会話へ書く。
    pending_summaries: Mutex<HashMap<AgentId, (Participants, SessionRef)>>,
    /// 根のターンの完了を待っている後判定（Spec 46）。
    ///
    /// キーは**発火の宛先**（因果の根）。`pending_summaries` と**同じ合図に
    /// 相乗り**するが、**受け手は排他** — 後判定つきの予定は配送時にこちらへ
    /// だけ登録し、要約は後判定ループが確定してから走らせる（D2 の直列。
    /// 両方へ登録すると試行ごとに要約が発火して課金が試行回数ぶん増える）。
    ///
    /// 取りこぼし（Lagged）では `pending_summaries` と一緒に捨てる —
    /// 完了の合図が来ない以上、待ち続けても起点は二度と来ない。
    /// 検収は次の発火がやり直す（毒タスクの残余として契約に明記済み）。
    pending_acceptances: Mutex<HashMap<AgentId, schedules::AcceptancePending>>,
    /// 予定ごとの**直近 1 回**の検収の結末（Spec 46）。プロセス寿命。
    ///
    /// `last_probe` と同じ器・同じ理由 — 不一致・失敗は会話ログへ流さないが
    /// 沈黙にもしない。再起動後の診断は `fuseforks.log` の `acceptance:` 行。
    last_acceptance: Mutex<HashMap<String, crate::schedule_probe::ProbeReport>>,
    /// 予定ごとの**直近 1 回**の判定の結末（Spec 28 D8）。
    ///
    /// **画面のためだけに持つ。** 不一致・失敗は会話ログへ流さない（5 分ごとの
    /// 監視で毎回 System 行が出ると本物の通知が埋まる）が、**沈黙にもしない** —
    /// 特に `error` / `timeout` は人が直せるので、どこかに出す価値がある。
    ///
    /// プロセス寿命（波の記録と同じ）。**再起動後は `fuseforks.log` の
    /// `schedule probe:` 行が診断を担う**ので、第 2 の永続ファイルは作らない。
    last_probe: Mutex<HashMap<String, crate::schedule_probe::ProbeReport>>,
}

/// 前判定コマンドの実行が端末で承認されているかを答える。
///
/// **実装は GUI 層に置く**（`{app_data_dir}/probe_approvals.json`）。コアは
/// workspace しか知らないので、**承認を workspace の中に置くと承認ごと配布され、
/// 防御にならない**（攻撃者が書けるファイルに承認を書く形になる）。
///
/// **読むだけの口。** 書き込みは `tauri::command` の層に閉じてあり、
/// ここから承認を足す経路は無い — モデルが `schedules.json` を `file write` で
/// 書いても承認は付かない（Spec 28 D10）。
pub trait ProbeApprovals: Send + Sync {
    /// この鍵の前判定を、この端末で実行してよいか。
    fn is_approved(&self, key: &str) -> bool;
}

/// エージェント別 MCP の実行時状態（プロセス寿命）。
struct AgentMcpState {
    /// 接続本体。読み込み失敗時は空。
    manager: crate::mcp::McpManager,
    /// `mcp.json` の読み込み失敗（外部編集起因。失敗二分類 (1')）。
    load_error: Option<String>,
}

/// IPC へ返すエージェント別 MCP の状態。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentMcpStatus {
    /// 稼働中（= 個別接続が存在する）か。停止中は未接続で、次回起動で繋がる。
    pub running: bool,
    /// `mcp.json` の読み込み失敗。`None` なら読めている（または未設定）。
    pub load_error: Option<String>,
    /// サーバー単位の接続状態（稼働中のみ。停止中は空）。
    pub servers: Vec<crate::mcp::McpServerStatus>,
}

impl Shared {
    /// イベントを押し出す。購読者が居なければ黙って捨てる。
    fn emit(&self, event: CoreEvent) {
        let _ = self.events.send(event);
    }

    /// コマンドの承認モード（Spec 61）。提示と実行の `ToolContext` がここから読む。
    fn run_approval(&self) -> crate::command::RunApproval {
        crate::command::RunApproval::from_u8(
            self.run_approval.load(std::sync::atomic::Ordering::Relaxed),
        )
    }

    /// 承認待ちの印（Spec 72 D5）を立てる / 外す。**変わったときだけ**
    /// [`CoreEvent::ApprovalStopped`] を出す — 外す点は 4 つあり、立っていない個体で
    /// 毎回イベントが出ると画面が取り直しを繰り返す。
    fn set_approval_stopped(&self, id: &AgentId, session: &SessionRef, stopped: bool) {
        let key = (id.clone(), session.label().to_owned());
        let changed = {
            let mut set = self.approval_stopped_lock();
            if stopped {
                set.insert(key, None).is_none()
            } else {
                set.remove(&key).is_some()
            }
        };
        if changed {
            self.emit(CoreEvent::ApprovalStopped {
                agent_id: id.clone(),
                stopped,
                session_id: session.label().to_owned(),
            });
        }
    }

    /// 印を立て、止まったターンの控えを添える（Spec 72 D5 の立てる点 + Spec 80 凍結 4）。
    /// 続行（`resume_after_approval`）はこの控えから止まったターンの根を引き継ぐ。
    fn mark_approval_stopped(&self, id: &AgentId, session: &SessionRef, link: crate::causal::TurnLink) {
        let key = (id.clone(), session.label().to_owned());
        let changed = self.approval_stopped_lock().insert(key, Some(link)).is_none();
        if changed {
            self.emit(CoreEvent::ApprovalStopped {
                agent_id: id.clone(),
                stopped: true,
                session_id: session.label().to_owned(),
            });
        }
    }

    /// その個体の、その会話の止まったターンの控え（Spec 80 凍結 4）。印が無ければ `None`。
    fn approval_stopped_link(&self, id: &AgentId, session: &str) -> Option<crate::causal::TurnLink> {
        self.approval_stopped_lock()
            .get(&(id.clone(), session.to_owned()))
            .cloned()
            .flatten()
    }

    /// その個体の印を**会話を問わず**全部外す（`stop_agent` / `delete_agent`。Spec 72 D5 (c)）。
    /// 受信箱の無い個体に「続けさせる」は届かない。外れた会話ごとにイベントを出す。
    fn clear_approval_stopped_of(&self, id: &AgentId) {
        let cleared: Vec<String> = {
            let mut set = self.approval_stopped_lock();
            let sessions: Vec<String> = set
                .keys()
                .filter(|(agent, _)| agent == id)
                .map(|(_, session)| session.clone())
                .collect();
            set.retain(|(agent, _), _| agent != id);
            sessions
        };
        for session_id in cleared {
            self.emit(CoreEvent::ApprovalStopped {
                agent_id: id.clone(),
                stopped: false,
                session_id,
            });
        }
    }

    /// その会話の印を**個体を問わず**全部外す（会話を消したとき。Spec 75 凍結 5 の追補）。
    /// 外れた個体ごとにイベントを出す。
    fn clear_approval_stopped_in(&self, session_id: &str) {
        let cleared: Vec<AgentId> = {
            let mut set = self.approval_stopped_lock();
            let agents: Vec<AgentId> = set
                .keys()
                .filter(|(_, session)| session == session_id)
                .map(|(agent, _)| agent.clone())
                .collect();
            set.retain(|(_, session), _| session != session_id);
            agents
        };
        for agent_id in cleared {
            self.emit(CoreEvent::ApprovalStopped {
                agent_id,
                stopped: false,
                session_id: session_id.to_owned(),
            });
        }
    }

    /// 全個体の印を外す。**保存先の無い村の新規チャットだけ**が使う — 会話の単位が無く、
    /// 白紙にした会話へ「続けてください」を届けないため（Spec 72 D5 (d) は保存先のある村では
    /// Spec 75 凍結 5 で撤回した）。
    fn clear_all_approval_stopped(&self) {
        let cleared: Vec<(AgentId, String)> =
            self.approval_stopped_lock().drain().map(|(key, _)| key).collect();
        for (agent_id, session_id) in cleared {
            self.emit(CoreEvent::ApprovalStopped {
                agent_id,
                stopped: false,
                session_id,
            });
        }
    }

    /// その個体に、その会話の承認待ちの印が立っているか。
    fn is_approval_stopped(&self, id: &AgentId, session: &str) -> bool {
        self.approval_stopped_lock()
            .contains_key(&(id.clone(), session.to_owned()))
    }

    /// その個体の印が立っている会話（並びは ID 順）。
    fn approval_stopped_sessions(&self, id: &AgentId) -> Vec<String> {
        let mut sessions: Vec<String> = self
            .approval_stopped_lock()
            .keys()
            .filter(|(agent, _)| agent == id)
            .map(|(_, session)| session.clone())
            .collect();
        sessions.sort();
        sessions
    }

    #[allow(clippy::type_complexity, reason = "提示した会話と提示したターンの控え（Spec 80 凍結 4）の組")]
    fn plan_sessions_lock(
        &self,
    ) -> std::sync::MutexGuard<'_, HashMap<u64, (SessionRef, Option<crate::causal::TurnLink>)>> {
        self.plan_sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// 波の記録の上限で押し出された確認待ちの提案を片付ける（Spec 77 #14）。
    ///
    /// 提示した会話の控え（`plan_sessions`）を外し、破棄の事実をその会話へ System 行で残す
    /// （`discard_plan_wave` と同じ書き先）。控えを外すのは承認と破棄の 2 か所だけで、どちらも提案が
    /// 記録に残っていることを先に確かめるので、押し出された提案には届かない — ここで外さないと、参照が
    /// 再起動まで残って提示した会話を削除できない（`SessionBusy`）。提案も何の知らせもなく消える。
    async fn release_evicted_proposals(&self, evicted: Vec<crate::plan::EvictedProposal>) {
        if evicted.is_empty() {
            return;
        }
        let language = self
            .world
            .read()
            .await
            .language()
            .unwrap_or(crate::world::Language::Ja);
        for proposal in evicted {
            let crate::plan::EvictedProposal { plan_id, agent_id, wave } = proposal;
            let session = self
                .plan_sessions_lock()
                .remove(&plan_id)
                .map_or_else(|| self.open_ref(), |(session, _)| session);
            note!("plan evicted: agent={agent_id} plan_id={plan_id} wave={wave}");
            self.emit(CoreEvent::PlanWaveDiscarded { plan_id });
            let capacity = crate::plan::PLAN_WAVE_CAPACITY;
            let notice = match language {
                crate::world::Language::Ja => format!(
                    "計画（波 {wave}）は破棄されました（作業状況の記録が上限の {capacity} 件に達したため）。"
                ),
                crate::world::Language::En => format!(
                    "The plan (wave {wave}) was discarded because the plan-wave record reached its limit of {capacity}."
                ),
            };
            self.record(
                AgentMessage::new(Endpoint::System, Endpoint::User, notice, 0),
                &session,
            )
            .await;
        }
    }

    fn approval_stopped_lock(
        &self,
    ) -> std::sync::MutexGuard<'_, std::collections::HashMap<(AgentId, String), Option<crate::causal::TurnLink>>> {
        self.approval_stopped
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// ツール呼び出しのリング（Spec 57）を握る。
    ///
    /// **毒されたロックでも中身を使う** — 握ったまま panic した別のターンのせいで、
    /// 以後の全ターンのツール実行が落ちる形にしない（守っているのは表示用の
    /// 写しで、壊れて困る不変条件は中に無い）。
    fn tool_calls_lock(&self) -> std::sync::MutexGuard<'_, crate::tool_calls::ToolCallStore> {
        self.tool_calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// 盤の写しを握る。毒されたロックでも中身を使う（[`Self::tool_calls_lock`] と同じ判断）。
    fn activity_lock(&self) -> std::sync::MutexGuard<'_, crate::activity::ActivityStore> {
        self.activity
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn emit_activity(&self, change: crate::activity::ActivityChange) {
        let crate::activity::ActivityChange { root_id, session_id, origin, label, started_at_ms, turn } = change;
        self.emit(CoreEvent::ActivityChanged { root_id, session_id, origin, label, started_at_ms, turn });
    }

    /// ターンの始まりを盤へ書いて知らせる（Spec 88 凍結 3）。
    async fn activity_begin(&self, agent_id: &AgentId, envelope: &Envelope) {
        // 確認待ちの計画を持つ依頼は押し出さない（凍結 4）。
        let pinned = self.plan_waves.read().await.pending_roots();
        let cause = &envelope.cause;
        let turn = crate::activity::ActivityTurn {
            turn_id: envelope.incoming.id.clone(),
            parent_id: cause.parent.clone(),
            agent_id: agent_id.clone(),
            via: cause.via,
            plan_wave: cause.plan_wave,
            started_at_ms: chrono::Utc::now().timestamp_millis().max(0) as u64,
            elapsed_ms: None,
            stop: None,
            handed_to: Vec::new(),
        };
        let root_message = (cause.via == crate::causal::TurnVia::Root).then_some(&envelope.incoming);
        let change = self.activity_lock().begin(
            &cause.root,
            envelope.session.id(),
            root_message,
            turn,
            &pinned,
        );
        self.emit_activity(change);
    }

    /// ターンの終わりを盤へ書いて知らせる。もう終わっているターンには何もしない（凍結 3）。
    fn activity_finish(
        &self,
        root_id: &str,
        turn_id: &str,
        stop: crate::session_store::TurnStop,
        elapsed_ms: u64,
        handed_to: Vec<AgentId>,
    ) {
        let change = self.activity_lock().finish(root_id, turn_id, stop, elapsed_ms, handed_to);
        if let Some(change) = change {
            self.emit_activity(change);
        }
    }

    /// ログへ追記し、保存先へ書き、[`CoreEvent::MessageSent`] を発行する。
    ///
    /// `Shared.log` の [`OrchestratorConfig::log_capacity`] は**メモリ上の上限で
    /// あって保存の上限ではない**（Spec 12）。リングから落ちた発話もファイルには
    /// 残り、起動時に末尾 `log_capacity` 件だけを読み戻す。
    ///
    /// **書き先は `session`（Spec 75 凍結 2）。** その会話がいま開いていれば今までどおり
    /// ログの輪へ積み・保存し・`MessageSent` を出す。開いていなければ**保存だけ**して、
    /// 輪にも積まず `MessageSent` も出さず、`SessionUpdated` を出す（画面は開いている会話の
    /// 発話だけを出すので、コアの側で決まる）。判定と書き込みは開いている会話の lock の下。
    async fn record(&self, message: AgentMessage, session: &SessionRef) {
        let _gate = self.switch_gate.read().await;
        self.record_locked(message, session).await;
    }

    /// 村全体の知らせを書く（Spec 75 凍結 9）。入退室・役職・判断役の無効化・停止中で
    /// 飛ばした予定は**どの依頼の因果にも属さない**ので、書いた時点で開いている会話へ。
    async fn record_open(&self, message: AgentMessage) {
        let _gate = self.switch_gate.read().await;
        let session = self.open_ref();
        self.record_locked(message, &session).await;
    }

    /// [`Self::record`] の本体。呼び出し側が `switch_gate` の read を持っていること。
    async fn record_locked(&self, message: AgentMessage, session: &SessionRef) {
        if self.is_open(session) {
            {
                let mut log = self.log.write().await;
                if log.len() >= self.config.log_capacity {
                    // 先頭から捨てる。容量に達したあと無制限に伸ばすと、
                    // 長時間の稼働でメモリを食い潰す。
                    let overflow = log.len() + 1 - self.config.log_capacity;
                    log.drain(..overflow);
                }
                log.push(message.clone());
            }
            self.persist(&SessionRecord::message(message.clone()), session);
            self.emit(CoreEvent::MessageSent { message });
            return;
        }
        self.persist(&SessionRecord::message(message.clone()), session);
        note!(
            "session write: kind=message session={} open={} from={}",
            session.label(),
            self.current_session(),
            turn::endpoint_log_label(&message.from),
        );
        self.emit(CoreEvent::SessionUpdated {
            session_id: session.label().to_owned(),
            from: message.from,
            to: message.to,
        });
    }

    /// いま開いているセッションの ID。
    fn current_session(&self) -> String {
        match self.session_id.read() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// いま開いている会話への参照（Spec 75 凍結 1 — 対象を持たない新しい根が取る）。
    /// 保存先の無い村では [`SessionRef::none`]。
    fn open_ref(&self) -> SessionRef {
        if self.sessions.is_none() {
            return SessionRef::none();
        }
        self.session_refs.issue(&self.current_session())
    }

    /// 会話 `id` への参照（対象が会話を持つ根 — 印・波・発火の会話を取り直すとき）。
    fn ref_to(&self, id: &str) -> SessionRef {
        if self.sessions.is_none() {
            return SessionRef::none();
        }
        self.session_refs.issue(id)
    }

    /// 開いていない会話のプロンプトの材料を保存先から読む（Spec 75 凍結 4）。
    ///
    /// 開いている会話のターンはメモリの写し（`log` / 履歴 / `summaries`）を読むので、これは
    /// **開いていない会話に結び付いたターン**（切り替えの後に届いた委譲・受信箱で待っていた発話・
    /// `fresh` の予定）だけが通る。読めなければ WARN を 1 行出して空の材料を返す —
    /// **開いている会話の写しへ落とさない**（別の会話の履歴で考えると、答えが根の会話に混ざる）。
    fn stored_view(&self, session: &SessionRef, agent_id: &AgentId) -> StoredView {
        let (Some(store), Some(session_id)) = (self.sessions.as_ref(), session.id()) else {
            return StoredView::default();
        };
        let log = store
            .tail_messages(session_id, self.config.log_capacity)
            .unwrap_or_else(|err| {
                note!("WARN session store: 会話 `{session_id}` の会話ログを読めませんでした: {err}");
                Vec::new()
            });
        let (history, summary) = match store.restore_histories(session_id, self.config.history_turns)
        {
            Ok(mut restored) => (
                restored.histories.remove(agent_id).unwrap_or_default(),
                restored.summaries.remove(agent_id),
            ),
            Err(err) => {
                note!("WARN session store: 会話 `{session_id}` の履歴を読めませんでした: {err}");
                (Vec::new(), None)
            }
        };
        StoredView {
            log,
            history,
            summary,
        }
    }

    /// その会話がいま開いているか。**`switch_gate` の read を持って呼ぶ**（持たずに呼ぶと、
    /// 判定と書き込みの間に切り替わりうる）。保存先の無い村の参照は常に開いている扱い（凍結 13）。
    fn is_open(&self, session: &SessionRef) -> bool {
        session.id().is_none_or(|id| id == self.current_session())
    }

    /// 開いているセッションを差し替える。以後の書き込みは新しい側へ着地する。
    fn set_session(&self, session_id: &str) {
        match self.session_id.write() {
            Ok(mut guard) => *guard = session_id.to_owned(),
            Err(poisoned) => *poisoned.into_inner() = session_id.to_owned(),
        }
    }

    /// **要約は始めたときの会話に結び付ける**（Spec 75 凍結 7）。材料・`coversUpToSeq`・保存・
    /// System 行はすべて `session`。メモリ上の要約の差し替えと履歴の畳みは、その会話が**いま
    /// 開いているときだけ** — 要約の LLM 呼び出しの間に会話を切り替えても、開いた会話の履歴は
    /// 畳まない。人が押した要約は押した時点で開いている会話、予定の完了後要約は根の会話。
    async fn summarize_agents(
        &self,
        session: &SessionRef,
        only: Option<&std::collections::HashSet<AgentId>>,
    ) -> CoreResult<usize> {
        let store = self.session_store()?;
        let Some(session_id) = session.id().map(str::to_owned) else {
            return Ok(0);
        };

        // 材料を先に集める。LLM 呼び出しの間、world のロックは持たない。
        //
        // **対象は稼働中のサーヴァントだけ。** 要約の目的は「以後のプロンプトを
        // 短くする」ことで、停止中の個体には以後のターンが無い。それでも呼べば、
        // **参加していない個体のぶんまで押した人がトークンを払う**ことになる。
        // 履歴は停止しても消えない（Spec 12 P2）ので、起動して会話へ加わってから
        // 押せばそのとき要約される — 取り逃がしにはならない。
        let mut skipped = 0usize;
        let gate = self.switch_gate.read().await;
        // **境界と写しは world の読み取りロックの下で一緒に取る**（Spec 77 N11）。往復は `push_exchange` が
        // world の書き込みロックの下で「履歴へ積む」と「保存先へ書く」を一緒に行うので、このロックを持つ間は
        // 1 往復も積まれない。境界を先に別に取ると、その間に積まれた往復が要約の本文に入ったうえで境界の
        // 外にも残り、再起動後に生の往復としても戻る（二重になる）。
        let world = self.world.read().await;
        // 覆う境界は**書く前に**取る。書いた後だと自分自身を覆う要約になり、
        // 「coversUpToSeq < 自身の seq」が破れる。
        let Some(covers_up_to_seq) = store.last_seq(&session_id)? else {
            return Ok(0);
        };
        // 材料はその会話から（凍結 4 と同じ規則）。開いていれば写し、開いていなければ保存先。
        let stored = if self.is_open(session) {
            None
        } else {
            Some(store.restore_histories(&session_id, self.config.history_turns)?)
        };
        let targets: Vec<(AgentId, String, ModelTemplate, Vec<ChatMessage>)> = {
            world
                .snapshots()
                .into_iter()
                .filter_map(|snapshot| {
                    // **対象の指定があればそれだけ**（Spec 28 D7 — 予定の因果に
                    // 参加して答えを返し終えた個体）。指定が無ければ稼働中の全員
                    // （人が「要約して続ける」を押した従来の経路）。
                    if only.is_some_and(|ids| !ids.contains(&snapshot.id)) {
                        return None;
                    }
                    let record = world.agent(&snapshot.id).ok()?;
                    let history = match &stored {
                        Some(restored) => restored.histories.get(&snapshot.id).cloned().unwrap_or_default(),
                        None => record.history.clone(),
                    };
                    if history.is_empty() {
                        return None;
                    }
                    if !record.status.is_active() {
                        skipped += 1;
                        return None;
                    }
                    let template = world.template(&record.spec.model_template_id).ok()?.clone();
                    Some((
                        snapshot.id.clone(),
                        record.spec.name.clone(),
                        template,
                        history,
                    ))
                })
                .collect()
        };
        drop(world);
        let stored_summaries = stored.map(|restored| restored.summaries);
        drop(gate);

        let mut done = 0usize;
        for (agent_id, name, template, history) in targets {
            // 要約の要約を許す（`coversUpToSeq` が単調増加するので循環しない）。
            let previous = match &stored_summaries {
                Some(summaries) => summaries.get(&agent_id).cloned(),
                None => self.summaries.read().await.get(&agent_id).cloned(),
            };

            // 畳む前の通数と文字数。ログに出す — 「4 往復を要約に置き換えた」のか
            // 「40 往復ぶんか」で、要約の効きの読み方がまるで違う。
            //
            // **文字数のほうが本体**（2026-08-03 の実機で判明）。要約が畳んだ履歴より
            // 大きくなることが実際に起きる（opus が 1 往復を 1,163 字に書き広げた）。
            // しかも要約は滑る窓と違って落ちないので、**膨らんだぶんは以後の全ターンに
            // 乗り続ける**。通数だけでは、その損得が 1 行から読めない。
            let history_msgs = history.len();
            let history_chars: usize = history.iter().map(|m| m.content.chars().count()).sum();
            let mut messages = Vec::with_capacity(history_msgs + 3);
            messages.push(ChatMessage::system(SUMMARY_SYSTEM));
            if let Some(previous) = &previous {
                messages.push(ChatMessage::user(format!(
                    "## 前回までの経緯（既存の要約）\n{previous}"
                )));
                messages.push(ChatMessage::assistant("承知しました。"));
            }
            // 畳むときに「写しの後に積まれた往復」を見分けるため、写しを残しておく（Spec 77 #11）。
            let snapshot = history.clone();
            messages.extend(history);
            messages.push(ChatMessage::user(SUMMARY_INSTRUCTION));

            let backend = match self.backend_for(&template).await {
                Ok(backend) => backend,
                Err(err) => {
                    note!("WARN summarize: {agent_id}（{name}）のバックエンドを組めません: {err}");
                    continue;
                }
            };
            let request = ChatRequest {
                model: template.model.clone(),
                messages,
                // 要約にツールは要らない。提示すると呼びに行く個体が出て、
                // 1 回で終わるはずの呼び出しがループになる。
                tools: Vec::new(),
                tool_choice: crate::llm::ToolChoice::None,
                temperature: template.temperature,
                max_tokens: template.max_output_tokens,
                effort: template.effort,
                cacheable_prefix_len: 0,
            };
            let response = match backend.chat(request).await {
                Ok(response) => response,
                Err(err) => {
                    note!("WARN summarize: {agent_id}（{name}）の要約に失敗しました: {err}");
                    continue;
                }
            };

            // **使ったトークンは必ず数える。** 要約はターンループの外で走る
            // LLM 呼び出しなので、ここで積まないと**押した人が払った分がどの
            // 数字にも現れない** — カードの累計にも、村の集計にも、ログにも。
            // 失敗した呼び出しぶんも課金されるが、それは response が無いので
            // 数えられない（プロバイダが usage を返さない経路と同じ扱い）。
            let usage = response.usage;
            if let Ok(record) = self.world.write().await.agent_mut(&agent_id) {
                record.total_tokens += usage.total();
                record.prompt_tokens += usage.prompt;
                record.cached_tokens += usage.cache_read;
            }
            let text = response.text.unwrap_or_default();
            // ターンの `turn:` 行と対になる 1 行。要約は会話ログに 1 行しか
            // 残らないので、**何にいくら掛かったか**はここにしか出ない。
            let summary_chars = text.chars().count();
            note!(
                "summarize: agent={agent_id} model={} covers_up_to={covers_up_to_seq} \
                 folded_msgs={history_msgs} folded_chars={history_chars} \
                 summary_chars={summary_chars} prompt={} cached={} total={}",
                template.model,
                usage.prompt,
                usage.cache_read,
                usage.total()
            );
            // 短くならなかった要約は、以後の全ターンで払い続ける固定費になる
            // （履歴は滑る窓で落ちるが、要約は落ちない）。**機構では止めない** —
            // 止めると「要約したのに畳まれない」状態が画面から読めなくなる。
            // 計器だけ置いて、頻度を見てから決める。
            if summary_chars >= history_chars {
                note!(
                    "WARN summarize: {agent_id}（{name}）の要約が元の履歴より長くなりました\
                     （{history_chars} 字 → {summary_chars} 字）。この会話ではプロンプトは\
                     短くなりません — 畳む履歴が増えてから押すほうが効きます"
                );
            }

            if text.trim().is_empty() {
                note!("WARN summarize: {agent_id}（{name}）の要約が空でした（履歴は畳みません）");
                continue;
            }

            // 保存はその会話へ。メモリの差し替えと畳みは、その会話がいま開いているときだけ
            // （凍結 7）。判定は開いている会話の lock の下（凍結 3）。
            let _gate = self.switch_gate.read().await;
            self.persist(
                &SessionRecord::summary(&agent_id, text.clone(), covers_up_to_seq),
                session,
            );
            if !self.is_open(session) {
                done += 1;
                continue;
            }
            self.summaries
                .write()
                .await
                .insert(agent_id.clone(), text);
            // 畳むのは**保存が済んでから**。先に畳むと、保存に失敗した瞬間に
            // 履歴も要約も無い状態になる。
            //
            // **写しの後に積まれた往復は残す**（Spec 77 #11）。要約の LLM を待つ間に終わったターンの往復は、
            // 写しにも要約にも入っていない。旧実装は `clear()` で全部消し、その個体は直前のやり取りを忘れた
            // （保存先には残るので、開き直すか再起動すると戻る — 実行中と再開後で履歴が食い違っていた）。
            if let Ok(record) = self.world.write().await.agent_mut(&agent_id) {
                let keep = crate::world::appended_since(&snapshot, &record.history);
                let folded = record.history.len() - keep;
                record.history.drain(..folded);
            }
            done += 1;
        }

        if done > 0 || skipped > 0 {
            // 飛ばした相手が居るなら**必ず言う**。黙って対象外にすると、
            // 「要約したのに次のターンが短くならない」個体の理由が画面から消える。
            // 次の道も書く（#44 の規律）— 起動してから押せば要約される。
            // System 行は記録時の言語で書く（Spec 35 D6）。
            let language = self
                .world
                .read()
                .await
                .language()
                .unwrap_or(crate::world::Language::Ja);
            let note = match (skipped > 0, language) {
                (true, crate::world::Language::Ja) => format!(
                    "（停止中の {skipped} 体は要約していません。起動してからもう一度押すと、\
                     その相手も要約されます）"
                ),
                (true, crate::world::Language::En) => format!(
                    " ({skipped} stopped agent(s) were not summarized. Start them and \
                     press again to include them.)"
                ),
                (false, _) => String::new(),
            };
            // **文言を経路で分ける。** 予定の完了後に走った要約を「押しました」の
            // 文面で出すと、押していない人が自分の操作だと読む。
            let headline = match (only.is_some(), language) {
                (true, crate::world::Language::Ja) => {
                    format!("予定の完了後に {done} 体の記憶を要約しました。")
                }
                (false, crate::world::Language::Ja) => {
                    format!("稼働中の {done} 体の記憶を要約しました。")
                }
                (true, crate::world::Language::En) => {
                    format!("Summarized the memory of {done} agent(s) after the scheduled run finished.")
                }
                (false, crate::world::Language::En) => {
                    format!("Summarized the memory of {done} running agent(s).")
                }
            };
            let body = match language {
                crate::world::Language::Ja => format!(
                    "{headline}以後のやり取りは要約を踏まえて続きます\
                     （元のやり取りは消えていません — 「会話一覧」の書き出しから\
                     読めます）{note}"
                ),
                crate::world::Language::En => format!(
                    "{headline} Future turns continue from the summary. (Nothing is \
                     lost — the original exchanges can be read via the conversation \
                     list's export.){note}"
                ),
            };
            self.record(AgentMessage::new(Endpoint::System, Endpoint::User, body, 0), session)
                .await;
        }
        Ok(done)
    }


    /// 会話の保存先。開けていなければエラー。
    fn session_store(&self) -> CoreResult<&SessionStore> {
        self.sessions.as_ref().ok_or_else(|| CoreError::SessionStore {
            path: self.store.root().join("sessions.redb").display().to_string(),
            operation: "open",
            reason: "会話の保存先が開けていません".to_owned(),
        })
    }

    /// 会話を開き、投影（広場ログ・履歴・要約）を張り直す。
    ///
    /// **`Orchestrator::switch_to` の本体。** 予定の発火（Spec 28 の
    /// `sessionMode: fresh`）は `Orchestrator` を持たずに切り替える必要があるので、
    /// 規律を 2 箇所に書かないためにここへ置いてある。
    ///
    /// # Errors
    /// 保存先が開けていない、または読み込みに失敗した場合。
    async fn open_session(&self, session_id: &str) -> CoreResult<()> {
        let store = self.session_store()?;

        // 開いている会話の lock の write（Spec 75 凍結 3）。これを持っている間、「開いているか」で
        // 分岐する書き手は待つ — 読み直しと書き込みが混ざらないので、切り替えの前に書かれた
        // 記録は読み直しに含まれ、後に書かれた記録は開いた会話のメモリへ積まれる（1 回だけ載る）。
        let _gate = self.switch_gate.write().await;

        // 保存先を先に読む。**この間 `world` は持たない**（読み直しの間に全個体のターンを
        // 止めない）。読めなければ何も差し替えずに返る（メモリも開いている会話もそのまま）。
        let messages = store.tail_messages(session_id, self.config.log_capacity)?;
        let restored = store.restore_histories(session_id, self.config.history_turns)?;
        {
            let mut world = self.world.write().await;
            world.clear_histories();
            for (agent_id, history) in restored.histories {
                if let Ok(record) = world.agent_mut(&agent_id) {
                    record.history = history;
                }
            }
        }
        *self.log.write().await = messages;
        // 要約も差し替える（Spec 12 P4）。前の会話の要約が残ると、開いた会話とは
        // 無関係な「これまでの経緯」が次のターンへ混ざる。
        *self.summaries.write().await = restored.summaries;
        // ここで差し替える。以後の書き込みは新しい側へ着地する。
        self.set_session(session_id);

        // 前の会話の引数と出力を持ち続けない（Spec 57）。画面の行は
        // `ConversationCleared` で消えるので、詳細だけ残る状態を作らない。
        self.tool_calls_lock().clear();
        // 承認待ちの印は**消さない**（Spec 75 凍結 5。Spec 72 D5 (d) を撤回）— 印は会話ごとに
        // 持つので、切り替え先の会話に別の会話の帯は出ず、止まった会話へ戻れば「続けさせる」が出る。
        self.emit(CoreEvent::ConversationCleared);
        self.emit(CoreEvent::SessionSwitched {
            session_id: session_id.to_owned(),
        });
        Ok(())
    }

    /// レコードを 1 件保存する。**失敗しても村は止めない。**
    ///
    /// 保存できないこと（ディスク満杯・権限・ファイル破損）は、会話を続けない
    /// 理由にならない。代わりに WARN を 1 行出す — 黙って落とすと、再開したとき
    /// 初めて欠落に気づくことになる。
    ///
    /// redb の書き込みは同期で 1 本に直列化されるが、1 件の追記は短い
    /// （実測 40,000 件で 271 ms = 1 件あたり約 7 マイクロ秒）。**トランザクションを
    /// `await` を跨いで持たない**という契約は、この関数が同期で閉じることで守られる。
    ///
    /// 戻り値は**書けたか**。保存先を持たない村・書けなかった村では偽で、
    /// 呼び出し側は「保存されたことを前提にする後続」（Spec 39 の `TurnRecorded`）を
    /// 抑える。ここで `Err` にしないのは Spec 12 の規律（保存の失敗は WARN 1 行で続行）。
    ///
    /// **書き先は `session`（Spec 75 凍結 2）。** 暗黙に開いている会話を読む形は残さない —
    /// 書き込んだ瞬間に開いている会話へ書くと、処理中に会話を切り替えたとき答えが別の会話へ移る。
    fn persist(&self, record: &SessionRecord, session: &SessionRef) -> bool {
        let Some(store) = self.sessions.as_ref() else {
            return false;
        };
        // 保存先のある村の参照は必ず会話 ID を持つ（`open_ref` / `ref_to` が発行する）。
        let Some(session_id) = session.id() else {
            return false;
        };
        if let Err(err) = store.append(session_id, record) {
            note!("WARN session store: 会話 `{session_id}` へ保存できませんでした: {err}");
            return false;
        }
        true
    }

    /// 1 往復を履歴へ積み、**同じ内容を保存先へも書く**。
    ///
    /// 押し込む側と保存側を別々に書かない。分けると片方だけ更新される経路が生まれ、
    /// 再開後の履歴が実行中の履歴と食い違う — しかもその食い違いは画面に出ない。
    /// 呼び出し側は `world` の write guard を既に握っているので、guard を受け取る形にしてある。
    ///
    /// **`session` が開いていなければ保存だけ**（Spec 75 凍結 2）— メモリ上の履歴は開いている
    /// 会話の写しなので、別の会話の 1 往復を積むと、その個体だけ前の会話を覚えて始まる。
    /// `_gate` は開いている会話の lock の read（凍結 3）。`world` より先に取ったことを型で求める。
    fn push_exchange(
        &self,
        _gate: &OpenGate<'_>,
        world: &mut World,
        agent_id: &AgentId,
        session: &SessionRef,
        sent: &str,
        replied: &str,
    ) {
        // 既に消えたエージェントの往復は積まないし、保存もしない。
        // 保存だけ残ると、復元時に宛先の無い exchange が出てくる。
        let Ok(record) = world.agent_mut(agent_id) else {
            return;
        };
        if self.is_open(session) {
            record.push_exchange(sent, replied, self.config.history_turns);
        }
        self.persist(&SessionRecord::exchange(agent_id, sent, replied), session);
    }

    /// テンプレートに対応するバックエンドを取り出す。無ければ組み立てて覚える。
    ///
    /// 設定不備で代替へ退避した場合は [`CoreEvent::BackendDegraded`] で必ず通知し、
    /// **その結果を覚えない**。覚えてしまうと、原因を直しても次の発話で復帰できず、
    /// テンプレートを保存し直すまで偽の応答が続く。
    async fn backend_for(&self, template: &ModelTemplate) -> CoreResult<Arc<dyn LlmBackend>> {
        if let Some(backend) = self.backends.read().await.get(&template.id) {
            return Ok(Arc::clone(backend));
        }

        let resolution = self.factory.create(template)?;

        if let Some(reason) = resolution.degraded_reason {
            self.emit(CoreEvent::BackendDegraded {
                model_template_id: template.id.clone(),
                reason,
            });
            return Ok(resolution.backend);
        }

        self.backends
            .write()
            .await
            .insert(template.id.clone(), Arc::clone(&resolution.backend));
        Ok(resolution.backend)
    }

    /// 状態を変更し、変化があった場合のみイベントを発行する。
    ///
    /// **入退室の通知（Spec 06 P1）もここから出す。** 状態遷移はこの関数しか
    /// 通らない（単一路）ので、境界判定を呼び出し側へ散らさずに済む。
    async fn set_status(&self, id: &AgentId, status: AgentStatus) {
        // 変化の判定と、通知に要る材料（旧状態が稼働側だったか・表示名）を
        // 同じロックの中で取る。ロックの外で読み直すと、連続する遷移と
        // 競合して「変わった瞬間の名前」ではなくなる。
        let changed = {
            let mut world = self.world.write().await;
            match world.agent_mut(id) {
                Ok(record) if record.status != status => {
                    let was_running = record.status == AgentStatus::Running;
                    record.status = status;
                    Some((was_running, record.spec.name.clone()))
                }
                _ => None,
            }
        };
        let Some((was_running, name)) = changed else {
            return;
        };

        self.emit(CoreEvent::AgentStatusChanged {
            agent_id: id.clone(),
            status,
        });

        // 入退室の通知。Running / それ以外の境界をまたいだときだけ 1 件。
        // 起動失敗（Starting → Failed）はどちらも非稼働側なので出ない —
        // まだ場に現れていなかった者の失敗は入退室ではなく、進行役に
        // 「居ると思っていた」という誤った信念も発生していない（顔ぶれが示す）。
        let is_running = status == AgentStatus::Running;
        if was_running != is_running {
            // 語彙は状態語彙で統一する（オンライン/オフライン等のチャット風
            // 語彙を混ぜると、同じ状態に 2 つの言葉が並びモデルが対応を推測する）。
            // Failed だけ種別を伝える — 理由（last_error）は流さないが、
            // 失敗と正常停止の区別は進行役の次の一手を変える。
            // System 行は記録時の言語で書く（Spec 35 D6）。
            let language = self
                .world
                .read()
                .await
                .language()
                .unwrap_or(crate::world::Language::Ja);
            let text = match language {
                crate::world::Language::Ja => {
                    if is_running {
                        format!("{id}（{name}）が稼働を開始しました")
                    } else if status == AgentStatus::Failed {
                        format!("{id}（{name}）が失敗により停止しました")
                    } else {
                        format!("{id}（{name}）が停止しました")
                    }
                }
                crate::world::Language::En => {
                    if is_running {
                        format!("{id} ({name}) is now running")
                    } else if status == AgentStatus::Failed {
                        format!("{id} ({name}) stopped after a failure")
                    } else {
                        format!("{id} ({name}) stopped")
                    }
                }
            };
            // from: System / to: User。User 宛の発話は全エージェントにとって
            // 他人の会話なので、広場ログの is_mine 判定に誰も掛からず全員に
            // 見える。配送は起きない（record のみ。ターンを発火させない）。
            // 村全体の知らせ — 書いた時点で開いている会話へ（Spec 75 凍結 9）。
            self.record_open(AgentMessage::new(Endpoint::System, Endpoint::User, text, 0))
                .await;
        }
    }
}

/// 飛行中ターン 1 つぶんの割り込みハンドル（Spec 10）。
///
/// Phase 1 ではトークンは親を持たない単独生成。Phase 2 で封筒のトークンから
/// `child_token` で導出する形に変わる（親由来と自分宛が 1 トークンに畳み込まれ、
/// 検査は 1 本で足りる — 2 本を別々に見る設計は見忘れの席になるので採らない）。
struct TurnHandle {
    /// ターンの通し番号。割り込みの有効範囲はこの seq に束縛される。
    seq: u64,
    /// このターンの協調的キャンセル。検査点は周回境界だけ（契約の不変条件 1）。
    token: tokio_util::sync::CancellationToken,
    /// 最初の割り込み要求の時刻。System 行の「要求から N 秒」の起点。
    ///
    /// 2 回目以降の要求では上書きしない（利用者が連打しても、計測は
    /// 最初に押した瞬間から）。`std::sync::Mutex` なのは await を跨がないため。
    requested_at: std::sync::Mutex<Option<std::time::Instant>>,
    /// 作業中の発話の差し込み口（Spec 84・`steering_contract` 凍結 1）。
    ///
    /// **持つのは利用者が直接頼んだターンだけ**（封筒の `from` が `User` で `reply_to` が無い）。
    /// 委譲で呼ばれたターンに混ぜると、答えが依頼主の個体へ戻って利用者に届かない。
    steer: Option<SteerSlot>,
}

/// 稼働中エージェントのタスク制御。
struct TaskHandle {
    shutdown: watch::Sender<bool>,
    join: JoinHandle<()>,
}

/// 手動要約（Spec 12 P4）の役割指示。
///
/// **要約を作るのは本人**（そのエージェント自身のモデル）。別のモデルに
/// 要約させると、要約の文体と本人の文体が食い違い、次のターンで「自分が書いた
/// 覚え書き」として読めなくなる。
const SUMMARY_SYSTEM: &str = "あなたはこれから、自分自身の会話履歴を要約します。\
     要約は次のターン以降のあなた自身への覚え書きになります。";

/// 手動要約の最終指示。**要約だけを返させる**（前置きが混ざると、そのまま
/// 次のターンの文脈に載る）。
const SUMMARY_INSTRUCTION: &str = "ここまでのやり取りを、あなたが続きを進めるための覚え書きとしてまとめてください。\n\
     - 決まったこと・まだ決まっていないこと・次にやることを落とさない\n\
     - 固有名詞（ファイル名・ID・数値・URL）はそのまま残す\n\
     - 挨拶や相槌は落とす\n\
     - 箇条書きで、自分宛ての覚え書きとして書く\n\
     要約の本文だけを出力してください（前置きも後書きも要りません）。";


/// マルチエージェント・オーケストレーター。
///
/// GUI 層はこの型のメソッドだけを呼ぶ。内部の並行制御は外へ漏れない。
pub struct Orchestrator {
    shared: Arc<Shared>,
    tasks: Mutex<HashMap<AgentId, TaskHandle>>,
    stats_task: JoinHandle<()>,
    /// スケジューラ層の実行時状態（Spec 07）。ticker タスクと共有する。
    schedule_runtime: Arc<ScheduleRuntime>,
    /// 予定のティッカー。`run_schedules` が偽なら起こさないので `None`（Spec 64 D6）。
    schedule_task: Option<JoinHandle<()>>,
}

impl Orchestrator {

    /// 状態変化の購読を開始する。
    pub fn subscribe(&self) -> broadcast::Receiver<CoreEvent> {
        self.shared.events.subscribe()
    }

    // ---- 参照系 -------------------------------------------------------------

    /// 表示順に並んだ全エージェントの現在像。
    pub async fn snapshots(&self) -> Vec<AgentSnapshot> {
        self.shared.world.read().await.snapshots()
    }

    /// 単一エージェントの現在像。
    pub async fn snapshot(&self, id: &AgentId) -> CoreResult<AgentSnapshot> {
        self.shared.world.read().await.snapshot(id)
    }

    /// トポロジーの全辺。
    pub async fn edges(&self) -> Vec<TopologyEdge> {
        self.shared.world.read().await.edges()
    }

    /// 登録済みモデルテンプレート。
    pub async fn templates(&self) -> Vec<ModelTemplate> {
        self.shared.world.read().await.templates()
    }


    /// メッセージログ。`limit` を指定すると末尾からその件数だけ返す。
    pub async fn message_log(&self, limit: Option<usize>) -> Vec<AgentMessage> {
        let log = self.shared.log.read().await;
        match limit {
            Some(n) if n < log.len() => log[log.len() - n..].to_vec(),
            _ => log.clone(),
        }
    }

    /// plan 波の記録（Spec 08 — 波ペイン）。古い順・**実行中の波も含む**。
    ///
    /// 完了だけを返すと、再読み込みの瞬間に走っていた波が event でしか届かず
    /// 再投影の穴になる。フロントの突き合わせ規律（リスナー登録 → list →
    /// planId upsert）は data_contract の projection_rule が正。
    pub async fn list_plan_waves(&self) -> Vec<PlanWaveRecord> {
        self.shared.plan_waves.read().await.list()
    }

    /// 作業状況の盤の写し（Spec 88）。古い順・**走っている依頼も含む**。
    #[must_use]
    pub fn list_activity(&self) -> Vec<crate::activity::ActivityRequest> {
        self.shared.activity_lock().list()
    }

    /// ツール呼び出し 1 件の中身（Spec 57 — 会話ペインの行を開いたとき）。
    ///
    /// **`None` は「押し出された / 会話を切り替えた」でエラーではない。**
    /// 一覧を返す口は作っていない — 行の側（`ToolInvoked`）が鍵を運ぶ。
    #[must_use]
    pub fn tool_call(&self, call_id: u64) -> Option<crate::tool_calls::ToolCallDetail> {
        self.shared.tool_calls_lock().get(call_id)
    }

    /// 承認待ちの計画を、人が承認した最終形で配送する（Spec 43 — 編集窓の実行側）。
    ///
    /// `tasks` が配送の真実 — 提案との差分は取らない（D4。人が最後に見て押した
    /// 形が唯一の真実）。検証は run_plan と同じ 1 実装（凍結 3）を **dispatch
    /// 時点の接続**へ掛ける。配送は新しい因果の根（凍結 5 — 天井は村の
    /// `tokenBudget`、cancel は新しい root token で `interrupt_all` /
    /// 進行役への `interrupt_turn` が切る）。
    ///
    /// # Errors
    /// - [`CoreError::PlanWaveNotPending`] — 承認待ちの波ではない
    /// - [`CoreError::NotRunning`] — 進行役が停止中（D9。自動起動はしない）
    /// - [`CoreError::PlanDispatchInvalid`] — 検証に落ちた（空・非接続・重複）
    /// - [`CoreError::AgentNotFound`] — 検証役に未登録のエージェントを指定した
    ///
    /// `verifier` は計画の確認パネルで選んだ検証役（Spec 53 — `None` = なし）。
    /// **村の既定は読まない** — 押したときの値が真実（凍結 4 と同じ規律）。
    pub async fn dispatch_plan_wave(
        &self,
        plan_id: u64,
        tasks: Vec<crate::plan::PlanTaskInput>,
        verifier: Option<AgentId>,
    ) -> CoreResult<()> {
        let Some((coordinator, wave)) = self.shared.plan_waves.read().await.proposal(plan_id)
        else {
            return Err(CoreError::PlanWaveNotPending { plan_id });
        };

        // D9 — 開始時点の門。束ねの届け先が居ないまま撒かない。
        if self
            .shared
            .mailboxes
            .read()
            .await
            .get(&coordinator)
            .is_none()
        {
            return Err(CoreError::NotRunning {
                agent_id: coordinator.to_string(),
            });
        }

        if tasks.is_empty() {
            return Err(CoreError::PlanDispatchInvalid {
                detail: "tasks が空です".to_owned(),
            });
        }
        // 検証役は登録済みの個体だけ（plan_verifier_contract 凍結 6）。接続は問わない。
        if let Some(verifier) = &verifier {
            self.shared.world.read().await.agent(verifier)?;
        }

        // 検証と表示名の解決は dispatch 時点の world で行う（提示と dispatch の
        // 間に繋ぎ替えは起こりうる — run_plan の「検証は今」と同じ規律）。
        let (connected, displays) = {
            let world = self.shared.world.read().await;
            let record = world.agent(&coordinator)?;
            let connected = record.spec.connected_agents.clone();
            let displays: HashMap<AgentId, String> = tasks
                .iter()
                .map(|task| {
                    let display = world
                        .agent(&task.to)
                        .map(|r| r.spec.name.clone())
                        .unwrap_or_else(|_| task.to.to_string());
                    (task.to.clone(), display)
                })
                .collect();
            (connected, displays)
        };

        let mut accepted: Vec<(AgentId, String)> = Vec::with_capacity(tasks.len());
        for (index, task) in tasks.into_iter().enumerate() {
            let position = index + 1;
            match delegation::check_wave_target(
                &task.to,
                accepted.iter().map(|(existing, _)| existing),
                |t| connected.contains(t),
            ) {
                Some(delegation::WaveTaskDefect::NotConnected) => {
                    return Err(CoreError::PlanDispatchInvalid {
                        detail: format!(
                            "{position} 件目の宛先「{}」は進行役の接続先ではありません",
                            task.to
                        ),
                    });
                }
                Some(delegation::WaveTaskDefect::Duplicate) => {
                    return Err(CoreError::PlanDispatchInvalid {
                        detail: format!("宛先「{}」が同じ波に 2 回あります", task.to),
                    });
                }
                None => {}
            }
            accepted.push((task.to, task.message));
        }

        let announced: Vec<(AgentId, u32)> = accepted
            .iter()
            .map(|(to, message)| (to.clone(), message.chars().count() as u32))
            .collect();
        let started_at_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
        // 入口の proposal から ここまでの await の間に、もう 1 本の承認・破棄が遷移を済ませうる。
        // 遷移できたかは書き込みロックの中の 1 回で決める（Spec 77 #9 — 二重配送・破棄した計画の配送を防ぐ）。
        if !self
            .shared
            .plan_waves
            .write()
            .await
            .dispatch_wave(plan_id, &announced, started_at_ms)
        {
            return Err(CoreError::PlanWaveNotPending { plan_id });
        }

        let to_list = accepted
            .iter()
            .map(|(target, _)| target.as_str())
            .collect::<Vec<_>>()
            .join(",");
        let msg_chars: usize = accepted
            .iter()
            .map(|(_, message)| message.chars().count())
            .sum();
        // 実行の起点（人の操作）と配送の印を対で出す — dispatch: と wave: の
        // to= / msg_chars= が提示時（plan pending:）と違えば、編集がそのまま
        // 走った証拠になる（検収 2）。
        crate::note!(
            "plan dispatch: agent={coordinator} plan_id={plan_id} wave={wave} tasks={} to=[{to_list}] msg_chars={msg_chars}",
            accepted.len(),
        );
        crate::note!(
            "plan wave: agent={coordinator} wave={wave} tasks={} to=[{to_list}] msg_chars={msg_chars}",
            accepted.len(),
        );
        let source = self
            .shared
            .plan_sessions_lock()
            .get(&plan_id)
            .and_then(|(_, link)| link.clone());
        // 提示したターンが数えていた目標（Spec 92）。下で作る新しい財布も同じ目標に数える。
        let goal_id = source.as_ref().and_then(|link| link.goal.clone());
        self.shared.emit(CoreEvent::PlanWaveStarted {
            plan_id,
            agent_id: coordinator.clone(),
            wave,
            tasks: announced
                .iter()
                .map(|(to, msg_chars)| crate::plan::PlanTaskAnnounced {
                    to: to.clone(),
                    msg_chars: *msg_chars,
                })
                .collect(),
            started_at_ms,
            // 提示した会話（Spec 75 凍結 6）。控えは下の配送で取り出す。
            session_id: self
                .shared
                .plan_sessions_lock()
                .get(&plan_id)
                .map_or_else(|| self.shared.open_ref().label().to_owned(), |(s, _)| s.label().to_owned()),
            root_id: source.as_ref().map(|link| link.root.clone()),
            turn_id: source.map(|link| link.turn),
        });

        // 新しい因果の根（凍結 5）。天井の式は増やさない — ユーザー発話・
        // 予定の発火と同じ new_root_budget。目標に数えていた提示なら、続きも同じ目標に数える
        // （Spec 92・契約 11。人の承認なので目標の門では止めない）。
        let budget = goals::root_budget_for(
            &self.shared,
            goal_id.as_deref(),
            "-",
            goals::GoalRoot::PlanApproval,
        )
        .await
        .unwrap_or(None);
        let cancel = tokio_util::sync::CancellationToken::new();
        self.shared
            .wave_runs
            .lock()
            .await
            .insert(plan_id, (coordinator.clone(), cancel.clone()));
        // 配る先は計画を提示した会話（Spec 75 凍結 6）— 承認を押した時点で開いている会話ではない。
        // 控えが無い（起こらない形）ときだけ開いている会話へ落とす。
        // 提示したターンの控え（Spec 80 凍結 4）も一緒に取り出す — 波・束ねは提示した依頼の根へ入る。
        let (session, link) = self
            .shared
            .plan_sessions_lock()
            .remove(&plan_id)
            .unwrap_or_else(|| (self.shared.open_ref(), None));
        tokio::spawn(delegation::run_dispatched_wave(
            Arc::clone(&self.shared),
            coordinator,
            plan_id,
            wave,
            accepted,
            displays,
            budget,
            cancel,
            verifier,
            session,
            link,
        ));
        Ok(())
    }

    /// 承認待ちの計画を破棄する（Spec 43）。配送は一度も起きない。
    ///
    /// 破棄の事実は System 行として会話に残る（D3 — 進行役は次の依頼で
    /// 別の計画を立てられる）。
    ///
    /// # Errors
    /// [`CoreError::PlanWaveNotPending`] — 承認待ちの波ではない。
    pub async fn discard_plan_wave(&self, plan_id: u64) -> CoreResult<()> {
        let Some((coordinator, wave)) = self.shared.plan_waves.read().await.proposal(plan_id)
        else {
            return Err(CoreError::PlanWaveNotPending { plan_id });
        };
        // 承認と同じく、遷移できたかは書き込みロックの中で決める（Spec 77 #9）。
        if !self.shared.plan_waves.write().await.discard_wave(plan_id) {
            return Err(CoreError::PlanWaveNotPending { plan_id });
        }
        // 破棄の行は計画を提示した会話へ（Spec 75 凍結 6）。
        let session = self
            .shared
            .plan_sessions_lock()
            .remove(&plan_id)
            .map_or_else(|| self.shared.open_ref(), |(session, _)| session);
        crate::note!("plan discard: agent={coordinator} plan_id={plan_id} wave={wave}");
        self.shared.emit(CoreEvent::PlanWaveDiscarded { plan_id });

        let language = self
            .shared
            .world
            .read()
            .await
            .language()
            .unwrap_or(crate::world::Language::Ja);
        let notice = match language {
            crate::world::Language::Ja => format!("計画（波 {wave}）は破棄されました。"),
            crate::world::Language::En => format!("The plan (wave {wave}) was discarded."),
        };
        self.shared
            .record(AgentMessage::new(Endpoint::System, Endpoint::User, notice, 0), &session)
            .await;
        Ok(())
    }

    /// エージェント別トークン消費量を集計する。
    ///
    /// 集計は Rayon プールで走るため、ログが数万件でも UI の IPC 応答は詰まらない。
    pub async fn token_usage_by_agent(&self) -> CoreResult<HashMap<AgentId, u64>> {
        let log = self.shared.log.read().await.clone();
        compute::spawn_rayon(move || compute::aggregate_token_usage(&log)).await
    }

    /// ツールを登録する。同名は置き換える。
    ///
    /// 登録済みバックエンドのキャッシュとは無関係なので、稼働中でも足せる。
    /// 次の発話から提示される。
    pub async fn register_tool(&self, tool: Arc<dyn AgentTool>) {
        self.shared.tools.write().await.register(tool);
    }

    /// 登録済みツール名。
    pub async fn tool_names(&self) -> Vec<String> {
        self.shared
            .tools
            .read()
            .await
            .names()
            .into_iter()
            .map(str::to_owned)
            .collect()
    }

    // ---- 定義の編集 ---------------------------------------------------------




}

impl Drop for Orchestrator {
    fn drop(&mut self) {
        // 統計ティッカーは純粋な副作用タスクなので、ここは abort でよい。
        self.stats_task.abort();
        // 予定ティッカーも同じ。消化の永続化は tick 単位で完結しており、
        // tick の途中で切っても「消化したのに発火していない」は起きない
        // （消化の書き込みは配送成功の後）。
        if let Some(task) = &self.schedule_task {
            task.abort();
        }
    }
}



/// 因果の根の予算を作る（Spec 11）。村に天井が無ければ `None`。
///
/// 呼ぶのは根の 2 箇所（ユーザー発話の宛先ごと / 予定の発火ごと）だけ。
/// 因果の途中で呼ぶと予算が分裂して天井が蒸発する — 途中は必ず
/// 封筒・ターンからの引き継ぎで運ぶ。
async fn new_root_budget(shared: &Shared) -> Option<Arc<BudgetPool>> {
    shared
        .world
        .read()
        .await
        .token_budget()
        .map(|ceiling| Arc::new(BudgetPool::new(ceiling)))
}

/// 宛先の受信箱へ届ける。
///
/// `try_send` を使うのは背圧を可視化するため。`send().await` にすると、
/// 詰まった受信箱を待つあいだ送信側のエージェントまで停止して連鎖的に固まる。
#[allow(
    clippy::too_many_arguments,
    reason = "因果の付随物は 1 つへ畳めるが、畳むと『どの配送が何を運ぶか』が呼び出し側から読めなくなる（deliver_and_wait と同じ判断）"
)]
async fn deliver(
    shared: &Shared,
    to: &AgentId,
    message: AgentMessage,
    budget: Option<Arc<BudgetPool>>,
    participants: Option<Participants>,
    waiting: Vec<AgentId>,
    auto_approve_plans: bool,
    // この因果の会話（Spec 75 凍結 1）。根は決めた値を、転送は受信封筒の値を渡す。
    session: SessionRef,
    // 図の由来（Spec 80 凍結 3）。決めるのは呼び手 — 予定の発火は根、転送・束ね・続行・再依頼は子。
    origin: crate::causal::Origin,
) -> CoreResult<()> {
    let cause = origin.resolve(&message.id);
    deliver_envelope(
        shared,
        to,
        Envelope::plain(message, budget, participants, waiting, auto_approve_plans, session, cause),
    )
    .await
}

/// 返信路つきの配送。
async fn deliver_envelope(shared: &Shared, to: &AgentId, envelope: Envelope) -> CoreResult<()> {
    reserve_mailbox(shared, to).await?.send(envelope);
    Ok(())
}

/// 受信箱の枠を先に取る（Spec 77 #12）。**配送の失敗の判定はここの 1 実装** — 受信箱が無い・
/// 閉じた（`NotRunning`）と満杯（`MailboxFull`）。
///
/// 発話を記録してから配送する経路（利用者の発話・委譲）は、記録の前にこれを呼ぶ。枠を取ってから
/// 記録して送れば、「配られていない発話」が会話ペイン・保存先・リングに残らない（記録してから
/// 配送に失敗すると、入力欄へ戻った文面を送り直したときに発話が 2 通になる）。取った枠は
/// `send` で使うか、落とせば返る。
async fn reserve_mailbox(shared: &Shared, to: &AgentId) -> CoreResult<mpsc::OwnedPermit<Envelope>> {
    let sender = {
        let mailboxes = shared.mailboxes.read().await;
        mailboxes.get(to).cloned()
    };

    let sender = sender.ok_or_else(|| CoreError::NotRunning {
        agent_id: to.to_string(),
    })?;

    sender.try_reserve_owned().map_err(|err| match err {
        mpsc::error::TrySendError::Full(_) => CoreError::MailboxFull {
            agent_id: to.to_string(),
            capacity: shared.config.mailbox_capacity,
        },
        mpsc::error::TrySendError::Closed(_) => CoreError::NotRunning {
            agent_id: to.to_string(),
        },
    })
}

/// 次に処理する封筒。**差し込み口の残り（Spec 84 凍結 7）を受信箱より先に返す。**
///
/// `select!` の腕で使う。残りがあれば待たずに返るので、停止の腕が先に準備できていた場合を除き、
/// 取り出した封筒は必ず処理される（この future を落としても、取り出す前なら列は減らない）。
async fn next_envelope(
    leftovers: &mut std::collections::VecDeque<Envelope>,
    inbox: &mut mpsc::Receiver<Envelope>,
) -> Option<Envelope> {
    if let Some(envelope) = leftovers.pop_front() {
        return Some(envelope);
    }
    inbox.recv().await
}

/// エージェント 1 体分の実行ループ。
async fn agent_loop(
    agent_id: AgentId,
    mut inbox: mpsc::Receiver<Envelope>,
    mut shutdown: watch::Receiver<bool>,
    shared: Arc<Shared>,
) {
    // 直前の 1 呼び出しの実効 milli（Spec 38 D1(b)）。**この個体の稼働と
    // 同じだけ生きる** — ターンをまたいで持ち越すのが目的なので、ターンの中
    // （`run_turn`）に置くと各ターンの初回ラウンドが永久に床のままになる。
    // 停止で消えるのは仕様（次の起動は床から。契約 reservation の初回床）。
    let last_call_milli = Arc::new(std::sync::atomic::AtomicU64::new(0));
    // 差し込み口に入ったが取り込まれなかった発話（Spec 84 凍結 7）。**受信箱より先に**届いた順で処理する。
    // 個体を停止するとこの列ごと捨てる（受信箱に残った封筒と同じ扱い）。
    let mut leftovers: std::collections::VecDeque<Envelope> = std::collections::VecDeque::new();
    loop {
        tokio::select! {
            // 停止通知を受信より優先する。停止要求が受信箱の滞留に埋もれないように。
            biased;

            result = shutdown.changed() => {
                // 送信側が落ちた場合も停止扱いにする。
                if result.is_err() || *shutdown.borrow() {
                    break;
                }
            }
            received = next_envelope(&mut leftovers, &mut inbox) => {
                let Some(envelope) = received else { break };

                // 未着手封筒の畳み（Spec 10 — 出口 2b）。依頼元のターンが既に
                // 切られていれば、**LLM を 1 回も呼ばずに**畳む。会話ログにも
                // 履歴にも積まず、TurnInterrupted も出さない（ターンは中断されて
                // いない。始まらなかっただけ）。依頼主への Reply だけが必須 —
                // 送らずに drop すると親が no_answer に誤分類する（実装バグと定義）。
                // 親が既に interrupted で確定していれば send は失敗するが、それは
                // 正常（race の勝敗は分類を変えない）。
                if envelope.cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
                    note!(
                        "turn folded: agent={agent_id} hop={} from={}",
                        envelope.incoming.hop,
                        match &envelope.incoming.from {
                            Endpoint::User => "user".to_owned(),
                            Endpoint::System => "system".to_owned(),
                            Endpoint::Agent { id } => id.to_string(),
                            Endpoint::External { client } => format!("external:{client}"),
                        },
                    );
                    if let Some(reply_to) = envelope.reply_to {
                        // 出口 2a と同じ文（`reply_text` の 1 実装）。村の言語で書く。
                        let language = shared
                            .world
                            .read()
                            .await
                            .language()
                            .unwrap_or(crate::world::Language::Ja);
                        let _ = reply_to.send(Reply {
                            text: reply_text::stopped(reply_text::Stopped::Interrupted, language)
                                .to_owned(),
                            kind: PlanTaskState::Interrupted,
                        });
                    }
                    continue;
                }

                // 利用者の依頼がこの個体のターンになる。前の答えの候補はもう出さない（Spec 90 S90-6）。
                // 差し込み口の残り（Spec 84）も、受信箱で待っていた依頼も、ここを通る。
                if envelope.incoming.from == Endpoint::User {
                    shared.note_user_turn(&agent_id, envelope.session.label());
                }

                // 失敗しても「何を頼まれたか」だけは履歴へ残せるよう、依頼を控える。
                // handle_message は envelope ごと受け取るので、ここで取っておかないと
                // 失敗時に依頼文へ触れる手段が無くなる。
                let incoming = envelope.incoming.clone();
                // この因果の会話（Spec 75）。失敗の 1 往復と入力中の合図の会話に使う —
                // handle_message が封筒ごと受け取るので、ここで控えておく。
                let session = envelope.session.clone();

                // 入力中表示。処理は LLM 呼び出しを含み数十秒かかりうるので、
                // 開始と終了を対で流す。終了は成功・失敗を問わず必ず流す —
                // 片方だけだと「入力中…」が出しっぱなしになる。
                shared.emit(CoreEvent::AgentTyping {
                    agent_id: agent_id.clone(),
                    active: true,
                    session_id: session.label().to_owned(),
                });

                // 盤の写し（Spec 88 凍結 3）。終わりは settle_turn が書く。
                shared.activity_begin(&agent_id, &envelope).await;
                let activity_root = envelope.cause.root.clone();
                let turn_started = std::time::Instant::now();

                // ターンの割り込みハンドル（Spec 10）。ターンごとに新しい seq と
                // トークンを発行する — エージェントに紐づくフラグを置くと、
                // ターン A への割り込みが直後のターン B へ漏れる（不変条件 6）。
                //
                // 封筒がキャンセルの手掛かりを持つなら、自ターンのトークンは
                // その**子**として作る（Phase 2）。依頼元の打ち切りも自分への
                // interrupt_turn も同じ 1 本に畳み込まれ、周回境界の検査は
                // 増えない。上の畳み検査との競合も無い — キャンセル済みの親から
                // 作った子はキャンセル済みで生まれる（tokio-util の仕様で確認済み）
                // ので、この隙間で親が切られてもターンは最初の周回境界で止まる。
                let turn = Arc::new(TurnHandle {
                    seq: shared
                        .turn_seq
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                    token: match &envelope.cancel {
                        Some(parent) => parent.child_token(),
                        None => tokio_util::sync::CancellationToken::new(),
                    },
                    requested_at: std::sync::Mutex::new(None),
                    // 口は封筒だけで決まるので、プロンプトを組む前のここで作る（凍結 1）。
                    steer: (envelope.incoming.from == Endpoint::User && envelope.reply_to.is_none())
                        .then(|| SteerSlot::new(envelope.session.label())),
                });
                shared
                    .turns
                    .lock()
                    .await
                    .insert(agent_id.clone(), Arc::clone(&turn));

                let outcome =
                    handle_message(&shared, &agent_id, envelope, &turn, &last_call_milli)
                        .await;

                // 差し込み口を閉じる（Spec 84 凍結 7）。**ハンドルを外すより前** — 送る側は `turns` の
                // lock の下で口を見るので、閉じた後に届いた発話は受信箱へ行く。取り込まれなかった発話は
                // 新しい根の封筒（新しい予算・自分が根の因果・同じ会話）にして、受信箱より先に走らせる。
                if let Some(slot) = &turn.steer {
                    let rest = slot.close();
                    if !rest.is_empty() {
                        note!("steer leftover: agent={agent_id} count={}", rest.len());
                    }
                    for message in rest {
                        let budget = new_root_budget(&shared).await;
                        let cause = crate::causal::Cause::root(&message.id);
                        leftovers.push_back(Envelope::plain(
                            message,
                            budget,
                            None,
                            Vec::new(),
                            false,
                            session.clone(),
                            cause,
                        ));
                    }
                }

                // 自分の seq を確かめてから外す。順次処理（不変条件 7）の下では
                // 必ず自分だが、seq を見ない remove は「別のターンのハンドルを
                // 巻き添えで消す」変更に無言で耐えてしまう。
                {
                    let mut turns = shared.turns.lock().await;
                    if turns.get(&agent_id).is_some_and(|h| h.seq == turn.seq) {
                        turns.remove(&agent_id);
                    }
                }

                // settle_turn を通らずに抜けたターン（プロンプトを組む前の失敗）を、盤で
                // 「走っている」のまま残さない（Spec 88 凍結 3）。閉じてあれば何も起きない。
                shared.activity_finish(
                    &activity_root,
                    &incoming.id,
                    crate::session_store::TurnStop::Failed {
                        code: outcome.as_ref().err().map_or_else(
                            || crate::activity::NOT_SETTLED.to_owned(),
                            |err| ErrorPayload::from(err).code.to_string(),
                        ),
                    },
                    u64::try_from(turn_started.elapsed().as_millis()).unwrap_or(u64::MAX),
                    Vec::new(),
                );

                shared.emit(CoreEvent::AgentTyping {
                    agent_id: agent_id.clone(),
                    active: false,
                    session_id: session.label().to_owned(),
                });

                if let Err(err) = outcome {
                    // 履歴を先に直す。ここを飛ばすと、依頼が会話ログにしか残らず
                    // どのプロンプト経路にも載らない（失敗のたびに健忘が起きる）。
                    // 取り込んだ発話（Spec 84）も同じ 1 往復の利用者側へ足す — モデルは既に読んでいる。
                    let steered = turn.steer.as_ref().map(SteerSlot::taken).unwrap_or_default();
                    record_failed_turn(&shared, &agent_id, &incoming, &session, &steered, &err).await;

                    let payload = ErrorPayload::from(&err);
                    let fatal = err.stops_the_agent();

                    // 失敗したターンもログへ出す。**`turn:` 行は成功経路にしか
                    // 無かった**ため、落ちたターンはログに 1 行も残らず、
                    // 「まだ飛んでいる」と「2 分前に死んだ」が同じ無音に見えた
                    // （2026-07-31、ログを入れた初日に詰まった）。
                    // AgentFailed はトーストへ出るが、トーストは残らない。
                    note!(
                        "turn failed: agent={agent_id} hop={} code={} fatal={fatal}: {}",
                        incoming.hop,
                        payload.code,
                        payload.message,
                    );

                    {
                        let mut world = shared.world.write().await;
                        if let Ok(record) = world.agent_mut(&agent_id) {
                            record.last_error = Some(payload.clone());
                        }
                    }
                    shared.emit(CoreEvent::AgentFailed {
                        agent_id: agent_id.clone(),
                        error: payload,
                    });

                    // 一過性の失敗では止めない。設定不備やスキーマ不整合のように
                    // 再送しても回復しないものだけ、稼働を降ろして原因を目に見せる。
                    if fatal {
                        shared.set_status(&agent_id, AgentStatus::Failed).await;
                        break;
                    }
                }
            }
        }
    }
}

/// 外部クライアントの表示名を解決する（Spec 25）。
///
/// 人が設定した呼び名があればそれ、無ければ**呼び出し側の名乗り**へ落ちる。
///
/// **1 実装に閉じる。** 封筒（`attribute_sender`）と広場ログの名前解決
/// （`endpoint_label`）が同じ規則を通す必要があり、2 箇所で組むと
/// 「画面では設定した名前、プロンプトでは名乗り」という食い違いが生まれる
/// （Spec 19 の `attribute_sender` を 1 箇所に置いた理由と同じ）。
///
/// **設定するとモデルが読む名前が自己申告から人の決めた値へ変わる** —
/// `clientInfo.name` は攻撃者が書ける唯一の新しい経路（`mcp_server_contract`
/// 凍結 6）なので、設定はその経路を**閉じる**側に効く。
fn external_label<'a>(world: &'a World, client: &'a str) -> &'a str {
    world.external_name().unwrap_or(client)
}

/// 呼び名が未設定のときに封筒へ入る名前（`user_identity_contract` 凍結 2。
/// **Spec 35 D5 で部分改訂** — 言語で決まる: ja = これ / en = [`DEFAULT_USER_LABEL_EN`]）。
///
/// 旧凍結「言語に追従させない」の理由は「既存の村の履歴の途中で送り手名が
/// 変わる」だった。**言語は初回に確定して再判定しないので、新規の英語村には
/// この理由が当たらない** — 新規村は最初から `User` で一貫する。途中で
/// 切り替えた村は切り替え以後の封筒だけが変わり、それは System 行と同じ
/// 「記録時の言語」として許容する（settings_contract 層 3）。
pub const DEFAULT_USER_LABEL: &str = "ユーザー";

/// [`DEFAULT_USER_LABEL`] の英語（Spec 35 D5）。
pub const DEFAULT_USER_LABEL_EN: &str = "User";

/// 受信した発話へ送り手の封筒を付ける。
///
/// ユーザーの言葉もエージェントからの転送も同じ user ロールで届くため、名前を
/// 書かないと受信側は区別できない — 実際にユーザーの発話を「他のエージェントが
/// 話した言葉」と取り違えた。**プロンプトと履歴の両方へ同じ形で入れる**ので、
/// 組み立てはこの 1 箇所に置く（2 箇所で組むと、片方だけ直したときに
/// 過去のターンだけ出所不明に戻る）。
async fn attribute_sender(shared: &Arc<Shared>, incoming: &AgentMessage) -> String {
    // 封筒の語と既定ラベルは村の言語で決まる（Spec 35 D5）。組み立ての瞬間の
    // 言語 = 記録時の言語で、履歴に焼かれた後は変わらない（D6 と同じ扱い）。
    let language = shared
        .world
        .read()
        .await
        .language()
        .unwrap_or(crate::world::Language::Ja);
    let sender_label = match &incoming.from {
        // 利用者が呼び名を設定していればそれを使う（Spec 19）。
        // 未設定の既定は言語で決まる（凍結 2 の部分改訂。const の doc が正）。
        Endpoint::User => {
            let world = shared.world.read().await;
            world
                .user_name()
                .unwrap_or(language.pick(DEFAULT_USER_LABEL, DEFAULT_USER_LABEL_EN))
                .to_owned()
        }
        // 表示は UI と同じ「Fuseforks」。プロンプトと画面で同じ送り手が
        // 違う名前になると、利用者とエージェントの会話が噛み合わない。
        Endpoint::System => "Fuseforks".to_owned(),
        Endpoint::Agent { id } => {
            let world = shared.world.read().await;
            world
                .agent(id)
                .map(|record| record.spec.name.clone())
                // 送り手が既に削除されていても発話は成立させる。ID で示す。
                .unwrap_or_else(|_| id.to_string())
        }
        // 外部の MCP クライアント（Spec 25 D6）。**名前だけでは足りない** —
        // 呼び名は利用者も自由に付けられるので、`【送り手: Claude Code】` は
        // 「そういう呼び名の人間」と読める。相手が人間でないことが分かって
        // 初めて「噛み砕いた説明も聞き返しも要らない」という判断ができるので、
        // 種別を明示する。**乗るのは外部依頼のターンだけ**で、全員の毎ターンに
        // 乗る固定費ではない。
        Endpoint::External { client } => {
            let world = shared.world.read().await;
            match language {
                crate::world::Language::Ja => {
                    format!("{}（外部クライアント）", external_label(&world, client))
                }
                crate::world::Language::En => {
                    format!("{} (external client)", external_label(&world, client))
                }
            }
        }
    };
    // **本文が封筒を名乗れないようにしてから組み立てる**（Spec 26 D1）。
    // 素の本文を渡すと、本文が書いた封筒と本物が並ぶ — 2026-08-07 の実機で、
    // 受け取った個体が本物のほうを「自己申告」として切り捨てた。
    //
    // **無害化は全 `Endpoint` に掛ける**（D2）。外部だけに掛けると、
    // サーヴァントの発話が封筒構文を引用して広場ログ経由で別の個体へ届く
    // 経路が残る（実機で観測済み — ミュゼの回答が
    // `claude-code（外部クライアント）` を含んでザリの広場ログに乗った）。
    let (body, defused) = crate::sender_envelope::defuse(&incoming.content);
    if defused > 0 {
        // **`from` を出す**。origin 別に数えないと「通常は出ない」が判定に
        // ならない — 利用者が会話ログを貼り付ける経路は正当で、日常的に出る。
        crate::note!(
            "sender envelope escaped: from={} count={defused}",
            endpoint_kind(&incoming.from)
        );
    }
    // 会話の参照（Spec 58）— 利用者が `@@` で添えた写しを、本文の後ろへ展開する。
    // **展開はここ 1 箇所**。呼び出し元は 2 つ（失敗時の記録 / プロンプトの組み立て）で、
    // どちらも同じ文字列を得る。ここで組んだ文字列がそのまま履歴へ積まれるので、
    // 写しは次のターン以降も残る（添付と逆。`quote_reference_contract` 凍結 6）。
    //
    // **`quotes` が空なら 1 バイトも変えない** — 使わない村のプロンプトは従来どおり。
    // `/名前` のスキル（Spec 83・skills_contract 10）。参照の後ろへ展開し、同じく履歴へ積まれる。
    // **`skill` が無ければ 1 バイトも変えない**。
    let mut body = body;
    if !incoming.quotes.is_empty() {
        let block = {
            let world = shared.world.read().await;
            let name_of = |id: &AgentId| world.agent(id).ok().map(|r| r.spec.name.clone());
            crate::quote::render(&incoming.quotes, &name_of, language).0
        };
        body = format!("{body}\n\n{block}");
    }
    if let Some(skill) = &incoming.skill {
        let (block, _) = crate::skills::render_invocation(&skill.name, &skill.text, language);
        body = if body.is_empty() { block } else { format!("{body}\n\n{block}") };
    }
    crate::sender_envelope::wrap(&sender_label, &body, language)
}

/// 計器へ出す送り手の種別。**表示名ではなく種別**（誰が名乗ったかではなく、
/// どの経路から来たかを数えるため）。
///
/// 網羅 match にしてあるので、`Endpoint` に variant が増えたらここが落ちる。
fn endpoint_kind(from: &Endpoint) -> &'static str {
    match from {
        Endpoint::User => "user",
        Endpoint::System => "system",
        Endpoint::Agent { .. } => "agent",
        Endpoint::External { .. } => "external",
    }
}

/// このターンの受信に付いた添付参照を、ワイヤへ載せる形へ展開する
/// （Spec 23 = 画像 / Spec 36 = 音声・動画・PDF）。
///
/// 読むのは `incoming.attachments` だけ — 履歴の発話は文字列なので、
/// **添付がプロンプトへ載るのはこの 1 ターン限り**（D1）が構造で成立する。
/// 読めなかった参照は抜いて返し、数の差は呼び出し側が本文で断る。
async fn load_turn_attachments(
    shared: &Arc<Shared>,
    agent_id: &AgentId,
    incoming: &AgentMessage,
) -> Vec<crate::llm::PromptAttachment> {
    use base64::Engine as _;
    let mut loaded = Vec::with_capacity(incoming.attachments.len());
    for reference in &incoming.attachments {
        match shared.attachments.read(&reference.id).await {
            Ok(Some(bytes)) => loaded.push(crate::llm::PromptAttachment {
                // 形式は**保存時に検証で確定したもの**を参照から引く
                // （利用者のファイル名は見ない）。JPEG は生成画像の写しを「入力欄へ」で
                // 渡し直したときだけ現れる（Spec 76 S76-1 / S76-3）。
                media_type: reference.format.into(),
                data: base64::engine::general_purpose::STANDARD.encode(&bytes),
                // PDF の `input_file` / `file` part がファイル名を要求する。
                file_name: reference.file_name.clone(),
            }),
            Ok(None) => {
                note!(
                    "attachment missing: agent={agent_id} id={} file={}",
                    reference.id,
                    reference.file_name,
                );
            }
            Err(err) => {
                note!(
                    "attachment read failed: agent={agent_id} id={} err={err}",
                    reference.id,
                );
            }
        }
    }
    loaded
}

/// 添付の種別をモデルへ見せる語にする（Spec 36。**二言語** — Spec 35）。
///
/// [`AttachmentKind::as_str`] はログ用の安定した識別子で、こちらは
/// **モデルと利用者が読む語**。2 つを兼ねると、ログの grep 語が翻訳で動く。
pub(super) fn attachment_kind_label(
    kind: crate::attachment::AttachmentKind,
    language: crate::world::Language,
) -> &'static str {
    use crate::attachment::AttachmentKind as K;
    use crate::world::Language as L;
    match (kind, language) {
        (K::Image, L::Ja) => "画像",
        (K::Audio, L::Ja) => "音声",
        (K::Video, L::Ja) => "動画",
        (K::Pdf, L::Ja) => "PDF",
        (K::Image, L::En) => "image",
        (K::Audio, L::En) => "audio",
        (K::Video, L::En) => "video",
        (K::Pdf, L::En) => "PDF",
    }
}

/// 委譲・転送で添付が落ちることを、届く本文の先頭で断る（Spec 23 D6 /
/// Spec 36 で種別語へ一般化）。
///
/// `ask` / `plan` / `transfer_to_*` は**宛先が運べる種別でも**添付を渡さない
/// （Spec 36 D6 の分業 — `carries` を読むのは送信入口だけ）。根拠は D1 と同じ
/// 因果で、転送で渡すと 1 回の添付が N ターンの支払いに化け、「払う量と人の
/// 操作の 1 対 1 対応」が切れる。
///
/// 黙って落とすと、転送先がなぜ添付を見られないのか誰にも診断できない —
/// 「歯止めの先に道を書く」（#44）と Spec 12 P4 の「飛ばした相手が居たら
/// 必ず書く」の同型。**実機では診断だけでなく回復にも効いた**（送る側が
/// 断り書きを読んで、画像の内容をテキストへ書き起こして渡した）。
fn note_dropped_attachment(
    message: &str,
    dropped: &[crate::attachment::AttachmentKind],
    language: crate::world::Language,
) -> String {
    let counts = attachment_kind_counts(dropped);
    match (counts.as_slice(), language) {
        ([], _) => message.to_owned(),
        // **1 件の文は Spec 73 以前と 1 バイトも変えない**（S73-4）。
        ([(kind, 1)], crate::world::Language::Ja) => format!(
            "（{} 1 件は転送されません）\n\n{message}",
            attachment_kind_label(*kind, language)
        ),
        ([(kind, 1)], crate::world::Language::En) => format!(
            "(the attached {} is not forwarded)\n\n{message}",
            attachment_kind_label(*kind, language)
        ),
        (_, crate::world::Language::Ja) => format!(
            "（{}は転送されません）\n\n{message}",
            attachment_summary(dropped, language)
        ),
        (_, crate::world::Language::En) => format!(
            "(the attached {} are not forwarded)\n\n{message}",
            attachment_summary(dropped, language)
        ),
    }
}

/// 添付の参照の列から種別の列を取る（Spec 73 — 先頭だけを読まない）。
pub(super) fn attachment_kinds(
    attachments: &[crate::attachment::Attachment],
) -> Vec<crate::attachment::AttachmentKind> {
    attachments.iter().map(|a| a.kind()).collect()
}

/// 種別ごとの件数を `AttachmentKind` の宣言順（画像・音声・動画・PDF）で数える。
///
/// **並びを貼った順にしない**（Spec 73 S73-4）— 同じ組でも貼った順で文字列が変わり、
/// モデルへ届く文の golden が書けなくなる。件数 0 の種別は返さない。
pub(super) fn attachment_kind_counts(
    kinds: &[crate::attachment::AttachmentKind],
) -> Vec<(crate::attachment::AttachmentKind, usize)> {
    use crate::attachment::AttachmentKind as K;
    [K::Image, K::Audio, K::Video, K::Pdf]
        .into_iter()
        .map(|k| (k, kinds.iter().filter(|x| **x == k).count()))
        .filter(|(_, n)| *n > 0)
        .collect()
}

/// 添付の組を「画像 2 件と PDF 1 件」/ "2 images and 1 PDF" の語にする（Spec 73 S73-4）。
///
/// モデルへ届く 2 つの文（畳んだ文脈の 1 行・転送の断り書き）が共有する 1 実装。
/// 空の列は空文字（呼び出し側が「添付なし」の枝を持つ）。
pub(super) fn attachment_summary(
    kinds: &[crate::attachment::AttachmentKind],
    language: crate::world::Language,
) -> String {
    use crate::world::Language as L;
    let parts: Vec<String> = attachment_kind_counts(kinds)
        .into_iter()
        .map(|(kind, n)| match language {
            L::Ja => format!("{} {n} 件", attachment_kind_label(kind, language)),
            L::En => {
                let label = attachment_kind_label(kind, language);
                match (kind, n) {
                    (_, 1) => format!("1 {label}"),
                    // 音声は数えられない名詞なので "file" で数える。
                    (crate::attachment::AttachmentKind::Audio, _) => format!("{n} audio files"),
                    (crate::attachment::AttachmentKind::Video, _) => format!("{n} videos"),
                    (crate::attachment::AttachmentKind::Pdf, _) => format!("{n} PDFs"),
                    (crate::attachment::AttachmentKind::Image, _) => format!("{n} images"),
                }
            }
        })
        .collect();
    let (sep, last_sep) = match language {
        L::Ja => ("、", "と"),
        L::En => (", ", " and "),
    };
    // 「と」の後ろに英字の種別語（PDF）が来たら半角の空白を 1 つ挟む — 「画像 2 件と PDF 1 件」。
    let last_sep = match (language, parts.last()) {
        (L::Ja, Some(last)) if last.starts_with(|c: char| c.is_ascii_alphabetic()) => "と ",
        _ => last_sep,
    };
    match parts.as_slice() {
        [] => String::new(),
        [only] => only.clone(),
        [init @ .., last] => format!("{}{last_sep}{last}", init.join(sep)),
    }
}

/// 判定と書き込みの間に await をまたぐ取り合い（Spec 77 B 群）。
///
/// どのテストも `world` の書き込みロックを握って片方を止め、窓を決定的に作る（公開 API からは
/// 窓を作れないので、子のモジュールで `shared` に触る）。
///
/// - #9: `dispatch_plan_wave` は入口で `proposal` を読み取りロックで確かめてから、`mailboxes` と
///   `world` の await をまたいで遷移する。その間にもう 1 本の承認・破棄が遷移を済ませる
/// - #13: `open_session` が保存先を読み終えて `world` を待つ間に、`delete_session` が
///   `switch_gate` を取らずにその会話を消す
#[cfg(test)]
mod race_tests {
    use super::*;
    use crate::model::{AgentSpec, ModelTemplate};
    use crate::plan::PlanTaskInput;
    use crate::{ConfigStore, FixedBackendFactory, InMemorySecretStore};

    struct TempDir(std::path::PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    async fn setup(tag: &str) -> (TempDir, Orchestrator, AgentId, AgentId) {
        let dir = TempDir(std::env::temp_dir().join(format!(
            "fuseforks-dispatchrace-{tag}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
        std::fs::create_dir_all(&dir.0).unwrap();
        let orchestrator = Orchestrator::bootstrap(
            ConfigStore::new(&dir.0),
            Arc::new(FixedBackendFactory::echo("[echo]")),
            Arc::new(InMemorySecretStore::new()),
            OrchestratorConfig {
                schedule_interval: Duration::from_secs(3600),
                ..OrchestratorConfig::default()
            },
        )
        .await
        .expect("bootstrap できること");
        orchestrator.set_language(crate::world::Language::Ja).await.unwrap();
        orchestrator
            .upsert_template(ModelTemplate::new("tpl", "既定", "mock-model"))
            .await
            .unwrap();
        let worker = AgentId::from("race_worker");
        orchestrator
            .create_agent(AgentSpec::new(worker.clone(), "ワーカー", "tpl"))
            .await
            .unwrap();
        orchestrator.start_agent(&worker).await.unwrap();
        let coordinator = AgentId::from("race_coord");
        let mut spec = AgentSpec::new(coordinator.clone(), "進行役", "tpl");
        spec.connected_agents = vec![worker.clone()];
        orchestrator.create_agent(spec).await.unwrap();
        orchestrator.start_agent(&coordinator).await.unwrap();
        (dir, orchestrator, coordinator, worker)
    }

    async fn propose(orchestrator: &Orchestrator, coordinator: &AgentId, worker: &AgentId) -> u64 {
        orchestrator.shared.plan_waves.write().await.begin_pending_wave(
            coordinator.clone(),
            1,
            &[(worker.clone(), "調べて".to_owned())],
            0,
        )
    }

    fn tasks(worker: &AgentId) -> Vec<PlanTaskInput> {
        vec![PlanTaskInput {
            to: worker.clone(),
            message: "調べて".to_owned(),
        }]
    }

    #[tokio::test]
    async fn two_approvals_of_one_proposal_dispatch_it_once() {
        let (_dir, orchestrator, coordinator, worker) = setup("twice").await;
        let plan_id = propose(&orchestrator, &coordinator, &worker).await;

        // 2 本とも入口の proposal を通ってから world の読み取りで止まる。
        let guard = orchestrator.shared.world.write().await;
        let (first, second, ()) = tokio::join!(
            orchestrator.dispatch_plan_wave(plan_id, tasks(&worker), None),
            orchestrator.dispatch_plan_wave(plan_id, tasks(&worker), None),
            async move {
                tokio::time::sleep(Duration::from_millis(200)).await;
                drop(guard);
            },
        );

        let accepted = [first.is_ok(), second.is_ok()].iter().filter(|ok| **ok).count();
        assert_eq!(accepted, 1, "同じ提案を 2 回配送しない: {first:?} / {second:?}");
        let rejected = if first.is_err() { first } else { second };
        assert!(
            matches!(rejected, Err(CoreError::PlanWaveNotPending { plan_id: id }) if id == plan_id),
            "負けた側は PlanWaveNotPending: {rejected:?}"
        );
    }

    #[tokio::test]
    async fn a_proposal_discarded_mid_approval_is_not_dispatched() {
        let (_dir, orchestrator, coordinator, worker) = setup("discard").await;
        let plan_id = propose(&orchestrator, &coordinator, &worker).await;

        // 承認が world で止まっている間に、破棄が遷移を済ませる（破棄は言語を読む world で止まる）。
        let guard = orchestrator.shared.world.write().await;
        let (dispatched, discarded, ()) = tokio::join!(
            orchestrator.dispatch_plan_wave(plan_id, tasks(&worker), None),
            orchestrator.discard_plan_wave(plan_id),
            async move {
                tokio::time::sleep(Duration::from_millis(200)).await;
                drop(guard);
            },
        );

        assert!(discarded.is_ok(), "破棄は通る: {discarded:?}");
        assert!(
            matches!(dispatched, Err(CoreError::PlanWaveNotPending { plan_id: id }) if id == plan_id),
            "破棄した計画は走らない: {dispatched:?}"
        );
        let state = orchestrator
            .shared
            .plan_waves
            .read()
            .await
            .list()
            .into_iter()
            .find(|w| w.plan_id == plan_id)
            .map(|w| w.state);
        assert_eq!(state, Some(crate::plan::PlanWaveState::Discarded));
    }

    #[tokio::test]
    async fn a_conversation_being_opened_is_not_deleted_under_it() {
        let (_dir, orchestrator, _coordinator, _worker) = setup("open-delete").await;
        let target = orchestrator.create_session().await.unwrap();
        let other = orchestrator.create_session().await.unwrap();
        assert_eq!(orchestrator.current_session(), other);

        // 開く側は保存先を読み終えて world の書き込みで止まる。消す側はその間に走る。
        let guard = orchestrator.shared.world.write().await;
        let (opened, deleted, ()) = tokio::join!(
            orchestrator.resume_session(&target),
            orchestrator.delete_session(&target),
            async move {
                tokio::time::sleep(Duration::from_millis(200)).await;
                drop(guard);
            },
        );

        let still_exists = orchestrator
            .shared
            .sessions
            .as_ref()
            .unwrap()
            .session_meta(&target)
            .unwrap()
            .is_some();
        let open_now = orchestrator.current_session();
        assert!(
            still_exists || open_now != target,
            "開いている会話が消えた会話を指す: opened={opened:?} deleted={deleted:?} open={open_now}"
        );
    }

    /// Spec 77 #25e: 容量 0 の設定で組み立てても落ちない。0 のまま使うと、会話ログの押し出しが
    /// 長さを超えて drain し（log）、受信箱とイベントの channel は構築で panic する。
    /// 組み立て時に 1 へ寄せる。
    #[tokio::test]
    async fn zero_capacities_are_raised_to_one() {
        let dir = TempDir(std::env::temp_dir().join(format!(
            "fuseforks-zerocap-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
        std::fs::create_dir_all(&dir.0).unwrap();
        let orchestrator = Orchestrator::bootstrap(
            ConfigStore::new(&dir.0),
            Arc::new(FixedBackendFactory::echo("[echo]")),
            Arc::new(InMemorySecretStore::new()),
            OrchestratorConfig {
                schedule_interval: Duration::from_secs(3600),
                log_capacity: 0,
                mailbox_capacity: 0,
                event_capacity: 0,
                ..OrchestratorConfig::default()
            },
        )
        .await
        .expect("bootstrap できること");
        orchestrator
            .upsert_template(ModelTemplate::new("tpl", "既定", "mock-model"))
            .await
            .unwrap();
        let agent = AgentId::from("zero_cap");
        orchestrator
            .create_agent(AgentSpec::new(agent.clone(), "ゼロ", "tpl"))
            .await
            .unwrap();
        orchestrator.start_agent(&agent).await.expect("起動できること");
        orchestrator
            .send_user_message(&agent, "こんにちは")
            .await
            .expect("送れること");
        orchestrator
            .send_user_message(&agent, "もう 1 通")
            .await
            .ok();
        let log = orchestrator.shared.log.read().await;
        assert_eq!(log.len(), 1, "会話ログは 1 件まで保つ");
    }
}

#[cfg(test)]
mod attachment_summary_tests {
    use super::{attachment_summary, note_dropped_attachment};
    use crate::attachment::AttachmentKind as K;
    use crate::world::Language as L;

    #[test]
    fn the_summary_follows_the_declared_kind_order_not_the_pasted_order() {
        // 貼った順（PDF → 画像 → 画像）ではなく宣言順（画像 → 音声 → 動画 → PDF）。
        assert_eq!(attachment_summary(&[K::Pdf, K::Image, K::Image], L::Ja), "画像 2 件と PDF 1 件");
        assert_eq!(attachment_summary(&[K::Pdf, K::Image, K::Image], L::En), "2 images and 1 PDF");
        assert_eq!(
            attachment_summary(&[K::Pdf, K::Audio, K::Image], L::Ja),
            "画像 1 件、音声 1 件と PDF 1 件"
        );
        assert_eq!(
            attachment_summary(&[K::Audio, K::Audio, K::Video], L::En),
            "2 audio files and 1 video"
        );
        assert_eq!(attachment_summary(&[], L::Ja), "");
    }

    #[test]
    fn a_single_dropped_attachment_keeps_the_pre_spec73_bytes() {
        // Spec 73 S73-4 — 1 件の文は 1 バイトも変えない。
        assert_eq!(
            note_dropped_attachment("本文", &[K::Image], L::Ja),
            "（画像 1 件は転送されません）\n\n本文"
        );
        assert_eq!(
            note_dropped_attachment("body", &[K::Pdf], L::En),
            "(the attached PDF is not forwarded)\n\nbody"
        );
        assert_eq!(note_dropped_attachment("本文", &[], L::Ja), "本文");
    }

    #[test]
    fn several_dropped_attachments_are_named_by_kind_and_count() {
        assert_eq!(
            note_dropped_attachment("本文", &[K::Image, K::Image], L::Ja),
            "（画像 2 件は転送されません）\n\n本文"
        );
        assert_eq!(
            note_dropped_attachment("本文", &[K::Pdf, K::Image], L::Ja),
            "（画像 1 件と PDF 1 件は転送されません）\n\n本文"
        );
        assert_eq!(
            note_dropped_attachment("body", &[K::Image, K::Pdf], L::En),
            "(the attached 1 image and 1 PDF are not forwarded)\n\nbody"
        );
    }
}
