//! 稼働と入口。start / stop / 打ち切り / 発話の受け口。
//!
//! **failed は idle と同じ停止側**で、start_agent で再稼働できる。
//! ここを塞ぐと、画面のトグルは OFF に見えているのにアプリを再起動するまで
//! 戻せない状態になる（failures.md #78）。畳むのは次の start_agent の冒頭
//! （reap）で、JoinHandle::is_finished が「登録がある」と「走っている」を分ける。
//!
//! **外部からの依頼は同時 1 本まで**（Spec 25 D7）。外部入口は新しい因果の根で、
//! hop も予算も扉を通るたびに新品になるため、既存の歯止めは根の中でしか効かない。
//! 上限 1 なら 2 周目が必ず busy に当たり、閉路・併走の予算二重消費・
//! デッドロックの 3 つを 1 つの機構で塞ぐ。

use super::*;

impl Orchestrator {
    /// エージェントを起動する。
    ///
    /// # Errors
    /// - 未登録なら [`CoreError::AgentNotFound`]
    /// - 既に稼働中なら [`CoreError::AlreadyRunning`]
    pub async fn start_agent(&self, id: &AgentId) -> CoreResult<()> {
        let began = std::time::Instant::now();
        let mut reaped = false;
        let mut tasks = self.tasks.lock().await;
        if let Some(existing) = tasks.get(id) {
            // 稼働中なら断る。**ただし「登録がある」と「走っている」は別**
            // （失敗して自分から降りたタスクの登録は残る）。
            if !existing.join.is_finished() {
                // **断ったことも 1 行残す。** 画面は OFF に見えているのに
                // ON が通らない、という食い違いは「押した記録が無い」と
                // 区別が付かない（2026-08-15 に実際に詰まった）。
                note!("agent start refused: agent={id} reason=already_running");
                return Err(CoreError::AlreadyRunning {
                    agent_id: id.to_string(),
                });
            }

            // 失敗して降りた残骸をここで回収する（reap）。`agent_loop` は
            // `tasks` に手が届かない（Orchestrator が持つ）ので自分の登録を
            // 消せず、停止経路の `stop_agent` に当たる後始末が失敗経路には
            // 無かった。回収しないと ON が `AlreadyRunning` で弾かれ、
            // **画面のトグルは OFF に見えたままアプリを再起動するまで戻せない**。
            if let Some(dead) = tasks.remove(id) {
                let _ = dead.join.await; // 完了済みなので即座に返る
            }

            // `stop_agent` が join のあとに畳むものを、ここで畳む。
            // 個別 MCP を落とさずに起動し直すと、子プロセスが 1 世代ぶん残る。
            if let Some(state) = self.shared.agent_mcp.write().await.remove(id) {
                state.manager.shutdown().await;
            }
            let had_error = {
                let mut world = self.shared.world.write().await;
                match world.agent_mut(id) {
                    Ok(record) => {
                        // `stop_agent` と同じく稼働を閉じる。この先で起動が
                        // 断られても、落ちた稼働の時計が回り続けない。
                        record.end_run();
                        record.last_error.is_some()
                    }
                    Err(_) => false,
                }
            };

            // 回収したことを 1 行残す。**これが無いと、失敗からの復帰は
            // 「再起動の行が無いのに次のターンが始まっている」という
            // 不在からの推測でしか読めない** — 沈黙を根拠に使う形になる
            // （failures.md #77 の一般化 1）。
            note!("agent reaped: agent={id} had_error={had_error}");
            reaped = true;
        }

        {
            // 起動前に定義とテンプレートの整合を確認する。
            // 起動してから最初の発話で落ちるより、ここで断るほうが原因が分かりやすい。
            let world = self.shared.world.read().await;
            let record = world.agent(id)?;
            world.template(&record.spec.model_template_id)?;
        }

        self.shared.set_status(id, AgentStatus::Starting).await;

        // エージェント別 MCP を接続する（Spec 02）。接続寿命は稼働に一致。
        // 読み込み失敗・接続失敗でも起動は止めない — 状態として保持され、
        // agent_mcp_status で読める（共通 MCP と同じ規律）。
        connect_agent_mcp(&self.shared, id).await;

        let (mailbox_tx, mailbox_rx) = mpsc::channel(self.shared.config.mailbox_capacity);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        // 受信箱を先に公開してからタスクを起こす。逆順だと、起動直後の
        // 送信が「稼働中なのに宛先が無い」で落ちる窓ができる。
        self.shared
            .mailboxes
            .write()
            .await
            .insert(id.clone(), mailbox_tx);

        {
            let mut world = self.shared.world.write().await;
            if let Ok(record) = world.agent_mut(id) {
                record.begin_run();
                record.last_error = None;
                // **履歴は消さない**（Spec 12 で変更。それ以前はここで clear していた）。
                //
                // 旧い規律は「起動は新しい会話の開始として扱う」で、会話を始め直す
                // 手段が他に無かった時期の代用だった。会話の寿命がセッションに
                // なった今、始め直しは「新規チャット」= 新しいセッションが担う。
                // ここで消すと、**再起動して開いた会話の履歴を、エージェントを
                // 起動した瞬間に捨てることになる** — 起動時に自動起動しない契約と
                // 組み合わさって、S1（続きから始められる）が原理的に成立しない。
            }
        }

        let shared = Arc::clone(&self.shared);
        let agent_id = id.clone();
        let join = tokio::spawn(async move {
            agent_loop(agent_id, mailbox_rx, shutdown_rx, shared).await;
        });

        tasks.insert(
            id.clone(),
            TaskHandle {
                shutdown: shutdown_tx,
                join,
            },
        );
        drop(tasks);

        self.shared.set_status(id, AgentStatus::Running).await;
        // **起動が届いて完了したことを 1 行残す。** これが無いと、
        // 「要求が届いていない」「届いたが返ってこない」「完了したが
        // 画面が古い」の 3 つが同じ無音に見える（#72 / #99 の同族）。
        note!(
            "agent started: agent={id} elapsed_ms={} reaped={reaped}",
            began.elapsed().as_millis(),
        );
        Ok(())
    }

