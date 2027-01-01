//! エラー型と、UI へ伝播させるためのシリアライズ可能なペイロード。
//!
//! 設計方針:
//! - コア層の内部表現は [`CoreError`]（`std::error::Error` 実装、`source` 連鎖を保つ）。
//! - GUI へ渡る境界では [`ErrorPayload`] に落とす。こちらは `Clone + Serialize` で、
//!   イベント配信（`broadcast`）にもそのまま載せられる。
//! - [`ErrorPayload::code`] は**安定した機械可読コード**であり、UI 側の分岐に使う。
//!   人間向け文言 (`message`) は自由に変えてよいが、`code` の値は契約として維持する。

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// コア層で発生しうる失敗の全体集合。
#[derive(Debug, Error)]
pub enum CoreError {
    /// 指定 ID のエージェントが登録簿に存在しない。
    #[error("エージェント `{0}` は登録されていません")]
    AgentNotFound(String),

    /// 既に同じ ID のエージェントが登録済み。
    #[error("エージェント `{0}` は既に登録されています")]
    DuplicateAgent(String),

    /// 既に同じ表示名のエージェントが登録済み（Spec 06）。
    ///
    /// 表示名は会話・束ね・入退室通知・顔ぶれの語彙で、重複すると
    /// それら全部が「どちらの話か」を失う。ID と違い構造では守られないので、
    /// 書き込みの入口（登録・改名）で弾く。
    #[error("表示名 `{0}` は既に使われています。別の名前を付けてください")]
    DuplicateAgentName(String),

    /// 参照されたモデルテンプレートが存在しない。
    #[error("モデルテンプレート `{0}` は登録されていません")]
    ModelTemplateNotFound(String),

    /// 参照された役職が存在しない（Spec 14）。
    ///
    /// **表示側はこれをエラーとして出さない。** 役職が引けないときは表示ごと
    /// 省く（`role_contract` 凍結 5）ので、この型が利用者に届くのは
    /// 「削除しようとした役職が既に無い」のような明示操作のときだけ。
    #[error("役職 `{0}` は登録されていません")]
    RoleNotFound(String),

    /// 指定 ID のグループが存在しない（Spec 51）。引けない `group_id` を持つ個体は
    /// 無所属として描かれるので、この型が届くのは明示操作（削除・改名）のときだけ。
    #[error("グループ `{0}` は登録されていません")]
    GroupNotFound(String),

    /// グループ名が空（Spec 51。見出しに何も出ないグループは作らない）。
    #[error("グループ名が空です")]
    InvalidGroupName,

    /// 指定 ID の予定が存在しない（Spec 07）。
    #[error("予定 `{0}` は登録されていません")]
    ScheduleNotFound(String),

    /// 予定の再現規則が不正（`hour > 23` / `minute > 59` / `everyMinutes == 0`）。
    #[error("予定の再現規則が不正です: {reason}")]
    InvalidSchedule {
        /// 不正と判断した具体的な理由。
        reason: String,
    },

