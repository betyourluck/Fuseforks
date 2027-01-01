//! TypeScript 側が送出する JSON が、Rust 側の型でそのまま受かることを固定するテスト。
//!
//! `apps/gui-tauri/src/types.ts` と `crates/fuseforks-core/src/model.rs` は手で同期させる
//! 契約になっている（`data_contract.yaml` 参照）。この二言語の境界は型検査が届かないため、
//! **フロントが実際に組み立てるリテラルをそのまま貼って**デシリアライズを試す。
//!
//! ここに貼る JSON は推測で書かず、TS 側の実装から機械的に写すこと。

use fuseforks_core::llm::{Effort, Provider};
use fuseforks_core::model::{
    AgentId, AgentMessage, AgentRole, AgentRoleDefaults, AgentSnapshot, AgentSpec, AgentStatus,
    CredentialSource, Endpoint, ModelTemplate,
};

/// 直列化されたキー集合を並べ替えて返す。
fn wire_keys<T: serde::Serialize>(value: &T) -> Vec<String> {
    let json = serde_json::to_value(value).expect("直列化できること");
    let mut keys: Vec<String> = json
        .as_object()
        .expect("オブジェクトであること")
        .keys()
        .cloned()
        .collect();
    keys.sort();
    keys
}

/// ワイヤに出るフィールド集合を固定する。
///
/// **このテストが落ちたら、まず `apps/gui-tauri/src/types.ts` を直すこと。**
/// 型検査は二言語の境界に届かないので、フィールドを増減しても TS 側は黙って古いままになる。
/// ここで落として「TS も見ろ」と強制するのが目的で、期待値の更新だけして通すのは
/// このテストの意味を消す行為（failures.md #9 と同じ形）。
/// 計画の確認を飛ばすスイッチの変化（Spec 53）のワイヤ形。
///
/// **落ちたら `types.ts` の `CoreEvent` の `planReviewBypassChanged` を直すこと**
/// （画面は `on` だけを読む。欄名が変わると、スイッチを押しても帯の表示が追従しない）。
#[test]
fn plan_review_bypass_event_wire_is_frozen() {
    let event = fuseforks_core::event::CoreEvent::PlanReviewBypassChanged { on: true };
    assert_eq!(
        serde_json::to_value(&event).unwrap(),
        serde_json::json!({ "type": "planReviewBypassChanged", "on": true }),
    );
}

/// コマンドの承認モードの変化（Spec 61）のワイヤ形。
///
/// **落ちたら `types.ts` の `RunApproval` と `CoreEvent` の `runApprovalChanged` を直すこと**
/// （値の綴りは IPC の引数と `localStorage` の保存値にも使っている。変わると、覚えた
/// モードが起動時に「知らない値」として捨てられ、黙って承認が必要へ戻る）。
#[test]
fn run_approval_event_wire_is_frozen() {
    use fuseforks_core::command::RunApproval;
    for (mode, wire) in [
        (RunApproval::Required, "required"),
        (RunApproval::AutoApprove, "auto_approve"),
        (RunApproval::NoApproval, "no_approval"),
    ] {
        let event = fuseforks_core::event::CoreEvent::RunApprovalChanged { mode };
        assert_eq!(
            serde_json::to_value(&event).unwrap(),
            serde_json::json!({ "type": "runApprovalChanged", "mode": wire }),
        );
        assert_eq!(mode.label(), wire, "ログの mode= と IPC の綴りを揃える");
    }
}

/// 目標が変わった知らせ（Spec 92 P4）のワイヤ形。**落ちたら `types.ts` の `CoreEvent` の `goalChanged` と
/// `GoalNotice` を直すこと。** `notice` は画面が OS の通知の文を選ぶ鍵（`lib/osNotice.ts`）。
#[test]
fn goal_changed_event_wire_is_frozen() {
    use fuseforks_core::goal::GoalNotice;
    let wire = [
        (None, serde_json::Value::Null),
        (Some(GoalNotice::Proposed), "proposed".into()),
        (Some(GoalNotice::MemoFull), "memo_full".into()),
        (Some(GoalNotice::Achieved), "achieved".into()),
        (Some(GoalNotice::StoppedBudget), "stopped_budget".into()),
        (Some(GoalNotice::StoppedDeadline), "stopped_deadline".into()),
    ];
    for (notice, expected) in wire {
        let event = fuseforks_core::event::CoreEvent::GoalChanged {
            goal_id: "g1".into(),
            title: "移行".into(),
            owner: AgentId::from("agent_1"),
            notice,
        };
        assert_eq!(
            serde_json::to_value(&event).unwrap(),
            serde_json::json!({
                "type": "goalChanged",
                "goalId": "g1",
                "title": "移行",
                "owner": "agent_1",
                "notice": expected,
            }),
        );
    }
}

/// 目標の案が変わった知らせ（Spec 93）のワイヤ形。**落ちたら `types.ts` の `goalSuggestionsChanged` を直すこと。**
/// `notice` は新しく記録したときだけ `suggested`（置き換え・承認・却下では `null` = 通知を鳴らさない）。
#[test]
fn goal_suggestions_changed_event_wire_is_frozen() {
    use fuseforks_core::event::{CoreEvent, GoalSuggestionNotice};
    for (notice, expected) in
        [(None, serde_json::Value::Null), (Some(GoalSuggestionNotice::Suggested), "suggested".into())]
    {
        let event = CoreEvent::GoalSuggestionsChanged { agent_id: "agent_1".into(), title: "移行".into(), notice };
        assert_eq!(
            serde_json::to_value(&event).unwrap(),
            serde_json::json!({
                "type": "goalSuggestionsChanged",
                "agentId": "agent_1",
                "title": "移行",
                "notice": expected,
            }),
        );
    }
}

