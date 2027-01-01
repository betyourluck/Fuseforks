//! ドメインの名詞（Data-First Grounding）。
//!
//! ここに定義される型が、Rust / IPC / TypeScript の三者で共有される唯一の契約である。
//! フィールドを増減させた場合は `apps/gui-tauri/src/types.ts` を必ず同時に更新すること。

use serde::{Deserialize, Serialize};
use std::fmt;

/// 識別子として許可する最大文字数。ファイルシステム上のディレクトリ名に使うため制限する。
const MAX_IDENT_LEN: usize = 64;

/// 識別子が「ファイル名として安全か」を判定する。
///
/// 許可するのは英数字・`-`・`_` のみ。`.` や `/` を弾くことで、
/// エージェント ID を経由したパストラバーサルを型の入口で封じる。
pub fn is_safe_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_IDENT_LEN
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// エージェントの一意識別子。
///
/// `String` の newtype にすることで、モデルテンプレート ID や RAG ソース名との
/// 取り違えをコンパイル時に検出する。ワイヤ表現は透過的な文字列。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AgentId(String);

impl AgentId {
    /// 検証なしで生成する。永続化された値の復元など、既に検証済みの経路で使う。
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// 内部文字列を借用する。
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// ファイルシステム上のディレクトリ名として安全か判定する。
    pub fn is_safe(&self) -> bool {
        is_safe_identifier(&self.0)
    }
}

impl fmt::Display for AgentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for AgentId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<String> for AgentId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

/// モデルテンプレートの一意識別子。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ModelTemplateId(String);

impl ModelTemplateId {
    /// 検証なしで生成する。
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// 内部文字列を借用する。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ModelTemplateId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for ModelTemplateId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<String> for ModelTemplateId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

/// エージェントのライフサイクル状態。
///
/// 失敗理由をこの enum に持たせず [`AgentSnapshot::last_error`] へ分離しているのは、
/// ワイヤ表現を `"running"` のような素の文字列に保ち、UI 側の分岐を単純にするため。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    /// 停止しており、受信箱も存在しない。
    #[default]
    Idle,
    /// 起動処理の最中。
    Starting,
    /// 稼働中。受信箱がメッセージを受け付ける。
    Running,
    /// 停止処理の最中。
    Stopping,
    /// 直前の実行が失敗して停止した。詳細は `last_error` に入る。
    Failed,
}

impl AgentStatus {
    /// 稼働時間の計測対象となる状態か。
    pub fn is_active(self) -> bool {
        matches!(self, Self::Starting | Self::Running)
    }

    /// 表示語彙。UI の辞書（`labels.status.*`）と**同一**であること。
    ///
    /// 顔ぶれ（Spec 06）はこの語彙でプロンプトに載る。画面とプロンプトで
    /// 同じ相手が違う言葉で呼ばれると、利用者とエージェントの会話が
    /// 噛み合わなくなる（「停止中って出てますよ」「こちらでは Idle です」）。
    /// **英語の腕（Spec 35）も同じ理由で `locales/en.json` の語彙に揃える** —
    /// 独自の英語（"active" 等）を発明すると同じ食い違いが英語村で再演する。
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "停止中",
            Self::Starting => "起動中",
            Self::Running => "稼働中",
            Self::Stopping => "停止処理中",
            Self::Failed => "失敗",
        }
    }

    /// [`Self::label`] の英語（Spec 35。`locales/en.json` の `labels.status.*` と同一）。
    pub fn label_en(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Starting => "Starting",
            Self::Running => "Running",
            Self::Stopping => "Stopping",
            Self::Failed => "Failed",
        }
    }
}

/// 役職の一意識別子（Spec 14）。
///
/// **表示名ではなく id で指す。** 役職を改名してもサーヴァント側の参照は
/// 切れない — 変わりやすいもの（表示名）と変わりにくいもの（id）を同じ語に
/// 縛らないため（`AgentId` と表示名の関係と同じ形。`failures.md` #51 一般化 2）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AgentRoleId(String);

impl AgentRoleId {
    /// 検証なしで生成する。
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// 内部文字列を借用する。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for AgentRoleId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for AgentRoleId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<String> for AgentRoleId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

/// サーヴァントのグループの識別子（Spec 51）。**コアが発行する UUID v4**で、
/// 削除しても再発行しない — 引けない `group_id` を個体に残す設計（`group_contract`
/// 凍結 3）と組むと、再利用した id が削除前の個体を黙って吸う。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AgentGroupId(String);

impl AgentGroupId {
    /// 既存の id を包む（`world.json` から読むとき・テスト用）。発行は [`Self::fresh`]。
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// 新しい id を発行する。
    #[must_use]
    pub fn fresh() -> Self {
        Self(uuid::Uuid::new_v4().to_string())
    }

    /// 文字列として借りる。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for AgentGroupId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for AgentGroupId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<String> for AgentGroupId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

/// サーヴァント一覧の区分け = タスク名（Spec 51）。役職と同じ棚（`world.json`）に
/// 住み、**村を配ると付いて回る**。
///
/// **隠すのは見え方であって線ではない** — 非表示の集合はこの型に無く、端末の
/// `localStorage` に住む（`group_contract` 凍結 1）。名前は**プロンプトへ入れない**
/// （凍結 4。「調査」「リリース」を読んだ個体はその語に寄る）。**実行経路で読まない**
/// （凍結 5。配送・権限・ツール提示・`plan` の撒き先のどの分岐にも入らない）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentGroup {
    /// 一意識別子。
    pub id: AgentGroupId,
    /// 見出しに出る名前。空は拒む。重複は拒まない（タスク名は重なりうる）。
    pub name: String,
    /// **全体の ▶** がこのグループの個体を対象にするか（既定 true）。
    ///
    /// グループ自身の ▶/■ には効かない — 効かせると OFF のグループの ▶ が死んだ
    /// ボタンになる。個体の `batch_start` は別の門で、全体 ▶ の対象は
    /// `agent.batch_start && (無所属 || group.batch_start)`（凍結 7）。
    /// **非表示とは独立** — 隠したグループも全体 ▶ で起きる。休ませるのはこのスイッチ。
    #[serde(default = "default_true")]
    pub batch_start: bool,
    /// この版が知らない欄（[`UnknownFields`]）。
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// 判断特化のエージェント（Spec 62・`judge_contract`）。
///
/// **問いと規則は `{workspace}/judges/<id>/judge.toml` に住み、ここには持たない**
/// （`crate::judge::JudgeFile`）。起動・受信箱・履歴を持たない — 呼び出し元のツール呼び出しの
/// 中で同期的に評価される関数で、会話の相手ではない。
///
/// **`id` は [`AgentId`] 型で、サーヴァントと同じ名前空間。** サーヴァントの
/// `connected_agents` に入れると線になり、`topology_positions` にも同じ鍵で座標が入る。
/// ID と表示名の一意性は 2 つの一覧をまたぐ（`World::register_judge`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JudgeSpec {
    /// 一意識別子。[`AgentId::is_safe`] を通る（`judges/<id>/` のディレクトリ名になる）。
    pub id: AgentId,
    /// 表示名。サーヴァントの表示名とも重ならない。
    pub name: String,
    /// 「判断特化」の見出しの下の並び。サーヴァントの並びとは独立。
    #[serde(default)]
    pub order: u32,
    /// 利用者の有効/無効（左ペインのトグル）。**既定は有効** — この欄より前に作った判断役
    /// （欄の無い `world.json`）は有効のまま読む。無効なら有効の述語が最初に `Disabled` を返し、
    /// ツールも地図の破線も出ない。**ファイル・線・座標は残す**（戻したときにそのまま使える）。
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 地図の表示を連動させるグループ（2026-11-29 利用者要望。編集ダイアログの「非表示に連動する」）。
    /// **表示だけ** — このグループを絆の地図で非表示にすると、この判断役のノードと、判断役に触れる
    /// 線も地図から隠れる。評価・配送・ツールの提示・`plan` のどれもこの欄を読まない
    /// （`judge_contract`。`tests/judge_hide_with_group.rs` が走査で留める）。
    ///
    /// **村（`world.json`）に置く理由はグループの所属（`AgentSpec::group_id`）と同じ** — 判断役と
    /// グループの関係は村の内容物で、配ると付いて回る。隠している状態そのものは端末の
    /// `localStorage` に残る（`group_contract` 凍結 1）ので、配った先で勝手に隠れることはない。
    ///
    /// `None` = 連動しない（今までどおり常に見える）。`World::groups` に無い id も連動しない —
    /// グループを消しても触らない（`group_contract` 凍結 3 と同じ。id は再発行しないので取り違えない）。
    #[serde(default)]
    pub hide_with_group: Option<AgentGroupId>,
    /// この版が知らない欄（[`UnknownFields`]）。
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// 役職バッジの色（Spec 14）。**閉じた列挙**で、実際の色値は持たない。
///
/// # なぜ自由な色文字列にしないか
///
/// 1. **配色は `style.css` の `@theme` 1 箇所で決める**という規律を保つため。
///    `world.json` に生の色が入ると、配色がテーマの外へ漏れる
/// 2. **読みやすさを構造で保証するため。** 明度と彩度は実装側で固定し、
///    変わるのは色相だけ（`avatarHue` と同じ形）。自由入力にすると
///    暗い背景に暗い色を選べてしまい、読めないバッジが作れる
/// 3. 村を配ったときに**受け取った側のテーマでも成立する**
///
/// `None` = 色なし（既定の枠線と字色。今までのバッジと同じ見た目）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RoleColor {
    /// 赤。
    Red,
    /// 橙。
    Orange,
    /// 琥珀。
    Amber,
    /// 緑。
    Green,
    /// 青緑。
    Teal,
    /// 青。
    Blue,
    /// 菫。
    Violet,
    /// 桃。
    Pink,
}

/// 役職（Spec 14）。**雛形**と**ラベル**の 2 役を兼ねる。
///
/// 兼ねるが、混ぜない — [`AgentRoleDefaults`] は**新規作成のときだけ**効き
/// （そこで `AgentSpec` と `Soul.md` へ**コピー**される）、
/// [`AgentRole::name`] は**動いている間ずっと**効く（`role_id` から**参照**で引かれる）。
///
/// この非対称が Spec 14 の核。中身を参照にすると「後から直すと全員に効く共有
/// 規則」の層が条例と 2 つになり、名前をコピーにすると改名が伝わらない。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRole {
    /// 一意識別子。
    pub id: AgentRoleId,
    /// 画面に表示する名前。バッジと顔ぶれの行に出る。
    pub name: String,
    /// 人が読む説明。**プロンプトには入らない**（`role_contract` 凍結 6）。
    ///
    /// 読み手は「どの雛形を選ぶか」を決める人だけ。顔ぶれは毎ターン・全員ぶんを
    /// 素の値段で払うので、名前（3〜5 トークン）ではなく説明（50〜200）を
    /// 載せると固定費になる。自分の役職の説明は `Soul.md` に全文入っており、
    /// そちらは安定部なのでキャッシュが効く。
    #[serde(default)]
    pub description: String,
    /// バッジの色。`None` = 色なし（既定の枠線と字色）。
    ///
    /// **`name` と同じ「参照」側**（`defaults` ではない）。色を変えると
    /// **既にいる全個体のバッジが追従する** — 表示の属性であって、
    /// 作成時にコピーされる設定ではないため（機構 3 の分割）。
    ///
    /// **プロンプトには入らない。** 顔ぶれに載るのは役職名だけで、色は
    /// 画面のためだけにある（`role_contract` 凍結 6）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<RoleColor>,
    /// 新規作成のときだけ流し込まれる既定値。
    #[serde(default)]
    pub defaults: AgentRoleDefaults,
    /// この版が知らない欄（[`UnknownFields`]）。
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// 役職が持つ既定値（Spec 14。`role_contract` 凍結 2 の「入れる」5 欄 — Spec 83 で `skills`）。
///
/// **`AgentSpec` の全 18 欄のうち、ここに来るのは 4 欄だけ**（+ `soul` は
/// ファイルなので `AgentSpec` の欄ではない）。入れない 12 欄のうち、理由を書いてあるもの
/// （残りの `allow_handoff` / `plan_review` / `allow_plan` / `role_id` / `group_id` は
/// `role_contract` 凍結 2 の表が正。欄数の検算はテストの `NEVER_APPLIED` が
/// `AgentSpec` のワイヤの鍵の数から取る）:
///
/// - `connected_agents` — 入れると**役職を選んだ瞬間に線が引かれる**。
///   「線は人が引く」（AdaptOrch を採らなかった根拠）が崩れる
/// - `work_dir` — 絶対パスで端末ごとに違う。村を配ると存在しないパスを指す
/// - `rag_sources` — **Spec 18 で `work_dir` と同じ性質になった**（意味が
///   「索引済みソース名」から「フォルダの絶対パス」へ変わった）。雛形に入れると
///   村を配ったとき壊れた参照を配る。旧データの `defaults.ragSources` は
///   空配列しか存在しない（索引に入れる経路が無かった）ので移行は不要
/// - `order` — 左ペインの並び順。役職の性質ではない
/// - `batch_start` — 一括起動の対象。運用の選択
/// - `hears_room_log` — コスト設定（Spec 03）。村の懐事情で決まる
/// - `uses_blackboard` — 黒板ツールの提示（Spec 55）。個体の運用の選択
///
/// `id` / `name` は個体固有なので対象外。**18 = 対象外 2 + 入れる 4 + 入れない 12**（Spec 83 で `skills`）
/// （この doc は Spec 55 と 81 で欄が増えたときに「11 = 2 + 3 + 6」のまま取り残されていた。
/// Spec 83 P1 で数え直した）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "RawRoleDefaults")]
pub struct AgentRoleDefaults {
    /// `Soul.md` へ書き込む本文。役職の本体（Spec 83。旧欄名 `construct`）。
    ///
    /// **読みは [`RawRoleDefaults`] を通す** — 旧い欄 `construct` も読み、書くのは `soul` だけ。
    /// serde の alias にしないのは、旧版（`UnknownFields` を持つ v0.2.4 以降）が `soul` を
    /// 未知の欄として保持して `construct` と並べて書き戻すため（alias だと重複の欄として
    /// `world.json` ごと読めなくなる。`an_alias_rejects_the_form_an_old_version_writes_back`）。
    #[serde(default)]
    pub soul: String,
    /// 使用するモデルテンプレート。`None` = 役職として意見を持たない。
    ///
    /// **ここだけ存在検査が掛かる**（`role_contract` 凍結 2）。`world.json` に
    /// 宣言された登録簿なので、無い id はその場で分かる。
    #[serde(default)]
    pub model_template_id: Option<ModelTemplateId>,
    /// 提示する同梱ツール名の集合。`None` = 既定に従う（全同梱ツール）。
    #[serde(default)]
    pub enabled_tools: Option<Vec<String>>,
    /// 1 回の発話処理で許すツール実行の回数。`None` = 既定に従う。
    #[serde(default)]
    pub max_tool_iterations: Option<u8>,
    /// 使うスキルの名前の列（Spec 83・`skills_contract` 6）。`None` = 役職として意見を持たない。
    /// **名前の存在は検査しない**（作成の後にスキルを作る順序を壊さない — `rag_sources` を検査しなかったのと
    /// 同じ理由）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<Vec<String>>,
    /// **廃止した欄 `ragSources`**（Spec 18 D10）。読んで捨て、書き出さない
    /// （[`discard_retired`]）。`AgentSpec::rag_sources` は残っているが、役職の雛形からは
    /// 撤去した（村を配ると壊れた絶対パスを配るため）。
    #[serde(
        rename = "ragSources",
        default,
        skip_serializing,
        deserialize_with = "discard_retired"
    )]
    pub retired_rag_sources: (),
    /// この版が知らない欄（[`UnknownFields`]）。**`apply_to` は流し込まない** —
    /// 流し込む欄を知らない版が、知らない値を個体へ写すことはできない。
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// [`AgentRoleDefaults`] の読みの形（Spec 83・skills_contract 3）。
///
/// 旧い欄 `construct`（Spec 83 以前の役職の本体）を別の欄として読み、`soul` が空（空白だけを含む）なら
/// そちらを採る。旧い欄は [`AgentRoleDefaults`] に写さないので、書き戻すと消える。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRoleDefaults {
    #[serde(default)]
    soul: String,
    #[serde(rename = "construct", default)]
    retired_construct: String,
    #[serde(default)]
    model_template_id: Option<ModelTemplateId>,
    #[serde(default)]
    enabled_tools: Option<Vec<String>>,
    #[serde(default)]
    max_tool_iterations: Option<u8>,
    #[serde(default)]
    skills: Option<Vec<String>>,
    #[serde(rename = "ragSources", default, deserialize_with = "discard_retired")]
    retired_rag_sources: (),
    #[serde(flatten)]
    unknown: UnknownFields,
}