    /// `schedules.json` が JSON として読めないため、予定の書き込みを保護している。
    ///
    /// 読めなかったファイルへ上書きすると、利用者が直せば戻ったはずの予定を
    /// 消すことになる。ファイルを直すか削除すれば次の起動から書き込める。
    #[error(
        "schedules.json が壊れているため予定を変更できません。\
         ファイルを修正するか削除してください: {reason}"
    )]
    ScheduleStoreBlocked {
        /// 読み込みが失敗した理由。
        reason: String,
    },

    /// 指定した目標が無い（Spec 92）。
    #[error("目標 `{0}` が見つかりません")]
    GoalNotFound(String),

    /// 操作した目標の案が、いまの案ではない（Spec 93。見ている間に置き換わったか、もう決まった）。
    #[error("目標の案が変わりました。新しい案を確かめてください")]
    GoalSuggestionChanged,

    /// 目標として受け付けられない値・操作（Spec 92）。
    #[error("目標を保存できません: {reason}")]
    InvalidGoal {
        /// 受け付けられない理由。
        reason: String,
    },

    /// `goals.json` が読めないため、目標の書き込みを保護している（`schedules.json` と同じ規律）。
    #[error(
        "goals.json が壊れているため目標を変更できません。\
         ファイルを修正するか削除してください: {reason}"
    )]
    GoalStoreBlocked {
        /// 読み込みが失敗した理由。
        reason: String,
    },

    /// 指定 ID の会話セッションが `sessions.redb` に存在しない（Spec 12）。
    #[error("会話 `{0}` は保存されていません")]
    SessionNotFound(String),

    /// 消そうとした会話にまだ処理が残っている（Spec 75 凍結 11）。
    ///
    /// 処理（受信箱で待っている依頼・飛行中のターン・承認待ちの計画・予定の後処理・要約・
    /// 下書き補助）はその会話への参照を持ち、答えをその会話へ書く。消すと答えの書き先が無くなる。
    /// **開いているかを問わない。** 切り替えは処理中でも拒まない（Spec 12 の不変条件 11 を撤回。
    /// `SESSION_SWITCH_BLOCKED` は撤去した — 文面が実態と逆になるので流用しない）。
    #[error(
        "会話 `{session_id}` にはまだ処理が残っています（{refs} 件）。\
         終わってから、または「■ 停止」で止めてから消してください"
    )]
    SessionBusy {
        /// 会話 ID。
        session_id: String,
        /// その会話への参照の数（残っている処理の数の目安）。
        refs: usize,
    },

    /// 会話の名前が改名の検査に落ちた（Spec 79 D3）。**保存しない。**
    ///
    /// 上限は文字数（`chars().count()`）で、バイトではない。改行は一覧の 1 行と削除の確認の
    /// 見出しを壊すので断る。文言は利用者に見える（UI は code で訳す）。**入力値は含めない。**
    #[error("会話の名前は改行を含まない {max} 字以内にしてください（いまは {chars} 字）")]
    InvalidSessionTitle {
        /// 前後の空白を落とした後の文字数。
        chars: usize,
        /// 上限（`SESSION_TITLE_MAX_CHARS`）。
        max: usize,
        /// 改行を含んでいたか。
        has_newline: bool,
    },

    /// 会話の保存先（`sessions.redb`）の操作に失敗した（Spec 12）。
    ///
    /// **どの操作で落ちたか**を必ず伴わせる。redb の失敗は開く・読む・書く・
    /// commit のどこでも起きえて、原因（ロック競合 / 破損 / 権限）が段によって違う。
    #[error("会話の保存先 `{path}` の{operation}に失敗しました: {reason}")]
    SessionStore {
        /// 対象パス。
        path: String,
        /// 失敗した操作（開く / 読み込み / 書き込み / 確定）。
        operation: &'static str,
        /// redb 側から得た説明。
        reason: String,
    },

    /// 会話の保存先（`sessions.redb`）を別のプロセスが開いている（Spec 64 D3）。
    ///
    /// redb の `DatabaseAlreadyOpen` だけをここへ写す。**`bootstrap` が起動を止めるのは
    /// この 1 つだけ** — 壊れたファイルや権限（[`Self::SessionStore`]）は今までどおり
    /// WARN で「会話を保存しない起動」を続ける。2 重オープンはそれらと違い、続けると
    /// `world.json` と `schedules.json` を 2 つのプロセスが書く事故になる。
    #[error("会話の保存先 `{path}` は別のプロセスが開いています（Fuseforks の GUI か、fuseforks-cli）")]
    SessionStoreLocked {
        /// 対象パス。
        path: String,
    },

    /// トークン予算の天井として受け付けられない値（Spec 13）。
    ///
    /// `0` は「即打ち切りの村」ではなく不正値（`token_budget` 契約の ceiling —
    /// 0 のマジック値を作らない。天井なしは `None` で表現する）。読み込み時の
    /// `Some(0) → None` 正規化は外部編集の遡及回収であって、設定経路の代役では
    /// ない — ここで受け付けて黙って倒すと「保存したのに別の値になる」。
    // 文言は UI の語彙（トークン制限 / 制限なし）に合わせる。内部の設計語は
    // 「天井」のまま（settings_contract の用語境界。接地／グラウンディングと同型）。
    #[error("トークン制限に 0 は設定できません。制限を外すには「制限なし」を選んでください")]
    InvalidTokenBudget,

    /// 判断役の `judge.toml` が検査に落ちた（Spec 62）。**保存しない。**
    ///
    /// `location` は `questions.kind` / `rules[2].when` / `otherwise` / `TOML` / `to` の形で、
    /// 画面は編集中の欄の隣にそのまま出す。
    #[error("判断役のファイルに誤りがあります（{location}: {message}）")]
    InvalidJudgeFile {
        /// どこで落ちたか。
        location: String,
        /// 何が悪いか。
        message: String,
    },

    /// AI 下書き補助（Spec 63）の要求を受け付けられない。**送る前に**拒否する —
    /// ツールを使わないテンプレート / 履歴の形が崩れている / 生成役の設定不備。
    #[error("AI 下書き補助を実行できません: {reason}")]
    InvalidAssistRequest {
        /// 受け付けない理由。
        reason: String,
    },

    /// トポロジー（接続関係）が不正。自己ループや未登録先への接続など。
    #[error("トポロジーが不正です: {reason}")]
    InvalidTopology {
        /// 不正と判断した具体的な理由。
        reason: String,
    },

    /// 稼働中のエージェントに対して再度起動を要求した。
    #[error("エージェント `{agent_id}` は既に稼働中です")]
    AlreadyRunning {
        /// 対象エージェント ID。
        agent_id: String,
    },

    /// 停止中のエージェントに対して停止・配送を要求した。
    #[error("エージェント `{agent_id}` は稼働していません")]
    NotRunning {
        /// 対象エージェント ID。
        agent_id: String,
    },

    /// 委譲の待ち時間が範囲外（Spec 44 凍結 4 — 30..=3600 秒）。
    #[error("委譲の待ち時間は 30〜3600 秒の範囲で指定してください")]
    InvalidAskTimeout,

    /// 次の候補（Spec 90）に、ツールを使わないテンプレートは選べない（候補は道具で受け取る）。
    #[error("テンプレート `{name}` はツールを使わない設定なので、次の候補には使えません")]
    InvalidNextStepsTemplate {
        /// テンプレートの表示名。
        name: String,
    },

    /// 指定した波が承認待ちの計画ではない（存在しない・確定済み・破棄済み・
    /// リングから押し出された、のいずれか。Spec 43）。
    #[error("波 {plan_id} は承認待ちの計画ではありません")]
    PlanWaveNotPending {
        /// 対象の波の同定子。
        plan_id: u64,
    },

    /// dispatch に渡された計画が検証に落ちた（Spec 43 凍結 3 —
    /// 判定は run_plan と同じ 1 実装）。
    #[error("計画を配送できません: {detail}")]
    PlanDispatchInvalid {
        /// 落ちた理由（宛先が接続先でない・重複・空）。
        detail: String,
    },

    /// 受信箱が詰まっており、メッセージを受け付けられない（背圧）。
    #[error("エージェント `{agent_id}` の受信箱が飽和しています（capacity={capacity}）")]
    MailboxFull {
        /// 対象エージェント ID。
        agent_id: String,
        /// 受信箱の容量。
        capacity: usize,
    },

    /// 単価表を取得できなかった（Spec 41）。
    ///
    /// **`ConfigIo` へ畳まない。** あちらは `source` を表示に出さないので、
    /// 「取得先が未設定」「https でない」「通信に失敗」「表が壊れている」が
    /// **すべて「設定ファイルの入出力に失敗」という嘘の 1 文へ落ちる**
    /// （実際には `pricing.json` は壊れていない）。**次の手が理由ごとに違う**
    /// ので、理由を本文で運ぶ。
    #[error("単価表を取得できませんでした: {reason}")]
    PricingFetch {
        /// 取得できなかった理由（そのまま画面へ出る）。
        reason: String,
    },

    /// Jev への接続を確かめられなかった（Spec 59 P2 の「接続を確かめる」）。
    ///
    /// **`ConfigIo` へ畳まない理由は [`Self::PricingFetch`] と同じ** — 「Account ID が
    /// 無い」「トークンが無い」「402（残高不足）」「通信に失敗」で次の手が全部違い、
    /// しかも `jev.json` は壊れていない。
    #[error("Jev への接続を確かめられませんでした: {reason}")]
    JevProbe {
        /// 確かめられなかった理由（そのまま画面へ出る）。
        reason: String,
    },

    /// サインイン時の自動起動を OS へ登録・解除・読み取りできなかった（Spec 69 D4）。
    ///
    /// **`ConfigIo` へ畳まない理由は [`Self::PricingFetch`] と同じ** — 書く先は設定ファイルではなく
    /// OS の登録（Windows のレジストリ / macOS の LaunchAgent / Linux の autostart）で、
    /// 「設定ファイルの入出力に失敗」では何が起きたかが嘘になる。理由は本文で運ぶ。
    #[error("サインイン時の自動起動を設定できませんでした: {reason}")]
    Autostart {
        /// 設定できなかった理由（そのまま画面へ出る）。
        reason: String,
    },

    /// 設定ファイルの読み書きに失敗した。
    #[error("設定ファイル `{path}` の入出力に失敗しました")]
    ConfigIo {
        /// 対象パス（ワークスペース相対）。
        path: String,
        /// 元の I/O エラー。
        #[source]
        source: std::io::Error,
    },

    /// 黒板の付箋を消せなかった（Spec 無し・2026-08-12 の UI 追加）。
    ///
    /// **完全削除へは倒さない。** ごみ箱が使えない環境（一部の Linux 構成・
    /// ネットワークドライブ）でこれが出る。`file` ツールの remove と同じ規律で、
    /// **取り消せない操作へ勝手に格上げしない**。
    #[error("黒板の付箋 `{name}` をごみ箱へ移せませんでした: {reason}")]
    BlackboardDeleteFailed {
        /// 対象のファイル名。
        name: String,
        /// 失敗の理由。
        reason: String,
    },

    /// エージェント ID などの識別子が命名規約に反しており、パスとして安全でない。
    #[error("識別子 `{value}` は使用できません（許可: 英数字・`-`・`_`、1〜64 文字）")]
    UnsafeIdentifier {
        /// 拒否した入力値。
        value: String,
    },

    /// アイコン画像が受け入れ条件（WebP 形式・サイズ上限）を満たさない。
    ///
    /// 変換は UI 層の責務（canvas で WebP 化してから送る契約）。コアは検証だけを持ち、
    /// 任意のバイト列が IPC 経由でワークスペースへ書かれる経路を塞ぐ。
    #[error("アイコン画像を受け付けられません: {reason}")]
    InvalidIcon {
        /// 拒否した具体的な理由。
        reason: String,
    },

    /// 添付画像が受け入れ条件を満たさない（`attachment_contract` 凍結 4 / Spec 23）。
    ///
    /// アイコンとは**別の変種**にする — 上限も文言も違うものを 1 つに畳むと、
    /// 画面の辞書が「どちらの上限の話か」を区別できなくなる。共有するのは
    /// WebP のマジックバイト判定（`attachment::is_webp`）だけ。
    // 文言は UI の語彙で書く（このメッセージは利用者に見える）。
    #[error("添付を受け付けられません: {reason}")]
    InvalidAttachment {
        /// 拒否した具体的な理由。
        reason: String,
    },

    /// 会話の参照（`@@`）を受け付けられない（Spec 58 / `quote_reference_contract` 凍結 2）。
    ///
    /// **発話ごと拒否する** — 参照なしで黙って送ると、送った人の意図と食い違う
    /// （添付と同じ規律）。理由は 3 つ: 発話が無い / サーヴァント発でない / 件数超過。
    // 文言は UI の語彙で書く（このメッセージは利用者に見える）。
    #[error("参照を受け付けられません: {reason}")]
    InvalidQuote {
        /// 拒否した具体的な理由。
        reason: String,
    },

    /// スキル（Spec 83・`skills_contract`）の操作を受け付けられない — `/名前` で宛先が選んでいない名前・
    /// 検査に落ちたスキル / 規則に合わない名前 / 同名が既にある / 取り込み元に `SKILL.md` が無い。
    /// **どれも何も書かず、`/名前` なら発話も投入しない**（参照と同じ規律）。
    #[error("スキルを使えません: {reason}")]
    InvalidSkill {
        /// 拒否した具体的な理由。
        reason: String,
    },

    /// 宛先のワイヤがその種別の添付を運べない（Spec 36 D2 / `carries` 表）。
    ///
    /// **[`Self::InvalidAttachment`] と別の変種にする — 人の次の手が違う。**
    /// あちらは「そのファイルが条件を満たさない」（次の手 = 別のファイル）、
    /// こちらは「ファイルは正しいが宛先が受けない」（次の手 = **別の宛先**）。
    /// 1 つに畳むと、画面が「小さくすれば送れる」と読める文言しか出せなくなる
    /// （`AGENT_NOT_FOUND` と `EXTERNAL_RECEPTION_UNSET` を分けたのと同じ判断）。
    ///
    /// **これは構造の話で、モデルの受理とは層が違う。** ワイヤに書ける形が
    /// あっても受理しないモデルは 400 を返し、そちらは画面へ別経路で出る。
    // 文言は UI の語彙で書く（このメッセージは利用者に見える）。
    #[error("この宛先へは{kind}を送れません（接続先: {provider}）。{hint}")]
    AttachmentNotCarried {
        /// 種別の表示名（画像 / 音声 / 動画 / PDF）。
        kind: String,
        /// ワイヤの名前（`turn:` 行の `backend=` と同じ語）。
        provider: String,
        /// 次の手（どの接続先なら運べるか）。
        hint: String,
    },

    /// 利用者の呼び名が受け入れ条件を満たさない（`user_identity_contract` 凍結 4）。
    ///
    /// 呼び名は封筒 `【送り手: {名前}】` としてサーヴァントのプロンプトと履歴の
    /// 両方へ入るので、書式が壊れると 1 つの発話が 2 つに読める。**注意書きでは
    /// 塞げない** — `api_key_env` は 4 箇所に注意文を置いて型は素の `String` の
    /// ままで、実キーが平文で保存された。
    ///
    /// **`reason` に入力値そのものを載せない。** 拒否の過程で壊れた値を再放流
    /// しないため、載せてよいのは規則と字数だけ。
    // 文言は UI の語彙で書く（`InvalidTokenBudget` と同じ。settings_contract の
    // 用語境界 — このメッセージは利用者に見える）。
    #[error("呼び名を受け付けられません: {reason}")]
    InvalidUserName {
        /// 拒否した具体的な理由。**入力値は含めない。**
        reason: String,
    },

    /// 外部からの依頼を受ける窓口が未設定（Spec 25 D2）。
    ///
    /// **「窓口が消えた」とは別のエラーにする** — 前者は設定し直す操作、
    /// 後者は初めて設定する操作で、人がとる次の手が違う。窓口が削除済みの
    /// 場合は [`Self::AgentNotFound`] が返る（`mcp_server_contract` 凍結 7）。
    #[error("外部からの依頼を受け取る窓口が設定されていません（システム設定で選んでください）")]
    ExternalReceptionUnset,

    /// 別の外部依頼を処理中（Spec 25 D7 — 同時 1 本）。
    ///
    /// **待たせずに即断る。** 待つと、村が自分自身を MCP サーバーとして
    /// 登録した閉路のデッドロックが `ask_timeout` ぶん居座り、呼ぶ側からは
    /// 「重い依頼で遅い」と区別が付かなくなる。
    #[error("別の外部依頼を処理中です。終わってからもう一度お試しください")]
    ExternalBusy,

    /// MCP の `headers` の秘密の参照名が書けない形（`[A-Z0-9_]+` でない。Spec 65 D3）。
    ///
    /// GUI は `mcp.json` から拾った名前しか出さないので、ここへ来るのは IPC を直接叩いたとき。
    #[error("秘密の名前 `{name}` は使えません（英大文字・数字・`_` だけ）")]
    InvalidSecretName {
        /// 拒否した名前（秘密の値ではない）。
        name: String,
    },

    /// OS の資格情報ストアの操作に失敗した。
    ///
    /// **秘密そのものはこのエラーに載せない。** 保管の失敗を伝えるために
    /// 保管対象を露出させたら本末転倒になる。
    #[error("資格情報ストアの{operation}に失敗しました: {message}")]
    SecretStore {
        /// 失敗した操作（取得 / 保存 / 削除）。
        operation: &'static str,
        /// OS 側から得た説明。秘密は含まない。
        message: String,
    },

    /// 認証が必要なテンプレートなのに、資格情報ストアにキーが登録されていない。
    #[error("モデルテンプレート `{template}` の API キーが未登録です（「モデルテンプレートを管理」の画面から登録してください）")]
    CredentialMissing {
        /// 対象テンプレートの表示名。
        template: String,
    },

    /// LLM 境界の失敗。詳細な分類は [`crate::llm::LlmError`] が持つ。
    #[error(transparent)]
    Llm(#[from] crate::llm::LlmError),

    /// MCP サーバーとのやり取りに失敗した。
    ///
    /// MCP サーバーは外部コマンドであり、未インストール・パス違い・権限で
    /// 普通に落ちる。**どのサーバーか**を必ず伴わせる — 複数台繋がっている状態で
    /// 「MCP が失敗しました」とだけ言われても、利用者は直しようがない。
    #[error("MCP サーバー `{server}` との通信に失敗しました: {message}")]
    Mcp {
        /// 対象サーバーの設定上の名前。
        server: String,
        /// 失敗の説明。
        message: String,
    },

    /// Rayon 側へ逃がした CPU バウンド処理が失敗した。
    #[error("計算タスクが失敗しました: {0}")]
    Compute(String),

    /// JSON の直列化・逆直列化に失敗した。
    #[error("直列化に失敗しました: {0}")]
    Serde(#[from] serde_json::Error),
}

impl CoreError {
    /// UI 側の分岐に使う安定コードを返す。
    ///
    /// この文字列は外部契約として扱い、変更する場合は TypeScript 側の
    /// `ErrorCode` と同時に更新すること。
    pub fn code(&self) -> &'static str {
        match self {
            Self::AgentNotFound(_) => "AGENT_NOT_FOUND",
            Self::DuplicateAgent(_) => "DUPLICATE_AGENT",
            Self::DuplicateAgentName(_) => "DUPLICATE_AGENT_NAME",
            Self::ModelTemplateNotFound(_) => "MODEL_TEMPLATE_NOT_FOUND",
            Self::RoleNotFound(_) => "ROLE_NOT_FOUND",
            Self::GroupNotFound(_) => "GROUP_NOT_FOUND",
            Self::InvalidGroupName => "INVALID_GROUP_NAME",
            Self::ScheduleNotFound(_) => "SCHEDULE_NOT_FOUND",
            Self::InvalidSchedule { .. } => "INVALID_SCHEDULE",
            Self::ScheduleStoreBlocked { .. } => "SCHEDULE_STORE_BLOCKED",
            Self::GoalNotFound(_) => "GOAL_NOT_FOUND",
            Self::InvalidGoal { .. } => "INVALID_GOAL",
            Self::GoalSuggestionChanged => "GOAL_SUGGESTION_CHANGED",
            Self::GoalStoreBlocked { .. } => "GOAL_STORE_BLOCKED",
            Self::SessionNotFound(_) => "SESSION_NOT_FOUND",
            Self::SessionStore { .. } => "SESSION_STORE_FAILED",
            Self::SessionStoreLocked { .. } => "SESSION_STORE_LOCKED",
            Self::SessionBusy { .. } => "SESSION_BUSY",
            Self::InvalidSessionTitle { .. } => "INVALID_SESSION_TITLE",
            Self::InvalidTokenBudget => "INVALID_TOKEN_BUDGET",
            Self::InvalidJudgeFile { .. } => "INVALID_JUDGE_FILE",
            Self::InvalidAssistRequest { .. } => "INVALID_ASSIST_REQUEST",
            Self::InvalidTopology { .. } => "INVALID_TOPOLOGY",
            Self::AlreadyRunning { .. } => "ALREADY_RUNNING",
            Self::NotRunning { .. } => "NOT_RUNNING",
            Self::InvalidAskTimeout => "INVALID_ASK_TIMEOUT",
            Self::InvalidNextStepsTemplate { .. } => "INVALID_NEXT_STEPS_TEMPLATE",
            Self::PlanWaveNotPending { .. } => "PLAN_WAVE_NOT_PENDING",
            Self::PlanDispatchInvalid { .. } => "PLAN_DISPATCH_INVALID",
            Self::MailboxFull { .. } => "MAILBOX_FULL",
            Self::PricingFetch { .. } => "PRICING_FETCH",
            Self::JevProbe { .. } => "JEV_PROBE",
            Self::Autostart { .. } => "AUTOSTART",
            Self::ConfigIo { .. } => "CONFIG_IO",
            Self::BlackboardDeleteFailed { .. } => "BLACKBOARD_DELETE_FAILED",
            Self::UnsafeIdentifier { .. } => "UNSAFE_IDENTIFIER",
            Self::InvalidIcon { .. } => "INVALID_ICON",
            Self::InvalidAttachment { .. } => "INVALID_ATTACHMENT",
            Self::InvalidQuote { .. } => "INVALID_QUOTE",
            Self::InvalidSkill { .. } => "INVALID_SKILL",
            Self::AttachmentNotCarried { .. } => "ATTACHMENT_NOT_CARRIED",
            Self::InvalidUserName { .. } => "INVALID_USER_NAME",
            Self::InvalidSecretName { .. } => "INVALID_SECRET_NAME",
            Self::ExternalReceptionUnset => "EXTERNAL_RECEPTION_UNSET",
            Self::ExternalBusy => "EXTERNAL_BUSY",
            Self::SecretStore { .. } => "SECRET_STORE_FAILED",
            Self::CredentialMissing { .. } => "CREDENTIAL_MISSING",
            // LLM 境界のコードはそのまま透過させ、UI 側で 1 つの体系として扱えるようにする。
            Self::Llm(err) => err.code(),
            Self::Mcp { .. } => "MCP_FAILED",
            Self::Compute(_) => "COMPUTE_FAILED",
            Self::Serde(_) => "SERDE_FAILED",
        }
    }

    /// このエラーが特定のエージェントに帰属する場合、その ID を返す。
    ///
    /// UI 側はこれを使って、該当カードだけを失敗表示に切り替える。
    pub fn agent_id(&self) -> Option<&str> {
        match self {
            Self::AgentNotFound(id) | Self::DuplicateAgent(id) => Some(id),
            Self::AlreadyRunning { agent_id }
            | Self::NotRunning { agent_id }
            | Self::MailboxFull { agent_id, .. } => Some(agent_id),
            _ => None,
        }
    }

    /// 呼び出し側の再試行で回復しうるかどうかの目安。
    ///
    /// UI はこの値を見て「再試行」ボタンを出すかどうかを決める。
    /// LLM 境界の判定は [`crate::llm::LlmError::is_transient`] に委譲する
    /// （安全フィルタ拒否やスキーマ不一致は再送しても回復しないため、そこで弾かれる）。
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::MailboxFull { .. } | Self::Compute(_) => true,
            Self::Llm(err) => err.is_transient(),
            _ => false,
        }
    }

    /// 接続先が 60 秒を超える待ちを明示したので再試行をやめた失敗なら、その待ち時間（2026-10-19）。
    /// 判定は [`crate::llm::LlmError::retry_after_too_long`] に委譲する。読むのは失敗したターンの注記と
    /// [`ErrorPayload::retry_after_secs`] — どちらも村や画面の言語で文にする側。
    pub fn retry_after_too_long(&self) -> Option<std::time::Duration> {
        match self {
            Self::Llm(err) => err.retry_after_too_long(),
            _ => None,
        }
    }

    /// この接続先が画像を受け付けなかった（WebP も JPEG も 400）失敗か（2026-10-20）。判定は
    /// [`crate::llm::LlmError::images_rejected`] に委譲する。読むのは失敗したターンの注記と
    /// [`ErrorPayload::images_rejected`] — どちらも村や画面の言語で文にする側。
    pub fn images_rejected(&self) -> bool {
        matches!(self, Self::Llm(err) if err.images_rejected())
    }

    /// こちらの待ち時間（テンプレートの「タイムアウト(秒)」）で切った失敗なら、その待ち時間（2026-11-21）。
    /// [`crate::llm::LlmError::timed_out_after`] に委譲する。読むのは [`ErrorPayload::timeout_secs`] だけ。
    pub fn timed_out_after(&self) -> Option<std::time::Duration> {
        match self {
            Self::Llm(err) => err.timed_out_after(),
            _ => None,
        }
    }

    /// ローカルのモデルを使えなかった失敗なら、そのモデルと理由（Spec 86・`local_llm_contract` 14）。
    /// 読むのは [`ErrorPayload::local_model`] だけ — 文にするのは画面。
    pub fn local_model(&self) -> Option<LocalModelNotice> {
        match self {
            Self::Llm(crate::llm::LlmError::LocalModel { model, reason, .. }) => Some(LocalModelNotice {
                model: model.clone(),
                reason: *reason,
            }),
            _ => None,
        }
    }

    /// エージェントの稼働を降ろすべき失敗か。
    ///
    /// **[`Self::is_retryable`] とは別の問い。** 再試行の可否は「**この 1 件**を
    /// もう一度投げて意味があるか」で、こちらは「**以後のすべての依頼**が同じく
    /// 失敗するか」を問う。設定不備（API キー不在）は後者に当たるので降ろすが、
    /// 出力上限（[`crate::llm::LlmError::OutputTruncated`]）は当たらない —
    /// **その依頼の生成物が大きすぎただけ**で、次が小さければ普通に通る。
    ///
    /// この 2 つを 1 つの述語に畳んでいると、上限超えのたびにエージェントが
    /// 停止する（2026-07-31 に分離。failures.md #40）。
    pub fn stops_the_agent(&self) -> bool {
        match self {
            Self::Llm(crate::llm::LlmError::OutputTruncated { .. }) => false,
            other => !other.is_retryable(),
        }
    }

    /// 構造化出力のパースに失敗した際の生応答。再生成プロンプトへ添える燃料。
    pub fn raw_output(&self) -> Option<&str> {
        match self {
            Self::Llm(err) => err.raw_output(),
            _ => None,
        }
    }
}

