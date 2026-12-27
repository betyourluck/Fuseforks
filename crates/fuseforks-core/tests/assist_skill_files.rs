//! スキルを複数ファイルで下書きする輪（Spec 89）の結合テスト。台本のバックエンドで、要求の形・返る集合・
//! 終わり方を見る。純粋な検査（パス・重なり・参照）は `assist_files.rs` の単体が持つ。

mod assist_support;

use assist_support::{SERVANT, Village, calls, empty, question, usage, village, village_in, TempDir};
use fuseforks_core::assist::{AssistKind, AssistReply, AssistRequest, AssistTarget, check_history_for};
use fuseforks_core::assist_files::{DraftEnd, DraftFile, DraftWarning, FINISH_DRAFT, MAX_ROUNDS, WRITE_FILE};
use fuseforks_core::llm::{ChatMessage, ChatRequest, ChatResponse, LlmError, Provider, Role, ToolChoice};
use fuseforks_core::skill_files::SkillFileExpected;
use fuseforks_core::{CoreError, CoreEvent};
use serde_json::json;

const SKILL: &str = "---\nname: log\ndescription: 本を記録する\n---\n\n1. `references/genres.md` を読む\n";
const PLAIN: &str = "---\nname: log\ndescription: 本を記録する\n---\n\n1. 記録する\n";

fn request(files: Vec<DraftFile>, history: Vec<ChatMessage>, input: &str) -> AssistRequest {
    AssistRequest {
        target: AssistTarget { kind: AssistKind::Skill, id: "log".into() },
        template_id: "gen".into(),
        history,
        input: Some(input.to_owned()),
        force_draft: false,
        current: String::new(),
        files: Some(files),
    }
}

fn write(id: &'static str, path: &str, content: &str) -> (&'static str, &'static str, serde_json::Value) {
    (id, WRITE_FILE, json!({ "path": path, "content": content }))
}

fn finish(id: &'static str) -> (&'static str, &'static str, serde_json::Value) {
    (id, FINISH_DRAFT, json!({ "notes": "仮定: 評価は 5 段階" }))
}

async fn with_skill(tag: &str, replies: Vec<Result<ChatResponse, LlmError>>) -> Village {
    let v = village(tag, replies).await;
    v.orchestrator.create_skill("log", "本を記録する").await.unwrap();
    v
}

struct Draft {
    appended: Vec<ChatMessage>,
    files: Vec<DraftFile>,
    notes: Option<String>,
    end: DraftEnd,
    problems: Vec<String>,
    warnings: Vec<DraftWarning>,
    code: Option<String>,
}

fn skill_draft(reply: AssistReply) -> Draft {
    match reply {
        AssistReply::SkillDraft { appended, files, notes, end, problems, warnings, error, .. } => {
            Draft { appended, files, notes, end, problems, warnings, code: error.map(|e| e.code) }
        }
        other => panic!("複数ファイルの下書きのはず: {other:?}"),
    }
}

fn paths(files: &[DraftFile]) -> Vec<&str> {
    files.iter().map(|f| f.path.as_str()).collect()
}

fn sent(v: &Village) -> Vec<ChatRequest> {
    v.requests.lock().unwrap().clone()
}

/// 相談 → 2 応答に分けて書く → 検査に通る。**ディスクには 1 バイトも書かない。**
#[tokio::test]
async fn files_are_collected_over_several_responses_and_nothing_is_written_to_disk() {
    let v = with_skill(
        "files-basic",
        vec![
            question("この 2 ファイルを作ります。よいですか？"),
            calls(None, vec![write("c1", "references/genres.md", "SF")]),
            calls(Some("できました"), vec![write("c2", "SKILL.md", SKILL), finish("c3")]),
        ],
    )
    .await;
    let mut events = v.orchestrator.subscribe();
    let before = v.orchestrator.read_skill_file("log", "SKILL.md").await.unwrap();

    let first = v.orchestrator.assist_draft(request(vec![], vec![], "読書記録")).await.unwrap();
    let AssistReply::Question { appended, .. } = first else { panic!("{first:?}") };
    let history: Vec<ChatMessage> = serde_json::from_str(&serde_json::to_string(&appended).unwrap()).unwrap();

    let draft = skill_draft(v.orchestrator.assist_draft(request(vec![], history, "お願いします")).await.unwrap());
    assert_eq!(draft.end, DraftEnd::Checked);
    assert!(draft.problems.is_empty() && draft.warnings.is_empty(), "{:?} {:?}", draft.problems, draft.warnings);
    assert_eq!(paths(&draft.files), ["references/genres.md", "SKILL.md"]);
    assert_eq!(draft.notes.as_deref(), Some("仮定: 評価は 5 段階"));
    assert!(draft.files[0].base.is_none(), "新しいファイル");
    assert!(draft.files[1].base.is_some(), "作ったときのひな形の指紋");

    let requests = sent(&v);
    assert_eq!(requests.len(), 3);
    let names: Vec<&str> = requests[0].tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, [WRITE_FILE, FINISH_DRAFT], "submit_draft は出さない");
    assert_eq!(check_history_for(&draft.appended, &[WRITE_FILE, FINISH_DRAFT]), Ok(()), "返す履歴は対が揃っている");
    assert!(draft.appended.iter().any(|m| m.tool_calls.iter().any(|c| c.extra.is_some())), "思考署名を落とさない");

    assert_eq!(v.orchestrator.read_skill_file("log", "SKILL.md").await.unwrap(), before, "書かない");
    assert_eq!(v.orchestrator.list_skill_files("log").await.unwrap().files.len(), 1);

    let mut progress = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let CoreEvent::AssistProgress { skill, round, path } = event {
            assert_eq!(skill, "log");
            progress.push((round, path));
        }
    }
    let written: Vec<_> = progress.iter().filter_map(|(r, p)| p.as_deref().map(|p| (*r, p))).collect();
    assert_eq!(written, [(1, "references/genres.md"), (2, "SKILL.md")]);
}