impl From<RawRoleDefaults> for AgentRoleDefaults {
    fn from(raw: RawRoleDefaults) -> Self {
        let soul = if raw.soul.trim().is_empty() && !raw.retired_construct.trim().is_empty() {
            raw.retired_construct
        } else {
            raw.soul
        };
        Self {
            soul,
            model_template_id: raw.model_template_id,
            enabled_tools: raw.enabled_tools,
            max_tool_iterations: raw.max_tool_iterations,
            skills: raw.skills,
            retired_rag_sources: raw.retired_rag_sources,
            unknown: raw.unknown,
        }
    }
}

impl AgentRoleDefaults {
    /// 既定値を `AgentSpec` へ流し込む（**新規作成のときだけ呼ぶ**）。
    ///
    /// `role_contract` 凍結 4 のとおり、**流し込みの発火点は新規作成ただ 1 つ**。
    /// 既存のサーヴァントに役職を付けるときは `role_id` だけを差し替え、
    /// この関数は呼ばない（上書きは取り消せない）。
    ///
    /// **触るのは 3 欄だけ。** `connected_agents` / `work_dir` / `rag_sources` /
    /// `order` / `batch_start` / `hears_room_log` には一切代入しない。
    ///
    /// `template_exists` はモデルテンプレートの存在判定。純関数に保つため
    /// `World` を直接受けない（テストが登録簿を組まずに書ける）。
    ///
    /// 戻りは**参照先が見つからず落とした欄の説明**。空でなければ呼び出し側が
    /// WARN を 1 行出す。**黙って落とさない** — `World::from_persisted` が
    /// 未登録先への接続を黙って落とすのは復元の場面で、こちらは人が今まさに
    /// 操作している最中なので、黙ると「入れたはずの設定が入っていない」が
    /// 見えない。`Soul.md` へ書く本文は [`Self::soul`] を直接読む
    /// （戻り値に同じものを載せると、2 つの真実ができる）。
    #[must_use = "落とした欄を捨てると「入れたはずの設定が入っていない」が見えなくなる"]
    pub fn apply_to(
        &self,
        spec: &mut AgentSpec,
        template_exists: impl Fn(&ModelTemplateId) -> bool,
    ) -> Vec<String> {
        let mut dropped = Vec::new();

        if let Some(template_id) = &self.model_template_id {
            if template_exists(template_id) {
                spec.model_template_id = template_id.clone();
            } else {
                // その欄だけ落とす。作成そのものは通す — 役職 1 つが壊れている
                // ことでサーヴァントを作れなくしない。
                dropped.push(format!("モデルテンプレート `{template_id}`"));
            }
        }

        if self.enabled_tools.is_some() {
            spec.enabled_tools = self.enabled_tools.clone();
        }
        if self.max_tool_iterations.is_some() {
            spec.max_tool_iterations = self.max_tool_iterations;
        }
        // スキル（Spec 83）。名前の存在は検査しない — 引けない名前は個体に残り、目録に出ないだけ。
        if let Some(skills) = &self.skills {
            spec.skills.clone_from(skills);
        }

        dropped
    }
}

