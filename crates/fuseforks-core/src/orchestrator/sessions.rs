//! 会話の持ち替え（Spec 12）。新規チャット・開き直し・分岐・要約。
//!
//! **`orchestrator` の子モジュールなので、親の private がそのまま見える** —
//! 可視性を緩める必要は無い（Rust では private アイテムは宣言したモジュールと
//! その子孫から見える）。`use super::*` にしているのは、切り出しのたびに
//! use を積み直すと差分が「移動」に見えなくなるため。

use super::*;

impl Orchestrator {
    /// 会話をリセットする（新規チャット。Spec 03 → **Spec 12 で改訂**）。
    ///
    /// **捨てるのではなく、今の会話を閉じて新しい会話を開く。** 前の会話は
    /// ディスクに残り、一覧から戻れる。UI の「新規チャット」という名前は残す
    /// （利用者の語彙を変えない）。
    ///
    /// 消すのは `Shared.log` と各エージェントの `history` の**2 つだけ** —
    /// 稼働状態・累積統計・Memory.md・エージェント別 MCP 接続はすべて維持
    /// する（リセットするのは「会話」であって「エージェント」ではない）。
    ///
    /// 飛行中のターンは止めない。**保存先のある村では**、その答えは依頼した会話へ書かれ、
    /// 新しい会話には載らない（Spec 75 凍結 1 — Spec 03 の案 A の「白紙化の直後に飛行中だった
    /// 発話 1 件が載るのは仕様」は覆した）。**保存先の無い村では**会話の単位が無いので、
    /// 白紙にしたログへそのまま載る（案 A のまま）。
    ///
    /// **保存先が開けていない村では、改訂前の挙動のまま**メモリを白紙にして
    /// [`CoreEvent::ConversationCleared`] だけを出す。保存できないことは、
    /// 新規チャットを使えなくする理由にならない。
    ///
    /// # Errors
    /// 保存先への書き込みに失敗した場合。
    pub async fn reset_conversation(&self) -> CoreResult<()> {
        if self.shared.sessions.is_none() {
            self.shared.log.write().await.clear();
            self.shared.world.write().await.clear_histories();
            // 保存先の無い村でも、前の会話の引数と出力は持ち続けない（Spec 57）。
            self.shared.tool_calls_lock().clear();
            // 承認待ちの印も外す（Spec 72 D5 (d)）。**保存先の無い村だけ** — 会話の単位が無く、
            // 白紙にした会話へ「続けてください」を届けないため。保存先のある村は印を会話ごとに
            // 持つので外さない（Spec 75 凍結 5）。
            self.shared.clear_all_approval_stopped();
            self.shared.emit(CoreEvent::ConversationCleared);
            return Ok(());
        }
        self.create_session().await.map(|_| ())
    }

    // ---- セッション（Spec 12 — 会話の永続化） -------------------------------

    /// いま開いている会話の ID。保存先が開けていない村では空文字。
    pub fn current_session(&self) -> String {
        self.shared.current_session()
    }

    /// 保存されている会話の一覧（`updatedAt` の新しい順）。
    ///
    /// # Errors
    /// 保存先が開けていない、または読み込みに失敗した場合。
    pub async fn list_sessions(&self) -> CoreResult<Vec<SessionSummary>> {
        self.sessions()?.list_sessions()
    }

    /// 新しい会話を開く。今の会話は閉じるだけで、消えない。
    ///
    /// **処理中でも開ける**（Spec 75 凍結 11 — 開き直し・分岐も同じ）。飛行中だった答えは
    /// 依頼した会話へ書かれ、新しい会話には載らない（凍結 1。Spec 03 の案 A の
    /// 「新しい空の会話に載るのは許容」は覆した）。
    ///
    /// # Errors
    /// 保存先が開けていない、または書き込みに失敗した場合。
    pub async fn create_session(&self) -> CoreResult<String> {
        let session_id = self.sessions()?.create_session(None)?;
        self.switch_to(&session_id).await?;
        Ok(session_id)
    }

    /// 保存されている会話を開き直す。
    ///
    /// # Errors
    /// 保存先が開けていない、会話が存在しない、または読み込みに失敗した場合。
    ///
    /// **処理中でも開ける**（Spec 75 凍結 11）— 処理の書き込みは根の会話へ行くので、
    /// 開いた会話へ無関係な答えは混ざらない。
    pub async fn resume_session(&self, session_id: &str) -> CoreResult<()> {
        if self.sessions()?.session_meta(session_id)?.is_none() {
            return Err(CoreError::SessionNotFound(session_id.to_owned()));
        }
        self.switch_to(session_id).await
    }

