//! エージェントが実行できるツール。
//!
//! # 差し替え点としての位置づけ
//!
//! ここは **MCP サーバーを繋ぐときの受け口**でもある。MCP のツール 1 本を
//! [`AgentTool`] の実装 1 つに写せば、オーケストレーター側は何も変わらない。
//! 逆に言えば、この trait が LLM のワイヤ形にも MCP のワイヤ形にも
//! 依存しないことが、両方を同じ穴へ嵌めるための条件になる。
//!
//! # 実行の境界
//!
//! ツールは**失敗しても会話を止めない**。エラーは文字列としてモデルへ返り、
//! モデルが読んで次を決める。ツールの失敗でターンごと落とすと、
//! 「引数を間違えた」だけで会話が終わる。
//!
//! ただし返す文字列に内部情報を載せすぎないこと。ツール結果はそのまま
//! プロンプトへ入り、モデルの出力を経て外へ出うる。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use crate::error::CoreResult;
use crate::llm::ToolSpec;
use crate::model::AgentId;
use crate::tool_image::{DropReason, ToolImage};

/// ツールの実行結果（Spec 70 D7。[`AgentTool::call_with_media`] の戻り値）。
///
/// **3 つを分けて持つ**のは、モデルが読むもの・送るもの・数えるものが別だから:
///
/// - `text` — モデルが読む本文。落とした画像の注記（村の言語）もここに入る
/// - `images` — 送る画像だけ（D2 を通ったもの。最大 4 枚）。**落とした画像は入れない**
/// - `dropped` — 落とした画像の理由。**計器だけが読む**（`tool image dropped:` 行）
///
/// 部分的な成功はエラーにしない — 本文と残った画像は届ける。
#[derive(Debug, Clone, Default)]
pub struct ToolOutput {
    /// モデルが読む本文。
    pub text: String,
    /// 送る画像。
    pub images: Vec<ToolImage>,
    /// 落とした画像の理由。
    pub dropped: Vec<DropReason>,
    /// この呼び出しが **`run` の承認待ち**になった（Spec 72 D2 — `Decision::Unknown` ×
    /// `RunApproval::Required`）。
    ///
    /// **立てるのは `run` だけ。** ターンループはこの旗を周の終わりに数え、1 本でも
    /// 立っていればその周でターンを閉じる（`command_tool_contract` の Spec 72 の節）。
    /// 本文の文字列で判定しないための欄 — 拒否文の字面で止めると、MCP のツールが
    /// 同じ文を返した日に止まる（Spec 08 の凍結「分類は文言 parse でなく型で運ぶ」）。
    pub approval_pending: bool,
    /// ツールが**失敗したと型で申告した**（MCP の `isError`）。
    ///
    /// **立てるのは MCP の結果だけ。** 呼び出し自体は返ってきているので `Err` ではなく、本文は
    /// そのままモデルへ届く。この旗が無いと、利用上限のエラーが何度返っても `tool:` 行も会話ペインも
    /// `ok=true` のままになる（2026-12-17 の実機で 13 回）。同梱ツールが本文で返す失敗には立てない —
    /// 本文の文面で成否を判定しない（Spec 08 / Spec 27 の凍結）。
    pub failed: bool,
    /// **圧縮の外に置く枠**の先頭（Spec 78 D6 / `web_fetch_contract` 14）。ターンの層は
    /// 「`frame_head` + 圧縮した `text` + `frame_tail`」をモデルへ返す。
    ///
    /// **置くのは `fetch` だけ**（URL・題名・取り出し方の行）。どれも 120 字未満で、Jev の圧縮
    /// （`prune::prepare`）は 120 字未満の段落を隣へ寄せるので、本文に混ぜると寄せた先の段落ごと落ちうる。
    /// 空なら今までと 1 バイトも変わらない（既存のツールは触らない）。
    pub frame_head: String,
    /// 圧縮の外に置く枠の末尾（`fetch` の続きの案内）。意味は [`Self::frame_head`] と同じ。
    pub frame_tail: String,
    /// この結果は**圧縮しない**（Spec 78 D6）。立てるのは `fetch` の `raw: true` だけ — 空行で割った
    /// HTML から段落を落とすと構造が壊れる。[`AgentTool::prunable`] は引数を見られない（ツールごとに
    /// 1 つの答え）ので、呼び出しごとの判断は結果の側で運ぶ。
    pub no_prune: bool,
}