/// エージェントの永続的な設定。ユーザーが編集する対象。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSpec {
    /// 一意識別子。設定ファイル置き場のディレクトリ名にもなる。
    pub id: AgentId,
    /// 画面に表示する名前。
    pub name: String,
    /// 使用するモデルテンプレート。
    pub model_template_id: ModelTemplateId,
    /// 見出し索引を張るフォルダの絶対パスの列（Spec 18 で意味を変更。
    /// 旧「索引済みソース名」— 実体は常に空だったので移行は不要）。
    ///
    /// **work_dir の内外を問わない読み取り専用の宣言**で、囲いの単位は領域では
    /// なく宣言（`rag_tool_contract`）。実在検査はツール側が呼び出しごとに掛け、
    /// **無効化であって削除ではない** — ここから消すのは人だけ。
    /// 検査を保存時に掛けない理由は work_dir と同じで、配布先の端末で開いて
    /// 保存しただけで宣言が消える事故を作らない。
    #[serde(default)]
    pub rag_sources: Vec<String>,
    /// このエージェントが発話を届けられる相手。有向グラフの出辺。
    #[serde(default)]
    pub connected_agents: Vec<AgentId>,
    /// 左ペインでの表示順。小さいほど上。
    #[serde(default)]
    pub order: u32,
    /// 同梱ツール（grep / diff）が読める作業フォルダの絶対パス。
    ///
    /// `None` なら未設定で、ツールは「設定されていない」と答えるだけになる。
    /// エージェントはプロンプトインジェクションを受けうるため、読める範囲は
    /// **ユーザーが明示したフォルダ**に限る。範囲の強制は設定値の検査ではなく
    /// ツール実行時の canonicalize + 前方一致で行う（symlink 経由の脱出は
    /// パス文字列の検査では塞げない）。
    #[serde(default)]
    pub work_dir: Option<String>,
    /// 1 回の発話処理で許すツール実行の回数（エージェント個別の上乗せ）。
    ///
    /// `None` なら [`crate::orchestrator::OrchestratorConfig::max_tool_iterations`]
    /// の既定値。コーディング用エージェントは調査（grep / fd / 読み比べ）の
    /// ツール往復が多く、既定の上限では調査の途中で打ち切られやすい。
    /// 上限に達したときの応答が空にならない保証は別にある
    /// （orchestrator の空応答フォールバック）ので、これは打ち切り頻度の調整。
    #[serde(default)]
    pub max_tool_iterations: Option<u8>,
    /// 提示する同梱ツール名の集合（Spec 02）。
    ///
    /// - `None` = 「既定に従う」— 全同梱ツールを提示。新しい同梱ツールが
    ///   増えれば自動で提示される。**新規作成時の保存値はこちら**
    /// - `Some(list)` = 「必要な道具だけ」— 列挙した分だけ提示。
    ///   新しい同梱ツールは自動で増えない（それが明示の意味）。空なら 0 本
    ///
    /// 対象は同梱ツールのみ（MCP 由来・転送・委譲は対象外）。
    /// 作業フォルダ未設定によるファイル系の自動除外は、このリストより優先される。
    #[serde(default)]
    pub enabled_tools: Option<Vec<String>>,
    /// 広場ログ（他エージェント同士の会話）を受け取るか（Spec 03）。
    ///
    /// **受信側だけの設定。** `false` にしても自分の発話は他エージェントの
    /// 広場ログに従来どおり載る — プライバシー機能ではなくコスト機能で、
    /// 毎ターン最大 `room_log_window × room_log_excerpt_chars` の固定費を絞る。
    #[serde(default = "default_true")]
    pub hears_room_log: bool,
    /// **転送**（`transfer_to_*`）をこの個体に提示するか。
    ///
    /// 転送は「相手に話を引き継いで自分は退く」道具で、**答えは依頼主へ戻らず
    /// 利用者へ流れる**。一方 **委譲（`ask_*`）は答えが必ず自分へ戻る**
    /// （戻り先は `reply_to` が決めており、モデルは触れない）。
    ///
    /// **進行役でこれを偽にする**のが用途。実機で、進行役が「報告してください」
    /// と書きながら転送を選び、ワーカーの答えが利用者へ返って
    /// オーケストレーションが成立しない事象が頻発した（2026-08-11）。
    /// ツールの説明では防げない — **説明を読んだうえで選んでいる**
    /// （`failures.md` #84 の一般化がそのまま当たる）。
    ///
    /// **既定は真。** 既存の村の挙動を変えないため、そして転送自体は正当だから
    /// （利用者の質問を適任へ回す経路がこれ）。偽にしても
    /// **委譲（`ask_*`）は残る** — 消えるのは転送だけ。並列委譲（`plan`）を切るのは
    /// 別の欄 [`Self::allow_plan`]（Spec 81）で、この欄は `plan` に触らない。
    #[serde(default = "default_true")]
    pub allow_handoff: bool,
    /// 手分け（`plan` ツール）を提示するか（Spec 81）。
    ///
    /// 偽にすると、この個体のモデルには `plan` が提示されず、呼んでも実行されない。
    /// **委譲（`ask_*`）は残る**（同じ応答で複数呼んでも直列に実行される）。転送は
    /// [`Self::allow_handoff`] が別に決める。
    ///
    /// **`plan_review` とは別の問い。** あちらは「撒く前に人が見るか」で、`plan` を止める
    /// 働きは無い（外すと確認なしで撒かれる）。起点は実機の報告 —「計画のチェックを
    /// 外しても束ねができ、確認だけが無くなる」（2026-12-09）。この欄が偽の間、
    /// `plan_review` は読まれない（値は消さない）。
    ///
    /// **既定は真**で、欄の無い `world.json` も真で読む。`skip_serializing_if` は付けない
    /// （`allow_handoff` と同じ。投影は画面が毎回読むので欄を省けない）。
    ///
    /// 偽でも束ねが起きる経路が 2 つある（`data_contract.yaml` の `allow_plan_invariant`）—
    /// 判断役が規則で撒く束ねと、設定を変える前に提案済みで承認待ちの波。
    #[serde(default = "default_true")]
    pub allow_plan: bool,
    /// 黒板ツール（`blackboard`）を提示するか（Spec 55）。
    ///
    /// **既定は真。** 黒板の規約（置き場・綴り・状態）を運ぶのは条例ではなくツールの
    /// 説明文なので、既定で出ていないと新しい村で付箋が 1 枚も書かれない。偽にするのは
    /// 黒板を使わない個体（毎ターンの schema の固定費を払わせない）。`enabled_tools` の
    /// 外に置くのは、明示配列を持つ既存の村に新ツールが生えない穴（Spec 18 D13）を
    /// 踏まないため。作業フォルダが無い個体には、真でも提示されない。
    #[serde(default = "default_true")]
    pub uses_blackboard: bool,
    /// 目標の提案（`suggest_goal`）を提示するか（Spec 93）。
    ///
    /// **既定は偽。** 道具の定義は毎ターンの固定費で、更新しただけで全員の入力が増えるのを避ける。
    /// この欄が決めるのは**提案すること**だけ — 切っても、承認待ちの案は消えず、承認も却下もできる。
    /// `enabled_tools` の外に置くのは [`Self::uses_blackboard`] と同じ理由。
    #[serde(default)]
    pub allow_goal_suggestions: bool,
    /// plan の編集窓（計画の確認・Spec 43）。真なら plan は配送せず**提案**を
    /// 記録してターンを終え、人の承認（`dispatch_plan_wave`）が配送を起こす。
    ///
    /// **既定は偽。** 既存の村の plan の挙動を 1 ミリも変えない（凍結 1）。
    /// 窓は人のための機構なので **per-call にしない** — LLM に「窓を飛ばす」
    /// 選択肢を与えると #84 の形で必ず飛ばされる。
    #[serde(default)]
    pub plan_review: bool,
    /// 一括起動（左ペインの ▶）の対象にするか。
    ///
    /// **自動起動ではない。** アプリを開いた時点で勝手に走り出すことはなく、
    /// 利用者が ▶ を押したときに「どれを起こすか」の選択だけを持つ。
    /// 起動は明示操作のまま — 開いただけで課金が始まる作りにしない。
    ///
    /// 既定は真。村の全員を起こすのが通常で、外すのは例外（重いモデルや
    /// 実験中の個体）だから、既定が偽だと ▶ が初回に何もしないボタンになる。
    ///
    /// **稼働状態ではない**（それは [`AgentStatus`]）。この 2 つを 1 つの
    /// トグルに兼ねさせていたのが元の UI で、「起動する」と「起動対象に含める」
    /// を区別できなかった。
    #[serde(default = "default_true")]
    pub batch_start: bool,
    /// この個体が**どの役職を雛形にして作られたか**（Spec 14）。
    ///
    /// **表示のためだけに持つ。** 実行経路でこの値を読んで分岐する箇所は
    /// 1 つも無い（`role_contract` 凍結 7）。設定の中身は作成時に
    /// [`AgentRoleDefaults::apply_to`] でコピー済みなので、**役職を削除しても
    /// このサーヴァントの動作は 1 ミリも変わらない**（バッジが消えるだけ）。
    ///
    /// **バッジは由来であって現在の中身を保証しない。** 作成後に
    /// `Soul.md` も `enabled_tools` も手で変えられるため、`role_id` が
    /// 「調査役」のまま中身が別、という個体が正当な操作で生まれる。これは
    /// コピー方式の必然で、**実装しても落ちないのでテストでは出ない** —
    /// ゆえに言葉のほうを実態に合わせてある（`role_contract` 凍結の外）。
    #[serde(default)]
    pub role_id: Option<AgentRoleId>,
    /// 所属するグループ（Spec 51）。**参照**であってコピーではない（`role_id` と同じ形）。
    ///
    /// `None` = 無所属。`World::groups` に無い id は無所属として描き、**次に所属を書く
    /// 操作**（設定ダイアログの保存 / 無所属の箱への drop）で `None` へ正規化する
    /// （`group_contract` 凍結 3）。**実行経路で読まない**（凍結 5）。
    #[serde(default)]
    pub group_id: Option<AgentGroupId>,
    /// 使うスキルの名前の列（Spec 83・`skills_contract` 6）。既定は空。
    ///
    /// 名前は村の `skills/<name>/` を指す**参照**。引けない名前（消したスキル・検査に落ちたスキル）も
    /// 残し、目録にも `/` にも出さない — 保存で落とさないので、スキルを作り直せば戻る（`group_id` と
    /// 同じ扱い）。**常に書く**（`allow_plan` と同じ — 投影が毎回読むので省かない）。
    #[serde(default)]
    pub skills: Vec<String>,
    /// この版が知らない欄（[`UnknownFields`]）。`AgentSnapshot` には写さない
    /// （画面は知らない欄を扱わず、差し替えの入口が既存の側から引き継ぐ）。
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

impl AgentSpec {
    /// 最低限の設定でエージェント定義を作る。
    pub fn new(
        id: impl Into<AgentId>,
        name: impl Into<String>,
        model_template_id: impl Into<ModelTemplateId>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            model_template_id: model_template_id.into(),
            rag_sources: Vec::new(),
            connected_agents: Vec::new(),
            order: 0,
            work_dir: None,
            max_tool_iterations: None,
            enabled_tools: None,
            hears_room_log: true,
            allow_handoff: true,
            allow_plan: true,
            uses_blackboard: true,
            allow_goal_suggestions: false,
            plan_review: false,
            batch_start: true,
            role_id: None,
            group_id: None,
            skills: Vec::new(),
            unknown: UnknownFields::default(),
        }
    }
}

/// 秘密の取得元。
///
/// 「どこから取るか」だけを保持し、**秘密そのものを保持できるバリアントを持たない**。
/// 平文の設定ファイルに秘密が入りうる経路を、型の段階で存在させないための形。
///
/// [`Unset`](Self::Unset) と [`NotRequired`](Self::NotRequired) を分けているのは、
/// **「まだ入れていない」と「要らない」は別の状態**だから。1 つにまとめると、
/// キー未登録のテンプレートが「認証不要」と解釈され、認証ヘッダ無しのリクエストが
/// 外部へ出ていく。ローカルで捕まえられるはずの設定不備が、サーバー側の 401 になる。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialSource {
    /// 未設定。既定値。
    ///
    /// 旧版の `"none"` もここへ落とす。旧 `"none"` は実質「まだ入れていない」であり、
    /// 「認証不要」と読み替えると未登録のまま外部へ送ることになる。
    #[default]
    #[serde(alias = "none")]
    Unset,
    /// 認証不要であるとユーザーが明示した。ローカル推論サーバなど。
    NotRequired,
    /// OS の資格情報ストアから取得する。キーはテンプレート ID。
    Keyring,
}

impl CredentialSource {
    /// 送信前に設定不備として弾くべき状態か。
    pub fn is_unresolved(self) -> bool {
        matches!(self, Self::Unset)
    }
}

/// この端末へ取ったローカルのモデルへの参照（Spec 86 D2）。**中身は持たない** — GB 単位の GGUF と推論サーバーは
/// 端末の棚（`{app_local_data_dir}/local_llm/`）にあり、村には参照だけが入る。
///
/// `repo` は Hugging Face の `owner/name`、`file` は `.gguf` のファイル名。2 つで 1 つのモデルを指す（同じ repo の
/// 別の量子化は別のモデル）。棚のパスへの写し方と名前の検査はホストが持つ（`local_llm_contract` 1）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct LocalModelRef {
    /// Hugging Face の repo（`owner/name`）。
    pub repo: String,
    /// repo の中の GGUF のファイル名。
    pub file: String,
}

impl LocalModelRef {
    /// 表示と計器に使う 1 行（`owner/name/file.gguf`）。
    pub fn label(&self) -> String {
        format!("{}/{}", self.repo, self.file)
    }
}

/// ローカルのテンプレートに保存する `baseUrl`（Spec 86 D2・`local_llm_contract` 2）。
///
/// **必ず失敗する値**にしておく。`localModel` を知らない旧版（v0.8.4 以前）で村を開くと `baseUrl` をそのまま
/// 使うので、前回のポートを保存していると、たまたまそのポートで待ち受けている別のプロセスへ要求を送ってしまう。
/// 新しい版はこの値を読まない（呼び出しの直前にメモリの表から差し込む）。
pub const LOCAL_MODEL_BASE_URL: &str = "http://127.0.0.1:0/v1";