    /// 最後に更新された会話を開き直す。1 件も無ければ新しく作る。
    ///
    /// # Errors
    /// 保存先が開けていない、または読み書きに失敗した場合。処理中でも開ける（Spec 75 凍結 11）。
    pub async fn continue_latest(&self) -> CoreResult<String> {
        let store = self.sessions()?;
        let session_id = match store.latest_session()? {
            Some(id) => id,
            None => store.create_session(None)?,
        };
        self.switch_to(&session_id).await?;
        Ok(session_id)
    }

    /// 分岐できる地点（その会話のユーザー発話）を古い順で返す。
    ///
    /// # Errors
    /// 保存先が開けていない、会話が存在しない、または読み込みに失敗した場合。
    pub async fn list_fork_points(&self, session_id: &str) -> CoreResult<Vec<ForkPoint>> {
        self.sessions()?.fork_points(session_id)
    }

    /// 会話の名前を書き換え、書いた結果の表題を返す（Spec 79 D3）。空なら自動の表題へ戻す。
    ///
    /// **処理中でも通す** — 書くのはメタだけで、参照の表に触らない。`updatedAt` は変えない。
    ///
    /// # Errors
    /// 保存先が開けていない、名前が検査に落ちた（[`CoreError::InvalidSessionTitle`]）、
    /// 会話が存在しない、または書き込みに失敗した場合。
    pub async fn rename_session(&self, session_id: &str, title: &str) -> CoreResult<String> {
        self.sessions()?.rename_session(session_id, title)
    }

    /// 処理の残っている会話の ID（Spec 79 D5 — 会話一覧の「処理中」の印）。
    ///
    /// 材料は [`Self::delete_session`] が `SESSION_BUSY` を判定するのと同じ参照の表。
    /// 写しはその時点のもので、削除の可否は今どおり削除の側が決める。保存先の無い村は空。
    pub fn busy_sessions(&self) -> Vec<String> {
        if self.shared.sessions.is_none() {
            return Vec::new();
        }
        self.shared.session_refs.live_ids()
    }

    /// 会話一覧のプレビュー（Spec 79 D6）— 末尾から System 以外の発話を
    /// [`PREVIEW_MESSAGES`](crate::session_store::PREVIEW_MESSAGES) 件、古い順で。
    ///
    /// 開いている会話も保存先から読む（メモリの会話ログと保存先の末尾は同じ）。
    ///
    /// # Errors
    /// 保存先が開けていない、会話が存在しない、または読み込みに失敗した場合。
    pub async fn session_preview(&self, session_id: &str) -> CoreResult<Vec<AgentMessage>> {
        self.sessions()?
            .tail_utterances(session_id, crate::session_store::PREVIEW_MESSAGES)
    }

    /// 会話を `at_seq` **まで含めて**複製し、複製した側を開く。元は不変のまま残る。
    ///
    /// # Errors
    /// 保存先が開けていない、分岐元が存在しない、または書き込みに失敗した場合。
    /// 処理中でも分岐できる（Spec 75 凍結 11）— 分岐元の処理の答えは分岐元へ書かれる。
    pub async fn fork_session(&self, session_id: &str, at_seq: u64) -> CoreResult<String> {
        let forked = self.sessions()?.fork_session(session_id, at_seq)?;
        self.switch_to(&forked).await?;
        Ok(forked)
    }