/// 承認待ちの印（Spec 72 D5）のワイヤ形。**落ちたら `types.ts` の `CoreEvent` の
/// `approvalStopped` を直すこと。** `stopped` は立った（真）/ 外れた（偽）で、画面は
/// どちらでも承認画面を取り直す — 偽が来ないと「続けさせる」を押した直後も押せるまま残る。
#[test]
fn approval_stopped_event_wire_is_frozen() {
    for stopped in [true, false] {
        // `sessionId` は Spec 75 凍結 5（印は（個体, 会話）で持つ）。
        let event = fuseforks_core::event::CoreEvent::ApprovalStopped {
            agent_id: AgentId::from("agent_1"),
            stopped,
            session_id: "s1".into(),
        };
        assert_eq!(
            serde_json::to_value(&event).unwrap(),
            serde_json::json!({
                "type": "approvalStopped",
                "agentId": "agent_1",
                "stopped": stopped,
                "sessionId": "s1",
            }),
        );
    }
}

/// 承認画面の 1 体分の投影（Spec 20 + Spec 72 の `stoppedForApproval`）のワイヤ形。
/// **落ちたら `types.ts` の `CommandPolicyView` を直すこと。** 印は `run.json` に無いので、
/// この欄が落ちると画面は判断待ち 0 件の個体の節を消し、「続けさせる」の出る場所が無くなる。
#[test]
fn command_policy_view_wire_is_frozen() {
    let view = fuseforks_core::command::CommandPolicyView {
        agent_id: AgentId::from("agent_1"),
        name: "ロボットくん".into(),
        pending: Vec::new(),
        broken: false,
        stopped_for_approval: true,
        stopped_elsewhere: vec!["s2".into()],
    };
    // `stoppedElsewhere` は Spec 75 凍結 5 — 開いていない会話で止まっている、その会話の ID。
    assert_eq!(
        wire_keys(&view),
        vec!["agentId", "broken", "name", "pending", "stoppedElsewhere", "stoppedForApproval"],
    );
    assert_eq!(
        serde_json::to_value(&view).unwrap()["stoppedElsewhere"],
        serde_json::json!(["s2"]),
    );
    assert_eq!(
        serde_json::to_value(&view).unwrap()["stoppedForApproval"],
        serde_json::json!(true),
    );
}

/// モデルテンプレートの接続テストの結果（Spec 68 D7）のワイヤ形。
///
/// **落ちたら `types.ts` の `TemplateProbe` を直すこと**（画面は `result` と `outcome` / `failure` で辞書の鍵を
/// 選び、`limit` / `status` / `retryAfterSecs` を引数に埋める。欄名が変わると結果の区画が黙って空になる）。
#[test]
fn template_probe_wire_is_frozen() {
    use fuseforks_core::llm::retry::RetryClass;
    use fuseforks_core::llm::{ChatResponse, Finish, LlmError, Usage};
    use fuseforks_core::template_probe::judge;

    let usage = Usage { prompt: 14, completion: 2, cache_read: 0, cache_write: 0, cache_write_1h: 0, reasoning: 1 };
    let response = |text: Option<&str>| ChatResponse {
        text: text.map(str::to_owned),
        tool_calls: Vec::new(),
        finish: Finish::Stop,
        usage,
        grounding: Default::default(),
        reasoning_summary: Vec::new(),
        replay: None,
    };
    let wire_usage = serde_json::json!({ "prompt": 14, "completion": 2, "reasoning": 1 });

    assert_eq!(
        serde_json::to_value(judge(Ok(response(Some("OK"))), 9)).unwrap(),
        serde_json::json!({ "result": "reached", "elapsedMs": 9, "outcome": "replied", "text": "OK", "usage": wire_usage }),
    );
    assert_eq!(
        serde_json::to_value(judge(Err(LlmError::OutputTruncated { limit: 16, usage }), 9)).unwrap(),
        serde_json::json!({ "result": "reached", "elapsedMs": 9, "outcome": "truncated", "limit": 16, "usage": wire_usage }),
    );
    assert_eq!(
        serde_json::to_value(judge(Ok(response(None)), 9)).unwrap(),
        serde_json::json!({ "result": "reached", "elapsedMs": 9, "outcome": "no_text", "finish": "stop", "usage": wire_usage }),
    );
    let failed = serde_json::to_value(judge(
        Err(LlmError::Api {
            status: 429,
            body: "slow down".into(),
            class: RetryClass::RateLimit,
            code: None,
            retry_after: Some(std::time::Duration::from_secs(120)),
            hint_src: fuseforks_core::llm::retry::HintSource::Header,
        }),
        9,
    ))
    .unwrap();
    assert_eq!(wire_keys(&failed), vec!["elapsedMs", "error", "failure", "result", "retryAfterSecs", "status"]);
    assert_eq!(failed["result"], "failed");
    assert_eq!(failed["failure"], "rate_limit");
    assert_eq!(failed["retryAfterSecs"], 120);
}