    /// 飛行中のターンを協調的に打ち切る（Spec 10）。
    ///
    /// 切るのは**ターン**であってエージェントではない — 稼働は降ろさず、
    /// 会話も履歴も消えず、次の封筒は普通に処理される。検知は周回境界
    /// （次の LLM 呼び出しの前）なので、飛行中の呼び出し・実行中のツールは
    /// 完走してから止まる。
    ///
    /// 飛行中のターンが無ければ**何もしない**（出口 2c — 「今の仕事を止めて」に
    /// 仕事が無いのは成功であって失敗ではない。エラーも通知も出さない）。
    /// 冪等 — 二重に呼んでも計測の起点（最初の要求時刻）は動かず、
    /// 出口の行も 1 本のまま（書くのは切られたターン自身なので）。
    pub async fn interrupt_turn(&self, id: &AgentId) {
        // Spec 43 — この個体を進行役とする承認済みの波の実行者も切る（凍結 5。
        // 波の実行者はターンではないので `turns` の網に掛からない）。飛行中
        // ターンの有無より先に見る — ターンが無くても波だけ走っていることはある。
        for (agent, token) in self.shared.wave_runs.lock().await.values() {
            if agent == id {
                token.cancel();
            }
        }
        let handle = {
            let turns = self.shared.turns.lock().await;
            turns.get(id).map(Arc::clone)
        };
        let Some(handle) = handle else { return };
        Self::cancel_turn(id, &handle);
    }

    /// ターン 1 本のトークンを立てる（[`Self::interrupt_turn`] と「止めて送る」が共有する 1 実装）。
    ///
    /// **ハンドルを受け取る** — 個体の id から引き直すと、引くまでの間にターンが入れ替わっていたとき
    /// 別のターンを止める（「止めて送る」は差し込み口を封じたのと同じターンを止める必要がある）。
    fn cancel_turn(id: &AgentId, handle: &super::TurnHandle) {
        // 計測の起点は最初の要求。連打で上書きすると「要求から N 秒」が縮んで、
        // 検知の遅さ（Notes 2 の判断材料）が実際より小さく記録される。
        {
            let mut requested = handle.requested_at.lock().expect("await を跨がない");
            if requested.is_none() {
                *requested = Some(std::time::Instant::now());
            }
        }
        handle.token.cancel();
        note!("interrupt requested: agent={id} seq={}", handle.seq);
    }

    /// 村の飛行中ターンを全部打ち切る（Spec 10 P4）。
    ///
    /// [`Orchestrator::interrupt_turn`] を全員へ適用するだけの薄い皮 —
    /// **for 文であること自体が仕様**（独自の機構・独自の重複排除を持たない）。
    /// 冪等: 飛行中ターンが 1 つも無くても成功。進行役とワーカーが親子で
    /// 二重に切られても、出口の行は各ターンが検知時に 1 回書くだけなので
    /// 重複しない。
    pub async fn interrupt_all(&self) {
        let ids: Vec<AgentId> = self.shared.turns.lock().await.keys().cloned().collect();
        for id in ids {
            self.interrupt_turn(&id).await;
        }
        // 進行役に飛行中ターンが無い波の実行者もここで切る（Spec 43 凍結 5 —
        // 「全ターン停止」は承認済みの波も止める。上のループは turns に居る
        // 個体しか回らない）。
        for (_, token) in self.shared.wave_runs.lock().await.values() {
            token.cancel();
        }
    }