/// 同じ応答の `finish_draft` が `write_file` より前に並んでいても、先に受け取ってから検査する。
#[tokio::test]
async fn writes_in_the_same_response_are_taken_before_the_check() {
    let v = with_skill("files-order", vec![calls(None, vec![finish("c1"), write("c2", "SKILL.md", PLAIN)])]).await;
    let draft = skill_draft(v.orchestrator.assist_draft(request(vec![], vec![], "x")).await.unwrap());
    assert!(draft.problems.is_empty(), "{:?}", draft.problems);
    assert_eq!(draft.end, DraftEnd::Checked);
}

/// 検査に落ちた理由を道具の結果で返し、直ったら通る。
#[tokio::test]
async fn a_missing_reference_is_sent_back_and_fixed() {
    let v = with_skill(
        "files-retry",
        vec![
            calls(None, vec![write("c1", "SKILL.md", SKILL), finish("c2")]),
            calls(None, vec![write("c3", "references/genres.md", "SF"), finish("c4")]),
        ],
    )
    .await;
    let draft = skill_draft(v.orchestrator.assist_draft(request(vec![], vec![], "x")).await.unwrap());
    assert!(draft.problems.is_empty());
    let requests = sent(&v);
    let rejection = requests[1].messages.iter().find(|m| m.tool_call_id.as_deref() == Some("c2")).unwrap();
    assert!(rejection.content.contains("references/genres.md"), "{}", rejection.content);
}

/// 3 回落ちたら、理由を添えて集合を返す（捨てない）。
#[tokio::test]
async fn a_set_that_never_passes_comes_back_with_the_reasons() {
    let bad = || calls(None, vec![write("c1", "SKILL.md", SKILL), finish("c2")]);
    let v = with_skill("files-never", vec![bad(), bad(), bad(), bad()]).await;
    let draft = skill_draft(v.orchestrator.assist_draft(request(vec![], vec![], "x")).await.unwrap());
    assert_eq!(sent(&v).len(), 3);
    assert_eq!((draft.end, draft.problems.len()), (DraftEnd::Checked, 1));
    assert_eq!(paths(&draft.files), ["SKILL.md"]);
}

/// 断った `write_file` と `finish_draft` が同じ応答に来ても、断ったことを黙って落とさない。
#[tokio::test]
async fn a_refused_write_keeps_the_same_response_from_passing() {
    let v = with_skill(
        "files-refused",
        vec![
            calls(None, vec![write("c1", "SKILL.md", PLAIN), write("c2", "../../world.json", "{}"), finish("c3")]),
            calls(None, vec![finish("c4")]),
        ],
    )
    .await;
    let draft = skill_draft(v.orchestrator.assist_draft(request(vec![], vec![], "x")).await.unwrap());
    let requests = sent(&v);
    assert_eq!(requests.len(), 2, "1 回目は通さない");
    let verdict = requests[1].messages.iter().find(|m| m.tool_call_id.as_deref() == Some("c3")).unwrap();
    assert!(verdict.content.contains("../../world.json"), "{}", verdict.content);
    assert_eq!(paths(&draft.files), ["SKILL.md"]);
}

