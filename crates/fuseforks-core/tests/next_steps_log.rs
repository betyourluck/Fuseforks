//! 次の候補の計器 `next steps:`（Spec 90 S90-11）。**ログは処理全体で 1 本なので別のテストバイナリにする。**

mod next_steps_support;

use next_steps_support::{Setup, village};

#[tokio::test]
async fn one_line_per_call_without_the_items() {
    let log = std::env::temp_dir().join(format!("fuseforks-next-log-{}.log", std::process::id()));
    let _ = std::fs::remove_file(&log);
    fuseforks_core::open_log(&log).unwrap();
    let v = village("log", Setup::default()).await;
    v.say("SECRET-REQUEST").await;
    v.settled().await;

    let text = std::fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = text.lines().filter(|l| l.contains("next steps:")).collect();
    assert_eq!(lines.len(), 1, "{text}");
    assert!(
        lines[0].contains("next steps: agent=a model=gen-model outcome=offered count=2 prompt=700 total=705 elapsed_ms="),
        "{}",
        lines[0]
    );
    for secret in ["SECRET-REQUEST", "例を見せて", "答えです"] {
        assert!(!text.contains(secret), "文がログに出ている: {secret}");
    }
}
