//! 登録簿。エージェント定義・モデルテンプレート・実行時統計の保持。
//!
//! ここは**同期的な純データ構造**であり、ロックも非同期も持たない。
//! 排他は [`crate::orchestrator::Orchestrator`] が `RwLock` で外側から掛ける。
//! こうしておくと登録簿の不変条件（重複禁止・トポロジー健全性）を
//! ロックの都合と切り離してテストできる。

use std::collections::BTreeMap;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::error::{CoreError, CoreResult, ErrorPayload};
use crate::llm::ChatMessage;
use crate::model::{
    AgentGroup, AgentGroupId, AgentId, AgentRole, AgentRoleId, AgentSnapshot, AgentSpec,
    AgentStatus, JudgeSpec, ModelTemplate,
    ModelTemplateId, TopologyEdge, UnknownFields,
};

/// 1 エージェントの定義と実行時状態。
#[derive(Debug)]
pub struct AgentRecord {
    /// 永続的な設定。
    pub spec: AgentSpec,
    /// 現在のライフサイクル状態。
    pub status: AgentStatus,
    /// 現在の稼働区間の開始時刻。停止中は `None`。
    pub started_at: Option<Instant>,
    /// いまの稼働で使ったトークン数。停止で 0 に戻る（[`AgentRecord::end_run`]。
    /// 下の 2 欄も同じ。通算は統計画面の `Record::Turn` が持つ）。
    pub total_tokens: u64,
    /// うち入力トークン数（プロンプト側）。
    ///
    /// キャッシュの効きを測る分母。**出力はキャッシュできない**ので、
    /// 合計を分母にすると天井が 100% にならず、どこまで取り残しているのかが
    /// 読めない。入力を分けて持てば「入力の何 % が読み取りで済んだか」になる。
    pub prompt_tokens: u64,
    /// うちプロンプトキャッシュから読まれた入力トークン数。
    ///
    /// 合計だけでは、**キャッシュが一度も効いていない状態と完全に効いている状態が
    /// 同じ数字に見える**。実機で 5 体全員が無キャッシュのまま数日走っており、
    /// 気づいたのは請求ダッシュボードのグラフからだった（failures.md #33）。
    /// 割合を画面に出せば、設定を変えた次のターンで分かる。
    pub cached_tokens: u64,
    /// **直近の LLM 呼び出し 1 回ぶん**の入力トークン（Spec 49 D1）。
    ///
    /// 上の 3 欄と違い**足し込みではなく代入**で、起動し直しても残る — 会話ペインの輪
    /// （`lastPromptTokens ÷ ModelTemplate.contextLength`）の分子。
    /// ターンの合計（`TurnRecord.prompt`）でもない — あれは全周の和で、6 周のターンでは
    /// 窓の何倍にもなる。`None` = まだ 1 度も呼び出していない（0 を番兵にしない）。
    /// `usage` が返らなかった失敗ターンでは上書きしない（前回値が残る）。
    /// 上の 3 欄と同じく揮発で、アプリの再起動で `None` に戻る（`PersistedWorld` に無い）。
    pub last_prompt_tokens: Option<u64>,
    /// 直近の失敗。
    pub last_error: Option<ErrorPayload>,
    /// 直近の会話履歴（自分の発言を含む）。
    ///
    /// これが無いと、エージェントは毎回コールドスタートになり
    /// **自分が直前に何を言ったかを知らない**。同じ入力に同じ出力を返し続け、
    /// 会話が原理的に収束しなくなる（failures.md #12）。
    ///
    /// **セッションの寿命に閉じる**（Spec 12 で変更。それ以前はプロセス寿命だった）。
    ///
    /// `sessions.redb` の `exchange` レコードから再起動時に復元される。
    /// **会話ログからは復元できない** — ここには #45 の規律で「送った文字列
    /// そのもの」（畳んだ可変文脈込み）が入り、その文字列は `Shared.log` の
    /// どこにも無い。会話ログだけ戻すと、画面は正しいのに全員が健忘症で始まる。
    ///
    /// 始め直したいときは「新規チャット」（= 新しいセッション）を使う。
    /// エージェントの起動・停止では消えない。
    pub history: Vec<ChatMessage>,
}

impl AgentRecord {
    /// 定義から停止状態のレコードを作る。
    fn new(spec: AgentSpec) -> Self {
        Self {
            spec,
            status: AgentStatus::Idle,
            started_at: None,
            total_tokens: 0,
            prompt_tokens: 0,
            cached_tokens: 0,
            last_prompt_tokens: None,
            last_error: None,
            history: Vec::new(),
        }
    }

    /// 新しい稼働を始める。
    pub fn begin_run(&mut self) {
        self.end_run();
        self.started_at = Some(Instant::now());
    }

    /// 稼働を終える。カードのトークンと稼働時間は**いまの稼働のぶん**なので 0 に戻す。
    ///
    /// ターンごとの払いは `Record::Turn` が持ち、統計画面で読める。会話の履歴と、
    /// 履歴の大きさを表す `last_prompt_tokens`（輪の分子）には触らない。
    pub fn end_run(&mut self) {
        self.started_at = None;
        self.total_tokens = 0;
        self.prompt_tokens = 0;
        self.cached_tokens = 0;
    }

    /// いまの稼働の秒数。停止中は 0。
    pub fn uptime_secs(&self) -> u64 {
        self.started_at
            .map(|started| started.elapsed().as_secs())
            .unwrap_or_default()
    }

    /// 1 往復を履歴へ積み、直近 `max_turns` 往復だけ残す。
    ///
    /// 古いほうから捨てる。長時間の稼働で履歴が際限なく伸びると、
    /// プロンプトがコンテキスト長を超えて必ず失敗するようになる。
    ///
    /// **空の発言は空のまま積まない。** 履歴の空メッセージは次のターンの
    /// リクエストに空テキストブロックとして混入し、プロバイダによっては
    /// 400 で拒否される（Anthropic の実測。failures.md #29）。往復の対を
    /// 崩すと役割の交互性が壊れるため、落とすのではなく目印へ置き換える。
    pub fn push_exchange(&mut self, received: &str, replied: &str, max_turns: usize) {
        let [user, assistant] = exchange_pair(received, replied);
        self.history.push(user);
        self.history.push(assistant);

        let limit = max_turns.saturating_mul(2);
        if limit == 0 {
            self.history.clear();
        } else if self.history.len() > limit {
            self.history.drain(..self.history.len() - limit);
        }
    }
}

/// 1 往復を [`ChatMessage`] の対（user → assistant）へ落とす。
///
/// **空の発言は空のまま積まない。** 履歴の空メッセージは次のターンのリクエストに
/// 空テキストブロックとして混入し、プロバイダによっては 400 で拒否される
/// （Anthropic の実測。failures.md #29）。往復の対を崩すと役割の交互性が壊れるため、
/// 落とすのではなく目印へ置き換える。
///
/// [`AgentRecord::push_exchange`]（実行中に積む側）と
/// [`crate::session_store::SessionStore::restore_histories`]（保存から読み戻す側）が
/// **同じ規律で組む**必要があるため、実装をここ 1 箇所に置く。分けて書くと、
/// 復元した履歴だけが空メッセージを持って次のターンで 400 になる。
pub fn exchange_pair(received: &str, replied: &str) -> [ChatMessage; 2] {
    let placeholder = "（発言なし）";
    let received = if received.trim().is_empty() { placeholder } else { received };
    let replied = if replied.trim().is_empty() { placeholder } else { replied };
    [ChatMessage::user(received), ChatMessage::assistant(replied)]
}

/// 履歴の写し `snapshot` を取った後に、今の履歴 `current` の**末尾へ積まれた**メッセージの数（Spec 77 #11）。
///
/// 写しの後に積まれる往復は末尾に付き、滑る窓（[`AgentRecord::push_exchange`]）は先頭から落とすので、
/// `current` の先頭側は `snapshot` の末尾と一致する。一致する最も短い末尾の長さを返す。何も積まれて
/// いなければ 0。`current` が写しと無関係（会話を切り替えて別の履歴になった）なら `current.len()` —
/// 何も畳まない側へ倒す。要約が畳むのは写しの分だけで、待つ間に終わったターンの往復は残すために使う。
pub(crate) fn appended_since(snapshot: &[ChatMessage], current: &[ChatMessage]) -> usize {
    (0..=current.len())
        .find(|&appended| snapshot.ends_with(&current[..current.len() - appended]))
        .unwrap_or(current.len())
}

/// 接続マップ上のノード座標。
///
/// 稼働状態と違い、再起動後にも意味が残る表示設定。座標の真実はこの型にだけ置き、
/// UI は world.json の投影として復元する。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopologyPosition {
    /// Vue Flow 座標系の横位置。
    pub x: f64,
    /// Vue Flow 座標系の縦位置。
    pub y: f64,
}

/// コアの声 — モデルへ届く文（システムプロンプト・ツール説明・System 行・封筒の語）の
/// 言語（Spec 35 の二言語化）。
///
/// **コアはこの値で分岐する**（`pick` と `match`。Spec 35 以前の doc は「分岐しない」と
/// 書いていたが、二言語化の後は嘘だった）。分岐しないのはコアのエラー文だけで、
/// あちらは日本語のまま返し UI が `ErrorPayload.code` で引いて訳す（Spec 13 の案 A）。
///
/// **2 値のまま据え置く**（Spec 74 D1）。画面の言語は 3 値の `DisplayLanguage` で、
/// 简体中文の村のコアの声は英語。保存は `world.json`（System 行が会話ログに残るので、
/// ペイン幅と同じ棚の `localStorage` には置けない）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    /// 日本語。
    Ja,
    /// 英語。
    En,
}

impl Language {
    /// ワイヤ値（`"ja"` / `"en"`）から読む。未知の値は `None`。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "ja" => Some(Language::Ja),
            "en" => Some(Language::En),
            _ => None,
        }
    }

    /// ワイヤ値。serde の `lowercase` と一致をテストで固定している。
    pub fn as_str(self) -> &'static str {
        match self {
            Language::Ja => "ja",
            Language::En => "en",
        }
    }

    /// モデルへ届く文言の二言語分岐（Spec 35 D1）。
    ///
    /// **schema の構造は 1 実装のまま、文言だけを選ぶ**ためのヘルパ。
    /// `match` を各所に書くと、Ja と En で構造（キー・型・required）が
    /// 別々にドリフトする余地が生まれる — 値の側だけをこれで選べば、
    /// 構造は 1 箇所に留まる。
    pub fn pick<'a>(self, ja: &'a str, en: &'a str) -> &'a str {
        match self {
            Language::Ja => ja,
            Language::En => en,
        }
    }
}

/// 画面の表示言語（Spec 74 D1。`settings_contract` の言語の項）。
///
/// `world.json` の `language` はこの型で読み書きし、画面・IPC・トレイが読む。
/// **コアの分岐（`pick` と `match`）はこの型を受け取らない** — 渡すのは
/// [`Self::voice`] を通した [`Language`] で、简体中文の村のコアの声は英語
/// （利用者裁定 2026-11-04）。この型の字面がコアの src に現れるのは world.rs /
/// orchestrator/settings.rs / orchestrator/bootstrap.rs の 3 ファイルだけ
/// （`tests/display_language_scope.rs` が留める）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DisplayLanguage {
    /// 日本語。
    #[serde(rename = "ja")]
    Ja,
    /// 英語。
    #[serde(rename = "en")]
    En,
    /// 简体中文。ワイヤ値は `"zh-Hans"` で `"zh"` ではない（Spec 74 D2 —
    /// 繁体字を足す日に `"zh"` がどちらを指すか読めなくなる）。
    #[serde(rename = "zh-Hans")]
    ZhHans,
}

impl DisplayLanguage {
    /// コアの声（Spec 74 D1）。**简体中文は英語**。写しはこの 1 実装だけ。
    pub fn voice(self) -> Language {
        match self {
            DisplayLanguage::Ja => Language::Ja,
            DisplayLanguage::En | DisplayLanguage::ZhHans => Language::En,
        }
    }

    /// OS のロケール文字列から確定させる（純関数 — 検出は呼び出し側の責務）。
    ///
    /// BCP 47 を `-`（POSIX の `_` も）で割り、**上から順に**評価する。大文字小文字は
    /// 区別せず、主言語は完全一致（前方一致だと `zha`（壮語）が中文に当たる）。
    ///
    /// 1. 主言語 `ja` → Ja
    /// 2. 主言語 `zh`・文字体系 `Hans` → ZhHans
    /// 3. 主言語 `zh`・文字体系 `Hant` → En
    /// 4. 主言語 `zh`・文字体系なし・地域 `TW` / `HK` / `MO` → En
    /// 5. 主言語 `zh` → ZhHans
    /// 6. それ以外と取得失敗 → En
    ///
    /// **文字体系を地域より先に見る** — 地域が先だと、香港・台湾で簡体字を選んだ
    /// macOS の `zh-Hans-HK` / `zh-Hans-TW` が英語へ倒れる。
    pub fn from_os_locale(locale: Option<&str>) -> Self {
        let Some(raw) = locale else {
            return DisplayLanguage::En;
        };
        // POSIX の `zh_CN.UTF-8` / `fr_FR@euro` の符号化と修飾子を落とす。
        let tag = raw.split(['.', '@']).next().unwrap_or("");
        let mut subtags = tag.split(['-', '_']).map(str::to_ascii_lowercase);
        match subtags.next().as_deref() {
            Some("ja") => DisplayLanguage::Ja,
            Some("zh") => {
                let rest: Vec<String> = subtags.collect();
                let script = rest
                    .iter()
                    .find(|s| s.len() == 4 && s.chars().all(|c| c.is_ascii_alphabetic()));
                match script.map(String::as_str) {
                    Some("hans") => DisplayLanguage::ZhHans,
                    Some("hant") => DisplayLanguage::En,
                    _ if rest.iter().any(|s| matches!(s.as_str(), "tw" | "hk" | "mo")) => {
                        DisplayLanguage::En
                    }
                    _ => DisplayLanguage::ZhHans,
                }
            }
            _ => DisplayLanguage::En,
        }
    }