/// `finish_draft` を呼び忘れて本文で終えても、書いた分を検査して返す。落ちたら利用者側の発話で直させる。
#[tokio::test]
async fn ending_with_text_after_writing_counts_as_finishing() {
    let v = with_skill(
        "files-implied",
        vec![
            calls(None, vec![write("c1", "SKILL.md", SKILL)]),
            question("書きました"),
            calls(None, vec![write("c2", "references/genres.md", "SF")]),
            question("直しました"),
        ],
    )
    .await;
    let draft = skill_draft(v.orchestrator.assist_draft(request(vec![], vec![], "x")).await.unwrap());
    assert_eq!((draft.end, draft.problems.len(), draft.files.len()), (DraftEnd::Checked, 0, 2));
    let third = &sent(&v)[2];
    let last = third.messages.last().unwrap();
    assert_eq!(last.role, Role::User);
    assert!(last.content.contains("references/genres.md"), "{}", last.content);
    assert_eq!(check_history_for(&draft.appended, &[WRITE_FILE, FINISH_DRAFT]), Ok(()));
}

/// 今あるファイルは見せ、書き直した 1 つだけが集合に入る。指紋は保存にそのまま使える。
#[tokio::test]
async fn a_revision_touches_one_file_and_its_stamp_saves() {
    let v = with_skill("files-revise", vec![calls(None, vec![write("c1", "references/terms.md", "新"), finish("c2")])]).await;
    let o = &v.orchestrator;
    o.write_skill_file("log", "references/terms.md", "旧い用語集", SkillFileExpected::Absent).await.unwrap();
    let draft = skill_draft(o.assist_draft(request(vec![], vec![], "用語集だけ")).await.unwrap());
    assert_eq!(paths(&draft.files), ["references/terms.md"]);
    let shown = &sent(&v)[0].messages[1];
    assert_eq!(shown.role, Role::System);
    assert!(shown.content.contains("旧い用語集") && shown.content.contains("<file path=\"SKILL.md\">"));

    let stamp = draft.files[0].base.clone().expect("見せた中身の指紋");
    let saved = o.write_skill_file("log", "references/terms.md", "新", SkillFileExpected::Stamp { stamp }).await.unwrap();
    assert!(matches!(saved, fuseforks_core::skill_files::SkillFileWriteOutcome::Saved { .. }), "{saved:?}");
}

/// 上限に入り切らないファイルは名前だけ見せ、書き換えを断る。編集中の `SKILL.md` は画面の本文を使う。
#[tokio::test]
async fn a_large_file_is_only_named_and_cannot_be_overwritten() {
    let v = with_skill(
        "files-large",
        vec![calls(None, vec![write("c1", "references/big.md", "x"), write("c2", "SKILL.md", PLAIN)]), calls(None, vec![finish("c3")])],
    )
    .await;
    let big = "あ".repeat(40_001);
    v.orchestrator.write_skill_file("log", "references/big.md", &big, SkillFileExpected::Absent).await.unwrap();
    let mut req = request(vec![], vec![], "x");
    req.current = "編集中の本文".into();
    let draft = skill_draft(v.orchestrator.assist_draft(req).await.unwrap());
    assert_eq!(paths(&draft.files), ["SKILL.md"]);
    let shown = &sent(&v)[0].messages[1].content;
    assert!(shown.contains("編集中の本文") && shown.contains("- references/big.md (120003 bytes)"), "{shown}");
    assert!(!shown.contains("ああああ"));
}

/// 途中の失敗では、受け取ったファイルを未検査の印つきで返す。1 つも無ければ失敗のまま。
#[tokio::test]
async fn a_failure_after_some_files_keeps_them() {
    let truncated = || Err(LlmError::OutputTruncated { limit: 100, usage: usage() });
    let v = with_skill("files-failed", vec![calls(None, vec![write("c1", "SKILL.md", SKILL)]), truncated()]).await;
    let draft = skill_draft(v.orchestrator.assist_draft(request(vec![], vec![], "x")).await.unwrap());
    assert_eq!((draft.end, draft.code.as_deref()), (DraftEnd::Failed, Some("LLM_OUTPUT_TRUNCATED")));
    assert_eq!(paths(&draft.files), ["SKILL.md"]);
    assert!(draft.problems.is_empty(), "検査していない");
    assert_eq!(check_history_for(&draft.appended, &[WRITE_FILE, FINISH_DRAFT]), Ok(()));

    let v = with_skill("files-failed-first", vec![truncated()]).await;
    assert!(matches!(v.orchestrator.assist_draft(request(vec![], vec![], "x")).await, Err(CoreError::Llm(_))));
    let v = with_skill("files-empty", vec![empty()]).await;
    assert!(matches!(v.orchestrator.assist_draft(request(vec![], vec![], "x")).await, Err(CoreError::Llm(LlmError::EmptyResponse))));
}

/// 終わらない生成役は 20 回で止め、書いた分を返す。
#[tokio::test]
async fn the_rounds_are_capped() {
    let replies = (0..30).map(|_| calls(None, vec![write("c1", "SKILL.md", PLAIN)])).collect();
    let v = with_skill("files-rounds", replies).await;
    let draft = skill_draft(v.orchestrator.assist_draft(request(vec![], vec![], "x")).await.unwrap());
    assert_eq!(sent(&v).len(), MAX_ROUNDS as usize);
    assert_eq!((draft.end, draft.files.len()), (DraftEnd::Rounds, 1));
}

