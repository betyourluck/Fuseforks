//! 予定の前判定（Spec 28）を**この端末で実行してよいか**の記録。
//!
//! ## なぜ workspace の外に置くのか
//!
//! `schedules.json` は**村の内容物**なので配布に載る。承認を同じ場所へ書くと
//! **承認ごと配られ**、他人が用意したコマンドが受け取った側で黙って走る。
//! 攻撃者が書けるファイルに承認を書いても防御にならない。
//!
//! ゆえに置き場は `{app_data_dir}`（Spec 25 が合鍵で使った棚と同じ）。
//! **「村を配っても承認は付いてこない」が構造で成立する。**
//!
//! ## 保存するのはハッシュだけ
//!
//! コマンド行の原文は書かない。書くと、このファイルが
//! **「この端末で実行できるコマンドの一覧」**になる。承認ダイアログが表示する
//! 原文は `schedules.json` 側から読めば足りるので、**守る対象そのものを消す。**
//!
//! ## 書くのは人のクリックだけ
//!
//! 承認を足す関数は `tauri::command` の層からしか呼べない（`pub` にせず
//! モジュール内へ閉じ、公開するのは `AppState` 経由の 3 本だけ）。
//! **モデルが `schedules.json` を `file write` で書いても承認は付かない** —
//! 「呼ばない約束」ではなく「呼べない構造」で守る。
//!
//! **Spec 65 で書き手が 1 つ増えた — `bake`**（[`carried_file`]。crate の外へは出さない）。
//! 運ぶのは**元の棚で人が承認済み**の前判定・後判定だけで、`command` と `args` は 1 文字も変えず、
//! 変わるのは人が `--map` で明示した `cwd` だけ（`container_contract` 9）。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use fuseforks_core::orchestrator::ProbeApprovals;
use fuseforks_core::schedule::ScheduledTask;
use serde::{Deserialize, Serialize};

/// 承認ファイルの名前（`{app_data_dir}/probe_approvals.json`）。
pub const APPROVALS_FILE: &str = "probe_approvals.json";

/// ファイルの中身。**欄は 1 つだけ。**
///
/// 増やしたくなったら、それは承認以外の何かを持ち込もうとしている合図。
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct Stored {
    /// 承認済みの鍵（`SHA-256` の 16 進小文字 64 桁）。
    hashes: Vec<String>,
}

/// 端末側の承認台帳。
pub struct ApprovalStore {
    path: PathBuf,
    hashes: std::sync::RwLock<HashSet<String>>,
    /// 読めなかった理由。**読めない間は書き込みを拒む。**
    ///
    /// 既定を書き戻すと、壊れる前に人が承認した記録を捨てることになる
    /// （`failures.md` #70 — 読みの安全側と書きの安全側は別）。
    blocked: Option<String>,
}

impl ApprovalStore {
    /// 承認ファイルを読み込む。**読めなければ空**（＝どの前判定も走らない）。
    ///
    /// 未作成（`NotFound`）だけが「まだ 1 件も承認していない」。それ以外の読み取りエラーは解析の失敗と
    /// 同じく「読めない」で、書き込みを拒む（Spec 77 #5。旧実装は読み取りエラーを未作成と読み、次の承認で
    /// それまでの承認を全部消していた — 契約の「読めない probe_approvals.json は…既定を書き戻さない」に反する）。
    pub fn load(app_data_dir: &Path) -> Self {
        let path = app_data_dir.join(APPROVALS_FILE);
        let (hashes, blocked) = match crate::settings_file::load::<Stored>(&path) {
            Ok(stored) => (
                stored
                    .map(|stored| stored.hashes.into_iter().collect())
                    .unwrap_or_default(),
                None,
            ),
            Err(err) => {
                // 空として扱うのは**安全側**（全部の前判定が unapproved になる
                // だけで、危険側へは倒れない）。ただし書き戻さない。
                fuseforks_core::note!(
                    "WARN probe approvals: {APPROVALS_FILE} が読めません（前判定は実行されません）: {err}"
                );
                (HashSet::new(), Some(err))
            }
        };
        Self {
            path,
            hashes: std::sync::RwLock::new(hashes),
            blocked,
        }
    }

    /// 承認を足して保存する。**呼べるのは保存 IPC だけ。**
    ///
    /// # Errors
    /// ファイルが読めていない、または書き込みに失敗した場合。
    pub fn approve(&self, key: String) -> Result<(), String> {
        self.mutate(|set| {
            set.insert(key);
        })
    }