#[test]
fn wire_field_sets_are_frozen() {
    assert_eq!(
        wire_keys(&ModelTemplate::new("tpl", "既定", "gpt-4o")),
        vec![
            // Anthropic の web 検索（Spec 71 D2）。types.ts も同時に足すこと（P2）。
            "anthropicWebSearch",
            "baseUrl",
            // 単価（Spec 41 P1）。Option + serde(default) で既存の world.json も読める。
            "cacheReadPerMtok",
            "cacheWrite1hPerMtok",
            "cacheWritePerMtok",
            "contextLength",
            "credential",
            "effort",
            // Gemini の URL context（Spec 48 D3）。types.ts も同時に足すこと（P2）。
            "geminiUrlContext",
            "googleSearch",
            "id",
            "inputPerMtok",
            "maxOutputTokens",
            "maxRetries",
            "metaWebSearch",
            "model",
            "name",
            "openaiReasoningPro",
            "openaiWebSearch",
            "outputPerMtok",
            "perplexityFetchUrl",
            "perplexityFinanceSearch",
            "perplexityPeopleSearch",
            "perplexityWebSearch",
            "pricingAsOf",
            "provider",
            "requestTimeoutSecs",
            "temperature",
            "useTools",
            "xaiWebSearch",
            "xaiXSearch",
        ],
        "ModelTemplate のフィールドが変わった"
    );

    assert_eq!(
        wire_keys(&AgentSpec::new("agent_01", "PlannerAgent", "tpl")),
        vec![
            // Spec 93。目標の提案の提示。types.ts と snapshotToSpec も同時に足すこと。
            "allowGoalSuggestions",
            "allowHandoff",
            // Spec 81。手分け（plan）の提示。types.ts と snapshotToSpec も同時に足すこと。
            "allowPlan",
            "batchStart",
            "connectedAgents",
            "enabledTools",
            // Spec 51。所属（参照）。types.ts と snapshotToSpec も同時に足すこと。
            "groupId",
            "hearsRoomLog",
            "id",
            "maxToolIterations",
            "modelTemplateId",
            "name",
            "order",
            "planReview",
            "ragSources",
            "roleId",
            // Spec 83。使うスキルの名前の列。types.ts と snapshotToSpec も同時に足すこと。
            "skills",
            // Spec 55。黒板ツールの提示。types.ts と snapshotToSpec も同時に足すこと。
            "usesBlackboard",
            "workDir",
        ],
        "AgentSpec のフィールドが変わった"
    );

    // 役職（Spec 14）。**雛形とラベルの 2 役**を分けて凍結する — defaults に
    // 欄が増えると「役職を選んだら何が入るか」が変わり、入れてはいけない欄
    // （connectedAgents / workDir …）が紛れ込む経路にもなる。
    assert_eq!(
        wire_keys(&AgentRole {
            id: "researcher".into(),
            name: "調査役".into(),
            description: String::new(),
            color: None,
            defaults: AgentRoleDefaults::default(),
            unknown: Default::default(),
        }),
        // color は skip_serializing_if なので、None では現れない。
        vec!["defaults", "description", "id", "name"],
        "Role のフィールドが変わった"
    );

    // 値が入った状態でも固定する。**空だけを固定していると、任意フィールドを
    // 足しても凍結が反応しない**（AgentMessage の coRecipients / grounding が
    // 実際にこの穴を通り抜けた）。
    assert_eq!(
        wire_keys(&AgentRole {
            id: "researcher".into(),
            name: "調査役".into(),
            description: "説明".into(),
            color: Some(fuseforks_core::RoleColor::Teal),
            defaults: AgentRoleDefaults::default(),
            unknown: Default::default(),
        }),
        vec!["color", "defaults", "description", "id", "name"],
        "Role の省略フィールドが変わった"
    );
    // 色の値は lowercase（TS の union リテラルと一致させる）。
    assert_eq!(
        serde_json::to_value(fuseforks_core::RoleColor::Violet).unwrap(),
        serde_json::json!("violet")
    );

    assert_eq!(
        wire_keys(&AgentRoleDefaults::default()),
        vec![
            "enabledTools",
            "maxToolIterations",
            "modelTemplateId",
            "soul",
        ],
        concat!(
            "RoleDefaults のフィールドが変わった。",
            "**入れてはいけない 6 欄が紛れていないか確認すること** — ",
            "connectedAgents（線は人が引く）/ workDir（端末ごとに違う絶対パス）/ ",
            "ragSources（Spec 18 D10 で workDir と同じ性質になった）/ ",
            "order / batchStart / hearsRoomLog（役職でなく運用の選択）"
        )
    );

    // Spec 83: 設定ファイルの種別は soul / memory / mcp / run（skill と construct は撤去）。
    // 画面の `ConfigFileKind` の union リテラルと一致させる。
    assert_eq!(
        fuseforks_core::ConfigFileKind::all()
            .into_iter()
            .map(|kind| serde_json::to_value(kind).unwrap())
            .collect::<Vec<_>>(),
        vec![
            serde_json::json!("soul"),
            serde_json::json!("memory"),
            serde_json::json!("mcp"),
            serde_json::json!("run"),
        ]
    );

    let snapshot = AgentSnapshot {
        id: AgentId::from("agent_01"),
        name: "PlannerAgent".into(),
        model: "gpt-4o".into(),
        model_template_id: "tpl".into(),
        status: AgentStatus::Idle,
        uptime_secs: 0,
        total_tokens: 0,
        prompt_tokens: 0,
        cached_tokens: 0,
        last_prompt_tokens: None,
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
        skills: Vec::new(),
        role_id: None,
        group_id: None,
        last_error: None,
    };
    assert_eq!(
        wire_keys(&snapshot),
        vec![
            // Spec 93。目標の提案の提示。types.ts と snapshotToSpec も同時に足すこと。
            "allowGoalSuggestions",
            "allowHandoff",
            // Spec 81。手分け（plan）の提示。types.ts と snapshotToSpec も同時に足すこと。
            "allowPlan",
            "batchStart",
            "cachedTokens",
            "connectedAgents",
            "enabledTools",
            // Spec 51。所属（参照）。types.ts と snapshotToSpec も同時に足すこと。
            "groupId",
            "hearsRoomLog",
            "id",
            "lastError",
            // Spec 49。直近の呼び出しの入力（累計ではない）。types.ts も同時に足すこと。
            "lastPromptTokens",
            "maxToolIterations",
            "model",
            "modelTemplateId",
            "name",
            "order",
            "planReview",
            "promptTokens",
            "ragSources",
            "roleId",
            // Spec 83。使うスキルの名前の列。types.ts と snapshotToSpec も同時に足すこと。
            "skills",
            "status",
            "totalTokens",
            "uptimeSecs",
            // Spec 55。黒板ツールの提示。types.ts と snapshotToSpec も同時に足すこと。
            "usesBlackboard",
            "workDir",
        ],
        "AgentSnapshot のフィールドが変わった"
    );

    let message = AgentMessage::new(Endpoint::User, Endpoint::System, "本文", 0);
    assert_eq!(
        wire_keys(&message),
        vec!["content", "from", "hop", "id", "to", "tokens", "tsMs"],
        "AgentMessage のフィールドが変わった"
    );

    // 省略されるフィールド（`skip_serializing_if`）は、空の値では現れない。
    // 空だけを固定していると、**任意フィールドを足しても凍結が反応しない** —
    // 実際、`coRecipients` と `grounding` はこの穴を通り抜けられる形で入った。
    // 値を入れた状態でもう一度固定して、TS 側への追従を強制する。
    let mut filled = AgentMessage::new(Endpoint::User, Endpoint::System, "本文", 0);
    filled.co_recipients = vec![AgentId::from("agent_a")];
    filled.grounding = fuseforks_core::llm::Grounding {
        queries: vec!["検索語".into()],
        sources: vec![fuseforks_core::llm::GroundingSource {
            uri: "https://example.test/a".into(),
            title: "表題".into(),
        }],
        engine: fuseforks_core::llm::GroundingEngine::default(),
    };
    assert_eq!(
        wire_keys(&filled),
        vec![
            "coRecipients",
            "content",
            "from",
            "grounding",
            "hop",
            "id",
            "to",
            "tokens",
            "tsMs",
        ],
        "AgentMessage の省略フィールドが変わった"
    );
    assert_eq!(
        wire_keys(&filled.grounding),
        vec!["engine", "queries", "sources"],
        "Grounding のフィールドが変わった"
    );
    assert_eq!(
        wire_keys(&filled.grounding.sources[0]),
        vec!["title", "uri"],
        "GroundingSource のフィールドが変わった"
    );

    // `Endpoint` のワイヤ形（Spec 25 で 4 つ目の variant が入った）。
    // **タグは `kind` で、内容は同じ階層に平坦化される** — TS 側の判別共用体が
    // これに一致していないと、外部依頼の発話だけ描画が落ちる。
    assert_eq!(
        serde_json::to_value(Endpoint::User).unwrap(),
        serde_json::json!({ "kind": "user" })
    );
    assert_eq!(
        serde_json::to_value(Endpoint::System).unwrap(),
        serde_json::json!({ "kind": "system" })
    );
    assert_eq!(
        serde_json::to_value(Endpoint::Agent {
            id: AgentId::from("agent_a")
        })
        .unwrap(),
        serde_json::json!({ "kind": "agent", "id": "agent_a" })
    );
    assert_eq!(
        serde_json::to_value(Endpoint::External {
            client: "Claude Code".to_owned()
        })
        .unwrap(),
        serde_json::json!({ "kind": "external", "client": "Claude Code" }),
        "Endpoint::External のワイヤ形が変わった（types.ts の Endpoint を直すこと）"
    );
}

