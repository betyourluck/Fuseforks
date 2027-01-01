//! ターンの実行（段 1-8）。プロンプトを組み、ツールを回し、答えを配る。
//!
//! **段ごとの関数に割ってある**（2026-08-11）。1,206 行の 1 関数だった頃は、
//! git の hunk context がほぼ全部 `async fn handle_message` になり、
//! **差分から「どの段を変えたか」が読めなかった**。95 コミット中 55 が
//! この関数に入っていたので、そこが最も効く分割点だった。
//!
//!   handle_message   段の並びだけ（骨格）
//!   build_prompt     段 4 — モデルへ何を見せるか
//!   present_tools    段 5 — 何を選べるか
//!   run_turn         段 6-7 — 実行ループと統計
//!   dispatch_outcome 段 8 — どこへ返すか
//!
//! 委譲・転送そのもの（`ask_*` / `plan` / `transfer_to_*` の提示と判定）は
//! [`super::delegation`] にある。

use super::*;
use crate::session_store::{TurnRecord, TurnStop};

/// 失敗したターンの**受信側だけ**を履歴へ残す。
///
/// # なぜ要るか（実機で観測、2026-07-31）
///
/// 履歴への書き込みは [`handle_message`] の終盤（統計と同じ節）にあり、
/// 途中の `?` で抜けると**受け取った依頼ごと履歴に残らない**。一方で
/// 広場ログはユーザー発の発話を対象外にし、自分宛も `is_mine` で除外する
/// （それらは履歴にある、という前提で組まれている）。両者の前提が噛み合わず、
/// **失敗したターンの依頼はどのプロンプト経路にも載らない**状態になっていた。
///
/// 実害: 出力上限で 1 ターン落ちた直後、進行役が「直前に何を頼まれたか」を
/// 完全に失い、他のエージェントへ聞いて回った（相手も知らない）。会話ログには
/// 残って画面には見えているので、利用者からは「なぜ忘れたのか」が分からない。
///
/// この repo には既に対になる原則がある — hop 打ち切りの「記録してから打ち切る」と
/// `reset_rule` の「発話は起きた事実でありログに残す」。失敗経路だけが外れていた。
///
/// # 何を積むか
///
/// 受信側は成功時と**同じ封筒**（[`attribute_sender`]）で積む。応答側は実際に
/// 何も言えていないので、失敗した事実を目印として置く — 往復の対を崩すと
/// 役割の交互性が壊れ、プロバイダによっては 400 で拒否される（failures.md #29）。
/// ツール結果は積まない。依頼文さえ残れば「何を頼まれたか」は復元でき、
/// 途中経過まで抱えるのは別の判断（履歴の肥大と引き換えになる）。
pub(super) async fn record_failed_turn(
    shared: &Arc<Shared>,
    agent_id: &AgentId,
    incoming: &AgentMessage,
    // 失敗したターンの会話（Spec 75 凍結 2）。1 往復はこの会話へ書く。
    session: &super::SessionRef,
    // そのターンが取り込んだ作業中の発話（Spec 84 凍結 8。封筒つき・届いた順）。無ければ空。
    steered: &[String],
    error: &CoreError,
) {
    let mut attributed = attribute_sender(shared, incoming).await;
    for note in steered {
        super::steer::append_note(&mut attributed, note);
    }
    // 開いている会話の lock を `world` より先に取る（凍結 3）。
    let gate = shared.switch_gate.read().await;
    let mut world = shared.world.write().await;
    let language = world.language().unwrap_or(crate::world::Language::Ja);
    let note = failed_turn_note(language, error);
    shared.push_exchange(&gate, &mut world, agent_id, session, &attributed, &note);
}

/// 失敗したターンの注記（履歴の応答側に積む文）。**村の言語で書く**（2026-10-19。それまでは日本語固定で、
/// 英語の村でもモデルは日本語の注記を読んでいた）。
///
/// 接続先が 60 秒を超える待ちを明示して止まったときはその秒数を、画像を受け付けなかった（WebP も JPEG も
/// 400）ときはその原因と次の手を添える。どちらの文も以前は LLM の層がエラーの本文へ日本語固定で書いて
/// いたもので、ここへ移した（`tests/failed_turn_note_language.rs`）。
///
/// 末尾は [`unfinished_tail`]（2026-11-11 に「依頼は未処理のまま残っています」から差し替え。2 周目以降の
/// 失敗では、それまでの周のツールは実行済み）。
///
/// `{error}` はコアのエラー文（Spec 13 で日本語に固定。画面は訳語を併記する）なので、英語の注記にも
/// エラーの種類名（「API エラー」など）は日本語で残る。
pub(super) fn failed_turn_note(language: crate::world::Language, error: &CoreError) -> String {
    let wait = error.retry_after_too_long().map(|wait| wait.as_secs());
    let images = error.images_rejected();
    let tail = unfinished_tail(language);
    match language {
        crate::world::Language::Ja => {
            let hint = wait
                .map(|secs| format!("プロバイダは {secs} 秒後の再試行を求めています。"))
                .unwrap_or_default();
            let images = if images {
                "この接続先は画像を受け付けません（WebP と JPEG の両方が拒否されました）。\
                 画像なしで送り直してください。"
            } else {
                ""
            };
            format!("（このターンは失敗し、返答できませんでした: {error}。{hint}{images}{tail}）")
        }
        crate::world::Language::En => {
            let hint = wait
                .map(|secs| format!(" The provider asks to retry after {secs} seconds."))
                .unwrap_or_default();
            let images = if images {
                " This endpoint does not accept images (both WebP and JPEG were rejected). \
                 Send it again without the image."
            } else {
                ""
            };
            format!("(This turn failed and could not be answered: {error}.{hint}{images} {tail})")
        }
    }
}

/// 止まったターンの注記に共通の末尾（2026-11-11）。失敗（[`failed_turn_note`]）・打ち切り
/// （[`interrupted_turn_note`]）・予算切れ（[`budget_turn_note`]）の 3 つが**この 1 実装を共有する**。
///
/// それまでの 3 つは「依頼は未処理のまま残っています」と書いていた。ところが止めるのは周の境目なので、
/// それまでの周のツール（ファイルの書き込み・黒板の移動・コマンド）は実行済みで、次のターンのモデルが
/// 同じ書き込みや追記をやり直す余地があった。Spec 72 の承認待ちの注記だけは「未処理と書かない」と
/// 明記して直してあり、**規則が兄弟の注記へ伝わっていなかった** — 末尾を 1 か所に置くのはその形を
/// 繰り返さないため（`tests/stopped_turn_note.rs`）。
///
/// 「依頼はまだ終わっていない」は残す — 次のターンで続きを扱うことは変わらない。ツールが 1 本も
/// 走っていない止まり方（1 周目の失敗）もあるので、結果のことは「あれば」で書く。
fn unfinished_tail(language: crate::world::Language) -> &'static str {
    match language {
        crate::world::Language::Ja => {
            "依頼はまだ終わっていません。それまでに実行したツールがあれば、その結果は取り消されていません"
        }
        crate::world::Language::En => {
            "The request is not finished. If any tools ran before this, their effects were not undone."
        }
    }
}

/// 打ち切ったターンの注記（Spec 10 — 出口 2a の (b)）。**村の言語で書く**（2026-11-11。それまでは
/// 日本語固定）。打ち切りは走っている `run` のコマンドを木ごと止める（`failures.md` #98）ので、
/// 途中で止めたコマンドのことも 1 文添える — 次のターンはそのツール結果を見られない（ツール結果は
/// ターンの外の履歴に積まない）。
fn interrupted_turn_note(language: crate::world::Language) -> String {
    let tail = unfinished_tail(language);
    match language {
        crate::world::Language::Ja => format!(
            "（このターンはユーザーの指示で打ち切られました。{tail}。\
             打ち切りで止めたコマンドは、一部だけ実行されたかもしれません）"
        ),
        crate::world::Language::En => format!(
            "(This turn was stopped by the user. {tail} \
             A command cut off by the stop may have run only partly.)"
        ),
    }
}

/// 予算切れで止めたターンの注記（Spec 11 — 出口の (b)）。**村の言語で書く**（2026-11-11。それまでは
/// 日本語固定）。予算は周の頭で確かめるので、コマンドを途中で止めることは無い。
fn budget_turn_note(language: crate::world::Language) -> String {
    let tail = unfinished_tail(language);
    match language {
        crate::world::Language::Ja => {
            format!("（このターンはトークン予算の上限で打ち切られました。{tail}）")
        }
        crate::world::Language::En => {
            format!("(This turn was stopped at the token budget limit. {tail})")
        }
    }
}

/// ターンの**飛行中台帳** — 始まった時点で作り、**どの出口でも**清算する。
///
/// 元は打ち切りの 2 出口へ消費量を束ねて渡すだけの型だったが、`failures.md` #103
/// で**4 つ目の出口（`Err`）だけが清算されていない**ことが分かり、ターンの
/// 頭から終わりまで生きる台帳へ広げた。形は otari（mozilla-ai）の
/// `inflight` 登録簿と同じ発想 — 「使用量の記録は過去しか語れない」ので、
/// 要求が始まった瞬間に登録し、**終わり方に関わらず**精算する。ここでは
/// 台帳が `run_turn` の外側（[`run_turn`]）に住み、内側（[`run_turn_inner`]）が
/// `&mut` で加算するので、`?` で内側から抜けても台帳は外側の手元に残る。
///
/// 出口は 4 つで、**それぞれ 1 行の使用量の行を書く**:
///
/// | 出口 | 行 |
/// |---|---|
/// | 完走 | `turn: … stop=-|repeat:x|tool_limit` |
/// | 失敗（`Err`） | `turn: … stop=failed:{CODE}`（**この行が #103 で無かった**） |
/// | 割り込み | `turn interrupted: … prompt= cached= total=` |
/// | 予算 | `turn budget exhausted: … prompt= cached= total=` |
///
/// 個別引数にしないのは、u64 が 3 つ並ぶと呼び出し側の取り違えが
/// コンパイルを通ってしまうため。`Copy` なのは、打ち切りの出口が値で受け取る
/// 一方で台帳そのものは外側に残す必要があるから（写しを渡し、原本を持ち続ける）。
#[derive(Clone, Copy, Default)]
struct TurnSpend {
    /// 累計トークン（入力 + 出力）。
    tokens: u64,
    /// キャッシュから読んだ入力トークン。
    cached: u64,
    /// 入力トークン。
    prompt: u64,
    /// 出力のうち思考に使われたぶん。**`tokens` の内数**（Spec 32 D2）。
    reasoning: u64,
    /// 入力のうちキャッシュへ**書き込んだ**ぶん。**`prompt` の内数**（Spec 40）。
    cache_write: u64,
    /// うち 1 時間 TTL のぶん。**`cache_write` の部分集合**（Spec 40 D6）。
    cache_write_1h: u64,
    /// 実行ループの LLM 呼び出しの周回数（上限 `max_tool_iterations` との比較に
    /// 使うので、**まとめ呼び出しは数えない** — 元の `llm_rounds` と同じ）。
    /// **払ったと分かる失敗の周も数える** — 切れた応答も 1 往復として課金されている。
    rounds: u32,
    /// 受信した発話の hop。
    hop: u8,
    /// **直近の LLM 呼び出し 1 回ぶん**の入力（Spec 49 D1）。上の欄と違い
    /// `absorb` で足さず**代入**する — 輪の分子で、ターンの合計は使えない。
    /// `None` = このターンで `usage` が 1 度も返らなかった（DNS / 401 / タイムアウト）。
    /// その場合 `settle_turn` は個体の記録を上書きしない（前回値が残る）。
    last_prompt: Option<u64>,
    /// 同じ (ツール名, 引数) を呼んだ回数の最大値（[`RepeatGuard::max_calls`]）。
    ///
    /// **`turn:` 行の `repeat_max=` にだけ出す観測値で、何も止めない。**
    /// [`TurnRecord`] へは載せない — あれは `sessions.redb` に残る型で、
    /// 統計画面が読む（Spec 39）。これは診断の計器なのでログに留める
    /// （Spec 59 D11 で Jev のトークンを同じ理由でログだけにしたのと同じ線）。
    ///
    /// **2 の値が普通**（同じファイルを読み直す・同じ検索を引き直す）。
    /// 大きい値が出たターンは、`RepeatGuard` が止めなかった = 結果は毎回
    /// 違っていた、ということなので、**空転とは限らない**。
    repeat_max: u32,
    /// **払いを見積もった呼び出しの数**（Spec 91・`hard_stop` 7）。打ち切りで往復の最中に落とした呼び出しは
    /// 応答が無いので、入力を見積もって足す（[`Self::absorb_estimate`]）。清算で `TurnRecord.estimated_calls` へ。
    estimated_calls: u32,
}

impl TurnSpend {
    /// 1 呼び出しぶんの使用量を台帳へ足す。成功した応答も、払ったと分かる失敗
    /// （[`crate::llm::LlmError::usage`]）も**同じ入口**を通る — 経路を分けると
    /// 片方だけが既定値のまま化ける（#103 の形そのもの）。周回数は呼び出し側が
    /// 別に進める（まとめ呼び出しは使用量だけ足して周回数を進めないため）。
    fn absorb(&mut self, usage: &crate::llm::Usage) {
        self.tokens += usage.total();
        self.cached += usage.cache_read;
        self.prompt += usage.prompt;
        self.reasoning += usage.reasoning;
        self.cache_write += usage.cache_write;
        self.cache_write_1h += usage.cache_write_1h;
        // 代入（Spec 49）。払ったと分かる失敗（`LlmError::usage()`）も同じ入口を
        // 通るので、`OutputTruncated` の周の入力もここで記録される。
        self.last_prompt = Some(usage.prompt);
    }

    /// **打ち切りで落とした呼び出し**の見積もりを台帳へ足す（Spec 91・`hard_stop` 6）。
    ///
    /// [`Self::absorb`] との違いは 2 つ — 見積もりの数を数える / **`last_prompt` に書かない**
    /// （コンテキスト使用率の輪の分子は実測だけを持つ欄。見積もりを入れると、応答を受け取っていない
    /// 呼び出しの数字が輪に出る）。
    fn absorb_estimate(&mut self, usage: &crate::llm::Usage) {
        self.tokens += usage.total();
        self.prompt += usage.prompt;
        self.estimated_calls += 1;
    }

    /// `turn interrupted:` 行の `usage=`（`hard_stop` の計器）。**そのターンの払い全体**について —
    /// 見積もりの呼び出しが 1 つでもあれば `estimated`、無くて実測の払いがあれば `measured`、
    /// 払いが 1 つも無ければ `none`。
    fn usage_label(&self) -> &'static str {
        if self.estimated_calls > 0 {
            "estimated"
        } else if self.tokens > 0 {
            "measured"
        } else {
            "none"
        }
    }
}

/// 打ち切りが効いた場所（Spec 91・`hard_stop` 3）。**型から決める** — 失敗の本文は読まない。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cut {
    /// 往復の最中に呼び出しを落とした（失敗が [`crate::llm::LlmError::CutInFlight`]）。送ったが、応答は捨てた。
    Llm,
    /// token が立っていて、失敗がそれ以外（再試行の待ち・ローカルモデルの起動待ち）。送っていないか、
    /// 前の試行は失敗で返っている。
    Wait,
    /// 呼び出しは `Ok` で返り、周の境目で token を見た。
    Boundary,
}

impl Cut {
    /// `Err` の腕での分類。
    fn of(err: &crate::llm::LlmError) -> Self {
        if matches!(err, crate::llm::LlmError::CutInFlight) {
            Self::Llm
        } else {
            Self::Wait
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Llm => "llm",
            Self::Wait => "wait",
            Self::Boundary => "boundary",
        }
    }
}

/// **打ち切りで落とした呼び出し**を、見積もりで台帳と財布へ入れる（Spec 91・`hard_stop` 6）。
///
/// 周ごとの呼び出しとまとめ呼び出しの 2 箇所が同じ規則を通る — 同じ `Usage` 1 つから、台帳
/// （[`TurnSpend::absorb_estimate`]）と予算（`guard.commit`）の両方を出す。**次の予約の実測
/// （`last_call_milli`）には書かない** — あれは実測だけを持つ欄で、見積もりを入れると次の呼び出しの
/// 予約が実際の 1 呼び出しと離れる。
fn settle_cut_call(
    spend: &mut TurnSpend,
    reservation: Option<crate::budget::ReservationGuard>,
    messages: &[ChatMessage],
    tools: &[crate::llm::ToolSpec],
) {
    let usage = crate::budget::cut_call_usage(crate::budget::request_utf8_len(messages, tools));
    spend.absorb_estimate(&usage);
    if let Some(guard) = reservation {
        guard.commit(crate::budget::effective_milli(&usage));
    }
}

/// ターン 1 本の、清算に要る不変の文脈（Spec 39 P1）。[`run_turn`] が入口で 1 度
/// 作り、4 出口へ `&` で渡す。`TurnSpend` が「いくら」なら、こちらは
/// 「いつ・誰で・どのワイヤで」— 出口で初めて分かるものは持たない。
///
/// `started` は**ターンの開始**（`run_turn` に入った瞬間）。`TurnHandle.requested_at`
/// ではない — あれは**割り込みを要求された時刻**で、割り込み経路の
/// 「要求から N 秒」の起点。Spec 39 D1 は起票時にこの 2 つを取り違えており、
/// P1 で実装を読んで訂正した（起票時の 4 出口の経過時間の起点はどこにも無かった）。
struct TurnContext {
    started: std::time::Instant,
    /// `started` の壁時計（epoch ms）。`Instant` は壁時計を持たないので別に取る。
    started_ts_ms: u64,
    model: String,
    backend: String,
    /// このターンの根の会話（Spec 75 凍結 1・2）。清算・出口の System 行・1 往復はここへ書く。
    session: super::SessionRef,
    /// 図の因果（Spec 80 凍結 3）。清算で `TurnRecord` の 4 欄へ写す。
    cause: crate::causal::Cause,
    /// このターンの控えと、子を集める器（Spec 80 凍結 1・6）。`link.turn` は受信の
    /// `AgentMessage.id` = このターンの識別子。ask / plan / 判断役 / 転送の子はここから由来を作る。
    lineage: crate::causal::Lineage,
    /// ツールの区間（Spec 80 凍結 7）。`CallRunner` が `tool:` 行と `tool blocked:` 行を出す箇所で積み、
    /// 清算で上限へ収めて書く。`std::sync::Mutex` なのは、積むのが `await` を跨がない 1 行だから。
    spans: std::sync::Mutex<Vec<crate::causal::ToolSpan>>,
    /// 周の途中で取り込んだ利用者の発話の id（Spec 84 凍結 9）。清算で `TurnRecord.steered` へ写す。
    steered: std::sync::Mutex<Vec<String>>,
    /// 会話を渡した相手の id（`tool_trace_contract` 凍結 9）。清算で `TurnRecord.handed_to` へ写す。
    handed_to: std::sync::Mutex<Vec<String>>,
}

impl TurnContext {
    fn begin(
        template: &ModelTemplate,
        backend: &dyn crate::llm::LlmBackend,
        session: super::SessionRef,
        incoming: &AgentMessage,
        cause: crate::causal::Cause,
        // このターンの財布が数えている目標（Spec 92）。承認待ちで止まったとき・計画を提示したときに、
        // 続きの根が同じ目標に数えられるよう控えへ写す。
        goal: Option<String>,
    ) -> Self {
        let lineage = crate::causal::Lineage {
            link: crate::causal::TurnLink {
                root: cause.root.clone(),
                turn: incoming.id.clone(),
                goal,
            },
            spawned: Some(std::sync::Arc::new(std::sync::Mutex::new(Vec::new()))),
        };
        Self {
            started: std::time::Instant::now(),
            started_ts_ms: crate::model::now_ms(),
            model: template.model.clone(),
            backend: backend.name().to_owned(),
            session,
            cause,
            lineage,
            spans: std::sync::Mutex::new(Vec::new()),
            steered: std::sync::Mutex::new(Vec::new()),
            handed_to: std::sync::Mutex::new(Vec::new()),
        }
    }

    /// ツールの区間を 1 本積む（Spec 80 凍結 6・7）。`started` はそのツールの開始。
    fn push_span(
        &self,
        name: &str,
        round: u8,
        started: std::time::Instant,
        elapsed_ms: u128,
        state: crate::causal::ToolSpanState,
        children: Vec<String>,
    ) {
        let start_ms = u64::try_from(started.saturating_duration_since(self.started).as_millis())
            .unwrap_or(u64::MAX);
        self.spans
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(crate::causal::ToolSpan {
                name: name.to_owned(),
                round: u32::from(round),
                start_ms,
                elapsed_ms: u64::try_from(elapsed_ms).unwrap_or(u64::MAX),
                state,
                children,
            });
    }
}

/// ターンの清算 — **4 出口（完走 / 失敗 / 割り込み / 予算）の 1 実装**（Spec 39 D2）。
///
/// することは 3 つで、順序も固定: (1) カードの累計へ積む (2) [`TurnRecord`] を
/// `Record::Turn` として保存する（`turn:` 行と**同じ構造体 `TurnSpend` から**組む —
/// 行とレコードが食い違う形を構造で作らない） (3) 保存できたら `TurnRecorded` を
/// 出す（id だけ・数字を運ばない）。**`completion = tokens − prompt` はここで 1 回だけ
/// 引く**（読む側は引き算をしない）。
///
/// ログ行の扱い: `turn:` の 2 出口（完走 / 失敗）は**この関数が行も書く**
/// （欄の並びが同じ 1 書式なので）。後ろ 2 出口（`turn interrupted:` /
/// `turn budget exhausted:`）は接頭辞も欄も違うので**呼び出し側が自分の行を書き**、
/// この関数は書かない — 揃えるのは*出自の構造体*であって*出力の欄*ではない
/// （`observability_rule`）。どの行も末尾に `model=` を持つ。
///
/// 戻り値は書いたレコード。呼び出し側が自分の行を組むときに同じ数字を読むため。
async fn settle_turn(
    shared: &Arc<Shared>,
    agent_id: &AgentId,
    ctx: &TurnContext,
    spend: &TurnSpend,
    waves: u32,
    stop: TurnStop,
    // `turn:` 行の `rounds=` の分母。完走は上限、失敗は読めないので `None` = `-`。
    // 後ろ 2 出口では読まれない。
    rounds_cap: Option<u32>,
) -> TurnRecord {
    {
        let mut world = shared.world.write().await;
        if let Ok(record) = world.agent_mut(agent_id) {
            record.total_tokens += spend.tokens;
            record.cached_tokens += spend.cached;
            record.prompt_tokens += spend.prompt;
            // 累計ではなく代入（Spec 49 D1）。`usage` が 1 度も返らなかったターンでは
            // 触らない — 0 で上書きすると失敗の直後に輪が消える（rev2 査読 B-3）。
            if let Some(last) = spend.last_prompt {
                record.last_prompt_tokens = Some(last);
            }
        }
    }
    // ツールの区間を上限へ収める（Spec 80 凍結 7 — 子を持つ区間は全部残す）。
    let (tools, tools_dropped) = crate::causal::cap_spans(
        std::mem::take(&mut *ctx.spans.lock().unwrap_or_else(std::sync::PoisonError::into_inner)),
        crate::causal::MAX_TOOL_SPANS,
    );
    let record = TurnRecord {
        agent_id: agent_id.as_str().to_owned(),
        ts_ms: ctx.started_ts_ms,
        hop: spend.hop,
        rounds: spend.rounds,
        waves,
        stop,
        prompt: spend.prompt,
        cached: spend.cached,
        completion: spend.tokens.saturating_sub(spend.prompt),
        reasoning: spend.reasoning,
        cache_write: spend.cache_write,
        cache_write_1h: spend.cache_write_1h,
        model: ctx.model.clone(),
        backend: ctx.backend.clone(),
        elapsed_ms: u64::try_from(ctx.started.elapsed().as_millis()).unwrap_or(u64::MAX),
        // 図の因果（Spec 80 凍結 5）。どの出口でも同じ値。
        message_id: Some(ctx.lineage.link.turn.clone()),
        root_id: Some(ctx.cause.root.clone()),
        parent_id: ctx.cause.parent.clone(),
        via: Some(ctx.cause.via),
        plan_wave: ctx.cause.plan_wave,
        tools,
        tools_dropped,
        steered: std::mem::take(&mut *ctx.steered.lock().unwrap_or_else(std::sync::PoisonError::into_inner)),
        handed_to: std::mem::take(&mut *ctx.handed_to.lock().unwrap_or_else(std::sync::PoisonError::into_inner)),
        estimated_calls: spend.estimated_calls,
    };
    let own_line = matches!(
        record.stop,
        TurnStop::Interrupted | TurnStop::BudgetExhausted | TurnStop::ReserveShort
    );
    if !own_line {
        // 完走と失敗で**同じ欄を同じ順で**書く（読む側が 1 つの書式で数えられる
        // ように — #103）。違うのは `stop=` の値と `rounds` の分母だけ。
        // `reasoning` は `total` の内数（Spec 32 D2）。**0 でも必ず出す** —
        // 思考を使わない経路で 0 が出ることが「常に 0 を出す実装」との対照になる。
        // `backend=` はどのワイヤを通ったか（Spec 34 P5 の前に追加 — これが無いと
        // ワイヤを足したことを実機で確かめられない）。`model=` は Spec 39 で末尾へ
        // 足した（#104 の「帯も機種も見えない」を閉じる。既存の grep は壊れない）。
        // `repeat_max=` は 2026-09-22 に末尾へ足した観測値（既存の grep は壊れない）。
        // **`RepeatGuard` が止めなかった繰り返しを数えるためだけに在る** — 止める
        // 判定は `count`（同じ結果の連続）のままで、この欄は何も変えない。
        // 打ち切り・予算切れの 3 出口（`own_line`）には出さない。あちらは
        // **止まった理由が既に分かっている**ので、空転の観測の対象にならない。
        note!(
            "turn: agent={agent_id} hop={} rounds={}/{} waves={} stop={} \
             prompt={} cached={} total={} reasoning={} backend={} model={} repeat_max={} session={} \
             root={} parent={} via={}",
            record.hop,
            record.rounds,
            rounds_cap.map_or_else(|| "-".to_owned(), |cap| cap.to_string()),
            record.waves,
            record.stop.log_label(),
            record.prompt,
            record.cached,
            spend.tokens,
            record.reasoning,
            record.backend,
            record.model,
            spend.repeat_max,
            // Spec 75 で末尾へ足した（既存の grep は壊れない）— このターンの記録が書かれた会話。
            // 処理中に会話を切り替えても、根の会話の ID が出る。
            ctx.session.label(),
            // Spec 80 で末尾へ足した（全桁 — 先頭 8 字では別の因果が混ざりうる）。
            ctx.cause.root,
            ctx.cause.parent.as_deref().unwrap_or("-"),
            ctx.cause.via.label(),
        );
    }
    // 書き先はターンの根の会話（Spec 75 凍結 2）。`TurnRecorded.sessionId` も同じ値。
    if shared.persist(&SessionRecord::turn(record.clone()), &ctx.session) {
        shared.emit(CoreEvent::TurnRecorded {
            agent_id: agent_id.clone(),
            session_id: ctx.session.label().to_owned(),
        });
    }
    // 盤の写し（Spec 88 凍結 3）。**記録を書いた後** — 知らせを受けた画面が「この依頼の流れ」を
    // 開いたとき、図の材料がもう在る。
    shared.activity_finish(
        &ctx.cause.root,
        &ctx.lineage.link.turn,
        record.stop.clone(),
        record.elapsed_ms,
        record.handed_to.iter().map(|id| AgentId::from(id.as_str())).collect(),
    );
    record
}

