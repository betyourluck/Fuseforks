//! 個体の Construct.md と SKILL.md を Soul.md 1 枚へ畳む移行（Spec 83 D2・skills_contract 2）。
//!
//! **ファイルの読み書きだけで書く**（新しい型を名指ししない）。移行は起動時（bootstrap）の
//! 1 回で、判定はファイルの有無 — 中身の空かどうかでは見ない。旧ファイルは消さない。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fuseforks_core::model::{AgentId, AgentSpec, ModelTemplate};
use fuseforks_core::{ConfigStore, HttpBackendFactory, InMemorySecretStore, Orchestrator, OrchestratorConfig};

/// テスト用の一時ディレクトリ。終了時に破棄する。
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "fuseforks-soul-migration-{tag}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn agent_file(&self, id: &str, file: &str) -> PathBuf {
        self.0.join("agents").join(id).join(file)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn boot(dir: &Path) -> Orchestrator {
    let secrets: Arc<dyn fuseforks_core::SecretStore> = Arc::new(InMemorySecretStore::new());
    Orchestrator::bootstrap(
        ConfigStore::new(dir),
        Arc::new(HttpBackendFactory::echo_on_failure(Arc::clone(&secrets))),
        secrets,
        OrchestratorConfig::default(),
    )
    .await
    .expect("bootstrap できること")
}

/// 空の村を起こし、個体を作ってから閉じる（world.json に個体が載る）。
async fn village_with(dir: &TempDir, ids: &[&str]) {
    let orchestrator = boot(&dir.0).await;
    orchestrator
        .upsert_template(ModelTemplate::new("tpl", "既定", "mock-model"))
        .await
        .unwrap();
    for id in ids {
        orchestrator
            .create_agent(AgentSpec::new(AgentId::from(*id), *id, "tpl"))
            .await
            .unwrap();
    }
    close(orchestrator).await;
}