/// GUI 境界を越えるためのエラー表現。
///
/// `source` 連鎖は [`ErrorPayload::detail`] に文字列として畳み込まれる。
/// これは「型を渡す」のではなく「表示可能な事実を渡す」ための構造体である。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorPayload {
    /// 安定した機械可読コード。UI の分岐キー。
    pub code: String,
    /// 人間向けの一行説明。
    pub message: String,
    /// `source` 連鎖を畳み込んだ詳細（存在する場合）。
    pub detail: Option<String>,
    /// 帰属するエージェント ID（特定できる場合）。
    pub agent_id: Option<String>,
    /// 再試行で回復しうるか。
    pub retryable: bool,
    /// 接続先が 60 秒を超える待ちを明示して再試行をやめたときの秒数。それ以外は `None`（2026-10-19）。
    ///
    /// **コアは秒数だけを運び、文にするのは画面**（`formatError` が表示の言語で「接続先は N 秒後の
    /// 再試行を求めています」を添える）。それまでは LLM の層が日本語固定の文を `message` の中へ
    /// 書き足しており、英語の表示に日本語が混ざった。`world.json` の `lastError` にも入るので、
    /// 欄の無い古い記録は `default` で `None` として読む。
    #[serde(default)]
    pub retry_after_secs: Option<u64>,
    /// この接続先が画像を受け付けなかった（WebP も JPEG も 400）か（2026-10-20）。
    ///
    /// `retry_after_secs` と同じく**コアは事実だけを運び、文にするのは画面**（`formatError` が表示の言語で
    /// 「この接続先は画像を受け付けません…画像なしで送り直してください」を添える）。それまでは LLM の層が
    /// 日本語固定の文を `message` の中へ差し替えていた。欄の無い古い記録は `default` で偽として読む。
    #[serde(default)]
    pub images_rejected: bool,
    /// 接続先がテンプレートの「タイムアウト(秒)」以内に応答せず、こちらが切ったときの秒数（2026-11-21）。
    ///
    /// それまで画面に出たのは reqwest の原文「…: operation timed out」だけで、どの設定を延ばせば通るのかが
    /// 分からなかった（`gemini-4-hydrogen` が 120 秒を 3 回続けて超えて止まった）。**コアは秒数だけを運び、
    /// 文にするのは画面**（`formatError` が表示の言語で「N 秒以内に応答がありませんでした…延ばすと通る
    /// ことがあります」を添える）。欄の無い古い記録は `default` で `None` として読む。
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    /// ローカルのモデルを使えなかったときのモデルと理由（Spec 86・`local_llm_contract` 14）。
    ///
    /// **コアは事実だけを運び、文にするのは画面**（`formatError` が表示の言語で「ローカルのモデル … のサーバーが
    /// 起動していません」などを添え、`missing_*` ならモデル登録の「ローカルモデル」へ案内する）。言語を知らない
    /// 層が文を書くと、英語の村に日本語が混ざる（`failures.md` #149）。欄の無い古い記録は `None` で読む。
    #[serde(default)]
    pub local_model: Option<LocalModelNotice>,
}

