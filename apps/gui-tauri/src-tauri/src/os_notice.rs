//! OS の通知を出し、押されたら窓を前面へ戻す（2026-12-17）。
//!
//! それまでは画面が `tauri-plugin-notification` の `sendNotification` で出していたが、
//! **プラグインのデスクトップ実装は通知の戻り値を捨てている**（2.4.0 の `desktop.rs` の `show` —
//! `notify_rust` の `NotificationHandle` を受け取らずに捨てる）ので、押されたことを受け取る口が無かった。
//! ここで OS ごとの下位クレートを直接呼び、押されたら [`crate::tray::show_main`] を呼ぶ
//! （トレイに隠れていても、最小化していても戻る — 2 回目の起動と同じ 1 実装）。
//!
//! - **Windows**: `tauri-winrt-notification` の `on_activated`（トーストの本文を押したときの WinRT の
//!   `Activated` イベント。プロセスが動いている間だけ届く）
//! - **Linux など XDG**: `notify-rust` に既定のアクション `default` を足し、別のスレッドで押されるのを待つ
//!   （通知が閉じればスレッドも終わる）
//! - **macOS**: プラグインのまま。押したときにアプリが前に出るかは OS 次第で、**確かめていない**
//!
//! **出すかどうかの判断も、見出しと本文もここでは決めない**（`lib/osNotice.ts`）。権限の確認も画面側
//! （`lib/osNotify.ts`）のまま — プラグインの権限の口を使い続ける。

use std::path::Path;

/// 押されたときに `fuseforks.log` へ残す 1 行。**どの OS の経路で届いたか**だけを書く
/// （見出しも本文も書かない — 答えの先頭が載っている）。
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn note_activated(via: &str) {
    fuseforks_core::note!("os notice: activated via={via}");
}

/// Windows で登録済みの AppUserModelID を名乗るか。**プラグインと同じ規則**（2.4.0 の `desktop.rs`）—
/// 実行ファイルが `target\debug` か `target\release` に居る（＝開発ビルド）ときは名乗らない。
/// 登録されていない ID を名乗ると、トーストが 1 枚も出ない。
///
/// プラグインは文字列の末尾で比べているが、ここではパスの最後の 2 つの部品で比べる
/// （区切りの文字に依らないので、どの OS でも単体テストが回る）。
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn uses_registered_app_id(exe_dir: &Path) -> bool {
    let mut parts = exe_dir.components().rev().map(|c| c.as_os_str().to_string_lossy());
    let last = parts.next();
    let parent = parts.next();
    !matches!(
        (parent.as_deref(), last.as_deref()),
        (Some("target"), Some("debug" | "release"))
    )
}

/// XDG の通知で、押されたのが本文（既定のアクション）か。閉じた・時間切れは `__closed` で届く。
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
pub(crate) fn is_body_click(action: &str) -> bool {
    action == DEFAULT_ACTION
}

/// XDG の既定のアクションの識別子。多くの通知サーバーはこの名前のアクションをボタンにせず、
/// 本文を押したときに呼ぶ。
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
const DEFAULT_ACTION: &str = "default";

/// 通知を出す。押されたら窓を前面へ戻す。
pub fn show(app: &tauri::AppHandle, title: &str, body: Option<&str>) -> Result<(), String> {
    platform::show(app, title, body)
}

#[cfg(windows)]
mod platform {
    use tauri_winrt_notification::{Duration, Toast};

    pub fn show(app: &tauri::AppHandle, title: &str, body: Option<&str>) -> Result<(), String> {
        let exe = tauri::utils::platform::current_exe().map_err(|e| e.to_string())?;
        let exe_dir = exe.parent().ok_or("実行ファイルのフォルダが分かりません")?;
        let identifier = app.config().identifier.clone();
        let app_id = if super::uses_registered_app_id(exe_dir) {
            identifier.as_str()
        } else {
            Toast::POWERSHELL_APP_ID
        };
        let handle = app.clone();
        // 見た目はプラグイン（notify-rust の build_toast）と同じ組み方 — 見出し / 空の 2 行目 / 本文 /
        // 音なし / 短い表示。押したときの動きだけが増える。
        Toast::new(app_id)
            .title(title)
            .text1("")
            .text2(body.unwrap_or(""))
            .sound(None)
            .duration(Duration::Short)
            .on_activated(move |_action| {
                super::note_activated("windows");
                crate::tray::show_main(&handle);
                Ok(())
            })
            .show()
            .map_err(|e| format!("{e:?}"))
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod platform {
    pub fn show(app: &tauri::AppHandle, title: &str, body: Option<&str>) -> Result<(), String> {
        let mut notification = notify_rust::Notification::new();
        notification
            .summary(title)
            .body(body.unwrap_or(""))
            .auto_icon()
            .action(super::DEFAULT_ACTION, super::DEFAULT_ACTION);
        let shown = notification.show().map_err(|e| e.to_string())?;
        let handle = app.clone();
        // 待ちは D-Bus の受信で塞がるので別のスレッドへ。通知が閉じれば `__closed` で返って終わる。
        std::thread::spawn(move || {
            shown.wait_for_action(|action| {
                if super::is_body_click(action) {
                    super::note_activated("xdg");
                    crate::tray::show_main(&handle);
                }
            });
        });
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use tauri_plugin_notification::NotificationExt;

    /// macOS はプラグインのまま（NSUserNotificationCenter の同期の待ちはメインの run loop に寄りかかり、
    /// Tauri の delegate と取り合う恐れがある。手元に macOS が無く確かめられない）。
    pub fn show(app: &tauri::AppHandle, title: &str, body: Option<&str>) -> Result<(), String> {
        let mut builder = app.notification().builder().title(title);
        if let Some(body) = body {
            builder = builder.body(body);
        }
        builder.show().map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn development_builds_do_not_claim_the_registered_app_id() {
        for dir in [
            PathBuf::from("D:/Github/Fuseforks/target/debug"),
            PathBuf::from("D:/Github/Fuseforks/target/release"),
            PathBuf::from("/home/u/fuseforks/target/debug"),
        ] {
            assert!(!uses_registered_app_id(&dir), "{}", dir.display());
        }
    }

    #[test]
    fn installed_builds_claim_the_registered_app_id() {
        for dir in [
            PathBuf::from("C:/Program Files/fuseforks"),
            PathBuf::from("C:/Users/u/AppData/Local/fuseforks"),
            // 名前に debug を含むだけのフォルダは開発ビルドではない
            PathBuf::from("C:/tools/debug"),
            PathBuf::from("C:/target/debugger"),
        ] {
            assert!(uses_registered_app_id(&dir), "{}", dir.display());
        }
    }

    #[test]
    fn only_the_default_action_counts_as_a_body_click() {
        assert!(is_body_click("default"));
        assert!(!is_body_click("__closed"));
        assert!(!is_body_click(""));
    }
}