    /// いま使われていない承認を落とす。
    ///
    /// 時計で切らないのは、判定に壁時計を持ち込むとテストが時刻に依存するため
    /// （`schedule.rs` の「内部で `Local::now()` を呼ばない」と同じ規律）。
    /// **予定を消せば承認も消える**ので、肥大化はこれで止まる。
    ///
    /// **目標の完了の検査も生存に数える**（Spec 92）。目標を作る・直す・消す IPC（P4）もここを通す。
    ///
    /// **呼び出し元は列挙する**（`create_schedule` / `update_schedule` /
    /// `delete_schedule`。増えたら行を足すことが更新になる — `failures.md` #67）。
    /// 初版は「保存のたびに呼ぶ」とだけ書いて `create_schedule` からしか
    /// 呼んでおらず、**doc の「予定を消せば承認も消える」が嘘だった**
    /// （`failures.md` #88）。**この関数の単体テストは呼ばれていることを
    /// 1 ミリも保証しない** ので、配線は `schedule_probe_approval_wiring.rs` が留める。
    ///
    /// # Errors
    /// ファイルが読めていない、または書き込みに失敗した場合。
    pub fn retain_for(
        &self,
        tasks: &[ScheduledTask],
        goals: &[fuseforks_core::goal::Goal],
        village_id: &str,
    ) -> Result<(), String> {

        // **前判定と後判定の両方を生存に数える**（Spec 46）。後判定を数え
        // 忘れると、予定を 1 件作るたびの掃除が検収の承認を落とし、
        // 次の発火が `unapproved` で確定する — 人が押したのに走らない形。
        let live: HashSet<String> = tasks
            .iter()
            .flat_map(|task| {
                task.probe
                    .iter()
                    .chain(task.acceptance.as_ref().map(|acceptance| &acceptance.probe))
            })
            // 目標の完了の検査も数える（Spec 92・`goal_contract` 17）。終わった目標の検査も残す —
            // 再開すれば、次の精算でまた走る。
            .chain(goals.iter().filter_map(|goal| goal.done_check.as_ref()))
            .map(|probe| probe.approval_key(village_id))
            .collect();
        self.mutate(|set| set.retain(|key| live.contains(key)))
    }

    /// 読み書きの共通経路。**書き込みロックを持ったまま、編集 → ファイルへ書く → 書けなければ編集前へ
    /// 戻す**（Spec 77 #4b）。ロックの外で書くと、並んだ 2 つの編集が古い内容で互いを踏み合い、書けなかった
    /// 編集がメモリにだけ残る（消したはずの承認が次の起動で戻る / 書けなかった承認が今だけ効く）。
    fn mutate(&self, edit: impl FnOnce(&mut HashSet<String>)) -> Result<(), String> {
        if let Some(reason) = &self.blocked {
            return Err(format!(
                "{APPROVALS_FILE} が読めないため保存できません。ファイルを直すか削除してください（{reason}）"
            ));
        }
        // 毒されたロックでは書かない（Spec 77 #4a — 中身の整合を保証できない）。
        let mut guard = self.hashes.write().map_err(|_| {
            format!("{APPROVALS_FILE} の記録が壊れた状態のため保存できません（アプリを再起動してください）")
        })?;
        let before = guard.clone();
        edit(&mut guard);
        // **並びを固定して書く。** 同じ内容で保存し直したときに
        // ファイルが変わると、差分が「何か変わった」と嘘をつく。
        let mut hashes: Vec<String> = guard.iter().cloned().collect();
        hashes.sort_unstable();
        let written = serde_json::to_string_pretty(&Stored { hashes })
            .map_err(|err| err.to_string())
            // 一時ファイルへ書いて rename（Spec 77 N3）。本名へ直に書いて途中で落ちると、壊れた JSON が
            // 残り、次の起動で人が直すまで前判定と後判定が全部止まる。
            .and_then(|raw| {
                crate::settings_file::write_atomic(&self.path, raw.as_bytes()).map_err(|err| err.to_string())
            });
        if written.is_err() {
            *guard = before;
        }
        written
    }
}

/// `bake` の写しの棚に置く承認ファイルの中身を、運ぶ承認だけで**作り直す**（Spec 65 D4）。
/// 書くのは `bake` の適用の段（検査が全部通ってから）で、書いた後に
/// [`restrict_permissions`] を掛ける。
///
/// 再 `bake` でも足し合わせない — 写し先の古い鍵は残さない（コンテナの中で承認が増える経路は
/// 無いので、作り直して失うものは無い）。並びは固定（[`ApprovalStore`] と同じ形で書く）。
pub(crate) fn carried_file(keys: impl IntoIterator<Item = String>) -> String {
    let mut hashes: Vec<String> = keys.into_iter().collect::<HashSet<_>>().into_iter().collect();
    hashes.sort_unstable();
    serde_json::to_string_pretty(&Stored { hashes }).expect("文字列の配列は必ず直列化できる")
}