    /// エージェントを停止する。処理中の発話は完了を待つ。
    ///
    /// # Errors
    /// 稼働していない場合 [`CoreError::NotRunning`]。
    pub async fn stop_agent(&self, id: &AgentId) -> CoreResult<()> {
        let began = std::time::Instant::now();
        let handle = {
            let mut tasks = self.tasks.lock().await;
            tasks.remove(id).ok_or_else(|| CoreError::NotRunning {
                agent_id: id.to_string(),
            })?
        };

        // 飛行中のターンへ**最初に**割り込みを立てる（Spec 10 P5）。これが無いと、
        // 長いツールループの完走を下の join で最大 30 秒待つ。ステータスは
        // 不変条件 4 の但し書き側 — Running へ戻さず Stopping → Idle へ進む
        // （finish_interrupted はステータスに触れないので衝突しない）。
        // Stopping の通知より前に立てるのは順序の保証のため — 通知を見た側
        // （UI・テスト）が「割り込みはもう立っている」に依存できる。
        // 30 秒の上限は割り込みが効かない異常系の網としてそのまま残す。
        self.interrupt_turn(id).await;

        self.shared.set_status(id, AgentStatus::Stopping).await;
        // 受信箱を先に外し、停止処理中に新しい発話が積まれないようにする。
        self.shared.mailboxes.write().await.remove(id);
        // 承認待ちの印も外す（Spec 72 D5 (c)）— 受信箱が無い個体に「続けさせる」は届かない。
        self.shared.clear_approval_stopped_of(id);

        let _ = handle.shutdown.send(true);
        // 処理中の LLM 呼び出しが終わるのを待つ。無限には待たない。
        let joined = tokio::time::timeout(Duration::from_secs(30), handle.join)
            .await
            .is_ok();
        if !joined {
            // タイムアウトしてもタスクは自走を続けるが、受信箱は既に外れているので
            // 次のループで停止する。ここで abort しないのは前掲の理由による。
        }

        // 個別 MCP を畳む（**自分のエントリだけ**。同じコマンドを使う他
        // エージェントのプロセスは別 spawn なので巻き添えにならない）。
        if let Some(state) = self.shared.agent_mcp.write().await.remove(id) {
            state.manager.shutdown().await;
        }

        {
            let mut world = self.shared.world.write().await;
            if let Ok(record) = world.agent_mut(id) {
                record.end_run();
            }
        }
        self.shared.set_status(id, AgentStatus::Idle).await;
        // **`joined=false` が最も読みたい値**。停止が返っても古いタスクは
        // まだ走っており（割り込みの効かないツールを掴んでいる場合に起きる）、
        // その間に起動し直すと 2 つのループが同じ個体に居る窓ができる。
        note!(
            "agent stopped: agent={id} elapsed_ms={} joined={joined}",
            began.elapsed().as_millis(),
        );
        Ok(())
    }

    /// 全エージェントを停止する。アプリ終了時に呼ぶ。
    pub async fn shutdown(&self) {
        let ids: Vec<AgentId> = self.tasks.lock().await.keys().cloned().collect();
        for id in ids {
            let _ = self.stop_agent(&id).await;
        }
    }

    // ---- 配送 ---------------------------------------------------------------

    /// ユーザー発話をエージェントへ投入する。
    ///
    /// # Errors
    /// - 宛先が稼働していない場合 [`CoreError::NotRunning`]
    /// - 受信箱が飽和している場合 [`CoreError::MailboxFull`]
    pub async fn send_user_message(&self, to: &AgentId, content: &str) -> CoreResult<()> {
        self.send_user_message_broadcast(to, content, &[]).await
    }

    /// ユーザー発話を**同報の 1 通として**エージェントへ投入する。
    ///
    /// `co_recipients` は同報の全宛先（受信者自身を含む）。UI は宛先ごとに
    /// このメソッドを呼び、毎回同じリストを渡す。受信者のプロンプトには
    /// 「全員が既に受け取っている」という注記が入り、転送する理由を消す
    /// （同報の反響防止）。**宛先外のエージェントへは何も送られない** —
    /// 同報の存在自体、宛先本人たちしか知らない。
    ///
    /// 2 体未満のリストは単独宛と同義なので、注記は付かない。
    pub async fn send_user_message_broadcast(
        &self,
        to: &AgentId,
        content: &str,
        co_recipients: &[AgentId],
    ) -> CoreResult<()> {
        self.send_user_message_with_attachments(to, content, co_recipients, Vec::new())
            .await
    }

    /// 添付つきのユーザー発話を投入する（Spec 23 = 画像 / Spec 36 = 多モーダル）。
    ///
    /// 添付はここで検証して `{workspace}/attachments/` へ保存し、発話には
    /// **参照だけ**を載せる。上限は 1 発話 5 件・合計 12MB（Spec 73 D1 / D2）。
    ///
    /// # 門は 2 つあり、順序が意味を持つ（Spec 36 rev2）
    ///
    /// 1. **`carries`** — 宛先のワイヤがその種別を運べるか。**保存より前**に
    ///    見る。落ちたら保存も記録もせず、ターンも起こさない（計器 1 行だけ残る）
    /// 2. **`save` の検証** — 形式・サイズが条件を満たすか
    ///
    /// **1 が先なのは、運べない添付をディスクへ書く理由が無いから。**
    /// 逆にすると、拒否した添付のファイルが GC まで残る。
    ///
    /// # Errors
    /// - 件数・合計バイトの超過、検証に落ちる添付は [`CoreError::InvalidAttachment`]
    /// - 宛先のワイヤが運べない種別は [`CoreError::AttachmentNotCarried`]
    ///
    /// どちらも**何も書かず、発話も投入しない**。
    pub async fn send_user_message_with_attachments(
        &self,
        to: &AgentId,
        content: &str,
        co_recipients: &[AgentId],
        uploads: Vec<AttachmentUpload>,
    ) -> CoreResult<()> {
        self.send_user_message_full(to, content, co_recipients, uploads, &[], &[])
            .await
    }

