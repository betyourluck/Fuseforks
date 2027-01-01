//! 目標の案（Spec 93）の計器の書式。ログは 1 プロセスに 1 つなので、1 本だけで独立した実行ファイルにする。

mod goal_suggestions_support;

use goal_suggestions_support::{good, ja, village};
use serde_json::json;

#[tokio::test]
async fn the_lines_name_the_outcome_and_never_the_text() {
    let dir = goal_suggestions_support::TempDir::new("log");
    let log = dir.0.join("fuseforks.log");
    fuseforks_core::open_log(&log).expect("開けること");
    let lines = || -> Vec<String> {
        std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .filter_map(|line| line.find("goal sugg").map(|at| line[at..].to_owned()))
            .collect()
    };

    let mut off = village("log-off", &[], true, fuseforks_core::world::Language::Ja).await;
    off.say("テイアン").await;
    assert!(lines().is_empty(), "許していない村では 1 行も増えない");

    let mut v = ja("log-on").await;
    v.suggest_all(vec![json!({ "scope": "here" }), good("ヒミツの移行")]).await;
    let first = v.orchestrator.goal_suggestions().await[0].suggestion.id.clone();
    v.orchestrator.dismiss_goal_suggestion(&first).await.unwrap();
    v.suggest(good("つぎ")).await;
    let second = v.orchestrator.goal_suggestions().await[0].suggestion.id.clone();
    let goal = v.orchestrator.accept_goal_suggestion(&second, None).await.unwrap().id;
    let chars = "旧 API の呼び出しを調べて置き換える\n終わりの条件: 旧 API の呼び出しが 0 件".chars().count();
    assert_eq!(
        lines(),
        [
            "goal suggest: agent=a suggestion=- outcome=here chars=0".to_owned(),
            format!("goal suggest: agent=a suggestion={first} outcome=recorded chars={chars}"),
            format!("goal suggestion: suggestion={first} decision=dismissed goal=-"),
            format!("goal suggest: agent=a suggestion={second} outcome=recorded chars={chars}"),
            format!("goal suggestion: suggestion={second} decision=accepted goal={goal}"),
        ]
    );
    let all = std::fs::read_to_string(&log).unwrap();
    assert!(!all.contains("ヒミツ") && !all.contains("旧 API"), "名前と本文は書かない");
}
