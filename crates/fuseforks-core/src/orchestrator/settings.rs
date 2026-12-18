//! 村の設定と、GUI が読む資源の入口。
//!
//! トークン天井（Spec 11）・言語（Spec 13）・利用者と外部クライアントの
//! 呼び名とアイコン（Spec 19 / 25）・資格情報・MCP・条例・コマンド承認
//! （Spec 20）・黒板・作業フォルダの一覧（Spec 24）。
//!
//! **API キーはここを通らない。** set_credential は OS の資格情報ストアへ
//! 書くだけで、値を返す API は無い（読めるのは has_credential のみ）。
//! world.json に鍵が載らないことは、この非対称で保たれている。

use super::*;

impl Orchestrator {
    /// トークン予算の天井（実効トークン建て）を返す。`None` = 天井なし。
    pub async fn token_budget(&self) -> Option<u64> {
        self.shared.world.read().await.token_budget()
    }

    /// トークン予算の天井を差し替え、`world.json` へ書き戻す。
    ///
    /// 天井は依頼のたびに `new_root_budget` が `World` から読むので、
    /// **次の依頼から効く**。再起動は要らない（`settings_contract` の即時反映 —
    /// `world.json` は所有者ではなく投影）。
    ///
    /// # Errors
    /// - `Some(0)` は [`CoreError::InvalidTokenBudget`]。読み込み時の
    ///   `Some(0) → None` 正規化は外部編集の遡及回収であって、この経路で
    ///   受け付けて黙って倒すと「保存したのに別の値になる」
    pub async fn set_token_budget(&self, ceiling: Option<u64>) -> CoreResult<()> {
        if ceiling == Some(0) {
            return Err(CoreError::InvalidTokenBudget);
        }
        self.shared.world.write().await.set_token_budget(ceiling);
        self.persist().await
    }

    /// 委譲の待ち時間・秒（Spec 44）。`None` = 既定（600 秒）。
    pub async fn ask_timeout_secs(&self) -> Option<u64> {
        self.shared.world.read().await.ask_timeout_secs()
    }

    /// 委譲の待ち時間を差し替え、`world.json` へ書き戻す。
    ///
    /// `deliver_and_wait` が呼び出しごとに `World` から読むので、保存すれば
    /// **次の委譲から**効く（`new_root_budget` と同じ形。再起動不要）。
    ///
    /// # Errors
    /// 範囲（30..=3600 秒）の外は [`CoreError::InvalidAskTimeout`]。
    /// 0 や負を許すと全委譲が即死する村が作れる（凍結 4）。
    pub async fn set_ask_timeout(&self, secs: Option<u64>) -> CoreResult<()> {
        if let Some(secs) = secs
            && !(crate::world::ASK_TIMEOUT_MIN_SECS..=crate::world::ASK_TIMEOUT_MAX_SECS)
                .contains(&secs)
        {
            return Err(CoreError::InvalidAskTimeout);
        }
        self.shared.world.write().await.set_ask_timeout_secs(secs);
        self.persist().await
    }

    /// ツール結果の圧縮に使う採点器を差し込む（Spec 59 D3 / `tool_prune_contract`）。
    ///
    /// **`None` を渡すと機構ごと存在しなくなる** — ツール結果は 1 バイトも変わらず、
    /// `tool prune:` の行も `omitted` の提示も消える。GUI 層が
    /// `{app_data_dir}/jev.json` と資格情報ストアの鍵から組んで呼ぶ。
    ///
    /// **`world.json` へは書かない** — 採点器は村の内容物ではなく端末の設定
    /// （村を配ったとき、受け取った人の村が知らない送信先へツール結果を送らない）。
    /// 次のターンの提示と圧縮から効く。
    pub async fn set_paragraph_scorer(
        &self,
        scorer: Option<std::sync::Arc<dyn crate::prune::ParagraphScorer>>,
    ) {
        *self.shared.paragraph_scorer.write().await = scorer;
    }