    /// ワイヤ値（`"ja"` / `"en"` / `"zh-Hans"`）から読む。**自分が書く 3 値だけを受け付ける
    /// 閉じた集合**で、`zh-Hant` を含む知らない値は `None`（未確定の道へ。Spec 74 D2）。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "ja" => Some(DisplayLanguage::Ja),
            "en" => Some(DisplayLanguage::En),
            "zh-Hans" => Some(DisplayLanguage::ZhHans),
            _ => None,
        }
    }

    /// ワイヤ値。serde の rename と一致をテストで固定している。
    pub fn as_str(self) -> &'static str {
        match self {
            DisplayLanguage::Ja => "ja",
            DisplayLanguage::En => "en",
            DisplayLanguage::ZhHans => "zh-Hans",
        }
    }
}

/// コアの声をそのまま表示の言語として書く（`set_language(Language::Ja)` の呼び出し元 —
/// 主にテスト — を書き換えずに済ませる。Spec 74 D1）。
impl From<Language> for DisplayLanguage {
    fn from(language: Language) -> Self {
        match language {
            Language::Ja => DisplayLanguage::Ja,
            Language::En => DisplayLanguage::En,
        }
    }
}

/// 利用者の呼び名の字数上限（`user_identity_contract` 凍結 4）。
///
/// 呼び名は封筒 `【送り手: {名前}】` として**毎ターン・全宛先**に乗るので、
/// 長い名前は全ターンの固定費になる。
pub const USER_NAME_MAX_CHARS: usize = 32;

/// 委譲の待ち時間の既定・秒（Spec 44）。`askTimeoutSecs` が `None` の村で効く。
///
/// 旧既定 180 秒は「検索の重い委譲は分単位」の実測に対して短く、調査が
/// 捨てられていた（しかも相手のターンは止まらないので払いだけ発生）。
/// 輪の解放は構造（`ask_cycle_contract`）へ移したので、時計は保険として
/// 長くできる。
pub const ASK_TIMEOUT_DEFAULT_SECS: u64 = 600;
/// 委譲の待ち時間の下限・秒。未満は調節ではなく委譲の無効化（凍結 4）。
pub const ASK_TIMEOUT_MIN_SECS: u64 = 30;
/// 委譲の待ち時間の上限・秒。`run` の `timeoutSecs` の上限と同値（凍結 4）。
pub const ASK_TIMEOUT_MAX_SECS: u64 = 3600;

/// 封筒の括弧。呼び名に含めると 1 つの発話に封筒が 2 つあるように読める。
///
/// **閉じ括弧だけでは足りない**（Spec 26 凍結 5）— 攻撃経路は
/// `】\n【送り手:` なので、**開き括弧まで落とさないとラベル自体が
/// 2 つ目の封筒を生成できる**。改行は下の制御文字検査が落とす。
/// 全角の角括弧を含めるのは `［送り手: …］` が封筒に見えるため。
const USER_NAME_RESERVED: [char; 4] = ['【', '】', '［', '］'];

/// 利用者の呼び名を正規化して検証する（`user_identity_contract` 凍結 4）。
///
/// 成功したら **trim 済みの文字列**を返す。失敗したら拒否の理由を返す —
/// **理由に入力値そのものを載せない**（拒否の過程で壊れた値を再放流しない）。
///
/// 純関数として切り出してあるのは、保存経路（`set_user_name`）と読み込み経路
/// （[`World::from_persisted`] の遡及回収）の**両方が同じ述語を通す**ため。
/// 入口だけを塞ぐと、塞ぐ前に手で書かれた値がそのまま封筒へ流れる。
///
/// # 字数はコードポイントで数える
///
/// [`str::len`] は UTF-8 のバイト長なので、日本語なら**上限の 1/3 で発火する**。
/// `MAX_*_CHARS` という名前の定数を `len()` と突き合わせる誤りは、この村の査読で
/// 2 回続けて出ている（ASCII だけのテストでは通ってしまう）。
pub fn normalize_user_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("空にはできません。呼び名を消すには「既定へ戻す」を選んでください".to_owned());
    }
    if let Some(found) = name.chars().find(|c| USER_NAME_RESERVED.contains(c)) {
        return Err(format!("`{found}` は使えません（送り手の表示に使う記号です）"));
    }
    if name.chars().any(char::is_control) {
        return Err("改行や制御文字は使えません（呼び名は 1 行で表示されます）".to_owned());
    }
    // **バイト長ではなくコードポイント数**で数える（上の doc）。
    let chars = name.chars().count();
    if chars > USER_NAME_MAX_CHARS {
        return Err(format!(
            "{USER_NAME_MAX_CHARS} 字以内にしてください（現在 {chars} 字）"
        ));
    }
    Ok(name.to_owned())
}

/// 外部クライアントの名乗りが受け入れ条件を満たさないときの既定ラベル
/// （`mcp_server_contract` 凍結 6）。
pub const DEFAULT_EXTERNAL_CLIENT: &str = "external";

/// 外部 MCP クライアントの名乗りを、封筒へ入れられる形に正規化する（Spec 25）。
///
/// **検査は [`normalize_user_name`] と同じ述語**（`】`・制御文字・字数）。
/// 共有するのは述語であって処方ではない — **落ちたときは拒否ではなく既定
/// ラベルへ落とす**。`clientInfo.name` は呼び出し側が対話的に直せない値なので、
/// 拒否すると扉ごと使えなくなる（`mcp_server_contract` 凍結 6）。
///
/// 落としたことは WARN 1 行で残す。**理由だけを出し、値は出さない** —
/// [`normalize_user_name`] の理由は入力値を含まない契約なので、そのまま
/// ログへ流してよい（拒否の過程で壊れた値を再放流しない）。
pub fn normalize_client_name(raw: &str) -> String {
    match normalize_user_name(raw) {
        Ok(name) => name,
        Err(reason) => {
            crate::note!(
                "mcp client: 名乗りを `{DEFAULT_EXTERNAL_CLIENT}` として扱います（{reason}）"
            );
            DEFAULT_EXTERNAL_CLIENT.to_owned()
        }
    }
}

/// 永続化される世界の状態。
///
/// `Instant` は直列化できないため、保存対象は定義とテンプレートのみ。
/// 稼働時間の累積はプロセス寿命に閉じる（再起動でリセットされる）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedWorld {
    /// エージェント定義。
    #[serde(default)]
    pub agents: Vec<AgentSpec>,
    /// モデルテンプレート。
    #[serde(default)]
    pub model_templates: Vec<ModelTemplate>,
    /// 接続マップ上のノード座標。表示設定なので AgentSpec には含めない。
    #[serde(default)]
    pub topology_positions: BTreeMap<AgentId, TopologyPosition>,
    /// トークン予算の天井（Spec 11。実効トークン建て・村レベル）。
    ///
    /// `None` = 天井なし / `Some(n)` = 天井あり。**0 のマジック値は使わない** —
    /// `Some(0)` は読み込みで `None` へ正規化される。既定 `Some(1_000_000)` を
    /// 書くのは新規 world.json の作成時だけ（既存の村の挙動を黙って変えない）。
    /// `rename_all = camelCase` によりファイル上は `tokenBudget`（個別 rename 不要）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_budget: Option<u64>,
    /// 委譲（`ask_*` / `plan`）で相手の答えを待つ上限・秒（Spec 44）。
    ///
    /// `None` = 既定 600 秒。**既定はここではなく [`World::ask_timeout`] の
    /// 1 箇所に住む**（二重定義を作らない — `OrchestratorConfig` の欄は
    /// Spec 44 で撤去した）。範囲検査（30..=3600）は保存の入口
    /// （`Orchestrator::set_ask_timeout`）が担い、読み込みは範囲外も
    /// そのまま持つ — 手編集の値で world.json が開けなくなるのは罰が重すぎる
    /// （`tokenBudget` の `Some(0)` と同じ判断。範囲外は読みで既定へ倒す）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask_timeout_secs: Option<u64>,
    /// 束ねの既定の検証役（Spec 53 — `plan_verifier_contract`）。`None` = なし。
    ///
    /// **削除済みの個体を指していても値は落とさない**（掃除しない）が、
    /// 読み出し（[`World::default_verifier`]）は `None` として返す — 検証役が
    /// 消えたら「なし」と同じ挙動になるのが契約（凍結 6）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_verifier: Option<AgentId>,
    /// 次の候補を作るテンプレート（Spec 90 — `next_steps_contract` S90-9）。`None` = 使わない。
    ///
    /// 消えたテンプレートを指していても値は落とさず、読み出し（[`World::next_steps_template`]）が
    /// `None` を返す（`default_verifier` と同じ形）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_steps_template: Option<ModelTemplateId>,
    /// 画面の表示言語（Spec 13 / Spec 74。`"ja"` / `"en"` / `"zh-Hans"`）。読むのは
    /// [`DisplayLanguage::parse`]。
    ///
    /// **生の文字列で受ける**（`tokenBudget` の `Some(0)` と同じ判断） —
    /// 手編集の未知の値で world.json が開けなくなるのは罰が重すぎる。
    /// 解釈と正規化は [`World::from_persisted`] が担い、不正値は「未確定」として
    /// 起動時に OS から確定し直される。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// 利用者の呼び名（Spec 19。`None` = 未設定 = 封筒は既定の「ユーザー」）。
    ///
    /// **村の共有物なので `world.json` に住む** — 封筒 `【送り手: {名前}】` は
    /// `AgentRecord.history` と `session_store` の両方へ**文字列そのもの**として
    /// 入るので、`language` と同じ理由で `localStorage` には置けない。
    ///
    /// **生の文字列で受ける**（`language` と同じ判断）。手編集で書式が壊れていても
    /// `world.json` ごと開けなくなるのは罰が重すぎる。検証と正規化は
    /// [`World::from_persisted`] が [`normalize_user_name`] を通して担う。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_name: Option<String>,
    /// 役職（Spec 14）。エージェントの雛形と、場に見えるラベル。
    ///
    /// **村の共有物**なので `world.json` に住む — 村を配ると役職も付いて回る。
    /// `#[serde(default)]` なので、役職を 1 つも持たない既存の村もそのまま開く。
    #[serde(default)]
    pub roles: Vec<AgentRole>,
    /// グループ（Spec 51）。配列順が見出しの並び（作成順に積み、`reorder_groups` で並べ替える）。**旧版のバイナリで村を
    /// 開くと未知の欄として消える**（`failures.md` #112 — `default` は「欠けても読める」
    /// だけ）。
    #[serde(default)]
    pub groups: Vec<AgentGroup>,
    /// 判断特化のエージェント（Spec 62・`judge_contract`）。問いと規則は
    /// `judges/<id>/judge.toml` に住み、ここには ID・表示名・並びだけを持つ。
    /// **判断役を知らない旧版で開くと**、配列は [`UnknownFields`] で書き戻るが、
    /// サーヴァント → 判断役の線と判断役の座標は [`World::from_persisted`] の `known` に
    /// 入らないので読み込みで捨てられる（直せないので配布のノートに書く）。
    #[serde(default)]
    pub judges: Vec<JudgeSpec>,
    /// 外部からの依頼を受ける窓口（Spec 25。`None` = 未設定）。
    ///
    /// **村の内容物なので `world.json` に住む** — どの個体が窓口かは村ごとに
    /// 違う（進行役はトポロジーの帰結であって固定の役ではない）。サーバーの
    /// ON/OFF・ポート・トークンは**アプリの設定**なので
    /// `{app_data_dir}/mcp_server.json` 側にあり、置き場が割れるのは正しい
    /// （#52 の境界「村の内容物か、アプリの設定か」）。**この分離の帰結として
    /// 村を配っても扉は開かない**（配るのは workspace だけ）。
    ///
    /// **削除済みのエージェントを指していても落とさない。** 読み出し側が
    /// 「窓口が見つからない」と報告するほうが、黙って「未設定」へ化けるより
    /// 診断になる（役職 `role_id` と同じ読み時解決）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reception: Option<AgentId>,
    /// 外部クライアントの呼び名（Spec 25。`None` = 未設定 = 名乗りをそのまま使う）。
    ///
    /// **村の共有物なので `world.json` に住む** — 呼び名と同じ理由で、封筒
    /// `【送り手: {名前}（外部クライアント）】` は履歴と `session_store` の
    /// 両方へ**文字列そのもの**として焼き付く。
    ///
    /// **設定すると、モデルが読む名前が自己申告から人が決めた値へ変わる** —
    /// `clientInfo.name` は攻撃者が書ける唯一の経路（`mcp_server_contract`
    /// 凍結 6）なので、**設定はその経路を閉じる側に効く**。
    ///
    /// 検証と正規化は [`World::from_persisted`] が [`normalize_user_name`] を
    /// 通して担う（呼び名と**同じ述語** — 封筒の制約が同じだから）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_name: Option<String>,
    /// この版が知らない最上位の欄（[`UnknownFields`]。`failures.md` #112）。
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// 登録簿本体。
#[derive(Debug, Default)]
pub struct World {
    agents: BTreeMap<AgentId, AgentRecord>,
    templates: BTreeMap<ModelTemplateId, ModelTemplate>,
    topology_positions: BTreeMap<AgentId, TopologyPosition>,
    /// トークン予算の天井（Spec 11）。意味論は [`PersistedWorld::token_budget`]。
    token_budget: Option<u64>,
    /// 委譲の待ち時間・秒（Spec 44）。意味論は [`PersistedWorld::ask_timeout_secs`]。
    ask_timeout_secs: Option<u64>,
    /// 束ねの既定の検証役（Spec 53）。意味論は [`PersistedWorld::default_verifier`]。
    default_verifier: Option<AgentId>,
    /// 次の候補を作るテンプレート（Spec 90）。意味論は [`PersistedWorld::next_steps_template`]。
    next_steps_template: Option<ModelTemplateId>,
    /// UI の表示言語（Spec 13）。`None` = 未確定（起動時に OS から確定される）。
    language: Option<DisplayLanguage>,
    /// 利用者の呼び名（Spec 19）。意味論は [`PersistedWorld::user_name`]。
    /// **ここに入るのは検証を通った値だけ**（読み込みでも保存でも同じ述語を通す）。
    user_name: Option<String>,
    /// 役職（Spec 14）。意味論は [`PersistedWorld::roles`]。
    roles: BTreeMap<AgentRoleId, AgentRole>,
    /// グループ（Spec 51）。`Vec` なのは**配列順が見出しの並び**だから
    /// （役職は順序を持たないので `BTreeMap`）。意味論は [`PersistedWorld::groups`]。
    groups: Vec<AgentGroup>,
    /// 判断特化のエージェント（Spec 62）。**ID はサーヴァントと同じ名前空間**で、
    /// `agents` と鍵が重ならない（登録で拒否し、読み込みでは判断役の側を落とす）。
    judges: BTreeMap<AgentId, JudgeSpec>,
    /// 外部からの依頼を受ける窓口（Spec 25）。意味論は [`PersistedWorld::reception`]。
    reception: Option<AgentId>,
    /// 外部クライアントの呼び名（Spec 25）。意味論は [`PersistedWorld::external_name`]。
    /// **ここに入るのは検証を通った値だけ**（読み込みでも保存でも同じ述語）。
    external_name: Option<String>,
    /// この版が知らない最上位の欄。意味論は [`PersistedWorld::unknown`]。
    unknown: UnknownFields,
}