/// 転送・委譲の提示条件（Spec 20 / 2026-08-11）。
///
/// **3 つを束ねたのは、5 箇所が同じ規律を読むから** — 手順の文（段 4）・
/// ツール提示（段 5）・応答の判定（段 6）。ここがずれると
/// 「出していないのに効く」か「出したのに効かない」になる。
/// 実機ではその両方を踏んでいる（`failures.md` #95 / #96）。
///
/// **`awaiting_reply` だけは個体の設定と独立**で、`reply_to` の有無という
/// 構造で決まる。設定で切れる `offer_transfer` と同じ型に住まわせているのは、
/// **読む側にとっては 1 つの答え**（転送を出すか）に畳まれるため。
#[derive(Clone, Copy)]
struct HandoffGates {
    /// 委譲（`ask_*`）と並列委譲（`plan`）を出すか。ツール非対応モデルと
    /// 接続先ゼロで偽になる。
    use_handoff_tools: bool,
    /// 転送（`transfer_to_*`）を出すか。
    offer_transfer: bool,
    /// 委譲で呼ばれたターンか。**手順の文で「答えがどこへ返るか」を分ける**
    /// のに要る（`offer_transfer` が偽になる理由が 2 つあり、書くべき文が違う）。
    awaiting_reply: bool,
    /// 封筒に計画の確認を開けない印があるか（Spec 53 凍結 11 (a)）。
    /// 窓の判定と、このターンが生む配送（ask / plan / 転送）へ写すのに要る。
    auto_approve_plans: bool,
}

/// ターンが生んだもの。実行ループの出口から [`dispatch_outcome`] へ渡す。
///
/// **4 つとも「1 ターンぶんの事実」**という一点で寿命が揃っている — 周ごとに
/// 上書きせず溜め、配送では**先頭の 1 通にだけ**載せる（fan-out で複製すると
/// 宛先数ぶん二重に数える）。引数で並べると 4 つが同じ寿命であることが
/// 呼び出し側からしか読めないので、束ねて型で示す。
struct TurnProduct {
    /// ループの抜け方。`Finish` なら本文、`Handoff` なら宛先ごとの配送。
    outcome: Outcome,
    /// このターンが使ったトークン（統計と発話に載る）。
    tokens: u64,
    /// 接地の来歴（Spec 05 / 31）。表示層へ渡すだけでプロンプトへは戻らない。
    grounding: crate::llm::Grounding,
    /// 思考の要約（Spec 33）。**履歴へは載らない** — 積む先の
    /// [`ChatMessage`] にこの欄が無く、型で閉じている。
    reasoning_summary: Vec<String>,
    /// 本文を**コアが本人に代わって書いた**か（2026-10-10）。本文が空だったので
    /// 正直な文言（ツール実行の上限 / 本文が返らなかった）へ置き換えた回だけ真。
    /// `reply:` 行の `author=` に写すだけで、配送にも履歴にも効かない。
    written_by_core: bool,
    /// このターンに `image` が生成した画像の写し（Spec 76 D5 の 2）。**本文で終わったターン
    /// （`Outcome::Finish`）の返事の発話にだけ付ける** — 転送の発話に付けると受け手のターンへ
    /// 添付として届く（S76-2 の違反）。
    generated_images: Vec<crate::tools::image::GeneratedCopy>,
}

/// 割り込みで打ち切られたターンの出口（Spec 10 — 契約の出口 2a）。
///
/// 3 点セット: (a) 会話ログへ System の 1 行（要求から検知までの elapsed を
/// 含む — この数字が Spec 91 で LLM 呼び出し中の切断を入れる材料になった）
/// (b) 履歴へ [`record_interrupted_turn`] の注記 (c) 依頼主が居れば
/// `Reply { kind: Interrupted }`。まとめの LLM 呼び出しは**しない**
/// （打ち切りの直後にもう 1 回課金しない — RepeatGuard の打ち切りと同じ判断）。
///
/// 打ち切りは失敗ではない（不変条件 4） — `AgentFailed` を出さず、
/// `last_error` にも書かず、ステータスは Running のまま。だからこの関数は
/// `Ok(())` を返す。ここまでに使ったトークンは実際に消費したので統計へ積む。
#[allow(clippy::too_many_arguments)]
async fn finish_interrupted(
    shared: &Arc<Shared>,
    agent_id: &AgentId,
    reply_to: Option<tokio::sync::oneshot::Sender<Reply>>,
    turn: &TurnHandle,
    ctx: &TurnContext,
    sent_user_turn: &str,
    spend: TurnSpend,
    waves: u32,
    // 打ち切りが効いた場所（Spec 91）。`turn interrupted:` 行の `cut=` に出すだけで、後始末は変えない。
    cut: Cut,
) -> CoreResult<()> {
    // None = 自分への interrupt_turn ではなく、依頼元の打ち切りが子トークン
    // 経由で連鎖した（Phase 2）。そのとき「要求から 0.0 秒」と書くと、
    // 検知が一瞬だったという嘘の計測値になる — 計測が無いことを言葉で言う。
    let elapsed = turn
        .requested_at
        .lock()
        .expect("await を跨がない")
        .map(|at| at.elapsed());
    // System 行は記録時の言語で書く（Spec 35 D6）。cause は行の中へ埋まるので
    // ここで一緒に分岐する（言語をまたいで埋め込むと語順が壊れる — Spec 13 P3b）。
    let language = shared
        .world
        .read()
        .await
        .language()
        .unwrap_or(crate::world::Language::Ja);
    let cause = match (elapsed, language) {
        (Some(elapsed), crate::world::Language::Ja) => {
            format!("要求から {:.1} 秒", elapsed.as_secs_f64())
        }
        (None, crate::world::Language::Ja) => "依頼元の打ち切りに連鎖".to_owned(),
        (Some(elapsed), crate::world::Language::En) => {
            format!("{:.1}s after the request", elapsed.as_secs_f64())
        }
        (None, crate::world::Language::En) => "cascaded from the requester's interrupt".to_owned(),
    };

    // (b) 履歴 + 清算（累計 / Record::Turn / TurnRecorded — Spec 39 の 1 実装）。
    record_interrupted_turn(shared, agent_id, &ctx.session, sent_user_turn).await;
    let settled = settle_turn(shared, agent_id, ctx, &spend, waves, TurnStop::Interrupted, None).await;

    // (a) 会話ログへ System の 1 行。表示名は「切られた本人」— System 行は
    // 全員の会話ペインに出るので、誰のターンかを名指ししないと読めない。
    let display = {
        let world = shared.world.read().await;
        world
            .agent(agent_id)
            .map(|record| record.spec.name.clone())
            .unwrap_or_else(|_| agent_id.to_string())
    };
    let interrupt_text = match language {
        crate::world::Language::Ja => {
            format!("{agent_id}（{display}）のターンをユーザーの指示で打ち切りました（{cause}）")
        }
        crate::world::Language::En => {
            format!("Interrupted {agent_id} ({display})'s turn at the user's request ({cause})")
        }
    };
    shared
        .record(
            AgentMessage::new(Endpoint::System, Endpoint::User, interrupt_text, 0),
            &ctx.session,
        )
        .await;

    // 出口の行はここ（切られたターン自身）だけが書く。割り込んだ側は書かない —
    // 二重割り込み・interrupt_all・親トークン経由が重なっても 1 本になる。
    shared.emit(CoreEvent::TurnInterrupted {
        agent_id: agent_id.clone(),
        turn_seq: turn.seq,
    });

    // (c) 依頼主への返信。文言は契約（P3）の固定文。受け取り手が既に
    // 諦めている（タイムアウト・親も打ち切り済み）ことはあるので送信の失敗は
    // 無視する — 「drop は実装バグ」の射程はワーカーが送らないことであって、
    // 確定済みの親が受け取らないことではない。
    if let Some(reply_to) = reply_to {
        let _ = reply_to.send(Reply {
            text: super::reply_text::stopped(super::reply_text::Stopped::Interrupted, language)
                .to_owned(),
            kind: PlanTaskState::Interrupted,
        });
    }

    // 接頭辞と既存の欄の並びは変えず、末尾に `model=` だけ足す（Spec 39 D2）。
    // ここの `elapsed_ms` は**割り込み要求からの経過**で、Record::Turn の
    // `elapsedMs`（ターン開始からの経過）とは別の量 — 欄名が同じでも取り違えない。
    // `cut=` / `usage=` は Spec 91 で末尾へ足した（既存の grep は壊れない）。
    note!(
        "turn interrupted: agent={agent_id} seq={} hop={} rounds={} elapsed_ms={} \
         prompt={} cached={} total={} model={} cut={} usage={}",
        turn.seq,
        spend.hop,
        spend.rounds,
        // 連鎖（None）は -1。0 と区別する — 0 は「即検知」という実測値。
        elapsed.map_or(-1, |e| i128::try_from(e.as_millis()).unwrap_or(i128::MAX)),
        settled.prompt,
        settled.cached,
        spend.tokens,
        settled.model,
        cut.label(),
        spend.usage_label(),
    );
    Ok(())
}

/// 打ち切られたターンの受信側を履歴へ残す（Spec 10 — 出口 2a の (b)）。
///
/// [`record_failed_turn`] と**文言を共有しない** — 失敗の文言を使い回すと、
/// 次のターンの自分が「エラーが起きた」と誤読する。起きたのは指示による
/// 打ち切りで、依頼そのものは健在。
///
/// 受信側は `sent_user_turn`（実際に送った形）をそのまま積む。`attributed`
/// だけに縮めると送信と保存が食い違い、その位置で前方一致が切れる
/// （failures.md #45 — 打ち切りの検知点では組み立てが済んでいるので、
/// 失敗経路と違って送った形が手元にある。縮める理由が無い）。
///
/// 数字は積まない — 累計・`Record::Turn` は [`settle_turn`] が 4 出口共通で持つ
/// （Spec 39 P1 でここから移した。出口ごとに積むと片方だけ既定値のまま化ける — #103 の形）。
async fn record_interrupted_turn(
    shared: &Arc<Shared>,
    agent_id: &AgentId,
    session: &super::SessionRef,
    sent_user_turn: &str,
) {
    // 開いている会話の lock を `world` より先に取る（Spec 75 凍結 3）。
    let gate = shared.switch_gate.read().await;
    let mut world = shared.world.write().await;
    let note = interrupted_turn_note(world.language().unwrap_or(crate::world::Language::Ja));
    shared.push_exchange(&gate, &mut world, agent_id, session, sent_user_turn, &note);
}

/// トークン予算で打ち切られたターンの出口（Spec 11 — `token_budget` の
/// exhaustion）。[`finish_interrupted`]（Spec 10 の出口 2a）と同じ 3 点セットの
/// 形だが、資源の事実なので文言と分類が違う:
/// (a) 会話ログへ System の 1 行 — ただし**因果全体で 1 回だけ**
/// （`note_exhausted` の CAS が初回観測を決める。波の 6 体が同時に尽きても
/// 通知は 6 行にならない） (b) 履歴へ注記 (c) 依頼主が居れば
/// `Reply { kind: BudgetExhausted }`。まとめの LLM 呼び出しはしない —
/// 尽きたら新しい呼び出しを始めない、が契約そのもの。
/// 稼働は降ろさない（閉じるのはターンだけ）。次の依頼は新しい予算で普通に走る。
///
/// `stop` は `BudgetExhausted`（残額 0）か `ReserveShort`（残額はあるが見積もりに
/// 届かない）のどちらか（Spec 39 D1 — Spec 38 D3 の区別をレコードへ運ぶ。それまでは
/// 直前の `budget stop:` の `reason=` にしか無く、この関数は理由を知らなかった）。
#[allow(clippy::too_many_arguments)]
async fn finish_budget_exhausted(
    shared: &Arc<Shared>,
    agent_id: &AgentId,
    reply_to: Option<tokio::sync::oneshot::Sender<Reply>>,
    pool: &Arc<BudgetPool>,
    ctx: &TurnContext,
    sent_user_turn: &str,
    spend: TurnSpend,
    waves: u32,
    stop: TurnStop,
) -> CoreResult<()> {
    debug_assert!(
        matches!(stop, TurnStop::BudgetExhausted | TurnStop::ReserveShort),
        "予算の出口は 2 値のどちらか"
    );
    // (b) 履歴 + 清算（累計 / Record::Turn / TurnRecorded — Spec 39 の 1 実装）。
    //     ここまでに使ったトークンは実際に消費したので積む。
    {
        let gate = shared.switch_gate.read().await;
        let mut world = shared.world.write().await;
        let note = budget_turn_note(world.language().unwrap_or(crate::world::Language::Ja));
        shared.push_exchange(&gate, &mut world, agent_id, &ctx.session, sent_user_turn, &note);
    }
    let settled = settle_turn(shared, agent_id, ctx, &spend, waves, stop, None).await;

    // (a) System の 1 行。文言は契約の固定文（事実 + 次の道 — #44 の規律）。
    // 書くのは因果で最初に尽きを観測したターンだけ。
    if pool.note_exhausted() {
        let display = {
            let world = shared.world.read().await;
            world
                .agent(agent_id)
                .map(|record| record.spec.name.clone())
                .unwrap_or_else(|_| agent_id.to_string())
        };
        // System 行は記録時の言語で書く（Spec 35 D6）。
        let language = shared
            .world
            .read()
            .await
            .language()
            .unwrap_or(crate::world::Language::Ja);
        // **「使い切った」とは言わない**（Spec 38 D3）。予約は次の 1 呼び出しぶんを
        // 先に確保する形なので、**実費を使い切る前に止まる**ことがある
        // （過大予約による早止まり）。起きた事実は「次のぶんを確保できなかった」で、
        // どちらの場合も正しい。残額の内訳は `budget stop:` の計器が持つ。
        let budget_text = match language {
            crate::world::Language::Ja => format!(
                "次の呼び出しぶんの予算（上限は実効 {} トークン）を確保できなかったため、\
                 {agent_id}（{display}）のターンを打ち切りました。\
                 続きが要るなら改めて依頼してください\
                 （予算は依頼ごとに新しく付きます）",
                pool.ceiling_effective()
            ),
            crate::world::Language::En => format!(
                "Could not reserve the budget for the next call (the ceiling is {} \
                 effective tokens), so {agent_id} ({display})'s turn was cut off. \
                 If you need more, send a new request — each request gets a fresh \
                 budget",
                pool.ceiling_effective()
            ),
        };
        shared
            .record(
                AgentMessage::new(Endpoint::System, Endpoint::User, budget_text, 0),
                &ctx.session,
            )
            .await;
    }

    // (c) 依頼主への返信。送信の失敗は無視する（相手が先に確定していることは
    // ある — race の勝敗は分類を変えない）。村の言語で書く（`reply_text`）。
    if let Some(reply_to) = reply_to {
        let language = shared
            .world
            .read()
            .await
            .language()
            .unwrap_or(crate::world::Language::Ja);
        let _ = reply_to.send(Reply {
            text: super::reply_text::stopped(super::reply_text::Stopped::BudgetExhausted, language)
                .to_owned(),
            kind: PlanTaskState::BudgetExhausted,
        });
    }

    // 接頭辞と既存の欄の並びは変えず、末尾に `model=` だけ足す（Spec 39 D2）。
    // 尽きたか見積もり不足かは直前の `budget stop:` の `reason=` と Record::Turn の
    // `stop` が持つ — この行の書式は変えない。
    note!(
        "turn budget exhausted: agent={agent_id} hop={} rounds={} ceiling={} spent={} \
         prompt={} cached={} total={} model={}",
        spend.hop,
        spend.rounds,
        pool.ceiling_effective(),
        pool.spent_effective(),
        settled.prompt,
        settled.cached,
        spend.tokens,
        settled.model,
    );
    Ok(())
}

/// `run` の承認待ちが出た周でターンを閉じる出口（Spec 72 D3）。
///
/// 既存の早期終了 2 つ（[`finish_interrupted`] / [`finish_budget_exhausted`]）と同じ **4 段** —
/// (1) 会話ログへ System 行 (2) 履歴の注記 (3) [`settle_turn`] (4) 依頼主への返信。
/// **(1) が無いと、利用者が直接頼んだターンは会話ペインに何も出ず個体が黙る**（rev1 の抜け）。
///
/// **まとめ呼び出しはしない**（半端な答えそのもので、払いが 1 呼び出し増える）。
/// **稼働は降ろさない**（閉じるのはターンだけ。`token_budget.exhaustion` と同型）。
/// **`reply:` 行は書かない**（`dispatch_outcome` を通らないので `author=core` も付かない —
/// 完遂の軸でこの未完遂を数えるのは `turn:` の `stop=approval_pending`）。
/// **予算の予約・清算は足さない** — 周の終わりに `ReservationGuard` は握られていない。
///
/// `unknown` はこの周で `run` が承認待ちを返した本数（`turn cut:` の `unknown=` と同じ値。
/// `run.json` の `pending.len()` ではない — 畳みと承認で食い違う）。
#[allow(clippy::too_many_arguments)]
async fn finish_approval_pending(
    shared: &Arc<Shared>,
    agent_id: &AgentId,
    reply_to: Option<tokio::sync::oneshot::Sender<Reply>>,
    ctx: &TurnContext,
    sent_user_turn: &str,
    spend: TurnSpend,
    waves: u32,
    max_tool_iterations: u8,
    unknown: usize,
) -> CoreResult<()> {
    let (display, language) = {
        let world = shared.world.read().await;
        (
            world
                .agent(agent_id)
                .map(|record| record.spec.name.clone())
                .unwrap_or_else(|_| agent_id.to_string()),
            world.language().unwrap_or(crate::world::Language::Ja),
        )
    };

    // (2) 履歴の注記 — モデルのプロンプト履歴にだけ入る。**「未処理」と書かない**（周の途中で
    //     走った `allow` のコマンドは実行済み）。**画面の操作名を書かない**（`ask_fuseforks` の
    //     呼び出し側とヘッドレスにも届く）。コマンド名も書かない（承認画面に全部出る）。
    {
        let note = match language {
            crate::world::Language::Ja => format!(
                "（承認待ちのコマンドが {unknown} 件あるため、このターンはここで止めました。\
                 利用者が承認すると、次のターンで実行できます）"
            ),
            crate::world::Language::En => format!(
                "(Stopped here: {unknown} command(s) await the user's approval. \
                 They can run in the next turn once approved.)"
            ),
        };
        let gate = shared.switch_gate.read().await;
        let mut world = shared.world.write().await;
        shared.push_exchange(&gate, &mut world, agent_id, &ctx.session, sent_user_turn, &note);
    }
    // (3) 清算。**`turn:` 行を書く側**（`own_line` の 3 出口と違う）なので、分母と `repeat_max` を
    //     正しく渡す — `None` だと `rounds=N/-`、写さないと `repeat_max=0` の嘘の観測になる
    //     （`repeat_max` は呼び出し側が `spend` へ写してから渡す）。
    settle_turn(
        shared,
        agent_id,
        ctx,
        &spend,
        waves,
        TurnStop::ApprovalPending,
        Some(u32::from(max_tool_iterations)),
    )
    .await;

    // (1) System 行。名指しは既存 2 出口と同じ `{agent_id}（{display}）`（表示名は一意でない）。
    //     因果で 1 回の CAS は要らない — 個体ごとの事実で、波の N 体が同じ文を出すのは正しい。
    let text = match language {
        crate::world::Language::Ja => format!(
            "{agent_id}（{display}）は承認待ちのコマンドが {unknown} 件あり、このターンをここで\
             止めました。承認が揃ったら「続けさせる」で再開します"
        ),
        crate::world::Language::En => format!(
            "{agent_id} ({display}) stopped here: {unknown} command(s) await approval. \
             Resume once they are settled."
        ),
    };
    shared
        .record(AgentMessage::new(Endpoint::System, Endpoint::User, text, 0), &ctx.session)
        .await;

    // 止まった個体の印（Spec 72 D5）。承認画面が節を残し「続けさせる」を出す根拠。
    // **System 行の後に立てる** — 画面は印のイベントで承認画面を取り直すので、先に立てると
    // 取り直した画面に会話の行がまだ無い瞬間ができる。
    // 印は（個体, 会話）で持つ（Spec 75 凍結 5）— 止まったターンの根の会話。
    // 値は止まったターンの控え（Spec 80 凍結 4）— 続行はこのターンの根へ入る。
    shared.mark_approval_stopped(agent_id, &ctx.session, ctx.lineage.link.clone());

    // (4) 依頼主への返信。送信の失敗は無視する（相手が先に確定していることはある）。
    //     本文は既存 2 出口の形。束ねはこの text をそのまま載せる（状態別の文の表は無い）。
    if let Some(reply_to) = reply_to {
        let _ = reply_to.send(Reply {
            text: super::reply_text::stopped(super::reply_text::Stopped::ApprovalPending, language)
                .to_owned(),
            kind: PlanTaskState::ApprovalPending,
        });
    }
    Ok(())
}

/// 予約に失敗した周の**理由の分類**（Spec 38 P4 / Spec 39 D1）。`budget stop:` の
/// 1 行を書き、同じ判定を [`TurnStop`] として返す — 行とレコードで理由が食い違わない
/// ように、判定は 1 箇所。**打ち切った周にしか呼ばれない**（通常運転では 1 行も増えない）。
///
/// 「尽きた」と「次の 1 呼び出しぶんを確保できない」は利用者から見て別の事態で、
/// System 行の文言だけでは残額が読めない。予約の呼び出し点は 2 つ（周回境界 /
/// まとめ呼び出しの前）で、以前は両方に同じ `note!` が複製されていた。
fn budget_stop_reason(pool: &BudgetPool, agent_id: &AgentId, estimate: u64) -> TurnStop {
    let stop = if pool.remaining_milli() == 0 {
        TurnStop::BudgetExhausted
    } else {
        TurnStop::ReserveShort
    };
    note!(
        "budget stop: agent={agent_id} ceiling={} remaining={} estimate={} reason={}",
        pool.ceiling_effective(),
        pool.remaining_milli().div_ceil(1000),
        estimate.div_ceil(1000),
        match stop {
            TurnStop::BudgetExhausted => "exhausted",
            _ => "reserve_short",
        },
    );
    stop
}

/// プロンプトキャッシュの診断行を 1 周ごとに残す。
///
/// # なぜ率ではなく生の数字が要るか
///
/// カードの「入力の N% をキャッシュ」だけでは、**0% の理由が三つ巴**になる —
/// (a) プロバイダの最小長を下回った (b) 前方一致が壊れた (c) プロバイダが
/// 値を返していない。この 3 つは処方が全部違うのに、画面上は同じ 0% に見える。
///
/// # 累積では判別できない
///
/// カードが持つ `promptTokens` は**ターンをまたいだ累積**なので、閾値との
/// 比較に使えない — 1 周 1,000 トークンのエージェントでも 5 周喋れば 5,000 に
/// なり、「閾値を超えているのに 0%」と誤読される。判定には**その周の値**が要る。
///
/// # ハッシュは system プロンプト全文に掛ける
///
/// 安定部分（`stable_len` まで）だけに掛けると、顔ぶれや Memory が変わって
/// 前方一致が切れた場合 (b) を「変わっていない」と表示してしまう。会話が
/// キャッシュに載るには **systemInstruction 全体**がバイト一致している必要がある。
///
/// ハッシュ値はプロセスをまたいで比較しない（`DefaultHasher` の値は Rust の
/// 版に依存する）。見るのは**同じセッション内で周ごとに変わったかどうか**だけ。
fn note_cache_diag(
    agent_id: &AgentId,
    model: &str,
    round: u32,
    usage: &crate::llm::Usage,
    system: SystemDigest,
    history: HistoryDepth,
) {
    note!(
        "cache: agent={agent_id} model={model} round={round} \
         prompt={} cached={} system_chars={} stable_chars={} system_blocks={} \
         history_msgs={}/{} system_digest={:016x} \
         cache_write={} cache_write_1h={}",
        usage.prompt,
        usage.cache_read,
        system.chars,
        system.stable_chars,
        system.blocks,
        history.msgs,
        history.limit,
        system.digest,
        // Spec 40 P1。**この 2 つが、既存のログでは測れなかった量** —
        // `cache_creation` はどの行にも出ていなかった。**増える欄は末尾へ**
        // （`observability_rule`。8 日ぶんの実測が既存の書式で取られている）。
        usage.cache_write,
        usage.cache_write_1h,
    );
}

/// 履歴の通数と上限。**`history_msgs` が `limit` に張り付いていたら窓が滑っている**
/// = 毎ターン先頭の 1 往復が落ち、前方一致は system の直後で切れる。
#[derive(Debug, Clone, Copy)]
struct HistoryDepth {
    msgs: usize,
    limit: usize,
}

/// プロバイダへ実際に渡る system 面の指紋。
///
/// # 数えるのは「連結後」でなければならない
///
/// adapter は `Role::System` のメッセージを**配列のどこにあっても全部引き抜いて**
/// 1 つの `system` / `systemInstruction` へ連結する（`gemini.rs` / `anthropic.rs` の
/// `encode`）。したがって「system プロンプト 1 本」だけを数えても、実際に前方一致の
/// 先頭を占める文字列とは別物になる。
///
/// 初版はまさにそれを数えており、可変ブロック（参照資料・広場ログ・入退室）が
/// 毎ターン変わっていても digest は動かなかった。**その計装で「前方一致は壊れて
/// いない」と読んだのは誤診**で、検出不能だっただけ（failures.md #45）。
#[derive(Debug, Clone, Copy)]
struct SystemDigest {
    /// 連結後の文字数。
    chars: usize,
    /// 安定部分の文字数（`cacheable_prefix_len` と同じ値）。
    stable_chars: usize,
    /// system ブロックの本数。2 本を超えていたら可変ブロックが混ざっている。
    blocks: usize,
    /// 連結後の全文のハッシュ。
    digest: u64,
}

impl SystemDigest {
    /// adapter と**同じ畳み方**で数える。ここがズレると指紋の意味が消える。
    fn of(messages: &[ChatMessage], stable_len: usize) -> Self {
        use std::hash::{Hash, Hasher};

        let blocks: Vec<&str> = messages
            .iter()
            .filter(|m| m.role == Role::System)
            .map(|m| m.content.as_str())
            .collect();
        let joined = blocks.join("\n\n");

        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        joined.hash(&mut hasher);
        Self {
            chars: joined.chars().count(),
            stable_chars: stable_len,
            blocks: blocks.len(),
            digest: hasher.finish(),
        }
    }
}

/// 同じ結果が何回返ったら次を実行しないか（failures.md #41 の処方 1）。
///
/// 2 = 「同じ呼び出しに同じ結果が 2 回返ったら、3 回目は実行しない」。
const REPEAT_BLOCK_AFTER: u32 = 2;

/// 1 つの呼び出し（ツール名 + 引数）について、ターン内で最後に見た結果。
#[derive(Debug)]
struct SeenCall {
    /// ツール名。
    name: String,
    /// 引数。等価判定は `serde_json::Value` の中身で行う（キーの並びに依存しない）。
    args: serde_json::Value,
    /// 直近にこの呼び出しが返した本文。
    body: String,
    /// 直近にこの呼び出しが返した画像の SHA-256 の列（Spec 70 D4。画像が無ければ空）。
    ///
    /// **本文と組で「同じ結果」を決める** — 本文が同じで画像だけが違う結果
    /// （ライブビューを撮り直す）を、同じ結果の 3 回目として止めない。
    images: Vec<[u8; 32]>,
    /// `body` と `images` が**変わらないまま**返ってきた回数。
    count: u32,
    /// この (name, args) が呼ばれた**総数**。`count` と違い、結果が変わっても
    /// リセットしない（2026-09-22 の計器）。
    ///
    /// **この 2 つの差が `RepeatGuard` の網の外**。`count` は同じ結果の連続を
    /// 数えるので、`curl` のように出力が毎回変わる呼び出しは何回回しても 1 のまま
    /// で止まらない。`calls` はその形を**止めずに数えるためだけ**に在る。
    calls: u32,
}