/// 波の記録のワイヤ形を固定する（Spec 08 — 波ペイン）。
///
/// `list_plan_waves` と `CoreEvent` の plan 3 種がこの型で境界を渡る。
/// 落ちたら types.ts の `PlanWaveRecord` / `PlanTaskRecord` / `PlanTaskState` を直すこと。
#[test]
fn plan_wave_wire_fields_are_frozen() {
    use fuseforks_core::plan::{PlanTaskState, PlanWaveStore};

    let mut store = PlanWaveStore::default();
    let id = store.begin_wave(AgentId::from("agent_1"), 1, &[(AgentId::from("agent_2"), 12)], 55);
    store.resolve_task(id, &AgentId::from("agent_2"), PlanTaskState::Answered, 3);
    store.finish_wave(id, 40, 9);

    let wave = &store.list()[0];
    assert_eq!(
        wire_keys(wave),
        vec![
            "agentId",
            "bundleChars",
            "elapsedMs",
            "planId",
            // Spec 88 凍結 6 — 盤が依頼の列に重ねる鍵。
            "rootId",
            // Spec 75 凍結 6 — 波の会話。作業状況タブが開いていない会話の波に「別の会話」と出す。
            "sessionId",
            "startedAtMs",
            "state",
            "tasks",
            "turnId",
            "wave",
        ],
        "PlanWaveRecord のフィールドが変わった"
    );
    assert_eq!(
        wire_keys(&wave.tasks[0]),
        vec!["elapsedMs", "msgChars", "state", "to"],
        "PlanTaskRecord のフィールドが変わった（配送済みは message を持たない）"
    );
    // 分類の値は snake_case（TS の union リテラルと一致させる）。
    assert_eq!(
        serde_json::to_value(wave.tasks[0].state).unwrap(),
        serde_json::json!("answered")
    );
    // 波レベル状態も snake_case（Spec 43）。
    assert_eq!(
        serde_json::to_value(wave.state).unwrap(),
        serde_json::json!("dispatched")
    );

    // 提案（pending）は本文を持つ — `message` は skip_serializing_if なので、
    // **値の入った状態でも固定する**（上の AgentMessage の教訓と同じ穴を
    // 通り抜けさせない）。
    let pending_id = store.begin_pending_wave(
        AgentId::from("agent_1"),
        2,
        &[(AgentId::from("agent_2"), "調べて".to_owned())],
        56,
    );
    let pending = store
        .list()
        .into_iter()
        .find(|w| w.plan_id == pending_id)
        .unwrap();
    assert_eq!(
        wire_keys(&pending.tasks[0]),
        vec!["elapsedMs", "message", "msgChars", "state", "to"],
        "pending の PlanTaskRecord は本文を持つ（編集 UI が読む提案の真実）"
    );
    assert_eq!(
        serde_json::to_value(pending.state).unwrap(),
        serde_json::json!("pending")
    );
}