/// [`ErrorPayload::local_model`] の中身（`{ model, reason }`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalModelNotice {
    /// `owner/name/file.gguf`。
    pub model: String,
    /// 閉じた理由。
    pub reason: crate::llm::local::LocalModelReason,
}

impl From<&CoreError> for ErrorPayload {
    fn from(err: &CoreError) -> Self {
        // source 連鎖を辿り、根本原因まで含めて 1 本の文字列に畳み込む。
        let mut detail = String::new();
        let mut cursor: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(err);
        while let Some(cause) = cursor {
            if !detail.is_empty() {
                detail.push_str(" <- ");
            }
            detail.push_str(&cause.to_string());
            cursor = cause.source();
        }

        Self {
            code: err.code().to_owned(),
            message: err.to_string(),
            detail: if detail.is_empty() { None } else { Some(detail) },
            agent_id: err.agent_id().map(str::to_owned),
            retryable: err.is_retryable(),
            retry_after_secs: err.retry_after_too_long().map(|wait| wait.as_secs()),
            images_rejected: err.images_rejected(),
            timeout_secs: err.timed_out_after().map(|wait| wait.as_secs()),
            local_model: err.local_model(),
        }
    }
}

impl From<CoreError> for ErrorPayload {
    fn from(err: CoreError) -> Self {
        Self::from(&err)
    }
}