/// LLM 接続設定のテンプレート。複数登録して各エージェントから参照する。
///
/// **この構造体は秘密を保持しない。** 保持するのは
/// [`ModelTemplate::credential`]、すなわち「どこから取るか」だけ。
/// 設定は平文のファイルに保存されるため、秘密を書ける場所を型から取り除いてある。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelTemplate {
    /// 一意識別子。
    pub id: ModelTemplateId,
    /// 画面に表示する名前。
    pub name: String,
    /// API の base URL（例: `https://api.openai.com/v1`）。
    ///
    /// エンドポイントの完全形ではなく base を保持するのは、`/chat/completions` と
    /// `/messages` のどちらを付けるかがプロバイダごとに違うため。パスの決定は adapter の責務。
    pub base_url: String,
    /// プロバイダに渡すモデル名（例: `gpt-4o`）。
    pub model: String,
    /// モデルのコンテキスト長。プロンプト構築時の切り詰め判断に使う。
    pub context_length: u32,
    /// サンプリング温度。
    ///
    /// **`None` なら送らない。** 新しめのモデルは `temperature` 非対応で、
    /// 送ると 400 を返す。既定値を勝手に補うとそのモデルで恒久的に失敗する。
    #[serde(default)]
    pub temperature: Option<f32>,
    /// 1 応答あたりの最大出力トークン数。
    ///
    /// **小さすぎる値は診断しにくい失敗を生む。** 上限を超えると本文もツール
    /// 呼び出しも成立せず、`LLM_OUTPUT_TRUNCATED` になる（失敗の方向が非対称 —
    /// 大きすぎる値は API が 400 で理由つきに弾くので気づけるが、小さすぎる値は
    /// 生成物の大きさ次第でしか表に出ない）。
    ///
    /// 既定は 32,000（2026-11-21 に 8,192 から上げた）。思考するモデルは思考の分も出力の枠から使い、
    /// 実機では Claude Sonnet が思考だけで 10,855 / 16,146 トークンを使って上限 10,000 / 15,000 で
    /// 切れた。この村のテンプレートは 19 個中 16 個が 15,973〜32,000 に直されていた。出力の上限が
    /// これより小さいモデルは 400 で断られるが、モデル登録の「接続テスト」がこの値のまま送るので
    /// 登録の時点で接続先の理由つきで分かる（Spec 68）。
    pub max_output_tokens: u32,
    /// 認証情報の取得元。
    ///
    /// 旧版の `apiKeyEnv`（環境変数名）は廃止した。読み込み時に
    /// [`ModelTemplate::retired_api_key_env`] が読んで捨て、`credential` は既定の
    /// [`CredentialSource::Unset`] になる。
    /// 移行にあたって利用者はキーを画面から入れ直すことになるが、
    /// 旧フィールドは名前しか持っておらず、そこから移せる値が存在しない。
    #[serde(default)]
    pub credential: CredentialSource,
    /// ワイヤプロトコルの明示指定。`None` なら `base_url` から自動判定する。
    #[serde(default)]
    pub provider: Option<crate::llm::Provider>,
    /// ツール呼び出し（function calling）を使うか。
    ///
    /// `tool_choice` を実装していない互換サーバ向けに `false` へ倒すと、
    /// スキーマをプロンプトへ載せるフォールバック経路に切り替わる。
    #[serde(default = "default_true")]
    pub use_tools: bool,
    /// 推論の深さ。`None` なら送らない。
    #[serde(default)]
    pub effort: Option<crate::llm::Effort>,
    /// Google 検索による接地を有効にするか。
    ///
    /// **[`crate::llm::Provider::Gemini`] を明示したテンプレートでのみ効く。**
    /// OpenAI 互換の口は `google_search` を `400 Invalid tool type` で拒否するため、
    /// 互換経路のまま真にしても接地は起きない（UI 側でも Gemini 選択時だけ出す）。
    ///
    /// 関数呼び出しとは併用できる。検索 → 関数呼び出しが 1 応答の中で連鎖するので、
    /// これを有効にしても `transfer_to_*` による委譲は止まらない（実測 2026-07-29）。
    #[serde(default)]
    pub google_search: bool,
    /// Grok の Live Search（web 検索）を有効にするか（Spec 31）。
    ///
    /// **[`crate::llm::Provider::XaiResponses`] を明示したテンプレートでのみ効く。**
    /// 名前にベンダー接頭辞を持つのは `google_search` と同じ理由 — 素の
    /// `web_search` は provider 中立に読め、後続の OpenAI web search と衝突する。
    /// 判定はフラグ単独ではなく [`ModelTemplate::xai_web_search_active`] を使うこと。
    #[serde(default)]
    pub xai_web_search: bool,
    /// Grok の Live Search（X 検索）を有効にするか（Spec 31）。
    ///
    /// `xai_web_search` と別トグルなのは、別ツール・別課金・別 output 種別と
    /// 実測済みのため（1 つに畳むと web だけ欲しい村が X の攻撃面まで開ける）。
    #[serde(default)]
    pub xai_x_search: bool,
    /// OpenAI の web 検索を有効にするか（Spec 34）。
    ///
    /// **[`crate::llm::Provider::OpenAiResponses`] を明示したテンプレートでのみ効く。**
    /// ベンダー接頭辞の理由は `xai_web_search` と同じ。
    /// 判定は [`ModelTemplate::openai_web_search_active`] を使うこと。
    #[serde(default)]
    pub openai_web_search: bool,
    /// OpenAI の Pro 推論モード（`reasoning.mode = "pro"`）を有効にするか（Spec 34）。
    ///
    /// **2 状態で足りる** — `mode` を送らないのと `"standard"` は `input_tokens` が
    /// 完全に一致する（実測 20 / 20）ので、省略 ≡ standard。
    /// 既定 OFF なのは効きが収穫逓減だから（GeneBench-Pro で Sol は +2.8 ポイント）。
    /// **入力の固定費が +1,538 トークンある**（実測）ので、常に良いものではない。
    #[serde(default)]
    pub openai_reasoning_pro: bool,
    /// Meta の web 検索（Spec 37）。**`provider == meta_responses` のときだけ効く。**
    ///
    /// 互換の口に検索は露出していないので、互換のまま真にしても何も起きない。
    /// 判定は [`ModelTemplate::meta_web_search_active`]（AND 述語）を使う。
    ///
    /// **検索は入力を桁で膨らませる** — 実測で `input_tokens` が 66,350
    /// （検索なしの同型は 12〜141）。既定 OFF。
    #[serde(default)]
    pub meta_web_search: bool,
    /// Perplexity の web 検索（Spec 45）。**`provider == perplexity_responses` の
    /// ときだけ効く**（判定は [`ModelTemplate::perplexity_web_search_active`]）。
    ///
    /// 相乗り構成（`open_ai_responses` + api.perplexity.ai）では
    /// `openai_web_search` が同じツールを送っていた。**provider を切り替えても
    /// フラグは自動で写さない** — 切り替えただけで検索の課金面が開く経路を
    /// 作らない（Spec 45 D3。サイレント喪失はダイアログの注意文で受ける）。
    #[serde(default)]
    pub perplexity_web_search: bool,
    /// Perplexity の金融検索（Spec 45）。1 回 $0.005 の呼び出し課金つき。
    ///
    /// **ON のとき encode が `max_steps: 5` を対で送る**（Spec 45 D4）。
    /// 送らないと skill 族の finance は `skill_loaded` だけ返して
    /// **200 のまま黙って空振りする**（実測 2026-08-27）。
    #[serde(default)]
    pub perplexity_finance_search: bool,
    /// Perplexity の人物検索（Spec 45）。1 回 $0.005 の呼び出し課金つき。
    ///
    /// 課金・回数の detail 鍵は **`search_people`** で tool 型と揃っていない
    /// （実測 2026-08-27。計器は鍵名を固定せず生で列挙する — Spec 45 D6）。
    #[serde(default)]
    pub perplexity_people_search: bool,
    /// Perplexity の URL 取得（Spec 45）。1 回 $0.0005 の呼び出し課金つき。
    #[serde(default)]
    pub perplexity_fetch_url: bool,
    /// Gemini の URL context（Spec 48 D3）。依頼文に書かれた URL を Google 側が
    /// 取得して答えに使う。**取得本文は入力単価で課金される**（実測 1 ページ 8,999
    /// トークン。`toolUsePromptTokenCount` を `prompt` へ畳んで数える — Spec 48 D4）。
    ///
    /// **[`crate::llm::Provider::Gemini`] を明示したテンプレートでのみ効く。**
    /// 判定はフラグ単独ではなく [`ModelTemplate::gemini_url_context_active`] を使うこと。
    /// モデル名の門は無い（`gemini-2.5-flash-lite` でも 200 — Spec 48 P0 (e)）。
    #[serde(default)]
    pub gemini_url_context: bool,
    /// Anthropic の web 検索（Spec 71）。サーバー側ツール `web_search_20250305` を
    /// tools の末尾に付ける。**検索料（1,000 検索 $10）は予算の外**で、検索結果は
    /// 入力トークンに入る（1 検索 約 1 万トークン — Spec 71 P0 (a)）。
    ///
    /// **[`crate::llm::Provider::Anthropic`] のテンプレートでのみ効く。**
    /// 判定はフラグ単独ではなく [`ModelTemplate::anthropic_web_search_active`] を使うこと。
    /// モデル名の門は無い（opus-5-5 / sonnet-5-5 / fable-5-1 とも 200 — Spec 71 P0 (b)）。
    #[serde(default)]
    pub anthropic_web_search: bool,
    /// 1 リクエストのタイムアウト秒数。
    #[serde(default = "default_timeout_secs")]
    pub request_timeout_secs: u32,
    /// 最大試行回数（初回を含む）。
    #[serde(default = "default_max_retries")]
    pub max_retries: u32,
    /// 100 万トークンあたりの入力単価（USD）。**未設定は 0 ではなく「無い」**（Spec 41）。
    ///
    /// **単価は 5 欄 + 日付。3 欄（入力 / 出力 / キャッシュ）では足りない** —
    /// Spec 40 P2 の実測で「未キャッシュ」の実体はほぼ全部がキャッシュ書き込みで、
    /// 3 欄で計算すると**同じログから 1.52 倍ずれる**。
    ///
    /// **`input` と `output` が両方揃って初めて「単価登録済み」**（`pricing::resolve`）。
    /// 片方で他方を埋めない — 出力を入力単価で埋めると桁が 5 倍違う嘘になる。
    #[serde(default)]
    pub input_per_mtok: Option<f64>,
    /// 出力単価。
    #[serde(default)]
    pub output_per_mtok: Option<f64>,
    /// キャッシュ読みの単価。**未設定なら入力単価へ落ちる**（無視しない）。
    #[serde(default)]
    pub cache_read_per_mtok: Option<f64>,
    /// キャッシュ書き込みの単価。**未設定なら入力単価へ落ちる。**
    ///
    /// **この欄が本 Spec の主題**。Anthropic は入力の 1.25×（5 分）/ 2.0×（1 時間）、
    /// OpenAI は 1.25×。Gemini / xAI は書き込みの概念が無いので空が正しい。
    #[serde(default)]
    pub cache_write_per_mtok: Option<f64>,
    /// うち 1 時間 TTL の単価。**Anthropic のみ。未設定なら書き込み単価へ落ちる。**
    #[serde(default)]
    pub cache_write_1h_per_mtok: Option<f64>,
    /// **この単価が正しいと信じられる時点**（`YYYY-MM-DD` など）。
    ///
    /// 取得なら表の日付、手入力ならその日。**「取得した日」と「表の日付」を
    /// 2 欄に分けない** — 画面にどちらを出すかが新しい未決になり、差が意味を
    /// 持つのは静的ファイルが現実に対して古いときだけで、**それはこちらから
    /// 観測できない**。
    ///
    /// **古さはこの欄からの経過日数だけで判定する。** リモートと比較しない —
    /// 比較するために外へ出る経路が、凍結した自動取得の抜け道になる
    /// （`data_contract` の `pricing_fetch_freeze`）。
    #[serde(default)]
    pub pricing_as_of: Option<String>,
    /// **廃止した欄 `apiKeyEnv`**。読んで捨て、書き出さない（[`discard_retired`]）。
    ///
    /// `failures.md` #1 — 環境変数名を入れるはずの欄に**実キーが平文で入った**。
    /// 未知の欄として持つと、旧い `world.json` の秘密が保存のたびに書き戻され続ける。
    #[serde(
        rename = "apiKeyEnv",
        default,
        skip_serializing,
        deserialize_with = "discard_retired"
    )]
    pub retired_api_key_env: (),
    /// この端末へ取ったローカルのモデル（Spec 86）。`Some` のとき、保存した `base_url` と `credential` は使わず、
    /// 呼び出しの直前にホストが起こしたサーバーの URL と鍵を差し込む（[`crate::llm::local`]）。
    ///
    /// **`None` のときは書き出さない** — ローカルを使わない村の `world.json` をバイト等価に保つ（Goal 4）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_model: Option<LocalModelRef>,
    /// この版が知らない欄（[`UnknownFields`]）。#112 で実際に消えたのはここ
    /// （単価 5 欄と `pricingAsOf` を知らない世代が書き戻した）。
    #[serde(flatten)]
    pub unknown: UnknownFields,
}

/// `use_tools` の serde 既定値。
fn default_true() -> bool {
    true
}

/// `request_timeout_secs` の serde 既定値（2026-11-21 に 120 から上げた）。
///
/// 思考と検索をサーバー側で済ませてから返すモデルは、1 回の呼び出しが 2 分を超えることがある
/// （`gemini-4-hydrogen` は 120 秒を 3 回続けて超えてターンが止まったことがあり、返ってきた呼び出しでも
/// 上位 10% が 74 秒かかっていた）。代償は、応答しない接続先でエラーが出るまでが最長
/// 「この値 × 試行回数」に伸びること — 「■ 停止」も飛行中の呼び出しは切らない（Spec 52 D4）。
fn default_timeout_secs() -> u32 {
    300
}

/// `max_retries` の serde 既定値。
fn default_max_retries() -> u32 {
    3
}

/// **この版が知らない JSON の欄**。`world.json` に住む構造体が `#[serde(flatten)]` で
/// 1 つずつ持ち、読んだ未知の欄を**書き戻しでそのまま出す**（`failures.md` #112）。
///
/// # なぜ要るか
///
/// 同じ端末に配布物の複数世代（MSI / NSIS / 手元のビルド）が並び、**1 つの `world.json` を
/// 共有する**。`#[serde(default)]` は「欠けても読める」だけで「書き戻しで消さない」は
/// 保証しないので、旧い版で村を開いて何か保存した時点で、新しい版の欄（単価・グループ）が
/// 黙って消えていた。
///
/// # 引き継ぎの規則
///
/// **既存を差し替える入口（`update_agent` / `upsert_template` / `upsert_role` /
/// `upsert_group`）は、既存の側の値をこの欄へ移す。** 画面は自分の版が知っている欄だけで
/// 組み直して送る（`snapshotToSpec` など）ので、送られた値のまま差し替えると
/// 読みで残しても最初の保存操作で消える。同じ版の画面が未知の欄を持つことは無いので、
/// 既存の側が常に正しい。
///
/// **`types.ts` には写さない。** ワイヤの鍵集合は空のとき 1 つも増えない
/// （`ipc_contract.rs` の凍結はそのまま通る）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UnknownFields(serde_json::Map<String, serde_json::Value>);