/// 作業状況の盤のワイヤ形を固定する（Spec 88 / `activity_contract`）。
///
/// `list_activity` と `ActivityChanged` がこの型で境界を渡る。**走っている間の欄は `null` で出る**
/// （省かない — 画面は `stop === null` を「走っている」と読む）。
#[test]
fn activity_wire_fields_are_frozen() {
    use fuseforks_core::activity::{ActivityOrigin, ActivityStore, ActivityTurn};
    use fuseforks_core::causal::TurnVia;
    use fuseforks_core::event::CoreEvent;

    let message = AgentMessage::new(
        Endpoint::User,
        Endpoint::Agent { id: AgentId::from("a") },
        "調べて",
        0,
    );
    let turn = ActivityTurn {
        turn_id: "r".into(),
        parent_id: None,
        agent_id: AgentId::from("a"),
        via: TurnVia::Root,
        plan_wave: None,
        started_at_ms: 5,
        elapsed_ms: None,
        stop: None,
        handed_to: Vec::new(),
    };
    let mut store = ActivityStore::default();
    store.begin("r", Some("s"), Some(&message), turn.clone(), &std::collections::HashSet::new());
    let turn_json = serde_json::json!({
        "turnId": "r", "parentId": null, "agentId": "a", "via": "root", "planWave": null,
        "startedAtMs": 5, "elapsedMs": null, "stop": null, "handedTo": [],
    });
    assert_eq!(
        serde_json::to_value(&store.list()[0]).unwrap(),
        serde_json::json!({
            "rootId": "r", "sessionId": "s", "origin": "user", "label": "調べて", "startedAtMs": 5,
            "turns": [turn_json.clone()],
        })
    );
    let event = CoreEvent::ActivityChanged {
        root_id: "r".into(),
        session_id: None,
        origin: Some(ActivityOrigin::Schedule),
        label: None,
        started_at_ms: 5,
        turn,
    };
    assert_eq!(
        serde_json::to_value(&event).unwrap(),
        serde_json::json!({
            "type": "activityChanged", "rootId": "r", "sessionId": null, "origin": "schedule",
            "label": null, "startedAtMs": 5, "turn": turn_json,
        })
    );
}

/// `ModelTemplateDialog.vue` の `blank()` が組み立てる新規テンプレート。
#[test]
fn new_model_template_payload_deserializes() {
    let payload = r#"{
        "id": "template",
        "name": "新しいテンプレート",
        "baseUrl": "https://api.openai.com/v1",
        "model": "gpt-4o",
        "contextLength": 128000,
        "temperature": null,
        "maxOutputTokens": 4096,
        "credential": "unset",
        "provider": null,
        "useTools": true,
        "effort": null,
        "googleSearch": false,
        "requestTimeoutSecs": 120,
        "maxRetries": 3
    }"#;

    let template: ModelTemplate =
        serde_json::from_str(payload).expect("GUI の新規テンプレートが受かること");

    assert_eq!(template.base_url, "https://api.openai.com/v1");
    assert_eq!(template.temperature, None);
    assert_eq!(template.provider, None);
    assert_eq!(template.credential, CredentialSource::Unset);
    assert!(template.use_tools);
    assert!(!template.google_search);
}

/// `googleSearch` の追加前に保存された `world.json` がそのまま読めること。
///
/// 既存の村（ザリ・ジェミー・ロボットくん）の設定はこの形で保存されている。
/// 既定は「接地なし」— 設定を触っていない利用者のリクエストの形を変えない。
#[test]
fn model_template_saved_before_google_search_still_loads() {
    let payload = r#"{
        "id": "template",
        "name": "gemini-3.6-flash",
        "baseUrl": "https://generativelanguage.googleapis.com/v1beta",
        "model": "gemini-3.6-flash",
        "contextLength": 128000,
        "maxOutputTokens": 4096,
        "credential": "keyring",
        "provider": null,
        "useTools": true
    }"#;

    let template: ModelTemplate = serde_json::from_str(payload).expect("旧テンプレートが受かること");

    assert!(!template.google_search, "既定は接地なし");
    assert_eq!(template.provider, None, "自動判定のまま = OpenAI 互換経路");
}