/// 同一のツール呼び出しの繰り返しを検出する（failures.md #41 の処方 1）。
///
/// # 判定材料に結果**本文**を使う理由
///
/// 台帳の処方は「ツール名 + 引数 + エラー文言」だが、同梱ツールは失敗を
/// `Err` ではなく **`Ok(<エラー文の本文>)`** で返す（「ツールの失敗は会話を
/// 止めない」という既存規律の帰結。`file` / `fd` / `grep` / `sd` すべてこの形）。
/// したがって `Result::is_err` で失敗を数えると、実機で燃えた経路
/// （`sd` の失敗を 12 周繰り返した failures.md #39）は 1 件も検出できない。
/// 失敗が型に載っていない以上、**モデルへ返る本文の完全一致**が失敗の
/// 一致を表す唯一の実体になる。文言を parse して失敗かどうかを推定するのは
/// やらない（Spec 08 で「分類は文言 parse でなく型で運ぶ」と決めた側の話）。
///
/// 成功の繰り返しも同じ扱いで止まる。同じ入力に同じ出力が返っている以上、
/// 3 回目に新しい情報は無い。
///
/// # 数えるのは「呼び出しごと」であって「隣接」ではない
///
/// 当初は直前の 1 件とだけ比べていた（隣接する 2 回で判定）。**実機では 1 件も
/// 発火しなかった** — モデルは 1 周に 2〜3 本を並列で呼ぶので、同じ読み直しは
/// 周をまたいで現れ、間に別の呼び出しが挟まって数えが切れる。実測（2026-07-31）:
///
/// ```text
/// round 24 file(A) → 12054 字   round 2 file(B) → 12045 字
/// round 25 file(A) → 12054 字   round 3 file(B) → 12045 字 + file(C) + file(D)
/// round 26 grep    → 別物       round 5 file(B) → 12045 字
/// round 28 file(A) → 12054 字（3 回目。隣接判定では素通し）
/// ```
///
/// そこで **(ツール名 + 引数) ごとに独立して数える**。一致の条件は
/// 完全一致のままで、「隣り合っているか」の要求だけを外した。
/// 同じ呼び出しが**違う結果**を返したら、そこで数え直す（追記が進む・待っていた
/// 状態が変わる、のように同じ操作が実を結んでいる場合は繰り返しではない）。
///
/// # 止めるのはループではなく、その 1 本
///
/// 3 回目を実行しないだけで、ターンのツールループは続ける。並列の 1 本が
/// 重複しただけで、進行中の作業まで殺さない。**その周のツールが全部
/// ブロックされたとき**（= 新しいことを何もしていない周）だけ打ち切る。
#[derive(Debug, Default)]
struct RepeatGuard {
    /// ターン内で見た呼び出し。(name, args) につき 1 件。
    ///
    /// `Vec` なのは `serde_json::Value` が `Hash` を実装しないため。
    /// 1 ターンの相異なる呼び出しは高々数十件で、線形走査で足りる。
    seen: Vec<SeenCall>,
}

impl RepeatGuard {
    /// この呼び出しを実行せずに止めるか。**実行の前**に引く。
    ///
    /// 結果はまだ無いので、ここで見られるのはツール名と引数だけ。
    /// 「同じ引数で同じ結果が [`REPEAT_BLOCK_AFTER`] 回返った呼び出しが、
    /// また同じ引数で来た」ときに真を返す。
    fn blocks(&self, name: &str, args: &serde_json::Value) -> bool {
        self.repeats(name, args) >= REPEAT_BLOCK_AFTER
    }

    /// この呼び出しに同じ結果が返った回数。打ち切りの通知に載せる。
    fn repeats(&self, name: &str, args: &serde_json::Value) -> u32 {
        self.find(name, args).map_or(0, |seen| seen.count)
    }

    /// 実行した 1 件を記録する。**実行の後**に引く。画像を返さない結果の形。
    fn observe(&mut self, name: &str, args: &serde_json::Value, body: &str) {
        self.observe_result(name, args, body, &[]);
    }

    /// 実行した 1 件を、**本文と画像の要約値の組**で記録する（Spec 70 D4）。
    ///
    /// 要約値は**接続先へ送るバイト列**で取ったもの（`ToolImage::digest`）。落とした画像は
    /// 列に入らない。画像を返さないツールは空の列で、判定は Spec 70 の前と同じ。
    fn observe_result(
        &mut self,
        name: &str,
        args: &serde_json::Value,
        body: &str,
        images: &[[u8; 32]],
    ) {
        match self.position(name, args) {
            Some(index) => {
                let seen = &mut self.seen[index];
                seen.calls += 1;
                if seen.body == body && seen.images == images {
                    seen.count += 1;
                } else {
                    // 結果が変わった = この呼び出しは行き詰まっていない。数え直す。
                    // **`calls` は数え直さない** — 「同じ引数で何回呼んだか」は
                    // 結果が変わっても失われない（計器の目的がそこにある）。
                    seen.body = body.to_owned();
                    seen.images = images.to_vec();
                    seen.count = 1;
                }
            }
            None => self.seen.push(SeenCall {
                name: name.to_owned(),
                args: args.clone(),
                body: body.to_owned(),
                images: images.to_vec(),
                count: 1,
                calls: 1,
            }),
        }
    }

    /// 同じ (name, args) が呼ばれた回数の最大値。`turn:` 行の `repeat_max=`。
    ///
    /// **止める判定には使わない。** [`Self::blocks`] は今までどおり `count`
    /// （同じ結果の連続）で決める — ここを `calls` に変えると、同じ引数で
    /// **違う結果**が返っている正常な進行（`file` で別の節を読む・`room_log` で
    /// 別の ID を引く）まで止まる。実測（2026-09-22・1,445 ターン）では
    /// `rounds 10+` の 106 本のうち、同じ引数を 3 回以上呼んだのは 14 本で、
    /// うち本文の字数まで同じだったのは 4 本しかない。
    fn max_calls(&self) -> u32 {
        self.seen.iter().map(|seen| seen.calls).max().unwrap_or(0)
    }

    fn find(&self, name: &str, args: &serde_json::Value) -> Option<&SeenCall> {
        self.seen
            .iter()
            .find(|seen| seen.name == name && &seen.args == args)
    }

    fn position(&self, name: &str, args: &serde_json::Value) -> Option<usize> {
        self.seen
            .iter()
            .position(|seen| seen.name == name && &seen.args == args)
    }
}

/// 受信した発話を 1 件処理する。
///
/// 手順: プロンプト組み立て → RAG 付与 → LLM 呼び出し → 統計更新 → 記録 → 転送。
///
/// **途中で失敗すると履歴は書かれない。** 呼び出し側（[`agent_loop`]）が
/// [`record_failed_turn`] で受信側だけを残す責任を持つ。
/// **ログ行に出す**宛先・送り手の表記（**1 実装**）。
///
/// `turn start:` / `reply:` / `handoff:` が同じ書式を共有する。別々に書くと、
/// 同じ発話の送り手と宛先が違う綴りで出て、grep で追えなくなる。
///
/// **画面用の [`endpoint_label`] とは別物。** あちらは表示名（人が読む名前）を
/// `World` から引くが、こちらは **id のまま**出す — ログは表示名の改名を
/// またいで grep できる必要がある（`fuseforks.log` の `name=` を識別子で
/// 残した判断と同じ。CLAUDE.md「識別子は `title` に残す」）。
pub(super) fn endpoint_log_label(endpoint: &Endpoint) -> String {
    match endpoint {
        Endpoint::User => "user".to_owned(),
        Endpoint::Agent { id } => id.to_string(),
        Endpoint::System => "system".to_owned(),
        Endpoint::External { client } => format!("external:{client}"),
    }
}

pub(super) async fn handle_message(
    shared: &Arc<Shared>,
    agent_id: &AgentId,
    envelope: Envelope,
    turn: &TurnHandle,
    // 直前の 1 呼び出しの実効 milli（Spec 38 D1(b) の予約見積もり）。
    // **所有者は `agent_loop`** — ターンより長く、個体の稼働と同じだけ生きる。
    // `run_turn` に置くとターンごとに新品になり、各ターンの初回ラウンドが
    // 永久に床のままになる。`Shared` の表にしなかったのは、周回ごとに
    // ロックを取らずに済ませるため（契約 reservation の「ロックは足さない」）。
    last_call_milli: &Arc<std::sync::atomic::AtomicU64>,
) -> CoreResult<()> {
    let Envelope {
        incoming,
        mut reply_to,
        // 自ターンのトークンは agent_loop が子として導出済み（`turn.token`）。
        // ここで別々に見ると 2 本の検査になる — 1 本に畳むのが Phase 2 の核。
        cancel: _,
        // 因果の予算（Spec 11）。このターンの全消費をここから引き、
        // このターンが生む全配送（ask / plan / 転送）へ同じ Arc を渡す。
        budget,
        // 因果の参加者（Spec 28）。**このターンが `ask` / `plan` で待った相手**
        // だけがここへ入る。予算と同じ経路で下流へ渡すが、書き込むのは
        // `deliver_and_wait` が答えを受け取った瞬間だけ。
        participants,
        // 待ち手の連鎖（Spec 44）。ask / plan は自分を足して運び、転送は
        // 末尾を除いて運ぶ。判定は deliver_and_wait の 1 箇所。
        waiting,
        // 計画の確認を開けない印（Spec 53）。このターンでは**写すだけ**で、
        // 立てたり消したりしない（凍結 11 (a)）。
        auto_approve_plans,
        // この因果の会話（Spec 75 凍結 1）。このターンの書き込みと、このターンが生む配送
        // （ask / plan / 転送 / 判断役）はこの会話へ。プロンプトもこの会話から組む（凍結 4）。
        session,
        // 図の因果（Spec 80 凍結 3）。清算でターンの記録へ写し、このターンが生む子の由来の素になる。
        cause,
    } = envelope;
    // ターンの開始を残す。**無音の起点が分からないと、飛行中と落ちた後を
    // 区別できない** — `tool:` 行はツールを呼んだ周にしか出ないので、
    // LLM の応答を待っている間はログが止まって見える（2026-07-31 に実際に
    // 詰まった。ツール 4 周目のあと 2 分無音で、生死が判定できなかった）。
    note!(
        "turn start: agent={agent_id} hop={} from={} chars={}",
        incoming.hop,
        endpoint_log_label(&incoming.from),
        incoming.content.chars().count(),
    );
    // 承認待ちの印を外す（Spec 72 D5 (a)）。**`run_turn` の入口ではなくここ** — 段 1〜2 の
    // `?` で抜けた経路を通らず、`Failed` と印が同時に立つ。続行の配送でも人の新しい依頼でも
    // 予定の発火でも同じ 1 箇所。立っていなければイベントは出ない。
    // 外すのは**このターンの会話の印だけ**（Spec 75 凍結 5）— 別の会話のターンが始まっても、
    // 止まった会話の「続けさせる」は残す。
    shared.set_approval_stopped(agent_id, &session, false);
    // 1. 定義とテンプレートを取り出す。ロックはここで手放し、LLM 呼び出しは持たずに行う。
    let (spec, template) = {
        let world = shared.world.read().await;
        let record = world.agent(agent_id)?;
        let template = world.template(&record.spec.model_template_id)?.clone();
        (record.spec.clone(), template)
    };

    // 2. システムプロンプトを組む。安定部分の長さも同時に得る（キャッシュ境界）。
    //    接地の有無はテンプレート由来（エージェント個別の設定ではない）。
    //    フラグではなく grounding_active() を見る — 互換経路のまま真になっている
    //    設定（world.json の直接編集で作れる）に「検索できます」と教えないため。
    //
    //    顔ぶれ（Spec 06 P1.5）はここで組む。順序はツール提示順（=
    //    connected_agents の保存順）と同一 — 顔ぶれだけ別の整列規則を持つと、
    //    同じ相手の並びが transfer_to_* と食い違い、モデルに二重管理を強いる。
    //    形式は agent_id（表示名）: 状態。id はモデルの宛先語彙（ツール名）で、
    //    無いと表示名 → id の対応をツール説明から二段引きすることになる。
    let roster: Option<String> = {
        let world = shared.world.read().await;
        // 顔ぶれの本文もモデルへ届く面（Spec 35 P3）。組み立て時の現在言語で書く。
        // 英語の腕は ASCII の括弧 — 全角の `（）［］` は英語の文中で浮く。
        let language = world.language().unwrap_or(crate::world::Language::Ja);
        let entries: Vec<String> = spec
            .connected_agents
            .iter()
            // 判断役は顔ぶれに載せない（Spec 62 — 会話の相手ではない。ツールの説明文が名乗る）。
            .filter(|id| world.judge(id).is_none())
            .map(|id| {
                world
                    .agent(id)
                    .map(|record| {
                        // 役職（Spec 14）。**名前だけ**を出す — 説明はプロンプトに
                        // 入れない（role_contract 凍結 6。顔ぶれは毎ターン・全員ぶんを
                        // 素の値段で払うので、名前 3〜5 トークンに対し説明 50〜200 は
                        // 以後の全ターンに乗る固定費になる）。
                        //
                        // **引けなければ `[...]` ごと省く**（凍結 5）。`[不明]` とは
                        // 書かない — 存在しない役は判断材料にならず、毎ターンぶんの
                        // トークンを払うだけになる。バッジ側（カード・地図）と
                        // 同じ規則で、3 箇所の扱いを揃えてある。
                        match language {
                            crate::world::Language::Ja => {
                                let role = world
                                    .role_label(record.spec.role_id.as_ref())
                                    .map(|name| format!("［{name}］"))
                                    .unwrap_or_default();
                                format!(
                                    "{id}（{}）{role}: {}",
                                    record.spec.name,
                                    record.status.label()
                                )
                            }
                            crate::world::Language::En => {
                                let role = world
                                    .role_label(record.spec.role_id.as_ref())
                                    .map(|name| format!(" [{name}]"))
                                    .unwrap_or_default();
                                format!(
                                    "{id} ({}){role}: {}",
                                    record.spec.name,
                                    record.status.label_en()
                                )
                            }
                        }
                    })
                    // 接続先が消えていても行は成立させる（ID と不明で示す）。
                    .unwrap_or_else(|_| match language {
                        crate::world::Language::Ja => format!("{id}: 不明"),
                        crate::world::Language::En => format!("{id}: unknown"),
                    })
            })
            .collect();
        (!entries.is_empty()).then(|| entries.join(" / "))
    };
    // モデルへ届く面の言語（Spec 35）。初回に確定して再判定しないので、
    // ターンごとに読み直しても村の中では一定（切り替えた直後の 1 回だけ変わる）。
    let language = shared
        .world
        .read()
        .await
        .language()
        .unwrap_or(crate::world::Language::Ja);
    let (system_prompt, stable_len) = shared
        .store
        .compose_system_prompt(&spec, template.grounding_active(), roster.as_deref(), language)
        .await?;

    // 3. 転送先ごとのツールを組む。
    //    OpenAI Agents SDK は handoff を「宛先 1 つにつきツール 1 本」で表現し、
    //    `transfer_to_<agent>` という名前を使う。単一ツール + 宛先パラメータより、
    //    名前で選ばせるほうがモデルの学習分布に近い。
    //    宛先は ID だけでなく**表示名**も添えて渡す。会話は表示名で流れるので、
    //    名前と ID を結ぶ情報がプロンプトに無いと、モデルは誰に渡すか推測になる。
    let targets: Vec<(AgentId, String)> = {
        let world = shared.world.read().await;
        spec.connected_agents
            .iter()
            // **判断役は振り分ける**（Spec 62 D7）。ここへ流すと判断役に ask_* / transfer_to_* が
            // 生え、接続 2 体以上に数えられて plan が生え、plan の宛先にも混ざる。
            .filter(|id| world.judge(id).is_none())
            .map(|id| {
                let display = world
                    .agent(id)
                    .map(|record| record.spec.name.clone())
                    // 接続先が消えていても転送経路自体は壊さない。ID で示す。
                    .unwrap_or_else(|_| id.to_string());
                (id.clone(), display)
            })
            .collect()
    };
    let judges = super::judging::judge_entries(shared, &spec.connected_agents).await;
    // `allow_plan` は**このターンを走らせている個体**の設定（Spec 81）。接続先の設定は読まない。
    let handoffs = HandoffTools::build(&targets, spec.allow_plan).with_judges(judges);
    // **委譲（`ask` / `plan`）で呼ばれたターンか。** 真なら答えを待っている
    // 相手が居る（`reply_to` はその戻り口）。
    let awaiting_reply = reply_to.is_some();
    // 委譲（`ask_*`）と並列委譲（`plan`）を出す条件。**転送とは分ける。**
    let use_handoff_tools = template.use_tools && !handoffs.is_empty();
    // **転送（`transfer_to_*`）を提示するか。** 落ちる理由は 2 つある。
    //
    // 1. **個体の設定**（`allow_handoff`。既定は真）。分ける理由は 2 つの道具の
    //    **答えの行き先が逆**だから — 委譲は依頼主へ戻り、転送は利用者へ流れる。
    //    進行役が意図と違うほうを選ぶとオーケストレーションが成立しない。
    // 2. **委譲で呼ばれたターンでは、設定に関わらず提示しない。** 答えを待って
    //    いる口があるのに転送すると、その口には「答えは戻りません」の定型文が
    //    返り、中身は**別の因果**として宛先の受信箱へ積まれる。**1 つの依頼が
    //    2 本に分裂する。** 実機では依頼主自身へ転送された回があり
    //    （`handoff: agent=agent_3 to=agent`）、依頼主は空を読んで「答えが
    //    無かった」と報告し、その報告が済んだ 3 分後に同じ答えが新しい依頼と
    //    して届いて余分に 2 ターン走った。**モデルの意図は正しく、道具だけが
    //    違う** — 説明文では防げないので、選べなくする（#84 の一般化）。
    //
    // **`ask` と `plan` はどちらの理由でも落ちない** — 消すのは転送だけ。
    // 委譲で呼ばれた個体が、さらに別の個体へ `ask` して答えを束ねる経路は
    // 残る（囲いは `max_hops` とトークン天井が同じ因果に載っていること）。
    let gates = HandoffGates {
        use_handoff_tools,
        awaiting_reply,
        offer_transfer: use_handoff_tools && spec.allow_handoff && !awaiting_reply,
        auto_approve_plans,
    };
    // 4. プロンプトを組む。組み立ての中身は build_prompt が持つ。
    let prompt = build_prompt(
        shared,
        agent_id,
        &spec,
        &incoming,
        system_prompt,
        stable_len,
        roster.is_some(),
        &handoffs,
        gates,
        &session,
        &cause,
    )
    .await;

    // 5. ツールを提示する。組み立ての中身は present_tools が持つ。
    let tools = present_tools(shared, agent_id, &spec, &template, &handoffs, gates).await;
    // 6-7. 実行ループと統計。ここで打ち切り・予算切れなら後始末まで済んでいる。
    let Some(product) = run_turn(
        shared,
        agent_id,
        turn,
        &incoming,
        &mut reply_to,
        &budget,
        last_call_milli,
        &participants,
        &waiting,
        &spec,
        &template,
        &handoffs,
        gates,
        prompt,
        tools,
        stable_len,
        &session,
        cause.clone(),
    )
    .await?
    else {
        return Ok(());
    };

    // 8. 記録と転送。
    dispatch_outcome(
        shared,
        agent_id,
        &incoming,
        reply_to,
        product,
        budget,
        participants,
        waiting,
        auto_approve_plans,
        session,
        &cause,
    )
    .await
}



/// モデルへ渡すツール一式（段 5）。
///
/// **`specs` と `executable` は別物**。前者は提示集合（転送・委譲・`plan`・
/// `room_log` を含む）、後者は registry と個別 MCP で**実際に走らせられる**もの。
/// 合成側（`ask_*` / `plan` / `room_log`）は `executable` に居ないので、
/// 実行可否を `executable` だけで判定すると呼び出しが素通りして
/// **モデルが呼んだのに何も起きない**（エラーにならないので気づけない）。
/// 2 つを同じ型で返すのは、その差を読む側の目に入れるため。
struct PresentedTools {
    /// モデルへ提示する全部。
    specs: Vec<ToolSpec>,
    /// registry + 個別 MCP で実行できるもの（実行可否の判定に使う）。
    executable: Vec<ToolSpec>,
    /// ツールを送るか。空の提示集合とツール非対応モデルで偽。
    use_tools: bool,
}

/// ツールを提示する（段 5）。
///
/// **切り出したのは、ここが「何を選べるか」だけを決める段だから** —
/// 実行もしなければ応答も見ない。提示は個体別に解決する（`spec_for`）ので、
/// 名前の集合では書けない除外（`run` の許可リストが空、`rag` の宣言が空）が
/// ここに入る。
async fn present_tools(
    shared: &Arc<Shared>,
    agent_id: &AgentId,
    spec: &AgentSpec,
    template: &ModelTemplate,
    handoffs: &HandoffTools,
    gates: HandoffGates,
) -> PresentedTools {
    let HandoffGates {
        use_handoff_tools,
        offer_transfer,
        ..
    } = gates;
    // 5. ツールを提示する。転送用と実行用を 1 つの集合としてモデルへ渡す。
    //    モデルから見れば「次に何をするか」の選択肢はどちらも同じ粒度で、
    //    転送だけ別扱いにする理由が無い。区別するのはこちら側の役目。
    //    同梱ツールはエージェント個別の提示制御（enabled_tools + 作業フォルダ
    //    連動の自動除外）を通す — 使わないツールのスキーマは毎ターンの
    //    固定費になる（トークン節約は最重要課題）。
    // モデルへ届く文言の言語（Spec 35）。合成ツール・room_log・同梱ツールの
    // 提示がすべてこの 1 つの値を使う — ばらばらに読むと、切り替えの瞬間に
    // 半分だけ英語のプロンプトが組める。
    // 名前の表（Spec 55）も同じ読みロックの中で取る。見るのは `blackboard` だけ。
    let (language, agent_names) = {
        let world = shared.world.read().await;
        (
            world.language().unwrap_or(crate::world::Language::Ja),
            world.agent_names(),
        )
    };
    let mut specs = if use_handoff_tools {
        // 転送は `offer_transfer` のときだけ。委譲と `plan` は常に載る。
        let mut both = if offer_transfer {
            handoffs.specs(language)
        } else {
            Vec::new()
        };
        both.extend(handoffs.ask_specs(language));
        // 並列委譲は接続先 2 体以上のときだけ載る（Spec 04）。
        // 1 体しか繋がっていないエージェントには使えない選択肢なので、
        // そのスキーマを毎ターンの固定費として払わせない。
        both.extend(handoffs.plan_specs(language));
        both
    } else {
        Vec::new()
    };
    // 判断役（Spec 62）。**サーヴァントの接続が 0 でも出す**（判断役にだけ繋いだ個体）ので
    // `use_handoff_tools` ではなくモデルがツールを扱えるかで決める。
    if template.use_tools {
        specs.extend(handoffs.judge_specs(language));
    }
    // 広場ログの全文読み（Spec 22 — `room_log_pull` 契約）。提示は
    // hears_room_log ただ 1 点で決まる — 抜粋が届かない個体は ID を知る経路が
    // 無い。ログが空かどうかでは揺らさない（提示は静的・状態は動的）。
    // enabledTools の対象外（`ask_*` / `rag` と同じ側）。
    if spec.hears_room_log {
        specs.push(room_log_tool_spec(language));
    }
    // 提示は**個体別に解決する**。`spec_for` を持つツール（Spec 15 の `run`）は、
    // その個体から実行できる登録だけを列挙し、1 件も無ければ自分を落とす。
    // 名前の集合（`WORK_DIR_TOOL_NAMES`）では書けない除外がここに入る。
    let presentation_ctx = ToolContext {
        agent_id: agent_id.clone(),
        work_dir: spec.work_dir.clone().map(std::path::PathBuf::from),
        cancel: None,
        // 宣言フォルダ（Spec 18）。`rag` の spec_for が 2 段ゲートの 2 段目
        // （空または全滅なら提示しない）をここから判定する。
        rag_roots: spec.rag_sources.iter().map(std::path::PathBuf::from).collect(),
        // 選んだ検査済みのスキル（Spec 83）。`skill` の spec_for が空なら出さない。
        skill_dirs: shared.store.usable_skill_dirs(&spec.skills).await,
        agent_names,
        uses_blackboard: spec.uses_blackboard,
        language,
        // コマンド承認モード（Spec 61）。`run` の説明文がモードで変わるので、
        // 提示と実行が同じ値を読む（切り替えた周から両方が揃って変わる）。
        run_approval: shared.run_approval(),
        // 判断役のファイルの囲い（Spec 62）。
        judges_dir: Some(shared.store.judges_dir()),
        // 提示では読まない（`image` の提示は設定が効いているかだけで決まる。Spec 76 D2）。
        turn_images: None,
        // 目標の提案（Spec 93）。出す先の画面が無い起動では、許した個体にも出さない。
        allow_goal_suggestions: spec.allow_goal_suggestions && shared.config.offer_goal_suggestions,
        turn_origin: None,
    };
    let shared_specs: Vec<ToolSpec> = shared
        .tools
        .read()
        .await
        .specs_for(&presentation_ctx)
        .await
        .into_iter()
        .filter(|tool| is_bundled_tool_presented(&tool.name, spec))
        .collect();
    // エージェント別 MCP のツールを重ねる（ツール収集の最終形）。
    // 同名は個別が勝つ — 共通と同じサーバーを自分専用の接続先で
    // 置き換える正当な手段（上書き可能な加算）。
    let personal_specs: Vec<ToolSpec> = {
        let map = shared.agent_mcp.read().await;
        map.get(agent_id)
            .map(|state| {
                state
                    .manager
                    .tools()
                    .iter()
                    .map(|tool| tool.spec(presentation_ctx.language))
                    .collect()
            })
            .unwrap_or_default()
    };
    // 落とした段落へ戻る道（Spec 59 D7）。**提示は「圧縮が ON で、その個体の
    // 提示集合に `prunable` なツールが 1 本以上あるとき」だけ = 静的。**
    // チェックを切り替えた 1 回だけ入力キャッシュが書き直しになる。
    //
    // 個別 MCP は全部 [`crate::mcp::McpTool`] = `prunable` なので、1 本でもあれば真。
    // 共有 registry は実体を引いて数える（名前の表を作らない）。
    let offers_omitted = shared.paragraph_scorer.read().await.is_some() && {
        !personal_specs.is_empty() || {
            let tools = shared.tools.read().await;
            shared_specs
                .iter()
                .any(|s| tools.get(&s.name).is_some_and(|t| t.prunable()))
        }
    };
    let executable = merge_tool_specs(shared_specs, personal_specs);
    specs.extend(executable.iter().cloned());
    if offers_omitted {
        specs.push(omitted_tool_spec(language));
    }
    let use_tools = !specs.is_empty() && template.use_tools;
    PresentedTools {
        specs,
        executable,
        use_tools,
    }
}