    /// 添付と**会話の参照**（Spec 58）つきのユーザー発話を投入する。送信の入口の本体。
    ///
    /// `quote_ids` は利用者が入力欄の `@@` で選んだ発話 ID（完全形）。**運ぶのは ID だけ**
    /// で、写しを作るのはここ — フロントから本文を受け取る形にすると、検証できない
    /// 文字列が「サーヴァントの発話」という名札でプロンプトへ入る
    /// （`quote_reference_contract` 凍結 1）。
    ///
    /// # 参照の門は添付より前
    ///
    /// 参照の検査は**何も書かない**ので先に済ませる。添付の保存を先にすると、参照で
    /// 拒否した発話の添付ファイルが GC まで残る（上の「1 が先」と同じ理由）。
    ///
    /// # 再添付（Spec 73 D5）
    ///
    /// `attachment_refs` は会話ペインの「入力欄へ」で選んだ過去の添付の ID。**運ぶのは
    /// ID だけ**で、形式・寸法・ファイル名はリング（`Shared.log`）の利用者の発話から引く。
    /// ファイルは複製せず、通ったら mtime を更新して保持期間を延ばす（D6）。
    ///
    /// # 検査の順序（`attachment_contract` S73-5）
    ///
    /// 参照（Spec 58）→ 件数 → 再添付の解決 → `carries` → 合計バイト → 保存 → mtime。
    /// **どの段で断っても何も書かない。** 発話の添付の並びは新しく貼ったもの → 再添付。
    ///
    /// # Errors
    /// - 上の [`Self::send_user_message_with_attachments`] の 2 つ
    /// - 参照が無い・サーヴァント発でない・件数超過は [`CoreError::InvalidQuote`]
    /// - 再添付の ID が引けない・ファイルが消えている・件数や合計の超過は
    ///   [`CoreError::InvalidAttachment`]
    ///
    /// どれも**何も書かず、発話も投入しない**。
    pub async fn send_user_message_full(
        &self,
        to: &AgentId,
        content: &str,
        co_recipients: &[AgentId],
        uploads: Vec<AttachmentUpload>,
        quote_ids: &[String],
        attachment_refs: &[String],
    ) -> CoreResult<()> {
        self.send_user_message_with_skill(to, content, co_recipients, uploads, quote_ids, attachment_refs, None)
            .await
    }

    /// [`Self::send_user_message_full`] に、入力欄の `/名前` で呼んだスキルを足した送信の入口
    /// （Spec 83・`skills_contract` 9）。
    ///
    /// `skill` は名前だけで、**本文はここで読む**（画面が渡した本文はコアが検証できない — `@@` と同じ規律）。
    /// `content` は `/名前` を外した残りで、本文の `$ARGUMENTS` へ入る。宛先が選んでいない名前・
    /// 検査に落ちた名前は [`CoreError::InvalidSkill`] で、**何も書かず、発話も投入しない**。
    /// 門は参照と同じく添付の保存より前（どちらも何も書かない）。
    ///
    /// # Errors
    /// [`Self::send_user_message_full`] のものに加えて [`CoreError::InvalidSkill`]。
    #[allow(clippy::too_many_arguments)]
    pub async fn send_user_message_with_skill(
        &self,
        to: &AgentId,
        content: &str,
        co_recipients: &[AgentId],
        uploads: Vec<AttachmentUpload>,
        quote_ids: &[String],
        attachment_refs: &[String],
        skill: Option<&str>,
    ) -> CoreResult<()> {
        self.send_user_message_inner(to, content, co_recipients, uploads, quote_ids, attachment_refs, skill, false)
            .await
    }

    /// **止めて送る**（Spec 91 D3・`hard_stop` 9）。宛先が処理中なら今のターンを止め、発話を**次のターン**として送る。
    ///
    /// 引数と検査は [`Self::send_user_message_with_skill`] と同じ（同じ本体を通る）。違いは記録の後の 1 段だけ:
    ///
    /// 1. 送信の検査と受信箱の枠の確保（ここまでで断ったら、**何も止めない** — 送れなかったのにターンだけ失わない）
    /// 2. 今のターンの差し込み口を封じる（[`super::steer::SteerSlot::seal`]。先にふつうに送って待っている発話は
    ///    抜かない — ターンの終わりに `agent_loop` が回収し、残りとして先に走る）
    /// 3. トークンを立てる（■ と同じ範囲 = 宛先の今のターンと、そこから頼まれた子・承認済みの波）
    /// 4. 発話を受信箱へ入れる（差し込みには入らない。止まったターンの次のターンになり、予算も図の根も新しい）
    ///
    /// 宛先が処理中でなければ、ふつうの送信と同じ。
    ///
    /// # Errors
    /// [`Self::send_user_message_with_skill`] と同じ。
    #[allow(clippy::too_many_arguments)]
    pub async fn stop_and_send_user_message(
        &self,
        to: &AgentId,
        content: &str,
        co_recipients: &[AgentId],
        uploads: Vec<AttachmentUpload>,
        quote_ids: &[String],
        attachment_refs: &[String],
        skill: Option<&str>,
    ) -> CoreResult<()> {
        self.send_user_message_inner(to, content, co_recipients, uploads, quote_ids, attachment_refs, skill, true)
            .await
    }

