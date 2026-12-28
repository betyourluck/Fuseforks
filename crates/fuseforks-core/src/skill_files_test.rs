//! `skill_files.rs` の単体テスト（Spec 85 P1）。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use super::*;

static SEQ: AtomicU32 = AtomicU32::new(0);

/// テスト用の一時フォルダ。名前はプロセス ID + 通し番号（ナノ秒だけだと並列で衝突する）。
struct Temp(PathBuf);

impl Temp {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "fuseforks-skillfiles-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    /// `skills/<name>/` を作って返す。
    fn skill(&self, name: &str) -> PathBuf {
        let dir = self.0.join("skills").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn put(dir: &Path, relative: &str, bytes: &[u8]) {
    let mut path = dir.to_path_buf();
    path.extend(relative.split('/'));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn at(dir: &Path, relative: &str) -> PathBuf {
    let mut path = dir.to_path_buf();
    path.extend(relative.split('/'));
    path
}

/// フォルダへのリンク。Windows は管理者権限の要らないジャンクション、Unix は symlink。
fn link_dir(link: &Path, target: &Path) {
    #[cfg(windows)]
    {
        let out = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(link).arg(target).output().unwrap();
        assert!(out.status.success(), "ジャンクションを作れない");
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
}

/// ファイルへのリンク。Windows では権限が無いと作れないので、作れたかを返す。
fn link_file(link: &Path, target: &Path) -> bool {
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(target, link);
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, link);
    made.is_ok()
}

fn refused<T: std::fmt::Debug>(result: Result<T, FileError>) -> String {
    match result {
        Err(FileError::Refused(reason)) => reason,
        other => panic!("断るはずが {other:?}"),
    }
}

fn text_of(content: SkillFileContent) -> (String, String) {
    match content {
        SkillFileContent::Text { text, stamp } => (text, stamp),
        other => panic!("文字のファイルのはずが {other:?}"),
    }
}

fn no_trash(_: &Path) -> Result<(), String> {
    panic!("ごみ箱まで進んではいけない")
}

// ---- 字句 -------------------------------------------------------------------

#[test]
fn the_lexical_check_refuses_shapes_that_are_not_a_plain_relative_file_path() {
    assert_eq!(split_relative("references/vocab.md").unwrap(), ["references", "vocab.md"]);
    assert_eq!(split_relative("SKILL.md").unwrap(), ["SKILL.md"]);
    for bad in ["", "/a", "a/", "references/", "a//b", ".", "./a", "a/./b", "..", "a/../b", "a\\b", "a\0b"] {
        assert!(matches!(split_relative(bad), Err(FileError::Refused(_))), "{bad:?}");
    }
    let eight = ["d"; MAX_PATH_PARTS].join("/");
    assert!(split_relative(&eight).is_ok());
    assert!(matches!(split_relative(&format!("{eight}/x")), Err(FileError::Refused(_))));
}

#[test]
fn new_names_follow_one_rule_on_every_os() {
    for ok in ["vocab.md", "記録.md", ".hidden", "a b.txt", "console.md", &"a".repeat(FILE_NAME_MAX_BYTES)] {
        assert!(check_new_name(ok).is_ok(), "{ok}");
    }
    let too_long = "a".repeat(FILE_NAME_MAX_BYTES + 1);
    for bad in [
        "a:b", "a*b", "a?b", "a\"b", "a<b", "a>b", "a|b", "a\tb", " a", "a ", "a.", "con", "CON.md", "nul.txt",
        "Com1", "lpt9.md", &too_long,
    ] {
        assert!(matches!(check_new_name(bad), Err(FileError::Refused(_))), "{bad:?}");
    }
}

#[test]
fn the_root_skill_md_is_recognised_by_its_spelling_in_any_case() {
    assert!(is_root_skill_md(&["SKILL.md"]));
    assert!(is_root_skill_md(&["skill.md"]));
    assert!(is_root_skill_md(&["Skill.MD"]));
    assert!(!is_root_skill_md(&["references", "SKILL.md"]));
    assert!(!is_root_skill_md(&["SKILL.md.bak"]));
}

// ---- 読む・書く ---------------------------------------------------------------

#[test]
fn a_text_file_round_trips_with_a_stamp() {
    let temp = Temp::new("roundtrip");
    let dir = temp.skill("foo");
    put(&dir, "references/vocab.md", "語\n".as_bytes());

    let (text, stamp) = text_of(read(&dir, "references/vocab.md").unwrap());
    assert_eq!(text, "語\n");
    assert_eq!(stamp.len(), 64);

    let saved = write(&dir, "references/vocab.md", "語 2\n", &SkillFileExpected::Stamp { stamp }).unwrap();
    let SkillFileWriteOutcome::Saved { stamp: after } = saved else { panic!("{saved:?}") };
    assert_eq!(std::fs::read_to_string(at(&dir, "references/vocab.md")).unwrap(), "語 2\n");
    let (_, reread) = text_of(read(&dir, "references/vocab.md").unwrap());
    assert_eq!(after, reread, "書いた後の指紋は、読み直した指紋と同じ");
}

#[test]
fn a_missing_file_reads_as_absent_and_is_created_by_saving() {
    let temp = Temp::new("absent");
    let dir = temp.skill("foo");
    assert_eq!(read(&dir, "SKILL.md").unwrap(), SkillFileContent::Absent);
    // 付属ファイルの「無い」も同じ型（下書きの保存は、書く前に今の中身を読む — Spec 89）。
    assert_eq!(read(&dir, "references/none.md").unwrap(), SkillFileContent::Absent);
    let made = write(&dir, "references/none.md", "x", &SkillFileExpected::Absent).unwrap();
    assert!(matches!(made, SkillFileWriteOutcome::Saved { .. }));
    // 字句の拒否は「無い」にしない。
    refused(read(&dir, "../none.md"));

    let saved = write(&dir, "SKILL.md", "---\nname: foo\n---\n", &SkillFileExpected::Absent).unwrap();
    assert!(matches!(saved, SkillFileWriteOutcome::Saved { .. }));
    assert!(at(&dir, "SKILL.md").is_file());
}

#[test]
fn a_write_compares_the_stamp_and_leaves_the_file_alone_on_a_conflict() {
    let temp = Temp::new("conflict");
    let dir = temp.skill("foo");
    put(&dir, "a.md", b"one");
    let (_, stamp) = text_of(read(&dir, "a.md").unwrap());

    // 外で書き換えられた。
    put(&dir, "a.md", b"outside");
    let expected = SkillFileExpected::Stamp { stamp };
    assert_eq!(
        write(&dir, "a.md", "mine", &expected).unwrap(),
        SkillFileWriteOutcome::Conflict { now: ConflictNow::Changed }
    );
    assert_eq!(std::fs::read(at(&dir, "a.md")).unwrap(), b"outside", "食い違ったら書かない");

    // 無いはずが在る。
    assert_eq!(
        write(&dir, "a.md", "mine", &SkillFileExpected::Absent).unwrap(),
        SkillFileWriteOutcome::Conflict { now: ConflictNow::Appeared }
    );
    // 外で消された。
    std::fs::remove_file(at(&dir, "a.md")).unwrap();
    assert_eq!(
        write(&dir, "a.md", "mine", &expected).unwrap(),
        SkillFileWriteOutcome::Conflict { now: ConflictNow::Missing }
    );
    assert!(!at(&dir, "a.md").exists());

    // 「上書きする」は比べずに書く（消えていれば作る）。
    assert!(matches!(write(&dir, "a.md", "mine", &SkillFileExpected::Any).unwrap(), SkillFileWriteOutcome::Saved { .. }));
    put(&dir, "a.md", b"outside again");
    assert!(matches!(write(&dir, "a.md", "mine", &SkillFileExpected::Any).unwrap(), SkillFileWriteOutcome::Saved { .. }));
    assert_eq!(std::fs::read(at(&dir, "a.md")).unwrap(), b"mine");
}

#[test]
fn files_that_are_not_text_or_too_large_are_named_by_type_and_never_overwritten() {
    let temp = Temp::new("nottext");
    let dir = temp.skill("foo");
    put(&dir, "bin.dat", &[0u8, 1, 2, 3]);
    put(&dir, "latin.txt", &[0xff, 0xfe, b'a']);
    let big = vec![b'a'; usize::try_from(MAX_FILE_BYTES).unwrap() + 1];
    put(&dir, "big.txt", &big);

    assert_eq!(read(&dir, "bin.dat").unwrap(), SkillFileContent::NotText);
    assert_eq!(read(&dir, "latin.txt").unwrap(), SkillFileContent::NotText);
    assert_eq!(read(&dir, "big.txt").unwrap(), SkillFileContent::TooLarge { bytes: MAX_FILE_BYTES + 1 });

    for path in ["bin.dat", "latin.txt", "big.txt"] {
        refused(write(&dir, path, "text", &SkillFileExpected::Any));
    }
    assert_eq!(std::fs::read(at(&dir, "bin.dat")).unwrap(), [0u8, 1, 2, 3]);

    // 書く本文にも同じ上限。
    let huge = "a".repeat(usize::try_from(MAX_FILE_BYTES).unwrap() + 1);
    refused(write(&dir, "new.txt", &huge, &SkillFileExpected::Absent));
    assert!(!at(&dir, "new.txt").exists());
}

#[cfg(unix)]
#[test]
fn saving_keeps_the_executable_bit() {
    use std::os::unix::fs::PermissionsExt as _;
    let temp = Temp::new("execbit");
    let dir = temp.skill("foo");
    put(&dir, "scripts/run.sh", b"#!/bin/sh\n");
    let path = at(&dir, "scripts/run.sh");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    write(&dir, "scripts/run.sh", "#!/bin/sh\necho hi\n", &SkillFileExpected::Any).unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o755);
}

// ---- 作る・名前を変える・ごみ箱 -------------------------------------------------

#[test]
fn creating_makes_the_parents_and_refuses_what_already_exists() {
    let temp = Temp::new("create");
    let dir = temp.skill("foo");
    create(&dir, "references/deep/new.md").unwrap();
    assert_eq!(std::fs::read(at(&dir, "references/deep/new.md")).unwrap(), b"");

    refused(create(&dir, "references/deep/new.md"));
    refused(create(&dir, "references/deep")); // フォルダが在る
    refused(create(&dir, "references/deep/new.md/x.md")); // 途中がファイル
}

#[test]
fn a_new_name_is_checked_only_on_the_parts_that_do_not_exist_yet() {
    let temp = Temp::new("names");
    let dir = temp.skill("foo");
    refused(create(&dir, "con.md"));
    refused(create(&dir, "references/a?.md"));
    refused(create(&dir, "bad./x.md"));
    assert!(!at(&dir, "references").exists(), "断った呼び出しはフォルダを残さない");

    // 取り込んだスキルが、規則の外の名前のフォルダを持っていた。
    let odd = "trailing.";
    if std::fs::create_dir(dir.join(odd)).is_ok() && dir.join(odd).is_dir() && std::fs::read_dir(&dir).unwrap().flatten().any(|e| e.file_name() == odd) {
        create(&dir, &format!("{odd}/ok.md")).unwrap();
        refused(create(&dir, &format!("{odd}/con.md")));
    }
}

#[test]
fn names_that_differ_only_by_case_are_treated_as_existing() {
    let temp = Temp::new("case");
    let dir = temp.skill("foo");
    put(&dir, "references/Vocab.md", b"x");
    refused(create(&dir, "references/vocab.md"));
    // 大文字小文字を区別しない OS では `References` は同じフォルダに届く（作れてよい）。
    if !at(&dir, "References").exists() {
        refused(create(&dir, "References/other.md"));
    }
    refused(rename(&dir, "references/Vocab.md", "references/VOCAB.md"));

    // ルートの SKILL.md は正確な綴りだけを宛先に受ける。
    refused(create(&dir, "skill.md"));
    create(&dir, "SKILL.md").unwrap();
}

#[test]
fn another_file_can_be_moved_onto_a_missing_skill_md() {
    let temp = Temp::new("to-skill-md");
    let dir = temp.skill("foo");
    put(&dir, "draft.md", b"---\nname: foo\n---\n");
    assert_eq!(rename(&dir, "draft.md", "SKILL.md").unwrap(), None);
    assert!(at(&dir, "SKILL.md").is_file());
}

#[test]
fn the_root_skill_md_cannot_be_renamed_or_trashed() {
    let temp = Temp::new("protected");
    let dir = temp.skill("foo");
    put(&dir, "SKILL.md", b"x");
    put(&dir, "references/SKILL.md", b"y");

    refused(rename(&dir, "SKILL.md", "old.md"));
    refused(delete(&dir, "SKILL.md", no_trash));
    // 綴りの大文字小文字を変えても同じ（Windows と macOS では同じファイルに届く）。
    if at(&dir, "skill.md").exists() {
        refused(rename(&dir, "skill.md", "old.md"));
        refused(delete(&dir, "skill.md", no_trash));
    }
    assert!(at(&dir, "SKILL.md").is_file());

    // ルートでない SKILL.md はふつうのファイル。
    rename(&dir, "references/SKILL.md", "references/note.md").unwrap();
}

#[test]
fn folders_are_not_a_target_of_rename_or_trash() {
    let temp = Temp::new("folders");
    let dir = temp.skill("foo");
    put(&dir, "references/a.md", b"x");
    refused(rename(&dir, "references", "refs"));
    refused(delete(&dir, "references", no_trash));
    refused(write(&dir, "references", "text", &SkillFileExpected::Any));
    refused(read(&dir, "references"));
    assert!(at(&dir, "references/a.md").is_file());
}

#[test]
fn renaming_moves_the_file_and_removes_the_folders_it_emptied() {
    let temp = Temp::new("rename");
    let dir = temp.skill("foo");
    put(&dir, "a/b/one.md", b"1");
    put(&dir, "a/keep.md", b"k");

    assert_eq!(rename(&dir, "a/b/one.md", "c/d/one.md").unwrap(), None);
    assert_eq!(std::fs::read(at(&dir, "c/d/one.md")).unwrap(), b"1");
    assert!(!at(&dir, "a/b").exists(), "空になったフォルダは消える");
    assert!(at(&dir, "a/keep.md").is_file(), "中身のあるフォルダは残る");

    refused(rename(&dir, "a/keep.md", "c/d/one.md")); // 宛先が在る
    refused(rename(&dir, "a/none.md", "x.md")); // 元が無い
    assert!(at(&dir, "a/keep.md").is_file());
}

#[test]
fn trashing_hands_the_file_over_and_removes_the_folders_it_emptied() {
    let temp = Temp::new("trash");
    let dir = temp.skill("foo");
    put(&dir, "SKILL.md", b"x");
    put(&dir, "references/deep/gone.md", b"g");

    let mut handed = None;
    let warning = delete(&dir, "references/deep/gone.md", |path| {
        handed = Some(path.to_path_buf());
        std::fs::remove_file(path).map_err(|e| e.to_string())
    })
    .unwrap();
    assert_eq!(warning, None);
    assert_eq!(handed.unwrap(), at(&dir, "references/deep/gone.md"));
    assert!(!at(&dir, "references").exists(), "空になったフォルダはルートの手前まで消える");
    assert!(dir.is_dir(), "スキルのフォルダは消えない");

    // ごみ箱の失敗は I/O の失敗で、ファイルは残る。
    put(&dir, "keep.md", b"k");
    let failed = delete(&dir, "keep.md", |_| Err("no trash".to_owned()));
    assert!(matches!(failed, Err(FileError::Io(_))), "{failed:?}");
    assert!(at(&dir, "keep.md").is_file());
}

/// 実物のごみ箱へ 1 ファイルを送る（`trash` crate を 1 ファイルに使う経路はここが初めて）。
#[test]
fn a_single_file_goes_to_the_real_trash() {
    let temp = Temp::new("real-trash");
    let dir = temp.skill("foo");
    put(&dir, "references/p1-fuseforks-skillfile-test.md", b"trash me");
    let result = delete(&dir, "references/p1-fuseforks-skillfile-test.md", |path| {
        trash::delete(path).map_err(|e| e.to_string())
    });
    match result {
        Ok(_) => {
            assert!(!at(&dir, "references/p1-fuseforks-skillfile-test.md").exists(), "ファイルは消えている");
            // 実物のごみ箱は、送った後のフォルダに OS のファイルを残すことがある（macOS の Finder の
            // `.DS_Store`）。その場合フォルダは空でないので残る。残っていたら、中身が OS のファイルだけで
            // あることを確かめる（違えば名前を出して落ちる）。空になったフォルダを消すこと自体は、
            // 偽のごみ箱を渡す上のテストが留めている。
            if let Ok(entries) = std::fs::read_dir(at(&dir, "references")) {
                let left: Vec<String> =
                    entries.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
                assert!(left.iter().all(|name| name == ".DS_Store"), "残ったもの: {left:?}");
                assert!(!left.is_empty(), "空なのにフォルダが残っている");
            }
        }
        // ごみ箱の無い環境（コンテナなど）では送れない。ファイルが残っていることだけを見る。
        Err(FileError::Io(_)) => assert!(at(&dir, "references/p1-fuseforks-skillfile-test.md").is_file()),
        Err(other) => panic!("{other:?}"),
    }
}

// ---- リンク ------------------------------------------------------------------

#[test]
fn a_skill_folder_that_is_a_link_is_refused_by_both_forms() {
    let temp = Temp::new("root-link");
    let outside = temp.0.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("SKILL.md"), b"secret").unwrap();
    std::fs::create_dir_all(temp.0.join("skills")).unwrap();
    let dir = temp.0.join("skills").join("foo");
    link_dir(&dir, &outside);

    refused(list(&dir));
    refused(read(&dir, "SKILL.md"));
    refused(write(&dir, "SKILL.md", "x", &SkillFileExpected::Any));
    refused(create(&dir, "new.md"));
    refused(rename(&dir, "SKILL.md", "x.md"));
    refused(delete(&dir, "SKILL.md", no_trash));
    assert!(matches!(resolve_for_read(&dir, "SKILL.md"), Err(ReadRefusal::Io(_))));
    assert_eq!(std::fs::read(outside.join("SKILL.md")).unwrap(), b"secret");
    assert!(!outside.join("new.md").exists());

    // スキルのフォルダが無ければ、作らない。
    let missing = temp.0.join("skills").join("none");
    refused(create(&missing, "new.md"));
    assert!(!missing.exists());
}

#[test]
fn a_linked_folder_on_the_way_is_refused_for_editing_but_not_listed() {
    let temp = Temp::new("mid-link");
    let dir = temp.skill("foo");
    let outside = temp.0.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("a.md"), b"secret").unwrap();
    link_dir(&dir.join("linked"), &outside);
    // フォルダの中へのリンク。
    put(&dir, "real/b.md", b"inside");
    link_dir(&dir.join("alias"), &dir.join("real"));

