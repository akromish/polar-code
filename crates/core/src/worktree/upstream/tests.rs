use super::*;

struct Shared {
    desk: Desk,
    other: PathBuf,
}

impl Shared {
    fn new() -> Self {
        let desk = Desk::new();
        let hub = desk.root.join("hub.git");
        let hub = hub.to_str().unwrap();
        git(&desk.root, &["init", "-q", "--bare", "-b", "main", hub]);
        git(&desk.app(), &["remote", "add", "origin", hub]);
        git(&desk.app(), &["push", "-q", "-u", "origin", "main"]);
        let other = desk.root.join("other");
        git(&desk.root, &["clone", "-q", hub, other.to_str().unwrap()]);
        Self { desk, other }
    }

    fn others_push(&self, file: &str) -> String {
        commit(&self.other, &[(file, "theirs")]);
        git(&self.other, &["push", "-q", "origin", "HEAD"]);
        git(&self.other, &["rev-parse", "HEAD"])
    }

    fn head(&self) -> String {
        git(&self.desk.app(), &["rev-parse", "HEAD"])
    }
}

#[test]
fn a_worktree_starts_from_what_others_pushed_and_leaves_the_checkout_alone() {
    let shared = Shared::new();
    let before = shared.head();
    let latest = shared.others_push("theirs.txt");
    let made = shared.desk.create("Fix it");
    assert!(made.problems.is_empty(), "{:?}", made.problems);
    assert_eq!(made.worktree.base, latest);
    assert_eq!(made.worktree.from.as_deref(), Some("main"));
    assert!(made.working_dir.join("theirs.txt").is_file());
    assert_eq!(shared.head(), before);
    assert!(!shared.desk.app().join("theirs.txt").exists());
    assert_eq!(made.worktree.remove().unwrap(), NOTHING_LOST);
    assert_eq!(shared.desk.branches(), ["main"]);
}

#[test]
fn commits_that_were_not_pushed_are_never_left_out() {
    let shared = Shared::new();
    commit(&shared.desk.app(), &[("mine.txt", "")]);
    let made = shared.desk.create("Only ahead");
    assert!(made.problems.is_empty(), "{:?}", made.problems);
    assert_eq!(made.worktree.base, shared.head());

    shared.others_push("theirs.txt");
    let made = shared.desk.create("Both went on");
    assert_eq!(made.worktree.base, shared.head());
    let [problem] = &made.problems[..] else {
        panic!("{:?}", made.problems);
    };
    assert!(
        problem.contains("not at the latest origin/main"),
        "{problem}"
    );
}

#[test]
fn without_a_connection_it_starts_from_the_newest_commit_known_here() {
    let shared = Shared::new();
    let known = shared.others_push("theirs.txt");
    git(&shared.desk.app(), &["fetch", "-q"]);
    fs::rename(
        shared.desk.root.join("hub.git"),
        shared.desk.root.join("away.git"),
    )
    .unwrap();
    let made = shared.desk.create("Fix it");
    assert_eq!(made.worktree.base, known);
    let [problem] = &made.problems[..] else {
        panic!("{:?}", made.problems);
    };
    assert!(
        problem.contains("origin/main could not be fetched"),
        "{problem}"
    );
}

#[test]
fn a_branch_that_follows_no_remote_asks_nobody() {
    let shared = Shared::new();
    shared.others_push("theirs.txt");
    let app = shared.desk.app();
    git(&app, &["checkout", "-q", "--no-track", "-b", "feature"]);
    let made = shared.desk.create("Alone");
    assert!(made.problems.is_empty(), "{:?}", made.problems);
    assert_eq!(made.worktree.base, shared.head());

    git(&app, &["branch", "-q", "--set-upstream-to", "main"]);
    let made = shared.desk.create("After a local one");
    assert!(made.problems.is_empty(), "{:?}", made.problems);
    assert_eq!(made.worktree.base, shared.head());
}

#[test]
fn a_picked_folder_that_is_gone_there_keeps_the_worktree_where_it_is() {
    let shared = Shared::new();
    git(&shared.other, &["mv", "src", "source"]);
    shared.others_push("theirs.txt");
    let inside = shared.desk.app().join("src");
    let made = create(&inside, "Fix it", &[], None, &Cancel::default()).unwrap();
    assert!(made.working_dir.is_dir());
    assert_eq!(made.worktree.base, shared.head());
    assert_eq!(made.problems.len(), 1);
}