/// アプリを閉じる（走っている個体は無いので落とすだけ。保存先のファイルを手放させる）。
async fn close(orchestrator: Orchestrator) {
    drop(orchestrator);
    tokio::task::yield_now().await;
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn read(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// 旧 2 枚は今のプロンプトと同じ順（Construct → SKILL）で空行をはさんで連結される。旧ファイルは残る。
#[tokio::test(flavor = "multi_thread")]
async fn both_legacy_files_are_joined_into_soul_in_prompt_order() {
    let dir = TempDir::new("both");
    village_with(&dir, &["agent_1"]).await;
    write(&dir.agent_file("agent_1", "Construct.md"), "運用の規則A");
    write(&dir.agent_file("agent_1", "SKILL.md"), "役割と人格B");

    close(boot(&dir.0).await).await;

    assert_eq!(read(&dir.agent_file("agent_1", "Soul.md")).as_deref(), Some("運用の規則A\n\n役割と人格B"));
    assert_eq!(read(&dir.agent_file("agent_1", "Construct.md")).as_deref(), Some("運用の規則A"), "旧ファイルは消さない");
    assert_eq!(read(&dir.agent_file("agent_1", "SKILL.md")).as_deref(), Some("役割と人格B"), "旧ファイルは消さない");
}

/// 片方しか無ければ、そのまま Soul.md になる（空行も足さない）。
#[tokio::test(flavor = "multi_thread")]
async fn a_single_legacy_file_becomes_soul_as_is() {
    let dir = TempDir::new("single");
    village_with(&dir, &["agent_1", "agent_2"]).await;
    write(&dir.agent_file("agent_1", "SKILL.md"), "SKILL だけ");
    write(&dir.agent_file("agent_2", "Construct.md"), "Construct だけ");

    close(boot(&dir.0).await).await;

    assert_eq!(read(&dir.agent_file("agent_1", "Soul.md")).as_deref(), Some("SKILL だけ"));
    assert_eq!(read(&dir.agent_file("agent_2", "Soul.md")).as_deref(), Some("Construct だけ"));
}

/// Soul.md が既にあれば、空でも書き換えない（利用者が空にしたのを移行が戻さない）。
/// 旧ファイルが両方無い個体には Soul.md を作らない。
#[tokio::test(flavor = "multi_thread")]
async fn an_existing_soul_is_never_overwritten_even_when_empty() {
    let dir = TempDir::new("existing");
    village_with(&dir, &["agent_1", "agent_2"]).await;
    write(&dir.agent_file("agent_1", "Construct.md"), "旧い本文");
    write(&dir.agent_file("agent_1", "SKILL.md"), "旧い本文 2");
    write(&dir.agent_file("agent_1", "Soul.md"), "");

    close(boot(&dir.0).await).await;

    assert_eq!(read(&dir.agent_file("agent_1", "Soul.md")).as_deref(), Some(""), "空の Soul.md を上書きしない");
    assert_eq!(read(&dir.agent_file("agent_2", "Soul.md")), None, "旧ファイルの無い個体には作らない");
}

/// 2 回目の起動は何もしない（1 回だけ）。移行の後に旧ファイルを書き換えても Soul.md は動かない。
#[tokio::test(flavor = "multi_thread")]
async fn the_migration_runs_only_once() {
    let dir = TempDir::new("once");
    village_with(&dir, &["agent_1"]).await;
    write(&dir.agent_file("agent_1", "SKILL.md"), "初版");
    close(boot(&dir.0).await).await;
    write(&dir.agent_file("agent_1", "SKILL.md"), "旧版で書き換えた");
    close(boot(&dir.0).await).await;

    assert_eq!(read(&dir.agent_file("agent_1", "Soul.md")).as_deref(), Some("初版"));
}

/// プロンプトは Soul.md を `## Soul` の 1 節で安定部に入れる。旧ファイルは読まない。
#[tokio::test]
async fn the_prompt_reads_soul_and_ignores_the_legacy_files() {
    let dir = TempDir::new("prompt");
    write(&dir.agent_file("agent_1", "Soul.md"), "人格の本文");
    write(&dir.agent_file("agent_1", "Construct.md"), "旧い運用");
    write(&dir.agent_file("agent_1", "SKILL.md"), "旧い手順");
    let store = ConfigStore::new(&dir.0);
    let spec = AgentSpec::new(AgentId::from("agent_1"), "ザリ", "tpl");
    let (prompt, stable_len) = store
        .compose_system_prompt(&spec, false, None, fuseforks_core::world::Language::Ja)
        .await
        .unwrap();

    assert!(prompt.contains("## Soul\n人格の本文\n\n"), "{prompt}");
    assert!(!prompt.contains("旧い運用") && !prompt.contains("旧い手順"), "旧ファイルは読まない: {prompt}");
    assert!(!prompt.contains("## Construct") && !prompt.contains("## Skill\n"), "{prompt}");
    let stable: String = prompt.chars().take(stable_len).collect();
    assert!(stable.ends_with("## Soul\n人格の本文\n\n"), "Soul は安定部の末尾: {stable}");
}

/// 設定ダイアログの移行の案内（Spec 83 追補）: 残っている旧ファイルの名前を Construct → SKILL の順で返す。
/// 移行の後も旧ファイルは残るので案内は出続け、利用者が消せば空になる。登録の無い個体は断る。
#[tokio::test(flavor = "multi_thread")]
async fn legacy_files_are_listed_until_the_user_removes_them() {
    let dir = TempDir::new("legacy-list");
    village_with(&dir, &["agent_1", "agent_2", "agent_3"]).await;
    write(&dir.agent_file("agent_1", "SKILL.md"), "人格");
    write(&dir.agent_file("agent_1", "Construct.md"), "規則");
    write(&dir.agent_file("agent_2", "SKILL.md"), "人格だけ");

    let orchestrator = boot(&dir.0).await;
    assert_eq!(
        orchestrator.legacy_soul_files(&AgentId::from("agent_1")).await.unwrap(),
        vec!["Construct.md".to_owned(), "SKILL.md".to_owned()],
        "移行で Soul.md ができても旧ファイルは残るので、案内は出続ける"
    );
    assert_eq!(
        orchestrator.legacy_soul_files(&AgentId::from("agent_2")).await.unwrap(),
        vec!["SKILL.md".to_owned()]
    );
    assert!(orchestrator.legacy_soul_files(&AgentId::from("agent_3")).await.unwrap().is_empty());

    std::fs::remove_file(dir.agent_file("agent_1", "Construct.md")).unwrap();
    std::fs::remove_file(dir.agent_file("agent_1", "SKILL.md")).unwrap();
    assert!(
        orchestrator.legacy_soul_files(&AgentId::from("agent_1")).await.unwrap().is_empty(),
        "利用者が消せば案内は出なくなる"
    );
    assert!(orchestrator.legacy_soul_files(&AgentId::from("nobody")).await.is_err());
    close(orchestrator).await;
}