    for link in ["linked/a.md", "alias/b.md"] {
        refused(read(&dir, link));
        refused(write(&dir, link, "x", &SkillFileExpected::Any));
        refused(rename(&dir, link, "moved.md"));
        refused(delete(&dir, link, no_trash));
    }
    refused(create(&dir, "linked/new.md"));
    refused(rename(&dir, "real/b.md", "linked/b.md"));
    assert!(!outside.join("new.md").exists());
    assert_eq!(std::fs::read(outside.join("a.md")).unwrap(), b"secret");

    let listed: Vec<String> = list(&dir).unwrap().files.into_iter().map(|f| f.path).collect();
    assert_eq!(listed, ["real/b.md"], "リンクの先は一覧に出ない");

    // 読みの形（skill ツール）: 中へ解決されるリンクは読め、外へ出るリンクは断る。
    assert!(resolve_for_read(&dir, "alias/b.md").is_ok());
    assert_eq!(resolve_for_read(&dir, "linked/a.md"), Err(ReadRefusal::Outside));
}

#[test]
fn the_read_form_does_not_confuse_a_sibling_folder_with_the_skill() {
    let temp = Temp::new("sibling");
    let dir = temp.skill("foo");
    let evil = temp.skill("foo-evil");
    std::fs::write(evil.join("x.md"), b"other skill").unwrap();
    link_dir(&dir.join("out"), &evil);
    assert_eq!(resolve_for_read(&dir, "out/x.md"), Err(ReadRefusal::Outside));
    assert_eq!(resolve_for_read(&dir, "../foo-evil/x.md"), Err(ReadRefusal::Outside));
    assert_eq!(resolve_for_read(&dir, "none.md"), Err(ReadRefusal::Missing));
}