impl UnknownFields {
    /// 未知の欄が 1 つも無いか。
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// **この版が廃止した欄**を読んで捨てる（`#[serde(deserialize_with)]` 用）。
///
/// 未知の欄を保持する機構（[`UnknownFields`]）は「新しい版の欄」を守るためのもので、
/// **自分が捨てた欄を蘇らせてはいけない**。廃止した欄は名前を型に残し
/// （`retired_*: ()`・`skip_serializing`）、読みでここを通して捨てる。
/// **欄を撤去したら、消すのではなくこの形へ置き換える** — 消すと次の読みで
/// 未知の欄として拾われ、書き戻され続ける。
fn discard_retired<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<(), D::Error> {
    serde::de::IgnoredAny::deserialize(deserializer).map(|_| ())
}

impl ModelTemplate {
    /// ローカルのモデルを指すテンプレートの 3 欄を固定する（`local_llm_contract` 2）。指していなければ何もしない。
    ///
    /// 接続先は [`LOCAL_MODEL_BASE_URL`]（必ず失敗する値）・プロトコルは OpenAI 互換・認証は不要。**保存の入口
    /// （`World::upsert_template`）が通す** — 画面の下書きに任せると、別の値のまま保存する経路が 1 つ生えただけで
    /// 契約が破れる。
    pub fn pin_local_model(&mut self) {
        if self.local_model.is_none() {
            return;
        }
        self.base_url = LOCAL_MODEL_BASE_URL.to_owned();
        self.provider = Some(crate::llm::Provider::OpenAiCompat);
        self.credential = CredentialSource::NotRequired;
    }

    /// 実際に使われるワイヤプロトコル。`provider` が未指定なら `base_url` から判定する。
    pub fn effective_provider(&self) -> crate::llm::Provider {
        self.provider
            .unwrap_or_else(|| crate::llm::Provider::detect(&self.base_url))
    }

    /// 固有スキル（検索・pro モード・URL 取得など）を**すべて外した**複製（Spec 63 D2）。
    ///
    /// AI 下書き補助の生成役は調べものをしない（文脈はコアが渡す）。付けたまま呼ぶと
    /// ツールの定義と pro モードの固定費を払う — P0 実測で gpt-6-sol は外すだけで
    /// 入力が 11,854 → 170 トークン。**`id` は変えない**（資格情報はテンプレート ID で引く）
    /// ので、この複製をバックエンドのキャッシュへ入れてはいけない。
    ///
    /// 固有スキルを足したらここにも 1 行要る。**漏れはテストが留める**
    /// （直列化した `bool` の欄が `useTools` 以外すべて偽であること）。
    #[must_use]
    pub fn without_provider_skills(&self) -> Self {
        Self {
            google_search: false,
            xai_web_search: false,
            xai_x_search: false,
            openai_web_search: false,
            openai_reasoning_pro: false,
            meta_web_search: false,
            perplexity_web_search: false,
            perplexity_finance_search: false,
            perplexity_people_search: false,
            perplexity_fetch_url: false,
            gemini_url_context: false,
            anthropic_web_search: false,
            ..self.clone()
        }
    }

    /// Google 検索による接地が**実際に起きる**か。
    ///
    /// `google_search` が真でも、ワイヤが Gemini ネイティブでなければ接地は起きない
    /// （OpenAI 互換の口は `google_search` を 400 で拒否する）。UI はこの組み合わせを
    /// 作らせないが、`world.json` を直接編集すれば作れてしまう。
    ///
    /// **フラグではなくこの関数を判定に使うこと。** フラグだけを見てシステムプロンプトに
    /// 「検索で裏を取れます」と書くと、検索できないモデルにできると教えることになる。
    /// 接地の告知は「持っていない情報を埋める」ための節なので、そこで嘘をつくと
    /// 処方そのものが毒になる。
    pub fn grounding_active(&self) -> bool {
        self.google_search && self.effective_provider() == crate::llm::Provider::Gemini
    }

    /// Grok の Live Search（web 検索）が**実際に効く**か（Spec 31 D4）。
    ///
    /// [`ModelTemplate::grounding_active`] と同型の AND 述語。フラグ単独を
    /// 判定に使わない — 互換経路のまま真になっている設定は `world.json` の
    /// 直接編集で作れてしまい、フラグだけを見ると検索できないモデルに
    /// 「検索できます」と教えることになる。
    pub fn xai_web_search_active(&self) -> bool {
        self.xai_web_search && self.effective_provider() == crate::llm::Provider::XaiResponses
    }

    /// Grok の Live Search（X 検索）が**実際に効く**か（Spec 31 D4）。
    pub fn xai_x_search_active(&self) -> bool {
        self.xai_x_search && self.effective_provider() == crate::llm::Provider::XaiResponses
    }

    /// OpenAI の web 検索が**実際に効く**か（Spec 34 D5）。
    ///
    /// [`ModelTemplate::grounding_active`] と同型の AND 述語。
    pub fn openai_web_search_active(&self) -> bool {
        self.openai_web_search && self.effective_provider() == crate::llm::Provider::OpenAiResponses
    }

    /// Meta の web 検索が**実際に効く**か（Spec 37 D3）。
    ///
    /// [`ModelTemplate::grounding_active`] と同型の AND 述語。フラグ単独を
    /// 判定に使わない — 互換経路のまま真になっている設定は `world.json` の
    /// 直接編集で作れてしまい、フラグだけを見ると検索できないモデルに
    /// 「検索できます」と教えることになる。
    pub fn meta_web_search_active(&self) -> bool {
        self.meta_web_search && self.effective_provider() == crate::llm::Provider::MetaResponses
    }

    /// Perplexity の web 検索が**実際に効く**か（Spec 45 D3）。
    ///
    /// 他の `*_active` と同型の AND 述語。フラグ単独を判定に使わない。
    pub fn perplexity_web_search_active(&self) -> bool {
        self.perplexity_web_search
            && self.effective_provider() == crate::llm::Provider::PerplexityResponses
    }

    /// Perplexity の金融検索が**実際に効く**か（Spec 45 D3）。
    pub fn perplexity_finance_search_active(&self) -> bool {
        self.perplexity_finance_search
            && self.effective_provider() == crate::llm::Provider::PerplexityResponses
    }

    /// Perplexity の人物検索が**実際に効く**か（Spec 45 D3）。
    pub fn perplexity_people_search_active(&self) -> bool {
        self.perplexity_people_search
            && self.effective_provider() == crate::llm::Provider::PerplexityResponses
    }

    /// Perplexity の URL 取得が**実際に効く**か（Spec 45 D3）。
    pub fn perplexity_fetch_url_active(&self) -> bool {
        self.perplexity_fetch_url
            && self.effective_provider() == crate::llm::Provider::PerplexityResponses
    }

    /// Gemini の URL context が**実際に効く**か（Spec 48 D3）。
    ///
    /// [`ModelTemplate::grounding_active`] と同型の AND 述語。互換の口は組み込み
    /// ツールを 400 で拒むので、フラグ単独を判定に使わない。
    pub fn gemini_url_context_active(&self) -> bool {
        self.gemini_url_context && self.effective_provider() == crate::llm::Provider::Gemini
    }

    /// Anthropic の web 検索が**実際に効く**か（Spec 71 D2）。
    ///
    /// [`ModelTemplate::grounding_active`] と同型の AND 述語。フラグ単独を判定に使わない。
    pub fn anthropic_web_search_active(&self) -> bool {
        self.anthropic_web_search && self.effective_provider() == crate::llm::Provider::Anthropic
    }

    /// Pro 推論モードが**実際に効く**か（Spec 34 D4）。
    pub fn openai_reasoning_pro_active(&self) -> bool {
        self.openai_reasoning_pro
            && self.effective_provider() == crate::llm::Provider::OpenAiResponses
    }

    /// 汎用的な既定値でテンプレートを作る。
    pub fn new(
        id: impl Into<ModelTemplateId>,
        name: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            base_url: "https://api.openai.com/v1".to_owned(),
            model: model.into(),
            context_length: 128_000,
            temperature: None,
            max_output_tokens: 32_000,
            credential: CredentialSource::Unset,
            provider: None,
            use_tools: true,
            effort: None,
            google_search: false,
            xai_web_search: false,
            xai_x_search: false,
            openai_web_search: false,
            openai_reasoning_pro: false,
            meta_web_search: false,
            perplexity_web_search: false,
            perplexity_finance_search: false,
            perplexity_people_search: false,
            perplexity_fetch_url: false,
            gemini_url_context: false,
            anthropic_web_search: false,
            request_timeout_secs: default_timeout_secs(),
            max_retries: default_max_retries(),
            // 単価は既定を持たない（Spec 41）。**0 ではなく未設定**で始まり、
            // 取得か手入力で初めて埋まる。
            input_per_mtok: None,
            output_per_mtok: None,
            cache_read_per_mtok: None,
            cache_write_per_mtok: None,
            cache_write_1h_per_mtok: None,
            pricing_as_of: None,
            retired_api_key_env: (),
            local_model: None,
            unknown: UnknownFields::default(),
        }
    }
}

/// 発話の送り手・受け手。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Endpoint {
    /// 人間のオペレーター。
    User,
    /// オーケストレーター自身（システム通知）。
    System,
    /// 登録済みエージェント。
    Agent {
        /// 対象エージェント ID。
        id: AgentId,
    },
    /// 外部の MCP クライアント（Spec 25）。
    ///
    /// **`User` に畳まない。** 封筒 `【送り手: X】` はモデルが読む入力の一部で、
    /// 送り手が誰かによって答え方が変わることを期待して置いてある機構
    /// （Spec 06 / Spec 19）。外の LLM を利用者に見せかけると、その機構を
    /// 自分で無効化することになる — 外の LLM は噛み砕いた説明も聞き返しも
    /// 要らず、構造化した答えを受け取れる。
    External {
        /// 呼び出し側の自己申告（MCP の `clientInfo.name`）。
        ///
        /// **トークンを持つ任意のローカルプロセスが名乗れる**ので、ここは
        /// 攻撃者が書ける文字列がプロンプトへ入る唯一の経路になる。
        /// 入るのは [`crate::world::normalize_client_name`] を通した値だけ
        /// （`mcp_server_contract` 凍結 6）。
        client: String,
    },
}

impl Endpoint {
    /// エージェントを指す場合、その ID を返す。
    ///
    /// **`_ => None` はワイルドカードなので、variant を足してもコンパイラは
    /// ここを指さない**（`mcp_server_contract` 凍結 10）。`External` が
    /// `None` になるのは正しい — 外部クライアントはエージェントではない。
    pub fn agent_id(&self) -> Option<&AgentId> {
        match self {
            Self::Agent { id } => Some(id),
            _ => None,
        }
    }
}

/// エージェント間・ユーザー間でやり取りされる 1 発話。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentMessage {
    /// 発話の一意 ID（UUID v4）。
    pub id: String,
    /// 送り手。
    pub from: Endpoint,
    /// 受け手。
    pub to: Endpoint,
    /// 本文。
    pub content: String,
    /// この発話の生成に要したトークン数（prompt + completion）。
    pub tokens: u32,
    /// UNIX エポックからのミリ秒。
    pub ts_ms: u64,
    /// ユーザー入力を起点とした転送回数。無限往復を止めるための燃料。
    pub hop: u8,
    /// 同報の全宛先（受信者自身を含む）。単独宛では空。
    ///
    /// 同報であることが受信者に見えないと、各エージェントは「自分しか
    /// 聞いていない」と判断して接続先へ律儀に転送し、反響が起きる。
    /// この情報は**宛先本人の封筒にだけ**載る — 宛先外へは配送自体が
    /// 行われないので、発話の存在ごと見えない。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub co_recipients: Vec<AgentId>,
    /// この発話を作る過程でプロバイダが代行した接地の来歴（Spec 05 P4）。
    ///
    /// **表示層専用。読むのは人間だけで、モデルへは戻さない。**
    /// プロンプトを組む経路（`compose_room_log` / `push_exchange`）は
    /// `content` しか見ないので、ここへ足しても発話の中身は変わらない。
    /// 戻さない理由は時系列 — 接地はそのターンの中で起き、参照元は答えと
    /// 同時に返る。次ターンのプロンプトへ入れれば、それは前の話題の出典であり、
    /// モデルが今引用したい相手ではない（Spec 05 Notes 9）。
    #[serde(default, skip_serializing_if = "crate::llm::Grounding::is_empty")]
    pub grounding: crate::llm::Grounding,
    /// この発話を作る過程でモデルが返した**思考の要約**（Spec 33）。
    ///
    /// **表示層専用。読むのは人間だけで、モデルへは戻さない** — `grounding` と
    /// 同じ棚だが、**理由は違う**。接地は「前の話題の出典を今の引用相手として
    /// 渡さない」という時系列の話（Spec 05 Notes 9）で、こちらは**コスト** —
    /// 履歴（`AgentRecord.history` / `Record::Exchange`）へ入れると滑る窓
    /// 8 往復で最大 8 回再送され、実測 3,475 字が固定費になる。
    ///
    /// **積めないことは型で閉じている**（`reasoning_summary` 契約の凍結 1）—
    /// 履歴に載るのは `ChatMessage` で、あちらにこの欄は無い。
    ///
    /// **空文字は入らない**（0 字は「要約が無い」であって表示するものが無い）。
    /// 1 応答に複数の要約が入りうるので列。**内容は英語**（3 社とも実測）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasoning_summary: Vec<String>,
    /// この発話に添付された画像の**参照**（Spec 23 / `attachment_contract`）。
    ///
    /// 実体は `{workspace}/attachments/{id}.webp`。base64 をここへ積まないので、
    /// 会話ログにも redb にも画像データは入らない。**プロンプトへ展開されるのは
    /// この発話が宛先へ届くターンの 1 回だけ**（D1）— 履歴
    /// （`AgentRecord.history` / `Record::Exchange`）はこの欄を読まない。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<crate::attachment::Attachment>,
    /// 利用者が `@@` で選んで添えた、過去の発話の**写し**（Spec 58 /
    /// `quote_reference_contract`）。**利用者発の発話にだけ付く。**
    ///
    /// 他の表示層専用の欄（`grounding` / `reasoning_summary`）と違い、
    /// **これはモデルへ渡る** — `attribute_sender` が本文の後ろへ展開し、その
    /// 文字列がそのまま履歴へ積まれる（添付と逆で 1 ターン限りではない）。
    /// 広場ログの抜粋と `room_log` は `content` しか読まない。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quotes: Vec<QuotedMessage>,
    /// 利用者が入力欄の `/名前` で呼んだスキルの**写し**（Spec 83・`skills_contract` 9〜10）。
    /// **利用者発の発話にだけ付く。** `quotes` と同じく**モデルへ渡る** — `attribute_sender` が本文の
    /// 後ろへ展開し、その文字列が履歴へ積まれる（滑る窓で落ちるまで残る）。広場ログと `room_log` は
    /// `content` しか読まない。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<InvokedSkill>,
}