impl ProbeApprovals for ApprovalStore {
    fn is_approved(&self, key: &str) -> bool {
        match self.hashes.read() {
            Ok(guard) => guard.contains(key),
            // 毒されたロックで承認を通さない。**読めないなら走らせない側へ倒す**（Spec 77 #4a — 旧実装は
            // コメントと逆に中身を取り戻して通していた）。
            Err(_) => false,
        }
    }
}

/// 承認ファイルを本人だけが読める権限にする（Unix のみ。実装は棚の共通部分 `settings_file`）。
///
/// **Windows では何もしない**。**中身がハッシュだけなのは、この前提の保険**。`bake` が写しの棚へ
/// 承認ファイルを書いた後にも掛ける。
pub(crate) use crate::settings_file::restrict_permissions;

#[cfg(test)]
mod tests {
    use super::*;
    use fuseforks_core::schedule::{Recurrence, ScheduledTask};
    use fuseforks_core::schedule_probe::ScheduleProbe;

    fn temp_dir(tag: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "fuseforks-approvals-{tag}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn probe(command: &str) -> ScheduleProbe {
        ScheduleProbe {
            command: command.to_owned(),
            args: vec!["watch.py".to_owned()],
            expect: "CHANGED".to_owned(),
            timeout_secs: 60,
            cwd: None,
        }
    }

    fn task_with(probe: Option<ScheduleProbe>) -> ScheduledTask {
        ScheduledTask {
            id: "t1".to_owned(),
            to: fuseforks_core::model::AgentId::from("agent_01"),
            message: "見張って".to_owned(),
            recurrence: Recurrence::Interval { every_minutes: 5 },
            created_at_ms: 0,
            last_consumed_due_ms: None,
            enabled: true,
            probe,
            session_mode: fuseforks_core::schedule_probe::SessionMode::Continue,
            summarize_after: false,
            acceptance: None,
            auto_approve_plans: false,
            goal_id: None,
        }
    }