/// ターンを走らせる（段 6-7）。**ここが `handle_message` の核**。
///
/// 戻り値の `None` は「打ち切り・予算切れで、後始末まで済んでいる」。
/// 出口 3 点セット（会話ログ・履歴・依頼主への `Reply`）はその中で完了して
/// いるので、呼び出し側は `Ok(())` で降りるだけでよい。
///
/// 返す [`TurnProduct`] は**そのまま段 8 の入力**。中で溜める 4 つ
/// （outcome / tokens / grounding / reasoning_summary）は 1 ターンぶんの寿命で、
/// 周ごとに上書きすると先に起きた接地や要約が消える。
///
/// # 飛行中台帳（#103）
///
/// この関数は**台帳 [`TurnSpend`] の所有者**で、実行ループは [`run_turn_inner`] に
/// 居る。分けたのは `?` のため — 内側が `Err` で抜けても台帳はここに残るので、
/// **失敗したターンの払いを成功と同じ 3 箇所（カードの累計・`turn:` 行・予算）へ
/// 入れられる**。以前は 4 つの出口のうち `Err` だけが清算されず、
/// 課金だけが増えて村のどの数字にも出なかった。
///
/// バックエンドの解決もここで済ませる。内側より前に失敗したら（設定不備）
/// LLM は 1 度も呼ばれておらず払いは無いので、台帳を作らずに `Err` を返す —
/// **使用量の行が出るのは実行ループへ入ったターンだけ**。
#[allow(clippy::too_many_arguments)]
async fn run_turn(
    shared: &Arc<Shared>,
    agent_id: &AgentId,
    turn: &TurnHandle,
    incoming: &AgentMessage,
    reply_to: &mut Option<tokio::sync::oneshot::Sender<Reply>>,
    budget: &Option<Arc<crate::budget::BudgetPool>>,
    last_call_milli: &Arc<std::sync::atomic::AtomicU64>,
    participants: &Option<Participants>,
    waiting: &[AgentId],
    spec: &AgentSpec,
    template: &ModelTemplate,
    handoffs: &HandoffTools,
    gates: HandoffGates,
    prompt: TurnPrompt,
    tools: PresentedTools,
    stable_len: usize,
    // この因果の会話（Spec 75）。`TurnContext` が持ち、清算・出口・配送が読む。
    session: &super::SessionRef,
    // 図の因果（Spec 80）。`TurnContext` が持ち、清算と子の由来が読む。
    cause: crate::causal::Cause,
) -> CoreResult<Option<TurnProduct>> {
    let backend = shared.backend_for(template).await?;
    let ctx = TurnContext::begin(
        template,
        backend.as_ref(),
        session.clone(),
        incoming,
        cause,
        budget.as_ref().and_then(|pool| pool.goal_id().map(str::to_owned)),
    );
    let mut spend = TurnSpend {
        hop: incoming.hop,
        ..TurnSpend::default()
    };
    let result = run_turn_inner(
        shared,
        agent_id,
        turn,
        incoming,
        reply_to,
        budget,
        last_call_milli,
        participants,
        waiting,
        spec,
        template,
        handoffs,
        gates,
        prompt,
        tools,
        stable_len,
        &backend,
        &ctx,
        &mut spend,
    )
    .await;
    if let Err(err) = &result {
        settle_failed_turn(shared, agent_id, &ctx, &spend, err).await;
    }
    result
}

/// 失敗したターンの清算（4 つ目の出口 — `failures.md` #103）。
///
/// 成功の出口が段 7 でやること（カードの累計 + `turn:` 行 + `Record::Turn`）を、
/// `Err` に対してもする — 実体は [`settle_turn`] で、ここは `stop=failed:{CODE}` を
/// 組むだけ。**予算は既に清算済み** — 各呼び出しの予約は内側の呼び出し地点で
/// commit（払ったと分かる失敗も含む）か Drop（払いが分からない失敗 = 全額返金）
/// されており、ここで二度触ると二重計上になる。
///
/// 履歴への注記（`record_failed_turn`）と `turn failed:` 行はこれまでどおり
/// `agent_loop` が書く。`waves` は失敗経路では数えていないので 0
/// （波を撒いた後に落ちたターンでも 0 — 波の記録は `plan wave:` の行が別に持つ）。
/// `rounds` の分母は失敗経路では読めないので `None` = `-`。
async fn settle_failed_turn(
    shared: &Arc<Shared>,
    agent_id: &AgentId,
    ctx: &TurnContext,
    spend: &TurnSpend,
    err: &CoreError,
) {
    let stop = TurnStop::Failed {
        code: crate::error::ErrorPayload::from(err).code,
    };
    settle_turn(shared, agent_id, ctx, spend, 0, stop, None).await;
}

/// 実行ループの本体（[`run_turn`] の内側）。台帳 `spend` は外側が持ち、
/// ここは加算するだけ。**`?` で抜けてよい** — 抜けた後の清算は外側の仕事。
#[allow(clippy::too_many_arguments)]
async fn run_turn_inner(
    shared: &Arc<Shared>,
    agent_id: &AgentId,
    turn: &TurnHandle,
    incoming: &AgentMessage,
    // **`&mut` で受けるのは、早期終了の 2 経路だけが消費するから。**
    // 通常終了では段 8 が使うので、ここで所有を奪うと戻せない。
    reply_to: &mut Option<tokio::sync::oneshot::Sender<Reply>>,
    budget: &Option<Arc<crate::budget::BudgetPool>>,
    // 予約の見積もり源（Spec 38 D1(b)）。所有者は `agent_loop`。
    last_call_milli: &Arc<std::sync::atomic::AtomicU64>,
    participants: &Option<Participants>,
    waiting: &[AgentId],
    spec: &AgentSpec,
    template: &ModelTemplate,
    handoffs: &HandoffTools,
    gates: HandoffGates,
    prompt: TurnPrompt,
    tools: PresentedTools,
    stable_len: usize,
    backend: &Arc<dyn crate::llm::LlmBackend>,
    ctx: &TurnContext,
    spend: &mut TurnSpend,
) -> CoreResult<Option<TurnProduct>> {
    let HandoffGates {
        use_handoff_tools,
        offer_transfer,
        awaiting_reply,
        auto_approve_plans,
    } = gates;
    let TurnPrompt {
        // 実行ループが周ごとに呼び出しと結果を積む（#29 — 対で積まないと 400）。
        mut messages,
        // 周の途中で取り込んだ利用者の発話を末尾へ足す（Spec 84 凍結 8）。出口はどれもこの文字列を積む。
        mut sent_user_turn,
        system_digest,
        history_depth,
        user_images,
    } = prompt;
    // そのターンの画像の台帳（Spec 76 D3 / D6）。**寿命はターン**で、`pruned_raws` と同じく
    // ここのローカルに置き、呼び出しへは `ToolContext` で渡す。生成した写しはターンの終わりに
    // 取り出して返事の発話に付ける（`TurnProduct::generated_images`）。
    let turn_images = Arc::new(crate::tools::image::TurnImages::new(user_images));
    // このターンの由来（Spec 93）。`suggest_goal` が、利用者が答えを待っているターンかを見る。
    let turn_origin = Arc::new(crate::tool::TurnOrigin {
        root: ctx.cause.root.clone(),
        via: ctx.cause.via,
        session_id: ctx.session.id().map(str::to_owned),
        suggest_calls: std::sync::atomic::AtomicU32::new(0),
    });
    let PresentedTools {
        specs,
        executable,
        use_tools,
    } = tools;
    // 6. 実行ループ。
    //    規則は OpenAI Agents SDK と同じ:
    //    ツールを呼んだら実行して結果を積み、もう一度呼ぶ。
    //    ツールを呼ばないテキスト出力が出たら、それが最終出力。
    //
    // 消費量は台帳 `spend` に積む（`TurnSpend::absorb`）。キャッシュ読み取り分と
    // 入力ぶんを合計と別に持つのは、合計だけ見ていると、キャッシュが一度も
    // 効いていない状態と完全に効いている状態が同じ数字に見えるため
    // (実際、実機で 5 体全員が無キャッシュのまま数日走っていた。failures.md #33)。
    // キャッシュ率の分母は合計ではなく入力。思考ぶんは `tokens` の内数（Spec 32 D2）。
    //
    // 最後の LLM 応答が使った出力トークン。**空本文の診断に使う。**
    //
    // 本文もツール呼び出しも無いのに出力トークンだけがある場合、モデルは
    // **本文以外のブロック**（拡張思考など）だけを返している。実機で 2 回
    // 続けて起き、「本文が返りませんでした」としか出せなかった（2026-08-06）。
    let mut last_completion = 0u64;
    // 最後の LLM 応答の終了理由。**空本文の診断に使う**（提供元が判定で止めたなら、
    // そう書く。2026-11-16 の実機 — Gemini が添付の画像で何も返さなかった）。
    let mut last_finish = crate::llm::Finish::Other;
    // 接地の来歴は 1 周ぶんではなく**ターンぶん**で持つ。検索した周と
    // 関数を呼んだ周は別なので、周ごとに上書きすると先に起きた接地が消える。
    let mut grounding = crate::llm::Grounding::default();
    // 思考の要約も**ターンぶん**で持つ（Spec 33）。周ごとに要約が返るので、
    // 上書きすると最後の周ぶんしか残らない。接地と同じ理由・同じ寿命だが、
    // **畳み方は違う** — 接地は URL と検索語で重複を潰すが、要約は周ごとに
    // 別の文章なので**そのまま並べる**（同じ文が 2 度出るなら、それは
    // モデルが 2 周とも同じことを考えた事実）。
    let mut reasoning_summary: Vec<String> = Vec::new();
    let mut outcome = Outcome::Finish {
        content: String::new(),
    };

    // ツール実行の上限。エージェント個別の指定があれば優先する
    // （コーディング用エージェントは調査のツール往復が多く、既定では足りない）。
    let max_tool_iterations = spec
        .max_tool_iterations
        .unwrap_or(shared.config.max_tool_iterations)
        .max(1);
    let mut tool_limit_hit = false;
    // 同一失敗の検出（failures.md #41 の処方 1）。ターン内でだけ数える —
    // ターンを跨ぐ繰り返しは別の問題（依頼が同じなら同じ失敗をもう一度たどるのは
    // 正しい）で、ここで縛るとやり直しの依頼まで殺す。
    let mut repeat_guard = RepeatGuard::default();
    // 繰り返しで打ち切ったツール名。まとめ呼び出しと最終文言の分岐に使う。
    let mut repeat_stop: Option<String> = None;
    // 観測用（Spec 04 Notes 2 のトリガー判定の実測材料）。
    // `spend.rounds` は上限の較正（12 で足りているか）、plan_wave は波の因果の追跡。
    let mut plan_wave: u32 = 0;
    // 圧縮した呼び出しの生本文（Spec 59 D7 / `tool_prune_contract`）。
    //
    // **寿命はターンなので、ここ（`run_turn_inner` のローカル）に置く。**
    // `CallRunner` は周回ごとのブロックで作り直されて Drop されるので、あちらの
    // フィールドにすると「圧縮は Round 1・`omitted` の呼び出しは Round 2」という
    // 本来の使い方で必ず `not_found` になる（rev1 の骨格の誤り）。
    // `repeat_guard` / `plan_wave` と同じく `&mut` で渡す。
    let mut pruned_raws: Vec<PrunedRaw> = Vec::new();
    // 直前の周の応答が、保留された検索を持っていたか（Spec 84 凍結 5）。真の境目では作業中の発話を取り込まない。
    let mut search_pending = false;
    // ツール結果の画像（Spec 70）の、ターンの層の持ち物。村の言語（足す文を書く）と、
    // このモデルが画像を受けなかったか（D5）。
    let mut tool_images = ToolImageState {
        language: shared
            .world
            .read()
            .await
            .language()
            .unwrap_or(crate::world::Language::Ja),
        rejected: false,
    };

    for iteration in 0..max_tool_iterations {
        // 割り込みの検査点（Spec 10 — 契約の不変条件 1）。周回境界 =
        // 次の LLM 呼び出しを組み立てる前。ここなら呼び出しと結果の対（#29）が
        // 必ず揃っており、送信と保存の一致（#45）も壊れない。
        //
        // **飛行中の LLM 呼び出しは、ここまで待たずに切る**（Spec 91・`hard_stop`。下の `Err` の腕が
        // `CutInFlight` を受けて同じ出口へ落とす）。この検査点に来るのは、呼び出しが返った後・同梱ツールが
        // 走り終えた後に token を見る場合（`cut=boundary`）。Spec 10 の rev1 は「完走させて検知の遅さを
        // 測る」だった — 測った結果（中央値 5 秒・最大 195 秒）が Spec 91 の起点。
        if turn.token.is_cancelled() {
            return finish_interrupted(
                shared,
                agent_id,
                reply_to.take(),
                turn,
                ctx,
                &sent_user_turn,
                *spend,
                plan_wave,
                Cut::Boundary,
            )
            .await.map(|()| None);
        }

        // 予算の予約（Spec 11 / Spec 38 P2）。cancel の**後**に見る — 同時成立の
        // 分類は優先順位 cancel > budget_exhausted（token_budget.precedence）。
        //
        // **load 観測ではなく CAS 予約**。観測だけで通すと、波の全タスクが
        // 同じプールを見て残額 1 でも N 体が同時に通り、超過が人数倍になる
        // （#105 / specs/tla/BudgetOvershootBound で反証済み）。予約は
        // 見積もりぶんを先に引くので、境界では通る本数そのものが絞られる。
        //
        // **予約に失敗した = 尽きた扱い**。実費はまだ残っていても
        // 「次の 1 呼び出しぶんを確保できない」ので新しい呼び出しを始めない
        // （過大予約による早止まりは仕様 — Spec 38 D1(b)）。
        let reservation = match &budget {
            Some(pool) => {
                let estimate = crate::budget::reserve_estimate_milli(
                    last_call_milli.load(std::sync::atomic::Ordering::Relaxed),
                    pool.ceiling_milli(),
                );
                match pool.try_reserve(estimate) {
                    Some(guard) => Some(guard),
                    None => {
                        // 打ち切りの理由を分ける（Spec 38 P4）。「尽きた」と
                        // 「次の 1 呼び出しぶんを確保できない」は利用者から
                        // 見て別の事態で、System 行の文言だけでは残額が読めない。
                        // **打ち切った周にしか出ない** — 通常運転では 1 行も増えない。
                        let stop = budget_stop_reason(pool, agent_id, estimate);
                        return finish_budget_exhausted(
                            shared,
                            agent_id,
                            reply_to.take(),
                            pool,
                            ctx,
                            &sent_user_turn,
                            *spend,
                            plan_wave,
                            stop,
                        )
                        .await.map(|()| None);
                    }
                }
            }
            None => None,
        };

        // 作業中に届いた利用者の発話を取り込む（Spec 84・`steering_contract` 凍結 4）。
        //
        // **置き場は周の頭で、打ち切りと予算の予約の後** — ここまで来た周は必ず LLM を呼ぶので、
        // 取り込んだ発話は必ず次の要求に入る（予算で止まる周は取り込まず、発話は次のターンになる）。
        // 足すのは `messages` の末尾だけで、それより前は前の周の要求と同じ並び（前方一致を崩さない）。
        // 封筒は最初の発話と同じ 1 実装（`attribute_sender`）。コアが書く前置きの文は足さない。
        if let Some(slot) = &turn.steer
            && !search_pending
        {
            let arrived = slot.take();
            if !arrived.is_empty() {
                let mut chars = 0usize;
                let mut ids = Vec::with_capacity(arrived.len());
                for note in &arrived {
                    let attributed = attribute_sender(shared, note).await;
                    chars += note.content.chars().count();
                    super::steer::append_note(&mut sent_user_turn, &attributed);
                    slot.note_taken(&attributed);
                    messages.push(ChatMessage::user(attributed).in_mid_turn());
                    ids.push(note.id.clone());
                }
                // 本文は書かない（字数だけ）。作業中に発話を送らないターンでは 1 行も出ない。
                note!(
                    "steer: agent={agent_id} round={} count={} chars={chars} session={}",
                    iteration + 1,
                    ids.len(),
                    ctx.session.label(),
                );
                ctx.steered
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .extend(ids.iter().cloned());
                shared.emit(CoreEvent::MessageSteered {
                    agent_id: agent_id.clone(),
                    session_id: ctx.session.label().to_owned(),
                    message_ids: ids,
                    round: iteration + 1,
                });
            }
        }

        let build = |messages: &[ChatMessage]| ChatRequest {
            model: template.model.clone(),
            messages: messages.to_vec(),
            tools: if use_tools { specs.clone() } else { Vec::new() },
            tool_choice: if use_tools {
                crate::llm::ToolChoice::Auto
            } else {
                crate::llm::ToolChoice::None
            },
            temperature: template.temperature,
            max_tokens: template.max_output_tokens,
            effort: template.effort,
            cacheable_prefix_len: stable_len,
        };

        // token は往復も再試行の待ちも切る（Spec 91・`hard_stop` 1。Spec 52 D4 は待ちだけだった）。
        // 往復で切れたら `CutInFlight` が返り、下の `Err` の腕が入力を見積もって清算する。
        //
        // ツール結果の画像を含む要求が 400 なら、画像を外して 1 回だけ送り直す（Spec 70 D5）。
        let mut response = match chat_with_tool_image_fallback(
            backend,
            &mut messages,
            build,
            &turn.token,
            &mut tool_images,
            agent_id,
            &template.model,
        )
        .await
        {
            Ok(response) => response,
            Err(err) => {
                // **払ったと分かる失敗は、成功と同じ台帳・同じ財布で清算してから抜ける**
                // （`failures.md` #103）。以前はここが `?` で、`Err` に化けた瞬間に
                // usage ごと捨てられ、予約は guard の Drop で**全額返金**されていた —
                // 課金は起きているのに予算が減らず、上限を小さくした個体が失敗し
                // 続けると予算が減らないまま課金だけが増えた。
                //
                // 払いが分からない失敗（400 / DNS / タイムアウト）は `usage()` が
                // `None` なので、これまでどおり Drop の全額返金へ落ちる — ここで
                // 見積もりを捏造して引くと、払っていない 400 の連発が予算を食う。
                // 打ち切りが効いた場所（Spec 91・`hard_stop` 3）。型から決める。
                let cut = Cut::of(&err);
                if let Some(usage) = err.usage() {
                    spend.rounds += 1;
                    spend.absorb(usage);
                    if let Some(guard) = reservation {
                        let actual = crate::budget::effective_milli(usage);
                        last_call_milli.store(actual, std::sync::atomic::Ordering::Relaxed);
                        guard.commit(actual);
                    }
                } else if cut == Cut::Llm {
                    // **往復の最中に落とした呼び出しは、入力を見積もって清算する**（`hard_stop` 6）。
                    // 送った要求は接続先が処理している（P0 の実測 — 5 ワイヤで入力がキャッシュに載っていた）ので、
                    // Drop の全額返金へ落とすと「払ったのにどこにも出ない」（#103 の形）になる。
                    // 待ちで切れた（`Cut::Wait`）ときは見積もらない — 送り直していない。
                    spend.rounds += 1;
                    settle_cut_call(
                        spend,
                        reservation,
                        &messages,
                        if use_tools { &specs } else { &[] },
                    );
                }
                // **打ち切りは失敗より先**（`token_budget.precedence`: cancel が最優先）。
                // Spec 52 D4 で再試行の待ちが token で切れるようになり、切れた
                // `chat_cancellable` は**いま受けた失敗（429 等）をそのまま返す**。
                // ここで先に `Err` として抜けると、人が停止を押したターンが
                // `stop=failed:LLM_API` + 「API エラー」の System 行で終わる
                // （Spec 52 P4 の実機 2026-09-08 01:21:13 — 待ちは 2 ms で切れたのに
                // 分類が失敗だった）。周回境界の検査（上の `is_cancelled`）は `Ok` の
                // 経路しか通らないので、`Err` の腕にも同じ 1 行が要る。払いの清算は
                // 上で済ませてから落とす（打ち切りでも払った分は台帳に残す）。
                if turn.token.is_cancelled() {
                    return finish_interrupted(
                        shared,
                        agent_id,
                        reply_to.take(),
                        turn,
                        ctx,
                        &sent_user_turn,
                        *spend,
                        plan_wave,
                        cut,
                    )
                    .await
                    .map(|()| None);
                }
                return Err(err.into());
            }
        };
        // 保留された検索を持つ応答の直後は、利用者の発話を挟めない（Spec 84 凍結 5）。写しを読むのは adapter。
        search_pending = response
            .replay
            .as_ref()
            .is_some_and(crate::llm::anthropic::replay_has_pending_search);
        spend.rounds += 1;
        note_cache_diag(
            agent_id,
            &template.model,
            spend.rounds,
            &response.usage,
            system_digest,
            history_depth,
        );
        last_completion = response.usage.completion;
        last_finish = response.finish;
        spend.absorb(&response.usage);
        // 予約を実測で清算する（Spec 11 の consume 側 / Spec 38 P2）。usage が
        // 欠けた応答（テストバックエンド・異常応答）はバイト数で保守的に
        // 見積もる — 楽観の 0 を作らない（usage_fallback の三規程）。
        //
        // **ここへ到達しなかった経路では guard の Drop が予約を全額返す。**
        // 払ったと分かる失敗は上の `Err` 腕で先に清算しているので、Drop へ落ちるのは
        // 払いが分からない失敗だけ（#103 の残余 — `LlmError::usage` の doc）。
        if let Some(guard) = reservation {
            let settled = if response.usage.total() > 0 {
                response.usage
            } else {
                // 送ったバイト数は本文 + ツール定義（`hard_stop` 6 — 2026-12-30 までは本文だけだった）。
                let sent = crate::budget::request_utf8_len(
                    &messages,
                    if use_tools { &specs } else { &[] },
                );
                let received: usize = response.text.as_deref().map_or(0, str::len)
                    + response
                        .tool_calls
                        .iter()
                        .map(|call| call.args.to_string().len())
                        .sum::<usize>();
                crate::budget::normalized_usage(&response.usage, sent, received)
            };
            // 次の予約の見積もりは**この実測**（Spec 38 D1(b)）。書くのは
            // 清算した所だけ — 予約時に書くと、失敗して返金した呼び出しの
            // 見積もりが次へ引き継がれる。
            let actual = crate::budget::effective_milli(&settled);
            last_call_milli.store(actual, std::sync::atomic::Ordering::Relaxed);
            guard.commit(actual);
        }
        // 転送で抜ける周の接地も拾う。break の後ろに置くと、検索してから
        // 転送したターンの来歴が丸ごと落ちる。
        grounding.absorb(std::mem::take(&mut response.grounding));
        reasoning_summary.append(&mut response.reasoning_summary);

        // 転送の要求は「会話を渡す」ことなので、ここでループを抜ける。
        // 結果が返ってくる種類の操作ではない。
        // 提示していない道具の呼び出しは拾わない。**提示集合と判定集合を
        // 揃える** — ずれると「出していないのに効く」か「出したのに効かない」の
        // どちらかになる（Spec 20 で踏んだ形）。
        outcome = handoffs.decide(&response, use_handoff_tools, offer_transfer);
        if matches!(outcome, Outcome::Handoff { .. }) {
            break;
        }


        // **提示していない名前も捨てない。** 以前はここで filter して落として
        // いたため、モデルが実在しない名前を呼ぶと呼び出しはログにも
        // `tool_result` にも残らず消え、モデルは「呼んだのに何も起きない」まま
        // 本文を書いた。しかも `execute_tool` には「そのツールはありません」と
        // いう文言が既にあるのに、**捨てられた呼び出しはそこへ到達できない**
        // （到達不能な分岐だった）。結果を返せばモデルは自分で直せる。
        let calls: Vec<_> = response.tool_calls.clone();

        // サーバー側ツールのループが止まった（Anthropic の `pause_turn`。Spec 71 D4）。
        // **終了ではない** — 止まった応答を写しつきの assistant の発話として積み、
        // 利用者の発話を足さずに次の周を回すと続く（「続けて」を足すと別の発話になる）。
        // 続きの周は普通の 1 周で、上限は `max_tool_iterations`（新しい定数は無い）。
        if calls.is_empty() && response.finish == crate::llm::Finish::Paused {
            if iteration + 1 < max_tool_iterations {
                messages.push(
                    ChatMessage::assistant(response.text.clone().unwrap_or_default())
                        .with_replay(response.replay.take()),
                );
                continue;
            }
            // **最後の周で止まった応答は積まない**（D4）。まとめ呼び出しは system を足して
            // `tool_choice: none` で呼ぶので、積むと要求が assistant の発話で終わり 5 世代の
            // prefill 禁止に掛かりうる。止まった周の検索結果はまとめに入らない（払いは残る）。
            // 上限の到達として扱い、本文を空にしてまとめ呼び出しへ進める。
            outcome = Outcome::Finish {
                content: String::new(),
            };
            shared.emit(CoreEvent::ToolLimitReached {
                agent_id: agent_id.clone(),
                max_iterations: max_tool_iterations,
            });
            tool_limit_hit = true;
            break;
        }

        if calls.is_empty() {
            // ツールを呼ばなかった = 最終出力。
            //
            // ただし本文にツール呼び出しの XML が漏れているなら、それは
            // 「呼ばなかった」ではなく「呼び損ねた」— 生の XML が答えとして
            // 配信される。挙動は変えずに**気づける**ようにする（計器）。
            if let Some(text) = &response.text
                && looks_like_leaked_tool_call(text)
            {
                // **本文そのものは出さない。** 漏れた XML はモデルが書いた文章で、
                // そこには利用者が渡した秘密が入りうる — 実機で
                // `Authorization: Bearer …` を丸ごとログへ書いた（2026-08-06）。
                // 計器の目的は「漏れたか」と「どの形か」で、本文は要らない。
                note!(
                    "text tool call leaked: agent={agent_id} round={} chars={} markers={}",
                    iteration + 1,
                    text.chars().count(),
                    leaked_markers(text).join("+"),
                );
            }
            break;
        }

        // 呼び出しと結果は**対で**積む。呼び出しを残さずに結果だけ積むと、
        // プロバイダが「対応する呼び出しが無い結果」として拒否する。
        //
        // 写し（Spec 71 D3）が在れば一緒に積む — サーバー側ツールの保留（D5）と済んだ組を
        // 次の周へ受け取ったまま送り返す。写しは adapter が読み、ここでは触らない。
        messages.push(
            ChatMessage::assistant_tool_calls(
                response.text.clone().unwrap_or_default(),
                calls.clone(),
            )
            .with_replay(response.replay.take()),
        );

        // この周で実際に走った本数と、繰り返しで止めた本数。
        // **全部止めた周だけがループの打ち切り条件**（新しいことを何もしていない周）。
        let mut executed_in_round = 0usize;
        let mut blocked_in_round: Option<String> = None;
        // この周で `run` が承認待ちを返した本数（Spec 72 D2）。**`pending` の件数ではない** —
        // `note_pending` は同一 (command, args) を畳み、承認で減る。1 本でもあれば周の終わりで閉じる。
        let mut approval_pending_in_round = 0usize;

        // 1 本ぶんの処理は CallRunner へ出した。**ここに残したのは
        // `messages` と周ごとのカウンタ**で、戻り値で受ければ借用が 1 つ減る。
        {
            let mut runner = CallRunner {
                shared,
                agent_id,
                spec,
                handoffs,
                incoming,
                turn,
                budget,
                participants,
                waiting,
                session: &ctx.session,
                ctx,
                executable: &executable,
                use_handoff_tools,
                awaiting_reply,
                auto_approve_plans,
                repeat_guard: &mut repeat_guard,
                plan_wave: &mut plan_wave,
                pruned: &mut pruned_raws,
                language: tool_images.language,
                turn_images: &turn_images,
                turn_origin: &turn_origin,
            };
            for call in &calls {
                let (body, images, executed, blocked, approval_pending) =
                    match runner.on_call(call, iteration + 1).await {
                        CallOutcome::Executed {
                            body,
                            images,
                            approval_pending,
                        } => (body, images, true, None, approval_pending),
                        CallOutcome::Blocked { body, tool } => {
                            (body, Vec::new(), false, Some(tool), false)
                        }
                    };
                if executed {
                    executed_in_round += 1;
                }
                if approval_pending {
                    approval_pending_in_round += 1;
                }
                if let Some(tool) = blocked {
                    blocked_in_round.get_or_insert(tool);
                }
                let mut result = ChatMessage::tool_result(&call.id, &call.name, body);
                tool_images.attach(&mut result, images);
                messages.push(result);
            }
        }
        // 1 要求に載せるツール結果の画像は新しいものから 20 枚まで（Spec 70 D2b）。
        // 画像が積み上がるのは周を重ねたときだけなので、確かめるのは周の終わりの 1 回。
        let removed = crate::tool_image::cap_tool_images(
            &mut messages,
            crate::tool_image::TOOL_IMAGES_PER_REQUEST,
            tool_images.language,
        );
        if removed > 0 {
            note!(
                "tool image capped: agent={agent_id} round={} removed={removed} limit={}",
                iteration + 1,
                crate::tool_image::TOOL_IMAGES_PER_REQUEST,
            );
        }

        // `run` の承認待ちが出た周は、ここでターンを閉じる（Spec 72 D1 / D3）。
        //
        // 置き場は**周の終わり** — 呼び出しと結果の対が揃い（#29）、周の残りの呼び出しは
        // 走り終えている（最初の 1 本で切ると、並列に呼んだ残りが `pending` に乗らず承認が
        // 分かれる）。腕の中で cancel を先に見る（`token_budget.precedence`: cancel が最優先。
        // 今の周の終わりに cancel の検査点は無いので、ここに 1 点足す）。RepeatGuard とは
        // 構造的に同時成立しない — `Unknown` を返した `run` は `Executed` に数えるので
        // `executed_in_round >= 1`。最終周で出ても同じ腕で閉じ、上限の通知もまとめ呼び出しも
        // しない（当たったのは上限ではない。理由を 1 つに保つ）。
        // `auto_approve` / `no_approval` では `run` が旗を立てないので、この腕は通らない。
        if approval_pending_in_round > 0 {
            if turn.token.is_cancelled() {
                return finish_interrupted(
                    shared,
                    agent_id,
                    reply_to.take(),
                    turn,
                    ctx,
                    &sent_user_turn,
                    *spend,
                    plan_wave,
                    Cut::Boundary,
                )
                .await
                .map(|()| None);
            }
            note!(
                "turn cut: agent={agent_id} round={} reason=approval_pending unknown={approval_pending_in_round}",
                iteration + 1,
            );
            spend.repeat_max = repeat_guard.max_calls();
            return finish_approval_pending(
                shared,
                agent_id,
                reply_to.take(),
                ctx,
                &sent_user_turn,
                *spend,
                plan_wave,
                max_tool_iterations,
                approval_pending_in_round,
            )
            .await
            .map(|()| None);
        }

        // **この周が丸ごと空振りだったときだけ**打ち切る。1 本が重複しただけの
        // 周は続ける — 並列で呼ばれた残りは新しい仕事をしている。
        // 上限到達の通知は出さない（当たったのは上限ではない。理由を 1 つに保つ）。
        if executed_in_round == 0
            && let Some(tool) = blocked_in_round
        {
            note!(
                "turn cut: agent={agent_id} round={} reason=repeat tool={tool}",
                iteration + 1,
            );
            repeat_stop = Some(tool);
            break;
        }

        // 上限に達したら、次の周回は回さずに今ある本文で終える。
        if iteration + 1 == max_tool_iterations {
            shared.emit(CoreEvent::ToolLimitReached {
                agent_id: agent_id.clone(),
                max_iterations: max_tool_iterations,
            });
            tool_limit_hit = true;
        }
    }

    // まとめ呼び出しが失敗したときの理由。フォールバック文言に載せる（#4 の規律:
    // 退避には落ちた事実・理由・復帰条件の 3 点を出口に付ける）。
    let mut summary_error: Option<String> = None;

    // ツール上限で打ち切られてテキストが無いときは、**ツールの使用を禁じて最後に
    // 1 回だけ呼び、ここまでの結果を文章化させる**。
    //
    // 中間のツール結果はこのターンの `messages` にしか存在せず、履歴には
    // 積まれない。まとめずに捨てると、利用者が「続けて」と送るたびに
    // ゼロから調査をやり直して同じ上限に当たり、トークンだけが燃え続ける
    // （実機で 3 ターン連続 146k tok を観測）。ここで 1 回のまとめ呼び出しに
    // 変換すれば、燃えたトークンの成果がそのまま答えになる。
    //
    // 繰り返しの打ち切り（failures.md #41 の処方 1）も同じ扱いにする。理由は同じで、
    // まとめずに終えると利用者が「続けて」と送り、同じ所まで走って同じ所で止まる。
    if let Outcome::Finish { content } = &outcome
        && content.trim().is_empty()
        && (tool_limit_hit || repeat_stop.is_some())
    {
        // 打ち切りの検査点（Spec 10 / Spec 77 #15）。周の頭の検査は、最終周の LLM 呼び出し・ツール実行の
        // 最中や、全呼び出しが RepeatGuard で止まった周の最中に届いた打ち切りを見ない（ループを抜けた後に
        // 次の周が無い）。ここで見ないと、打ち切った後にまとめの 1 回を送って課金し、ターンが打ち切りでは
        // なく上限到達として閉じる。**予算の予約より前** — 優先順位は cancel > budget_exhausted。
        if turn.token.is_cancelled() {
            return finish_interrupted(
                shared,
                agent_id,
                reply_to.take(),
                turn,
                ctx,
                &sent_user_turn,
                *spend,
                plan_wave,
                Cut::Boundary,
            )
            .await.map(|()| None);
        }

        // まとめの 1 回も同じ財布から**予約**する（Spec 38 P2）。確保できな
        // ければまとめを呼ばない — 尽きたら新しい LLM 呼び出しを始めない
        // （token_budget の exhaustion。打ち切りの直後にもう 1 回課金しない、
        // という割り込みのまとめ省略と同じ判断でもある）。
        let summary_reservation = match &budget {
            Some(pool) => {
                let estimate = crate::budget::reserve_estimate_milli(
                    last_call_milli.load(std::sync::atomic::Ordering::Relaxed),
                    pool.ceiling_milli(),
                );
                match pool.try_reserve(estimate) {
                    Some(guard) => Some(guard),
                    None => {
                        // 打ち切りの理由を分ける（Spec 38 P4）。「尽きた」と
                        // 「次の 1 呼び出しぶんを確保できない」は利用者から
                        // 見て別の事態で、System 行の文言だけでは残額が読めない。
                        // **打ち切った周にしか出ない** — 通常運転では 1 行も増えない。
                        let stop = budget_stop_reason(pool, agent_id, estimate);
                        return finish_budget_exhausted(
                            shared,
                            agent_id,
                            reply_to.take(),
                            pool,
                            ctx,
                            &sent_user_turn,
                            *spend,
                            plan_wave,
                            stop,
                        )
                        .await.map(|()| None);
                    }
                }
            }
            None => None,
        };

        messages.push(ChatMessage::system(match &repeat_stop {
            Some(tool) => format!(
                "`{tool}` を同じ引数で繰り返し呼び、同じ結果が返り続けたため、\
                 ツール実行を打ち切りました。これ以上ツールは使えません。\
                 ここまでのツール結果から分かったことと、**何ができなかったのか**を\
                 最終回答としてまとめてください。同じ操作を勧める提案はしないでください。"
            ),
            None => "ツール実行の上限に達しました。これ以上ツールは使えません。\
                 ここまでのツール結果から分かったことを、最終回答としてまとめてください。\
                 調査が途中なら、どこまで分かっていて何が残っているかを書いてください。"
                .to_owned(),
        }));
        // ツールを取り上げるのは `tools` を消すことではなく `tool_choice` で縛る。
        // 履歴には直前のツール往復（tool_use / tool_result）が積まれたままなので、
        // `tools` を空にすると Anthropic が「tool ブロックを含むなら tools の定義が
        // 必須」の 400 を返し、**まとめはモデルに届く前にワイヤで死ぬ**
        // （実機で発生。failures.md #36）。定義は残し、使用だけを禁じる。
        let build = |messages: &[ChatMessage]| ChatRequest {
            model: template.model.clone(),
            messages: messages.to_vec(),
            tools: if use_tools { specs.clone() } else { Vec::new() },
            tool_choice: crate::llm::ToolChoice::None,
            temperature: template.temperature,
            max_tokens: template.max_output_tokens,
            effort: template.effort,
            cacheable_prefix_len: stable_len,
        };
        // まとめの失敗でターンごと落とさない。ただし**理由は握り潰さない** —
        // ここを `if let Ok` で書いていた間、まとめが落ちても理由はログにも
        // イベントにもフォールバック文言にも残らず、現場から診断不能だった。
        //
        // まとめの 1 回も、最後の周に返った画像を初めて運ぶ呼び出しになりうるので、
        // 周と同じ送り直しを通す（Spec 70 D5）。
        match chat_with_tool_image_fallback(
            backend,
            &mut messages,
            build,
            &turn.token,
            &mut tool_images,
            agent_id,
            &template.model,
        )
        .await
        {
            Ok(mut response) => {
                // まとめ呼び出しの周。**ここは必ず書き込みになる** —
                // tool_choice を None へ変えると履歴層のキャッシュが落ちるため
                // （failures.md #42 の bounds）。0% でも異常ではない。
                note_cache_diag(
                    agent_id,
                    &template.model,
                    spend.rounds + 1,
                    &response.usage,
                    system_digest,
                    history_depth,
                );
                last_completion = response.usage.completion;
                last_finish = response.finish;
                spend.absorb(&response.usage);
                // まとめ呼び出しも同じ財布で清算する（Spec 11 / Spec 38 P2）。
                if let Some(guard) = summary_reservation {
                    let settled = if response.usage.total() > 0 {
                        response.usage
                    } else {
                        let sent = crate::budget::request_utf8_len(
                            &messages,
                            if use_tools { &specs } else { &[] },
                        );
                        let received: usize =
                            response.text.as_deref().map_or(0, str::len);
                        crate::budget::normalized_usage(&response.usage, sent, received)
                    };
                    let actual = crate::budget::effective_milli(&settled);
                    last_call_milli.store(actual, std::sync::atomic::Ordering::Relaxed);
                    guard.commit(actual);
                }
                grounding.absorb(std::mem::take(&mut response.grounding));
                reasoning_summary.append(&mut response.reasoning_summary);
                match response.text {
                    Some(text) if !text.trim().is_empty() => {
                        outcome = Outcome::Finish { content: text };
                    }
                    // 本文が無いのにツール呼び出しがある = プロバイダが
                    // `tool_choice: none` を無視した。「空だった」に丸めると、
                    // モデルの不調と経路の不調が同じ文言になり切り分けられない
                    // （実機の flash-lite / 互換経路で「本文が空」を観測。
                    // この分岐はその容疑を次回から名指しするための計器）。
                    None | Some(_) if !response.tool_calls.is_empty() => {
                        summary_error = Some(format!(
                            "モデルが本文ではなくツール呼び出し（{}）で応えました。\
                             この経路は tool_choice の禁止指定を無視している可能性があります",
                            response
                                .tool_calls
                                .iter()
                                .map(|call| call.name.as_str())
                                .collect::<Vec<_>>()
                                .join("、")
                        ));
                    }
                    _ => {}
                }
            }
            Err(err) => {
                // まとめの呼び出しが**払ったうえで**失敗した場合も台帳と財布へ入れる
                // （#103 と同じ穴がここにもあった — 出力上限で切れたまとめは
                // 課金されているのに、`summary_error` の文言にしかならなかった）。
                let cut = Cut::of(&err);
                if let Some(usage) = err.usage() {
                    spend.absorb(usage);
                    if let Some(guard) = summary_reservation {
                        let actual = crate::budget::effective_milli(usage);
                        last_call_milli.store(actual, std::sync::atomic::Ordering::Relaxed);
                        guard.commit(actual);
                    }
                } else if cut == Cut::Llm {
                    // まとめ呼び出しを往復の最中に落とした。周ごとの呼び出しと同じ見積もりで清算する
                    // （`hard_stop` 5・6。周回数は進めない — まとめ呼び出しは周に数えない）。
                    settle_cut_call(
                        spend,
                        summary_reservation,
                        &messages,
                        if use_tools { &specs } else { &[] },
                    );
                }
                // **打ち切りは失敗より先**（周ごとの呼び出しの `Err` の腕と同じ — #121）。ここで見ないと、
                // まとめ呼び出しの最中に止めたターンが「本文が返りませんでした」の返事で閉じ、打ち切りの
                // System 行も `TurnInterrupted` も出ない。
                if turn.token.is_cancelled() {
                    return finish_interrupted(
                        shared,
                        agent_id,
                        reply_to.take(),
                        turn,
                        ctx,
                        &sent_user_turn,
                        *spend,
                        plan_wave,
                        cut,
                    )
                    .await
                    .map(|()| None);
                }
                summary_error = Some(err.to_string());
            }
        }
    }

    // それでも最終出力が空なら、正直な文言で置き換える。
    //
    // 空の発話を記録すると (1) UI に空バブルが出る (2) 履歴に空の assistant が
    // 積まれ、**次のターンの API リクエストが 400 (text content blocks must be
    // non-empty) で落ちてエージェントごと止まる**。空という値は連鎖的に
    // 毒になる（failures.md #29、実機で発生）。
    let mut written_by_core = false;
    if let Outcome::Finish { content } = &mut outcome
        && content.trim().is_empty()
    {
        written_by_core = true;
        // 理由を必ず添える。「失敗しました」だけでは、設定を直せば済むのか
        // ワイヤの障害なのかを利用者が判別できない。文は村の言語で書く（`reply_text` —
        // この返事は会話ペインに出て、委譲で来た依頼なら依頼主のモデルも読む）。
        use super::reply_text::EmptyBody;
        let cause = if let Some(tool) = &repeat_stop {
            EmptyBody::Repeat { tool }
        } else if tool_limit_hit {
            EmptyBody::ToolLimit { max: u32::from(max_tool_iterations) }
        } else if let crate::llm::Finish::Blocked(stage) = last_finish {
            EmptyBody::Blocked { stage }
        } else if last_completion > 0 {
            EmptyBody::Silent { completion: last_completion }
        } else {
            EmptyBody::Nothing
        };
        *content =
            super::reply_text::empty_body(cause, summary_error.as_deref(), tool_images.language);
    }

    // 本文が出力の上限で切れた（最後の呼び出しの終わり方が `Length`）。本文は答えとして
    // 配るが、**切れたことを末尾に書き、ログに 1 行残す**。
    //
    // それまでは本文が空のときしか終わり方を見ておらず、切れた本文が `stop=-` の
    // 普通の答えとして配られていた — 2026-11-28 の実機で、gemini-4-argon（Perplexity
    // 経由）が終わるべき所で止まらず同じ記号の並びを上限 16,000 トークンまで出し、
    // 会話ペインにも `turn:` 行にも切れた印が無かった（気づく手掛かりは
    // `total − prompt` が最大出力と同じことだけ）。注記は履歴にも積まれるので、
    // 次のターンのモデルも前の返事が切れていたことを読める。
    if let Outcome::Finish { content } = &mut outcome
        && !written_by_core
        && last_finish == crate::llm::Finish::Length
    {
        note!(
            "output cut: agent={agent_id} limit={} completion={last_completion} chars={}",
            template.max_output_tokens,
            content.chars().count(),
        );
        content.push_str("\n\n");
        content.push_str(&super::reply_text::output_cut(
            template.max_output_tokens,
            tool_images.language,
        ));
    }

    // 7. 統計と履歴を更新する。履歴には「実際に言ったこと」を積む。
    //    受信側は**送ったものをそのまま**積む — プロンプトと履歴の形を揃えないと、
    //    過去のターンだけ出所不明に戻るうえ、**その位置で前方一致が切れて
    //    キャッシュが頭打ちになる**（failures.md #45）。
    {
        // 開いている会話の lock を `world` より先に取る（Spec 75 凍結 3）。
        let gate = shared.switch_gate.read().await;
        let mut world = shared.world.write().await;
        shared.push_exchange(
            &gate,
            &mut world,
            agent_id,
            &ctx.session,
            &sent_user_turn,
            &outcome.spoken(),
        );
    }

    // 観測用のターン行（Spec 04 Notes 2 / Notes 12 のトリガー判定の実測材料）と
    // Record::Turn（Spec 39）。prompt の伸びは束ねの履歴肥大 (O(N²) 懸念) を、
    // rounds は上限 12 の較正を、waves は plan の利用実態を、それぞれ将来の判断の
    // ために記録する。機構は入れない — 測らずに入れると「効いているか分からない
    // 機構」が増える。stop はループの抜け方。rounds が上限より小さいのに短く
    // 終わったターンを「モデルが早く答えた」と読み違えないために出す
    // （繰り返しの打ち切りは rounds を途中で止める唯一の機構）。
    let stop = match &repeat_stop {
        Some(tool) => TurnStop::Repeat { tool: tool.clone() },
        None if tool_limit_hit => TurnStop::ToolLimit,
        None => TurnStop::Completed,
    };
    // 思考の要約を**受け取った回だけ** 1 行（`xai search:` と同じ形）。
    //
    // **量を数えないと、捕獲したものが存在しなかったことになる**（#72 の裏返し —
    // あちらは捨てたものを数えなかった）。実機で `kinds=reasoning:36` を観測して
    // おり、**1 応答に数十件入りうる**。件数と字数の分布は、表示を畳むかどうか・
    // 保存が膨らまないかの判断材料になる。
    if !reasoning_summary.is_empty() {
        note!(
            "reasoning summary: agent={agent_id} items={} chars={}",
            reasoning_summary.len(),
            reasoning_summary
                .iter()
                .map(|s| s.chars().count())
                .sum::<usize>(),
        );
    }

    // 同じ引数を何回呼んだかの最大値を、清算の直前に写す（2026-09-22 の計器）。
    // **ここでしか写せない** — `repeat_guard` はこの関数のローカルで、
    // `settle_turn` を呼ぶ他の 3 出口はターンループに入る前なので持っていない
    // （あちらでは 0 のままで、それが正しい）。
    spend.repeat_max = repeat_guard.max_calls();
    // 転送で終わるなら、渡した相手を記録へ写す（`tool_trace_contract` 凍結 9）。配送は清算の後
    // （`dispatch_outcome`）なので、**届かないと分かっている相手は書かない** — hop の上限なら全員、
    // 受信箱の無い（止まっている）個体はその 1 体。書くと「引き受けた」が嘘になる。
    if let Outcome::Handoff { deliveries } = &outcome
        && spend.hop.saturating_add(1) < shared.config.max_hops
    {
        let mailboxes = shared.mailboxes.read().await;
        *ctx.handed_to.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = deliveries
            .iter()
            .filter(|(to, _)| mailboxes.contains_key(to))
            .map(|(to, _)| to.as_str().to_owned())
            .collect();
    }
    // 累計・`turn:` 行・Record::Turn・TurnRecorded は 4 出口共通の 1 実装
    // （[`settle_turn`]）。`max_tool_iterations` は行の `rounds=` の分母にだけ使う。
    settle_turn(shared, agent_id, ctx, spend, plan_wave, stop, Some(u32::from(max_tool_iterations))).await;
    Ok(Some(TurnProduct {
        outcome,
        tokens: spend.tokens,
        grounding,
        reasoning_summary,
        written_by_core,
        generated_images: turn_images.take_generated(),
    }))
}