/// Tauri コマンドの戻り値 `Result<T, CoreError>` をそのまま使えるようにする。
///
/// Tauri v2 はエラー型に `Serialize` を要求するため、ここで [`ErrorPayload`] へ
/// 変換して送出する。これにより GUI 層に変換の責務を持たせずに済む。
impl Serialize for CoreError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        ErrorPayload::from(self).serialize(serializer)
    }
}

/// コア層の標準 `Result`。
pub type CoreResult<T> = Result<T, CoreError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_carries_stable_code_and_agent_id() {
        let err = CoreError::AlreadyRunning {
            agent_id: "agent_01".into(),
        };
        let payload = ErrorPayload::from(&err);

        assert_eq!(payload.code, "ALREADY_RUNNING");
        assert_eq!(payload.agent_id.as_deref(), Some("agent_01"));
        assert!(!payload.retryable);
    }

    /// 出力上限は「この依頼は無理」であって「このエージェントは無理」ではない。
    #[test]
    fn output_truncation_is_not_retryable_but_keeps_the_agent_running() {
        let err = CoreError::Llm(crate::llm::LlmError::OutputTruncated {
            limit: 4_096,
            usage: crate::llm::Usage::default(),
        });
        assert!(!err.is_retryable(), "同じ依頼を再送しても同じ所で切れる");
        assert!(
            !err.stops_the_agent(),
            "依頼が小さければ次は通るので、稼働は降ろさない"
        );

        // 設定不備は対照的に、以後のすべての依頼が同じく失敗する。
        let config = CoreError::Llm(crate::llm::LlmError::Config("キー不在".into()));
        assert!(config.stops_the_agent());
    }

    #[test]
    fn payload_folds_source_chain_into_detail() {
        let err = CoreError::ConfigIo {
            path: "agents/agent_01/SKILL.md".into(),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "見つかりません"),
        };
        let payload = ErrorPayload::from(&err);

        assert_eq!(payload.code, "CONFIG_IO");
        assert_eq!(payload.detail.as_deref(), Some("見つかりません"));
    }

    #[test]
    fn core_error_serializes_as_payload() {
        let err = CoreError::Compute("rayon worker が落ちました".into());
        let json = serde_json::to_value(&err).expect("シリアライズできること");

        assert_eq!(json["code"], "COMPUTE_FAILED");
        assert_eq!(json["retryable"], true);
    }

    /// 接続先が 60 秒を超える待ちを求めて止まった失敗は、秒数を `retryAfterSecs` で運ぶ（2026-10-19）。
    /// 文は運ばない — 画面が表示の言語で組む。
    #[test]
    fn payload_carries_the_seconds_of_a_too_long_hint() {
        let stopped = CoreError::Llm(crate::llm::LlmError::Api {
            status: 429,
            body: r#"{"error":{"message":"slow down"}}"#.into(),
            class: crate::llm::retry::RetryClass::RateLimit,
            code: None,
            retry_after: Some(std::time::Duration::from_secs(3600)),
            hint_src: crate::llm::retry::HintSource::Header,
        });
        let json = serde_json::to_value(&stopped).expect("シリアライズできること");
        assert_eq!(json["retryAfterSecs"], 3600);
        assert!(
            !json["message"].as_str().unwrap().contains("秒後の再試行"),
            "コアは文を書かない: {json}"
        );

        // 秒数が無い失敗では null（欄そのものは常にある）。
        let plain = serde_json::to_value(CoreError::Llm(crate::llm::LlmError::api(500, "boom"))).unwrap();
        assert!(plain["retryAfterSecs"].is_null());
        // タイムアウトの秒数（2026-11-21）も、タイムアウトでない失敗では null。
        assert!(plain["timeoutSecs"].is_null());

        // 欄の無い古い記録（world.json の lastError）も読める。
        let old: ErrorPayload = serde_json::from_str(
            r#"{"code":"LLM_API","message":"m","detail":null,"agentId":null,"retryable":true}"#,
        )
        .expect("欄の無い記録を読めること");
        assert_eq!(old.retry_after_secs, None);
        assert!(!old.images_rejected);
        assert_eq!(old.timeout_secs, None);
    }

    /// 画像を受け付けなかった失敗は `imagesRejected` で運ぶ（2026-10-20）。コードと表示は 400 の `Api` と同じ。
    #[test]
    fn payload_carries_the_image_rejection() {
        let rejected = CoreError::Llm(crate::llm::LlmError::ImagesRejected {
            body: "unsupported image format".into(),
        });
        let json = serde_json::to_value(&rejected).expect("シリアライズできること");
        assert_eq!(json["imagesRejected"], true);
        assert_eq!(json["code"], "LLM_API", "UI の分岐キーは従来の 400 と同じ");
        let message = json["message"].as_str().unwrap();
        assert!(!message.contains("画像を受け付けません"), "コアは案内の文を書かない: {message}");
        assert!(message.contains("unsupported image format"), "接続先の原文は残す: {message}");
        assert!(!rejected.is_retryable(), "再送しても回復しない（従来の 400 と同じ）");

        let plain = serde_json::to_value(CoreError::Llm(crate::llm::LlmError::api(400, "boom"))).unwrap();
        assert_eq!(plain["imagesRejected"], false);
    }
}
