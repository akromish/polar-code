use super::*;
use crate::harness::HarnessId;
use crate::thread::ThreadId;
use crate::worktree;

struct Desk {
    place: tempfile::TempDir,
}

impl Desk {
    fn new() -> Self {
        let desk = Self {
            place: tempfile::tempdir().unwrap(),
        };
        fs::create_dir(desk.app()).unwrap();
        desk.git(&["init", "--quiet", "-b", "main"]);
        desk
    }

    fn app(&self) -> PathBuf {
        self.place.path().join("app")
    }

    fn git(&self, args: &[&str]) -> String {
        git_in(&self.app(), args)
    }

    fn write(&self, name: &str, text: &str) {
        write_in(&self.app(), name, text);
    }

    fn commit(&self, message: &str) -> String {
        commit_in(&self.app(), message)
    }

    fn look(&self, side: Side, open: &[&str]) -> Changes {
        look_in(&self.app(), None, side, open)
    }
}

fn git_in(folder: &Path, args: &[&str]) -> String {
    let identity = ["-c", "user.name=Test", "-c", "user.email=test@example.com"];
    Git::at(folder).line(identity.iter().chain(args)).unwrap()
}

fn write_in(folder: &Path, name: &str, text: &str) {
    let path = folder.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn commit_in(folder: &Path, message: &str) -> String {
    git_in(folder, &["add", "--all"]);
    git_in(
        folder,
        &["commit", "--quiet", "--allow-empty", "-m", message],
    );
    git_in(folder, &["rev-parse", "HEAD"])
}

fn wanted(folder: &Path, start: Option<Start>, side: Side, open: &[&str]) -> Wanted {
    Wanted {
        folder: folder.to_owned(),
        start,
        side,
        open: open.iter().map(|path| (*path).to_owned()).collect(),
        known: None,
    }
}

fn look_in(folder: &Path, start: Option<Start>, side: Side, open: &[&str]) -> Changes {
    look(&wanted(folder, start, side, open))
        .unwrap()
        .changes
        .unwrap()
}

fn summary(changes: &Changes) -> Vec<String> {
    let describe = |file: &Changed| {
        let count = match file.count {
            Some(Count { added, removed }) => format!("+{added} -{removed}"),
            None => "?".to_owned(),
        };
        let was = file.was.iter().map(|was| format!(" was {was}"));
        let was: String = was.collect();
        format!("{:?} {}{was} {count}", file.kind, file.path)
    };
    changes.files.iter().map(describe).collect()
}

fn numbered(count: usize) -> String {
    (1..=count)
        .map(|number| format!("line {number}\n"))
        .collect()
}

#[test]
fn what_is_not_committed_is_listed_with_new_moved_and_deleted_files() {
    let desk = Desk::new();
    desk.write("src/kept.rs", "one\ntwo\n");
    desk.write("src/moved.rs", &numbered(20));
    desk.write("gone.txt", "a\nb\n");
    desk.write("picture.bin", "a\0b");
    desk.write("run.sh", "true\n");
    desk.write(".gitignore", "target\n");
    desk.commit("First");
    assert!(desk.look(Side::NotCommitted, &[]).files.is_empty());

    desk.write("src/kept.rs", "one\n2\nthree\n");
    desk.git(&["mv", "src/moved.rs", "src/a new name.rs"]);
    fs::remove_file(desk.app().join("gone.txt")).unwrap();
    desk.write("picture.bin", "a\0c");
    desk.write("target/out", "ignored");
    desk.write("notes/\u{e9}t\u{e9}.md", "new\nfile");
    desk.write("notes/empty", "");
    std::os::unix::fs::symlink("run.sh", desk.app().join("link")).unwrap();
    let changes = desk.look(Side::NotCommitted, &["src/kept.rs"]);
    assert_eq!(
        summary(&changes),
        [
            "Deleted gone.txt +0 -2",
            "Added link +1 -0",
            "Added notes/empty +0 -0",
            "Added notes/\u{e9}t\u{e9}.md +2 -0",
            "Modified picture.bin ?",
            "Renamed src/a new name.rs was src/moved.rs +0 -0",
            "Modified src/kept.rs +2 -1",
        ]
    );
    assert_eq!(
        changes.total,
        Count {
            added: 5,
            removed: 3
        }
    );
    assert_eq!(changes.root, desk.app().canonicalize().unwrap());
    assert_eq!(changes.base, None);
    let open: Vec<_> = changes
        .files
        .iter()
        .filter(|it| it.diff.is_some())
        .collect();
    assert_eq!(open.len(), 1);
    let status = desk.git(&["status", "--porcelain"]);
    assert!(status.contains("?? notes/"), "nothing is staged: {status}");
}

#[test]
fn a_diff_has_the_numbers_of_both_sides_and_says_where_it_skips() {
    let desk = Desk::new();
    desk.write("a.txt", &numbered(30));
    desk.commit("First");
    let text = numbered(30)
        .replace("line 2\n", "line two\n")
        .replace("line 28\n", "")
        .replace("line 30\n", "line 30");
    desk.write("a.txt", &text);
    let changes = desk.look(Side::NotCommitted, &["a.txt"]);
    let file = &changes.files[0];
    let lines = &file.diff.as_ref().unwrap().lines;
    let shown: Vec<String> = lines
        .iter()
        .map(|line| {
            let number = |number: Option<u32>| number.map_or("-".into(), |it| it.to_string());
            let gap = if line.follows_gap { "@" } else { "" };
            let (old, new) = (number(line.old), number(line.new));
            format!("{gap}{old} {new} {}{}", line.mark.sign(), line.text)
        })
        .collect();
    assert_eq!(
        shown,
        [
            "1 1  line 1",
            "2 - -line 2",
            "- 2 +line two",
            "3 3  line 3",
            "4 4  line 4",
            "5 5  line 5",
            "@25 25  line 25",
            "26 26  line 26",
            "27 27  line 27",
            "28 - -line 28",
            "29 28  line 29",
            "30 - -line 30",
            "- 29 +line 30",
        ]
    );
    assert_eq!(file.first_line(), Some(2));
    assert_eq!(
        file.quoted(1..=2).unwrap(),
        "From the changes in `a.txt`, line 2:\n\n```diff\n-line 2\n+line two\n```"
    );
    assert_eq!(
        file.quoted(1..=1).unwrap(),
        "From the changes in `a.txt`, removed line 2:\n\n```diff\n-line 2\n```"
    );
    let across = file.quoted(5..=6).unwrap();
    assert!(across.contains("lines 5 to 25"), "{across}");
    assert!(across.contains(" line 5\n@@\n line 25"), "{across}");
    let after_the_gap = file.quoted(6..=6).unwrap();
    assert!(!after_the_gap.contains("@@"), "{after_the_gap}");
    assert_eq!(file.quoted(12..=13), None);
}

#[test]
fn what_looks_like_a_header_inside_a_file_stays_a_line_of_it() {
    let desk = Desk::new();
    desk.write("a.sql", "-- old\n@@ -1 +1 @@\nkeep\n");
    desk.commit("First");
    desk.write("a.sql", "++ new\n@@ -9 +9 @@\nkeep\n");
    let changes = desk.look(Side::NotCommitted, &["a.sql"]);
    let lines = &changes.files[0].diff.as_ref().unwrap().lines;
    let shown: Vec<String> = lines
        .iter()
        .map(|line| format!("{}{}", line.mark.sign(), line.text))
        .collect();
    assert_eq!(
        shown,
        [
            "--- old",
            "-@@ -1 +1 @@",
            "+++ new",
            "+@@ -9 +9 @@",
            " keep"
        ]
    );
}

#[test]
fn a_branch_is_compared_with_where_it_left_its_base_also_after_a_merge_from_it() {
    let desk = Desk::new();
    desk.write("a.txt", "one\n");
    let first = desk.commit("First");
    desk.git(&["branch", "feature"]);
    let chat = worktree::create(&desk.app(), "Cache it", &[], &Default::default()).unwrap();
    let folder = chat.working_dir.clone();
    assert_eq!(chat.worktree.from.as_deref(), Some("main"));

    write_in(&folder, "mine.txt", "committed\n");
    commit_in(&folder, "Mine");
    write_in(&folder, "more.txt", "not yet\n");
    let mut meta = ThreadMeta::new(
        ThreadId::generate(),
        "Cache it",
        HarnessId::new("claude"),
        folder.clone(),
    );
    meta.worktree = Some(chat.worktree.clone());
    let look_at = |side| {
        let wanted = Wanted::of(&meta, side, Vec::new(), None);
        look(&wanted).unwrap().changes.unwrap()
    };
    let changes = look_at(Side::Branch);
    assert_eq!(
        summary(&changes),
        ["Added mine.txt +1 -0", "Added more.txt +1 -0"]
    );
    let base = changes.base.unwrap();
    assert_eq!((base.label(), &base.commit), ("main", &first));
    assert_eq!(
        summary(&look_at(Side::NotCommitted)),
        ["Added more.txt +1 -0"]
    );

    desk.write("theirs.txt", "from main\n");
    let second = desk.commit("Theirs");
    git_in(&folder, &["merge", "--quiet", "--no-edit", "main"]);
    let changes = look_at(Side::Branch);
    assert_eq!(
        summary(&changes),
        ["Added mine.txt +1 -0", "Added more.txt +1 -0"]
    );
    assert_eq!(changes.base.unwrap().commit, second);

    let start = |branch: Option<&str>| {
        Some(Start {
            branch: branch.map(str::to_owned),
            commit: first.clone(),
        })
    };
    let older = look_in(&folder, start(None), Side::Branch, &[]);
    let base = older.base.unwrap();
    assert_eq!((base.label(), &base.commit), (&second[..7], &second));
    let gone = look_in(&folder, start(Some("deleted")), Side::Branch, &[]);
    assert_eq!(gone.base.unwrap().commit, first);

    fs::remove_dir_all(&folder).unwrap();
    let wanted = Wanted::of(&meta, Side::Branch, Vec::new(), None);
    assert_eq!(look(&wanted), Err(Unavailable::PutAway));
}

#[test]
fn without_a_worktree_the_default_branch_is_the_base() {
    let desk = Desk::new();
    desk.write("a.txt", "one\n");
    let first = desk.commit("First");
    assert_eq!(desk.look(Side::Branch, &[]).side, Side::NotCommitted);

    let hub = desk.place.path().join("hub.git");
    desk.git(&["init", "--quiet", "--bare", hub.to_str().unwrap()]);
    desk.git(&["remote", "add", "origin", hub.to_str().unwrap()]);
    desk.git(&["push", "--quiet", "origin", "main"]);
    desk.write("a.txt", "one\ntwo\n");
    desk.commit("Second");
    let changes = desk.look(Side::Branch, &[]);
    assert_eq!(summary(&changes), ["Modified a.txt +1 -0"]);
    let base = changes.base.unwrap();
    assert_eq!((base.label(), &base.commit), ("origin/main", &first));

    desk.git(&["switch", "--quiet", "-c", "feature"]);
    desk.write("b.txt", "b\n");
    desk.commit("Third");
    let changes = desk.look(Side::Branch, &[]);
    assert_eq!(summary(&changes), ["Added b.txt +1 -0"]);
    assert_eq!(changes.base.unwrap().label(), "main");
}

#[test]
fn a_repository_without_a_commit_and_a_folder_without_a_repository_can_be_looked_at() {
    let desk = Desk::new();
    desk.write("a.txt", "one\n");
    desk.write("b.txt", "two\n");
    desk.git(&["add", "b.txt"]);
    let changes = desk.look(Side::Branch, &["b.txt"]);
    assert_eq!(
        summary(&changes),
        ["Added a.txt +1 -0", "Added b.txt +1 -0"]
    );
    assert_eq!(changes.files[1].diff.as_ref().unwrap().lines.len(), 1);

    let look_at = |folder: &Path| look(&wanted(folder, None, Side::Branch, &[]));
    assert_eq!(look_at(desk.place.path()), Err(Unavailable::NoRepository));
    let nowhere = desk.place.path().join("nowhere");
    assert_eq!(look_at(&nowhere), Err(Unavailable::NoFolder));
}

#[test]
fn a_chat_in_a_folder_of_a_repository_sees_all_of_it() {
    let desk = Desk::new();
    desk.write("app/a.txt", "one\n");
    desk.write("lib/b.txt", "one\n");
    desk.commit("First");
    desk.git(&["config", "diff.relative", "true"]);
    desk.git(&["config", "diff.noprefix", "true"]);
    desk.git(&["config", "diff.external", "false"]);
    desk.write("lib/b.txt", "two\n");
    desk.write("lib/c.txt", "new\n");
    let changes = look_in(
        &desk.app().join("app"),
        None,
        Side::NotCommitted,
        &["lib/b.txt"],
    );
    assert_eq!(
        summary(&changes),
        ["Modified lib/b.txt +1 -1", "Added lib/c.txt +1 -0"]
    );
    assert_eq!(changes.files[0].diff.as_ref().unwrap().lines.len(), 2);
}

#[test]
fn files_in_conflict_are_listed_once() {
    let desk = Desk::new();
    desk.write("a.txt", "one\n");
    desk.commit("First");
    desk.git(&["switch", "--quiet", "-c", "feature"]);
    desk.write("a.txt", "mine\n");
    desk.commit("Mine");
    desk.git(&["switch", "--quiet", "main"]);
    desk.write("a.txt", "theirs\n");
    desk.commit("Theirs");
    let merge = ["merge", "--quiet", "feature"];
    assert!(!Git::at(&desk.app()).succeeds(merge).unwrap());
    let changes = desk.look(Side::NotCommitted, &["a.txt"]);
    assert_eq!(summary(&changes), ["Modified a.txt +4 -0"]);
    assert_eq!(changes.files[0].diff.as_ref().unwrap().lines.len(), 5);
}

#[test]
fn long_lists_files_and_lines_are_cut_and_say_so() {
    let desk = Desk::new();
    desk.commit("First");
    for number in 0..MOST_FILES + 3 {
        desk.write(&format!("many/{number:04}"), "x\n");
    }
    desk.write("a.txt", &numbered(MOST_LINES + 5));
    desk.write("b.min.js", &"x".repeat(5_000));
    let changes = desk.look(Side::NotCommitted, &["a.txt", "b.min.js"]);
    assert_eq!((changes.files.len(), changes.hidden), (MOST_FILES, 5));
    let diff = |index: usize| changes.files[index].diff.as_ref().unwrap();
    assert_eq!((diff(0).lines.len(), diff(0).hidden), (MOST_LINES, 5));
    assert_eq!(diff(1).lines[0].text.chars().count(), 1_001);
}

#[test]
fn what_is_known_already_is_not_sent_again() {
    let desk = Desk::new();
    desk.write("a.txt", "one\n");
    let mut wanted = wanted(&desk.app(), None, Side::NotCommitted, &[]);
    let seen = look(&wanted).unwrap();
    assert!(seen.changes.is_some());
    wanted.known = Some(seen.print);
    assert_eq!(look(&wanted).unwrap().changes, None);
    desk.write("a.txt", "one\ntwo\n");
    assert!(look(&wanted).unwrap().changes.is_some());
}