/// 1 本のツール呼び出しの結末。**本文は必ずある** — 呼び出しだけ残して結果を
/// 落とすと、次のリクエストが「対応する結果が無い呼び出し」として 400 で
/// 拒否される（`failures.md` #29）。
enum CallOutcome {
    /// 実行した。**「そんな道具は無い」を返した場合も含む** — 新しい情報を
    /// 返しているので、空振りの周には数えない。
    Executed {
        /// モデルへ返す本文。
        body: String,
        /// ツール結果に載せる画像（Spec 70。返すのは MCP のツールだけで、ほかは空）。
        images: Vec<crate::tool_image::ToolImage>,
        /// `run` の承認待ちになった（Spec 72 D2。立てるのは `run` だけ）。周の終わりに数え、
        /// 1 本でも真ならその周でターンを閉じる。
        approval_pending: bool,
    },
    /// 繰り返しで止めた。結果は積むが、この周の実行数には数えない。
    Blocked {
        /// モデルへ返す本文。
        body: String,
        /// 止めたツール名（周ごとの打ち切り判定に使う）。
        tool: String,
    },
}

/// 1 本の呼び出しを走らせるのに要る借用を束ねたもの。
///
/// **`&mut` で持つのは 2 つだけ**（`repeat_guard` / `plan_wave`）。ほかは
/// 読むだけで、`messages` と周ごとのカウンタは**呼び出し側に残した** —
/// 戻り値で返せば借用が 1 つ減り、`run_turn` 側で `messages` を触り続けられる。
///
/// **ここを型で束ねたのは、`for` の中身を関数へ出すため**（引数 12 個の関数に
/// すると呼び出し側が読めなくなる）。分割の 5 箇条の「境界を型にする」。
struct CallRunner<'a> {
    shared: &'a Arc<Shared>,
    agent_id: &'a AgentId,
    spec: &'a AgentSpec,
    handoffs: &'a HandoffTools,
    incoming: &'a AgentMessage,
    turn: &'a TurnHandle,
    budget: &'a Option<Arc<crate::budget::BudgetPool>>,
    participants: &'a Option<Participants>,
    /// 待ち手の連鎖（Spec 44）。ask / plan の配送が deliver_and_wait へ渡す。
    waiting: &'a [AgentId],
    /// このターンの根の会話（Spec 75）。ask / plan / 判断役の配送へ写し、
    /// `room_log` の読みと `ToolInvoked` の会話にも使う。
    session: &'a super::SessionRef,
    /// ターンの文脈（Spec 80）。ツールの区間を積む先と、子の由来の素（`lineage`）。
    ctx: &'a TurnContext,
    /// registry と個別 MCP で実行できるもの（実行可否の判定に使う）。
    executable: &'a [ToolSpec],
    use_handoff_tools: bool,
    /// このターンに戻り口（`reply_to`）があるか。委譲（`ask_*` / `plan`）で
    /// 呼ばれたターンでは真。**plan の編集窓（Spec 43）はこのとき開けない** —
    /// 窓は提示でターンを正常に終える二相なので、戻り口はそこで「提案した」の
    /// 1 行に消費され、後から届く束ねは hop=0 の新しい根（戻り口なし）へ落ちて
    /// 利用者へ流れる。依頼主は束ねを永遠に受け取れない（2026-09-02 の実機）。
    /// 転送を委譲ターンで提示しない #96 の門と同じ構造の規則。
    awaiting_reply: bool,
    /// 封筒に計画の確認を開けない印があるか（Spec 53 凍結 11 (a)）。
    /// 窓の判定（[`Self::opens_plan_review`]）と、ask / plan の配送へ写すのに使う。
    auto_approve_plans: bool,
    /// 同一失敗の検出（#41 の処方 1）。**ターンをまたいで持ち回る**ので `&mut`。
    repeat_guard: &'a mut RepeatGuard,
    /// 波の連番（Spec 08）。`plan` を呼んだ回だけ進む。
    plan_wave: &'a mut u32,
    /// 圧縮した呼び出しの生本文（Spec 59 D7）。**ターンの寿命**なので
    /// `run_turn_inner` のローカルを借りる — ここをフィールドにすると
    /// 次の周の `omitted` が必ず `not_found` になる。
    pruned: &'a mut Vec<PrunedRaw>,
    /// 村の言語（Spec 70。ツールの出力の表示に足す画像の 1 行を書く）。
    language: crate::world::Language,
    /// そのターンの画像の台帳（Spec 76）。**ターンの寿命**なので `run_turn_inner` のローカルを
    /// 借りる（`pruned` と同じ理由 — 周ごとに作り直すと参照番号と上限が周で切れる）。
    turn_images: &'a Arc<crate::tools::image::TurnImages>,
    /// このターンの由来（Spec 93）。`turn_images` と同じく**ターンの寿命**。
    turn_origin: &'a Arc<crate::tool::TurnOrigin>,
}

/// 圧縮した 1 件の生本文（Spec 59 D7 / `tool_prune_contract`）。
///
/// **メモリだけ。ログにも `sessions.redb` にも書かない。** 寿命はターンで、
/// ツール結果が 1 ターン限りなのと同じ。
struct PrunedRaw {
    /// 本文に書く id（`P1` / `P2`…）。1 始まり。**配列型は落とした配列ごとに 1 件**（Spec 60）。
    id: String,
    /// 圧縮前の本文を割った段落（0 始まり。`omitted` の `from` / `to` はこの index）。
    paragraphs: Vec<String>,
    /// 落とした段落の index（`omitted` が返すのは**これだけ**）。
    dropped: Vec<usize>,
}