#[test]
fn a_link_as_the_last_part_is_refused_alive_or_dangling() {
    let temp = Temp::new("leaf-link");
    let dir = temp.skill("foo");
    let outside = temp.0.join("outside.md");
    std::fs::write(&outside, b"secret").unwrap();
    if !link_file(&dir.join("alive.md"), &outside) {
        return; // Windows で権限が無い
    }
    let ghost = temp.0.join("ghost.md");
    assert!(link_file(&dir.join("dangling.md"), &ghost));

    for link in ["alive.md", "dangling.md"] {
        refused(read(&dir, link));
        refused(write(&dir, link, "x", &SkillFileExpected::Any));
        refused(write(&dir, link, "x", &SkillFileExpected::Absent));
        refused(create(&dir, link));
        refused(rename(&dir, link, "moved.md"));
        refused(delete(&dir, link, no_trash));
    }
    put(&dir, "real.md", b"r");
    refused(rename(&dir, "real.md", "dangling.md"));
    assert_eq!(std::fs::read(&outside).unwrap(), b"secret");
    assert!(!ghost.exists(), "切れたリンクの先を作らない");
}

// ---- 一覧 --------------------------------------------------------------------

#[test]
fn the_listing_puts_skill_md_first_and_skips_hidden_and_build_folders() {
    let temp = Temp::new("list");
    let dir = temp.skill("foo");
    // `zz.md` と `b/x.md` は、走査の順（ルートのファイル → 後ろのフォルダから）と文字列順が食い違う位置に置く。
    for path in ["references/b.md", "references/a.md", "b/x.md", "zz.md", "SKILL.md", "AAA.md", ".env", ".git/config", "node_modules/x/y.js"] {
        put(&dir, path, b"12345");
    }
    let listed = list(&dir).unwrap();
    let paths: Vec<&str> = listed.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["SKILL.md", ".env", "AAA.md", "b/x.md", "references/a.md", "references/b.md", "zz.md"]);
    assert!(listed.files.iter().all(|f| f.bytes == 5));
    assert!(!listed.skill_md_missing);
    assert!(!listed.truncated);
    assert_eq!(listed.skipped, 0);

    std::fs::remove_file(dir.join("SKILL.md")).unwrap();
    let listed = list(&dir).unwrap();
    assert!(listed.skill_md_missing);
    assert_eq!(listed.files[0].path, ".env");
}