    /// 送信の本体。`stop_first` が真なら「止めて送る」。
    #[allow(clippy::too_many_arguments)]
    async fn send_user_message_inner(
        &self,
        to: &AgentId,
        content: &str,
        co_recipients: &[AgentId],
        uploads: Vec<AttachmentUpload>,
        quote_ids: &[String],
        attachment_refs: &[String],
        skill: Option<&str>,
        stop_first: bool,
    ) -> CoreResult<()> {
        use crate::attachment::{ATTACHMENT_MAX_MESSAGE_BYTES, ATTACHMENT_MAX_PER_MESSAGE};

        // **参照が無ければリングを 1 回も読まない** — 使わない村の経路を変えない。
        let quotes = if quote_ids.is_empty() {
            Vec::new()
        } else {
            self.resolve_quotes(to, quote_ids).await?
        };
        // スキルの門（何も書かない）。**`skill` が無ければ何も読まない**。
        let invoked = match skill {
            Some(name) => Some(self.resolve_skill(to, name, content).await?),
            None => None,
        };
        // 同じ ID が 2 回並んだら 1 件にまとめてから数える（S73-1。参照と同じ順序）。
        let mut ref_ids: Vec<&str> = Vec::with_capacity(attachment_refs.len());
        for id in attachment_refs {
            if !ref_ids.contains(&id.as_str()) {
                ref_ids.push(id);
            }
        }
        let count = uploads.len() + ref_ids.len();
        if count > ATTACHMENT_MAX_PER_MESSAGE {
            return Err(CoreError::InvalidAttachment {
                reason: format!(
                    "1 つの発話に添付できるのは {ATTACHMENT_MAX_PER_MESSAGE} 件までです（{count} 件）"
                ),
            });
        }
        // 再添付の参照をリングから引き、ファイルが残っているかと大きさを見る（S73-5）。
        let mut reattached = Vec::with_capacity(ref_ids.len());
        let mut ref_bytes: u64 = 0;
        for id in &ref_ids {
            let attachment = self.find_reattachable(id).await?;
            let Some(len) = self.shared.attachments.stored_len(&attachment).await? else {
                return Err(CoreError::InvalidAttachment {
                    reason: "この添付は保持期間を過ぎて削除されました".to_owned(),
                });
            };
            ref_bytes += len;
            reattached.push(attachment);
        }
        // 宛先のワイヤがこの種別を運べるか（Spec 36 D2）。1 件ずつ見て、1 件でも
        // 運べなければ発話ごと断る（S73-3）。
        //
        // **添付が無ければテンプレートを 1 回も引かない** — 添付を使わない村の
        // 経路が 1 ミリも変わらないことが Goal（使わない人に払わせない）の機械側。
        if count > 0 {
            self.reject_uncarried_attachments(to, &uploads, &reattached)
                .await?;
        }
        // 合計バイト（S73-2）。新しく貼ったものは保存されるバイト = 受け取ったバイト。
        let total = uploads.iter().map(|u| u.bytes.len() as u64).sum::<u64>() + ref_bytes;
        if total > ATTACHMENT_MAX_MESSAGE_BYTES {
            return Err(CoreError::InvalidAttachment {
                reason: format!(
                    "1 つの発話の添付は合計 {} MB までです（{:.1} MB）",
                    ATTACHMENT_MAX_MESSAGE_BYTES / (1024 * 1024),
                    total as f64 / (1024.0 * 1024.0)
                ),
            });
        }
        // 受信箱の枠を、何かを書く前に取る（Spec 77 #12）。停止中・満杯ならここで断り、添付も
        // 発話も書かない。取った枠は最後の送信で使う。
        let permit = super::reserve_mailbox(&self.shared, to).await?;
        // 保存は発話の記録より**前**。検証に落ちたら発話ごと拒否する —
        // 「添付なしで送信されました」は、送った人の意図と黙って食い違う。
        let mut attachments = Vec::with_capacity(count);
        for upload in &uploads {
            attachments.push(
                self.shared
                    .attachments
                    .save(&upload.file_name, &upload.bytes)
                    .await?,
            );
        }
        // 再添付は保持期間を延ばす（D6）。**失敗しても送信は止めない** — 延びないだけで、
        // 今回のターンには影響しない。
        let now = std::time::SystemTime::now();
        for attachment in &reattached {
            if let Err(err) = self.shared.attachments.touch(attachment, now).await {
                note!(
                    "attachment touch failed: agent={to} id={} err={err}",
                    attachment.id
                );
            }
        }
        attachments.extend(reattached);
        // 2 件以上か再添付があるときだけ 1 行（S73-8）。添付 1 件の新しい発話では
        // ログが Spec 73 以前と変わらない。
        if count > 1 || !ref_ids.is_empty() {
            note!(
                "attachments: agent={to} count={count} bytes={total} refs={}",
                ref_ids.len()
            );
        }

        let mut message = AgentMessage::new(
            Endpoint::User,
            Endpoint::Agent { id: to.clone() },
            content,
            0,
        );
        message.attachments = attachments;
        message.quotes = quotes;
        message.skill = invoked;
        if co_recipients.len() >= 2 {
            message.co_recipients = co_recipients.to_vec();
        }
        // 因果の根の会話 = 送った時点で開いている会話（Spec 75 凍結 1）。この会話の写しが
        // この依頼の因果のすべての書き込み先になる — 処理中に会話を切り替えても動かない。
        let session = self.shared.open_ref();
        self.shared.record(message.clone(), &session).await;
        // 宛先がこの会話の、利用者が直接頼んだターンを処理中なら、そのターンの差し込み口へ入れる
        // （Spec 84・`steering_contract` 凍結 2）。**記録の後・受信箱へ送る前の 1 回だけ判定する** —
        // 会話は記録に使ったのと同じ `session`。入れば受信箱へは送らず、取った枠は落とす（枠は戻る）。
        // 新しい根（予算・因果）も作らない — 払うのは今のターンの財布。
        //
        // **「止めて送る」は差し込まない**（Spec 91・`hard_stop` 9）。口を封じてからトークンを立てる —
        // 封じるのと止めるのは同じハンドル（同じターン）に対して行う。ここまで来たら検査は全部通っている。
        let steered = if stop_first {
            let handle = self.shared.turns.lock().await.get(to).map(Arc::clone);
            let stopped = handle.is_some();
            if let Some(handle) = handle {
                if let Some(slot) = &handle.steer {
                    slot.seal();
                }
                Self::cancel_turn(to, &handle);
            }
            // この個体を進行役とする承認済みの波の実行者も切る（■ と同じ範囲。Spec 43 凍結 5）。
            for (agent, token) in self.shared.wave_runs.lock().await.values() {
                if agent == to {
                    token.cancel();
                }
            }
            // 本文は書かない。ふつうの送信では 1 行も出ない。
            note!(
                "stop and send: agent={to} stopped={} session={}",
                if stopped { "yes" } else { "no" },
                session.label(),
            );
            false
        } else {
            let turns = self.shared.turns.lock().await;
            turns
                .get(to)
                .and_then(|turn| turn.steer.as_ref())
                .is_some_and(|slot| slot.offer(&message, session.label()))
        };
        if steered {
            drop(permit);
            return Ok(());
        }
        // 因果の根 — 予算はここで生まれる（Spec 11）。同報は宛先ごとに
        // このメソッドが呼ばれるので、宛先ごとに独立した予算になる（契約どおり）。
        let budget = new_root_budget(&self.shared).await;
        // 利用者の発話は参加者を数えない — 自動要約は予定の発火だけの機能で、
        // 人が話している間に履歴を畳むのは「押していない操作」になる。
        // 利用者の発話は新しい根 — 計画の確認を開けない印は立てない（Spec 53）。
        // 図の根（Spec 80 凍結 2）。同報は宛先ごとに別の発話なので、別の根になる。
        let cause = crate::causal::Cause::root(&message.id);
        permit.send(super::Envelope::plain(
            message,
            budget,
            None,
            Vec::new(),
            false,
            session,
            cause,
        ));
        Ok(())
    }