impl ToolOutput {
    /// 本文だけの結果（同梱ツール・合成ツール）。
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    /// 枠を付けた全体（`frame_head` + `text` + `frame_tail`）。圧縮しないときにモデルへ返る形で、
    /// RepeatGuard が数えるのもこれ（Spec 78 D6）。枠が空なら `text` と同じ。
    pub fn whole(&self) -> String {
        format!("{}{}{}", self.frame_head, self.text, self.frame_tail)
    }
}

/// ツール実行時に渡される文脈。
///
/// **どのエージェントが呼んだか**を必ず伴う。エージェントごとに書き込み先が
/// 違う（`Memory.md` など）以上、呼び出し元を知らずに実行できる操作は少ない。
pub struct ToolContext {
    /// 呼び出したエージェント。
    pub agent_id: AgentId,
    /// 呼び出したエージェントの作業フォルダ（`AgentSpec::work_dir`）。
    ///
    /// ツール自身に world を引かせず、オーケストレーターが実行時に解決して渡す。
    /// ツールが登録簿の型を知ると、MCP ツールと同じ穴に嵌らなくなる。
    pub work_dir: Option<PathBuf>,
    /// このターンの協調的キャンセル（Spec 10）。**ほとんどのツールは見ない。**
    ///
    /// Spec 10 の不変条件 1 は「検査点は周回境界だけ」で、ツールの内側では
    /// 見ないのが原則。例外は**外部プロセスを起動するツール**（Spec 15 の `run`）で、
    /// 周回境界まで待つと最長 `timeoutSecs`（上限 1 時間）走り続ける。
    /// 「要求から 0.0 秒」で止まる Spec 10 の約束が、そこだけ破れる。
    ///
    /// **葉で 1 箇所だけ見るのは、周回境界の検査を増やすことではない** —
    /// ターンループの構造は変わらず、止められない待ちを 1 つ潰すだけ。
    pub cancel: Option<tokio_util::sync::CancellationToken>,
    /// 見出し索引を張るフォルダの宣言（Spec 18、`AgentSpec::rag_sources`）。
    /// **見るのは `rag` だけ。**
    ///
    /// `work_dir` と同じ理由でここに乗る — `rag_sources` は `World` の中に住み、
    /// ツール自身に world を引かせない以上、オーケストレーターが実行時に解決して
    /// 渡すしかない（`run` が自分で `run.json` を引けるのは、あれが
    /// `ConfigStore` のファイルだから）。宣言そのものを運び、実在検査は
    /// ツール側が呼び出しごとに掛け直す（無効化であって削除ではない —
    /// パスを直せばその場で復活する）。
    pub rag_roots: Vec<PathBuf>,
    /// その個体が選んだスキルのうち、検査に通ったものの（名前, フォルダ）（Spec 83・`skills_contract` 8）。
    /// **見るのは `skill` だけ** — 提示（空なら出さない）と実行（この中のフォルダだけを読む）が同じ列を読む。
    /// `rag_roots` と同じくオーケストレーターが解いて渡す（ツールに world と置き場を引かせない）。
    pub skill_dirs: Vec<(String, PathBuf)>,
    /// 村の全個体の id → 表示名（Spec 55）。**見るのは `blackboard` だけ。**
    ///
    /// 付箋のファイル名の前半は `agent_id` で、表示名は保存しない。`list` / `read` が
    /// 他人の付箋へ名前を付けるためにここから引く — 顔ぶれは接続先しか載せないので、
    /// 表が無いと非接続の持ち主が id だけで出る。黒板は元からファイル名で全員の名前を
    /// 露出しているので、ツール層へ渡すのは新しい露出ではない。並びは id 順
    /// （`World` の `BTreeMap` の順）。`rag_roots` と同じくオーケストレーターが解いて渡す。
    pub agent_names: Vec<(AgentId, String)>,
    /// 黒板ツールを使う個体か（Spec 55。`AgentSpec::uses_blackboard` の写し）。
    /// **見るのは `blackboard` だけ** — 提示（`spec_for`）と実行（`call` の先頭）が
    /// 同じ述語でこれを読む。
    pub uses_blackboard: bool,
    /// モデルへ届く文言の言語（Spec 35。村の `language`）。
    ///
    /// **提示時にも実行時にも渡る** — `spec_for(&self, ctx)` が提示時に ctx を
    /// 受けるので、個体別の提示文（`run` の「実行できる登録」の説明）を
    /// この値で書き分けられる。`work_dir` と同じく、ツール自身に world を
    /// 引かせず、オーケストレーターが解決して渡す。
    pub language: crate::world::Language,
    /// ステータスバーのコマンド承認モード（Spec 61）。**見るのは `run` だけ** —
    /// 提示（`spec_for` の説明文）と実行（`Unknown` の扱い）が同じ値を読む。
    /// 状態はコアのメモリ（`Shared`）にあり、オーケストレーターが解決して渡す。
    pub run_approval: crate::command::RunApproval,
    /// 判断役のファイルの置き場（`{workspace}/judges`。Spec 62 の囲い）。**書き込み系（`file` / `sd` /
    /// `yq`）はこの配下を書き換えない** — `judge.toml` を書けるのは人だけ（画面の保存）。
    /// `None` = 囲わない（テストと、ワークスペースを知らない呼び出し）。
    pub judges_dir: Option<std::path::PathBuf>,
    /// そのターンの画像の台帳（Spec 76 D3 / D6）。**見るのは `image` だけ** — 参照番号と
    /// 1 ターンの上限をここで引く。ターンの層が作って呼び出しへ渡す。提示（`spec_for`）では読まない。
    /// `None` = 渡さない（提示と、ターンの外の呼び出し）。
    pub turn_images: Option<Arc<crate::tools::image::TurnImages>>,
    /// 目標の提案を出してよい個体か（Spec 93。`AgentSpec::allow_goal_suggestions` と、画面のある起動かの両方）。
    /// **見るのは `suggest_goal` だけ** — 提示（`spec_for`）と実行が同じ値を読む。
    pub allow_goal_suggestions: bool,
    /// このターンの由来（Spec 93）。**見るのは `suggest_goal` だけ** — 利用者が答えを待っているターンかと、
    /// 1 ターンの呼び出しの数。`turn_images` と同じくターンの層が渡し、提示では `None`。
    pub turn_origin: Option<Arc<TurnOrigin>>,
}