#[test]
fn the_listing_sorts_before_it_cuts_at_the_limit() {
    let temp = Temp::new("limit");
    let dir = temp.skill("foo");
    put(&dir, "SKILL.md", b"x");
    // 走査の順（深さ優先）では `z/` の中が先に来うる。整列してから切るので、文字列順の先頭が残る。
    for i in 0..MAX_LISTED_FILES {
        put(&dir, &format!("z/f{i:04}.md"), b"");
    }
    let exact = list(&dir).unwrap();
    assert_eq!(exact.files.len(), MAX_LISTED_FILES);
    assert!(exact.truncated, "SKILL.md + 500 件 = 501 件");
    assert_eq!(exact.files[0].path, "SKILL.md");
    assert_eq!(exact.files[1].path, "z/f0000.md");
    assert_eq!(exact.files.last().unwrap().path, format!("z/f{:04}.md", MAX_LISTED_FILES - 2));

    std::fs::remove_file(at(&dir, "z/f0000.md")).unwrap();
    let fits = list(&dir).unwrap();
    assert_eq!(fits.files.len(), MAX_LISTED_FILES);
    assert!(!fits.truncated, "ちょうど 500 件は切っていない");
}

// ---- ワイヤ ------------------------------------------------------------------

#[test]
fn the_wire_shapes_are_tagged_by_kind() {
    fn json<T: serde::Serialize>(value: &T) -> String {
        serde_json::to_string(value).unwrap()
    }
    assert_eq!(json(&SkillFileContent::Absent), r#"{"kind":"absent"}"#);
    assert_eq!(json(&SkillFileContent::TooLarge { bytes: 3 }), r#"{"kind":"tooLarge","bytes":3}"#);
    assert_eq!(json(&SkillFileContent::NotText), r#"{"kind":"notText"}"#);
    assert_eq!(
        json(&SkillFileContent::Text { text: "t".into(), stamp: "s".into() }),
        r#"{"kind":"text","text":"t","stamp":"s"}"#
    );
    assert_eq!(json(&SkillFileExpected::Stamp { stamp: "s".into() }), r#"{"kind":"stamp","stamp":"s"}"#);
    assert_eq!(json(&SkillFileExpected::Any), r#"{"kind":"any"}"#);
    assert_eq!(
        json(&SkillFileWriteOutcome::Conflict { now: ConflictNow::Appeared }),
        r#"{"kind":"conflict","now":"appeared"}"#
    );
    assert_eq!(
        json(&SkillFileList { files: vec![SkillFile { path: "a".into(), bytes: 1 }], skill_md_missing: true, truncated: false, skipped: 2 }),
        r#"{"files":[{"path":"a","bytes":1}],"skillMdMissing":true,"truncated":false,"skipped":2}"#
    );
    let expected: SkillFileExpected = serde_json::from_str(r#"{"kind":"absent"}"#).unwrap();
    assert_eq!(expected, SkillFileExpected::Absent);
}

// ---- ConfigStore の口と配線 ---------------------------------------------------

const VALID_SKILL: &str = "---\nname: foo\ndescription: test\n---\n\nbody\n";

#[tokio::test]
async fn the_store_takes_a_skill_name_and_a_relative_path_only() {
    let temp = Temp::new("store");
    let dir = temp.skill("foo");
    put(&dir, "SKILL.md", VALID_SKILL.as_bytes());
    let store = crate::config_store::ConfigStore::new(&temp.0);

    store.create_skill_file("foo", "references/a.md").await.unwrap();
    let saved = store.write_skill_file("foo", "references/a.md", "x", SkillFileExpected::Any).await.unwrap();
    assert!(matches!(saved, SkillFileWriteOutcome::Saved { .. }));
    let listed = store.list_skill_files("foo").await.unwrap();
    assert_eq!(listed.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["SKILL.md", "references/a.md"]);
    assert_eq!(store.rename_skill_file("foo", "references/a.md", "b.md").await.unwrap(), None);
    assert!(matches!(store.read_skill_file("foo", "b.md").await.unwrap(), SkillFileContent::Text { .. }));

    // スキルの名前は規則を通ったものだけがパスに入る。
    for bad in ["../foo", "foo/bar", "Foo", ""] {
        refused(store.list_skill_files(bad).await);
        refused(store.create_skill_file(bad, "x.md").await);
    }
    assert!(!temp.0.join("x.md").exists());
}

/// スキルのフォルダ自体がリンクなら、個体が選んでいても `skill` ツールの囲いに入らない（S85-8）。
#[tokio::test]
async fn a_linked_skill_folder_is_not_usable_by_the_skill_tool() {
    let temp = Temp::new("store-link");
    let real = temp.skill("real");
    put(&real, "SKILL.md", "---\nname: real\ndescription: test\n---\n".as_bytes());
    let outside = temp.0.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("SKILL.md"), "---\nname: leak\ndescription: test\n---\nsecret\n").unwrap();
    link_dir(&temp.0.join("skills").join("leak"), &outside);

    let store = crate::config_store::ConfigStore::new(&temp.0);
    let usable = store.usable_skill_dirs(&["real".to_owned(), "leak".to_owned()]).await;
    assert_eq!(usable.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["real"]);
    assert!(store.load_skill("leak").await.is_err());
}

/// 囲いの検査は `skill_files.rs` の 1 箇所（`skill` ツールと `ConfigStore` が自前の検査を持たない）。
#[test]
fn the_fence_lives_in_one_place() {
    let code = |source: &str| -> String {
        source.lines().filter(|line| !line.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n")
    };
    let tool = code(include_str!("tools/skill.rs"));
    assert!(tool.contains("resolve_for_read("), "skill ツールは読みの形を呼ぶ");
    assert!(!tool.contains("canonicalize") && !tool.contains("starts_with("), "skill ツールに自前の囲いを書かない");

    let store = code(include_str!("config_store.rs"));
    let from = store.find("async fn skill_file_op").unwrap();
    let to = from + store[from..].find("pub fn judges_dir").unwrap();
    let ops = &store[from..to];
    for op in ["list", "read", "write", "create", "rename", "delete"] {
        assert!(ops.contains(&format!("crate::skill_files::{op}")), "{op} は skill_files を呼ぶ");
    }
    assert!(!ops.contains("canonicalize") && !ops.contains("tokio::fs::"), "ConfigStore の口は検査も I/O も持たない");
}