impl CallRunner<'_> {
    /// plan を撒くときに計画の確認（Spec 43）の窓を開けるか。
    ///
    /// **判定はこの 1 箇所**（凍結 10・11）。窓を開けないのは 3 つ —
    /// 委譲で呼ばれたターン（凍結 10）/ 封筒に予定の印がある（凍結 11 (a)）/
    /// ステータスバーのスイッチが入っている（凍結 11 (b)）。
    ///
    /// **設定がオンの個体で 11 の理由により開けなかったときだけ**計器を出す
    /// （出さないと「計画の確認をオンにしたのに止まらなかった」がログから読めない）。
    /// 凍結 10 の飛ばしは従来どおり出さない。両方が真なら `reason=schedule` —
    /// スイッチを戻しても同じ予定は飛ばし続けるので、持続する側の理由を出す。
    fn opens_plan_review(&self) -> bool {
        if !self.spec.plan_review || self.awaiting_reply {
            return false;
        }
        let bypass = self
            .shared
            .plan_review_bypass
            .load(std::sync::atomic::Ordering::Relaxed);
        if !self.auto_approve_plans && !bypass {
            return true;
        }
        let reason = if self.auto_approve_plans {
            "schedule"
        } else {
            "bypass"
        };
        note!(
            "plan review skipped: agent={} reason={reason}",
            self.agent_id
        );
        false
    }

    /// 実行できる呼び出しか。
    ///
    /// **転送用の名前はここに来ない**（`Outcome::Handoff` で先に抜けている）。
    /// 委譲（`ask_*`）は**結果が返る**ので実行ツールと同じ扱い。
    fn is_runnable(&self, call: &crate::llm::ToolCall) -> bool {
        self.executable.iter().any(|spec| spec.name == call.name)
            || (self.use_handoff_tools && self.handoffs.resolve_ask(&call.name).is_some())
            // plan は executable にも resolve_ask にも該当しない。
            // ここへ足し忘れると呼び出しが素通りし、モデルが呼んだのに
            // **何も起きず本文だけ返る**（エラーにならないので気づけない）。
            || (self.use_handoff_tools
                && self.handoffs.offers_plan()
                && call.name == HandoffTools::PLAN)
            // room_log も orchestrator 合成（Spec 22）なので executable に
            // 居ない。条件は提示（spec_for 相当）と同じ式に揃える。
            || (self.spec.hears_room_log
                && call.name == crate::room_log::ROOM_LOG_TOOL_NAME)
            // `omitted` も orchestrator 合成（Spec 59 D7）なので executable に
            // 居ない。**提示の条件ではなく「この本文が在るか」で判定する** —
            // 圧縮が 1 度も起きていないターンでは `pruned` が空で、呼ばれても
            // `not_found` を返すほうが「そんなツールはありません」より正直。
            || (!self.pruned.is_empty()
                && call.name == crate::prune::OMITTED_TOOL_NAME)
            // 判断役（Spec 62）も orchestrator 合成。条件は提示と同じ（有効な判断役だけが載る）。
            || self.handoffs.resolve_judge(&call.name).is_some()
    }

    /// 1 本走らせる。`round` は 1 始まりの周回数（ログの `round=`）。
    async fn on_call(&mut self, call: &crate::llm::ToolCall, round: u8) -> CallOutcome {
        // 読むだけの借用はここでローカルへ落とす。**`note!` のインライン展開
        // （`{agent_id}`）は式を取れない**ので、`self.` のままだと本文が書けない。
        let shared = self.shared;
        let agent_id = self.agent_id;
        let spec = self.spec;
        let handoffs = self.handoffs;
        let incoming = self.incoming;
        let turn = self.turn;
        let budget = self.budget;
        let participants = self.participants;
        let waiting = self.waiting;
        let use_handoff_tools = self.use_handoff_tools;
        // 同じ呼び出しに同じ結果が返り続けているなら、この 1 本は実行しない
        // （failures.md #41 の処方 1）。**結果は必ず積む** — 呼び出しだけ
        // 残して結果を落とすと、次のリクエストが「対応する結果が無い
        // 呼び出し」として 400 で拒否される（#29）。
        // 返す本文は短くする。**ここが効きの本体** — 同じ 12,000 字を
        // もう一度積むと、以後の全周回でそれが再送される。
        if self.repeat_guard.blocks(&call.name, &call.args) {
            let repeats = self.repeat_guard.repeats(&call.name, &call.args);
            shared.emit(CoreEvent::ToolRepeatBlocked {
                agent_id: agent_id.clone(),
                tool: call.name.clone(),
                repeats,
            });
            let body = format!(
                "`{}` は同じ引数で既に {repeats} 回、同じ結果を返しています。\
                 もう一度呼んでも同じなので実行しませんでした。\
                 引数か手順を変えるか、**できなかったこと自体を答えとして**\
                 報告してください。",
                call.name
            );
            note!(
                "tool blocked: agent={agent_id} round={} name={} repeats={repeats}",
                round,
                call.name,
            );
            // 止めた呼び出しも区間に残す（Spec 80 — 走っていないので所要 0・子なし）。
            self.ctx.push_span(
                &call.name,
                round,
                std::time::Instant::now(),
                0,
                crate::causal::ToolSpanState::Blocked,
                Vec::new(),
            );
            return CallOutcome::Blocked {
                body,
                tool: call.name.clone(),
            };
        }

        // 提示していない名前。**捨てずに「無い」ことを結果として返す。**
        //
        // 判定を RepeatGuard の**後**に置くのは、同じ実在しない名前を呼び
        // 続けたときに周回の打ち切りへ落ちるようにするため（先に置くと
        // 同じ結果を返し続けて上限まで回る）。イベントは出さない —
        // `ToolInvoked` は「ツールが走った」の意味で、走っていないものを
        // 混ぜると UI の直近ツールが実在しない名前で埋まる。
        if !self.is_runnable(call) {
            let body = format!(
                "`{}` というツールはありません。提示された名前から選んでください。",
                call.name
            );
            note!(
                "tool unknown: agent={agent_id} round={} name={}",
                round,
                call.name,
            );
            // 数えるのは**モデルへ返した本文**（RepeatGuard の規律と同じ）。
            self.repeat_guard.observe(&call.name, &call.args, &body);
            // 「無い」と伝えるのも新しい情報なので、空振りの周にはしない。
            return CallOutcome::Executed {
                body,
                images: Vec::new(),
                approval_pending: false,
            };
        }

        // 理由（Spec 27）の既定は `Excluded` = **合成側**（plan / room_log /
        // ask / handoff）。あれらは `AgentTool` を実装しておらず、
        // **引数が発話として会話ペインに出る**ので理由は重複になる。
        // registry へ落ちた呼び出しだけが下で上書きする。
        //
        // **条件を書き写して先に判定しない。** 分岐の条件をここでもう一度
        // 書くと、同じ規律が 2 箇所に生えて片方だけ古くなる。
        // 既定値 + 実際に通った枝での上書きなら、**枝が増えても既定へ落ちる**。
        let mut reason = (crate::tool_reason::ReasonState::Excluded, 0usize);
        // 画像を運べるのは registry の枝（`call_with_media`）だけ（Spec 70 D7）。
        // 合成側の枝は本文だけを返すので、ここで `ToolOutput::text` に包む。
        let text = crate::tool::ToolOutput::text;
        // ツール 1 本の実行時間（`tool:` 行の `elapsed_ms=`。2026-11-11）。測るのは下の振り分け 1 つ
        // （plan / 委譲 / 同梱 / MCP のどの枝でも）で、後ろの圧縮（Jev）は含めない — 並列化で縮むのは
        // ツールを待つ時間で、圧縮は `tool prune:` 行が別に持つ。
        let started = std::time::Instant::now();
        // 並列委譲は 1 回の呼び出しで N 体ぶんの仕事をする。ツール実行の
        // 上限（`max_tool_iterations`）の消費も 1 回で済む。
        let result = if use_handoff_tools
            && handoffs.offers_plan()
            && call.name == HandoffTools::PLAN
        {
            *self.plan_wave += 1;
            Ok(text(run_plan(
                shared,
                agent_id,
                handoffs,
                call,
                incoming.hop,
                *self.plan_wave,
                // 編集窓（Spec 43）。真なら配送せず提案を記録してターンを終える。
                // 開けない条件（凍結 10 の委譲ターン・凍結 11 の予定の印と
                // スイッチ）は `opens_plan_review` の 1 箇所が持つ。
                self.opens_plan_review(),
                &turn.token,
                budget.as_ref(),
                participants.as_ref(),
                waiting,
                &super::attachment_kinds(&incoming.attachments),
                self.auto_approve_plans,
                self.session,
                &self.ctx.lineage,
            )
            .await))
        } else if spec.hears_room_log
            && call.name == crate::room_log::ROOM_LOG_TOOL_NAME
        {
            // 広場ログの全文読み（Spec 22）。名前一致でここが勝つのは
            // `transfer_to_*` / `ask_*` と同じ規則 — orchestrator 合成の
            // 名前は registry（MCP 由来の同名）より先に解決される。
            // hears_room_log = false の個体では素通りして registry 側へ
            // 落ちる（その個体にこのツールは合成されていない）。
            Ok(text(read_room_log(shared, agent_id, call, self.session).await))
        } else if call.name == crate::prune::OMITTED_TOOL_NAME && !self.pruned.is_empty() {
            // 落とした段落へ戻る（Spec 59 D7）。`room_log` と同じ規則で、
            // orchestrator 合成の名前は registry より先に解決される。
            Ok(text(self.read_omitted(call)))
        } else if let Some(entry) = handoffs.resolve_judge(&call.name) {
            // 判断役（Spec 62）。呼び出し元のツール呼び出しの中で同期的に判定し、中継する。
            super::judging::run_judge(
                shared,
                agent_id,
                entry,
                call,
                incoming.hop,
                &turn.token,
                budget.as_ref(),
                participants.as_ref(),
                waiting,
                &super::attachment_kinds(&incoming.attachments),
                self.auto_approve_plans,
                self.session,
                &self.ctx.lineage,
            )
            .await
            .map(text)
        } else {
            match handoffs.resolve_ask(&call.name) {
                Some(target) if use_handoff_tools => {
                    ask_agent(
                        shared,
                        agent_id,
                        target,
                        call,
                        incoming.hop,
                        &turn.token,
                        budget.as_ref(),
                        participants.as_ref(),
                        waiting,
                        &super::attachment_kinds(&incoming.attachments),
                        self.auto_approve_plans,
                        self.session,
                        &self.ctx.lineage,
                    )
                    .await
                    .map(text)
                }
                _ => {
                    reason = registry_reason(shared, agent_id, call).await;
                    execute_tool(shared, agent_id, call, &turn.token, self.turn_images, self.turn_origin).await
                }
            }
        };
        let elapsed_ms = started.elapsed().as_millis();
        let (reason, reason_chars) = reason;
        // 状態の名前を先に取る（この後 `reason` はイベントへ移る）。
        let reason_kind = crate::tool_reason::kind_label(&reason);
        // 呼び出しが返ってきたか。圧縮の対象かどうかだけがこれを読む。
        let returned = result.is_ok();
        // `tool:` 行・`ToolInvoked`・区間が読む成否。**ツールが型で申告した失敗（MCP の `isError`）も
        // 失敗に数える** — 呼び出しは返っているので `returned` だけでは成功に見える。
        let ok = result.as_ref().is_ok_and(|output| !output.failed);
        // `approval_pending` も**ここで取る**（Spec 72 D2）— 欄アクセスの分解はコンパイラが
        // 指さないので、欄を足したら書き忘れが黙って偽に落ちる場所。**Spec 78 の枠と
        // 「圧縮しない」の旗も同じ**（`whole()` の前に `ToolOutput` を丸ごと受けて、欄を落とさない）。
        let output = match result {
            Ok(output) => output,
            // 失敗しても会話を止めない。モデルが読んで次を決める。
            Err(err) => crate::tool::ToolOutput::text(format!("ツールの実行に失敗しました: {err}")),
        };
        // 枠を付けた全体。RepeatGuard が数え、圧縮しなかったときにモデルへ返る形（Spec 78 D6）。
        // 枠が空のツール（`fetch` 以外の全部）では `output.text` と同じ文字列になる。
        let raw = output.whole();
        let images = output.images;
        let dropped = output.dropped;
        let approval_pending = output.approval_pending;
        // ツールの区間（Spec 80 凍結 6・7）。所要は `tool:` 行と同じ値、子はこの呼び出しが配った発話の id。
        self.ctx.push_span(
            &call.name,
            round,
            started,
            elapsed_ms,
            if approval_pending {
                crate::causal::ToolSpanState::ApprovalPending
            } else if ok {
                crate::causal::ToolSpanState::Ok
            } else {
                crate::causal::ToolSpanState::Failed
            },
            self.ctx.lineage.take_spawned(),
        );
        // ツール結果の即時圧縮（Spec 59 / `tool_prune_contract`）。
        //
        // **掛けるのはここ 1 箇所で、結果が返った瞬間の 1 回だけ。** 以後の周では
        // 積んだ文字列を 1 バイトも変えない（入力キャッシュの前方一致）。
        // `Err` の整形文は圧縮しない（`returned` の枝でだけ呼ぶ）。
        //
        // **圧縮するのは `text` だけで、枠は外に置く**（Spec 78 D6）— 枠の行は 120 字未満で、
        // 本文に混ぜると隣の段落へ寄せられて段落ごと落ちうる。`no_prune` の結果（`fetch` の
        // `raw: true`）は圧縮しない。
        let body = if returned && !output.no_prune {
            match self.prune_body(call, &output.text).await {
                Some(pruned) => format!("{}{pruned}{}", output.frame_head, output.frame_tail),
                None => raw.clone(),
            }
        } else {
            raw.clone()
        };
        // 中身をリングへ置いてから知らせる（Spec 57）。**この順が要点** —
        // 発行が先だと、行が出た瞬間に開いた人が「詳細なし」を引く。
        // 記録する点はここ 1 つで、上の「提示していない名前」の枝では記録しない
        // （あちらは `ToolInvoked` を出さないので、開く入口が無い）。
        //
        // 画像を返した結果は、表示にだけ「（画像 N 枚: JPEG 21 KB）」を足す（Spec 70 D8）。
        // **画像そのものはリングに持たない**。モデルへ返す本文（`body`）には足さない。
        let call_id = match crate::tool_image::display_suffix(self.language, &images) {
            Some(suffix) => shared
                .tool_calls_lock()
                .record(&call.args, &format!("{body}\n{suffix}")),
            None => shared.tool_calls_lock().record(&call.args, &body),
        };
        shared.emit(CoreEvent::ToolInvoked {
            agent_id: agent_id.clone(),
            tool: call.name.clone(),
            ok,
            reason,
            call_id,
            round,
            session_id: self.session.label().to_owned(),
        });
        // ツール 1 本ごとの実測。**`body_chars` がこの行の主目的** — ツール結果は
        // 履歴に積まれて以後の全周回で再送されるので、1 本の大きさが
        // そのターンの入力トークンに周回数ぶん掛かって効く。ターン行の
        // `rounds` と `prompt` だけでは「何がプロンプトを太らせたか」が
        // 追えなかった（2026-07-31 の 730,406 トークンの診断で不足した欄）。
        // `ok` が偽になるのは `Err` と MCP の `isError` で、同梱ツールは失敗も `Ok` の本文で
        // 返すため `ok=true` のまま失敗していることがある（CoreEvent::ToolInvoked
        // と同じ意味。判定材料にするなら本文の側を見る）。
        // `reason_chars` は**トリム後・切り詰め前**（Spec 27 D3）。本文は出さない —
        // モデルの出力を記録する計器は秘密の転送経路になる（failures.md #71）。
        // 切り詰め後を出すと「モデルが上限を超えて書くか」が全部 60 に
        // 貼り付いて測れなくなる。
        //
        // **`reason=` を併記するのは、字数だけでは 3 つの状態が 0 に畳まれるため**
        // （書かなかった / 外部なので尋ねていない / 対象外）。**畳むと後から
        // 区別できない** — 実機の初日に、尋ねていない 2 件を「短い理由」として
        // 平均へ混ぜる誤りを踏んだ（Spec 27 の P4 実装記録）。
        //
        // **`images=` は画像を返したときだけ足す**（Spec 70 D8）— 画像を返さない
        // ツールの行は 1 バイトも変わらない。画像の中身は書かない（枚数だけ）。
        //
        // **`elapsed_ms=` はそのツールの実行時間**（2026-11-11）。周の中のツールは直列に走るので、
        // 同じ周の行を足すと「並列にしたら何秒縮むか」の上限が読める（openai/codex の読み比べで
        // 足した計器 — CLAUDE.md の codex の節）。欄は `reason_chars=` の直後で、`images=` より前
        // （「画像を返した行は `images=N` で終わる」を保つ）。
        let images_field = if images.is_empty() {
            String::new()
        } else {
            format!(" images={}", images.len())
        };
        note!(
            "tool: agent={agent_id} round={} name={} ok={ok} args_chars={} body_chars={} reason={reason_kind} reason_chars={reason_chars} elapsed_ms={elapsed_ms}{images_field}",
            round,
            call.name,
            call.args.to_string().chars().count(),
            body.chars().count(),
        );
        // 落とした画像（Spec 70 D7）。モデルへは本文の注記で伝わっており、ここは数えるだけ。
        if !dropped.is_empty() {
            note!(
                "tool image dropped: agent={agent_id} round={} name={} count={} reason={}",
                round,
                call.name,
                dropped.len(),
                crate::tool_image::reasons_label(&dropped),
            );
        }
        // 数えるのは**圧縮前の本文**（Spec 59 D2）。同梱ツールの失敗は `Err` では
        // なくこの本文に乗るので、ここで数えないと実機の失敗ループは検出できない。
        //
        // **位置は動かさず引数を `raw` にして守る。** 圧縮後で数えると、Jev が
        // 決定的でないため同じ失敗が回ごとに 1 段落ずれて完全一致の数えに乗らない。
        // **この選択が「戻る道を作らない案」を構造で排除する** — 同じ引数で
        // 呼び直すと 3 回目に止まり、モデルに残る手は `omitted` だけになる。
        //
        // 画像の要約値も同じ結果の一部として数える（Spec 70 D4）— 本文が同じで画像だけが
        // 違う結果（ライブビューを撮り直す）は、繰り返しではない。
        let digests: Vec<[u8; 32]> = images.iter().map(|image| image.digest).collect();
        self.repeat_guard
            .observe_result(&call.name, &call.args, &raw, &digests);
        CallOutcome::Executed {
            body,
            images,
            approval_pending,
        }
    }

    /// `omitted` の本体（Spec 59 D7）。落とした段落を逐語で返す。
    ///
    /// **返すのは落とした段落だけ。** 範囲に保持した段落が含まれていたら飛ばす —
    /// 混ぜると「省略への戻り道」ではなく「生ログの再取得」になる。
    ///
    /// 失敗も本文で返す（同梱ツールと同じ作法）。**どの結末でも「何が起きたか」と
    /// 「次に何をするか」を両方書く**（`failures.md` #44）。
    fn read_omitted(&self, call: &crate::llm::ToolCall) -> String {
        let agent_id = self.agent_id;
        let id = call
            .args
            .get("id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        let from = call.args.get("from").and_then(serde_json::Value::as_u64).unwrap_or(0) as usize;
        let to = call
            .args
            .get("to")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(from as u64) as usize;

        let note = |outcome: &str, chars: usize| {
            note!(
                "tool omitted: agent={agent_id} id={id} from={from} to={to} chars={chars} outcome={outcome}"
            );
        };

        let Some(entry) = self.pruned.iter().find(|p| p.id == id) else {
            note("not_found", 0);
            return format!(
                "`{id}` の本文はこのターンには在りません。\
                 省略の印に書かれている id（P1 / P2 …）をそのまま渡してください。"
            );
        };

        // 落とした段落だけを、範囲の中から順に集める。
        let picked: Vec<usize> = entry
            .dropped
            .iter()
            .copied()
            .filter(|i| *i >= from && *i <= to)
            .collect();
        if picked.is_empty() {
            note("not_dropped", 0);
            return format!(
                "段落 {from}〜{to} に省略された段落はありません。\
                 その範囲は本文に既に含まれています。省略の印に書かれている範囲を指定してください。"
            );
        }

        let chars: usize = picked
            .iter()
            .map(|i| entry.paragraphs[*i].chars().count())
            .sum();
        if chars > crate::prune::OMITTED_MAX_CHARS {
            note("too_large", chars);
            let narrower = picked.first().copied().unwrap_or(from);
            return format!(
                "段落 {from}〜{to} は {chars} 字あり、上限の {} 字を超えています。\
                 範囲を狭めて指定してください（例: from={narrower}, to={narrower}）。",
                crate::prune::OMITTED_MAX_CHARS
            );
        }

        note("ok", chars);
        let mut out = String::new();
        for i in picked {
            out.push_str(&format!("［段落 {i}］\n"));
            out.push_str(&entry.paragraphs[i]);
            out.push_str("\n\n");
        }
        out.trim_end().to_owned()
    }

    /// ツール結果を関連度で圧縮する（Spec 59 D2 の条件をすべてここで見る）。
    ///
    /// 返るのは圧縮後の本文。`None` なら**全文のまま**（今日の挙動）。
    /// `tool prune:` は**圧縮を試みた呼び出しでだけ** 1 行出す — 4,000 字未満・
    /// 対象外・OFF では 1 行も増えない。
    async fn prune_body(&mut self, call: &crate::llm::ToolCall, raw: &str) -> Option<String> {
        let scorer = {
            let slot = self.shared.paragraph_scorer.read().await;
            slot.as_ref().map(Arc::clone)?
        };
        // 対象はツールの自己申告（D1）。合成側は `AgentTool` を実装していないので
        // ここへ来ない（`resolve_registry_tool` が `None` を返す）。
        let tool = resolve_registry_tool(self.shared, self.agent_id, &call.name).await?;
        if !tool.prunable() {
            return None;
        }

        let agent_id = self.agent_id;
        let name = &call.name;
        let raw_chars = raw.chars().count();
        let started = std::time::Instant::now();
        let threshold = scorer.threshold();
        // 計器の 1 実装。**本文は 1 字も出さない**（#71）。
        macro_rules! prune_note {
            ($outcome:expr, $shape:expr, $kept:expr, $paras:expr, $dropped:expr, $ratio:expr, $calls:expr, $tokens:expr) => {
                note!(
                    "tool prune: agent={agent_id} name={name} outcome={} {}raw_chars={raw_chars} \
                     kept_chars={} paragraphs={} dropped={} ratio={} calls={} jev_tokens={} ms={} threshold={threshold}",
                    $outcome,
                    $shape,
                    $kept,
                    $paras,
                    $dropped,
                    $ratio,
                    $calls,
                    $tokens,
                    started.elapsed().as_millis(),
                )
            };
        }

        // 基準は受信本文の先頭 2,000 字（D5）。`@@` の写しは含まれない
        // （`incoming.content` は封筒も写しも持たない = Spec 58 P4）。
        let basis: String = self.incoming.content.chars().take(2_000).collect();
        let prepared = match crate::prune::prepare(raw, &basis) {
            Ok(prepared) => prepared,
            Err(skip) => {
                // **4,000 字未満は 1 行も出さない** — 対象外の呼び出しでログを
                // 太らせない（D11）。残りは「試みて落ちた」ので出す。
                if skip != crate::prune::Skip::UnderMin {
                    prune_note!(skip.label(), "", 0, 0, 0, "-", 0, 0);
                }
                return None;
            }
        };
        let shape = prepared.shape_fields();

        // 締め切り（20 秒）と打ち切りは**採点器の外で**掛ける（D8）。
        // `ParagraphScorer` は打ち切りトークンを受け取らないので、ここで包まないと
        // 実装ごとに規律が割れる — 偽の採点器を使う結合テストにも同じ網が掛かる。
        let candidates = prepared.candidate_texts();
        let scoring = crate::prune::with_deadline(
            scorer.score(&basis, &candidates),
            crate::prune::DEADLINE,
            Some(&self.turn.token),
        );
        let report = match scoring.await {
            Ok(report) => report,
            Err(err) => {
                // 失敗は全文（fail-open）。Jev は検証器ではない。
                prune_note!(err.label(), shape, raw_chars, prepared.len(), 0, "-", 0, 0);
                return None;
            }
        };
        let scores = prepared.spread(&report.scores);
        // id の通し番号。配列型は落とした配列ごとに 1 つ使うので、番号は `apply` が振る。
        let verdict = crate::prune::apply(&prepared, &scores, threshold, self.pruned.len() + 1);
        // **どの結末でも同じ 2 つの式から書く** — 見送った側だけ 0 を埋めると、
        // 門で止めたのか採点が何も落とさなかったのかがログから読めない。
        let (label, dropped, ratio) = (verdict.label(), verdict.dropped(), verdict.ratio_label());
        let crate::prune::Applied::Pruned(out) = verdict else {
            // 全部落ちた / 1 つも落ちなかった / 正味が足りない。どれも全文を返す。
            // **理由は畳まない**（rev4） — 門が効いているかを後から数えるため。
            prune_note!(
                label, shape, raw_chars, prepared.len(), dropped, ratio,
                report.calls, report.tokens
            );
            return None;
        };

        prune_note!(
            "ok", format!("{shape}{}", out.extra_fields()), out.kept_chars, out.paragraphs, dropped, ratio,
            report.calls, report.tokens
        );
        // 生本文はターンの寿命で持つ（`omitted` が逐語で返す元）。**落とした index は
        // `apply` が数えたものをそのまま積む** — ここで数え直すと規律が 2 箇所に生える。
        // 配列型は落とした配列ごとに 1 件（それぞれ別の id）。
        self.pruned.extend(out.entries.iter().map(|e| PrunedRaw {
            id: e.id.clone(),
            paragraphs: e.paragraphs.clone(),
            dropped: e.dropped.clone(),
        }));
        Some(out.body)
    }
}

/// 送るプロンプト一式（段 4）。
///
/// **`sent_user_turn` を一緒に返すのが要点**。可変文脈を畳んだこの文字列を
/// **そのまま履歴へ積む**規律（`failures.md` #45）があり、組み立てた側と
/// 保存する側で別々に作ると前方一致がそこで切れてキャッシュが頭打ちになる。
/// 同じ関数から出すことで、2 つが同じ文字列であることを型で保つ。
struct TurnPrompt {
    /// バックエンドへ送る messages。
    messages: Vec<ChatMessage>,
    /// 畳んだ user 発話。**履歴へ積むのはこれ**。
    sent_user_turn: String,
    /// 安定プレフィックスの指紋（計器）。
    system_digest: SystemDigest,
    /// 滑る窓の深さ（計器）。
    history_depth: HistoryDepth,
    /// 利用者がこのターンに添付した画像（届いた順。Spec 76 の参照番号 1 から）。
    /// `messages` の最後の発話に載るものと同じで、画像以外の種別は入れない。
    user_images: Vec<crate::llm::PromptAttachment>,
}