    /// 会話を消す。
    ///
    /// **開いている会話を消した場合は、次の会話へ切り替える**（無ければ新規を作る）。
    /// 消したまま開きっぱなしにすると、以後の発話が行き先の無いセッションへ
    /// 書かれ続ける。
    ///
    /// **その会話に処理が残っていれば消さない**（Spec 75 凍結 11。開いているかを問わない）—
    /// 処理はその会話への参照を持ち、答えをその会話へ書く。判定と削除は参照の表の lock を
    /// 握ったまま行い、判定の後に新しい参照が発行される窓を作らない。
    ///
    /// **その会話で止まった承認待ちの印は、消すときに外す**（凍結 5 の追補）。印は処理ではない
    /// （ターンは閉じている）ので削除を断る理由にならないが、残すと承認画面に消えた会話の
    /// 「開く」が出て、続行がその会話へ書かれる。外すのも参照の表の lock の下 — 続行が
    /// 印を読んでから参照を取るまでの間に消された場合は、続行の側が印を確かめ直す
    /// （[`Orchestrator::resume_after_approval`]）。
    ///
    /// # Errors
    /// 保存先が開けていない、その会話に処理が残っている（[`CoreError::SessionBusy`]）、
    /// または書き込みに失敗した場合。
    pub async fn delete_session(&self, session_id: &str) -> CoreResult<()> {
        let store = self.sessions()?;
        // 「開いているか」の判定から削除まで `switch_gate` の read を握る（Spec 77 #13）。握らないと、
        // 開く側（`open_session` は write の下で保存先を読み、`world` を待ってから差し替える）が
        // 読み終えた後にこの会話を消し、開いている会話が消えた会話を指す。開く側が先に走った
        // なら、ここで「開いている」と判定して移ってから消す。後に走ったなら、保存先に会話が
        // 無いので開く側が `SessionNotFound` で断る。
        let _gate = loop {
            let gate = self.shared.switch_gate.read().await;
            if session_id != self.shared.current_session() {
                break gate;
            }
            // 開いている会話を消すなら、先に次の会話へ移る — 移った後は新しい根がこの会話を
            // 取らない。移ってから処理が残っていると分かったら、移ったまま消さずに断る。
            // 移るのは write を取るので、read を放してから。移った後にもう一度開かれていたら
            // （別の操作が開き直した）、また移る。
            drop(gate);
            self.ensure_unreferenced(session_id)?;
            let next = match store.latest_session_except(session_id)? {
                Some(id) => id,
                None => store.create_session(None)?,
            };
            self.switch_to(&next).await?;
        };
        match self
            .shared
            .session_refs
            .when_unreferenced(session_id, || {
                let deleted = store.delete_session(session_id);
                if deleted.is_ok() {
                    self.shared.clear_approval_stopped_in(session_id);
                    // 依頼文の頭を作業状況の盤に残さない（Spec 88 凍結 8）。
                    self.shared.activity_lock().remove_session(session_id);
                }
                deleted
            })
        {
            Ok(result) => result,
            Err(refs) => {
                crate::note!("session busy: session={session_id} refs={refs}");
                Err(CoreError::SessionBusy {
                    session_id: session_id.to_owned(),
                    refs,
                })
            }
        }
    }

    /// その会話に処理が残っていないか（先に断るための確かめ。削除そのものは
    /// [`SessionRefs::when_unreferenced`](super::SessionRefs) が lock の下でもう一度確かめる）。
    fn ensure_unreferenced(&self, session_id: &str) -> CoreResult<()> {
        match self.shared.session_refs.when_unreferenced(session_id, || ()) {
            Ok(()) => Ok(()),
            Err(refs) => {
                crate::note!("session busy: session={session_id} refs={refs}");
                Err(CoreError::SessionBusy {
                    session_id: session_id.to_owned(),
                    refs,
                })
            }
        }
    }

    /// いまの会話を要約して続ける（Spec 12 P4）。要約できたエージェント数を返す。
    ///
    /// **人が押したときだけ走る。** 自動では要約しない — 要約は LLM 呼び出し
    /// = トークンで、Spec 11 の天井と競合する（自動で仕事を増やす機構は入れない、
    /// という Replan 不採用と同じ規律）。
    ///
    /// **対象は稼働中のサーヴァントだけ。** 要約の目的は以後のプロンプトを短くする
    /// ことで、停止中の個体には以後のターンが無い。それでも呼べば、参加していない
    /// 個体のぶんまで押した人がトークンを払うことになる。履歴は停止しても消えない
    /// ので、起動してから押せばそのとき要約される。
    ///
    /// 稼働中のエージェントごとに 1 回ずつ呼び、`summary` レコードを追加して**その
    /// エージェントの履歴を畳む**。要約は履歴の席を持たず、次のターンの可変文脈へ
    /// 差される（#45 との衝突を避けるため）。**元のレコードは消さない** —
    /// 要約の品質が悪かったときに、書き出しから元の往復を読み戻せる。
    ///
    /// **飛行中のターンがあっても拒まない。** 飛行中のターンはそのターンの
    /// `sent_user_turn` を既に組み終えており、完了時に積む `exchange` は要約が
    /// 覆う `coversUpToSeq` より後の seq を取る。畳んだ履歴の上に 1 往復が乗るだけで、
    /// 復元しても同じ形になる。要約の LLM を待つ**間**に終わった往復も、畳むときに残す
    /// （畳むのは写しの分だけ — Spec 77 #11）。
    ///
    /// # Errors
    /// 保存先が開けていない、または保存に失敗した場合。**個々のエージェントの
    /// 要約が失敗しても全体は失敗させない**（その相手の履歴は畳まずに残す —
    /// 要約に失敗した代償が履歴の喪失になるのは最悪の交換）。
    pub async fn summarize_session(&self) -> CoreResult<usize> {
        // 本体は Shared に置いてある。予定の完了後の自動要約（Spec 28 の
        // `summarizeAfter`）が Orchestrator を持たない場所から呼ぶ必要があり、
        // **同じ規律を 2 箇所に書かない**ために下ろした。
        self.sessions()?;
        // 人が押した要約は、押した時点で開いている会話に結び付ける（Spec 75 凍結 7）。
        let session = self.shared.open_ref();
        self.shared.summarize_agents(&session, None).await
    }