    /// 計画の確認を飛ばすスイッチ（Spec 53 D3）が入っているか。
    pub fn plan_review_bypass(&self) -> bool {
        self.shared
            .plan_review_bypass
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// 計画の確認を飛ばすスイッチを切り替える（Spec 53 D3）。
    ///
    /// **`world.json` へは書かない**（`persist` を呼ばない）— メモリだけの状態で、
    /// 再起動すると必ず OFF に戻る（凍結 11 (b)）。次のターンの窓の判定から効く。
    pub fn set_plan_review_bypass(&self, on: bool) {
        self.shared
            .plan_review_bypass
            .store(on, std::sync::atomic::Ordering::Relaxed);
        self.shared.emit(CoreEvent::PlanReviewBypassChanged { on });
    }

    /// コマンドの承認モード（Spec 61）。
    pub fn run_approval(&self) -> crate::command::RunApproval {
        self.shared.run_approval()
    }

    /// コマンドの承認モードを切り替える（Spec 61）。
    ///
    /// **`world.json` にも `run.json` にも書かない** — メモリだけの状態で、次の
    /// `run` の提示と判定から効く。切り替えは 1 行ログに残す（緩めた時刻が後から読める）。
    pub fn set_run_approval(&self, mode: crate::command::RunApproval) {
        let before = self
            .shared
            .run_approval
            .swap(mode.to_u8(), std::sync::atomic::Ordering::Relaxed);
        if before != mode.to_u8() {
            crate::note!(
                "run approval: mode={} was={}",
                mode.label(),
                crate::command::RunApproval::from_u8(before).label()
            );
        }
        self.shared.emit(CoreEvent::RunApprovalChanged { mode });
    }

    /// 束ねの既定の検証役（Spec 53）。`None` = なし（削除済みの個体も `None`）。
    pub async fn default_verifier(&self) -> Option<AgentId> {
        self.shared.world.read().await.default_verifier().cloned()
    }

    /// 束ねの既定の検証役を差し替え、`world.json` へ書き戻す（Spec 53）。
    ///
    /// `run_plan` が撒く時点で `World` から読むので、保存すれば**次の plan から**効く
    /// （`set_ask_timeout` と同じ形。再起動不要）。
    ///
    /// # Errors
    /// 未登録のエージェントを指定した場合 [`CoreError::AgentNotFound`]
    /// （拒否したときは何も変わらない）。
    pub async fn set_default_verifier(&self, agent_id: Option<&AgentId>) -> CoreResult<()> {
        self.shared.world.write().await.set_default_verifier(agent_id)?;
        self.persist().await
    }

    /// コアの声（简体中文の村は英語。Spec 74 D1）。bootstrap が必ず確定させるので、
    /// 未確定は起こらない（防御の既定は従来の見た目 = 日本語）。モデルへ届く文を組む側が読む。
    pub async fn language(&self) -> crate::world::Language {
        self.shared
            .world
            .read()
            .await
            .language()
            .unwrap_or(crate::world::Language::Ja)
    }

    /// 画面の表示言語（Spec 74 D1）。IPC とトレイが読む。未確定の防御の既定は日本語。
    pub async fn display_language(&self) -> crate::world::DisplayLanguage {
        self.shared
            .world
            .read()
            .await
            .display_language()
            .unwrap_or(crate::world::DisplayLanguage::Ja)
    }

    /// 表示言語を差し替え、`world.json` へ書き戻す。`Language` も受け取る（[`From`]）。
    ///
    /// **Spec 35 から、プロンプトの新規生成はこの値で分岐する**（枠組み・
    /// ツールの提示。次のターンから効く）。エラー文言は今も分岐しない
    /// （settings_contract 層 2 の案 A — コアは日本語で返し UI が訳す）。
    /// 履歴・バックエンドには触らず、保存済みの System 行と封筒は
    /// 記録時の言語のまま残る（settings_contract 層 3）。
    pub async fn set_language(
        &self,
        language: impl Into<crate::world::DisplayLanguage>,
    ) -> CoreResult<()> {
        self.shared.world.write().await.set_language(language);
        self.persist().await
    }

    /// 利用者の呼び名（Spec 19）。`None` = 未設定。
    ///
    /// 未設定を既定値へ倒さずそのまま返すのは、**画面が「未設定である」ことを
    /// 示せるようにする**ため（`language` と違い、こちらは未設定が正常な状態）。
    pub async fn user_name(&self) -> Option<String> {
        self.shared
            .world
            .read()
            .await
            .user_name()
            .map(str::to_owned)
    }

    /// 利用者のアイコン（WebP バイト列）。未設定なら `None`（Spec 19）。
    pub async fn user_icon(&self) -> CoreResult<Option<Vec<u8>>> {
        self.shared.store.read_user_icon().await
    }

    /// 利用者のアイコンを保存する（Spec 19）。
    ///
    /// # Errors
    /// WebP でない・サイズ上限超過の場合 [`CoreError::InvalidIcon`]。
    /// 検証は**エージェントのアイコンと同じ述語**を通る（`icon_contract`）。
    pub async fn set_user_icon(&self, bytes: &[u8]) -> CoreResult<()> {
        self.shared.store.write_user_icon(bytes).await
    }

    /// 利用者のアイコンを削除する。未設定でも成功（Spec 19）。
    pub async fn clear_user_icon(&self) -> CoreResult<()> {
        self.shared.store.delete_user_icon().await
    }

    /// 利用者の呼び名を差し替え、`world.json` へ書き戻す。`None` で既定へ戻す。
    ///
    /// 次のターンの封筒から効く（`attribute_sender` は呼び出しのたびに `World`
    /// から引く）。**過去の履歴と会話ログの `【送り手: 旧名】` は直さない** —
    /// 残り香を消す機構は作らない（`user_identity_contract` 凍結 8）。
    ///
    /// # Errors
    /// 書式が受け入れ条件を満たさない場合 [`CoreError::InvalidUserName`]。
    /// **拒否したときはメモリもファイルも触らない。**
    pub async fn set_user_name(&self, name: Option<&str>) -> CoreResult<()> {
        self.shared.world.write().await.set_user_name(name)?;
        self.persist().await
    }

    /// 外部クライアントの呼び名（Spec 25）。`None` = 未設定（名乗りへ落ちる）。
    pub async fn external_name(&self) -> Option<String> {
        self.shared
            .world
            .read()
            .await
            .external_name()
            .map(str::to_owned)
    }

    /// 外部クライアントの呼び名を差し替える。`None` で未設定へ戻す（Spec 25）。
    ///
    /// # Errors
    /// 書式が受け入れ条件を満たさない場合 [`CoreError::InvalidUserName`]。
    pub async fn set_external_name(&self, name: Option<&str>) -> CoreResult<()> {
        self.shared.world.write().await.set_external_name(name)?;
        self.persist().await
    }

    /// 外部クライアントのアイコン（WebP バイト列）。未設定なら `None`（Spec 25）。
    pub async fn external_icon(&self) -> CoreResult<Option<Vec<u8>>> {
        self.shared.store.read_external_icon().await
    }

    /// 外部クライアントのアイコンを保存する（Spec 25）。
    ///
    /// # Errors
    /// WebP でない・サイズ上限超過の場合 [`CoreError::InvalidIcon`]。
    /// **検証はエージェント・利用者と同じ述語**（`icon_contract`）を通る。
    pub async fn set_external_icon(&self, bytes: &[u8]) -> CoreResult<()> {
        self.shared.store.write_external_icon(bytes).await
    }

    /// 外部クライアントのアイコンを削除する（Spec 25）。
    pub async fn clear_external_icon(&self) -> CoreResult<()> {
        self.shared.store.delete_external_icon().await
    }

    /// 外部からの依頼を受ける窓口（Spec 25 D2）。`None` = 未設定。
    pub async fn reception(&self) -> Option<AgentId> {
        self.shared.world.read().await.reception().cloned()
    }

    /// 窓口を差し替える。`None` で未設定へ戻す（Spec 25 D2）。
    ///
    /// # Errors
    /// 指定したエージェントが未登録の場合 [`CoreError::AgentNotFound`]。
    pub async fn set_reception(&self, agent_id: Option<&AgentId>) -> CoreResult<()> {
        self.shared.world.write().await.set_reception(agent_id)?;
        self.persist().await
    }

    // ---- 資格情報 -----------------------------------------------------------

    /// テンプレートの API キーを OS の資格情報ストアへ登録する。
    ///
    /// 併せてテンプレートの取得元を [`CredentialSource::Keyring`] に切り替え、
    /// 構築済みバックエンドのキャッシュを捨てる。登録したのに次の発話まで
    /// 反映されない、という状態を作らないため。
    pub async fn set_credential(&self, id: &ModelTemplateId, secret: &str) -> CoreResult<()> {
        // 貼り付け由来の前後空白・改行を落とす。正当な API キーの先頭・末尾に
        // 空白が含まれることはなく、混入すると送信時の 401 (Invalid token 等)
        // としてしか表面化しない — 登録時に吸収するのが唯一気づける場所。
        let secret = secret.trim();
        {
            // 存在しないテンプレートに対して秘密を書き込ませない。
            let world = self.shared.world.read().await;
            world.template(id)?;
        }
        self.shared.secrets.set(id.as_str(), secret)?;

        {
            let mut world = self.shared.world.write().await;
            let mut template = world.template(id)?.clone();
            template.credential = CredentialSource::Keyring;
            world.upsert_template(template);
        }
        self.shared.backends.write().await.remove(id);
        self.persist().await
    }

    /// テンプレートの API キーを資格情報ストアから削除する。
    ///
    /// 取得元は「未設定」へ戻す。「認証不要」へ落とすと、キーを消しただけの
    /// テンプレートが認証ヘッダ無しで外部へ送られるようになる。
    pub async fn clear_credential(&self, id: &ModelTemplateId) -> CoreResult<()> {
        self.shared.secrets.delete(id.as_str())?;

        {
            let mut world = self.shared.world.write().await;
            if let Ok(existing) = world.template(id) {
                let mut template = existing.clone();
                template.credential = CredentialSource::Unset;
                world.upsert_template(template);
            }
        }
        self.shared.backends.write().await.remove(id);
        self.persist().await
    }

    /// API キーが登録済みかどうかだけを返す。**値は返さない。**
    pub fn has_credential(&self, id: &ModelTemplateId) -> CoreResult<bool> {
        self.shared.secrets.contains(id.as_str())
    }

    /// MCP の `headers` の `${secret:NAME}` が引く値を保存する（Spec 65 D3 / P4）。鍵は
    /// [`crate::mcp::mcp_secret_key`]（`mcp:NAME`）。前後の空白は落とす（[`Self::set_credential`]
    /// と同じ理由）。**値はどこにも返さない。** 接続し直すのは呼び出し側（GUI は保存の後に
    /// `reload_mcp` を呼ぶ）。
    ///
    /// # Errors
    /// 名前が書けない形なら [`CoreError::InvalidSecretName`]、ストアの失敗は
    /// [`CoreError::SecretStore`]。
    pub fn set_mcp_secret(&self, name: &str, secret: &str) -> CoreResult<()> {
        Self::check_secret_name(name)?;
        self.shared
            .secrets
            .set(&crate::mcp::mcp_secret_key(name), secret.trim())
    }

    /// [`Self::set_mcp_secret`] で保存した値を消す。
    ///
    /// # Errors
    /// [`Self::set_mcp_secret`] と同じ。
    pub fn clear_mcp_secret(&self, name: &str) -> CoreResult<()> {
        Self::check_secret_name(name)?;
        self.shared.secrets.delete(&crate::mcp::mcp_secret_key(name))
    }

    /// 値が保存されているかだけを返す。**値は返さない。**
    ///
    /// # Errors
    /// [`Self::set_mcp_secret`] と同じ。
    pub fn has_mcp_secret(&self, name: &str) -> CoreResult<bool> {
        Self::check_secret_name(name)?;
        self.shared.secrets.contains(&crate::mcp::mcp_secret_key(name))
    }

    fn check_secret_name(name: &str) -> CoreResult<()> {
        if crate::mcp::is_secret_ref_name(name) {
            Ok(())
        } else {
            Err(CoreError::InvalidSecretName {
                name: name.to_owned(),
            })
        }
    }

    /// 設定ファイルを読む。
    pub async fn read_config(&self, id: &AgentId, kind: ConfigFileKind) -> CoreResult<String> {
        // 未登録エージェントのファイルを読めてしまわないよう存在確認を先に行う。
        self.shared.world.read().await.agent(id)?;
        self.shared.store.read_config(id, kind).await
    }

    /// 個体のフォルダに残っている旧 2 枚（`Construct.md` / `SKILL.md`）の名前。設定ダイアログの
    /// 移行の案内が読む（Spec 83 追補）。
    pub async fn legacy_soul_files(&self, id: &AgentId) -> CoreResult<Vec<String>> {
        self.shared.world.read().await.agent(id)?;
        self.shared.store.legacy_soul_files(id).await
    }

    // ---- スキル（Spec 83） ----------------------------------------------------
    //
    // 置き場は村の `skills/`。書いた後に通知は出さない — 目録と `skill` の提示はターンごとに
    // 読み直すので、次の発話から効く（Soul.md と同じ）。

    /// 村のスキルの一覧（検査に落ちたものも理由つき）。
    pub async fn list_skills(&self) -> CoreResult<Vec<crate::skills::SkillEntry>> {
        self.shared.store.list_skills().await
    }

    /// スキルの `SKILL.md` の生の本文。
    pub async fn read_skill_text(&self, name: &str) -> CoreResult<String> {
        self.shared.store.read_skill_text(name).await
    }

    /// スキルの `SKILL.md` を書く（検査に落ちる本文も書ける）。
    pub async fn write_skill_text(&self, name: &str, text: &str) -> CoreResult<()> {
        self.shared.store.write_skill_text(name, text).await
    }

    /// 新しいスキルを雛形で作る（雛形の言語は村の言語）。
    pub async fn create_skill(&self, name: &str, description: &str) -> CoreResult<()> {
        let language = self.language().await;
        self.shared.store.create_skill(name, description, language).await?;
        note!("skill create: name={name}");
        Ok(())
    }

    /// 外のフォルダを `skills/<フォルダ名>/` へ写す。戻りはスキルの名前。
    pub async fn import_skill(&self, source: &std::path::Path) -> CoreResult<String> {
        let name = self.shared.store.import_skill(source).await?;
        note!("skill import: name={name}");
        Ok(name)
    }

    /// スキルを OS のごみ箱へ送る。選んでいた個体の `skills` には名前が残る（目録には出ない）。
    pub async fn delete_skill(&self, name: &str) -> CoreResult<()> {
        self.shared.store.delete_skill(name).await?;
        note!("skill delete: name={name}");
        Ok(())
    }

    // ---- スキルの付属ファイル（Spec 85） ----------------------------------------
    //
    // 計器は変更系の 4 つだけ（一覧と読みは、ダイアログを開くたびに並ぶので出さない）。
    // **パスと中身は書かない**（`tool:` 行が引数の字数だけを書くのと同じ線）。

    /// スキルのフォルダの中のファイルの一覧。
    pub async fn list_skill_files(&self, name: &str) -> CoreResult<crate::skill_files::SkillFileList> {
        Ok(self.shared.store.list_skill_files(name).await?)
    }

    /// 付属ファイルを読む。
    pub async fn read_skill_file(&self, name: &str, path: &str) -> CoreResult<crate::skill_files::SkillFileContent> {
        Ok(self.shared.store.read_skill_file(name, path).await?)
    }

    /// 付属ファイルを書く。食い違いは結果（`Conflict`）として返る。
    pub async fn write_skill_file(
        &self,
        name: &str,
        path: &str,
        text: &str,
        expected: crate::skill_files::SkillFileExpected,
    ) -> CoreResult<crate::skill_files::SkillFileWriteOutcome> {
        use crate::skill_files::SkillFileWriteOutcome;
        let chars = text.chars().count();
        let result = self.shared.store.write_skill_file(name, path, text, expected).await;
        let outcome = match &result {
            Ok(SkillFileWriteOutcome::Saved { .. }) => "ok",
            Ok(SkillFileWriteOutcome::Conflict { .. }) => "conflict",
            Err(err) => err.outcome(),
        };
        note!("skill file: op=write skill={name} chars={chars} outcome={outcome}");
        Ok(result?)
    }

    /// 空の付属ファイルを作る。
    pub async fn create_skill_file(&self, name: &str, path: &str) -> CoreResult<()> {
        let result = self.shared.store.create_skill_file(name, path).await;
        note!("skill file: op=create skill={name} chars=- outcome={}", result.as_ref().map_or_else(|e| e.outcome(), |()| "ok"));
        Ok(result?)
    }

    /// 付属ファイルの名前を変える（移す）。
    pub async fn rename_skill_file(&self, name: &str, from: &str, to: &str) -> CoreResult<()> {
        let result = self.shared.store.rename_skill_file(name, from, to).await;
        note!("skill file: op=rename skill={name} chars=- outcome={}", result.as_ref().map_or_else(|e| e.outcome(), |_| "ok"));
        if let Some(warning) = result? {
            note!("WARN skill file cleanup: skill={name} {warning}");
        }
        Ok(())
    }

    /// 付属ファイルを OS のごみ箱へ送る。
    pub async fn delete_skill_file(&self, name: &str, path: &str) -> CoreResult<()> {
        let result = self.shared.store.delete_skill_file(name, path).await;
        note!("skill file: op=delete skill={name} chars=- outcome={}", result.as_ref().map_or_else(|e| e.outcome(), |_| "ok"));
        if let Some(warning) = result? {
            note!("WARN skill file cleanup: skill={name} {warning}");
        }
        Ok(())
    }

    // ---- MCP -----------------------------------------------------------------

    /// `mcp.json` の宣言を読む。
    pub async fn mcp_config(&self) -> CoreResult<crate::mcp::McpConfig> {
        self.shared.store.read_mcp_config().await
    }

    /// `mcp.json` を書き、その場で接続し直す。
    pub async fn set_mcp_config(&self, config: &crate::mcp::McpConfig) -> CoreResult<()> {
        self.shared.store.write_mcp_config(config).await?;
        self.reload_mcp().await
    }

    /// MCP サーバーへ接続し直し、ツール登録簿を入れ替える。
    ///
    /// 1 台の失敗で全体を止めない（[`crate::mcp::McpManager::connect_all`]）。
    /// 各サーバーの結果は [`Orchestrator::mcp_statuses`] で読める。
    ///
    /// # Errors
    /// `mcp.json` が壊れている場合。**空として扱わない** — 書き間違えた瞬間に
    /// 全ツールが黙って消えると、利用者は原因に辿り着けない。
    pub async fn reload_mcp(&self) -> CoreResult<()> {
        let config = self.shared.store.read_mcp_config().await?;
        let next =
            crate::mcp::McpManager::connect_all(&config, self.shared.secrets.as_ref(), &self.shared.mcp_oauth).await;

        // 古い接続のツールを先に外す。消さずに新しいものを登録すると、
        // 繋がっていないサーバーのツールがモデルへ提示され続ける。
        let previous = {
            let mut slot = self.shared.mcp.write().await;
            std::mem::replace(&mut *slot, next)
        };
        {
            let mut registry = self.shared.tools.write().await;
            for tool in previous.tools() {
                registry.unregister(tool.name());
            }
            let current = self.shared.mcp.read().await;
            for tool in current.tools() {
                registry.register(Arc::clone(tool));
            }
        }
        // 旧接続は登録簿から外し終えてから畳む（畳む間も古い呼び出しは来ない）。
        previous.shutdown().await;
        Ok(())
    }

    /// リモート MCP の OAuth の認可の管理者（Spec 67 D5）。認可の流れ（ホスト）が、認可の後に
    /// 拒否の印を外し、取り消しで世代を進めるために使う。プロセスに 1 つ。
    pub fn mcp_oauth(&self) -> Arc<crate::mcp_oauth::McpOAuthRegistry> {
        Arc::clone(&self.shared.mcp_oauth)
    }

    /// `url` の接続先を使う MCP 接続を繋ぎ直す（Spec 67 D7 — 認可・取り消しの後）。共通の `mcp.json` が
    /// 使っていれば共通を、**稼働中の個体**のうち個体別の `mcp.json` が使っていればその個体の接続を、
    /// MCP の設定を保存したときと同じ経路で張り直す（道具一覧は接続のときにしか取らないため）。
    /// 停止中の個体は次の起動で繋がる。読めない設定は飛ばす。
    pub async fn reconnect_mcp_for(&self, url: &str) {
        if let Ok(common) = self.shared.store.read_mcp_config().await
            && crate::mcp::config_uses_oauth_url(&common, url)
            && let Err(err) = self.reload_mcp().await
        {
            crate::note!("mcp oauth: reconnect common failed: {err}");
        }
        let running: Vec<AgentId> = self.tasks.lock().await.keys().cloned().collect();
        for id in running {
            let Ok(own) = self.shared.store.read_agent_mcp_config(&id).await else {
                continue;
            };
            if !crate::mcp::config_uses_oauth_url(&own, url) {
                continue;
            }
            if let Some(old) = self.shared.agent_mcp.write().await.remove(&id) {
                old.manager.shutdown().await;
            }
            connect_agent_mcp(&self.shared, &id).await;
        }
    }

    /// 各 MCP サーバーの接続状態。UI へそのまま出せる。
    pub async fn mcp_statuses(&self) -> Vec<crate::mcp::McpServerStatus> {
        self.shared.mcp.read().await.statuses().to_vec()
    }

    /// エージェント別 MCP の状態（Spec 02）。
    ///
    /// 停止中は「未接続」としか答えられない — 接続はエージェントの稼働に
    /// 紐付き、状態は永続化しない（嘘をつく状態ファイルを持たない）。
    pub async fn agent_mcp_status(&self, id: &AgentId) -> CoreResult<AgentMcpStatus> {
        self.shared.world.read().await.agent(id)?;
        let map = self.shared.agent_mcp.read().await;
        Ok(match map.get(id) {
            Some(state) => AgentMcpStatus {
                running: true,
                load_error: state.load_error.clone(),
                servers: state.manager.statuses().to_vec(),
            },
            None => AgentMcpStatus {
                running: false,
                load_error: None,
                servers: Vec::new(),
            },
        })
    }

    // ---- 村の条例 -------------------------------------------------------------

    /// 村の条例（全エージェント共通の規則）を読む。未設定なら空文字。
    pub async fn read_ordinance(&self) -> CoreResult<String> {
        self.shared.store.read_ordinance().await
    }

    /// 村の条例を書く。次の発話からすべてのエージェントに反映される
    /// （プロンプトはメッセージごとに組み直すため、再起動は不要）。
    pub async fn write_ordinance(&self, content: &str) -> CoreResult<()> {
        self.shared.store.write_ordinance(content).await
    }

    // ---- コマンドの承認（Spec 20） ---------------------------------------------

    /// 全サーヴァントの `run.json` を読む。承認画面の投影用。
    ///
    /// **壊れている個体は `Err` を畳んで飛ばす**（既定を返さない）。既定を返すと
    /// 画面には「判断待ちゼロ・許可ゼロ」に見え、**壊れていることが分からない**。
    /// 読めなかった事実は `broken` に載せて画面へ運ぶ。
    pub async fn command_policies(&self) -> Vec<CommandPolicyView> {
        let mut views = Vec::new();
        for snapshot in self.snapshots().await {
            // 止まった印は `run.json` に無い（Spec 72 D5）。`Shared` から写す。
            // 印は（個体, 会話）で持つ（Spec 75 凍結 5）— 「続けさせる」は開いている会話の印だけ。
            let open = if self.shared.sessions.is_some() {
                self.shared.current_session()
            } else {
                super::SessionRef::none().label().to_owned()
            };
            let mut stopped_elsewhere = self.shared.approval_stopped_sessions(&snapshot.id);
            let stopped_for_approval = stopped_elsewhere.contains(&open);
            stopped_elsewhere.retain(|session| *session != open);
            let view = match self.shared.store.read_command_policy(&snapshot.id).await {
                Ok(policy) => CommandPolicyView {
                    agent_id: snapshot.id,
                    name: snapshot.name,
                    pending: policy.pending,
                    broken: false,
                    stopped_for_approval,
                    stopped_elsewhere: stopped_elsewhere.clone(),
                },
                Err(_) => CommandPolicyView {
                    agent_id: snapshot.id,
                    name: snapshot.name,
                    pending: Vec::new(),
                    broken: true,
                    stopped_for_approval,
                    stopped_elsewhere: stopped_elsewhere.clone(),
                },
            };
            views.push(view);
        }
        views
    }

    /// `pending` の 1 件を承認して `allow` へ入れる（Spec 20）。
    ///
    /// **粒度は `open` だけで決まる。** パターン文字列を外から受け取らないのは、
    /// 受け取ると「粒度は機械が決めない」が**「粒度を GUI が何でも決められる」へ
    /// 反転する**ため（`*` 1 文字も送れてしまう）。
    ///
    /// `allow` の 1 件目が入ると、**次のターンからそのサーヴァントは実際に
    /// コマンドを実行できるようになる**。**提示はその前から起きている** —
    /// `run` は `enabledTools` にチェックがあれば `allow` が空でも提示される
    /// （2026-08-06 の撤回。提示が承認を待つと、要求が積めず**承認する対象が
    /// 生まれない**閉じた輪になっていた）。
    pub async fn approve_command(
        &self,
        id: &AgentId,
        command: &str,
        args: &[String],
        open: bool,
    ) -> CoreResult<ApprovalOutcome> {
        self.shared
            .store
            .update_command_policy(id, |policy| policy.approve(command, args, open))
            .await
    }

    /// `pending` の 1 件を却下して `deny` へ入れる（Spec 20）。
    pub async fn reject_command(
        &self,
        id: &AgentId,
        command: &str,
        args: &[String],
        open: bool,
    ) -> CoreResult<ApprovalOutcome> {
        self.shared
            .store
            .update_command_policy(id, |policy| policy.reject(command, args, open))
            .await
    }

    /// 承認の直後に「続けてください」を 1 通配送する（Spec 56）。
    ///
    /// **承認そのものは [`Self::approve_command`] が済ませている。** ここがするのは
    /// 配送だけで、`run.json` には 1 文字も触らない。1 本の IPC にまとめないのは、
    /// 承認（ファイル）と配送（受信箱）で層が違うため — まとめると
    /// 「配送に失敗したので承認も無かったことにする」形になり、**人が押した判断を
    /// アプリが取り消す**（Spec 56 D8）。
    ///
    /// 送るのは定型文だけで、**元の依頼文は再送しない**（依頼主の履歴に残っており、
    /// 二重に払う理由が無い）。本文の先頭へ由来の印を書くのは `deliver_scheduled` と
    /// 同じ理由 — 封筒は `【送り手: Fuseforks】` になるので、**印が無いと
    /// モデルも利用者も予定の発火と区別できない**。
    ///
    /// 新しい**因果の根**なので hop は 0、財布は `new_root_budget` の新品。
    /// 元のターンの `Arc<BudgetPool>` は継がない — **継ぐべき参照が物理的に
    /// 残っていない**（人が承認を押す時点でそのターンは閉じている）。
    ///
    /// # Errors
    /// - 個体が居ない [`CoreError::AgentNotFound`]
    /// - 停止中 [`CoreError::NotRunning`] — **稼働の判定を自分で書かない。**
    ///   「受信箱の有無が稼働の判定」という既存の不変条件へそのまま乗る
    ///   （`deliver` が同じ述語で返す）。画面の `disabled` は導線であって
    ///   保証ではないので、実行時の門はここが唯一（Spec 20 の
    ///   「fail closed は提示ではなく `decide` が守る」と同じ線）
    /// - 受信箱が飽和 [`CoreError::MailboxFull`]
    pub async fn resume_after_approval(&self, id: &AgentId) -> CoreResult<()> {
        let language = {
            let world = self.shared.world.read().await;
            // 削除との競合を「停止中」へ畳まない — 作り直すのと起動するのでは
            // 人の次の手が違う（`ask_external` の窓口と同じ分け方）。
            world.agent(id)?;
            world.language().unwrap_or(crate::world::Language::Ja)
        };
        let content = match language {
            crate::world::Language::Ja => "【コマンド承認】\n承認しました。続けてください。",
            // 【】は封筒と同じく両言語で共通（構造の印。Spec 35 D5 と同じ判断）。
            crate::world::Language::En => "【Command approval】\nApproved. Please continue.",
        }
        .to_owned();

        // 承認による続行は**人の操作が作る新しい因果の根**。送り手は System で、
        // `Endpoint::User` を名乗らない — 利用者が書いた文ではないので封筒が嘘になる
        // （Spec 26 の系譜）。hop 0 はユーザー発話・予定の発火と同格。
        let message = AgentMessage::new(
            Endpoint::System,
            Endpoint::Agent { id: id.clone() },
            content,
            0,
        );

        // 根の会話は**印の会話**（Spec 75 凍結 1・5）。画面は開いている会話の印にだけ
        // 「続けさせる」を出すので通常は開いている会話と同じだが、コアは印から決める。
        // 印が無い（画面を迂回した呼び出し）ときは開いている会話 — コアの門は受信箱の有無だけ。
        let session = {
            let marked = self.shared.approval_stopped_sessions(id);
            let open = self.shared.current_session();
            if marked.is_empty() || marked.contains(&open) {
                self.shared.open_ref()
            } else {
                // 参照を取ってから印を確かめ直す — 印を読んだ後、参照を取る前にその会話が
                // 消されていたら（消す側は参照の表の lock の下で印を外す）、消えた会話へ
                // 書かない。参照を取った後なら、消す側が断る。
                let marked_ref = self.shared.ref_to(&marked[0]);
                if self.shared.is_approval_stopped(id, &marked[0]) {
                    marked_ref
                } else {
                    self.shared.open_ref()
                }
            }
        };

        let budget = new_root_budget(&self.shared).await;
        // 図の由来（Spec 80 凍結 3・4）。止まったターンの控えがあれば、その根の子（`via = resume`）。
        // 予算の根は上で新しく作ったが、図の上では止まる前の依頼の続き。控えが無い（画面を迂回した
        // 呼び出し）ときは図の根。
        let origin = self
            .shared
            .approval_stopped_link(id, session.label())
            .map_or(crate::causal::Origin::Root, |link| {
                crate::causal::Origin::child(link, crate::causal::TurnVia::Resume)
            });
        let ceiling = budget.as_ref().map_or_else(
            || "-".to_owned(),
            |pool| pool.ceiling_effective().to_string(),
        );

        deliver(
            &self.shared,
            id,
            message.clone(),
            budget,
            // 予定ではないので参加者を数えない（自動要約の対象外）。
            None,
            // 新しい因果の根 = 空の連鎖（Spec 44 凍結 2）。
            Vec::new(),
            // 人が押した続行なので計画の確認は普通に開く（Spec 53 の印を
            // 立てるのは無人の発火だけ）。
            false,
            session.clone(),
            origin,
        )
        .await?;
        // 受信箱に入った時点で承認待ちの印を外す（Spec 72 D5 (b)）。ターンの入口まで
        // 待つと、押した直後の画面に印が残り、連打で 2 通目が出る。外すのはその会話の印だけ。
        self.shared.set_approval_stopped(id, &session, false);
        // 配送してから記録する（`deliver_scheduled` と同じ順序 — 逆にすると、
        // 受信箱が飽和していたときに「配られていない発話」が会話ペインへ残る）。
        self.shared.record(message, &session).await;

        // 人がこの線を何回引いたかを後から数えられるようにする。1 行 = 1 回押した。
        // `pending_left` は**コアが `run.json` を読んで自分で数える** —
        // フロントから受け取ると、ログのためだけに IPC の表面が増えるうえ、
        // 渡された数をコアは検証できない。読めない個体は `-`（Spec 56 D7）。
        let pending_left = match self.shared.store.read_command_policy(id).await {
            Ok(policy) => policy.pending.len().to_string(),
            Err(_) => "-".to_owned(),
        };
        note!("resume after approval: agent={id} pending_left={pending_left} ceiling={ceiling}");
        Ok(())
    }

    // ---- 村の黒板 -------------------------------------------------------------

    /// 村の黒板（work_dir の `blackboard/`）を読む。GUI 投影用・読み取り専用。
    ///
    /// 対象は登録エージェントの work_dir（先に見つかった順・重複除去）。
    /// 条例の運用は共通 work_dir が前提だが、複数の work_dir が混在していても
    /// 全部読み、[`crate::blackboard::BlackboardNote::dir`] で区別できる形で返す。
    pub async fn read_blackboard(&self) -> CoreResult<Vec<crate::blackboard::BlackboardNote>> {
        let mut notes = Vec::new();
        // **読みと削除で同じ列挙を使う。** 2 箇所に書くと、
        // 「画面に出ているのに消せない付箋」が生まれる余地ができる。
        for dir in self.blackboard_dirs().await {
            notes.extend(
                crate::blackboard::read_blackboard_dir(std::path::Path::new(&dir)).await?,
            );
        }
        Ok(notes)
    }

    /// 黒板の付箋を 1 枚ごみ箱へ移す（2026-08-12 の UI 追加）。
    ///
    /// **`dir` は「いまサーヴァントが向いている work_dir」のどれかでなければ
    /// 受け付けない。** GUI から任意のパスを渡せる形にすると、黒板の削除が
    /// **どこのファイルでも消せる口**になる（囲いは `resolve_in_work_dir` が
    /// ツール側で持っているが、この IPC はその外にある）。
    pub async fn delete_blackboard_note(
        &self,
        dir: &str,
        state: Option<&str>,
        name: &str,
    ) -> CoreResult<()> {
        if !self.blackboard_dirs().await.iter().any(|known| known == dir) {
            return Err(crate::error::CoreError::BlackboardDeleteFailed {
                name: name.to_owned(),
                reason: "その作業フォルダは黒板の対象ではありません".to_owned(),
            });
        }
        crate::blackboard::delete_note(std::path::Path::new(dir), state, name).await
    }

    /// 黒板の付箋を全部ごみ箱へ移す。戻り値は移した枚数。
    ///
    /// **1 枚失敗したらそこで止める。** 半分消えた状態で成功を返すと、
    /// 画面は空に見えるのに実体が残る（次の再読で戻ってくる）。
    pub async fn clear_blackboard(&self) -> CoreResult<usize> {
        let mut removed = 0usize;
        for dir in self.blackboard_dirs().await {
            for note in crate::blackboard::read_blackboard_dir(std::path::Path::new(&dir)).await? {
                crate::blackboard::delete_note(
                    std::path::Path::new(&dir),
                    note.state.as_deref(),
                    &note.name,
                )
                .await?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// 黒板を持ちうる work_dir の一覧（重複なし）。
    async fn blackboard_dirs(&self) -> Vec<String> {
        let mut dirs: Vec<String> = Vec::new();
        for snapshot in self.snapshots().await {
            if let Some(dir) = snapshot.work_dir
                && !dirs.contains(&dir)
            {
                dirs.push(dir);
            }
        }
        dirs
    }

    // ---- アイコン -------------------------------------------------------------

    /// エージェントのアイコン（WebP バイト列）を読む。未設定なら `None`。
    pub async fn agent_icon(&self, id: &AgentId) -> CoreResult<Option<Vec<u8>>> {
        self.shared.world.read().await.agent(id)?;
        self.shared.store.read_icon(id).await
    }

    /// 入力欄のパス補完へ渡すファイル一覧（Spec 24）。
    ///
    /// 作業フォルダが**未設定なら空の一覧**を返す。UI はそもそも
    /// `AgentSnapshot.workDir` を持っているので、未設定のときは呼ばずに
    /// 理由を出せる（`AgentSettingsDialog` の `noWorkDirWarn` と同じ形）—
    /// **判断に必要な情報を既に持っている層で判断する。**
    ///
    /// **囲いはここに無い**（Spec 24 Notes 5）。返すのは候補であって権限ではなく、
    /// 挿入されたパスを実際に読むのは `file` / `grep` で、あちらが
    /// `resolve_in_work_dir` で境界を守る。**ここに検査を足すと同じ規律が
    /// 2 箇所に生える**（「参照…」ボタンで選ばれたパスを検査しないのと同じ判断）。
    pub async fn list_work_dir_files(&self, id: &AgentId) -> CoreResult<WorkDirListing> {
        let work_dir = {
            let world = self.shared.world.read().await;
            world.agent(id)?.spec.work_dir.clone()
        };
        let Some(work_dir) = work_dir else {
            return Ok(WorkDirListing {
                paths: Vec::new(),
                truncated: false,
            });
        };
        // 走査は同期 I/O なので blocking へ逃がす。20,000 件の走査で
        // ランタイムのワーカーを塞ぐと、その間ほかのエージェントのターンが止まる。
        let (paths, truncated) = tokio::task::spawn_blocking(move || {
            crate::tools::fs::relative_file_paths(std::path::Path::new(&work_dir))
        })
        .await
        .unwrap_or_else(|_| (Vec::new(), false));
        Ok(WorkDirListing { paths, truncated })
    }

    /// 添付画像の実体（WebP バイト列）を読む（Spec 23。表示用）。
    ///
    /// `None` は「保持期間を過ぎて削除された」（D9）— エラーではなく
    /// 通常の答えで、UI はプレースホルダの枠を出す。
    ///
    /// # Errors
    /// id が UUID の字種でない場合 [`CoreError::UnsafeIdentifier`]。
    pub async fn read_attachment(&self, id: &str) -> CoreResult<Option<Vec<u8>>> {
        self.shared.attachments.read(id).await
    }

    /// 添付の実体の場所と形式（2026-12-07 — 会話ペインの「保存…」の保存元）。
    ///
    /// `None` は読み口と同じく「保持期間を過ぎて削除された」。保存先は返さない・受け取らない —
    /// 保存ダイアログはホストが開き、選ばれたパスは画面を通らない。
    ///
    /// # Errors
    /// id が UUID の字種でない場合 [`CoreError::UnsafeIdentifier`]。
    pub async fn attachment_location(
        &self,
        id: &str,
    ) -> CoreResult<Option<(std::path::PathBuf, crate::attachment::AttachmentFormat)>> {
        self.shared.attachments.locate(id).await
    }

    /// エージェントのアイコンを設定する。中身の検証（WebP・サイズ上限）は store が担う。
    pub async fn set_agent_icon(&self, id: &AgentId, bytes: &[u8]) -> CoreResult<()> {
        self.shared.world.read().await.agent(id)?;
        self.shared.store.write_icon(id, bytes).await
    }

    /// エージェントのアイコンを削除する。
    pub async fn clear_agent_icon(&self, id: &AgentId) -> CoreResult<()> {
        self.shared.world.read().await.agent(id)?;
        self.shared.store.delete_icon(id).await
    }

    /// 設定ファイルを書く。
    ///
    /// `mcp.json` の保存で、そのエージェントが**稼働中なら**個別接続を
    /// 張り直す（Spec 02）。停止中は検証つきの保存だけで、次回起動で反映。
    pub async fn write_config(
        &self,
        id: &AgentId,
        kind: ConfigFileKind,
        content: &str,
    ) -> CoreResult<()> {
        self.shared.world.read().await.agent(id)?;
        self.shared.store.write_config(id, kind, content).await?;

        if kind == ConfigFileKind::Mcp {
            let running = self.tasks.lock().await.contains_key(id);
            if running {
                if let Some(old) = self.shared.agent_mcp.write().await.remove(id) {
                    old.manager.shutdown().await;
                }
                connect_agent_mcp(&self.shared, id).await;
            }
        }
        Ok(())
    }

    /// 登録簿を永続化する。
    pub async fn persist(&self) -> CoreResult<()> {
        let persisted = self.shared.world.read().await.to_persisted();
        self.shared.store.save_world(&persisted).await
    }

    // ---- ライフサイクル -----------------------------------------------------
}