    /// `/名前` のスキルを写しへ解決する（Spec 83・`skills_contract` 9）。宛先がそのスキルを選んでいて、
    /// 検査に通るときだけ。計器 `skill invoke:` を 1 行（名前と字数だけ。本文は出さない — #71）。
    async fn resolve_skill(
        &self,
        to: &AgentId,
        name: &str,
        arguments: &str,
    ) -> CoreResult<crate::model::InvokedSkill> {
        let selected = {
            let world = self.shared.world.read().await;
            world.agent(to)?.spec.skills.iter().any(|selected| selected == name)
        };
        let refused = |reason: String| {
            note!("skill invoke: to={to} outcome=refused");
            Err(CoreError::InvalidSkill { reason })
        };
        if !selected {
            return refused(format!("宛先のサーヴァントは `{name}` を選んでいません"));
        }
        let parsed = match self.shared.store.load_skill(name).await {
            Ok((parsed, _)) => parsed,
            Err(problem) => return refused(format!("`{name}` は使えない状態です（{problem:?}）")),
        };
        let text = crate::skills::expand_arguments(&parsed.body, arguments);
        note!(
            "skill invoke: to={to} name={name} chars={} arguments={} outcome=ok",
            text.chars().count(),
            parsed.body.contains("$ARGUMENTS")
        );
        Ok(crate::model::InvokedSkill { name: name.to_owned(), text })
    }

    /// 発話 ID の列を写しへ解決し、計器 `quote:` を 1 行出す（Spec 58 凍結 2・7）。
    ///
    /// 判断は [`crate::quote::resolve`] の 1 実装。ここが持つのはリングの読みと計器だけ。
    ///
    /// **計器は字数と件数だけ**（`failures.md` #71）— 写しの本文も表示名も出さない。
    /// `chars` は切り詰め後（プロンプトへ乗る量）。拒否した側にも 1 行出す —
    /// 「行が出ない」だけを証拠にすると、計器が空振りしている場合と区別できない（#90）。
    async fn resolve_quotes(
        &self,
        to: &AgentId,
        quote_ids: &[String],
    ) -> CoreResult<Vec<crate::model::QuotedMessage>> {
        let resolved = {
            let log = self.shared.log.read().await;
            crate::quote::resolve(&log, quote_ids)
        };
        match resolved {
            Ok(quotes) => {
                let escaped = {
                    let world = self.shared.world.read().await;
                    let name_of =
                        |id: &AgentId| world.agent(id).ok().map(|r| r.spec.name.clone());
                    // 数えるためだけに組む。言語は件数に効かない。
                    crate::quote::render(&quotes, &name_of, crate::world::Language::Ja).1
                };
                crate::note!(
                    "quote: to={to} count={} chars={} truncated={} escaped={escaped}",
                    quotes.len(),
                    crate::quote::shown_chars(&quotes),
                    quotes.iter().filter(|q| q.truncated).count(),
                );
                Ok(quotes)
            }
            Err(rejection) => {
                crate::note!(
                    "quote rejected: to={to} requested={} reason={}",
                    quote_ids.len(),
                    match rejection {
                        crate::quote::QuoteRejection::TooMany { .. } => "too_many",
                        crate::quote::QuoteRejection::NotFound => "not_found",
                        crate::quote::QuoteRejection::NotFromAgent => "not_from_agent",
                    }
                );
                Err(CoreError::InvalidQuote {
                    reason: rejection.reason(),
                })
            }
        }
    }