/// `/名前` で呼んだスキルの写し（Spec 83）。**写しを持つ** — 配送は受信箱で待ちうるので、ターンが
/// 始まる時点でスキルが書き換わっていても、送ったときの本文で動く。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InvokedSkill {
    /// スキルの名前。
    pub name: String,
    /// 本文（前付けを除き、`$ARGUMENTS` を差し込んだもの）。
    pub text: String,
}

/// 会話の参照の写し 1 件（Spec 58 / `quote_reference_contract` 凍結 3）。
///
/// **ID だけでなく写しを持つ** — 配送は受信箱で待ちうるので、ターンが始まる
/// 時点で原本がリングから押し出されていることがある。発話は不変なので、
/// 写しと原本が食い違う経路は無い。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotedMessage {
    /// 原本の発話 ID。
    pub message_id: String,
    /// 原本の送り手。常にサーヴァント（凍結 2 の (b)）。
    pub from: Endpoint,
    /// 原本の宛先。
    pub to: Endpoint,
    /// 原本の時刻。画面のチップ用で、**プロンプトには入れない**（地方時を
    /// 入れると出力がホストのタイムゾーンに依存する）。
    pub ts_ms: u64,
    /// 切り詰め後の写し（先頭 [`crate::quote::MAX_QUOTE_CHARS`] 字）。
    pub text: String,
    /// 原本の字数（`chars`）。切り詰め後の字数ではない。
    pub total_chars: u32,
    /// `total_chars` が上限を超えていたか。
    pub truncated: bool,
}

impl AgentMessage {
    /// 発話を新規生成する。ID と時刻は自動採番される。
    pub fn new(from: Endpoint, to: Endpoint, content: impl Into<String>, hop: u8) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            from,
            to,
            content: content.into(),
            tokens: 0,
            ts_ms: now_ms(),
            hop,
            co_recipients: Vec::new(),
            grounding: crate::llm::Grounding::default(),
            reasoning_summary: Vec::new(),
            attachments: Vec::new(),
            quotes: Vec::new(),
            skill: None,
        }
    }
}

/// 入力欄のパス補完に渡す、作業フォルダのファイル一覧（Spec 24）。
///
/// **読み取り専用の投影**で、ドメインの名詞ではない。`@` を打った瞬間に
/// 1 回だけ取り、補完が開いている間は取り直さない（Spec 24 D6）。
///
/// **種別（`kind`）はここに持たせない。** 将来サーヴァントの `@` 言及を足すとき、
/// その候補は `AgentSnapshot` から**フロントのローカル状態だけで**組める
/// （IPC が要らない）。ここへ `kind` を置くと `"file"` 以外が永久に入らない
/// 空の欄になる — **候補の合流はフロントで起きるので、種別もフロントが持つ**
/// （Spec 24 D2）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkDirListing {
    /// 作業フォルダ起点の相対パス。区切りは `/`、**ソート済み**。
    pub paths: Vec<String>,
    /// 走査が上限で打ち切られたか。
    ///
    /// **真なら画面に出す**（Spec 24 D4）。候補に出ないファイルがあるのに
    /// 黙っていると「打っても出ないから無い」と読まれる —
    /// この村が `grep` / 広場ログ / `sd` で 3 回間違えて直している形。
    pub truncated: bool,
}

/// UI へ渡すエージェントの現在像。仕様と実行時統計を 1 枚に畳んだ読み取り専用ビュー。
///
/// 形は要件の入力例（`id` / `name` / `model` / `status` / `uptime_secs` /
/// `total_tokens` / `rag_sources` / `connected_agents`）に一致させてある。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSnapshot {
    /// 一意識別子。
    pub id: AgentId,
    /// 表示名。
    pub name: String,
    /// 解決済みのモデル名。テンプレートが失われている場合は `"<unknown>"`。
    pub model: String,
    /// 参照元のモデルテンプレート ID。
    pub model_template_id: ModelTemplateId,
    /// ライフサイクル状態。
    pub status: AgentStatus,
    /// いまの稼働の秒数。停止で 0 に戻る。
    pub uptime_secs: u64,
    /// いまの稼働で使ったトークン数。停止で 0 に戻る（下の 2 欄も同じ）。
    pub total_tokens: u64,
    /// うち入力トークン数。キャッシュ率の分母（出力はキャッシュできない）。
    pub prompt_tokens: u64,
    /// うちプロンプトキャッシュから読まれた入力トークン数。
    ///
    /// 合計だけではキャッシュの効き具合が見えない（無キャッシュでも同じ数字）。
    /// 画面では割合として出す。
    pub cached_tokens: u64,
    /// **直近の LLM 呼び出し 1 回ぶん**の入力トークン（Spec 49）。累計ではない。
    /// 会話ペインの輪の分子で、分母はテンプレートの `contextLength`。
    /// `None` = まだ 1 度も呼び出していない（輪を出さない）。
    pub last_prompt_tokens: Option<u64>,
    /// 見出し索引を張るフォルダ（Spec 18）。設定ダイアログが投影から
    /// `AgentSpec` を組み直して保存するので、投影に無い欄は保存のたびに消える。
    pub rag_sources: Vec<String>,
    /// 発話を届けられる相手。
    pub connected_agents: Vec<AgentId>,
    /// 左ペインでの表示順。
    pub order: u32,
    /// 同梱ツール（grep / diff）の作業フォルダ。未設定なら `None`。
    pub work_dir: Option<String>,
    /// ツール実行回数の個別上限。`None` なら既定値。
    pub max_tool_iterations: Option<u8>,
    /// 提示する同梱ツール名。`None` なら既定（全提示）。
    pub enabled_tools: Option<Vec<String>>,
    /// 広場ログを受け取るか。
    pub hears_room_log: bool,
    /// 転送（`transfer_to_*`）を提示するか。**偽でも委譲は残る。**（`plan` は `allow_plan`）
    ///
    /// **投影にも要る** — 設定ダイアログは投影から `AgentSpec` を組み直して
    /// 保存するので、ここに無い欄は**保存のたびに既定へ戻る**（Spec 14 P1）。
    pub allow_handoff: bool,
    /// 手分け（`plan`）を提示するか（Spec 81）。**投影にも要る**（同上）。
    pub allow_plan: bool,
    /// 黒板ツールを提示するか（Spec 55）。**投影にも要る**（同上）。
    pub uses_blackboard: bool,
    /// 目標の提案を提示するか（Spec 93）。**投影にも要る**（無いと保存のたびに偽へ戻る）。
    pub allow_goal_suggestions: bool,
    /// plan の編集窓（計画の確認・Spec 43）。**投影にも要る**（同上）。
    pub plan_review: bool,
    /// 一括起動（▶）の対象か。稼働状態とは別（`status` がそちら）。
    pub batch_start: bool,
    /// 使うスキルの名前の列（Spec 83）。**投影にも要る**（設定ダイアログが組み直して保存するため）。
    pub skills: Vec<String>,
    /// どの役職を雛形にして作られたか（Spec 14）。`None` = 役職なし。
    ///
    /// **投影にも載せる理由が 2 つある。**
    ///
    /// 1. **バッジはカードに出る**（S2）。カードが描くのはこの投影なので、
    ///    ここに無いと画面に出しようがない
    /// 2. **無いと保存のたびに消える。** 設定ダイアログと一括起動トグルは
    ///    投影から `AgentSpec` を組み直して `update_agent` へ渡す作りで、
    ///    投影に無い欄は往復のたびに既定値へ落ちる。P1 の型検査がこの経路を
    ///    3 箇所で捕まえた（`AgentSpec` にだけ足して投影に足さないと、
    ///    **設定を保存した瞬間に役職が外れる**）
    pub role_id: Option<AgentRoleId>,
    /// 所属（Spec 51）。**投影にも要る** — `role_id` と同じ理由（設定ダイアログは
    /// 投影から spec を組み直して保存する）。
    pub group_id: Option<AgentGroupId>,
    /// 直近の失敗（あれば）。`status == Failed` の理由表示に使う。
    pub last_error: Option<crate::error::ErrorPayload>,
}

/// エージェントごとの設定ファイル種別。
///
/// GUI からは列挙値のみを受け取り、実ファイル名の解決はコア層が行う。
/// 任意のファイル名を IPC で受け取らないことで、書き込み先を閉じた集合に保つ。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigFileKind {
    /// 個体の人格（Spec 83）。毎ターン全文がシステムプロンプトの安定部に入る。
    ///
    /// Spec 83 以前は `SKILL.md`（`skill`）と `Construct.md`（`construct`）の 2 枚だった。
    /// どちらも毎ターン全文が入る常時ファイルで、書き分けが曖昧だった（実際の村では
    /// SKILL.md に役割・人格、Construct.md に運用の規則）。旧 2 枚は起動時に 1 回だけ
    /// `Soul.md` へ連結される（[`crate::config_store::ConfigStore::migrate_soul`]）。
    /// スキル（Agent Skills）は個体のフォルダではなく村の `skills/` に置く。
    Soul,
    /// 長期記憶。
    Memory,
    /// エージェント別の MCP サーバー宣言（Spec 02）。
    ///
    /// `soul` / `memory` と違い自由テキストではない — 書き込み時に JSON パース検証が
    /// あり、失敗すると保存拒否（mcp_contract の失敗二分類 (1)）。
    /// プロンプト素材ではないため `compose_system_prompt` には入らない。
    Mcp,
    /// エージェント別のコマンド許容規則（Spec 15 rev4）。
    ///
    /// `mcp` と同じく JSON で、書き込み時にパース検証がある。
    /// **`mcp` と違い、人と機械の両方が書く唯一の設定ファイル** —
    /// エージェントが `pending` を足すので、書き込みは全文上書きにせず
    /// `pending` だけを差分適用する（`command_tool_contract`）。
    ///
    /// **ファイル名は `run.json`** — 設定する対象（`run` ツール）の名前をそのまま
    /// 採る（`mcp.json` と同じ規則）。旧名 `shell.json` は 2026-08-05 に改名した。
    /// 実行はシェルを介さず `command` + `args` 配列のままなので、`shell` を
    /// 名乗ると**弁解の doc コメントが要る名前**になっていた。
    Run,
}

impl ConfigFileKind {
    /// 実ファイル名を返す。
    pub fn file_name(self) -> &'static str {
        match self {
            Self::Soul => "Soul.md",
            Self::Memory => "Memory.md",
            Self::Mcp => "mcp.json",
            Self::Run => "run.json",
        }
    }

    /// 全種別。**ファイル名の一覧をテストで固定するために使う** —
    /// GUI のタブは TypeScript 側の `CONFIG_FILE_LABELS` が生やしている。
    ///
    /// 種別を足したらここの長さも直すこと。**`[Self; N]` の `N` は、足した
    /// バリアント名で grep しても引っかからない**（Spec 15 で `Run` を足した
    /// とき、ここが 4 のまま取り残された）。
    pub fn all() -> [Self; 4] {
        [Self::Soul, Self::Memory, Self::Mcp, Self::Run]
    }
}