impl World {
    /// 空の登録簿を作る。
    pub fn new() -> Self {
        Self::default()
    }

    /// 永続化された状態から復元する。
    ///
    /// 復元時にトポロジーの健全性を検査し、**未登録先への接続は黙って落とす**。
    /// 保存後に相手が削除された場合に、ファイルを開けなくなるほうが害が大きい。
    pub fn from_persisted(persisted: PersistedWorld) -> Self {
        let servants: Vec<AgentId> = persisted.agents.iter().map(|s| s.id.clone()).collect();
        // 判断役も線と座標の相手として知る（Spec 62 — 知らないと再起動のたびに
        // サーヴァント → 判断役の線と判断役の座標が消える）。**サーヴァントと ID が
        // 重なる判断役は落とす** — 手編集でしか作れない形で、残すと配送先が一意でなくなる。
        let mut judges: BTreeMap<AgentId, JudgeSpec> = BTreeMap::new();
        for judge in persisted.judges {
            if servants.contains(&judge.id) || judges.contains_key(&judge.id) || !judge.id.is_safe() {
                crate::note!("judge: 保存された判断役 `{}` を読み込みません（ID の重複か不正）", judge.id);
                continue;
            }
            judges.insert(judge.id.clone(), judge);
        }
        let known: Vec<AgentId> = servants.iter().cloned().chain(judges.keys().cloned()).collect();

        let mut world = Self::new();
        // Some(0) は「即打ち切りの村」ではなく不正値 — None（天井なし）へ倒す
        // （token_budget 契約の ceiling。0 のマジック値を作らない）。
        world.token_budget = match persisted.token_budget {
            Some(0) => {
                crate::note!("token budget: tokenBudget=0 は不正値のため天井なしとして扱います");
                None
            }
            other => other,
        };
        // 範囲外は既定へ倒す（Spec 44 凍結 4 の範囲は保存の入口が守る側で、
        // 手編集の値では開けなくしない。0 のマジック値も作らない）。
        world.ask_timeout_secs = match persisted.ask_timeout_secs {
            Some(secs) if !(ASK_TIMEOUT_MIN_SECS..=ASK_TIMEOUT_MAX_SECS).contains(&secs) => {
                crate::note!(
                    "ask timeout: askTimeoutSecs={secs} は範囲外（{ASK_TIMEOUT_MIN_SECS}..={ASK_TIMEOUT_MAX_SECS}）のため既定 {ASK_TIMEOUT_DEFAULT_SECS} 秒として扱います"
                );
                None
            }
            other => other,
        };
        // 未知の言語コードは「未確定」へ倒す（起動時に OS から確定し直される —
        // 黙って既知の値のどれかへ貼り付けるより、未確定と同じ道を通すほうが
        // 手編集した人の意図（何かを変えたかった）に近い挙動になる）。
        world.language = match persisted.language.as_deref() {
            Some(raw) => {
                let parsed = DisplayLanguage::parse(raw);
                if parsed.is_none() {
                    crate::note!(
                        "language: `{raw}` は未知の値のため未確定として扱います（ja / en / zh-Hans のみ）"
                    );
                }
                parsed
            }
            None => None,
        };
        // 手編集で書式が壊れた呼び名は落とす（未設定へ倒す）。**入口を塞ぐだけでは
        // 足りない** — 塞ぐ前に書かれた値はそのまま封筒へ流れる。api_key_env の
        // 事故の処方 (2)「読み込み時に不正値を落とす」の写し。
        //
        // **ファイルへは書き戻さない。** 呼び名は秘密ではないので、ディスクに残る
        // 害は「起動のたびに WARN が出る」だけで、むしろ手で直す手掛かりになる
        // （api_key_env が書き戻しを要したのは、残るのが秘密だったから）。
        // 次に何かを保存した時点で to_persisted が None を書いて消える。
        world.user_name = match persisted.user_name.as_deref() {
            Some(raw) => match normalize_user_name(raw) {
                Ok(name) => Some(name),
                Err(reason) => {
                    // **理由だけを出し、値は出さない**（拒否の過程で再放流しない）。
                    crate::note!("user name: 保存された呼び名を未設定として扱います（{reason}）");
                    None
                }
            },
            None => None,
        };
        // **窓口は検査せずそのまま読む**（役職と同じ判断）。指す先が消えていても
        // 落とさない — 読み出し側が「窓口が見つからない」と報告するほうが、
        // 「未設定」へ黙って化けるより診断になる。
        world.reception = persisted.reception.clone();
        // 既定の検証役も検査せずそのまま持つ（削除済みの判定は読み出しが行う）。
        world.default_verifier = persisted.default_verifier.clone();
        world.next_steps_template = persisted.next_steps_template.clone();
        // 外部クライアントの呼び名も呼び名と同じ扱い（手編集で壊れた値は落とす）。
        world.external_name = match persisted.external_name.as_deref() {
            Some(raw) => match normalize_user_name(raw) {
                Ok(name) => Some(name),
                Err(reason) => {
                    crate::note!(
                        "external name: 保存された呼び名を未設定として扱います（{reason}）"
                    );
                    None
                }
            },
            None => None,
        };
        // 知らない欄は解釈せずそのまま持ち、to_persisted で書き戻す（#112）。
        world.unknown = persisted.unknown;
        world.topology_positions = persisted.topology_positions.clone();
        for template in persisted.model_templates {
            world.templates.insert(template.id.clone(), template);
        }
        // 役職は**検査せずそのまま読む**。壊れた役職があっても world.json が
        // 開けなくなるほうが害が大きいのはテンプレートと同じ。加えて、
        // 役職を指す role_id が引けなくても**サーヴァントの動作は変わらない**
        // （設定の中身は作成時にコピー済み）ので、孤児の掃除も要らない。
        // 表示側が「引けなければ表示ごと省く」で受ける（role_contract 凍結 5）。
        for role in persisted.roles {
            world.roles.insert(role.id.clone(), role);
        }
        // グループも検査せずそのまま読む。引けない group_id は無所属として描かれる
        // （group_contract 凍結 3）ので、孤児の掃除も要らない。
        world.groups = persisted.groups;
        world.judges = judges;
        for mut spec in persisted.agents {
            spec.connected_agents
                .retain(|target| *target != spec.id && known.contains(target));
            // 意図的に register_agent を通さない: 表示名の重複検査（書き込み時は
            // 拒否）を読み込みには適用しない。過去に作られた重複で world.json が
            // 開けなくなるのは、検査の目的（新しい重複を作らない）を超える罰になる。
            world.agents.insert(spec.id.clone(), AgentRecord::new(spec));
        }
        world
            .topology_positions
            .retain(|id, _| known.contains(id));
        world
    }

    /// 永続化用の表現へ落とす。
    pub fn to_persisted(&self) -> PersistedWorld {
        PersistedWorld {
            agents: self.agents.values().map(|r| r.spec.clone()).collect(),
            model_templates: self.templates.values().cloned().collect(),
            topology_positions: self.topology_positions.clone(),
            token_budget: self.token_budget,
            ask_timeout_secs: self.ask_timeout_secs,
            default_verifier: self.default_verifier.clone(),
            next_steps_template: self.next_steps_template.clone(),
            language: self.language.map(|l| l.as_str().to_string()),
            user_name: self.user_name.clone(),
            roles: self.roles.values().cloned().collect(),
            groups: self.groups.clone(),
            judges: self.judges(),
            reception: self.reception.clone(),
            external_name: self.external_name.clone(),
            unknown: self.unknown.clone(),
        }
    }

    /// 外部クライアントの呼び名（Spec 25）。`None` = 未設定。
    ///
    /// 未設定のときの表示・封筒は**呼び出し側の名乗り**（`Endpoint::External`
    /// の `client`）へ落ちる。落ち先は呼び出し側が持っているので、ここでは返さない。
    pub fn external_name(&self) -> Option<&str> {
        self.external_name.as_deref()
    }

    /// 外部クライアントの呼び名を差し替える。`None` で未設定へ戻す。
    ///
    /// # Errors
    /// 書式が受け入れ条件を満たさない場合 [`CoreError::InvalidUserName`]。
    ///
    /// **利用者の呼び名と同じエラーを返す。** 制約も理由の文面も同一
    /// （封筒へ入る値という一点で決まる）で、エラーは編集中の欄の隣に出るので、
    /// 名詞だけが違う変種を増やしても人の次の手は変わらない。
    pub fn set_external_name(&mut self, name: Option<&str>) -> CoreResult<()> {
        self.external_name = match name {
            Some(raw) => Some(
                normalize_user_name(raw)
                    .map_err(|reason| CoreError::InvalidUserName { reason })?,
            ),
            None => None,
        };
        Ok(())
    }

    /// 外部からの依頼を受ける窓口（Spec 25）。`None` = 未設定。
    ///
    /// **存在検査はしない** — 指す先が消えていても値をそのまま返し、
    /// 「見つからない」の報告は呼び出し側が担う（読み時解決）。
    pub fn reception(&self) -> Option<&AgentId> {
        self.reception.as_ref()
    }

    /// 窓口を差し替える。`None` で未設定へ戻す。
    ///
    /// # Errors
    /// 指定したエージェントが未登録の場合 [`CoreError::AgentNotFound`]。
    /// **書き込みの入口でだけ確かめる** — 予定の登録（`create_schedule`）と
    /// 同じ形で、「呼ばれるまで誰も気づかない設定」を作らせない。
    /// **拒否したときは 1 バイトも変更しない。**
    pub fn set_reception(&mut self, agent_id: Option<&AgentId>) -> CoreResult<()> {
        self.reception = match agent_id {
            Some(id) => {
                self.agent(id)?;
                Some(id.clone())
            }
            None => None,
        };
        Ok(())
    }

    /// トークン予算の天井（実効トークン建て）。`None` = 天井なし。
    pub fn token_budget(&self) -> Option<u64> {
        self.token_budget
    }

    /// トークン予算の天井を差し替える（新規 world.json への既定値書き込み用）。
    pub fn set_token_budget(&mut self, ceiling: Option<u64>) {
        self.token_budget = ceiling;
    }