    /// 再添付の ID から、リングに残っている発話の添付の参照を引く（Spec 73 D5）。
    ///
    /// 画面が出す添付は `listMessages`（= このリング）から引いているので、押せる添付は
    /// 必ずここにある（Spec 58 の「候補の源は解決の源の部分集合」）。新しい側から探す。
    ///
    /// **送り手は閉じた許容で明示する**（Spec 76 S76-3 で 1 つ広げた）— 利用者の発話と、
    /// 生成画像の写しを付けたサーヴァントの返事。Spec 73 のときは利用者だけで、
    /// 「別の送り手が添付を持つようになった日に黙って渡し直せる形にしない」ために
    /// 明示していた。その日が来たので、広げる判断を契約に書いてから広げた。
    /// 外部依頼・System の発話は添付を持たないが、持つようになっても通さない。
    async fn find_reattachable(&self, id: &str) -> CoreResult<crate::attachment::Attachment> {
        let log = self.shared.log.read().await;
        log.iter()
            .rev()
            .filter(|message| matches!(message.from, Endpoint::User | Endpoint::Agent { .. }))
            .flat_map(|message| message.attachments.iter())
            .find(|attachment| attachment.id == id)
            .cloned()
            .ok_or_else(|| CoreError::InvalidAttachment {
                reason: "この添付はもう参照できません".to_owned(),
            })
    }

    /// 「どの接続先なら運べるか」を **`carries` の表から組み立てる**（Spec 36 D2）。
    ///
    /// **案内文に接続先の名前を書き下さない。** 書き下すと表を変えたときに
    /// 案内だけが古くなり、「送れないと言われたので Gemini にしたのに送れない」
    /// という形の嘘になる。表から引けば、表の改訂に案内が自動で追随する。
    fn carries_hint(
        kind: crate::attachment::AttachmentKind,
        language: crate::world::Language,
    ) -> String {
        let carriers: Vec<&str> = crate::llm::Provider::ALL
            .iter()
            .filter(|provider| provider.carries(kind))
            .map(|provider| provider.as_str())
            .collect();
        match (carriers.is_empty(), language) {
            (true, crate::world::Language::Ja) => {
                "この種別を運べる接続先はありません。".to_owned()
            }
            (true, crate::world::Language::En) => {
                "No connection can carry this kind of attachment.".to_owned()
            }
            (false, crate::world::Language::Ja) => format!(
                "運べるのは {} です。その接続先を使うサーヴァントへ送ってください。",
                carriers.join(" / ")
            ),
            (false, crate::world::Language::En) => format!(
                "It can be carried by {}. Send it to a servant using one of those.",
                carriers.join(" / ")
            ),
        }
    }

    /// 宛先のワイヤが運べない添付を、**保存より前に**断る（Spec 36 D2）。
    ///
    /// 判定は `carries` の 1 実装だけを読む。**形式の妥当性はここで見ない** —
    /// マジックとサイズは `AttachmentStore::save` の述語が持っており、同じ検査を
    /// 2 箇所に書くと片方だけ古くなる。形式が判らない添付はこの門を素通りし、
    /// `save` が断る（**種別が引けない以上、carries の問いが立たない**）。
    ///
    /// 計器 `attachment kind:` は**通った側にも出す** — 「行が出ない」だけを
    /// 証拠にすると、計器が空振りしている場合と区別できない（#90）。
    async fn reject_uncarried_attachments(
        &self,
        to: &AgentId,
        uploads: &[AttachmentUpload],
        reattached: &[crate::attachment::Attachment],
    ) -> CoreResult<()> {
        let provider = {
            let world = self.shared.world.read().await;
            let record = world.agent(to)?;
            world
                .template(&record.spec.model_template_id)?
                .effective_provider()
        };
        let language = self
            .shared
            .world
            .read()
            .await
            .language()
            .unwrap_or(crate::world::Language::Ja);

        // 新しく貼ったもの → 再添付の順。形式不明の upload は save の検証が断るので飛ばす。
        let kinds = uploads
            .iter()
            .filter_map(|upload| crate::attachment::detect_format(&upload.bytes))
            .map(|format| (format.kind(), "upload"))
            .chain(reattached.iter().map(|a| (a.kind(), "ref")));
        for (kind, source) in kinds {
            if provider.carries(kind) {
                note!(
                    "attachment kind: agent={to} kind={} provider={} outcome=ok source={source}",
                    kind.as_str(),
                    provider.as_str(),
                );
                continue;
            }
            note!(
                "attachment kind: agent={to} kind={} provider={} outcome=rejected source={source}",
                kind.as_str(),
                provider.as_str(),
            );
            return Err(CoreError::AttachmentNotCarried {
                kind: super::attachment_kind_label(kind, language).to_owned(),
                provider: provider.as_str().to_owned(),
                hint: Self::carries_hint(kind, language),
            });
        }
        Ok(())
    }