/// ターンの由来（[`ToolContext::turn_origin`]）。寿命はターン。
#[derive(Debug)]
pub struct TurnOrigin {
    /// 図の根の発話の id（Spec 80）。
    pub root: String,
    /// 渡り方。
    pub via: crate::causal::TurnVia,
    /// 根の会話。保存先の無い村では `None`。
    pub session_id: Option<String>,
    /// このターンで `suggest_goal` を呼んだ数（結果を問わない）。
    pub suggest_calls: std::sync::atomic::AtomicU32,
}

/// 実行可能なツール。
#[async_trait]
pub trait AgentTool: Send + Sync {
    /// モデルへ提示する名前。`[a-zA-Z0-9_-]{1,64}`。
    fn name(&self) -> &str;

    /// モデルへ提示する説明。**いつ呼ぶべきかを書く。** 何をするかだけでは呼ばれない。
    ///
    /// `language` は村の言語（Spec 35。**モデルへ届く文言だけ**が対象で、
    /// 名前・schema の構造は言語に依存しない）。[`crate::mcp::McpTool`] は
    /// 受け取っても無視する — 名付けたのは接続先で、訳語を当てると
    /// 何が走ったかについて嘘になる。
    fn description(&self, language: crate::world::Language) -> String;

    /// 引数の JSON Schema。文言（`description` 値）だけが `language` で変わる。
    fn parameters(&self, language: crate::world::Language) -> Value;