    #[test]
    fn a_poisoned_lock_approves_nothing() {
        // Spec 77 #4a — コメントは「毒されたロックで承認を通さない」、実装は中身を取り戻して通していた。
        let dir = temp_dir("poisoned");
        let store = ApprovalStore::load(&dir);
        store.approve("k".repeat(64)).unwrap();
        let poison = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = store.hashes.write().unwrap();
            panic!("ロックの中で落ちる");
        }));
        assert!(poison.is_err());
        assert!(store.hashes.is_poisoned(), "前提: ロックが毒されている");
        assert!(!store.is_approved(&"k".repeat(64)), "毒されたロックで承認を通さない");
        assert!(store.approve("m".repeat(64)).is_err(), "毒されたロックで書かない");
    }

    #[test]
    fn a_failed_write_leaves_memory_as_it_was() {
        // Spec 77 #4b — 書き込みに失敗してもメモリは編集済みのままで、ファイルと食い違っていた
        // （消したはずの承認が次の起動で戻る / 書けなかった承認が今の起動の間だけ効く）。
        let dir = temp_dir("write-fails");
        let store = ApprovalStore::load(&dir);
        // 本名の位置に中身のあるフォルダを置き、一時ファイルからの置き換えを失敗させる。
        let target = dir.join(APPROVALS_FILE);
        std::fs::create_dir_all(target.join("occupied")).unwrap();
        let key = "a".repeat(64);
        assert!(store.approve(key.clone()).is_err(), "前提: 書き込みが失敗する");
        assert!(!store.is_approved(&key), "書けなかった承認は効かない");
    }

    #[test]
    fn an_unknown_key_is_not_approved() {
        let dir = temp_dir("unknown");
        let store = ApprovalStore::load(&dir);
        assert!(!store.is_approved("deadbeef"));
    }

    #[test]
    fn an_approval_survives_a_reload() {
        let dir = temp_dir("reload");
        let key = probe("python").approval_key("v1");
        {
            let store = ApprovalStore::load(&dir);
            store.approve(key.clone()).unwrap();
            assert!(store.is_approved(&key));
        }
        let reopened = ApprovalStore::load(&dir);
        assert!(reopened.is_approved(&key), "承認は起動をまたいで残ること");
    }

    #[test]
    fn only_hashes_are_written_to_disk() {
        // **原文が残ると、このファイルが実行可能なコマンドの一覧になる。**
        let dir = temp_dir("hashonly");
        let store = ApprovalStore::load(&dir);
        store.approve(probe("python").approval_key("v1")).unwrap();

        let raw = std::fs::read_to_string(dir.join(APPROVALS_FILE)).unwrap();
        assert!(!raw.contains("python"), "コマンド名が残ってはいけない: {raw}");
        assert!(!raw.contains("watch.py"), "引数が残ってはいけない: {raw}");
        assert!(raw.contains("hashes"), "{raw}");
    }

    #[test]
    fn cleanup_drops_approvals_no_schedule_uses() {
        let dir = temp_dir("cleanup");
        let store = ApprovalStore::load(&dir);
        let live = probe("python").approval_key("v1");
        let stale = probe("curl").approval_key("v1");
        store.approve(live.clone()).unwrap();
        store.approve(stale.clone()).unwrap();

        store
            .retain_for(&[task_with(Some(probe("python")))], &[], "v1")
            .unwrap();

        assert!(store.is_approved(&live), "使われている承認は残ること");
        assert!(
            !store.is_approved(&stale),
            "どの予定も使わない承認は落ちること（肥大化を時計ではなく参照で止める）"
        );
    }

    /// 後判定の承認は掃除で消えない（Spec 46 — `retain_for` の生存集合に
    /// 前判定と後判定の**両方**が入る。数え忘れると、予定を作るたびの掃除が
    /// 検収の承認を落とし、人が押したのに次の発火が `unapproved` で確定する）。
    #[test]
    fn cleanup_keeps_acceptance_approvals_alive() {
        let dir = temp_dir("cleanup-acceptance");
        let store = ApprovalStore::load(&dir);
        let acceptance_probe = probe("verify.py の中身");
        let key = acceptance_probe.approval_key("v1");
        store.approve(key.clone()).unwrap();

        let mut task = task_with(None);
        task.acceptance = Some(fuseforks_core::schedule::Acceptance {
            probe: acceptance_probe,
            max_attempts: 2,
        });
        store.retain_for(&[task], &[], "v1").unwrap();

        assert!(
            store.is_approved(&key),
            "後判定だけの予定でも承認は生存に数えられること"
        );
    }

    /// 目標の完了の検査の承認は掃除で消えない（Spec 92・`goal_contract` 17）。数え忘れると、予定を 1 件
    /// 触るたびの掃除が承認を落とし、精算のたびの検査が `unapproved` で確定して、目標が達成にならない。
    #[test]
    fn cleanup_keeps_goal_done_check_approvals_alive() {
        let dir = temp_dir("cleanup-goal");
        let store = ApprovalStore::load(&dir);
        let done_check = probe("done.py の中身");
        let key = done_check.approval_key("v1");
        let stale = probe("curl").approval_key("v1");
        store.approve(key.clone()).unwrap();
        store.approve(stale.clone()).unwrap();

        let goal: fuseforks_core::goal::Goal = serde_json::from_value(serde_json::json!({
            "id": "g1",
            "title": "移行",
            "objective": "旧 API の呼び出しを 0 にする",
            "owner": "agent_01",
            "status": { "kind": "achieved", "by": "user" },
            "doneCheck": done_check,
            "createdAtMs": 1,
        }))
        .unwrap();
        store.retain_for(&[task_with(None)], &[goal], "v1").unwrap();

        assert!(store.is_approved(&key), "目標の完了の検査の承認は残る（終わった目標でも、再開すれば検査が走る）");
        assert!(!store.is_approved(&stale), "どこからも使われない承認は落ちる");
    }

    #[test]
    fn cleanup_with_no_probes_empties_the_ledger() {
        let dir = temp_dir("cleanup-empty");
        let store = ApprovalStore::load(&dir);
        store.approve(probe("python").approval_key("v1")).unwrap();
        store.retain_for(&[task_with(None)], &[], "v1").unwrap();
        assert!(!store.is_approved(&probe("python").approval_key("v1")));
    }

    #[test]
    fn a_broken_file_blocks_writing_instead_of_overwriting_it() {
        // 読めないファイルへ既定を書き戻すと、人が承認した記録を捨てる（#70）。
        let dir = temp_dir("broken");
        std::fs::write(dir.join(APPROVALS_FILE), "{ これは JSON ではない").unwrap();

        let store = ApprovalStore::load(&dir);
        assert!(!store.is_approved("anything"), "読めない間は誰も承認されない");
        let err = store.approve("abc".to_owned()).unwrap_err();
        assert!(err.contains(APPROVALS_FILE), "{err}");

        // ファイルは 1 バイトも変わっていない。
        let raw = std::fs::read_to_string(dir.join(APPROVALS_FILE)).unwrap();
        assert_eq!(raw, "{ これは JSON ではない");
    }

    #[test]
    fn saving_the_same_set_twice_produces_the_same_bytes() {
        // 並びが揺れると、差分が「何か変わった」と嘘をつく。
        let dir = temp_dir("stable");
        let store = ApprovalStore::load(&dir);
        store.approve(probe("python").approval_key("v1")).unwrap();
        store.approve(probe("curl").approval_key("v1")).unwrap();
        let first = std::fs::read_to_string(dir.join(APPROVALS_FILE)).unwrap();

        store.approve(probe("curl").approval_key("v1")).unwrap();
        let second = std::fs::read_to_string(dir.join(APPROVALS_FILE)).unwrap();
        assert_eq!(first, second);
    }
}