    /// 会話を JSONL で書き出し、書いたレコード数を返す。
    ///
    /// 読める出口は機構の一部（この企画の診断は grep に依存している）。
    ///
    /// **ID は名前の規則（英数字・`-`・`_`）を通るものだけ**（2026-10-30 の監査 5）。GUI は
    /// `exports/{session_id}.jsonl` を組むので、`..` を含む ID は exports の外を指せる。保存先の
    /// 存在の照会より前に、ディスクに触らず名指しで拒む（`UnsafeIdentifier`）。
    ///
    /// # Errors
    /// ID が規則の外、保存先が開けていない、会話が存在しない、または書き出しに失敗した場合。
    pub async fn export_session(
        &self,
        session_id: &str,
        dest: impl AsRef<std::path::Path>,
    ) -> CoreResult<u64> {
        if !crate::model::is_safe_identifier(session_id) {
            return Err(CoreError::UnsafeIdentifier {
                value: session_id.to_owned(),
            });
        }
        self.sessions()?.export_session_to_file(session_id, dest)
    }

    /// 統計（Spec 39 D3）— **集める → `aggregate`** の 2 段。
    ///
    /// I/O はここまで: `session` なら 1 会話の、`all` なら `list_sessions()` の全会話の
    /// `records()` を読み、`Record::Turn` だけを `(session_id, TurnRecord)` に集める。
    /// 畳むのは [`crate::stats::aggregate`]（純関数・時計を読まない）。
    /// `sessions.redb` は村に 1 ファイルなので、`all` でも開くファイルは 1 つ。
    ///
    /// 存在しない会話は `SessionNotFound`。**この版より前の会話は `Turn` を持たない**ので
    /// `scope_meta.recorded_since = None` で返る — 呼び出し側は 0 の表を出さない（D6）。
    ///
    /// # Errors
    /// 保存先が開けていない、会話が存在しない、または読み込みに失敗した場合。
    pub async fn session_stats(&self, scope: crate::stats::StatsScope) -> CoreResult<crate::stats::StatsReport> {
        use crate::session_store::Record;
        let store = self.sessions()?;
        let sessions: Vec<SessionSummary> = match &scope {
            crate::stats::StatsScope::Session { session_id } => {
                let meta = store
                    .session_meta(session_id)?
                    .ok_or_else(|| CoreError::SessionNotFound(session_id.clone()))?;
                vec![SessionSummary {
                    id: session_id.clone(),
                    meta,
                }]
            }
            crate::stats::StatsScope::All { .. } => store.list_sessions()?,
        };
        let mut turns = Vec::new();
        let mut assists = Vec::new();
        let mut next_steps = Vec::new();
        for session in &sessions {
            next_steps.extend(store.next_steps(&session.id)?);
            for (_, record) in store.records(&session.id)? {
                match record {
                    Record::Turn(turn) => turns.push((session.id.clone(), *turn)),
                    Record::Assist(assist) => assists.push(*assist),
                    _ => {}
                }
            }
        }
        let assist = crate::stats::aggregate_assist(&assists, &scope);
        let next_steps = crate::stats::aggregate_next_steps(&next_steps, &scope);
        let mut report = crate::stats::aggregate(&turns, &sessions, scope);
        report.assist = assist;
        report.next_steps = next_steps;
        // **金額はここで足す**（Spec 41）。`aggregate` は純関数で村を知らないが、
        // 単価は `ModelTemplate` に住む。**引けなかった行は合計から外れ、外れたことが
        // `priced_rows` / `priced_tokens` に出る** — 部分合計が全体に見えないように。
        let templates = self.shared.world.read().await.templates();
        // **AI 下書き補助と次の候補の行も同じ規則で金額へ入れる**（Spec 63 D10・Spec 90 S90-10）。
        let rows = report
            .by_agent
            .iter()
            .map(|r| (r.model.as_str(), &r.slice))
            .chain(report.assist.rows.iter().map(|r| (r.model.as_str(), &r.slice)))
            .chain(report.next_steps.rows.iter().map(|r| (r.model.as_str(), &r.slice)));
        let summary = crate::pricing::summarize(rows, |model| {
            templates
                .iter()
                .find(|t| t.model == model)
                .map(|t| {
                    (
                        crate::pricing::Rates {
                            input: t.input_per_mtok,
                            output: t.output_per_mtok,
                            cache_read: t.cache_read_per_mtok,
                            cache_write: t.cache_write_per_mtok,
                            cache_write_1h: t.cache_write_1h_per_mtok,
                        },
                        t.pricing_as_of.clone(),
                    )
                })
        });
        // **1 行も引けなければ `None`** — 画面は金額の行そのものを出さない（0 と書かない）。
        report.cost = (!summary.is_empty()).then_some(summary);
        Ok(report)
    }