    /// 実行する。戻り値はモデルへそのまま渡る文字列。
    ///
    /// # Errors
    /// 実行できなかった理由。呼び出し側が文字列へ落としてモデルへ返す。
    async fn call(&self, ctx: &ToolContext, args: &Value) -> CoreResult<String>;

    /// 実行して、**本文と画像**を返す（Spec 70 D7）。ターンの層が呼ぶのはこちらだけ。
    ///
    /// 既定は [`Self::call`] の本文をそのまま包む（画像なし）。**上書きするのは
    /// [`crate::mcp::McpTool`] だけ** — 同梱ツールは画像を返さないので 1 行も変えない。
    ///
    /// # Errors
    /// [`Self::call`] と同じ。
    async fn call_with_media(&self, ctx: &ToolContext, args: &Value) -> CoreResult<ToolOutput> {
        self.call(ctx, args).await.map(ToolOutput::text)
    }

    /// モデルへ提示する定義。
    fn spec(&self, language: crate::world::Language) -> ToolSpec {
        ToolSpec {
            name: self.name().to_owned(),
            description: self.description(language),
            parameters: self.parameters(language),
        }
    }

    /// **その個体へ**提示する定義。既定は [`Self::spec`]（誰に対しても同じ）。
    ///
    /// 上書きするのは、提示する内容が個体で変わるツールだけ（Spec 15 の `run` は
    /// 「その個体から実行できる登録」だけを列挙する）。`description()` は
    /// [`ToolContext`] を受け取らないので、**個体別の提示はこの穴でしか書けない**。
    ///
    /// `None` を返したら**そのツールを提示しない**。既存の
    /// `WORK_DIR_TOOL_NAMES` による自動除外は名前の集合で書かれているが、
    /// 「登録が 1 件も実行可能でない」のような**中身を見ないと決まらない除外**は
    /// 名前の集合では書けない。
    async fn spec_for(&self, ctx: &ToolContext) -> Option<ToolSpec> {
        Some(self.spec(ctx.language))
    }

    /// 理由欄（Spec 27）を提示するか。**既定は真。**
    ///
    /// **偽を返すのは [`crate::mcp::McpTool`] だけ** — 他人が宣言したスキーマへ
    /// こちらの欄を生やして転送すると、`additionalProperties: false` の
    /// サーバーが拒否する。
    ///
    /// **新しい自前のツールは既定で対象**になる。外す判断が要るのは
    /// 「引数が既に別の形で画面へ出るツール」を足したときだけ
    /// （`ask` / `handoff` / `plan` は `AgentTool` を実装していないので
    /// そもそもここを通らない）。
    fn wants_reason(&self) -> bool {
        true
    }

    /// 理由欄を尋ねなかった呼び出しが、画面へ運ぶ状態（[`Self::wants_reason`] が偽のときだけ読まれる）。
    ///
    /// **既定は `Unsupported`**（外部のツール = 他人のスキーマなので尋ねられない。画面は「外部ツール」と出す）。
    /// **自前のツールで理由欄を外すもの（Spec 92 の `goal`）は `Excluded` を返す** — 自前のツールに
    /// 「外部ツール」と出すと嘘になる（合成側の `ask_*` に `Unsupported` を付けなかったのと同じ理由）。
    fn reason_when_unasked(&self) -> crate::tool_reason::ReasonState {
        crate::tool_reason::ReasonState::Unsupported
    }