/// `types.ts` の `CredentialSource` が取りうる全値を Rust 側が受け取れること。
#[test]
fn credential_source_values_match_typescript_union() {
    // types.ts: export type CredentialSource = "unset" | "not_required" | "keyring";
    for (json, expected) in [
        (r#""unset""#, CredentialSource::Unset),
        (r#""not_required""#, CredentialSource::NotRequired),
        (r#""keyring""#, CredentialSource::Keyring),
    ] {
        let parsed: CredentialSource = serde_json::from_str(json)
            .unwrap_or_else(|e| panic!("CredentialSource {json} が受からない: {e}"));
        assert_eq!(parsed, expected);
    }
}

/// 旧版の `"none"` は「認証不要」ではなく「未設定」として読む。
///
/// 「認証不要」と読み替えると、キーを入れていないだけのテンプレートが
/// 認証ヘッダ無しで外部へ送られ、サーバー側の 401 になる。
#[test]
fn the_legacy_none_value_maps_to_unset_not_to_not_required() {
    let parsed: CredentialSource = serde_json::from_str(r#""none""#).unwrap();
    assert_eq!(parsed, CredentialSource::Unset);
    assert!(parsed.is_unresolved());
}

/// `AgentList.vue` の `submitNew()` が組み立てるエージェント定義。
#[test]
fn new_agent_spec_payload_deserializes() {
    let payload = r#"{
        "id": "planneragent",
        "name": "PlannerAgent",
        "modelTemplateId": "template",
        "ragSources": [],
        "connectedAgents": [],
        "order": 0,
        "workDir": null,
        "maxToolIterations": null,
        "enabledTools": null,
        "hearsRoomLog": true
    }"#;

    let spec: AgentSpec = serde_json::from_str(payload).expect("GUI のエージェント定義が受かること");
    assert_eq!(spec.name, "PlannerAgent");
    assert_eq!(spec.work_dir, None);
    assert_eq!(spec.max_tool_iterations, None);
    assert_eq!(spec.enabled_tools, None, "新規作成の保存値は null（既定に従う）");
}

/// `workDir` 導入前に保存された `world.json` も開けること。
#[test]
fn agent_spec_saved_before_work_dir_still_loads() {
    let legacy = r#"{
        "id": "old_agent",
        "name": "旧エージェント",
        "modelTemplateId": "template",
        "ragSources": [],
        "connectedAgents": [],
        "order": 0
    }"#;

    let spec: AgentSpec = serde_json::from_str(legacy).expect("旧形式も開けること");
    assert_eq!(spec.work_dir, None);
    assert!(spec.hears_room_log, "フィールド不在は true（現状互換）");
    // 一括起動の既定も真。偽にすると、更新した利用者の ▶ が初回に
    // 何もしないボタンになる（既存の村が全員「対象外」で復元される）。
    assert!(spec.batch_start, "フィールド不在は true（既存の村は全員が対象）");
}

/// `types.ts` の `Provider` が取りうる全値を Rust 側が受け取れること。
///
/// **ワイヤを 1 本足したらここへ 1 行足す。** 型検査は二言語の境界に届かないので、
/// 抜けても Rust も TS も黙って通り、**そのテンプレートを保存した村だけが
/// 読み込みで落ちる**。実際 4〜6 本目（xai / openai / meta）の 3 値は
/// この一覧から漏れたまま P4 まで来ていた。
#[test]
fn provider_values_match_typescript_union() {
    // types.ts: export type Provider =
    //   "open_ai_compat" | "anthropic" | "gemini"
    //   | "xai_responses" | "open_ai_responses" | "meta_responses";
    for (json, expected) in [
        (r#""open_ai_compat""#, Provider::OpenAiCompat),
        (r#""anthropic""#, Provider::Anthropic),
        (r#""gemini""#, Provider::Gemini),
        (r#""xai_responses""#, Provider::XaiResponses),
        (r#""open_ai_responses""#, Provider::OpenAiResponses),
        (r#""meta_responses""#, Provider::MetaResponses),
    ] {
        let parsed: Provider = serde_json::from_str(json)
            .unwrap_or_else(|e| panic!("Provider {json} が受からない: {e}"));
        assert_eq!(parsed, expected);
    }
}

/// `types.ts` の `Effort` が取りうる全値を Rust 側が受け取れること。
#[test]
fn effort_values_match_typescript_union() {
    // types.ts: export type Effort = "low" | "medium" | "high" | "xhigh" | "max";
    for (json, expected) in [
        (r#""low""#, Effort::Low),
        (r#""medium""#, Effort::Medium),
        (r#""high""#, Effort::High),
        (r#""xhigh""#, Effort::XHigh),
        (r#""max""#, Effort::Max),
    ] {
        let parsed: Effort = serde_json::from_str(json)
            .unwrap_or_else(|e| panic!("Effort {json} が受からない: {e}"));
        assert_eq!(parsed, expected);
    }
}

/// 列挙は往復すること。片道だけ通っても、保存した設定を読み戻せない。
#[test]
fn enums_round_trip_through_json() {
    for effort in [
        Effort::Low,
        Effort::Medium,
        Effort::High,
        Effort::XHigh,
        Effort::Max,
    ] {
        let json = serde_json::to_string(&effort).unwrap();
        let back: Effort = serde_json::from_str(&json).unwrap();
        assert_eq!(back, effort, "往復で壊れる: {json}");
    }

    // **全 variant を並べる。** 片道（受け取り）は上のテストが見ているが、
    // 往復が壊れると「保存した設定を読み戻せない」形で出る。
    for provider in [
        Provider::OpenAiCompat,
        Provider::Anthropic,
        Provider::Gemini,
        Provider::XaiResponses,
        Provider::OpenAiResponses,
        Provider::MetaResponses,
    ] {
        let json = serde_json::to_string(&provider).unwrap();
        let back: Provider = serde_json::from_str(&json).unwrap();
        assert_eq!(back, provider, "往復で壊れる: {json}");
    }
}

/// 会話（セッション）のワイヤ形を固定する（Spec 12 P3）。
///
/// `SessionSummary` / `SessionMeta` / `ForkPoint` は `types.ts` と手で同期させる
/// 契約にある。`parentId` / `forkedAtSeq` は**分岐で生まれたときだけ出る**
/// （TS 側では省略可能）ので、両方の形を固定する。
#[test]
fn session_wire_fields_are_frozen() {
    use fuseforks_core::{ForkPoint, SessionMeta, SessionSummary};

    let plain = SessionSummary {
        id: "1785600000000-abcd1234".into(),
        meta: SessionMeta {
            title: "黒板の運用を決めたい".into(),
            created_at: 1_785_600_000_000,
            updated_at: 1_785_600_060_000,
            parent_id: None,
            forked_at_seq: None,
            record_count: 12,
            participants: None,
            message_count: None,
        },
    };
    assert_eq!(wire_keys(&plain), vec!["id", "meta"]);
    assert_eq!(
        wire_keys(&plain.meta),
        vec!["createdAt", "recordCount", "title", "updatedAt"],
        "分岐していない会話は parentId / forkedAtSeq を出さない。まだ数えていない会話は participants / messageCount を出さない"
    );

    // Spec 79 — 数えた会話は顔ぶれと発話数を出す（TS 側では省略可能 = まだ数えていない）。
    let counted = SessionMeta {
        participants: Some(vec!["agent_01".into()]),
        message_count: Some(4),
        ..plain.meta.clone()
    };
    assert_eq!(
        wire_keys(&counted),
        vec![
            "createdAt",
            "messageCount",
            "participants",
            "recordCount",
            "title",
            "updatedAt",
        ],
    );

    let forked = SessionMeta {
        parent_id: Some("1785600000000-abcd1234".into()),
        forked_at_seq: Some(7),
        ..plain.meta.clone()
    };
    assert_eq!(
        wire_keys(&forked),
        vec![
            "createdAt",
            "forkedAtSeq",
            "parentId",
            "recordCount",
            "title",
            "updatedAt",
        ],
        "SessionMeta のフィールドが変わった"
    );

    let point = ForkPoint {
        at_seq: 6,
        preview: "最初の依頼です".into(),
        text: "最初の依頼\nです".into(),
        to: Some(AgentId::from("agent_01")),
        ts_ms: 1_785_600_000_000,
    };
    assert_eq!(
        wire_keys(&point),
        vec!["atSeq", "preview", "text", "to", "tsMs"],
        "ForkPoint のフィールドが変わった"
    );
    assert_eq!(
        wire_keys(&ForkPoint { to: None, ..point }),
        vec!["atSeq", "preview", "text", "tsMs"],
        "宛先がエージェントでなければ to は出さない"
    );
}

/// 黒板の付箋のワイヤ形（Spec 54）。**`state` は無いときに欄ごと省く** — 直下の付箋は
/// 2026-09-17 以前と同じ 4 欄で届き、状態フォルダの中の付箋だけ `state` が付く。
///
/// **落ちたら `types.ts` の `BlackboardNote`（`state?: string`）と `ipc.ts` の
/// `deleteBlackboardNote`（`noteState`）を直すこと。** 画面はこの欄で列を決めるので、
/// 欄名が変わると全部の付箋が「状態なし」へ落ちる（型検査は二言語の境界に届かない）。
#[test]
fn blackboard_note_wire_fields_are_frozen() {
    let root = fuseforks_core::BlackboardNote {
        dir: "D:/work".into(),
        state: None,
        name: "ザリ.md".into(),
        content: String::new(),
        modified_ms: 0,
    };
    assert_eq!(wire_keys(&root), vec!["content", "dir", "modifiedMs", "name"]);

    let filed = fuseforks_core::BlackboardNote {
        state: Some("done".into()),
        ..root
    };
    assert_eq!(
        wire_keys(&filed),
        vec!["content", "dir", "modifiedMs", "name", "state"]
    );
}

/// ツール実行の通知（Spec 27 の `reason` + Spec 57 の `callId` + 2026-10-15 の `round`）の
/// ワイヤ形。
///
/// **落ちたら `types.ts` の `CoreEvent` の `toolInvoked` を直すこと。**
/// この欄はこれまで 1 つも留められておらず、Spec 27 で `reason` を足したとき
/// `data_contract.yaml` の `events` の行が 3 欄のまま残った（Spec 57 の P0 で回収）。
/// **引数と結果の本文はここに載らない** — 鍵（`callId`）だけを運ぶ。
/// `round` は 1 始まりの周回数で、ログの `tool:` 行の `round=` と同じ値。
#[test]
fn tool_invoked_event_wire_is_frozen() {
    let event = fuseforks_core::event::CoreEvent::ToolInvoked {
        agent_id: AgentId::from("agent_1"),
        tool: "grep".into(),
        ok: true,
        reason: fuseforks_core::tool_reason::ReasonState::Omitted,
        call_id: 7,
        round: 3,
        session_id: "s1".into(),
    };
    assert_eq!(
        serde_json::to_value(&event).unwrap(),
        serde_json::json!({
            "type": "toolInvoked",
            "agentId": "agent_1",
            "tool": "grep",
            "ok": true,
            "reason": { "kind": "omitted" },
            "callId": 7,
            "round": 3,
            // Spec 75 凍結 10 — 会話ペインは開いている会話の行だけ積む。
            "sessionId": "s1",
        }),
    );
}

/// 開いていない会話へ発話が書かれた通知（Spec 75 凍結 2・10）のワイヤ形。
///
/// **落ちたら `types.ts` の `CoreEvent` の `sessionUpdated` を直すこと。** 本文は運ばない —
/// 開くと `sessionSwitched` → `list_messages` で読む。`from` はトーストの名前のため。
/// `to`（2026-12-07 加算）は OS の通知が「利用者宛ての答え」だけで鳴るため — 開いていない会話の
/// 中のサーヴァント同士のやり取りでは鳴らさない。
#[test]
fn session_updated_event_wire_is_frozen() {
    let event = fuseforks_core::event::CoreEvent::SessionUpdated {
        session_id: "s2".into(),
        from: fuseforks_core::model::Endpoint::Agent {
            id: AgentId::from("agent_1"),
        },
        to: fuseforks_core::model::Endpoint::User,
    };
    assert_eq!(
        serde_json::to_value(&event).unwrap(),
        serde_json::json!({
            "type": "sessionUpdated",
            "sessionId": "s2",
            "from": { "kind": "agent", "id": "agent_1" },
            "to": { "kind": "user" },
        }),
    );
}

/// 作業中の発話を取り込んだ知らせ（Spec 84・`steering_contract` 凍結 10）のワイヤ形。
///
/// **落ちたら `types.ts` の `CoreEvent` の `messageSteered` を直すこと。** 本文は運ばない —
/// 発話は届いた時点の `messageSent` が運んでおり、ここは「どの発話が、どの周で入ったか」だけ。
#[test]
fn message_steered_event_wire_is_frozen() {
    let event = fuseforks_core::event::CoreEvent::MessageSteered {
        agent_id: AgentId::from("agent_1"),
        session_id: "s1".into(),
        message_ids: vec!["m1".into(), "m2".into()],
        round: 3,
    };
    assert_eq!(
        serde_json::to_value(&event).unwrap(),
        serde_json::json!({
            "type": "messageSteered",
            "agentId": "agent_1",
            "sessionId": "s1",
            "messageIds": ["m1", "m2"],
            "round": 3,
        }),
    );
}

/// スキルの下書きの進み（Spec 89）のワイヤ形。**落ちたら `types.ts` の `assistProgress` を直すこと。**
#[test]
fn assist_progress_event_wire_is_frozen() {
    let event = |path: Option<&str>| fuseforks_core::event::CoreEvent::AssistProgress {
        skill: "log".into(),
        round: 2,
        path: path.map(str::to_owned),
    };
    assert_eq!(
        serde_json::to_value(event(Some("SKILL.md"))).unwrap(),
        serde_json::json!({ "type": "assistProgress", "skill": "log", "round": 2, "path": "SKILL.md" }),
    );
    assert_eq!(serde_json::to_value(event(None)).unwrap()["path"], serde_json::Value::Null);
}

/// スキルの下書きの返り（Spec 89）のワイヤ形。**落ちたら `types.ts` の `AssistReply` を直すこと。**
#[test]
fn skill_draft_reply_wire_is_frozen() {
    use fuseforks_core::assist_files::{DraftEnd, DraftFile, DraftWarning};
    let reply = fuseforks_core::assist::AssistReply::SkillDraft {
        appended: vec![],
        text: None,
        files: vec![DraftFile { path: "SKILL.md".into(), content: "x".into(), base: Some("s".into()) }],
        notes: Some("n".into()),
        end: DraftEnd::Checked,
        problems: vec!["p".into()],
        warnings: vec![
            DraftWarning::TooLong { path: "a.md".into(), chars: 13_000 },
            DraftWarning::Unreferenced { path: "b.md".into() },
        ],
        error: None,
    };
    assert_eq!(
        serde_json::to_value(&reply).unwrap(),
        serde_json::json!({
            "type": "skillDraft",
            "appended": [],
            "text": null,
            "files": [{ "path": "SKILL.md", "content": "x", "base": "s" }],
            "notes": "n",
            "end": "checked",
            "problems": ["p"],
            "warnings": [
                { "kind": "tooLong", "path": "a.md", "chars": 13_000 },
                { "kind": "unreferenced", "path": "b.md" },
            ],
            "error": null,
        }),
    );
}

/// ツール呼び出しの中身（Spec 57 — `get_tool_call` の戻り）のワイヤ形。
///
/// **落ちたら `types.ts` の `ToolCallDetail` を直すこと。** `args` は
/// `argsTruncated` が偽なら JSON 値、真なら切った文字列 — 受け手は旗で分岐する。
#[test]
fn tool_call_detail_wire_is_frozen() {
    let mut store = fuseforks_core::tool_calls::ToolCallStore::default();
    let id = store.record(&serde_json::json!({ "pattern": "fn main" }), "src/main.rs:1");
    let detail = store.get(id).expect("引けること");
    assert_eq!(
        serde_json::to_value(&detail).unwrap(),
        serde_json::json!({
            "callId": 1,
            "args": { "pattern": "fn main" },
            "argsChars": 21,
            "argsTruncated": false,
            "body": "src/main.rs:1",
            "bodyChars": 13,
            "bodyTruncated": false,
        }),
    );
}

/// 会話の参照の写し（Spec 58 / `quote_reference_contract` 凍結 3）のワイヤ形。
///
/// **欄を増減したら `types.ts` の `QuotedMessage` と `data_contract.yaml` の
/// `entities.QuotedMessage` を直すこと。** 型を「列挙している節」を読む機械が
/// 居ないと、契約の行だけが古いまま残る（`failures.md` #131）。
#[test]
fn quoted_message_wire_is_frozen() {
    use fuseforks_core::model::{AgentId, AgentMessage, Endpoint};

    let mut original = AgentMessage::new(
        Endpoint::Agent {
            id: AgentId::new("agent_3"),
        },
        Endpoint::User,
        "答え",
        0,
    );
    original.id = "m-1".to_owned();
    original.ts_ms = 1_700_000_000_000;

    let mut message = AgentMessage::new(
        Endpoint::User,
        Endpoint::Agent {
            id: AgentId::new("agent_5"),
        },
        "これを踏まえて",
        0,
    );
    // 参照が無ければ欄ごと省かれる — 既存の記録と同じ形のまま。
    let plain = serde_json::to_value(&message).unwrap();
    assert!(plain.get("quotes").is_none(), "{plain}");

    message.quotes = vec![fuseforks_core::quote::snapshot(&original)];
    let wire = serde_json::to_value(&message).unwrap();
    assert_eq!(
        wire["quotes"],
        serde_json::json!([{
            "messageId": "m-1",
            "from": { "kind": "agent", "id": "agent_3" },
            "to": { "kind": "user" },
            "tsMs": 1_700_000_000_000u64,
            "text": "答え",
            "totalChars": 2,
            "truncated": false,
        }]),
    );

    // `quotes` を知らない版が書いた記録も読める。
    let old: AgentMessage = serde_json::from_value(plain).unwrap();
    assert!(old.quotes.is_empty());
}

/// 次の候補（Spec 90）のワイヤ形。**落ちたら `types.ts` の `nextStepsOffered` と `NextStepsStatus` を直すこと。**
#[test]
fn next_steps_wire_is_frozen() {
    use fuseforks_core::next_steps::{NextStepsOutcome, NextStepsStatus};
    let event = fuseforks_core::event::CoreEvent::NextStepsOffered {
        session_id: "s".into(),
        message_id: "m".into(),
        agent_id: "a".into(),
        items: vec!["例を見せて".into()],
    };
    assert_eq!(
        serde_json::to_value(event).unwrap(),
        serde_json::json!({
            "type": "nextStepsOffered", "sessionId": "s", "messageId": "m", "agentId": "a", "items": ["例を見せて"],
        }),
    );
    for (outcome, wire) in [
        (NextStepsOutcome::Offered, "offered"),
        (NextStepsOutcome::None, "none"),
        (NextStepsOutcome::Stale, "stale"),
        (NextStepsOutcome::Failed, "failed"),
    ] {
        assert_eq!(outcome.label(), wire);
        assert_eq!(
            serde_json::to_value(NextStepsStatus { ts_ms: 1, outcome, error: None }).unwrap(),
            serde_json::json!({ "tsMs": 1, "outcome": wire, "error": null }),
        );
    }
}