/// プロンプトを組む（段 4）。
///
/// **切り出したのは、ここが「モデルへ何を見せるか」だけを決める段だから** —
/// ツールの実行も応答の判定もしない。可変文脈（要約・広場ログ・入退室・
/// 同報・添付）はすべてここで 1 本の user 発話へ畳まれる（#45）。
#[allow(clippy::too_many_arguments)]
async fn build_prompt(
    shared: &Arc<Shared>,
    agent_id: &AgentId,
    spec: &AgentSpec,
    incoming: &AgentMessage,
    system_prompt: String,
    stable_len: usize,
    has_roster: bool,
    handoffs: &HandoffTools,
    gates: HandoffGates,
    // このターンの根の会話（Spec 75 凍結 4）。開いていなければ材料をその会話の保存先から読む。
    session: &super::SessionRef,
    // 図の因果（Spec 93 — 目標の案の 1 行を、利用者が答えを待っているターンにだけ出す）。
    cause: &crate::causal::Cause,
) -> TurnPrompt {
    // 計画の確認を開けない印（Spec 53）はプロンプトに出さない — 窓の判定と
    // 配送だけが使う（モデルに「窓が無い」を知らせる理由が無い）。
    let HandoffGates {
        use_handoff_tools,
        offer_transfer,
        awaiting_reply,
        ..
    } = gates;
    // 4. プロンプトを組む。順序は system → 手順 → 履歴 → 可変の文脈 + 今回の受信。
    //
    // **`Role::System` は「安定なもの」専用の枠として扱う。** adapter は
    // Role::System のメッセージを配列のどこにあっても全部引き抜いて 1 つの
    // system / systemInstruction へ連結するので（gemini.rs / anthropic.rs の
    // encode）、可変なものを System で積むと**配列上の位置に関係なく前方一致の
    // 先頭へ戻る**。位置を変えるだけでは直らない（failures.md #45）。
    let mut messages = vec![ChatMessage::system(system_prompt)];
    if !handoffs.is_empty() {
        let language = shared
            .world
            .read()
            .await
            .language()
            .unwrap_or(crate::world::Language::Ja);
        messages.push(ChatMessage::system(handoffs.protocol_note(
            use_handoff_tools,
            offer_transfer,
            awaiting_reply,
            language,
        )));
    }

    // 履歴。これが無いと毎回コールドスタートになり、同じ入力に同じ出力を返し続ける。
    //
    // 通数を控える理由は診断のため。`history_turns` は**滑る窓**で（world.rs の
    // push_exchange が先頭から drain する）、埋まると毎ターン先頭の 1 往復が落ちる。
    // 前方一致はそこで切れるので、窓が埋まった瞬間からキャッシュは system 止まりに
    // なる。窓が上限に張り付いているかは通数を見ないと分からない。
    //
    // **開いていない会話のターンは、材料をその会話の保存先から読む**（Spec 75 凍結 4）—
    // メモリの写し（履歴・要約・会話ログ）は開いている会話のもので、それで考えると
    // 別の会話の文脈が根の会話の答えに混ざる。組み立ての間は開いている会話の lock の read を
    // 持ち、途中で切り替わらないようにする（凍結 3。LLM 呼び出しはここに無い）。
    let gate = shared.switch_gate.read().await;
    let stored = (!shared.is_open(session)).then(|| shared.stored_view(session, agent_id));
    let history_msgs = match &stored {
        Some(view) => {
            messages.extend(view.history.iter().cloned());
            view.history.len()
        }
        None => {
            let world = shared.world.read().await;
            match world.agent(agent_id) {
                Ok(record) => {
                    messages.extend(record.history.iter().cloned());
                    record.history.len()
                }
                Err(_) => 0,
            }
        }
    };

    // ここから下は**毎ターン変わる文脈**。System では積まず、`context` へ溜めて
    // 最後に今回の受信と一緒に 1 本の user 発話として送る。
    //
    // こうする理由は 2 つ。(1) System で積むと adapter が先頭へ畳むので
    // 前方一致がそこで切れる。(2) user ロールで別々に積むと user が連続し、
    // ロールの交互を要求するプロバイダで壊れる。**1 本に畳めば両方避けられる。**
    //
    // 履歴には入れない（`attributed` だけを積む）— 今回だけの文脈を履歴へ
    // 焼き付けると、以後の全ターンのプレフィックスに残り続ける。
    let mut context: Vec<String> = Vec::new();

    // これまでの経緯（Spec 12 P4 の手動要約）。作られていれば毎ターン差す。
    //
    // **履歴の中に summary 専用の席は作らない。** ここ（可変文脈）へ差せば、
    // 畳んでできた `sent_user_turn` がそのまま `exchange` として保存されるので、
    // 送信と保存が食い違わない（failures.md #45）。履歴へ直接積むと、
    // 保存側は「送った文字列そのもの」を持つ規律なので二重に入る。
    //
    // 注入するのは**最新の 1 本だけ**。古い要約はレコードとして残るが、
    // 痕跡であって現役ではない。
    let summary = match &stored {
        Some(view) => view.summary.clone(),
        None => shared.summaries.read().await.get(agent_id).cloned(),
    };
    if let Some(summary) = summary {
        context.push(format!(
            "## これまでの経緯（要約）\n{summary}\n\n\
             （この要約より後のやり取りは、下の履歴にそのまま残っています）"
        ));
    }

    // 参照資料の push 注入は Spec 18 で廃止した（pull のみ = モデルが `rag`
    // ツールで読みに行く）。撤去自体は挙動を変えていない — 旧 RagIndex には
    // 取り込み導線が無く索引は常に空で、この位置の注入は一度も発火しなかった。

    // 居合わせた会話（広場ログ）。受信側でオプトアウトできる（Spec 03）:
    // 毎ターン最大 12 件 × 200 字の固定費であり、場の共有が要らない役には
    // 価値が無い。false でも自分の発話は他者の広場ログに載る（受信側だけの設定）。
    //
    // 元は「場の背景であって自分とのやり取りではない」から System の枠で履歴の
    // **前**に置いていた。その読みは筋が通っていたが、**他人が喋るたびに前方一致が
    // 切れる**という代償が見えていなかった — 村として使っているときにこそ
    // キャッシュが効かなくなる。
    if spec.hears_room_log
        && let Some(room) = compose_room_log(
            shared,
            agent_id,
            &shared.config,
            stored.as_ref().map(|view| view.log.as_slice()),
        )
        .await
    {
        context.push(room);
    }

    // 入退室の通知（Spec 06 P1）。**広場ログの gate の外**に置く —
    // 広場ログのオプトアウトは「場の共有が要らない役から固定費を外す」機能で、
    // 入退室は場の雑談ではなく配送先の正しさに関わる情報。コストの設定が
    // 経路の正しさを黙って壊す形にしない。
    if let Some(notices) = compose_presence_notices(
        shared,
        &shared.config,
        has_roster,
        stored.as_ref().map(|view| view.log.as_slice()),
    )
    .await
    {
        context.push(notices);
    }
    // 材料を読み終えた。ここから下は会話のメモリの写しを読まない。
    drop(gate);

    // 送り手の封筒。ユーザーの言葉もエージェントからの転送も同じ user ロールで
    // 届くため、名前を書かないと受信側は区別できない — 実際にユーザーの発話を
    // 「他のエージェントが話した言葉」と取り違えた。プロンプトと履歴の両方へ
    // 同じ形で入れる。履歴に入れないと、次のターンで再び出所不明になる。
    let attributed = attribute_sender(shared, incoming).await;

    // 同報の注記。「みんなへ」と呼びかけられたのに自分しか受け取っていないように
    // 見えると、各エージェントは律儀に接続先へ転送して反響が起きる（実機で観測）。
    // 転送を禁止するのではなく、「全員が既に受け取っている」という事実を与えて
    // 転送する理由そのものを消す。
    //
    // これも System では積まない。同報かどうかは発話ごとに変わるので、System へ
    // 入れると adapter が先頭へ畳んで前方一致を切る（failures.md #45）。
    if incoming.co_recipients.len() >= 2 {
        let world = shared.world.read().await;
        let names: Vec<String> = incoming
            .co_recipients
            .iter()
            .map(|id| {
                world
                    .agent(id)
                    .map(|record| record.spec.name.clone())
                    // 宛先が既に削除されていても注記自体は成立させる。ID で示す。
                    .unwrap_or_else(|_| id.to_string())
            })
            .collect();
        // 「転送するな」だけでは足りない。実機では、転送の代わりに
        // 「ユーザーから依頼です、自己紹介お願いします」という**新しい発話**を
        // 全員へ配って回り、同じ混乱が起きた（促しは転送ではないので注記の射程外だった）。
        // 塞ぐべきは経路ではなく、**他人の分まで面倒を見ようとする動機**のほう。
        context.push(format!(
            "【同報】この発話はあなたを含む {} 体（{}）へ同時に届いています。\
             全員が同じ内容を既に受け取っており、**それぞれが自分で答えます**。\
             したがって、この内容を他のエージェントへ転送する必要はありませんし、\
             他の参加者に発言を促す必要もありません。\
             あなたは**あなた自身の分だけ**答えてください。",
            names.len(),
            names.join("、")
        ));
    }

    // 添付画像を実体へ展開する（Spec 23）。読むのは**このターンの受信に付いた
    // 参照だけ**で、履歴の発話は `String` なので構造的に画像を持てない（D1）。
    // 読めなかった参照（GC 済み・ファイル欠損）は黙って抜かずに本文で断る —
    // モデルが「画像を見た」ふりで答える形が一番診断しにくい（#44 の同型）。
    let image_attachments = load_turn_attachments(shared, agent_id, incoming).await;
    // モデルへ届く文は二言語（Spec 35）。**日本語は 1 バイトも変えていない**
    // ので、既存の golden はそのまま緑のまま。
    let language = shared
        .world
        .read()
        .await
        .language()
        .unwrap_or(crate::world::Language::Ja);
    if incoming.attachments.len() > image_attachments.len() {
        context.push(match language {
            crate::world::Language::Ja =>
                "【添付】この発話には画像が添付されていましたが、保持期間を過ぎて\
                 削除されたため読み込めませんでした。画像は見えていない前提で\
                 答えてください。"
                    .to_owned(),
            crate::world::Language::En =>
                "[Attachment] This message had an attachment, but it could not be \
                 loaded because it passed the retention period. Answer on the \
                 assumption that you cannot see it."
                    .to_owned(),
        });
    }
    // **添付の事実を文字列として残す**（2026-08-06 利用者裁定。実機で穴が出た）。
    //
    // D1 は画像だけでなく**「画像があったという事実」ごと**履歴から消していた —
    // 履歴に積まれるのは畳んだ文字列で、そこに添付の記述が無いため、次のターンの
    // モデルは**自分が書いた説明文は覚えているのに、画像という物があったことを
    // 知らない**。実機では「画像を貼る → 話す → これを誰々に見せて」という
    // 最も自然な流れで、転送先が理由の書かれていない本文だけを受け取った
    // （D6 の断り書きは「そのターンの受信に添付があるか」で門を張っており、
    // 添付と転送依頼が別ターンになると鳴らない）。
    //
    // **この 1 行は `context` へ入るので `sent_user_turn` の一部になり、
    // #45 の規律でそのまま履歴へ残る。** 画像そのものは入らないので D1 は不変。
    if !image_attachments.is_empty() {
        // 種別語で書く（Spec 36）。**種別が 1 つなら Spec 73 以前の文の件数だけが変わる**
        // （1 件の文はバイト等価）。混ざったら件数の語を最初の 1 か所に置き、文中で種別語を
        // 繰り返していた所は「添付」で受ける — 先頭の種別名で全件を呼ぶと嘘になる（S73-4）。
        let kinds: Vec<_> = image_attachments.iter().map(|a| a.kind()).collect();
        let counts = super::attachment_kind_counts(&kinds);
        let kind = counts[0].0;
        let label = super::attachment_kind_label(kind, language);
        let summary = super::attachment_summary(&kinds, language);
        context.push(match language {
            crate::world::Language::Ja if counts.len() > 1 => format!(
                "【添付】この発話には{summary}が付いています。\
                 **添付が渡るのはこのターンだけ**で、次のターン以降はあなたからは\
                 見えません（利用者の画面には残ります）。他のサーヴァントへ転送・委譲\
                 するときも添付は渡りません。**後から「あの添付を見せて」と頼まれたら、\
                 もう手元に無いことを伝え、宛先を指定して貼り直すよう案内してください。**"
            ),
            crate::world::Language::En if counts.len() > 1 => format!(
                "[Attachment] This message carries {summary}. \
                 **The attachments reach you only on this turn** — from the next turn \
                 on you cannot see them (they stay visible to the user). They are not \
                 forwarded when you hand off or delegate to another servant either. \
                 **If you are later asked to show those attachments, say that you no longer \
                 have them and ask the user to attach them again, addressed to the \
                 servant who needs them.**"
            ),
            crate::world::Language::Ja => format!(
                "【添付】この発話には{label}が {} 件付いています。\
                 **{label}が渡るのはこのターンだけ**で、次のターン以降はあなたからは\
                 見えません（利用者の画面には残ります）。他のサーヴァントへ転送・委譲\
                 するときも{label}は渡りません。**後から「あの{label}を見せて」と頼まれたら、\
                 もう手元に無いことを伝え、宛先を指定して貼り直すよう案内してください。**",
                image_attachments.len()
            ),
            crate::world::Language::En => format!(
                "[Attachment] This message carries {} {label} attachment(s). \
                 **The {label} reaches you only on this turn** — from the next turn \
                 on you cannot see it (it stays visible to the user). It is not \
                 forwarded when you hand off or delegate to another servant either. \
                 **If you are later asked to show that {label}, say that you no longer \
                 have it and ask the user to attach it again, addressed to the \
                 servant who needs it.**",
                image_attachments.len()
            ),
        });
    }

    // 直前のターンで呼んだツールと、会話を転送した相手（Spec 82・tool_trace_contract）。他の可変文脈の後・封筒の直前。
    //
    // 履歴の 1 往復はツールを呼んだ事実を持たないので、モデルは自分の過去の報告を裏付けにできず、
    // 実際に頼んだ検証を「頼んでいなかった」と取り消した（2026-12-09 05:01）。材料は会話の記録の
    // `Record::Turn` の tools と handed_to だけで、メモリに状態を持たない（再起動・会話の切り替え・分岐で同じものが
    // 組める）。**送る前に確定して `sent` に畳まれる**ので、入力キャッシュは外れない（#45）。
    // assistant の席（replied）には 1 字も足さない — 自分の過去の発言と区別できなくなる。
    if let Some(section) = previous_turn_trace(shared, agent_id, session, language) {
        context.push(section);
    }

    // 承認待ちの目標の案と、決まったこと（Spec 93）。許した個体の、利用者が答えを待っているターンだけ。
    if let Some(line) =
        super::suggestions::context_line(shared, agent_id, spec.allow_goal_suggestions, session, cause, language).await
    {
        context.push(line);
    }

    // 可変の文脈と今回の受信を **1 本の user 発話**に畳んで送る。
    //
    // **送った文字列をそのまま履歴へ積む**（下の push_exchange へ渡す）。
    // 当初は `attributed` だけを積んで「今回だけの文脈を履歴へ焼き付けない」
    // ようにしたが、それは**送信と保存の食い違い**を作る。次のターンでは履歴側の
    // 短い文字列がその位置に来るので、**前方一致がそこで切れる** — 以後どれだけ
    // 会話が伸びてもキャッシュは system + tools で頭打ちになる（failures.md #45）。
    //
    // 揃えるほうが記録としても正しい。エージェントは実際にその文脈込みで受け取って
    // おり、`attributed` だけを積むのは受け取った内容についての嘘になる。
    //
    // 画像は文字列ではないので畳めない — `ChatMessage.attachments` の席で運び、
    // adapter が画像ブロックへ組む（テキストより前）。履歴へ積まれるのは
    // `sent_user_turn` の文字列だけなので、**画像は履歴に残らない**（D1）。
    context.push(attributed.clone());
    let sent_user_turn = context.join("\n\n");
    // 画像の参照番号の台帳へ写す（Spec 76 D3）。種別が画像のものだけ、届いた順。
    let user_images: Vec<crate::llm::PromptAttachment> = image_attachments
        .iter()
        .filter(|a| a.kind() == crate::attachment::AttachmentKind::Image)
        .cloned()
        .collect();
    messages.push(ChatMessage::user_with_attachments(
        &sent_user_turn,
        image_attachments,
    ));

    // 指紋は**組み終わってから**取る。adapter と同じ畳み方で数えないと、
    // 実際に前方一致の先頭を占める文字列とは別物を測ることになる。
    let system_digest = SystemDigest::of(&messages, stable_len);
    let history_depth = HistoryDepth {
        msgs: history_msgs,
        limit: shared.config.history_turns.saturating_mul(2),
    };
    TurnPrompt {
        messages,
        sent_user_turn,
        system_digest,
        history_depth,
        user_images,
    }
}

/// 直前のターンの節（Spec 82 凍結 2）。その個体の、このターンの根の会話での最後の
/// `Record::Turn` から組む。保存先の無い村・読めなかった記録では出さない（記録が正本）。
fn previous_turn_trace(
    shared: &Shared,
    agent_id: &AgentId,
    session: &super::SessionRef,
    language: crate::world::Language,
) -> Option<String> {
    let store = shared.sessions.as_ref()?;
    let session_id = session.id()?;
    match store.last_turn_of(session_id, agent_id.as_str()) {
        Ok(turn) => {
            let turn = turn?;
            crate::tool_trace::render(&turn.tools, turn.tools_dropped, &turn.handed_to, language)
        }
        Err(err) => {
            note!(
                "WARN session store: 会話 `{session_id}` の直前のターンを読めませんでした: agent={agent_id} {err}"
            );
            None
        }
    }
}

/// 生成画像の写しを添付の置き場へ書き、返事の発話に付ける参照を返す（Spec 76 D5 の 2）。
///
/// 書けなかった写しは抜いて 1 行残す（発話そのものは止めない — 本文は届けるほうが害が小さい）。
async fn save_generated_copies(
    shared: &Arc<Shared>,
    agent_id: &AgentId,
    copies: Vec<crate::tools::image::GeneratedCopy>,
) -> Vec<crate::attachment::Attachment> {
    use base64::Engine as _;
    let mut saved = Vec::with_capacity(copies.len());
    for copy in copies {
        let bytes = match base64::engine::general_purpose::STANDARD.decode(&copy.image.data) {
            Ok(bytes) => bytes,
            Err(err) => {
                note!("image copy save failed: agent={agent_id} file={} err={err}", copy.file_name);
                continue;
            }
        };
        match shared.attachments.save_generated(&copy.file_name, &bytes).await {
            Ok(attachment) => saved.push(attachment),
            Err(err) => {
                note!("image copy save failed: agent={agent_id} file={} err={err}", copy.file_name);
            }
        }
    }
    saved
}

/// ターンの出口（段 8）。答えを記録し、宛先へ配送する。
///
/// **`handle_message` から切り出したのは、ここが「どこへ返すか」だけを決める
/// 独立した段だから** — 入力は [`TurnProduct`] と受信の封筒だけで、プロンプトも
/// ツールもモデルも見ない。今日の実機の事故（1 つの依頼が 2 本に分裂する）は
/// この段の宛先の決まり方そのもので、**ここだけを読めば追える形**にしてある。
#[allow(clippy::too_many_arguments)]
async fn dispatch_outcome(
    shared: &Arc<Shared>,
    agent_id: &AgentId,
    incoming: &AgentMessage,
    reply_to: Option<tokio::sync::oneshot::Sender<Reply>>,
    product: TurnProduct,
    budget: Option<Arc<crate::budget::BudgetPool>>,
    participants: Option<Participants>,
    // 待ち手の連鎖（Spec 44）。転送の配送だけが読む（末尾を除いて運ぶ）。
    waiting: Vec<AgentId>,
    auto_approve_plans: bool,
    // この因果の会話（Spec 75）。返信の記録と転送の配送はこの会話へ。
    session: super::SessionRef,
    // 図の因果（Spec 80）。転送の子はこのターンの根へ入る。
    cause: &crate::causal::Cause,
) -> CoreResult<()> {
    let link = crate::causal::TurnLink {
        root: cause.root.clone(),
        turn: incoming.id.clone(),
        goal: budget.as_ref().and_then(|pool| pool.goal_id().map(str::to_owned)),
    };
    let TurnProduct {
        outcome,
        tokens,
        mut grounding,
        mut reasoning_summary,
        written_by_core,
        generated_images,
    } = product;
    let next_hop = incoming.hop.saturating_add(1);
    let from = Endpoint::Agent {
        id: agent_id.clone(),
    };

    let deliveries = match &outcome {
        Outcome::Finish { content } => {
            // 会話はここで終わり。ただし**誰へ返すか**は、頼まれ方で決まる。
            // 委譲（ask）で来た発話なら答えは依頼主へ戻る。通常配送ならユーザーへ。
            let destination = match &reply_to {
                Some(_) => incoming.from.clone(),
                None => Endpoint::User,
            };
            // **答えがどこへ行ったか**を残す。これが無いと「委譲したのに
            // ユーザーへ返った」という報告を、ログから確かめる手段が無い
            // （実際に確かめられず、診断に何往復もかかった）。
            //
            // `to=user` なら `reply_to` が無かった = 転送で来た依頼だった証拠、
            // `to=<agent_id>` なら委譲が戻っている証拠。**判定の材料は宛先だけ**で、
            // 依頼文の中身を読む必要が無い。
            //
            // `refusal=` は**断り形**の観測（`crate::refusal`）。完遂の軸の 2 本目で、
            // to= が宛先の取り違えを、refusal= が「返したが中身が辞退」を数える。
            // 配送には一切効かない — 効かせると Spec 08 の凍結（分類は型で運ぶ）を破る。
            //
            // `author=` は本文を**誰が書いたか**（2026-10-10）。`core` はコアが空の本文を
            // 正直な文言へ置き換えた回で、完遂の軸で本文を読まずに数えられる未完遂。
            // `refusal=` の語彙ではこの文面を拾えない（拾うべきでもない — 断りではない）。
            note!(
                "reply: agent={agent_id} to={} hop={next_hop} chars={} refusal={} author={}",
                endpoint_log_label(&destination),
                content.chars().count(),
                if crate::refusal::is_refusal_form(content) {
                    "yes"
                } else {
                    "no"
                },
                if written_by_core { "core" } else { "model" },
            );
            let mut outgoing = AgentMessage::new(from, destination, content, next_hop);
            outgoing.tokens = tokens as u32;
            // 接地の来歴は発話に添えて表示層へ渡す（`MessageSent` が運ぶ）。
            // プロンプトへは戻らない — 組み立て側は `content` しか読まない。
            outgoing.grounding = grounding;
            // 思考の要約も同じ経路で表示層へ渡す。**履歴へは載らない** —
            // 積む先の `ChatMessage` にこの欄が無い（型で閉じている）。
            outgoing.reasoning_summary = reasoning_summary;
            // 生成画像の写し（Spec 76 D5 の 2 / S76-2）。**ここで初めて添付の置き場へ書く** —
            // 返事の発話が組まれないターン（打ち切り・予算切れ・失敗・承認待ち）では写しを書かない。
            // この発話は記録（会話ペイン）にだけ載り、受信箱へは配送しない（委譲の依頼元へ返る
            // `Reply` は本文だけ）ので、写しがモデルへ後から届く経路は「入力欄へ」だけ。
            outgoing.attachments = save_generated_copies(shared, agent_id, generated_images).await;
            let answer_id = outgoing.id.clone();
            shared.record(outgoing, &session).await;

            // 次の候補（Spec 90）。**答えを記録した後**に切り離すので、配送も次の依頼も待たせない。
            // ワーカーの答え（`reply_to` あり）と、コアが代わりに書いた本文には作らない。
            if reply_to.is_none() && !written_by_core {
                super::next_steps::offer(shared, agent_id, &session, cause, &incoming.content, answer_id, content)
                    .await;
            }

            if let Some(reply_to) = reply_to {
                // 受け取り手が既に諦めている（タイムアウト）ことはあるので、
                // 送信の失敗は無視する。こちらの処理は完了している。
                let _ = reply_to.send(Reply {
                    text: content.clone(),
                    kind: PlanTaskState::Answered,
                });
            }
            return Ok(());
        }
        Outcome::Handoff { deliveries } => deliveries,
    };
    // 転送で終わったターンの生成画像は発話に付けない（受け手のターンへ添付として届くため。S76-2）。
    // 元は作業フォルダにあり、ツール行の本文にパスが出ている。黙って捨てず、数だけ残す。
    if !generated_images.is_empty() {
        note!(
            "image copy skipped: agent={agent_id} reason=handoff count={}",
            generated_images.len()
        );
    }

    // **転送はどのログ行にも出ていなかった。**`transfer_to_*` は `tool:` 行を
    // 出す前にループを抜けるので（上の `Outcome::Handoff` の break）、
    // **`name=transfer_to_*` で grep しても構造的に 0 件しか返らない** —
    // 「使われていない」と「見えていない」が同じ 0 に畳まれていた
    // （`failures.md` #90 の再演。肯定の対照を `ask_*` で取ったが、
    // **対照を取った家族が違った**）。
    note!(
        "handoff: agent={agent_id} to={} hop={next_hop}",
        deliveries
            .iter()
            .map(|(to, _)| to.to_string())
            .collect::<Vec<_>>()
            .join(","),
    );

    // 委譲（ask / plan）で来た依頼に、答えを返さず**転送で応じた**場合。
    //
    // `reply_to` は上の `Finish` 分岐でしか使われないため、ここで何もしないと
    // 送信側が drop されるだけになり、依頼主は「相手から答えが返りませんでした。」
    // を読む。**これは嘘である** — 答えは返っており、宛先が違うだけで会話は
    // 第三者へ渡っている（そして最終的にユーザーへ流れる）。
    //
    // 転送そのものは抑制しない。ワーカーの正当な選択を握り潰すと、
    // 「呼んだのに何も起きない」という別の穴に変わる。直すのは文言だけ。
    //
    // 返信と下の断り書きは記録時の言語で書く（Spec 35 D6・`reply_text`）。全通で同じ値。
    let language = shared
        .world
        .read()
        .await
        .language()
        .unwrap_or(crate::world::Language::Ja);
    if let Some(reply_to) = reply_to {
        let names = {
            let world = shared.world.read().await;
            deliveries
                .iter()
                .map(|(to, _)| {
                    world
                        .agent(to)
                        .map(|record| record.spec.name.clone())
                        .unwrap_or_else(|_| to.to_string())
                })
                .collect::<Vec<_>>()
        };
        let _ = reply_to.send(Reply {
            text: super::reply_text::handed_off(&names, language),
            kind: PlanTaskState::HandedOff,
        });
    }

    // 宛先ごとに 1 通として記録する（fan-out）。トークンは 1 ターンぶんの消費なので、
    // 全通に載せると宛先数で二重計上される。先頭の 1 通にだけ載せる。
    let dropped_kinds = super::attachment_kinds(&incoming.attachments);
    let mut queued = Vec::with_capacity(deliveries.len());
    for (index, (to, message)) in deliveries.iter().enumerate() {
        let mut outgoing = AgentMessage::new(
            from.clone(),
            Endpoint::Agent { id: to.clone() },
            // 依頼元のターンに添付が付いていたら、届かないことを本文で断る（D6）。
            note_dropped_attachment(message, &dropped_kinds, language),
            next_hop,
        );
        outgoing.tokens = if index == 0 { tokens as u32 } else { 0 };
        // 接地も 1 ターンぶんの事実なので、トークンと同じく先頭の 1 通にだけ載せる。
        // 全通に複製すると、表示で畳んだあとも同じ出典が宛先数ぶん並ぶ。
        if index == 0 {
            outgoing.grounding = std::mem::take(&mut grounding);
            // 要約も同じ理由で先頭の 1 通だけ（1 ターンぶんの事実）。
            outgoing.reasoning_summary = std::mem::take(&mut reasoning_summary);
        }

        // 同じ内容を複数宛先へ渡す fan-out は、受け手から見ればエージェント発の
        // 同報。宛先一覧を封筒に載せ、受け手同士が「相手はこれを知らない」と
        // 誤解して伝言し合う経路（ユーザー同報の反響と同型）を塞ぐ。
        // 内容が宛先ごとに違う配送は同報ではないので載せない —
        // 「全員が同じ内容を受け取っている」という注記が嘘になる。
        let same_content: Vec<AgentId> = deliveries
            .iter()
            .filter(|(_, m)| m == message)
            .map(|(t, _)| t.clone())
            .collect();
        if same_content.len() >= 2 {
            outgoing.co_recipients = same_content;
        }

        shared.record(outgoing.clone(), &session).await;
        queued.push((to, outgoing));
    }

    // 燃料切れの判定は宛先共通（同じターン由来なので hop も同じ）。
    // 記録は済ませてから打ち切る——発話自体は起きたのだから、ログには残す。
    if next_hop >= shared.config.max_hops {
        shared.emit(CoreEvent::HopLimitReached {
            agent_id: agent_id.clone(),
            max_hops: shared.config.max_hops,
        });
        return Ok(());
    }

    // 転送失敗（宛先停止中・受信箱飽和）は、このエージェント自身の失敗ではない。
    // 自分を Failed に落とさず、事象として通知するに留める。
    // 1 宛先の失敗で残りを道連れにしない——枝は独立している。
    for (to, outgoing) in queued {
        // 転送・fan-out は**同じ因果の続き** — 予算は同一の Arc を引き継ぐ
        // （新しいプールを作った瞬間に天井が蒸発する。token_budget の pool）。
        // **参加者は引き継ぐが、転送先はここでは数に入らない** — 数えるのは
        // 「待って答えを返した」個体で、転送は待たない（Spec 28 D7）。
        // 引き継ぐのは、転送先がさらに `ask` で待ったときにその相手を拾うため。
        if let Err(err) = deliver(
            shared,
            to,
            outgoing,
            budget.clone(),
            participants.clone(),
            // 転送は直近の依頼主の待ちを解く（HandedOff の返信が上で先に
            // 送られている）ので、連鎖は末尾を除いて運ぶ（Spec 44 凍結 2）。
            crate::orchestrator::delegation::trimmed_chain(&waiting),
            // 転送先の計画にも効かせる — 受信封筒の印を写すだけ（Spec 53 凍結 11 (a)）。
            auto_approve_plans,
            // 転送は同じ因果の続き — 会話も写す（Spec 75 凍結 1）。
            session.clone(),
            // 図の上でも転送したターンの子（Spec 80 凍結 3・6 — 転送は区間を持たないので
            // `via = handoff` と親の id だけで結ぶ）。
            crate::causal::Origin::child(link.clone(), crate::causal::TurnVia::Handoff),
        )
        .await
        {
            shared.emit(CoreEvent::AgentFailed {
                agent_id: to.clone(),
                error: ErrorPayload::from(&err),
            });
        }
    }

    Ok(())
}