    /// 1 会話の `Record::Turn` を `(seq, TurnRecord)` で集める（Spec 80 凍結 10 — 1 つの根の全ターンは
    /// 同じ会話にある）。存在しない会話は `SessionNotFound`。
    fn session_turns(&self, session_id: &str) -> CoreResult<Vec<(u64, crate::session_store::TurnRecord)>> {
        let store = self.sessions()?;
        if store.session_meta(session_id)?.is_none() {
            return Err(CoreError::SessionNotFound(session_id.to_owned()));
        }
        Ok(store
            .records(session_id)?
            .into_iter()
            .filter_map(|(seq, record)| match record {
                crate::session_store::Record::Turn(turn) => Some((seq, *turn)),
                _ => None,
            })
            .collect())
    }

    /// 会話の中の図の根（Spec 80 D4 — 画面が根の発話にアイコンを出すかを決める材料）。
    ///
    /// # Errors
    /// 保存先が開けていない、会話が存在しない、または読み込みに失敗した場合。
    pub fn causal_roots(&self, session_id: &str) -> CoreResult<Vec<crate::causal::CausalRoot>> {
        Ok(crate::causal::roots(&self.session_turns(session_id)?))
    }

    /// 1 依頼の因果の図（Spec 80 D4）。**ターンの事実は記録から**組み、表示名と単価は今の村から添える。
    /// 根に属するターンが無ければ空の行で返す。
    ///
    /// # Errors
    /// 保存先が開けていない、会話が存在しない、または読み込みに失敗した場合。
    pub async fn causal_timeline(
        &self,
        session_id: &str,
        root_id: &str,
    ) -> CoreResult<crate::causal::TimelineView> {
        let turns = self.session_turns(session_id)?;
        let timeline = crate::causal::build_timeline(&turns, root_id);
        let world = self.shared.world.read().await;
        let templates = world.templates();
        Ok(crate::causal::decorate(
            timeline,
            |id| {
                world
                    .agent(&AgentId::from(id))
                    .map_or_else(|_| id.to_owned(), |record| record.spec.name.clone())
            },
            |model| {
                templates.iter().find(|t| t.model == model).map(|t| crate::pricing::Rates {
                    input: t.input_per_mtok,
                    output: t.output_per_mtok,
                    cache_read: t.cache_read_per_mtok,
                    cache_write: t.cache_write_per_mtok,
                    cache_write_1h: t.cache_write_1h_per_mtok,
                })
            },
        ))
    }

    /// 保存先を借りる。開けていなければ、直し方を添えて失敗を返す。
    fn sessions(&self) -> CoreResult<&SessionStore> {
        self.shared
            .sessions
            .as_ref()
            .ok_or_else(|| CoreError::SessionStore {
                path: self
                    .shared
                    .store
                    .root()
                    .join("sessions.redb")
                    .display()
                    .to_string(),
                operation: "開く",
                reason: "起動時に開けませんでした（起動ログの WARN 行に理由が出ています）"
                    .to_owned(),
            })
    }

    /// メモリ上の会話を差し替えて、指定した会話を開いた状態にする。
    ///
    /// 処理順は契約で固定: **log クリア → history クリア → 復元 →
    /// `conversationCleared` → `sessionSwitched`**。
    /// `conversationCleared` を出さない選択は採らない — 会話ペインを空にする
    /// 指示はこれが唯一の経路で、意味を変えると既存 UI が誤動作する。
    async fn switch_to(&self, session_id: &str) -> CoreResult<()> {
        // 本体は Shared に置いてある。予定の発火（Spec 28 の `sessionMode: fresh`）
        // が Orchestrator を持たずに切り替える必要があり、**同じ規律を 2 箇所に
        // 書かないため**に下ろした。
        self.shared.open_session(session_id).await
    }
}
