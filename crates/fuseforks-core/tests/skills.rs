//! スキル（Agent Skills）の配線（Spec 83 D4〜D6・`skills_contract` 4〜11）。
//!
//! - 目録: その個体が選んだ検査済みのスキルだけが `## Skills` に 1 行ずつ。`disable-model-invocation` は出ない
//! - `skill` ツール: 選んだスキルのフォルダの中だけを読む。選んでいない個体には提示しない
//! - `/名前`: 本文はコアが読み、`$ARGUMENTS` を差し込んで発話の後ろへ展開する。選んでいない名前は送信ごと断る
//! - 役職の雛形の `skills` は新規作成のときだけ流し込む

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fuseforks_core::llm::{ChatRequest, ChatResponse, Finish, LlmBackend, LlmError, Role, ToolCall, Usage};
use fuseforks_core::model::{AgentId, AgentRole, AgentSpec, ModelTemplate};
use fuseforks_core::{ConfigStore, FixedBackendFactory, InMemorySecretStore, Orchestrator, OrchestratorConfig};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "fuseforks-skills-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn usage() -> Usage {
    Usage { prompt: 1, completion: 1, cache_read: 0, cache_write: 0, cache_write_1h: 0, reasoning: 0 }
}

fn reply(text: &str, tool_calls: Vec<ToolCall>) -> ChatResponse {
    ChatResponse {
        text: Some(text.into()),
        finish: if tool_calls.is_empty() { Finish::Stop } else { Finish::ToolUse },
        tool_calls,
        usage: usage(),
        grounding: Default::default(),
        reasoning_summary: Vec::new(),
        replay: None,
    }
}

/// 決めた応答を順に返し、受け取った要求を覚えるバックエンド。
struct Scripted {
    replies: Mutex<Vec<ChatResponse>>,
    seen: Arc<Mutex<Vec<ChatRequest>>>,
}