/// 共有ツールと個別 MCP ツールを 1 つの集合へ畳む（純関数）。
///
/// 同名は個別が勝つ（上書き可能な加算）。順序は共有 → 個別で安定させる。
fn merge_tool_specs(shared_specs: Vec<ToolSpec>, personal: Vec<ToolSpec>) -> Vec<ToolSpec> {
    if personal.is_empty() {
        return shared_specs;
    }
    let mut merged: Vec<ToolSpec> = shared_specs
        .into_iter()
        .filter(|spec| !personal.iter().any(|p| p.name == spec.name))
        .collect();
    merged.extend(personal);
    merged
}

/// エージェント別 MCP を接続して登録する（Spec 02）。
///
/// 読み込み失敗（外部編集で壊れた mcp.json = 失敗二分類 (1')）でも
/// エージェントの起動は止めない。個別ツール 0 本で稼働し、失敗理由は
/// [`AgentMcpStatus::load_error`] として読める。
pub(super) async fn connect_agent_mcp(shared: &Shared, id: &AgentId) {
    let state = match shared.store.read_agent_mcp_config(id).await {
        Ok(config) => AgentMcpState {
            manager: crate::mcp::McpManager::connect_all(
                &config,
                shared.secrets.as_ref(),
                &shared.mcp_oauth,
            )
            .await,
            load_error: None,
        },
        Err(err) => AgentMcpState {
            manager: crate::mcp::McpManager::default(),
            load_error: Some(err.to_string()),
        },
    };
    shared.agent_mcp.write().await.insert(id.clone(), state);
}

/// 本文が「テキストとして漏れたツール呼び出し」を含むか（計器用の純関数）。
///
/// モデルがネイティブの `tool_use` ブロックではなく本文へツール呼び出しの XML を
/// 書いてしまう既知の揺らぎがある。ハーネスから見ると「ツールを呼ばなかった」=
/// 最終出力なので、**生の XML がそのまま利用者へ配信され、ログには何も残らない**。
///
/// # 開始タグは既に食われている前提で見る
///
/// 実機の観測（2026-08-02、claude-opus-5 + MCP 27 本）では、届いた本文は
/// `MCP_DOCKER__fetch">\n<parameter name="url">…</parameter>\n</invoke>` の形で、
/// **先頭の `<invoke name="` が無い**（削ったのは API 側。こちらの adapter は
/// JSON のブロックを走査するだけで XML を解釈しない）。`<invoke` だけを探す
/// 検出器は実機で一度も発火しない — 閉じタグと `<parameter` を主に据える。
fn looks_like_leaked_tool_call(text: &str) -> bool {
    !leaked_markers(text).is_empty()
}

/// 漏れを検出した目印の一覧（計器に出す）。
///
/// **本文の代わりにこれを出す。** どの目印で当たったかが分かれば形は追えるし、
/// **モデルが書いた文章をログへ再放流しない** — そこには利用者が渡した秘密が
/// 入りうる（実機で `Authorization: Bearer …` を丸ごと書いた）。
///
/// `<invoke ` だけを探すと実機で一度も発火しない（届く本文は先頭の
/// `<invoke name="` が食われて途中から始まる）ので、3 つとも見る。
fn leaked_markers(text: &str) -> Vec<&'static str> {
    [
        ("</invoke>", "close"),
        ("<parameter name=", "param"),
        ("<invoke ", "open"),
    ]
    .into_iter()
    .filter(|(needle, _)| text.contains(needle))
    .map(|(_, label)| label)
    .collect()
}

/// 同梱ツールをこのエージェントへ提示するか（enabled_tools_invariant）。
///
/// - 同梱ツール以外（MCP 由来）は常に提示（このフィルタの対象外）
/// - 作業フォルダが要るツールは、未設定なら enabled_tools に関わらず
///   提示しない（自動除外が明示より優先。使えないツールを見せない）
/// - enabled_tools が None なら**既定集合**（`DEFAULT_ENABLED_TOOLS`）、
///   Some なら列挙分だけ
///
/// **`None` は「全同梱ツール」ではない**（Spec 15 の破壊的変更）。`run` だけが
/// 既定集合の外に居るので、更新しただけで実行能力が増えることはない。
pub(super) fn is_bundled_tool_presented(name: &str, spec: &AgentSpec) -> bool {
    if !crate::tools::BUNDLED_TOOL_NAMES.contains(&name) {
        return true;
    }
    if crate::tools::WORK_DIR_TOOL_NAMES.contains(&name) && spec.work_dir.is_none() {
        return false;
    }
    match &spec.enabled_tools {
        None => crate::tools::DEFAULT_ENABLED_TOOLS.contains(&name),
        Some(enabled) => enabled.iter().any(|tool| tool == name),
    }
}

/// registry の逆引き（**個別 MCP を先に**引き、無ければ共有 registry。同名は個別が勝つ）。
///
/// **この 1 本を 3 つが共有する** — 理由（[`registry_reason`]）・実行（[`execute_tool`]）・
/// 圧縮の可否（[`crate::tool::AgentTool::prunable`]、Spec 59 D2）。
/// **順が食い違うと、実行したツールと理由や `prunable` を引いたツールが別物になる。**
///
/// 個別ツールは registry に入っていないため、他エージェントからは名前を知っていても
/// 実行できない。
async fn resolve_registry_tool(
    shared: &Arc<Shared>,
    agent_id: &AgentId,
    name: &str,
) -> Option<Arc<dyn crate::tool::AgentTool>> {
    let personal = {
        let map = shared.agent_mcp.read().await;
        map.get(agent_id).and_then(|state| {
            state
                .manager
                .tools()
                .iter()
                .find(|tool| tool.name() == name)
                .cloned()
        })
    };
    match personal {
        Some(tool) => Some(tool),
        None => shared.tools.read().await.get(name).cloned(),
    }
}

/// registry へ落ちた呼び出しの理由を決める（Spec 27）。
///
/// 返すのは（状態, **トリム後・切り詰め前**の文字数）。
///
/// **解決の順は [`execute_tool`] と同じ**（[`resolve_registry_tool`] の 1 実装）。
/// 順が食い違うと、**実行したツールと理由を引いたツールが別物になる**。
///
/// - 引けて `wants_reason` = 真 → 引数から読む（`Written` か `Omitted`）
/// - 引けて偽 → そのツールが決める（[`crate::tool::AgentTool::reason_when_unasked`]。MCP 由来は `Unsupported`、
///   自前の `goal` は `Excluded`）
/// - 引けない → 呼び出し側の既定 `Excluded` のまま（ここへは来ない）
async fn registry_reason(
    shared: &Arc<Shared>,
    agent_id: &AgentId,
    call: &crate::llm::ToolCall,
) -> (crate::tool_reason::ReasonState, usize) {
    match resolve_registry_tool(shared, agent_id, &call.name).await {
        Some(tool) if tool.wants_reason() => crate::tool_reason::read(&call.args),
        Some(tool) => (tool.reason_when_unasked(), 0),
        None => (crate::tool_reason::ReasonState::Excluded, 0),
    }
}

/// ツールを 1 本実行する。
///
/// 未知の名前でも `Err` にせず文字列を返すのは、モデルが読んで直せるようにするため。
/// ここで会話ごと落とすと、名前を打ち間違えただけでターンが終わる。
///
/// 解決は [`resolve_registry_tool`] の 1 実装（個別 MCP → 共有 registry）。
async fn execute_tool(
    shared: &Arc<Shared>,
    agent_id: &AgentId,
    call: &crate::llm::ToolCall,
    cancel: &tokio_util::sync::CancellationToken,
    turn_images: &Arc<crate::tools::image::TurnImages>,
    turn_origin: &Arc<crate::tool::TurnOrigin>,
) -> CoreResult<crate::tool::ToolOutput> {
    // 実行解決は提示と同じ規則の逆引き（[`resolve_registry_tool`] の 1 実装）。
    let Some(tool) = resolve_registry_tool(shared, agent_id, &call.name).await else {
        return Ok(crate::tool::ToolOutput::text(format!(
            "`{}` というツールはありません。提示された名前から選んでください。",
            call.name
        )));
    };

    // 作業フォルダ（grep / diff の探索範囲）と宣言フォルダ（rag）は
    // 呼び出しの瞬間に解決する。ツール登録時に固定すると、設定変更が
    // 次の再登録まで効かない。
    let (work_dir, rag_roots, language, agent_names, uses_blackboard, allow_goal_suggestions, skills) = {
        let world = shared.world.read().await;
        let record = world.agent(agent_id).ok();
        (
            record
                .as_ref()
                .and_then(|record| record.spec.work_dir.clone())
                .map(std::path::PathBuf::from),
            record
                .map(|record| {
                    record.spec.rag_sources.iter().map(std::path::PathBuf::from).collect()
                })
                .unwrap_or_default(),
            world.language().unwrap_or(crate::world::Language::Ja),
            world.agent_names(),
            // 個体が引けないときは使わない側へ倒す（書き込み系のツールなので）。
            record.is_some_and(|record| record.spec.uses_blackboard),
            record.is_some_and(|record| record.spec.allow_goal_suggestions),
            record.map(|record| record.spec.skills.clone()).unwrap_or_default(),
        )
    };
    // 選んだ検査済みのスキル（Spec 83）。呼び出しの瞬間に解く — 提示の後にスキルが消えても、
    // 読めるのは今も通るものだけ。
    let skill_dirs = shared.store.usable_skill_dirs(&skills).await;

    let ctx = ToolContext {
        agent_id: agent_id.clone(),
        work_dir,
        rag_roots,
        skill_dirs,
        agent_names,
        uses_blackboard,
        language,
        // ターンのトークンを渡す。自分で見るのは `run` / `fetch` / `rag` / `image`（後始末をしてから返す）。
        // MCP 由来のツールは下の `cut_on_interrupt` で呼び出しごと落とす（Spec 91）。
        cancel: Some(cancel.clone()),
        run_approval: shared.run_approval(),
        // 判断役のファイルの囲い（Spec 62）。
        judges_dir: Some(shared.store.judges_dir()),
        // そのターンの画像の台帳（Spec 76）。見るのは `image` だけ。
        turn_images: Some(Arc::clone(turn_images)),
        allow_goal_suggestions: allow_goal_suggestions && shared.config.offer_goal_suggestions,
        turn_origin: Some(Arc::clone(turn_origin)),
    };
    // 本文と画像（Spec 70 D7）。画像を返すのは `McpTool` と `image`（Spec 76）で、ほかの
    // 同梱ツールは既定実装が `call` の本文を包むだけ。
    //
    // **「切ってよい」と申告したツール（MCP 由来）は、打ち切りで呼び出しを落とす**（Spec 91・`hard_stop` 8）。
    // 外のサーバーの返事を待っているだけなので、落としてもこの端末に半端な状態は残らない。結果は捨て、
    // 受け取っていないことを本文に書く（ターンは次の周の境目で打ち切りとして閉じる）。申告していない
    // ツールは走り終える — ファイルを書いている最中の future を落とさない。
    if tool.cut_on_interrupt() {
        tokio::select! {
            biased;
            output = tool.call_with_media(&ctx, &call.args) => output,
            () = cancel.cancelled() => Ok(crate::tool::ToolOutput {
                failed: true,
                ..crate::tool::ToolOutput::text(cut_tool_text(language))
            }),
        }
    } else {
        tool.call_with_media(&ctx, &call.args).await
    }
}

/// 打ち切りで落としたツール呼び出しの本文（Spec 91・`hard_stop` 8）。モデルが読むことはほぼ無い
/// （ターンは次の周の境目で閉じる）が、会話ペインのツール行には出る。
fn cut_tool_text(language: crate::world::Language) -> &'static str {
    match language {
        crate::world::Language::Ja => {
            "打ち切られたため、このツールの結果を受け取っていません（接続先では処理が続いていることがあります）。"
        }
        crate::world::Language::En => {
            "The turn was interrupted, so this tool's result was not received (the server may still be processing it)."
        }
    }
}

/// ツール結果の画像（Spec 70）について、ターンの層が持つもの。
///
/// **ターンの層は村の言語を知っている**ので、ツール結果へ足す文（代替の本文・省いた注記・
/// 送れなかった注記）はここで書く。adapter は文を 1 つも書かない（`failures.md` #149）。
struct ToolImageState {
    /// 村の言語。
    language: crate::world::Language,
    /// このモデルが画像を受けなかったか（D5）。真になったら以後の周の画像は載せず、
    /// 本文に注記を書く — 同じ 400 を毎周踏まない。
    rejected: bool,
}

impl ToolImageState {
    /// ツール結果へ画像を載せる（D1）。送り直しの後（`rejected`）は載せずに注記を書く。
    fn attach(&self, message: &mut ChatMessage, images: Vec<crate::tool_image::ToolImage>) {
        if images.is_empty() {
            return;
        }
        if self.rejected {
            crate::tool_image::append_note(
                &mut message.content,
                crate::tool_image::fallback_note(self.language),
            );
            return;
        }
        let attachments = images.into_iter().map(|image| image.attachment).collect();
        crate::tool_image::attach(message, attachments, self.language);
    }
}

/// 画像を受けないモデルの拒否か（D5 の発火条件）。
///
/// `ImagesRejected` は OpenAI 互換の口の JPEG フォールバック（Spec 23 D3）が 2 回とも 400 を
/// 受けた形 — ツール結果の WebP もそこを通るので、ここでも同じ拒否として数える。
fn rejects_images(err: &crate::llm::LlmError) -> bool {
    matches!(
        err,
        crate::llm::LlmError::Api { status: 400, .. } | crate::llm::LlmError::ImagesRejected { .. }
    )
}

/// LLM を 1 回呼ぶ。**ツール結果の画像を含む要求が 400 なら、画像を外して 1 回だけ送り直す**
/// （Spec 70 D5 / `mcp_image_result_contract` 凍結 6）。
///
/// - **置き場はターンの層**（rev2）— `LlmBackend::chat` は村の言語を知らないので、足す一文が
///   日本語固定になる（`failures.md` #149 が直した形）
/// - 外すのは `messages` の上で — 以後の周も同じ `messages` から組むので、画像なしで続く
/// - 400 は画像以外の理由でも返る。画像を外しても同じ 400 なら、その 2 回目の失敗を返す
///   （呼び出し側の扱いは今までの 400 と同じ）
/// - 打ち切り（`token`）が立っていたら送り直さない（cancel が最優先）
///
/// 外したことは `tool image fallback:` の 1 行（送り直しの結末つき）。
async fn chat_with_tool_image_fallback(
    backend: &Arc<dyn crate::llm::LlmBackend>,
    messages: &mut [ChatMessage],
    build: impl Fn(&[ChatMessage]) -> ChatRequest,
    token: &tokio_util::sync::CancellationToken,
    state: &mut ToolImageState,
    agent_id: &AgentId,
    model: &str,
) -> Result<crate::llm::ChatResponse, crate::llm::LlmError> {
    let had_images = crate::tool_image::count_tool_images(messages) > 0;
    let first = backend
        .chat_cancellable(build(messages), Some(token.clone()))
        .await;
    match first {
        Err(err)
            if had_images && !state.rejected && rejects_images(&err) && !token.is_cancelled() =>
        {
            let removed = crate::tool_image::strip_tool_images(messages, state.language);
            state.rejected = true;
            let second = backend
                .chat_cancellable(build(messages), Some(token.clone()))
                .await;
            note!(
                "tool image fallback: agent={agent_id} model={model} removed={removed} outcome={}",
                if second.is_ok() { "ok" } else { "failed" },
            );
            second
        }
        other => other,
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    /// 止まったターンの注記 3 つ × 2 言語が、同じ末尾を持ち「未処理」と書かない（2026-11-11）。
    ///
    /// 規則が 1 つの注記にだけ入って兄弟へ伝わらなかったのが元の穴（Spec 72 の承認待ちの注記だけが
    /// 直っていた）。注記を足したらここへ並べる。
    #[test]
    fn every_stopped_turn_note_shares_the_tail_and_never_claims_nothing_ran() {
        use crate::world::Language;
        let error = CoreError::AgentNotFound("agent_9".into());
        for language in [Language::Ja, Language::En] {
            let tail = unfinished_tail(language);
            let notes = [
                ("failed", failed_turn_note(language, &error)),
                ("interrupted", interrupted_turn_note(language)),
                ("budget", budget_turn_note(language)),
            ];
            for (name, note) in notes {
                assert!(note.contains(tail), "{name}/{language:?} は共通の末尾を持つ: {note}");
                assert!(
                    !note.contains("未処理") && !note.contains("unprocessed"),
                    "{name}/{language:?} は「未処理」と書かない: {note}"
                );
            }
        }
        // 英語の注記に日本語を混ぜない（失敗の注記はコアのエラー文が日本語なので除く — 文書化済み）。
        for note in [interrupted_turn_note(Language::En), budget_turn_note(Language::En)] {
            assert!(
                note.is_ascii(),
                "英語の打ち切り・予算切れの注記は ASCII だけ: {note}"
            );
        }
    }

    fn spec_named(name: &str) -> ToolSpec {
        ToolSpec {
            name: name.into(),
            description: String::new(),
            parameters: serde_json::json!({ "type": "object" }),
        }
    }

    /// 漏れたツール呼び出しの検出は、**開始タグが食われた実物の形**で発火すること。
    ///
    /// 2026-08-02 の実機ログがこの形。`<invoke` だけを探す検出器はここで
    /// 素通りし、計器としては存在しないのと同じになる。
    #[test]
    fn the_leak_detector_fires_on_the_shape_actually_observed() {
        let observed = "MCP_DOCKER__fetch\">\n\
                        <parameter name=\"url\">https://news.yahoo.co.jp/topics/top-picks</parameter>\n\
                        <parameter name=\"max_length\">4000</parameter>\n\
                        </invoke>";
        assert!(
            looks_like_leaked_tool_call(observed),
            "先頭の <invoke name=\" が無い実物で発火すること"
        );

        // 開始タグが残っている形でも発火する。
        assert!(looks_like_leaked_tool_call(
            "<invoke name=\"fetch\"><parameter name=\"url\">x</parameter></invoke>"
        ));
    }

    /// 普通の答えでは発火しないこと（誤検出はログを無意味にする）。
    #[test]
    fn the_leak_detector_stays_quiet_on_ordinary_answers() {
        assert!(!looks_like_leaked_tool_call(
            "調べました。fetch で取得した結果は次のとおりです。\n\n- 1 件目\n- 2 件目"
        ));
        // コードブロック中の HTML/XML は普通に出てくるが、ツール呼び出しの形では
        // ないので黙っていること。
        assert!(!looks_like_leaked_tool_call(
            "```html\n<div class=\"x\"><span>値</span></div>\n```"
        ));
    }

    /// 同名は個別が勝つ（上書き可能な加算）。順序は共有 → 個別。
    #[test]
    fn personal_tools_override_shared_ones_by_name() {
        let shared = vec![spec_named("grep"), spec_named("memo__recall")];
        let personal = vec![spec_named("memo__recall"), spec_named("memo__store")];

        let merged = merge_tool_specs(shared, personal);
        let names: Vec<&str> = merged.iter().map(|s| s.name.as_str()).collect();

        assert_eq!(names, vec!["grep", "memo__recall", "memo__store"]);
        assert_eq!(
            merged.iter().filter(|s| s.name == "memo__recall").count(),
            1,
            "同名は 1 本に畳まれ、個別側が残る"
        );
    }

    /// 同じ呼び出し + 同じ結果が 2 回続いたら、3 回目は実行しない。
    #[test]
    fn the_third_identical_call_is_blocked() {
        let args = serde_json::json!({ "path": "README.en.md" });
        let err = "`README.en.md` を読めません: 見つかりません";
        let mut guard = RepeatGuard::default();

        assert!(!guard.blocks("file", &args), "1 回目は素通し");
        guard.observe("file", &args, err);
        assert!(!guard.blocks("file", &args), "2 回目も素通し（1 回では判定しない）");
        guard.observe("file", &args, err);

        assert!(guard.blocks("file", &args), "3 回目は実行しない");
        assert_eq!(guard.repeats("file", &args), 2);
        assert_eq!(guard.max_calls(), 2, "止めた呼び出しも `calls` には乗る");
    }

    /// **結果が毎回変わる呼び出しは止まらない。`repeat_max` はそれを数える。**
    ///
    /// これが `RepeatGuard` の網の外そのもの（`curl` のステータス・`git log` の
    /// 小刻みな変化）。止める判定は `count`（同じ結果の連続）のままなので、
    /// 4 回呼んでも `blocks` は偽。計器だけが 4 を見る。
    #[test]
    fn changing_bodies_never_block_but_still_count() {
        let args = serde_json::json!({ "command": "curl", "args": ["-sI", "https://example.com"] });
        let mut guard = RepeatGuard::default();

        for body in ["200 / 12ms", "200 / 9ms", "200 / 31ms", "200 / 14ms"] {
            assert!(!guard.blocks("run", &args), "結果が変わる限り止めない");
            guard.observe("run", &args, body);
        }

        assert!(!guard.blocks("run", &args), "4 回呼んでも止まらない");
        assert_eq!(guard.repeats("run", &args), 1, "同じ結果の連続は 1 のまま");
        assert_eq!(guard.max_calls(), 4, "呼んだ回数は失われない");
    }

    /// `repeat_max` は**全呼び出しの中の最大**で、合計ではない。
    #[test]
    fn max_calls_takes_the_largest_not_the_sum() {
        let a = serde_json::json!({ "path": "a.md" });
        let b = serde_json::json!({ "path": "b.md" });
        let mut guard = RepeatGuard::default();

        assert_eq!(guard.max_calls(), 0, "1 本も呼んでいないターンは 0");

        guard.observe("file", &a, "1 行目");
        guard.observe("file", &b, "別の本文");
        guard.observe("file", &a, "2 行目");
        guard.observe("file", &b, "また別の本文");
        guard.observe("file", &b, "さらに別の本文");

        assert_eq!(guard.max_calls(), 3, "b の 3 回。合計の 5 ではない");
    }

    /// **間に別の呼び出しが挟まっても数えは切れない。**
    ///
    /// 隣接だけを見ていた最初の実装は、実機で 1 件も発火しなかった
    /// （2026-07-31 のログ: `file(A)` が round 24・25・28 に出たが、26 の
    /// `grep` で数えが切れて 3 回目が素通しした）。
    #[test]
    fn an_interleaved_call_does_not_clear_the_count() {
        let sd = serde_json::json!({ "pattern": "a", "replacement": "b" });
        let grep = serde_json::json!({ "pattern": "a" });
        let mut guard = RepeatGuard::default();

        guard.observe("sd", &sd, "対象がありません");
        guard.observe("grep", &grep, "一致なし");
        guard.observe("sd", &sd, "対象がありません");

        assert!(
            guard.blocks("sd", &sd),
            "呼び出しごとに数えるので、挟まれても 2 回は 2 回"
        );
        assert!(!guard.blocks("grep", &grep), "挟まった側は 1 回のまま");
    }

    /// 1 周に並列で複数本呼ばれても同じ（実機の主な形）。
    ///
    /// 2026-07-31 のログ: round 2 と round 3 で同じ `file(B)` が呼ばれ、
    /// round 3 は 3 本の並列呼び出しだった。隣接判定はここで必ず切れる。
    #[test]
    fn parallel_calls_in_one_round_do_not_clear_the_count() {
        let target = serde_json::json!({ "op": "read", "path": "README.md" });
        let other = serde_json::json!({ "op": "read", "path": "CLAUDE.md" });
        let third = serde_json::json!({ "op": "read", "path": "failures.md" });
        let body = "（12,045 字の本文）";
        let mut guard = RepeatGuard::default();

        // round 2
        guard.observe("file", &target, body);
        // round 3（並列 3 本。同じ読み直しが 1 本目に混ざる）
        guard.observe("file", &target, body);
        guard.observe("file", &other, "別の本文");
        guard.observe("file", &third, "また別の本文");

        assert!(guard.blocks("file", &target), "round 5 の 3 回目は実行しない");
        assert!(!guard.blocks("file", &other), "他の読み込みは巻き添えにしない");
    }

    /// 成功でも同じことが起きる。同じ入力に同じ出力が返るなら 3 回目に新しい
    /// 情報は無い（同梱ツールは失敗も `Ok` の本文で返すため、失敗と成功を
    /// 区別する材料がそもそも無い）。
    #[test]
    fn identical_successes_are_blocked_too() {
        let args = serde_json::json!({ "pattern": "fn main" });
        let mut guard = RepeatGuard::default();

        guard.observe("grep", &args, "src/main.rs:1: fn main() {");
        guard.observe("grep", &args, "src/main.rs:1: fn main() {");

        assert!(guard.blocks("grep", &args));
    }

    /// 結果が変われば止めない。**同じ操作が実を結んでいる**（追記が進む・
    /// 待っていた状態が変わる）ので、繰り返し自体は正当。
    ///
    /// 隣接を捨てた後もここは守る必要がある。「呼び出しごとの通算回数」で
    /// 数えると、実を結んでいる追記まで 3 回目で止まってしまう。
    #[test]
    fn a_changed_result_clears_the_count() {
        let args = serde_json::json!({ "op": "append", "path": "log.md" });
        let mut guard = RepeatGuard::default();

        guard.observe("file", &args, "1 行追記しました。");
        guard.observe("file", &args, "1 行追記しました。");
        guard.observe("file", &args, "2 行追記しました。");

        assert!(!guard.blocks("file", &args), "結果が変わったら数え直す");
        assert_eq!(guard.repeats("file", &args), 1);
    }

    /// 引数が変われば別の呼び出しとして数える。**別の場所を試している**のは
    /// 行き詰まりではない。数えは呼び出しごとに独立しているので、
    /// 一方を止めてももう一方は素通しする。
    #[test]
    fn each_argument_is_counted_independently() {
        let first = serde_json::json!({ "path": "a.md" });
        let second = serde_json::json!({ "path": "b.md" });
        let err = "読めません";
        let mut guard = RepeatGuard::default();

        guard.observe("file", &first, err);
        guard.observe("file", &first, err);
        guard.observe("file", &second, err);

        assert!(!guard.blocks("file", &second), "宛先を変えた失敗は繰り返しではない");
        assert!(guard.blocks("file", &first), "止まっている側だけを止める");
    }

    /// 引数の一致はキーの並びに依存しない（`serde_json::Value` の等価は
    /// 中身で決まる）。プロバイダが並べ替えて返しても同じ呼び出しと数える。
    #[test]
    fn argument_equality_ignores_key_order() {
        let a = serde_json::json!({ "op": "read", "path": "x.md" });
        let b = serde_json::json!({ "path": "x.md", "op": "read" });
        let err = "読めません";
        let mut guard = RepeatGuard::default();

        guard.observe("file", &a, err);
        guard.observe("file", &b, err);

        assert!(guard.blocks("file", &a), "キーの並びで別物にしない");
    }
}