    /// 委譲（`ask_*` / `plan`）で相手の答えを待つ上限（Spec 44）。
    ///
    /// **既定 600 秒はこの 1 箇所に住む**（凍結 4 — `OrchestratorConfig` の
    /// 欄は撤去済みで、二重定義を作らない）。
    pub fn ask_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.ask_timeout_secs.unwrap_or(ASK_TIMEOUT_DEFAULT_SECS))
    }

    /// 保存されている生の値（`None` = 既定）。設定画面の表示用。
    pub fn ask_timeout_secs(&self) -> Option<u64> {
        self.ask_timeout_secs
    }

    /// 委譲の待ち時間を差し替える。範囲検査は保存の入口
    /// （`Orchestrator::set_ask_timeout`）が担う。
    pub fn set_ask_timeout_secs(&mut self, secs: Option<u64>) {
        self.ask_timeout_secs = secs;
    }

    /// 束ねの既定の検証役（Spec 53）。**指す個体が削除されていれば `None`**
    /// （`plan_verifier_contract` 凍結 6 — 検証役が消えたら「なし」と同じ挙動）。
    pub fn default_verifier(&self) -> Option<&AgentId> {
        self.default_verifier
            .as_ref()
            .filter(|id| self.agents.contains_key(*id))
    }

    /// 既定の検証役を差し替える。`None` で「なし」へ戻す。
    ///
    /// # Errors
    /// 指定したエージェントが未登録の場合 [`CoreError::AgentNotFound`]
    /// （書き込みの入口でだけ確かめる — `set_reception` と同じ形）。
    /// **拒否したときは 1 バイトも変更しない。**
    pub fn set_default_verifier(&mut self, agent_id: Option<&AgentId>) -> CoreResult<()> {
        self.default_verifier = match agent_id {
            Some(id) => {
                self.agent(id)?;
                Some(id.clone())
            }
            None => None,
        };
        Ok(())
    }

    /// 次の候補を作るテンプレート（Spec 90 S90-9）。**引けない id と、ツールを使わない
    /// テンプレートは「使わない」と同じ**（候補は道具で受け取る）。
    pub fn next_steps_template(&self) -> Option<&ModelTemplate> {
        self.next_steps_template
            .as_ref()
            .and_then(|id| self.templates.get(id))
            .filter(|template| template.use_tools)
    }

    /// 次の候補を作るテンプレートを差し替える。`None` で「使わない」へ戻す。
    ///
    /// # Errors
    /// 登録の無い id は [`CoreError::ModelTemplateNotFound`]、ツールを使わないテンプレートは
    /// [`CoreError::InvalidNextStepsTemplate`]。**拒否したときは 1 バイトも変更しない。**
    pub fn set_next_steps_template(&mut self, id: Option<&ModelTemplateId>) -> CoreResult<()> {
        if let Some(id) = id {
            let template = self.template(id)?;
            if !template.use_tools {
                return Err(CoreError::InvalidNextStepsTemplate { name: template.name.clone() });
            }
        }
        self.next_steps_template = id.cloned();
        Ok(())
    }

    /// コアの声（[`DisplayLanguage::voice`] を通した値。简体中文の村は英語）。
    /// `None` = 未確定（起動時の確定前だけ観測される）。モデルへ届く文の分岐はこちらを読む。
    pub fn language(&self) -> Option<Language> {
        self.language.map(DisplayLanguage::voice)
    }

    /// 画面の表示言語（Spec 74 D1）。`None` = 未確定。画面・IPC・トレイが読む。
    pub fn display_language(&self) -> Option<DisplayLanguage> {
        self.language
    }

    /// 表示言語を確定させる。`Language` も受け取る（[`From`] — 呼び出し元を書き換えない）。
    pub fn set_language(&mut self, language: impl Into<DisplayLanguage>) {
        self.language = Some(language.into());
    }

    /// 利用者の呼び名。`None` = 未設定（封筒は既定の「ユーザー」になる）。
    pub fn user_name(&self) -> Option<&str> {
        self.user_name.as_deref()
    }

    /// 利用者の呼び名を差し替える。`None` で既定へ戻す。
    ///
    /// # Errors
    /// 書式が受け入れ条件を満たさない場合 [`CoreError::InvalidUserName`]。
    /// **拒否したときは 1 バイトも変更しない**（「保存したのに別の値になる」を作らない）。
    pub fn set_user_name(&mut self, name: Option<&str>) -> CoreResult<()> {
        self.user_name = match name {
            Some(raw) => Some(
                normalize_user_name(raw)
                    .map_err(|reason| CoreError::InvalidUserName { reason })?,
            ),
            None => None,
        };
        Ok(())
    }

    // ---- エージェント -------------------------------------------------------

    /// 表示名が他のエージェントと衝突していないか。
    ///
    /// **表示名は会話・束ね・入退室通知・顔ぶれの語彙**であり、重複すると
    /// それら全部が「どちらの話か」を失う。ID の一意性は map の鍵で構造的に
    /// 保たれるが、名前はただのフィールドなので、書き込みの入口で確かめる。
    ///
    /// 判定は完全一致（trim 後）。全角/半角の正規化まではしない —
    /// 「ロボットくん1号」と「ロボットくん１号」を同一視する規則は、
    /// どこまで畳むかの線引きが恣意的になり、利用者の意図した区別を潰しうる。
    fn name_taken(&self, name: &str, excluding: &AgentId) -> bool {
        let name = name.trim();
        // **判断役の表示名もまたぐ**（Spec 62）。ツールの説明文・判定の行・地図で
        // 名前が 2 つの一覧をまたいで並ぶので、同名があると誰のことか読めない。
        self.agents
            .iter()
            .any(|(id, record)| id != excluding && record.spec.name.trim() == name)
            || self
                .judges
                .iter()
                .any(|(id, judge)| id != excluding && judge.name.trim() == name)
    }

    /// ID がサーヴァントか判断役のどちらかに使われているか（Spec 62 — 名前空間は 1 つ）。
    fn id_taken(&self, id: &AgentId) -> bool {
        self.agents.contains_key(id) || self.judges.contains_key(id)
    }

    /// エージェントを登録する。
    ///
    /// # Errors
    /// - ID が既に使われている場合 [`CoreError::DuplicateAgent`]
    /// - 表示名が既に使われている場合 [`CoreError::DuplicateAgentName`]
    /// - ID がパスとして安全でない場合 [`CoreError::UnsafeIdentifier`]
    /// - 参照するモデルテンプレートが無い場合 [`CoreError::ModelTemplateNotFound`]
    /// - 接続先が不正な場合 [`CoreError::InvalidTopology`]
    pub fn register_agent(&mut self, spec: AgentSpec) -> CoreResult<()> {
        if !spec.id.is_safe() {
            return Err(CoreError::UnsafeIdentifier {
                value: spec.id.to_string(),
            });
        }
        if self.id_taken(&spec.id) {
            return Err(CoreError::DuplicateAgent(spec.id.to_string()));
        }
        if self.name_taken(&spec.name, &spec.id) {
            return Err(CoreError::DuplicateAgentName(spec.name.clone()));
        }
        if !self.templates.contains_key(&spec.model_template_id) {
            return Err(CoreError::ModelTemplateNotFound(
                spec.model_template_id.to_string(),
            ));
        }
        self.validate_connections(&spec.id, &spec.connected_agents)?;

        self.agents.insert(spec.id.clone(), AgentRecord::new(spec));
        Ok(())
    }

    /// エージェント定義を差し替える。統計と稼働状態は保持する。
    pub fn update_agent(&mut self, mut spec: AgentSpec) -> CoreResult<()> {
        if !self.agents.contains_key(&spec.id) {
            return Err(CoreError::AgentNotFound(spec.id.to_string()));
        }
        // 改名も同じ入口で守る。登録時だけ確かめると、重複は改名経由で必ず入る
        // （外部が書いたデータの転送層では、除外リストは必ずもう一度落ちる —
        // failures.md #30 と同じ形の穴を、時間差で作らない）。
        if self.name_taken(&spec.name, &spec.id) {
            return Err(CoreError::DuplicateAgentName(spec.name.clone()));
        }
        if !self.templates.contains_key(&spec.model_template_id) {
            return Err(CoreError::ModelTemplateNotFound(
                spec.model_template_id.to_string(),
            ));
        }
        self.validate_connections(&spec.id, &spec.connected_agents)?;

        if let Some(record) = self.agents.get_mut(&spec.id) {
            // 画面は知っている欄だけで組み直して送る。未知の欄は既存の側から引き継ぐ（#112）。
            spec.unknown = std::mem::take(&mut record.spec.unknown);
            record.spec = spec;
        }
        Ok(())
    }

    /// エージェントを削除し、他エージェントからの参照も同時に外す。
    ///
    /// 参照の掃除を怠ると、削除済みの相手へ送ろうとする経路が残る。
    /// 削除は「消す」だけでなく「参照を回収する」まで含めて 1 操作。
    pub fn remove_agent(&mut self, id: &AgentId) -> CoreResult<()> {
        if self.agents.remove(id).is_none() {
            return Err(CoreError::AgentNotFound(id.to_string()));
        }
        self.topology_positions.remove(id);
        for record in self.agents.values_mut() {
            record.spec.connected_agents.retain(|target| target != id);
        }
        Ok(())
    }

    /// 接続マップの座標を返す。未配置のエージェントは UI が自動配置する。
    pub fn topology_positions(&self) -> BTreeMap<AgentId, TopologyPosition> {
        self.topology_positions.clone()
    }

    /// 接続マップ上の 1 ノードの座標を保存する。
    pub fn set_topology_position(
        &mut self,
        id: &AgentId,
        position: TopologyPosition,
    ) -> CoreResult<()> {
        // 判断役も地図に置く（Spec 62 — 座標の鍵は同じ名前空間）。
        if !self.judges.contains_key(id) {
            self.agent(id)?;
        }
        self.topology_positions.insert(id.clone(), position);
        Ok(())
    }

    /// 接続マップの複数ノードの座標をまとめて保存する（地図の「重なりをほどく」）。
    ///
    /// **全部の id を先に検査してから書く。** 途中の 1 件で落ちたとき、前の何件かだけが
    /// 動いた配置を残さない（1 件ずつ書くと、ほどいた途中の形が地図に出る）。
    pub fn set_topology_positions(
        &mut self,
        positions: &BTreeMap<AgentId, TopologyPosition>,
    ) -> CoreResult<()> {
        for id in positions.keys() {
            if !self.judges.contains_key(id) {
                self.agent(id)?;
            }
        }
        for (id, position) in positions {
            self.topology_positions.insert(id.clone(), *position);
        }
        Ok(())
    }

    /// 接続先を差し替える。
    pub fn set_connections(&mut self, id: &AgentId, targets: Vec<AgentId>) -> CoreResult<()> {
        self.validate_connections(id, &targets)?;
        let record = self
            .agents
            .get_mut(id)
            .ok_or_else(|| CoreError::AgentNotFound(id.to_string()))?;
        record.spec.connected_agents = targets;
        Ok(())
    }

    /// 表示順を与えられた並びで振り直す。列挙に無い ID は末尾へ回す。
    pub fn reorder(&mut self, order: &[AgentId]) {
        for (index, id) in order.iter().enumerate() {
            if let Some(record) = self.agents.get_mut(id) {
                record.spec.order = index as u32;
            }
        }
        let tail = order.len() as u32;
        for record in self.agents.values_mut() {
            if !order.contains(&record.spec.id) {
                record.spec.order = tail;
            }
        }
    }

    /// レコードを借用する。
    pub fn agent(&self, id: &AgentId) -> CoreResult<&AgentRecord> {
        self.agents
            .get(id)
            .ok_or_else(|| CoreError::AgentNotFound(id.to_string()))
    }

    /// レコードを可変借用する。
    pub fn agent_mut(&mut self, id: &AgentId) -> CoreResult<&mut AgentRecord> {
        self.agents
            .get_mut(id)
            .ok_or_else(|| CoreError::AgentNotFound(id.to_string()))
    }

    /// 登録済みエージェント数。
    pub fn agent_count(&self) -> usize {
        self.agents.len()
    }

    /// 全エージェントの会話履歴をクリアする（新規チャット。Spec 03）。
    ///
    /// 触るのは `history` だけ — 稼働状態・累積統計はエージェントの属性で
    /// あって会話の属性ではない。
    pub fn clear_histories(&mut self) {
        for record in self.agents.values_mut() {
            record.history.clear();
        }
    }

    /// 村の全個体の id → 表示名（Spec 55。`ToolContext::agent_names` へ渡す）。
    /// 並びは id 順（`BTreeMap` の順）で、同じ村なら呼ぶたびに同じ。
    pub fn agent_names(&self) -> Vec<(AgentId, String)> {
        self.agents
            .values()
            .map(|record| (record.spec.id.clone(), record.spec.name.clone()))
            .collect()
    }

    /// 表示順に並べた UI 向けスナップショット。
    pub fn snapshots(&self) -> Vec<AgentSnapshot> {
        let mut list: Vec<AgentSnapshot> = self.agents.values().map(|r| self.snapshot_of(r)).collect();
        list.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.id.cmp(&b.id)));
        list
    }

    /// 単一エージェントのスナップショット。
    pub fn snapshot(&self, id: &AgentId) -> CoreResult<AgentSnapshot> {
        Ok(self.snapshot_of(self.agent(id)?))
    }

    fn snapshot_of(&self, record: &AgentRecord) -> AgentSnapshot {
        AgentSnapshot {
            id: record.spec.id.clone(),
            name: record.spec.name.clone(),
            // テンプレートが失われていても一覧描画を止めない。欠落は表示で見せる。
            model: self
                .templates
                .get(&record.spec.model_template_id)
                .map_or_else(|| "<unknown>".to_owned(), |t| t.model.clone()),
            model_template_id: record.spec.model_template_id.clone(),
            status: record.status,
            uptime_secs: record.uptime_secs(),
            total_tokens: record.total_tokens,
            prompt_tokens: record.prompt_tokens,
            cached_tokens: record.cached_tokens,
            last_prompt_tokens: record.last_prompt_tokens,
            rag_sources: record.spec.rag_sources.clone(),
            connected_agents: record.spec.connected_agents.clone(),
            order: record.spec.order,
            work_dir: record.spec.work_dir.clone(),
            max_tool_iterations: record.spec.max_tool_iterations,
            enabled_tools: record.spec.enabled_tools.clone(),
            hears_room_log: record.spec.hears_room_log,
            allow_handoff: record.spec.allow_handoff,
            allow_plan: record.spec.allow_plan,
            uses_blackboard: record.spec.uses_blackboard,
            allow_goal_suggestions: record.spec.allow_goal_suggestions,
            plan_review: record.spec.plan_review,
            batch_start: record.spec.batch_start,
            skills: record.spec.skills.clone(),
            role_id: record.spec.role_id.clone(),
            group_id: record.spec.group_id.clone(),
            last_error: record.last_error.clone(),
        }
    }

    /// トポロジーの全辺。Vue Flow のエッジ生成に使う。
    pub fn edges(&self) -> Vec<TopologyEdge> {
        self.agents
            .values()
            .flat_map(|record| {
                record
                    .spec
                    .connected_agents
                    .iter()
                    .map(move |target| TopologyEdge {
                        source: record.spec.id.clone(),
                        target: target.clone(),
                    })
            })
            .collect()
    }

    /// 指定エージェントの接続先を複製して返す。
    pub fn connections_of(&self, id: &AgentId) -> CoreResult<Vec<AgentId>> {
        Ok(self.agent(id)?.spec.connected_agents.clone())
    }

    /// 接続関係の健全性を検査する。
    ///
    /// 弾くのは自己ループと未登録先への接続だけ。**循環は許す** —
    /// エージェント同士が往復するのはこのシステムの目的そのものであり、
    /// 無限往復は転送回数の上限（hop）で止めるのが正しい層。
    fn validate_connections(&self, owner: &AgentId, targets: &[AgentId]) -> CoreResult<()> {
        for target in targets {
            if target == owner {
                return Err(CoreError::InvalidTopology {
                    reason: format!("エージェント `{owner}` が自分自身に接続しています"),
                });
            }
            // 判断役へも線を引ける（Spec 62。サーヴァント → 判断役）。判断役から出る線は
            // ここを通らない — 正本は judge.toml の to で、保存しない。
            if !self.id_taken(target) {
                return Err(CoreError::InvalidTopology {
                    reason: format!("接続先 `{target}` は登録されていません"),
                });
            }
        }
        Ok(())
    }

    // ---- モデルテンプレート -------------------------------------------------

    /// テンプレートを登録または更新する。
    ///
    /// 秘密の書式検査はもう要らない。[`ModelTemplate`] に秘密を置ける場所が無く、
    /// 実値は OS の資格情報ストアにしか入らないため、
    /// この経路を通って平文の設定ファイルへ秘密が入ることは構造上ありえない。
    pub fn upsert_template(&mut self, mut template: ModelTemplate) {
        template.pin_local_model();
        // 既存を差し替えるときは、未知の欄を既存の側から引き継ぐ（#112）。
        if let Some(existing) = self.templates.get_mut(&template.id) {
            template.unknown = std::mem::take(&mut existing.unknown);
        }
        self.templates.insert(template.id.clone(), template);
    }

    /// テンプレートを削除する。
    ///
    /// # Errors
    /// 参照中のエージェントが 1 体でも居れば [`CoreError::InvalidTopology`] で拒否する。
    /// 参照を残したまま消せると、そのエージェントは起動した瞬間に必ず失敗する。
    pub fn remove_template(&mut self, id: &ModelTemplateId) -> CoreResult<()> {
        let referencing: Vec<String> = self
            .agents
            .values()
            .filter(|r| r.spec.model_template_id == *id)
            .map(|r| r.spec.name.clone())
            .collect();

        if !referencing.is_empty() {
            return Err(CoreError::InvalidTopology {
                reason: format!(
                    "モデルテンプレート `{id}` は {} が参照中です",
                    referencing.join(", ")
                ),
            });
        }
        if self.templates.remove(id).is_none() {
            return Err(CoreError::ModelTemplateNotFound(id.to_string()));
        }
        Ok(())
    }

    /// テンプレートを借用する。
    pub fn template(&self, id: &ModelTemplateId) -> CoreResult<&ModelTemplate> {
        self.templates
            .get(id)
            .ok_or_else(|| CoreError::ModelTemplateNotFound(id.to_string()))
    }

    /// 全テンプレート。
    pub fn templates(&self) -> Vec<ModelTemplate> {
        self.templates.values().cloned().collect()
    }

    // ---- 役職（Spec 14） ----------------------------------------------------

    /// 役職を登録または更新する。
    ///
    /// **既存のサーヴァントには何も起きない。** `AgentRoleDefaults` は新規作成の
    /// ときにコピーされる（`role_contract` 凍結 4 — 流し込みの発火点は新規作成
    /// ただ 1 つ）ので、ここで中身を書き換えても既に居る個体の設定は変わらない。
    /// 変わるのは `name` を参照している**表示だけ**。
    pub fn upsert_role(&mut self, mut role: AgentRole) {
        // 既存を差し替えるときは、未知の欄を既存の側から引き継ぐ（#112）。
        // 既定値は入れ子の構造体なので、そちらの未知の欄も同じく引き継ぐ。
        if let Some(existing) = self.roles.get_mut(&role.id) {
            role.unknown = std::mem::take(&mut existing.unknown);
            role.defaults.unknown = std::mem::take(&mut existing.defaults.unknown);
        }
        self.roles.insert(role.id.clone(), role);
    }

    /// 役職を削除する。
    ///
    /// **参照中でも拒まない。** [`World::remove_template`] とはここが決定的に
    /// 違う — テンプレートを参照したまま消すとそのエージェントは起動した瞬間に
    /// 必ず失敗するが、**役職はコピー済みなので消してもサーヴァントの動作は
    /// 1 ミリも変わらない**（`role_id` が引けなくなり、バッジと顔ぶれの
    /// `[...]` が消えるだけ）。これがコピー方式の効き所で、参照方式なら
    /// 削除が全個体の人格を消すことになる。
    ///
    /// # Errors
    /// 未登録の id なら [`CoreError::RoleNotFound`]。
    pub fn remove_role(&mut self, id: &AgentRoleId) -> CoreResult<()> {
        if self.roles.remove(id).is_none() {
            return Err(CoreError::RoleNotFound(id.to_string()));
        }
        Ok(())
    }

    /// 役職を借用する。
    ///
    /// # Errors
    /// 未登録の id なら [`CoreError::RoleNotFound`]。**表示側はこの失敗を
    /// エラーとして出さず、役職の表示ごと省く**（`role_contract` 凍結 5）。
    pub fn role(&self, id: &AgentRoleId) -> CoreResult<&AgentRole> {
        self.roles
            .get(id)
            .ok_or_else(|| CoreError::RoleNotFound(id.to_string()))
    }

    /// 役職の表示名を引く。**引けなければ `None`**（`[不明]` とは書かない）。
    ///
    /// バッジ・地図・顔ぶれの 3 箇所はこの 1 実装を通す（`role_contract`
    /// 凍結 5）。3 箇所で規則が分かれると「画面のバッジは消えたのにプロンプトには
    /// `[不明]` が残る」が生まれる。
    pub fn role_label(&self, id: Option<&AgentRoleId>) -> Option<&str> {
        self.roles.get(id?).map(|role| role.name.as_str())
    }

    /// 全役職。
    pub fn roles(&self) -> Vec<AgentRole> {
        self.roles.values().cloned().collect()
    }

    // ---- グループ（Spec 51） ------------------------------------------------

    /// グループを新設する。**id はここで発行する**（UUID v4。再発行しない）。
    ///
    /// # Errors
    /// 名前が空（trim 後）なら [`CoreError::InvalidGroupName`]。重複名は拒まない
    /// （タスク名は重なりうる。id が別なら別のグループ）。
    pub fn create_group(&mut self, name: &str) -> CoreResult<AgentGroup> {
        let name = name.trim();
        if name.is_empty() {
            return Err(CoreError::InvalidGroupName);
        }
        let group = AgentGroup {
            id: AgentGroupId::fresh(),
            name: name.to_owned(),
            batch_start: true,
            unknown: UnknownFields::default(),
        };
        self.groups.push(group.clone());
        Ok(group)
    }

    /// 既存のグループを書き換える（改名 / 全体 ▶ のスイッチ）。**配列の位置は動かさない**
    /// （見出しの並びを保つ。並べ替えは `reorder_groups` だけ）。
    ///
    /// # Errors
    /// 未登録の id なら [`CoreError::GroupNotFound`]。名前が空なら
    /// [`CoreError::InvalidGroupName`]。
    pub fn upsert_group(&mut self, group: AgentGroup) -> CoreResult<()> {
        if group.name.trim().is_empty() {
            return Err(CoreError::InvalidGroupName);
        }
        let slot = self
            .groups
            .iter_mut()
            .find(|g| g.id == group.id)
            .ok_or_else(|| CoreError::GroupNotFound(group.id.to_string()))?;
        // 未知の欄は既存の側から引き継ぐ（#112）。
        let unknown = std::mem::take(&mut slot.unknown);
        *slot = AgentGroup {
            name: group.name.trim().to_owned(),
            unknown,
            ..group
        };
        Ok(())
    }

    /// グループを削除する。**個体の `group_id` には触らない**（`group_contract` 凍結 3 —
    /// `remove_role` と同じ）。引けない id は無所属として描かれ、次に所属を書く操作で
    /// `None` へ正規化される。
    ///
    /// # Errors
    /// 未登録の id なら [`CoreError::GroupNotFound`]。
    pub fn remove_group(&mut self, id: &AgentGroupId) -> CoreResult<()> {
        let before = self.groups.len();
        self.groups.retain(|g| g.id != *id);
        if self.groups.len() == before {
            return Err(CoreError::GroupNotFound(id.to_string()));
        }
        Ok(())
    }

    /// グループの並び（= 見出しの並び）を振り直す（2026-11-05 利用者要望 — 一覧でドラッグする）。
    ///
    /// **グループを 1 つも失わない**: `order` に並んだ既知の id をその順で先頭へ置き、`order` に無い
    /// グループは元の順のまま後ろへ続ける。未知の id と重複は読み飛ばす（画面の一覧が古いまま送っても、
    /// 消えたグループの id で他のグループが落ちない）。個体の `order` と所属には触らない。
    pub fn reorder_groups(&mut self, order: &[AgentGroupId]) {
        let mut rest = std::mem::take(&mut self.groups);
        let mut next = Vec::with_capacity(rest.len());
        for id in order {
            if let Some(pos) = rest.iter().position(|g| g.id == *id) {
                next.push(rest.remove(pos));
            }
        }
        next.append(&mut rest);
        self.groups = next;
    }

    /// 判断役の一覧（`order` の順、同じなら ID の順）。
    pub fn judges(&self) -> Vec<JudgeSpec> {
        let mut out: Vec<JudgeSpec> = self.judges.values().cloned().collect();
        out.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.id.cmp(&b.id)));
        out
    }

    /// 判断役を 1 つ引く。
    pub fn judge(&self, id: &AgentId) -> Option<&JudgeSpec> {
        self.judges.get(id)
    }

    /// その ID がサーヴァントか（判断役ではなく）。
    pub fn is_servant(&self, id: &AgentId) -> bool {
        self.agents.contains_key(id)
    }

    /// 判断役を登録する（Spec 62）。
    ///
    /// # Errors
    /// - ID がパスとして安全でない場合 [`CoreError::UnsafeIdentifier`]
    /// - ID がサーヴァントか判断役に使われている場合 [`CoreError::DuplicateAgent`]
    /// - 表示名がサーヴァントか判断役に使われている場合 [`CoreError::DuplicateAgentName`]
    pub fn register_judge(&mut self, mut spec: JudgeSpec) -> CoreResult<()> {
        if !spec.id.is_safe() {
            return Err(CoreError::UnsafeIdentifier { value: spec.id.to_string() });
        }
        if self.id_taken(&spec.id) {
            return Err(CoreError::DuplicateAgent(spec.id.to_string()));
        }
        if self.name_taken(&spec.name, &spec.id) {
            return Err(CoreError::DuplicateAgentName(spec.name.clone()));
        }
        spec.name = spec.name.trim().to_owned();
        self.judges.insert(spec.id.clone(), spec);
        Ok(())
    }

    /// 判断役の表示名と並びを差し替える。
    ///
    /// # Errors
    /// - 判断役が無い場合 [`CoreError::AgentNotFound`]
    /// - 表示名が使われている場合 [`CoreError::DuplicateAgentName`]
    pub fn update_judge(&mut self, mut spec: JudgeSpec) -> CoreResult<()> {
        if !self.judges.contains_key(&spec.id) {
            return Err(CoreError::AgentNotFound(spec.id.to_string()));
        }
        if self.name_taken(&spec.name, &spec.id) {
            return Err(CoreError::DuplicateAgentName(spec.name.clone()));
        }
        spec.name = spec.name.trim().to_owned();
        if let Some(existing) = self.judges.get_mut(&spec.id) {
            // 画面は知っている欄だけで組み直して送る。未知の欄は既存の側から引き継ぐ（#112）。
            spec.unknown = std::mem::take(&mut existing.unknown);
            *existing = spec;
        }
        Ok(())
    }

    /// 判断役を消し、サーヴァントからの線と座標も同時に外す（`remove_agent` と同じ規律 —
    /// 削除は参照の回収まで含めて 1 操作）。
    ///
    /// # Errors
    /// 判断役が無い場合 [`CoreError::AgentNotFound`]。
    pub fn remove_judge(&mut self, id: &AgentId) -> CoreResult<()> {
        if self.judges.remove(id).is_none() {
            return Err(CoreError::AgentNotFound(id.to_string()));
        }
        self.topology_positions.remove(id);
        for record in self.agents.values_mut() {
            record.spec.connected_agents.retain(|target| target != id);
        }
        Ok(())
    }

    /// グループの一覧（配列順 = 見出しの並び）。
    pub fn groups(&self) -> Vec<AgentGroup> {
        self.groups.clone()
    }

    /// 全体 ▶ の対象（Spec 51 `group_contract` 凍結 7）—
    /// `agent.batch_start && (無所属 || group.batch_start)`。
    ///
    /// **引けないグループ id は無所属として扱い、非表示は見ない**（画面の
    /// `lib/agentGroups.ts` の `batchEligible` と同じ規則。あちらは画面の ▶、
    /// こちらはヘッドレスの `--start batch`（Spec 64 D6）が使う）。並びは一覧の
    /// 表示順（`order`、同点は id）。**起動はしない** — 誰を起こすかを返すだけで、
    /// 実行経路はグループを読まない（凍結 5）。
    pub fn batch_start_ids(&self) -> Vec<AgentId> {
        let mut eligible: Vec<&AgentRecord> = self
            .agents
            .values()
            .filter(|record| {
                record.spec.batch_start
                    && record.spec.group_id.as_ref().is_none_or(|group_id| {
                        self.groups
                            .iter()
                            .find(|group| &group.id == group_id)
                            .is_none_or(|group| group.batch_start)
                    })
            })
            .collect();
        eligible.sort_by(|a, b| {
            a.spec
                .order
                .cmp(&b.spec.order)
                .then_with(|| a.spec.id.cmp(&b.spec.id))
        });
        eligible.into_iter().map(|record| record.spec.id.clone()).collect()
    }

    /// drop の確定（`group_contract` 凍結 8）。**並びと所属を 1 回で書く** —
    /// `reorder` + `update_agent` の 2 段に割ると、片方だけ通った状態が `world.json` に残る。
    ///
    /// `regroup` は動かしたカードの新しい所属。`Some((id, None))` は無所属の箱へ落ちた
    /// （引けない id の正規化もここ）。所属の書き込みは**個体の他の欄に触らない**。
    ///
    /// # Errors
    /// `regroup` の個体が未登録なら [`CoreError::AgentNotFound`]。`order` に知らない id が
    /// 混ざっても拒まない（`reorder` と同じ — 知らない id は無視し、載っていない個体は末尾へ）。
    pub fn commit_agent_drop(
        &mut self,
        order: &[AgentId],
        regroup: Option<(&AgentId, Option<AgentGroupId>)>,
    ) -> CoreResult<()> {
        if let Some((id, group_id)) = regroup {
            let record = self
                .agents
                .get_mut(id)
                .ok_or_else(|| CoreError::AgentNotFound(id.to_string()))?;
            record.spec.group_id = group_id;
        }
        self.reorder(order);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world_with_two_agents() -> World {
        let mut world = World::new();
        world.upsert_template(ModelTemplate::new("tpl", "既定", "gpt-4o"));
        world
            .register_agent(AgentSpec::new("agent_01", "Planner", "tpl"))
            .unwrap();
        world
            .register_agent(AgentSpec::new("agent_02", "Critic", "tpl"))
            .unwrap();
        world
    }

    /// 要約の写しの後に積まれた往復の数（Spec 77 #11）。
    #[test]
    fn appended_since_counts_only_what_landed_after_the_snapshot() {
        let [a, b] = exchange_pair("一つ目", "了解");
        let [c, d] = exchange_pair("二つ目", "了解");
        let snapshot = vec![a.clone(), b.clone()];
        assert_eq!(appended_since(&snapshot, &snapshot), 0, "何も積まれていない");
        assert_eq!(
            appended_since(&snapshot, &[a.clone(), b.clone(), c.clone(), d.clone()]),
            2,
            "末尾に 1 往復"
        );
        assert_eq!(
            appended_since(&snapshot, &[b.clone(), c.clone(), d.clone()]),
            2,
            "滑る窓が先頭を落としても、積まれた分だけを数える"
        );
        assert_eq!(
            appended_since(&snapshot, &[a.clone(), b.clone(), a.clone(), b.clone()]),
            2,
            "同じ文面の往復がもう一度積まれても、写しとの重なりで数える"
        );
        assert_eq!(appended_since(&snapshot, &[c.clone(), d.clone()]), 2, "写しと無関係なら全部（畳まない側）");
        assert_eq!(appended_since(&[], &[c, d]), 2, "写しが空なら全部");
    }

    /// 委譲の待ち時間（Spec 44）。既定 600 は `World::ask_timeout()` の
    /// 1 箇所に住み、範囲外の保存値は読みで既定へ倒れる（開けなくしない）。
    #[test]
    fn ask_timeout_defaults_to_600_and_folds_out_of_range_values() {
        let mut world = World::new();
        assert_eq!(world.ask_timeout(), std::time::Duration::from_secs(600));

        world.set_ask_timeout_secs(Some(120));
        assert_eq!(world.ask_timeout(), std::time::Duration::from_secs(120));
        assert_eq!(world.ask_timeout_secs(), Some(120));

        // 手編集の範囲外（例: 5 秒）は読みで既定へ倒す — 全委譲が即死する村を
        // 手編集で作れてしまう形にしない（tokenBudget=0 と同じ規律）。
        let mut persisted = world.to_persisted();
        persisted.ask_timeout_secs = Some(5);
        let reread = World::from_persisted(persisted);
        assert_eq!(reread.ask_timeout(), std::time::Duration::from_secs(600));
        assert_eq!(reread.ask_timeout_secs(), None);

        // 範囲内は往復で保たれる（村と一緒に配られる欄）。
        let mut persisted = world.to_persisted();
        persisted.ask_timeout_secs = Some(900);
        assert_eq!(World::from_persisted(persisted).ask_timeout_secs(), Some(900));
    }

    #[test]
    fn duplicate_registration_is_rejected() {
        let mut world = world_with_two_agents();
        let err = world
            .register_agent(AgentSpec::new("agent_01", "重複", "tpl"))
            .unwrap_err();
        assert_eq!(err.code(), "DUPLICATE_AGENT");
    }

    /// 表示名の重複を書き込みの入口で弾くこと（Spec 06）。
    ///
    /// 表示名は会話・束ね・入退室通知・顔ぶれの語彙で、重複するとそれら全部が
    /// 「どちらの話か」を失う。ID と違い構造では守られない。
    #[test]
    fn a_duplicate_display_name_is_rejected_on_register() {
        let mut world = world_with_two_agents();
        let err = world
            .register_agent(AgentSpec::new("agent_03", "Planner", "tpl"))
            .unwrap_err();
        assert_eq!(err.code(), "DUPLICATE_AGENT_NAME");

        // 前後の空白だけの違いは同名として扱う（見た目で区別できない）。
        let err = world
            .register_agent(AgentSpec::new("agent_03", " Planner ", "tpl"))
            .unwrap_err();
        assert_eq!(err.code(), "DUPLICATE_AGENT_NAME");
    }

    /// 改名も同じ入口で守ること。登録時だけ確かめると重複は改名経由で必ず入る。
    #[test]
    fn renaming_to_an_existing_display_name_is_rejected() {
        let mut world = world_with_two_agents();
        let err = world
            .update_agent(AgentSpec::new("agent_02", "Planner", "tpl"))
            .unwrap_err();
        assert_eq!(err.code(), "DUPLICATE_AGENT_NAME");

        // 自分自身の名前を保ったままの更新は通る（自分は衝突相手ではない）。
        world
            .update_agent(AgentSpec::new("agent_02", "Critic", "tpl"))
            .expect("同名のままの更新は正当");
    }

    /// 過去に作られた重複を含む world.json は開けること（読み込みは寛容）。
    ///
    /// 検査の目的は「新しい重複を作らない」であって、既存データへの罰ではない。
    #[test]
    fn a_persisted_world_with_duplicate_names_still_opens() {
        let persisted = PersistedWorld {
            agents: vec![
                AgentSpec::new("agent_01", "ロボットくん", "tpl"),
                AgentSpec::new("agent_02", "ロボットくん", "tpl"),
            ],
            model_templates: vec![ModelTemplate::new("tpl", "既定", "gpt-4o")],
            topology_positions: BTreeMap::new(),
            token_budget: None,
            ask_timeout_secs: None,
            default_verifier: None,
            next_steps_template: None,
            language: None,
            user_name: None,
            roles: Vec::new(),
            groups: Vec::new(),
            judges: Vec::new(),
            reception: None,
            external_name: None,
            unknown: UnknownFields::default(),
        };
        let world = World::from_persisted(persisted);
        assert_eq!(world.snapshots().len(), 2, "重複していても両方読めること");
    }

    /// 言語の読み込みは寛容に、書き出しは正規形で（Spec 13 の settings_contract）。
    ///
    /// 未知の値は「未確定」へ倒す — 黙って既知の値のどれかへ貼り付けると、
    /// 手編集した人の「何かを変えたかった」意図ごと消える。未確定は起動時に
    /// OS から確定し直される（tokenBudget=0 → None と同じ道）。
    #[test]
    fn an_unknown_language_normalizes_to_undetermined_on_load() {
        let unknown = PersistedWorld {
            language: Some("jp".into()),
            ..Default::default()
        };
        assert_eq!(World::from_persisted(unknown).language(), None);

        let valid = PersistedWorld {
            language: Some("en".into()),
            ..Default::default()
        };
        assert_eq!(World::from_persisted(valid).language(), Some(Language::En));

        let mut world = World::new();
        world.set_language(Language::Ja);
        assert_eq!(world.to_persisted().language.as_deref(), Some("ja"));
    }

    /// 呼び名の受け入れ条件 4 つ（`user_identity_contract` 凍結 4）。
    #[test]
    fn a_user_name_is_rejected_when_empty_reserved_control_or_too_long() {
        assert!(normalize_user_name("").is_err(), "空");
        assert!(normalize_user_name("   ").is_err(), "空白のみ");
        assert!(normalize_user_name("た】か").is_err(), "封筒の閉じ括弧");
        assert!(normalize_user_name("た\nか").is_err(), "改行");
        assert!(normalize_user_name("た\tか").is_err(), "タブ");

        // **開き括弧も落とす**（Spec 26 凍結 5。2026-08-07 に方針を変えた）。
        //
        // 旧版はここを通しており、理由は「閉じないので封筒の境界は壊れない」
        // だった。**その理由は不完全**で、ラベルは `【送り手: {label}】` へ
        // 埋め込まれるので `【送り手: ユーザー` を名乗ると
        // `【送り手: 【送り手: ユーザー】` になり、**書き出しが 2 回現れる**。
        // しかも `normalize_client_name` が同じ述語を使っているため、
        // **呼び名を設定していない村ではこのラベルは外部クライアントが
        // 書いた `clientInfo.name` そのもの**。
        assert!(normalize_user_name("【ぬし").is_err(), "封筒の開き括弧");
        assert!(normalize_user_name("［ぬし］").is_err(), "全角の角括弧");

        assert_eq!(normalize_user_name("  たかはし  ").unwrap(), "たかはし");
    }

    /// **字数はコードポイントで数える。**
    ///
    /// `str::len` は UTF-8 のバイト長で、日本語は 1 字 3 バイト — 上限の 1/3 で
    /// 発火する。この村の査読で 2 回続けて出た誤りで、**ASCII だけのテストでは
    /// 通ってしまう**ので、境界は必ず日本語で踏む。
    #[test]
    fn a_user_name_is_measured_in_chars_not_bytes() {
        let at_limit = "あ".repeat(USER_NAME_MAX_CHARS);
        assert_eq!(at_limit.chars().count(), USER_NAME_MAX_CHARS);
        assert!(
            at_limit.len() > USER_NAME_MAX_CHARS,
            "バイト長は上限を超えている（超えていないとこのテストが誤りを検出できない）"
        );
        assert!(normalize_user_name(&at_limit).is_ok(), "ちょうど上限は通る");

        let over = "あ".repeat(USER_NAME_MAX_CHARS + 1);
        assert!(normalize_user_name(&over).is_err(), "1 字超過は拒否");
    }

    /// 拒否の理由に**入力値そのものを載せない**（拒否の過程で再放流しない）。
    #[test]
    fn a_rejection_reason_never_echoes_the_input() {
        let secret = "ひみつ".repeat(20);
        let reason = normalize_user_name(&secret).unwrap_err();
        assert!(!reason.contains("ひみつ"), "理由に入力値が出ている: {reason}");
    }

    /// 手編集で壊れた呼び名は読み込みで未設定へ倒す。
    ///
    /// **入口（`set_user_name`）を塞ぐだけでは足りない** — 塞ぐ前に書かれた値は
    /// そのまま封筒へ流れる。api_key_env の処方 (2) の写し。
    #[test]
    fn a_malformed_stored_user_name_falls_back_to_unset() {
        let broken = PersistedWorld {
            user_name: Some("こわれ】た".into()),
            ..Default::default()
        };
        assert_eq!(World::from_persisted(broken).user_name(), None);

        let padded = PersistedWorld {
            user_name: Some("  たかはし  ".into()),
            ..Default::default()
        };
        assert_eq!(
            World::from_persisted(padded).user_name(),
            Some("たかはし"),
            "読み込みでも trim される（保存経路と同じ述語を通る）"
        );
    }

    /// 拒否したときは 1 バイトも変えない（「保存したのに別の値になる」を作らない）。
    #[test]
    fn a_rejected_user_name_leaves_the_previous_value_intact() {
        let mut world = World::new();
        world.set_user_name(Some("たかはし")).unwrap();
        assert_eq!(world.user_name(), Some("たかはし"));

        let err = world.set_user_name(Some("だめ】")).unwrap_err();
        assert_eq!(err.code(), "INVALID_USER_NAME");
        assert_eq!(world.user_name(), Some("たかはし"), "拒否で巻き戻らない");

        world.set_user_name(None).unwrap();
        assert_eq!(world.user_name(), None, "None は既定へ戻す（検証しない）");
        assert_eq!(
            world.to_persisted().user_name,
            None,
            "未設定はファイルへ書かない（skip_serializing_if）"
        );
    }

    /// OS ロケールの判定表（Spec 74 D3）の全行。文字体系を地域より先に見ること、
    /// 主言語を完全一致で見ることを留める。
    #[test]
    fn os_locale_resolves_by_the_table_in_order() {
        let cases: &[(&str, DisplayLanguage)] = &[
            // 1. 主言語 ja（POSIX の `_` と符号化も読む）
            ("ja", DisplayLanguage::Ja),
            ("ja-JP", DisplayLanguage::Ja),
            ("ja_JP", DisplayLanguage::Ja),
            ("ja_JP.UTF-8", DisplayLanguage::Ja),
            // 2. 文字体系 Hans は地域に関わらず中文（地域を先に見ると En へ倒れる行）
            ("zh-Hans-CN", DisplayLanguage::ZhHans),
            ("zh-Hans-HK", DisplayLanguage::ZhHans),
            ("zh-Hans-MO", DisplayLanguage::ZhHans),
            ("zh-Hans-TW", DisplayLanguage::ZhHans),
            ("ZH-hans", DisplayLanguage::ZhHans),
            // 3. 文字体系 Hant は地域に関わらず英語
            ("zh-Hant-TW", DisplayLanguage::En),
            ("zh-Hant-CN", DisplayLanguage::En),
            // 4. 文字体系なし・繁体字の地域
            ("zh-TW", DisplayLanguage::En),
            ("zh-HK", DisplayLanguage::En),
            ("zh_MO", DisplayLanguage::En),
            // 5. 主言語 zh
            ("zh", DisplayLanguage::ZhHans),
            ("zh-CN", DisplayLanguage::ZhHans),
            ("zh-SG", DisplayLanguage::ZhHans),
            ("zh_CN.UTF-8", DisplayLanguage::ZhHans),
            // 6. それ以外（主言語は完全一致 — 前方一致だと壮語 zha が中文、jam が日本語に当たる）
            ("zha", DisplayLanguage::En),
            ("jam", DisplayLanguage::En),
            ("en-US", DisplayLanguage::En),
            ("de-DE", DisplayLanguage::En),
            ("", DisplayLanguage::En),
        ];
        for (locale, expected) in cases {
            assert_eq!(DisplayLanguage::from_os_locale(Some(locale)), *expected, "{locale}");
        }
        assert_eq!(DisplayLanguage::from_os_locale(None), DisplayLanguage::En);
    }

    /// 简体中文のコアの声は英語（Spec 74 D1）。写しは `voice` の 1 実装。
    #[test]
    fn simplified_chinese_speaks_english_to_the_models() {
        assert_eq!(DisplayLanguage::Ja.voice(), Language::Ja);
        assert_eq!(DisplayLanguage::En.voice(), Language::En);
        assert_eq!(DisplayLanguage::ZhHans.voice(), Language::En);

        let mut world = World::default();
        world.set_language(DisplayLanguage::ZhHans);
        assert_eq!(world.language(), Some(Language::En), "コアの声");
        assert_eq!(world.display_language(), Some(DisplayLanguage::ZhHans), "表示の言語");
        assert_eq!(world.to_persisted().language.as_deref(), Some("zh-Hans"));
        assert_eq!(
            World::from_persisted(world.to_persisted()).display_language(),
            Some(DisplayLanguage::ZhHans),
            "保存して読み戻しても简体中文のまま"
        );
    }

    /// 表示言語のワイヤ値は自分が書く 3 値だけ。`zh-Hant` / `zh` は未確定へ倒す（Spec 74 D2）。
    #[test]
    fn display_language_wire_values_are_a_closed_set() {
        for lang in [DisplayLanguage::Ja, DisplayLanguage::En, DisplayLanguage::ZhHans] {
            let json = serde_json::to_value(lang).unwrap();
            assert_eq!(json.as_str(), Some(lang.as_str()));
            assert_eq!(DisplayLanguage::parse(lang.as_str()), Some(lang));
        }
        for unknown in ["zh-Hant", "zh", "zh-hans", "ZH-HANS", "jp"] {
            assert_eq!(DisplayLanguage::parse(unknown), None, "{unknown}");
            let persisted = PersistedWorld {
                language: Some(unknown.into()),
                ..PersistedWorld::default()
            };
            assert_eq!(World::from_persisted(persisted).display_language(), None, "{unknown}");
        }
    }

    /// `as_str` と serde の直列化値の一致を固定する（Effort の `xhigh` で
    /// 実際に食い違った形 — ワイヤ値の二重定義はテストでしか守れない）。
    #[test]
    fn language_wire_values_match_serde() {
        for lang in [Language::Ja, Language::En] {
            let json = serde_json::to_value(lang).unwrap();
            assert_eq!(json.as_str(), Some(lang.as_str()));
            assert_eq!(Language::parse(lang.as_str()), Some(lang));
        }
    }

    /// `tokenBudget: 0` は「即打ち切りの村」ではなく不正値 — 読み込みで
    /// 天井なし（`None`）へ倒す（token_budget 契約の ceiling。マジック値を
    /// 作らない）。正の値と `None` はそのまま通る。
    #[test]
    fn a_zero_token_budget_normalizes_to_none_on_load() {
        let zero = PersistedWorld {
            token_budget: Some(0),
            ..Default::default()
        };
        assert_eq!(World::from_persisted(zero).token_budget(), None);

        let set = PersistedWorld {
            token_budget: Some(1_000_000),
            ..Default::default()
        };
        let world = World::from_persisted(set);
        assert_eq!(world.token_budget(), Some(1_000_000));
        // 保存表現へも往復する（新規の村の既定値がディスクへ届く経路）。
        assert_eq!(world.to_persisted().token_budget, Some(1_000_000));

        let unset = PersistedWorld::default();
        assert_eq!(World::from_persisted(unset).token_budget(), None);
    }

    #[test]
    fn unsafe_identifier_is_rejected_before_touching_the_filesystem() {
        let mut world = world_with_two_agents();
        let err = world
            .register_agent(AgentSpec::new("../escape", "悪い名前", "tpl"))
            .unwrap_err();
        assert_eq!(err.code(), "UNSAFE_IDENTIFIER");
    }

    #[test]
    fn missing_template_is_rejected() {
        let mut world = world_with_two_agents();
        let err = world
            .register_agent(AgentSpec::new("agent_03", "孤児", "missing_tpl"))
            .unwrap_err();
        assert_eq!(err.code(), "MODEL_TEMPLATE_NOT_FOUND");
    }

    #[test]
    fn self_loop_is_rejected_but_cycles_are_allowed() {
        let mut world = world_with_two_agents();

        let err = world
            .set_connections(&"agent_01".into(), vec!["agent_01".into()])
            .unwrap_err();
        assert_eq!(err.code(), "INVALID_TOPOLOGY");

        // 相互接続（循環）は正当な構成として通す。
        world
            .set_connections(&"agent_01".into(), vec!["agent_02".into()])
            .unwrap();
        world
            .set_connections(&"agent_02".into(), vec!["agent_01".into()])
            .unwrap();
        assert_eq!(world.edges().len(), 2);
    }

    #[test]
    fn connection_to_unknown_agent_is_rejected() {
        let mut world = world_with_two_agents();
        let err = world
            .set_connections(&"agent_01".into(), vec!["ghost".into()])
            .unwrap_err();
        assert_eq!(err.code(), "INVALID_TOPOLOGY");
    }

    #[test]
    fn removing_an_agent_also_removes_inbound_references() {
        let mut world = world_with_two_agents();
        world
            .set_connections(&"agent_01".into(), vec!["agent_02".into()])
            .unwrap();

        world.remove_agent(&"agent_02".into()).unwrap();

        assert_eq!(world.agent_count(), 1);
        assert!(world.edges().is_empty(), "参照が残らないこと");
    }

    #[test]
    fn template_in_use_cannot_be_removed() {
        let mut world = world_with_two_agents();
        let err = world.remove_template(&"tpl".into()).unwrap_err();

        assert_eq!(err.code(), "INVALID_TOPOLOGY");
        assert!(err.to_string().contains("Planner"), "参照元を名指しすること");
    }

    #[test]
    fn reorder_assigns_indices_and_pushes_unlisted_to_the_tail() {
        let mut world = world_with_two_agents();
        world
            .register_agent(AgentSpec::new("agent_03", "Third", "tpl"))
            .unwrap();

        world.reorder(&["agent_02".into(), "agent_01".into()]);

        let ids: Vec<String> = world.snapshots().iter().map(|s| s.id.to_string()).collect();
        assert_eq!(ids, vec!["agent_02", "agent_01", "agent_03"]);
    }

    #[test]
    fn snapshot_survives_a_missing_template() {
        let mut world = world_with_two_agents();
        world.remove_agent(&"agent_02".into()).unwrap();
        // 参照元を消してからテンプレートを消す（正規経路）。
        world.remove_agent(&"agent_01".into()).unwrap();
        world.upsert_template(ModelTemplate::new("tpl2", "別", "claude-opus-5"));
        world
            .register_agent(AgentSpec::new("agent_09", "Orphan", "tpl2"))
            .unwrap();
        world.remove_template(&"tpl".into()).unwrap();

        assert_eq!(world.snapshots()[0].model, "claude-opus-5");
    }

    #[test]
    fn persisted_roundtrip_drops_dangling_connections() {
        let persisted = PersistedWorld {
            agents: vec![
                {
                    let mut s = AgentSpec::new("agent_01", "Planner", "tpl");
                    s.connected_agents = vec!["agent_02".into(), "ghost".into()];
                    s
                },
                AgentSpec::new("agent_02", "Critic", "tpl"),
            ],
            model_templates: vec![ModelTemplate::new("tpl", "既定", "gpt-4o")],
            topology_positions: BTreeMap::from([
                (AgentId::from("agent_01"), TopologyPosition { x: 120.0, y: 80.0 }),
                (AgentId::from("ghost"), TopologyPosition { x: 0.0, y: 0.0 }),
            ]),
            token_budget: None,
            ask_timeout_secs: None,
            default_verifier: None,
            next_steps_template: None,
            language: None,
            user_name: None,
            roles: Vec::new(),
            groups: Vec::new(),
            judges: Vec::new(),
            reception: None,
            external_name: None,
            unknown: UnknownFields::default(),
        };

        let world = World::from_persisted(persisted);
        let edges = world.edges();

        assert_eq!(edges.len(), 1, "`ghost` への辺は落ちる");
        assert_eq!(edges[0].target, AgentId::from("agent_02"));
        assert_eq!(
            world.topology_positions(),
            BTreeMap::from([(
                AgentId::from("agent_01"),
                TopologyPosition { x: 120.0, y: 80.0 },
            )]),
            "存在しないエージェントの座標は復元時に落とす"
        );
    }

    #[test]
    fn topology_positions_round_trip_and_are_removed_with_the_agent() {
        let mut world = world_with_two_agents();
        let planner = AgentId::from("agent_01");
        let position = TopologyPosition { x: 240.0, y: 180.0 };

        world.set_topology_position(&planner, position).unwrap();
        assert_eq!(world.to_persisted().topology_positions.get(&planner), Some(&position));

        world.remove_agent(&planner).unwrap();
        assert!(world.topology_positions().is_empty());
    }

    /// まとめて保存は**全部通るか、1 件も書かないか**（地図の「重なりをほどく」）。
    /// 未登録の id が 1 つ混ざったら、手前の登録済みの座標も書かない。
    #[test]
    fn topology_positions_in_bulk_are_all_or_nothing() {
        let mut world = world_with_two_agents();
        let planner = AgentId::from("agent_01");
        let critic = AgentId::from("agent_02");
        let before = TopologyPosition { x: 0.0, y: 0.0 };
        world.set_topology_position(&planner, before).unwrap();

        let moved = TopologyPosition { x: 96.0, y: 0.0 };
        let with_ghost = BTreeMap::from([
            (planner.clone(), moved),
            (AgentId::from("agent_99"), moved),
        ]);
        assert!(world.set_topology_positions(&with_ghost).is_err());
        assert_eq!(world.topology_positions().get(&planner), Some(&before));

        let both = BTreeMap::from([(planner.clone(), moved), (critic.clone(), moved)]);
        world.set_topology_positions(&both).unwrap();
        assert_eq!(world.topology_positions().get(&planner), Some(&moved));
        assert_eq!(world.topology_positions().get(&critic), Some(&moved));
    }

    // ---- 役職（Spec 14 P1） -------------------------------------------------

    fn with_template() -> World {
        let mut world = World::new();
        world.upsert_template(ModelTemplate::new("tpl", "既定", "gpt-4o"));
        world
    }

    fn role(id: &str, name: &str) -> AgentRole {
        AgentRole {
            id: id.into(),
            name: name.into(),
            description: String::new(),
            color: None,
            defaults: crate::model::AgentRoleDefaults::default(),
            unknown: UnknownFields::default(),
        }
    }

    /// **参照中の役職も削除できる。** `remove_template` との決定的な差。
    ///
    /// テンプレートを参照したまま消すとそのエージェントは起動した瞬間に必ず
    /// 失敗するが、役職は作成時にコピー済みなので**消しても動作は変わらない**
    /// （`role_contract` 凍結 5）。参照方式なら削除が全個体の人格を消す。
    #[test]
    fn a_role_in_use_can_still_be_removed() {
        let mut world = with_template();
        world.upsert_role(role("researcher", "調査役"));
        let mut spec = AgentSpec::new("agent_1", "ザリ", "tpl");
        spec.role_id = Some("researcher".into());
        world.register_agent(spec).unwrap();

        world.remove_role(&"researcher".into()).unwrap();

        // 個体は生きていて、設定も無傷。消えたのは表示だけ。
        let record = world.agent(&"agent_1".into()).unwrap();
        assert_eq!(record.spec.model_template_id, "tpl".into());
        assert_eq!(record.spec.role_id, Some("researcher".into()));
        assert_eq!(world.role_label(record.spec.role_id.as_ref()), None);
    }

    /// 引けない `role_id` は **`None`**。`[不明]` のような代替表示を作らない
    /// （`role_contract` 凍結 5 — 存在しない役は判断材料にならず、顔ぶれでは
    /// 毎ターンぶんのトークンを払うだけになる）。
    #[test]
    fn role_label_returns_none_for_unknown_or_absent_ids() {
        let mut world = World::new();
        world.upsert_role(role("researcher", "調査役"));

        assert_eq!(world.role_label(Some(&"researcher".into())), Some("調査役"));
        assert_eq!(world.role_label(Some(&"missing".into())), None);
        assert_eq!(world.role_label(None), None);
    }

    /// 役職を**改名すると表示が追従する**（名前は参照）。
    #[test]
    fn renaming_a_role_moves_every_label() {
        let mut world = World::new();
        world.upsert_role(role("researcher", "調査役"));
        world.upsert_role(role("researcher", "コード調査役"));

        assert_eq!(
            world.role_label(Some(&"researcher".into())),
            Some("コード調査役")
        );
        assert_eq!(world.roles().len(), 1, "改名で増えない（id が同じ）");
    }

    /// 未登録の削除は `RoleNotFound`。
    #[test]
    fn removing_an_unknown_role_is_an_error() {
        let mut world = World::new();
        let err = world.remove_role(&"missing".into()).unwrap_err();
        assert_eq!(err.code(), "ROLE_NOT_FOUND");
    }

    /// 役職は `world.json` を往復する（村の共有物）。
    #[test]
    fn roles_round_trip_through_persistence() {
        let mut world = World::new();
        world.upsert_role(role("researcher", "調査役"));

        let restored = World::from_persisted(world.to_persisted());

        assert_eq!(restored.roles().len(), 1);
        assert_eq!(
            restored.role_label(Some(&"researcher".into())),
            Some("調査役")
        );
    }

    // ---- グループ（Spec 51） ------------------------------------------------

    /// グループは `world.json` を往復し、**配列順（作成順）を保つ**。
    #[test]
    fn groups_round_trip_and_keep_their_creation_order() {
        let mut world = World::new();
        let first = world.create_group("調査").unwrap();
        let second = world.create_group("リリース").unwrap();
        assert_ne!(first.id, second.id, "id はコアが発行する");

        let restored = World::from_persisted(world.to_persisted());
        let names: Vec<&str> = restored.groups.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["調査", "リリース"]);
    }

    /// 改名は配列の位置を動かさず、名前の前後の空白を落とす。
    #[test]
    fn renaming_a_group_keeps_its_slot() {
        let mut world = World::new();
        let a = world.create_group("a").unwrap();
        let b = world.create_group("b").unwrap();
        world
            .upsert_group(AgentGroup {
                name: "  A'  ".into(),
                batch_start: false,
                ..a
            })
            .unwrap();
        let groups = world.groups();
        assert_eq!(groups[0].name, "A'");
        assert!(!groups[0].batch_start);
        assert_eq!(groups[1].id, b.id);
    }

    /// 並べ替えは送られた順を先頭へ置き、送られなかったグループを元の順で後ろへ残す。
    /// 未知の id と重複は読み飛ばし、グループは 1 つも失わない。並びは往復しても残る。
    #[test]
    fn reordering_groups_keeps_every_group_and_survives_a_round_trip() {
        let mut world = World::new();
        let a = world.create_group("a").unwrap();
        let b = world.create_group("b").unwrap();
        let c = world.create_group("c").unwrap();
        let ghost = AgentGroupId::fresh();

        world.reorder_groups(&[c.id.clone(), ghost, c.id.clone(), a.id.clone()]);
        let names = |w: &World| w.groups().iter().map(|g| g.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&world), ["c", "a", "b"]);

        let restored = World::from_persisted(world.to_persisted());
        assert_eq!(names(&restored), ["c", "a", "b"]);

        world.reorder_groups(&[]);
        assert_eq!(names(&world), ["c", "a", "b"], "空の並びは何も動かさない");
        assert_eq!(world.groups()[2].id, b.id);
    }

    /// 全体 ▶ の対象（凍結 7）。個体のトグルとグループのスイッチの 2 段で、引けない
    /// グループ id は無所属として数える。並びは `order`（id 順ではない）。
    #[test]
    fn batch_start_ids_follow_the_two_gates_in_list_order() {
        let mut world = World::new();
        world.upsert_template(ModelTemplate::new("tpl", "既定", "m"));
        let on = world.create_group("on").unwrap();
        let off = world.create_group("off").unwrap();
        world
            .upsert_group(AgentGroup {
                batch_start: false,
                ..off.clone()
            })
            .unwrap();
        let agent = |id: &str, order: u32, batch: bool, group: Option<&AgentGroupId>| {
            let mut spec = AgentSpec::new(id, id, "tpl");
            spec.order = order;
            spec.batch_start = batch;
            spec.group_id = group.cloned();
            spec
        };
        let dangling = AgentGroupId::from("gone".to_owned());
        // 登録順（= id 順）と表示順をわざと食い違わせる。
        world.register_agent(agent("a_free", 3, true, None)).unwrap();
        world.register_agent(agent("b_toggle_off", 0, false, None)).unwrap();
        world.register_agent(agent("c_group_on", 1, true, Some(&on.id))).unwrap();
        world.register_agent(agent("d_group_off", 2, true, Some(&off.id))).unwrap();
        world.register_agent(agent("e_dangling", 0, true, Some(&dangling))).unwrap();

        let ids: Vec<String> = world
            .batch_start_ids()
            .into_iter()
            .map(|id| id.to_string())
            .collect();
        assert_eq!(ids, ["e_dangling", "c_group_on", "a_free"]);
    }

    /// 削除は個体の `group_id` を巻き込まない（凍結 3）。空名は拒む。
    #[test]
    fn removing_a_group_leaves_the_dangling_id_on_agents() {
        let mut world = world_with_two_agents();
        let group = world.create_group("調査").unwrap();
        world
            .commit_agent_drop(
                &["agent_01".into(), "agent_02".into()],
                Some((&"agent_01".into(), Some(group.id.clone()))),
            )
            .unwrap();
        world.remove_group(&group.id).unwrap();

        assert!(world.groups().is_empty());
        let snapshot = world.snapshot(&"agent_01".into()).unwrap();
        assert_eq!(snapshot.group_id, Some(group.id));
        assert_eq!(world.create_group(" ").unwrap_err().code(), "INVALID_GROUP_NAME");
    }

    /// drop の確定は**並びと所属を 1 回で**書く（凍結 8）。未登録の個体なら何も書かない。
    #[test]
    fn a_drop_writes_order_and_membership_in_one_step() {
        let mut world = world_with_two_agents();
        let group = world.create_group("調査").unwrap();
        world
            .commit_agent_drop(
                &["agent_02".into(), "agent_01".into()],
                Some((&"agent_02".into(), Some(group.id.clone()))),
            )
            .unwrap();
        let second = world.snapshot(&"agent_02".into()).unwrap();
        assert_eq!(second.order, 0);
        assert_eq!(second.group_id, Some(group.id));
        assert_eq!(world.snapshot(&"agent_01".into()).unwrap().order, 1);

        let err = world
            .commit_agent_drop(&["agent_01".into()], Some((&"ghost".into(), None)))
            .unwrap_err();
        assert_eq!(err.code(), "AGENT_NOT_FOUND");
        // 失敗したときは並びも触らない（片方だけ通らない）。
        assert_eq!(world.snapshot(&"agent_02".into()).unwrap().order, 0);
    }

    /// 役職を 1 つも持たない既存の村もそのまま開く（`#[serde(default)]`）。
    #[test]
    fn a_world_without_roles_still_opens() {
        let json = r#"{"agents":[],"modelTemplates":[],"topologyPositions":{}}"#;
        let persisted: PersistedWorld = serde_json::from_str(json).unwrap();
        assert!(persisted.roles.is_empty());
        assert!(World::from_persisted(persisted).roles().is_empty());
    }

    /// **孤児の `role_id` は掃除しない。** 復元時に引けなくても、設定の中身は
    /// コピー済みなので動作に影響が無い。表示側が「引けなければ省く」で受ける。
    #[test]
    fn an_orphan_role_id_survives_restore_without_cleanup() {
        let mut world = with_template();
        let mut spec = AgentSpec::new("agent_1", "ザリ", "tpl");
        spec.role_id = Some("消えた役職".into());
        world.register_agent(spec).unwrap();

        let restored = World::from_persisted(world.to_persisted());
        let record = restored.agent(&"agent_1".into()).unwrap();

        assert_eq!(record.spec.role_id, Some("消えた役職".into()));
        assert_eq!(restored.role_label(record.spec.role_id.as_ref()), None);
    }

    /// 新しい版が書いた `world.json` を想定した JSON。**この版が知らない欄**を
    /// 世界・個体・テンプレート・役職・役職の既定値・グループの 6 箇所に 1 つずつ持つ。
    fn world_json_from_a_newer_version() -> &'static str {
        r#"{
            "futureWorld": {"nested": [1, 2]},
            "agents": [{"id": "agent_1", "name": "ザリ", "modelTemplateId": "tpl", "futureAgent": "a"}],
            "modelTemplates": [{
                "id": "tpl", "name": "既定", "baseUrl": "https://api.openai.com/v1",
                "model": "gpt-4o", "contextLength": 128000, "maxOutputTokens": 8192,
                "futureTemplate": 3.5
            }],
            "roles": [{"id": "role", "name": "調査役", "defaults": {"futureDefaults": true}, "futureRole": null}],
            "groups": [{"id": "grp", "name": "調査", "futureGroup": ["x"]}]
        }"#
    }

    /// 保存した JSON で、指した場所に未知の欄が元の値のまま残っているか。
    fn assert_unknown_fields_kept(saved: &serde_json::Value) {
        assert_eq!(saved["futureWorld"], serde_json::json!({"nested": [1, 2]}), "世界");
        assert_eq!(saved["agents"][0]["futureAgent"], "a", "個体");
        assert_eq!(saved["modelTemplates"][0]["futureTemplate"], 3.5, "テンプレート");
        assert!(saved["roles"][0].as_object().unwrap().contains_key("futureRole"), "役職");
        assert_eq!(saved["roles"][0]["defaults"]["futureDefaults"], true, "役職の既定値");
        assert_eq!(saved["groups"][0]["futureGroup"], serde_json::json!(["x"]), "グループ");
    }

    /// **旧い版で開いて保存しても、新しい版の欄を消さない**（`failures.md` #112）。
    /// `#[serde(default)]` は「欠けても読める」だけで、「書き戻しで消さない」は保証しない。
    #[test]
    fn unknown_fields_survive_load_and_save() {
        let persisted: PersistedWorld =
            serde_json::from_str(world_json_from_a_newer_version()).unwrap();
        let saved = serde_json::to_value(World::from_persisted(persisted).to_persisted()).unwrap();
        assert_unknown_fields_kept(&saved);
    }

    /// **画面からの更新でも消さない。** 画面は自分の版が知っている欄だけで個体・テンプレート・
    /// 役職・グループを組み直して送る（`snapshotToSpec` など）ので、差し替えの入口が
    /// 未知の欄を引き継がないと、読みで残しても最初の保存操作で消える。
    #[test]
    fn unknown_fields_survive_updates_from_the_ui() {
        let persisted: PersistedWorld =
            serde_json::from_str(world_json_from_a_newer_version()).unwrap();
        let mut world = World::from_persisted(persisted);

        // 画面が送る形 = この版が知っている欄だけ。
        let spec: AgentSpec = serde_json::from_value(serde_json::json!({
            "id": "agent_1", "name": "ザリ改", "modelTemplateId": "tpl"
        }))
        .unwrap();
        world.update_agent(spec).unwrap();
        let mut template = ModelTemplate::new("tpl", "既定改", "gpt-4o");
        template.max_retries = 5;
        world.upsert_template(template);
        let role: AgentRole = serde_json::from_value(serde_json::json!({
            "id": "role", "name": "調査役改", "defaults": {"soul": "調べる"}
        }))
        .unwrap();
        world.upsert_role(role);
        let group: AgentGroup =
            serde_json::from_value(serde_json::json!({"id": "grp", "name": "調査改"})).unwrap();
        world.upsert_group(group).unwrap();

        let saved = serde_json::to_value(world.to_persisted()).unwrap();
        assert_unknown_fields_kept(&saved);
        // 知っている欄は画面が送った値で差し替わっている（引き継ぐのは未知の欄だけ）。
        assert_eq!(saved["agents"][0]["name"], "ザリ改");
        assert_eq!(saved["modelTemplates"][0]["maxRetries"], 5);
        assert_eq!(saved["roles"][0]["defaults"]["soul"], "調べる");
        assert_eq!(saved["groups"][0]["name"], "調査改");
    }

    /// **この版が廃止した欄は、未知の欄として書き戻さない。** 未知の欄を保持する機構は
    /// 「新しい版の欄」を守るためのもので、**自分が捨てた欄を蘇らせてはいけない** —
    /// `apiKeyEnv` は実キーが平文で入った欄（`failures.md` #1）で、残すと秘密が残り続ける。
    #[test]
    fn retired_fields_are_not_written_back() {
        let json = r#"{
            "modelTemplates": [{
                "id": "tpl", "name": "旧設定", "baseUrl": "https://api.anthropic.com/v1",
                "model": "claude-sonnet-5", "contextLength": 128000, "maxOutputTokens": 4096,
                "apiKeyEnv": "sk-ant-api03-EXAMPLE-NOT-A-REAL-KEY"
            }],
            "roles": [{"id": "role", "name": "調査役", "defaults": {"ragSources": ["old"]}}]
        }"#;
        let persisted: PersistedWorld = serde_json::from_str(json).unwrap();
        let text = serde_json::to_string(&World::from_persisted(persisted).to_persisted()).unwrap();
        assert!(!text.contains("apiKeyEnv"), "廃止した apiKeyEnv が書き戻された: {text}");
        assert!(!text.contains("EXAMPLE-NOT-A-REAL-KEY"), "秘密の値が残った");
        assert!(!text.contains("ragSources"), "廃止した defaults.ragSources が書き戻された");
    }
    // ---- 判断役（Spec 62・judge_contract） ----

    fn judge(id: &str, name: &str) -> JudgeSpec {
        JudgeSpec { id: id.into(), name: name.to_owned(), order: 0, enabled: true, hide_with_group: None, unknown: UnknownFields::default() }
    }

    #[test]
    fn a_judge_and_a_servant_share_one_id_namespace() {
        let mut world = world_with_two_agents();
        // 判断役がサーヴァントの ID を取れない。
        let err = world.register_judge(judge("agent_01", "振り分け役")).unwrap_err();
        assert_eq!(err.code(), "DUPLICATE_AGENT");
        // サーヴァントも判断役の ID を取れない。
        world.register_judge(judge("router", "振り分け役")).unwrap();
        let err = world.register_agent(AgentSpec::new("router", "別の個体", "tpl")).unwrap_err();
        assert_eq!(err.code(), "DUPLICATE_AGENT");
    }

    #[test]
    fn display_names_are_unique_across_servants_and_judges() {
        let mut world = world_with_two_agents();
        let err = world.register_judge(judge("router", " Planner ")).unwrap_err();
        assert_eq!(err.code(), "DUPLICATE_AGENT_NAME");
        world.register_judge(judge("router", "振り分け役")).unwrap();
        let err = world.register_agent(AgentSpec::new("agent_03", "振り分け役", "tpl")).unwrap_err();
        assert_eq!(err.code(), "DUPLICATE_AGENT_NAME");
        // 改名でも同じ入口で守る。
        let mut planner = world.agent(&"agent_01".into()).unwrap().spec.clone();
        planner.name = "振り分け役".into();
        assert_eq!(world.update_agent(planner).unwrap_err().code(), "DUPLICATE_AGENT_NAME");
        assert_eq!(
            world.update_judge(judge("router", "Critic")).unwrap_err().code(),
            "DUPLICATE_AGENT_NAME"
        );
    }

    #[test]
    fn an_unsafe_judge_id_is_rejected() {
        let mut world = world_with_two_agents();
        let err = world.register_judge(judge("../x", "外")).unwrap_err();
        assert_eq!(err.code(), "UNSAFE_IDENTIFIER");
    }

    /// 査読 2 (3) の回帰 — `from_persisted` の `known` が判断役を知らないと、
    /// **新版でも**再起動のたびにサーヴァント → 判断役の線と判断役の座標が消える。
    #[test]
    fn a_line_to_a_judge_and_its_position_survive_a_round_trip() {
        let mut world = world_with_two_agents();
        world.register_judge(judge("router", "振り分け役")).unwrap();
        world.set_connections(&"agent_01".into(), vec!["router".into()]).unwrap();
        world
            .set_topology_position(&"router".into(), TopologyPosition { x: 10.0, y: 20.0 })
            .unwrap();

        let reopened = World::from_persisted(world.to_persisted());

        assert_eq!(reopened.judges(), vec![judge("router", "振り分け役")]);
        assert_eq!(
            reopened.agent(&"agent_01".into()).unwrap().spec.connected_agents,
            vec![AgentId::from("router")]
        );
        assert!(reopened.topology_positions().contains_key(&AgentId::from("router")));
    }

    #[test]
    fn a_saved_judge_that_collides_with_a_servant_is_not_loaded() {
        let mut persisted = world_with_two_agents().to_persisted();
        persisted.judges = vec![judge("agent_02", "偽物"), judge("router", "振り分け役")];
        let world = World::from_persisted(persisted);
        assert_eq!(world.judges(), vec![judge("router", "振り分け役")], "サーヴァントが勝つ");
        assert!(world.is_servant(&"agent_02".into()));
    }

    #[test]
    fn removing_a_judge_removes_lines_to_it_and_its_position() {
        let mut world = world_with_two_agents();
        world.register_judge(judge("router", "振り分け役")).unwrap();
        world
            .set_connections(&"agent_01".into(), vec!["agent_02".into(), "router".into()])
            .unwrap();
        world
            .set_topology_position(&"router".into(), TopologyPosition { x: 1.0, y: 2.0 })
            .unwrap();

        world.remove_judge(&"router".into()).unwrap();

        assert!(world.judges().is_empty());
        assert_eq!(
            world.agent(&"agent_01".into()).unwrap().spec.connected_agents,
            vec![AgentId::from("agent_02")],
            "サーヴァントへの線は残る"
        );
        assert!(!world.topology_positions().contains_key(&AgentId::from("router")));
        assert_eq!(world.remove_judge(&"router".into()).unwrap_err().code(), "AGENT_NOT_FOUND");
    }

    #[test]
    fn judges_are_listed_by_order_then_id() {
        let mut world = World::new();
        world.register_judge(JudgeSpec { order: 2, ..judge("b", "B") }).unwrap();
        world.register_judge(JudgeSpec { order: 1, ..judge("c", "C") }).unwrap();
        world.register_judge(JudgeSpec { order: 1, ..judge("a", "A") }).unwrap();
        let ids: Vec<String> = world.judges().into_iter().map(|j| j.id.to_string()).collect();
        assert_eq!(ids, ["a", "c", "b"]);
    }
}