/// 中止は周の境目で効き、書けた分が残る。終わった後は中止する相手が居ない。
#[tokio::test]
async fn a_cancel_stops_at_the_next_round_and_keeps_the_files() {
    let replies = (0..30).map(|_| calls(None, vec![write("c1", "SKILL.md", PLAIN)])).collect();
    let v = with_skill("files-cancel", replies).await;
    assert!(!v.orchestrator.cancel_assist_draft("log"), "走っていない");
    let mut events = v.orchestrator.subscribe();
    let stop = async {
        loop {
            // 1 つ受け取ったのを見てから止める。
            if let Ok(CoreEvent::AssistProgress { path: Some(_), .. }) = events.recv().await {
                return v.orchestrator.cancel_assist_draft("log");
            }
        }
    };
    let slow = v.orchestrator.assist_draft(request(vec![], vec![], "x"));
    let (reply, cancelled) = tokio::join!(slow, stop);
    let draft = skill_draft(reply.unwrap());
    assert!(cancelled, "走っている間は合図が届く");
    assert_eq!(draft.end, DraftEnd::Cancelled);
    assert!(sent(&v).len() < MAX_ROUNDS as usize, "{}", sent(&v).len());
    assert_eq!(draft.files.len(), 1);
    assert!(!v.orchestrator.cancel_assist_draft("log"), "終わったら外れている");
}

/// 「下書きを出して」は最初の 1 回だけ `write_file` を名指しする。送れないワイヤでは自動のまま。
#[tokio::test]
async fn force_names_write_file_only_on_the_first_call() {
    for (provider, first) in [
        (Provider::OpenAiResponses, ToolChoice::Specific(WRITE_FILE.to_owned())),
        (Provider::Anthropic, ToolChoice::Auto),
    ] {
        let replies = vec![calls(None, vec![write("c1", "SKILL.md", PLAIN)]), calls(None, vec![finish("c2")])];
        let v = village_in(TempDir::new("files-force"), replies, |t| t.provider = Some(provider)).await;
        v.orchestrator.create_skill("log", "x").await.unwrap();
        let mut req = request(vec![], vec![], "x");
        req.input = None;
        req.force_draft = true;
        v.orchestrator.assist_draft(req).await.unwrap();
        let requests = sent(&v);
        assert_eq!((&requests[0].tool_choice, &requests[1].tool_choice), (&first, &ToolChoice::Auto), "{provider:?}");
        assert!(requests[0].messages.last().unwrap().content.contains("finish_draft"));
    }
}

/// 画面から戻る集合は毎回検査し直す。スキル以外と、村に無いスキルは送る前に断る。
#[tokio::test]
async fn bad_requests_are_refused_before_any_call() {
    let v = with_skill("files-bad", vec![question("?")]).await;
    let evil = DraftFile { path: "../../world.json".into(), content: "{}".into(), base: None };
    let mut soul = request(vec![], vec![], "x");
    soul.target = AssistTarget { kind: AssistKind::Soul, id: SERVANT.into() };
    let mut unknown = request(vec![], vec![], "x");
    unknown.target.id = "nothing".into();
    let foreign = vec![
        ChatMessage::user("a"),
        ChatMessage::assistant_tool_calls(
            "",
            vec![fuseforks_core::llm::ToolCall { id: "c".into(), name: "submit_draft".into(), args: json!({}), extra: None }],
        ),
        ChatMessage::tool_result("c", "submit_draft", "x"),
    ];
    for req in [request(vec![evil], vec![], "x"), soul, unknown, request(vec![], foreign, "x")] {
        let result = v.orchestrator.assist_draft(req).await;
        assert!(matches!(result, Err(CoreError::InvalidAssistRequest { .. })), "{result:?}");
    }
    assert!(sent(&v).is_empty(), "1 回も呼ばない");
}

/// 返りの綴り（画面の `AssistReply` が読む形）。
#[tokio::test]
async fn the_reply_shape_on_the_wire() {
    let v = with_skill("files-wire", vec![calls(None, vec![write("c1", "SKILL.md", PLAIN), write("c2", "assets/lost.md", "x"), finish("c3")])]).await;
    let reply = v.orchestrator.assist_draft(request(vec![], vec![], "x")).await.unwrap();
    let wire = serde_json::to_value(&reply).unwrap();
    assert_eq!(wire["type"], "skillDraft");
    assert_eq!(wire["end"], "checked");
    assert_eq!(wire["files"][1], json!({ "path": "assets/lost.md", "content": "x", "base": null }));
    assert_eq!(wire["warnings"], json!([{ "kind": "unreferenced", "path": "assets/lost.md" }]));
    assert!(wire["error"].is_null());
}