    /// 返した本文を、関連度で段落単位に落としてよいか（Spec 59 / `tool_prune_contract`）。
    ///
    /// **既定は偽。真を返すのは [`crate::mcp::McpTool`] と同梱の `fetch`（Spec 78 D6）。** `fetch` は枠を
    /// [`ToolOutput::frame_head`] / [`ToolOutput::frame_tail`] へ置き、`raw: true` の結果は
    /// [`ToolOutput::no_prune`] で止める。
    ///
    /// **`rag` は rev4（2026-09-22）で対象から外した。** 実機で 12,051 字が
    /// **2 段落にしか割れず**、`outcome=all_dropped` で全文へ倒れた（2 回とも）。
    /// `rag` の出力は見出しを改行で並べるだけで**空行を 1 つも出さない**ので、
    /// D4 の「空行で割る」が構造的に効かない。割り方を変えれば効くかもしれないが、
    /// それは P0 の測定を丸ごとやり直す話になる。
    ///
    /// **名前の表（除外リスト）で持たない** — 新しい同梱ツールは何もしなければ
    /// 対象外になる。`file` の出力は `sd` の材料で逐語が要り、`run` の固定枠
    /// 12,000 字は RepeatGuard の完全一致のためにある。どちらも「足し忘れたら
    /// 圧縮される」形にしない。
    ///
    /// 合成側（`plan` / `ask_*` / `transfer_to_*` / `room_log` / `omitted`）は
    /// `AgentTool` を実装していないので、このメソッド自体を持たない。
    fn prunable(&self) -> bool {
        false
    }

    /// 打ち切り（■）で、**走っている呼び出しを落としてよいか**（Spec 91・`hard_stop` 8）。
    ///
    /// **既定は偽。真を返すのは [`crate::mcp::McpTool`] だけ。** 真のツールは、ターンのトークンが立った瞬間に
    /// 呼び出しの future を落とされ、結果は捨てられる（ターンは次の周の境目で打ち切りとして閉じる）。
    /// MCP の呼び出しは外のサーバーの返事を待っているだけなので、落としてもこの端末に半端な状態は残らない
    /// （サーバー側の処理は走り続けうる）。
    ///
    /// **同梱ツールは偽のまま** — ファイルを書いている最中の future を落とすと、書きかけが残る。止める必要が
    /// あるもの（`run` / `fetch` / `image`）は [`ToolContext::cancel`] を自分で見て、後始末をしてから返す。
    fn cut_on_interrupt(&self) -> bool {
        false
    }
}

/// 名前で引ける登録簿。
#[derive(Default)]
pub struct ToolRegistry {
    tools: BTreeMap<String, Arc<dyn AgentTool>>,
}

impl ToolRegistry {
    /// 空の登録簿を作る。
    pub fn new() -> Self {
        Self::default()
    }

    /// ツールを登録する。同名は置き換える。
    pub fn register(&mut self, tool: Arc<dyn AgentTool>) {
        self.tools.insert(tool.name().to_owned(), tool);
    }

    /// 名前で引く。
    pub fn get(&self, name: &str) -> Option<&Arc<dyn AgentTool>> {
        self.tools.get(name)
    }

    /// ツールを取り除く。無ければ何もしない。
    ///
    /// MCP サーバーの再接続で要る。古い接続のツールを消さずに新しいものを
    /// 登録すると、**繋がっていないサーバーのツールがモデルへ提示され続ける**
    /// （呼ぶと必ず失敗する幽霊が残る）。
    pub fn unregister(&mut self, name: &str) {
        self.tools.remove(name);
    }

    /// 登録数。
    pub fn len(&self) -> usize {
        self.tools.len()
    }