#[async_trait::async_trait]
impl LlmBackend for Scripted {
    fn name(&self) -> &str {
        "scripted"
    }
    async fn chat(&self, req: ChatRequest) -> Result<ChatResponse, LlmError> {
        self.seen.lock().unwrap().push(req);
        let mut replies = self.replies.lock().unwrap();
        Ok(if replies.is_empty() { reply("了解", Vec::new()) } else { replies.remove(0) })
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// 村の `skills/` に 4 つ置く: 普通の 2 つ / `/` 専用 1 つ / 検査に落ちる 1 つ。
fn place_skills(dir: &Path) {
    let skills = dir.join("skills");
    write(
        &skills.join("pdf/SKILL.md"),
        "---\nname: pdf\ndescription: >-\n  PDF を読む。\n  資料が PDF のとき\n---\n\n# 手順\nPDF-BODY $ARGUMENTS を開く\n",
    );
    write(&skills.join("pdf/references/forms.md"), "FORMS-REFERENCE");
    write(&skills.join("weekly/SKILL.md"), "---\nname: weekly\ndescription: 週報を書く\n---\nWEEKLY-BODY\n");
    write(
        &skills.join("deploy/SKILL.md"),
        "---\nname: deploy\ndescription: 本番へ出す\ndisable-model-invocation: true\n---\nDEPLOY-BODY\n",
    );
    write(&skills.join("broken/SKILL.md"), "---\nname: Broken\ndescription: 名前が規則に合わない\n---\nBROKEN-BODY\n");
    write(&dir.join("outside.md"), "OUTSIDE-SECRET");
}

struct Village {
    _dir: TempDir,
    orchestrator: Orchestrator,
    seen: Arc<Mutex<Vec<ChatRequest>>>,
}

async fn village(tag: &str, skills: &[&str], replies: Vec<ChatResponse>) -> Village {
    let dir = TempDir::new(tag);
    place_skills(&dir.0);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let backend: Arc<dyn LlmBackend> = Arc::new(Scripted { replies: Mutex::new(replies), seen: Arc::clone(&seen) });
    let orchestrator = Orchestrator::bootstrap(
        ConfigStore::new(&dir.0),
        Arc::new(FixedBackendFactory::new(backend)),
        Arc::new(InMemorySecretStore::new()),
        OrchestratorConfig { schedule_interval: Duration::from_secs(3600), ..OrchestratorConfig::default() },
    )
    .await
    .expect("bootstrap できること");
    orchestrator.set_language(fuseforks_core::world::Language::Ja).await.unwrap();
    orchestrator.register_tool(Arc::new(fuseforks_core::SkillTool)).await;
    orchestrator.upsert_template(ModelTemplate::new("tpl", "既定", "mock-model")).await.unwrap();
    let mut spec = AgentSpec::new(AgentId::from("agent_1"), "ザリ", "tpl");
    spec.skills = skills.iter().map(|s| (*s).to_owned()).collect();
    orchestrator.create_agent(spec).await.unwrap();
    orchestrator.start_agent(&AgentId::from("agent_1")).await.unwrap();
    Village { _dir: dir, orchestrator, seen }
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(400)).await;
}

fn system_of(req: &ChatRequest) -> String {
    req.messages.iter().filter(|m| m.role == Role::System).map(|m| m.content.clone()).collect()
}

fn call(name: &str, args: serde_json::Value) -> ToolCall {
    ToolCall { id: format!("c-{name}"), name: name.into(), args, extra: None }
}

/// 目録: 選んだ検査済みのスキルだけ・1 行ずつ・`disable-model-invocation` と検査に落ちたものと無いものは出ない。
#[tokio::test(flavor = "multi_thread")]
async fn the_catalog_lists_only_selected_valid_model_invocable_skills() {
    let v = village("catalog", &["pdf", "deploy", "broken", "missing"], vec![]).await;
    v.orchestrator.send_user_message(&AgentId::from("agent_1"), "こんにちは").await.unwrap();
    settle().await;
    let system = system_of(&v.seen.lock().unwrap()[0]);
    assert!(system.contains("## Skills\n"), "{system}");
    assert!(system.contains("- pdf: PDF を読む。 資料が PDF のとき\n"), "{system}");
    for absent in ["weekly", "deploy", "Broken", "missing"] {
        assert!(!system.contains(&format!("- {absent}:")), "{absent} は目録に出ない: {system}");
    }
    let tools: Vec<_> = v.seen.lock().unwrap()[0].tools.iter().map(|t| t.name.clone()).collect();
    assert!(tools.contains(&"skill".to_owned()), "選んだスキルがあれば skill ツールが出る: {tools:?}");
}

/// スキルを 1 つも選んでいない個体には、目録も `skill` ツールも出ない。
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_without_skills_sees_neither_the_catalog_nor_the_tool() {
    let v = village("none", &[], vec![]).await;
    v.orchestrator.send_user_message(&AgentId::from("agent_1"), "こんにちは").await.unwrap();
    settle().await;
    let req = v.seen.lock().unwrap()[0].clone();
    assert!(!system_of(&req).contains("## Skills"));
    assert!(!req.tools.iter().any(|t| t.name == "skill"));
}

/// `skill` ツール: 本文（前付けを除く）と付属ファイルを読む。外・選んでいない名前は断る。
#[tokio::test(flavor = "multi_thread")]
async fn the_skill_tool_reads_only_inside_selected_skills() {
    let v = village(
        "tool",
        &["pdf"],
        vec![
            reply(
                "",
                vec![
                    call("skill", serde_json::json!({ "name": "pdf", "reason": "手順を読む" })),
                    call("skill", serde_json::json!({ "name": "pdf", "path": "references/forms.md", "reason": "様式" })),
                    call("skill", serde_json::json!({ "name": "pdf", "path": "../../outside.md", "reason": "外" })),
                    call("skill", serde_json::json!({ "name": "weekly", "reason": "選んでいない" })),
                ],
            ),
            reply("読みました", Vec::new()),
        ],
    )
    .await;
    v.orchestrator.send_user_message(&AgentId::from("agent_1"), "PDF を読んで").await.unwrap();
    settle().await;
    let seen = v.seen.lock().unwrap();
    let results: Vec<String> =
        seen[1].messages.iter().filter(|m| m.role == Role::Tool).map(|m| m.content.clone()).collect();
    assert_eq!(results.len(), 4, "{results:?}");
    assert!(results[0].contains("PDF-BODY") && !results[0].contains("description:"), "{}", results[0]);
    assert!(results[1].contains("FORMS-REFERENCE"), "{}", results[1]);
    assert!(!results[2].contains("OUTSIDE-SECRET"), "外は読めない: {}", results[2]);
    assert!(!results[3].contains("WEEKLY-BODY"), "選んでいないスキルは読めない: {}", results[3]);
}

/// `/名前`: 本文はコアが読み、`$ARGUMENTS` を差し込み、発話の後ろへ枠に入れて展開する。
/// `disable-model-invocation` のスキルも `/` では使える。写しは発話に残る。
#[tokio::test(flavor = "multi_thread")]
async fn a_slash_invocation_expands_the_skill_body_after_the_message() {
    let v = village("slash", &["pdf", "deploy"], vec![]).await;
    let id = AgentId::from("agent_1");
    v.orchestrator
        .send_user_message_with_skill(&id, "7203.pdf", &[], Vec::new(), &[], &[], Some("pdf"))
        .await
        .unwrap();
    settle().await;
    v.orchestrator
        .send_user_message_with_skill(&id, "", &[], Vec::new(), &[], &[], Some("deploy"))
        .await
        .unwrap();
    settle().await;
    let (first, second) = {
        let seen = v.seen.lock().unwrap();
        (seen[0].messages.last().unwrap().content.clone(), seen[1].messages.last().unwrap().content.clone())
    };
    assert!(first.contains("7203.pdf"), "{first}");
    assert!(first.contains("<skill name=\"pdf\">"), "{first}");
    assert!(first.contains("PDF-BODY 7203.pdf を開く"), "$ARGUMENTS が差し込まれる: {first}");
    assert!(!first.contains("description:"), "前付けは入れない: {first}");
    assert!(second.contains("DEPLOY-BODY"), "{second}");
    let message = v.orchestrator.message_log(None).await.into_iter().rev().find(|m| m.skill.is_some()).unwrap();
    assert_eq!(message.skill.unwrap().name, "deploy", "写しは発話に残る");
}

/// 選んでいない名前・検査に落ちた名前は送信ごと断る（何も配送しない）。
#[tokio::test(flavor = "multi_thread")]
async fn an_unselected_or_broken_skill_refuses_the_whole_message() {
    let v = village("refuse", &["pdf", "broken"], vec![]).await;
    let id = AgentId::from("agent_1");
    for name in ["weekly", "broken", "nope", "../pdf"] {
        let err = v
            .orchestrator
            .send_user_message_with_skill(&id, "x", &[], Vec::new(), &[], &[], Some(name))
            .await
            .expect_err(name);
        assert_eq!(err.code(), "INVALID_SKILL", "{name}");
    }
    settle().await;
    assert!(v.seen.lock().unwrap().is_empty(), "何も配送しない");
}

/// 役職の雛形の `skills` は新規作成のときだけ流し込む。
#[tokio::test(flavor = "multi_thread")]
async fn a_role_fills_skills_only_at_creation() {
    let v = village("role", &[], vec![]).await;
    let role = AgentRole {
        id: "research".into(),
        name: "調査役".into(),
        description: "テスト用".into(),
        color: None,
        defaults: fuseforks_core::AgentRoleDefaults {
            skills: Some(vec!["pdf".into(), "missing".into()]),
            ..Default::default()
        },
        unknown: Default::default(),
    };
    v.orchestrator.upsert_role(role).await.unwrap();
    let mut spec = AgentSpec::new(AgentId::from("agent_2"), "ジェミー", "tpl");
    spec.role_id = Some("research".into());
    v.orchestrator.create_agent(spec).await.unwrap();
    let snapshot = v.orchestrator.snapshots().await.into_iter().find(|s| s.id.as_str() == "agent_2").unwrap();
    assert_eq!(snapshot.skills, vec!["pdf".to_owned(), "missing".to_owned()], "名前の存在は検査しない");
}