    // ---- 外部からの依頼（Spec 25） -------------------------------------------

    /// 外部の MCP クライアントからの依頼を窓口へ渡し、答えを待つ（Spec 25）。
    ///
    /// **オーケストレーションの機構は 1 つも増えない。** 外部の呼び出しは
    /// 構造的に「あるサーヴァントが別のサーヴァントへ `ask` する」のと同じで、
    /// [`deliver_and_wait`] をそのまま通る（待ち方も失敗の分類も既存のまま）。
    /// 増えるのは送り手が [`Endpoint::External`] であることだけ。
    ///
    /// # 因果の根
    ///
    /// 外部依頼は**予算の根の 3 種類目**（ユーザー発話 / 予定の発火 / これ）。
    /// hop は 0 から始まり、予算プールも新品になる。**だからこそ `max_hops` と
    /// トークンの天井は、扉を通る閉路を塞げない** — 塞ぐのは冒頭の同時 1 本の
    /// ゲートで、それが唯一の歯止め（`mcp_server_contract` 凍結 5）。
    ///
    /// # Errors
    /// - 窓口が未設定 [`CoreError::ExternalReceptionUnset`]
    /// - 窓口が削除済み [`CoreError::AgentNotFound`]
    /// - 窓口が停止中 [`CoreError::NotRunning`]
    /// - 別の外部依頼を処理中 [`CoreError::ExternalBusy`]
    pub async fn ask_external(&self, client: &str, message: &str) -> CoreResult<String> {
        // 分類は捨てる（`ask` と同じ）。**失敗も文字列で返る** — 相手が
        // 答えなかった・時間切れだったは会話の事実であって、扉の故障ではない。
        let (answer, _state) = self.ask_external_outcome(client, message).await?;
        Ok(answer)
    }

    /// [`Self::ask_external`] と同じ 1 通を送り、答えと**配送の結末**を返す（Spec 64 D10）。
    ///
    /// 扉（MCP サーバー）は結末を捨てて文字列だけを返す。`fuseforks-cli ask` は結末を
    /// 終了コードに写す（Answered / HandedOff = 0・NoAnswer / Undeliverable = 6・
    /// TimedOut = 7・Interrupted = 8・BudgetExhausted = 9）— コンテナや CI が日本語の
    /// 定型文を解析せずに結末を読めるようにする。**配送そのものは 1 つも変わらない。**
    ///
    /// # Errors
    /// [`Self::ask_external`] と同じ。
    pub async fn ask_external_outcome(
        &self,
        client: &str,
        message: &str,
    ) -> CoreResult<(String, crate::plan::PlanTaskState)> {
        // D7 — 同時 1 本。**待たずに即断る**（待つと閉路のデッドロックが
        // ask_timeout ぶん居座り、呼ぶ側からは「重い依頼」と区別が付かない）。
        // permit はこの関数を抜けるまで握る = 答えが返るまで次を通さない。
        let _permit = self
            .shared
            .external_gate
            .try_acquire()
            .map_err(|_| CoreError::ExternalBusy)?;

        let to = {
            let world = self.shared.world.read().await;
            let Some(to) = world.reception().cloned() else {
                return Err(CoreError::ExternalReceptionUnset);
            };
            // 窓口が削除されていれば「見つからない」を返す。**「未設定」へ
            // 畳まない** — 設定し直すのと初めて設定するのでは人の次の手が違う。
            world.agent(&to)?;
            to
        };
        // 停止中は黙って待たない（S6）。受信箱の有無が稼働の判定
        // （「ここに居る = 送信できる」の不変条件）。
        if !self.shared.mailboxes.read().await.contains_key(&to) {
            return Err(CoreError::NotRunning {
                agent_id: to.to_string(),
            });
        }

        // 自己申告の名乗りはここで 1 回だけ正規化する。**プロンプトへ入る前**で
        // なければ意味がない（`mcp_server_contract` 凍結 6）。
        let from = Endpoint::External {
            client: crate::world::normalize_client_name(client),
        };
        let budget = new_root_budget(&self.shared).await;
        // 根の会話 = 受けた時点で開いている会話（Spec 75 凍結 1）。外部依頼に会話を選ばせる口は作らない。
        let session = self.shared.open_ref();
        // 因果の根なので親トークンを持たない。打ち切りは既存の
        // `interrupt_turn` / `interrupt_all` が窓口のターンに効く。
        let cancel = tokio_util::sync::CancellationToken::new();
        let outcome = deliver_and_wait(
            &self.shared,
            &from,
            &to,
            message,
            0,
            &cancel,
            budget.as_ref(),
            // 外部依頼は予定ではないので参加者を数えない（自動要約の対象外）。
            None,
            // 新しい因果の根 = 空の連鎖（Spec 44 凍結 2。閉路は D7 の busy が塞ぐ）。
            &[],
            // 図の根（Spec 80 凍結 2）。外部依頼は利用者の発話・予定の発火と並ぶ 3 つ目の根。
            &crate::causal::Origin::Root,
            // 外部依頼は新しい根 — 計画の確認を開けない印は立てない（Spec 53）。
            false,
            &session,
        )
        .await;
        Ok(outcome)
    }

    // ---- 予定（Spec 07） -----------------------------------------------------
}