    /// 空か。
    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }

    /// 全ツールの定義。モデルへ提示する順は名前順で安定させる
    /// （順が揺れるとプロンプトキャッシュのプレフィックスが毎回変わる）。
    pub fn specs(&self, language: crate::world::Language) -> Vec<ToolSpec> {
        self.tools.values().map(|tool| tool.spec(language)).collect()
    }

    /// 登録済みの名前。
    pub fn names(&self) -> Vec<&str> {
        self.tools.keys().map(String::as_str).collect()
    }

    /// **その個体へ**提示する定義。[`AgentTool::spec_for`] が `None` を返した
    /// ツールは落ちる。順は [`Self::specs`] と同じく名前順で安定。
    ///
    /// **理由欄（Spec 27）の注入はここ 1 箇所。** [`AgentTool::spec()`] の既定に
    /// 置かない理由が 2 つある:
    ///
    /// - [`crate::mcp::McpTool`] も [`AgentTool`] なので、既定に置くと
    ///   **外部のスキーマにこちらの欄が生える**
    /// - **[`AgentTool::spec_for`] を上書きしているツールは既定の `spec()` を
    ///   通らない**（Spec 15 の `run`）。既定に置くと `run` にだけ乗らない
    ///
    /// **ここは全ツールが通る唯一の漏斗**で、説明文の定数も 1 箇所に閉じる。
    pub async fn specs_for(&self, ctx: &ToolContext) -> Vec<ToolSpec> {
        let mut specs = Vec::with_capacity(self.tools.len());
        for tool in self.tools.values() {
            if let Some(mut spec) = tool.spec_for(ctx).await {
                if tool.wants_reason() {
                    crate::tool_reason::inject(&mut spec.parameters, ctx.language);
                }
                specs.push(spec);
            }
        }
        specs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dummy(&'static str);

    #[async_trait]
    impl AgentTool for Dummy {
        fn name(&self) -> &str {
            self.0
        }
        fn description(&self, _language: crate::world::Language) -> String {
            "テスト用".into()
        }
        fn parameters(&self, _language: crate::world::Language) -> Value {
            serde_json::json!({ "type": "object" })
        }
        async fn call(&self, _ctx: &ToolContext, _args: &Value) -> CoreResult<String> {
            Ok("ok".into())
        }
    }

    #[test]
    fn specs_are_ordered_by_name() {
        let mut registry = ToolRegistry::new();
        registry.register(Arc::new(Dummy("zebra")));
        registry.register(Arc::new(Dummy("alpha")));

        let names: Vec<String> = registry.specs(crate::world::Language::Ja).into_iter().map(|s| s.name).collect();
        assert_eq!(names, vec!["alpha", "zebra"], "提示順は安定していること");
    }

    #[test]
    fn registering_the_same_name_replaces() {
        let mut registry = ToolRegistry::new();
        registry.register(Arc::new(Dummy("same")));
        registry.register(Arc::new(Dummy("same")));
        assert_eq!(registry.len(), 1);
    }

    /// 理由欄を持たないツール（`McpTool` の代役）。
    struct Quiet(&'static str);

    #[async_trait]
    impl AgentTool for Quiet {
        fn name(&self) -> &str {
            self.0
        }
        fn description(&self, _language: crate::world::Language) -> String {
            "外部ツールの代役".into()
        }
        fn parameters(&self, _language: crate::world::Language) -> Value {
            serde_json::json!({ "type": "object", "properties": {} })
        }
        async fn call(&self, _ctx: &ToolContext, _args: &Value) -> CoreResult<String> {
            Ok("ok".into())
        }
        fn wants_reason(&self) -> bool {
            false
        }
    }

    fn ctx() -> ToolContext {
        ToolContext {
            agent_id: AgentId::new("agent_1"),
            work_dir: None,
            cancel: None,
            rag_roots: Vec::new(),
            skill_dirs: Vec::new(),
            agent_names: Vec::new(),
            uses_blackboard: true,
            language: crate::world::Language::Ja,
            run_approval: crate::command::RunApproval::Required,
            judges_dir: None,
            turn_images: None,
            allow_goal_suggestions: false,
            turn_origin: None,
        }
    }

    #[tokio::test]
    async fn specs_for_injects_the_reason_field() {
        let mut registry = ToolRegistry::new();
        registry.register(Arc::new(Dummy("loud")));

        let specs = registry.specs_for(&ctx()).await;
        assert_eq!(specs.len(), 1);
        assert_eq!(
            specs[0].parameters["properties"][crate::tool_reason::REASON_KEY]["type"],
            "string",
            "既定のツールには理由欄が生える"
        );
    }

    #[tokio::test]
    async fn specs_for_leaves_opted_out_tools_untouched() {
        // **外部のスキーマへこちらの欄を生やすと、そのまま tools/call の引数として
        // 転送される。** `additionalProperties: false` のサーバーは呼び出しごと拒否する。
        let mut registry = ToolRegistry::new();
        registry.register(Arc::new(Quiet("external")));

        let specs = registry.specs_for(&ctx()).await;
        assert_eq!(specs.len(), 1);
        assert!(
            specs[0].parameters["properties"]
                .get(crate::tool_reason::REASON_KEY)
                .is_none(),
            "オプトアウトしたツールには 1 バイトも足さない"
        );
    }

    #[tokio::test]
    async fn opting_out_does_not_leak_to_the_neighbours() {
        // 1 本だけ外れることを、外れない相方と**対で**見る。
        // 片方だけを見ると「全部に足す実装」も「全部に足さない実装」も緑になる。
        let mut registry = ToolRegistry::new();
        registry.register(Arc::new(Dummy("loud")));
        registry.register(Arc::new(Quiet("external")));

        let specs = registry.specs_for(&ctx()).await;
        let has_reason = |name: &str| {
            specs
                .iter()
                .find(|s| s.name == name)
                .expect("登録したツールは提示される")
                .parameters["properties"]
                .get(crate::tool_reason::REASON_KEY)
                .is_some()
        };
        assert!(has_reason("loud"));
        assert!(!has_reason("external"));
    }

    /// **理由欄をオプトアウトしているのが `mcp.rs` と `goal_tool.rs` だけであることを固定する。**
    ///
    /// `goal`（Spec 92・`goal_contract` 13）は自前のツールで理由欄を外す唯一の例 — メモも提案も目標の一覧に
    /// そのまま出る（`tool_reason_contract` の基準「引数が既に別の形で画面へ出ているか」）。
    ///
    /// 本数では数えない（`failures.md` #62 — 数の記述は増えた名前で grep しても
    /// 引っかからない）。**名前で突き合わせる**のは
    /// `defaultEnabledTools.test.ts` が Rust と Vue の 2 つの表でやっているのと同じ形。
    ///
    /// このテストが赤くなるのは、**新しいツールが理由欄を黙って外したとき**。
    /// 外すこと自体は正しい場合もあるが、**契約の対象一覧を直さずに外せないようにする**。
    #[test]
    fn only_mcp_opts_out_of_the_reason_field() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut opted_out = Vec::new();

        let mut stack = vec![src];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).expect("src は読める") {
                let path = entry.expect("エントリは読める").path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().is_none_or(|ext| ext != "rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).expect("ソースは読める");
                // テスト内の代役（`Quiet`）は数えない。
                if path.file_name().is_some_and(|n| n == "tool.rs") {
                    continue;
                }
                if text.contains("fn wants_reason") {
                    opted_out.push(
                        path.file_name()
                            .expect("ファイル名がある")
                            .to_string_lossy()
                            .into_owned(),
                    );
                }
            }
        }
        opted_out.sort();
        assert_eq!(
            opted_out,
            vec!["goal_tool.rs".to_owned(), "mcp.rs".to_owned(), "suggestions.rs".to_owned()],
            "理由欄を外してよいのは McpTool と goal と suggest_goal だけ（Spec 27 D5 / tool_reason_contract の対象一覧）"
        );
    }
}