/// トポロジーの 1 本の有向辺。Vue Flow のエッジに 1 対 1 対応する。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopologyEdge {
    /// 発話元。
    pub source: AgentId,
    /// 発話先。
    pub target: AgentId,
}

/// 現在時刻を UNIX エポックからのミリ秒で返す。
///
/// システム時計が 1970 年より前を指す異常系では 0 を返し、パニックを避ける。
pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_id_is_transparent_on_the_wire() {
        let id = AgentId::from("agent_01");
        assert_eq!(serde_json::to_string(&id).unwrap(), r#""agent_01""#);
    }

    #[test]
    fn status_serializes_as_bare_snake_case_string() {
        assert_eq!(
            serde_json::to_string(&AgentStatus::Running).unwrap(),
            r#""running""#
        );
    }

    #[test]
    fn identifier_guard_rejects_path_traversal() {
        assert!(is_safe_identifier("agent_01"));
        assert!(is_safe_identifier("planner-01"));
        assert!(!is_safe_identifier("../etc"));
        assert!(!is_safe_identifier("agents/01"));
        assert!(!is_safe_identifier(""));
        assert!(!is_safe_identifier(&"a".repeat(MAX_IDENT_LEN + 1)));
    }

    #[test]
    fn template_has_no_field_that_can_hold_a_secret() {
        // 秘密が入りうる場所を型から消したことを、直列化結果で固定する。
        // 平文の設定ファイルに秘密が現れる経路は「置ける場所があること」から始まる。
        let json = serde_json::to_value(ModelTemplate::new("tpl", "既定", "gpt-4o")).unwrap();
        let object = json.as_object().unwrap();

        assert!(!object.contains_key("apiKey"));
        assert!(!object.contains_key("apiKeyEnv"));
        assert_eq!(object["credential"], "unset");
    }

    #[test]
    fn old_templates_with_api_key_env_still_load() {
        // 旧版のファイルを開けなくしない。未知フィールドは無視し、
        // credential は既定（認証不要）へ落ちる。
        let legacy = r#"{
            "id": "tpl", "name": "旧設定",
            "baseUrl": "https://api.anthropic.com/v1",
            "model": "claude-sonnet-5", "contextLength": 128000,
            "temperature": null, "maxOutputTokens": 4096,
            "apiKeyEnv": "ANTHROPIC_API_KEY",
            "provider": "anthropic", "useTools": true, "effort": null,
            "requestTimeoutSecs": 120, "maxRetries": 3
        }"#;

        let template: ModelTemplate = serde_json::from_str(legacy).expect("旧形式も開けること");
        assert_eq!(template.credential, CredentialSource::Unset);
        assert_eq!(template.model, "claude-sonnet-5");
    }

    #[test]
    fn endpoint_is_a_tagged_union_for_typescript() {
        let ep = Endpoint::Agent {
            id: AgentId::from("agent_02"),
        };
        assert_eq!(
            serde_json::to_value(&ep).unwrap(),
            serde_json::json!({ "kind": "agent", "id": "agent_02" })
        );
    }

    /// 接地は「フラグが真」ではなく「実際に Gemini へ出る」ときだけ有効なこと。
    ///
    /// UI はこの組み合わせを作らせないが、world.json の直接編集では作れる。
    /// フラグだけで判定すると、検索できないモデルに「検索できます」と教える。
    #[test]
    fn grounding_is_inactive_unless_the_wire_is_actually_gemini() {
        let mut template = ModelTemplate::new("tpl", "ジェミー", "gemini-3.6-flash");
        template.base_url = "https://generativelanguage.googleapis.com/v1beta".into();
        template.google_search = true;

        // provider 未指定 = 自動判定 = OpenAI 互換。接地は起きない。
        assert_eq!(
            template.effective_provider(),
            crate::llm::Provider::OpenAiCompat
        );
        assert!(!template.grounding_active(), "互換経路ではグラウンディングしない");

        // 明示選択して初めて有効になる。
        template.provider = Some(crate::llm::Provider::Gemini);
        assert!(template.grounding_active());

        // チェックを外せば当然無効。
        template.google_search = false;
        assert!(!template.grounding_active());
    }

    /// URL context の AND 述語（Spec 48 D3）。`grounding_active` と同型。
    #[test]
    fn url_context_is_inactive_unless_the_wire_is_actually_gemini() {
        let mut template = ModelTemplate::new("tpl", "ジェミー", "gemini-3.8-flash");
        template.base_url = "https://generativelanguage.googleapis.com/v1beta".into();
        template.gemini_url_context = true;
        assert!(!template.gemini_url_context_active(), "互換経路では効かない");

        template.provider = Some(crate::llm::Provider::Gemini);
        assert!(template.gemini_url_context_active());

        template.gemini_url_context = false;
        assert!(!template.gemini_url_context_active());
    }

    /// Anthropic の web 検索の AND 述語（Spec 71 D2）。`grounding_active` と同型。
    #[test]
    fn anthropic_web_search_is_inactive_unless_the_wire_is_actually_anthropic() {
        let mut template = ModelTemplate::new("tpl", "ザリ", "claude-opus-5-5");
        template.provider = Some(crate::llm::Provider::OpenAiCompat);
        template.anthropic_web_search = true;
        assert!(!template.anthropic_web_search_active(), "互換経路では効かない");

        template.provider = Some(crate::llm::Provider::Anthropic);
        assert!(template.anthropic_web_search_active());
        assert!(
            !template.without_provider_skills().anthropic_web_search_active(),
            "接続テストと下書き補助は検索を外して撃つ（Spec 63 / 68）"
        );

        template.anthropic_web_search = false;
        assert!(!template.anthropic_web_search_active());
    }

    /// Live Search の AND 述語（Spec 31 D4）。`grounding_active` と同型で、
    /// フラグが真でも provider が互換のままなら効かない — `world.json` の
    /// 手編集で作れる「互換 + トグル真」の組を、フラグ単独で読む実装は
    /// 検索できないモデルに「検索できます」と教えることになる。
    #[test]
    fn xai_live_search_requires_both_the_toggle_and_the_wire() {
        let mut template = ModelTemplate::new("tpl", "イクス", "grok-4.5");
        template.base_url = "https://api.x.ai/v1".into();
        template.xai_web_search = true;
        template.xai_x_search = true;

        // provider 未指定 = 自動判定 = OpenAI 互換（api.x.ai は自動判定しない — 契約）。
        assert_eq!(
            template.effective_provider(),
            crate::llm::Provider::OpenAiCompat
        );
        assert!(!template.xai_web_search_active(), "互換経路では検索しない");
        assert!(!template.xai_x_search_active());

        // 明示選択して初めて有効になる。2 つのトグルは独立。
        template.provider = Some(crate::llm::Provider::XaiResponses);
        assert!(template.xai_web_search_active());
        assert!(template.xai_x_search_active());

        template.xai_x_search = false;
        assert!(template.xai_web_search_active(), "web は x と独立に効く");
        assert!(!template.xai_x_search_active());
    }

    /// 接地しなかった発話に来歴の欄を生やさないこと（Spec 05 Phase 4）。
    ///
    /// 全発話の 9 割以上は接地を持たない。空の欄を毎回吐くと、ログの JSON が
    /// 意味の無いキーで膨らみ、`grounding` が付いている発話を目で探せなくなる。
    #[test]
    fn a_message_without_grounding_serializes_without_the_field() {
        let message = AgentMessage::new(
            Endpoint::User,
            Endpoint::Agent {
                id: AgentId::from("agent_a"),
            },
            "こんにちは",
            0,
        );
        let json = serde_json::to_value(&message).unwrap();

        assert!(json.get("grounding").is_none(), "空の来歴は書き出さない: {json}");
    }

    /// 来歴の欄を持たない旧ログがそのまま読めること。
    #[test]
    fn a_message_recorded_before_grounding_still_loads() {
        let json = serde_json::json!({
            "id": "m1",
            "from": { "kind": "user" },
            "to": { "kind": "agent", "id": "agent_a" },
            "content": "こんにちは",
            "tokens": 0,
            "tsMs": 1_700_000_000_000u64,
            "hop": 0
        });

        let message: AgentMessage = serde_json::from_value(json).unwrap();
        assert!(message.grounding.is_empty());
    }

    /// 状態の表示語彙が UI（types.ts の STATUS_LABELS）と一致すること。
    ///
    /// 顔ぶれ（Spec 06）はこの語彙でプロンプトに載る。画面とプロンプトで
    /// 同じ相手が違う言葉で呼ばれると、利用者とエージェントの会話が噛み合わない。
    /// TS 側を変えたらこのテストも落として直すこと（二言語の契約）。
    #[test]
    fn status_labels_match_the_ui_vocabulary() {
        assert_eq!(AgentStatus::Idle.label(), "停止中");
        assert_eq!(AgentStatus::Starting.label(), "起動中");
        assert_eq!(AgentStatus::Running.label(), "稼働中");
        assert_eq!(AgentStatus::Stopping.label(), "停止処理中");
        assert_eq!(AgentStatus::Failed.label(), "失敗");
    }

    #[test]
    fn config_file_kinds_map_to_expected_names() {
        let names: Vec<_> = ConfigFileKind::all()
            .into_iter()
            .map(ConfigFileKind::file_name)
            .collect();
        assert_eq!(
            names,
            vec!["Soul.md", "Memory.md", "mcp.json", "run.json"]
        );
    }

    // ---- 役職の流し込み（Spec 14 P1） ---------------------------------------

    /// 契約の分類表（`role_contract` 凍結 2）で「入れない」とした欄。
    ///
    /// **名指しで持つ。** rev1 の査読が「線と場所が入らないこと」では対象が
    /// 曖昧でテストに落とせないと指摘した箇所で、ここが表と実装の唯一の接点。
    /// `rag_sources` は Spec 18（意味が絶対パスへ変わり、`work_dir` と同じ
    /// 「端末ごとに違う」性質になった）でこちら側へ移った。
    ///
    /// **Spec 55 P1 で数え直した（2026-09-17）。** 旧い表は 6 欄で、後から `AgentSpec` に
    /// 足された `allow_handoff` / `plan_review` / `role_id` / `group_id` を数えていなかった
    /// （検算が定数どうしの自己照合で、実際の欄数を見ていなかった）。どれも雛形が
    /// 触らない欄なのでこちら側へ載せ、検算は下でワイヤの鍵の数から取る。
    const NEVER_APPLIED: [&str; 13] = [
        "connected_agents",
        "work_dir",
        "rag_sources",
        "order",
        "batch_start",
        "hears_room_log",
        "allow_handoff",
        "allow_plan",
        "plan_review",
        "role_id",
        "group_id",
        "uses_blackboard",
        "allow_goal_suggestions",
    ];

    /// 雛形が入れる 4 欄（`role_contract` の「入れる」のうち `AgentSpec` の欄。Spec 83 で `skills`）。
    const APPLIED: [&str; 4] = ["model_template_id", "enabled_tools", "max_tool_iterations", "skills"];

    fn full_defaults() -> AgentRoleDefaults {
        AgentRoleDefaults {
            soul: "あなたは調査役です。".into(),
            model_template_id: Some("tpl".into()),
            enabled_tools: Some(vec!["grep".into()]),
            max_tool_iterations: Some(24),
            skills: Some(vec!["pdf".into()]),
            retired_rag_sources: (),
            unknown: UnknownFields::default(),
        }
    }

    /// 触ってよい 4 欄が入る。
    #[test]
    fn apply_to_fills_the_four_spec_fields() {
        let mut spec = AgentSpec::new("agent_1", "ザリ", "既定");
        let dropped = full_defaults().apply_to(&mut spec, |_| true);

        assert!(dropped.is_empty());
        assert_eq!(spec.model_template_id, "tpl".into());
        assert_eq!(spec.enabled_tools, Some(vec!["grep".to_string()]));
        assert_eq!(spec.max_tool_iterations, Some(24));
        assert_eq!(spec.skills, vec!["pdf".to_string()]);
    }

    /// **入れない 6 欄は流し込み後も既定のまま。**
    ///
    /// `connected_agents` が入ると「役職を選んだ瞬間に線が引かれる」で
    /// **線は人が引く**が崩れ、`work_dir` / `rag_sources` が入ると村を配った
    /// とき存在しないパスを指す（`role_contract` 凍結 2。後者は Spec 18 で
    /// こちら側へ移った — **決定を文章だけで残すと、次に誰かが親切心で足す**）。
    #[test]
    fn apply_to_never_touches_the_excluded_fields() {
        let baseline = AgentSpec::new("agent_1", "ザリ", "既定");
        let mut spec = baseline.clone();
        let _ = full_defaults().apply_to(&mut spec, |_| true);

        // 名指しの 1 本（線は人が引く）は文面ごと残す。
        assert_eq!(
            spec.connected_agents, baseline.connected_agents,
            "{} は雛形から入ってはいけない（線は人が引く）",
            NEVER_APPLIED[0]
        );
        // 残りは**入れる 3 欄を元へ戻して全体を比べる** — 欄を 1 つずつ並べる形は、
        // `AgentSpec` に欄が増えたとき黙って網の外へ落ちる（実際に 4 欄落ちていた）。
        spec.model_template_id = baseline.model_template_id.clone();
        spec.enabled_tools = baseline.enabled_tools.clone();
        spec.max_tool_iterations = baseline.max_tool_iterations;
        spec.skills = baseline.skills.clone();
        assert_eq!(spec, baseline, "入れる 4 欄（{APPLIED:?}）の外が動いた");
    }

    /// 分類表の数が実装と合う。**欄の数は `AgentSpec` のワイヤの鍵から取る。**
    ///
    /// rev1 は箇条書き 4 本を「4 欄」と数えて実体の 6 フィールドとズレた。その後この検算は
    /// `11 = 2 + 3 + 6` を**定数どうしで**照合していたので、`AgentSpec` に 4 欄足されても
    /// 緑のままだった（Spec 55 P1 で発見）。数え落としは要約から生まれるので、
    /// 左辺を実物から取る — 欄を足して分類を書き忘れると、ここが赤くなる。
    #[test]
    fn the_classification_table_adds_up() {
        const EXEMPT: usize = 2; // id / name
        let wire = serde_json::to_value(AgentSpec::new("agent_1", "ザリ", "既定")).unwrap();
        let fields = wire.as_object().expect("オブジェクトで出ること").len();
        assert_eq!(
            fields,
            EXEMPT + APPLIED.len() + NEVER_APPLIED.len(),
            "AgentSpec の欄を足したら、役職の分類（入れる / 入れない）も決めて表へ足す"
        );
    }

    /// 未登録のモデルテンプレートは**その欄だけ落ちる**。他は入る。
    #[test]
    fn missing_template_drops_only_that_field() {
        let mut spec = AgentSpec::new("agent_1", "ザリ", "既定");
        let dropped = full_defaults().apply_to(&mut spec, |_| false);

        assert_eq!(dropped.len(), 1);
        assert!(dropped[0].contains("tpl"), "落とした欄の名前が分かること");
        // 落ちたのはテンプレートだけ。作成そのものは通り、他の欄は入っている。
        assert_eq!(spec.model_template_id, "既定".into());
        assert_eq!(spec.enabled_tools, Some(vec!["grep".to_string()]));
    }

    /// **旧データの `defaults.ragSources` は読み飛ばして壊れない**（Spec 18 D10）。
    ///
    /// 実データには空配列しか存在しない（索引に入れる経路が無かった）ので
    /// 移行は不要だが、「欄が消えても旧 JSON が読める」ことは serde の
    /// 挙動であって契約ではない — ここで契約へ昇格させて留める。
    /// **旧い欄名を serde の alias で読むと、旧版が書き戻した形で落ちる**（Spec 83・skills_contract 3）。
    ///
    /// 旧版（`UnknownFields` を持つ v0.2.4 以降）は新しい欄 `soul` を未知の欄として保持し、自分の欄
    /// `construct` と並べて書き戻す。この形を alias で読もうとすると重複の欄として拒まれ、
    /// `world.json` ごと読めなくなる。だから役職の雛形は alias を使わず、旧い欄を別に読む。
    #[test]
    fn an_alias_rejects_the_form_an_old_version_writes_back() {
        #[derive(Debug, Deserialize)]
        struct WithAlias {
            #[serde(default, alias = "construct")]
            #[allow(dead_code)]
            soul: String,
            #[serde(flatten)]
            #[allow(dead_code)]
            unknown: UnknownFields,
        }
        let json = r#"{ "soul": "新しい本文", "construct": "旧版が書き戻した本文" }"#;
        let err = serde_json::from_str::<WithAlias>(json).expect_err("alias は 2 つの欄を同じ欄として数える");
        assert!(err.to_string().contains("duplicate field"), "{err}");
    }

    /// **役職の雛形は旧い欄 `construct` も読み、書くのは `soul` だけ**（Spec 83・skills_contract 3）。
    ///
    /// 旧版が書き戻した形（両方が並ぶ）は `soul` を採る。`soul` が空なら旧い欄を採る。
    /// 書き戻すと旧い欄は消える（旧版の読み手は `construct` を空で読む — 利用者が負う条件）。
    #[test]
    fn role_defaults_read_the_old_construct_field_and_write_only_soul() {
        let both: AgentRoleDefaults =
            serde_json::from_str(r#"{ "soul": "新しい本文", "construct": "旧版の本文" }"#).expect("両方が並んでも読める");
        let both = serde_json::to_value(&both).unwrap();
        assert_eq!(both["soul"], "新しい本文", "soul が空でなければ soul を採る");
        assert!(both.get("construct").is_none(), "旧い欄は書き戻さない: {both}");

        let old: AgentRoleDefaults =
            serde_json::from_str(r#"{ "construct": "旧版の本文", "enabledTools": ["grep"] }"#).unwrap();
        let old = serde_json::to_value(&old).unwrap();
        assert_eq!(old["soul"], "旧版の本文", "soul が無ければ旧い欄を採る");
        assert_eq!(old["enabledTools"], serde_json::json!(["grep"]));
        assert!(old.get("construct").is_none(), "{old}");

        let blank: AgentRoleDefaults =
            serde_json::from_str(r#"{ "soul": "  ", "construct": "旧版の本文" }"#).unwrap();
        assert_eq!(serde_json::to_value(&blank).unwrap()["soul"], "旧版の本文", "空白だけの soul は空として扱う");
    }

    #[test]
    fn legacy_rag_sources_in_role_defaults_are_ignored() {
        let json = r#"{ "construct": "", "ragSources": [], "enabledTools": null }"#;
        let parsed: AgentRoleDefaults = serde_json::from_str(json).expect("旧形が読めること");
        assert_eq!(parsed, AgentRoleDefaults::default());
    }

    /// **`usesBlackboard` の無い旧い `world.json` は真で読む**（Spec 55）。
    ///
    /// 偽へ落ちると、更新しただけで既存の村から黒板ツールが消える。規約を運ぶのが
    /// ツールの説明文になった後は、それは「付箋が 1 枚も書かれない村」へ戻ること。
    #[test]
    fn a_spec_without_uses_blackboard_reads_as_true() {
        let mut wire = serde_json::to_value(AgentSpec::new("agent_1", "ザリ", "既定")).unwrap();
        let removed = wire.as_object_mut().unwrap().remove("usesBlackboard");
        assert_eq!(removed, Some(serde_json::Value::Bool(true)), "既定は真で、camelCase で出る");
        let parsed: AgentSpec = serde_json::from_value(wire).expect("欄が無くても読めること");
        assert!(parsed.uses_blackboard);
    }

    /// 空の既定値は何も上書きしない（役職が意見を持たない欄はそのまま）。
    #[test]
    fn empty_defaults_leave_the_spec_untouched() {
        let baseline = AgentSpec::new("agent_1", "ザリ", "既定");
        let mut spec = baseline.clone();
        let dropped = AgentRoleDefaults::default().apply_to(&mut spec, |_| true);

        assert!(dropped.is_empty());
        assert_eq!(spec, baseline);
    }

    /// 流し込みは `role_id` を触らない（付けるのは呼び出し側の責務）。
    #[test]
    fn apply_to_does_not_set_role_id() {
        let mut spec = AgentSpec::new("agent_1", "ザリ", "既定");
        let _ = full_defaults().apply_to(&mut spec, |_| true);
        assert_eq!(spec.role_id, None);
    }
}

#[cfg(test)]
mod spec33_wire_shape {
    use super::*;

    /// 思考の要約は **`reasoningSummary`** としてワイヤへ出る（Spec 33 P3）。
    ///
    /// フロントの `AgentMessage` は camelCase を前提にしており、ここが
    /// snake_case だと**画面には何も出ないのに誰も落ちない**。
    /// 型はどちらも自分たちのものなので、コンパイラも lint も教えない。
    #[test]
    fn the_summary_is_camel_cased_on_the_wire_and_omitted_when_empty() {
        let mut message = AgentMessage::new(
            Endpoint::Agent {
                id: AgentId::from("agent_01"),
            },
            Endpoint::User,
            "答え",
            0,
        );

        // 空なら欄ごと出ない（要約が無い発話が大多数なので、記録を膨らませない）。
        let empty = serde_json::to_value(&message).unwrap();
        assert!(empty.get("reasoningSummary").is_none());

        message.reasoning_summary = vec!["I'm working through it.".to_owned()];
        let filled = serde_json::to_value(&message).unwrap();
        assert_eq!(
            filled["reasoningSummary"],
            serde_json::json!(["I'm working through it."]),
            "フロントが読む鍵は camelCase"
        );
        assert!(
            filled.get("reasoning_summary").is_none(),
            "snake_case では出ない（出ていたら画面に何も映らない）"
        );
    }

    /// **`enabled` の無い判断役は有効で読む**（Spec 62 P4 で足した欄）。無効へ落ちると、
    /// 更新しただけで既存の村の判断役が全部止まる。
    #[test]
    fn a_judge_without_the_enabled_field_reads_as_enabled() {
        let json = r#"{ "id": "judge", "name": "振り分け", "order": 0 }"#;
        let parsed: JudgeSpec = serde_json::from_str(json).expect("旧形が読めること");
        assert!(parsed.enabled);
    }

    /// **`hideWithGroup` の無い判断役は連動しない**で読む（2026-11-29 に足した欄）。既存の村の
    /// 判断役が、更新しただけで地図から消えたり現れたりしない。
    #[test]
    fn a_judge_without_hide_with_group_is_not_linked() {
        let json = r#"{ "id": "judge", "name": "振り分け", "order": 0, "enabled": true }"#;
        let parsed: JudgeSpec = serde_json::from_str(json).expect("旧形が読めること");
        assert_eq!(parsed.hide_with_group, None);
        // 画面が読む鍵は camelCase（snake_case で出ていたら連動先が画面に届かない）。
        let linked = JudgeSpec { hide_with_group: Some("g1".into()), ..parsed };
        let value = serde_json::to_value(&linked).unwrap();
        assert_eq!(value["hideWithGroup"], serde_json::json!("g1"));
        assert!(value.get("hide_with_group").is_none());
    }
}

#[cfg(test)]
mod spec63_provider_skills {
    use super::*;

    /// **固有スキルを 1 つでも外し損ねると赤くなる**（Spec 63 D2）。
    ///
    /// 全部 ON にしたテンプレートを直列化し、`bool` の欄が `useTools` 以外すべて偽かを見る。
    /// 欄を列挙して比べないのは、**足した固有スキルが列挙の外に落ちる**のを捕まえるため —
    /// 直列化は構造体の全欄を出すので、`without_provider_skills` が知らない欄も出てくる。
    #[test]
    fn every_provider_skill_is_turned_off() {
        let mut all_on = serde_json::to_value(ModelTemplate::new("tpl", "既定", "m")).unwrap();
        for (key, value) in all_on.as_object_mut().unwrap() {
            if value.is_boolean() {
                *value = serde_json::Value::Bool(true);
            }
            let _ = key;
        }
        let template: ModelTemplate = serde_json::from_value(all_on).unwrap();
        let stripped = serde_json::to_value(template.without_provider_skills()).unwrap();
        let left_on: Vec<&String> = stripped
            .as_object()
            .unwrap()
            .iter()
            .filter(|(key, value)| key.as_str() != "useTools" && value.as_bool() == Some(true))
            .map(|(key, _)| key)
            .collect();
        assert!(left_on.is_empty(), "外し損ねた固有スキル: {left_on:?}");
        assert_eq!(stripped["useTools"], serde_json::Value::Bool(true), "useTools は残す");
        assert_eq!(stripped["id"], "tpl", "id は変えない（資格情報はテンプレート ID で引く）");
    }
}
