use std::process::Command;
use std::thread;
use std::time::Duration;

use tempfile::TempDir;

use super::*;
use crate::harness::HarnessId;
use crate::thread::{ThreadId, ThreadMeta};

#[path = "on_request/tests.rs"]
mod on_request_tests;

#[path = "upstream/tests.rs"]
mod upstream_tests;

struct Desk {
    _folder: TempDir,
    root: PathBuf,
}

fn git(folder: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(["-c", "protocol.file.allow=always"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "A")
        .env("GIT_AUTHOR_EMAIL", "a@example.com")
        .env("GIT_COMMITTER_NAME", "A")
        .env("GIT_COMMITTER_EMAIL", "a@example.com")
        .output()
        .unwrap();
    let complaint = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "git {args:?}: {complaint}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn write(folder: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let path = folder.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

fn commit(folder: &Path, files: &[(&str, &str)]) {
    write(folder, files);
    git(folder, &["add", "-A"]);
    git(folder, &["commit", "-q", "--allow-empty", "-m", "Change"]);
}

impl Desk {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let desk = Self {
            _folder: folder,
            root,
        };
        desk.repository("app");
        desk
    }

    fn repository(&self, name: &str) -> PathBuf {
        let path = self.root.join(name);
        fs::create_dir(&path).unwrap();
        git(&path, &["init", "-q", "-b", "main"]);
        commit(
            &path,
            &[
                (".gitignore", ".env*\nsecrets/\ntarget/\n"),
                ("src/main.rs", "fn main() {}"),
            ],
        );
        path
    }

    fn app(&self) -> PathBuf {
        self.root.join("app")
    }

    fn create(&self, title: &str) -> Created {
        create(&self.app(), title, &[], None, &Cancel::default()).unwrap()
    }

    fn worktree(&self) -> Worktree {
        self.create("Fix it").worktree
    }

    fn branches(&self) -> Vec<String> {
        let listed = git(&self.app(), &["branch", "--format=%(refname:short)"]);
        listed.lines().map(str::to_owned).collect()
    }

    fn registered(&self) -> usize {
        git(&self.app(), &["worktree", "list"]).lines().count() - 1
    }

    fn assert_untouched(&self) {
        assert_eq!(self.branches(), ["main"]);
        assert_eq!(self.registered(), 0);
        assert!(!self.root.join(".polar-code").exists());
    }

    fn with_submodule(&self) -> Worktree {
        let library = self.repository("library");
        git(
            &self.app(),
            &["submodule", "add", "-q", library.to_str().unwrap(), "lib"],
        );
        commit(&self.app(), &[]);
        let worktree = self.worktree();
        git(&worktree.path, &["submodule", "update", "-q", "--init"]);
        worktree
    }
}

#[track_caller]
fn assert_stays(worktree: &Worktree, because: &str) {
    let Fate::Stays { because: said } = worktree.remove().unwrap() else {
        panic!("it was removed");
    };
    assert!(said.contains(because), "{said}");
    assert!(worktree.path.is_dir());
}

const NOTHING_LOST: Fate = Fate::Goes {
    unmerged_commits: 0,
};

#[test]
fn a_worktree_is_made_beside_the_repository_on_a_branch_named_after_the_chat() {
    let desk = Desk::new();
    write(&desk.app(), &[("src/main.rs", "half done")]);
    assert!(Source::of(&desk.app()).unwrap().has_changes());
    let made = desk.create("Fix the login bug, please");
    let path = desk
        .root
        .join(".polar-code/worktrees/app/fix-the-login-bug-please");
    assert_eq!(made.worktree.path, path);
    assert_eq!(made.working_dir, path);
    assert_eq!(made.worktree.branch, "polar/fix-the-login-bug-please");
    assert!(made.problems.is_empty());
    let text = fs::read_to_string(path.join("src/main.rs")).unwrap();
    assert_eq!(text, "fn main() {}", "uncommitted changes stay behind");
    assert_eq!(git(&desk.app(), &["branch", "--show-current"]), "main");
}

#[test]
fn a_worktree_made_from_another_stands_beside_the_repository() {
    let desk = Desk::new();
    let first = desk.create("First");
    commit(&first.working_dir, &[("src/new.rs", "new")]);
    write(
        &first.working_dir,
        &[(INCLUDE_FILE, ".env\n"), (".env", "SECRET=1")],
    );
    git(&first.working_dir, &["add", INCLUDE_FILE]);
    git(&first.working_dir, &["commit", "-q", "-m", "Include"]);

    let inside = first.working_dir.join("src");
    let second = create(&inside, "Second", &[], None, &Cancel::default()).unwrap();
    assert_eq!(
        second.worktree.path,
        desk.root.join(".polar-code/worktrees/app/second")
    );
    assert_eq!(second.worktree.source, desk.app());
    assert_eq!(second.working_dir, second.worktree.path.join("src"));
    assert!(second.working_dir.join("new.rs").is_file(), "its commits");
    assert!(second.worktree.path.join(".env").is_file(), "its files");
    assert_eq!(
        second.worktree.base,
        git(&first.working_dir, &["rev-parse", "HEAD"])
    );

    fs::remove_file(second.worktree.path.join(".env")).unwrap();
    assert!(matches!(
        second.worktree.remove().unwrap(),
        Fate::Goes {
            unmerged_commits: 0
        }
    ));
    assert!(first.worktree.path.is_dir());
    assert_eq!(desk.registered(), 1);
}

#[test]
fn it_starts_from_whatever_is_checked_out() {
    let desk = Desk::new();
    git(&desk.app(), &["checkout", "-q", "-b", "feature"]);
    commit(&desk.app(), &[("feature.txt", "")]);
    assert_eq!(Source::of(&desk.app()).unwrap().starts_from(), "feature");
    assert!(desk.worktree().path.join("feature.txt").exists());

    git(&desk.app(), &["checkout", "-q", "--detach"]);
    let head = git(&desk.app(), &["rev-parse", "HEAD"]);
    assert_eq!(Source::of(&desk.app()).unwrap().starts_from(), &head[..7]);
}

#[test]
fn a_name_is_short_plain_and_never_misleading() {
    assert_eq!(short_name("Don't panic: fix #12!"), "dont-panic-fix-12");
    assert_eq!(short_name("--force ../../etc"), "force-etc");
    assert_eq!(short_name("أصلح الخطأ in login"), "chat");
    assert_eq!(short_name("?!"), "chat");
    let long = short_name("Look at every single file in the whole repository");
    assert_eq!(long, "look-at-every-single-file-in-the-whole");
    assert_eq!(short_name(&"a".repeat(90)).len(), LONGEST_NAME);
}

#[test]
fn a_taken_name_gets_a_number() {
    let desk = Desk::new();
    let head = git(&desk.app(), &["rev-parse", "HEAD"]);
    git(&desk.app(), &["branch", "Polar/Fix-It"]);
    git(&desk.app(), &["branch", "polar/fix-it-2/nested"]);
    let remote = "refs/remotes/origin/polar/fix-it-3";
    git(&desk.app(), &["update-ref", remote, &head]);
    write(
        &desk.root,
        &[(".polar-code/worktrees/app/fix-it-4/kept", "")],
    );
    let worktree = desk.worktree();
    assert_eq!(worktree.branch, "polar/fix-it-5");
    assert!(worktree.path.ends_with("fix-it-5"));
}

#[test]
fn a_branch_called_polar_does_not_stand_in_the_way() {
    let desk = Desk::new();
    git(&desk.app(), &["branch", "polar"]);
    assert_eq!(desk.worktree().branch, "polar-fix-it");
}

#[test]
fn a_folder_inside_a_repository_keeps_its_place() {
    let desk = Desk::new();
    let made = create(
        &desk.app().join("src"),
        "Fix it",
        &[],
        None,
        &Cancel::default(),
    )
    .unwrap();
    assert_eq!(made.working_dir, made.worktree.path.join("src"));
    assert_eq!(made.worktree.source, desk.app());
}

#[test]
fn a_folder_without_commits_of_its_own_is_refused() {
    let desk = Desk::new();
    assert!(Source::of(&desk.root).is_err(), "no repository");
    let empty = desk.root.join("empty");
    fs::create_dir(&empty).unwrap();
    git(&empty, &["init", "-q"]);
    assert!(Source::of(&empty).is_err(), "no commit");
    write(&desk.app(), &[("notes/a.txt", "")]);
    let error = Source::of(&desk.app().join("notes")).unwrap_err();
    assert!(error.to_string().contains("is not part of"), "{error}");
}

#[test]
fn ignored_files_that_are_asked_for_come_along() {
    let desk = Desk::new();
    write(
        &desk.app(),
        &[
            (
                INCLUDE_FILE,
                "# keys\n.env*\n!.env.old\nsecrets/**\n*.txt\n",
            ),
            (".env", "KEY=1"),
            (".env.old", "KEY=0"),
            ("secrets/deep/key", "s"),
            ("draft.txt", "not ignored, so not copied"),
            ("target/big", "not asked for"),
        ],
    );
    symlink(".env", desk.app().join(".env.link")).unwrap();
    let made = desk.create("Fix it");
    let there = |name: &str| made.worktree.path.join(name).symlink_metadata().is_ok();
    assert!(made.problems.is_empty(), "{:?}", made.problems);
    assert!(there(".env") && there("secrets/deep/key"));
    assert!(!there(".env.old") && !there("draft.txt") && !there("target"));
    let link = fs::read_link(made.worktree.path.join(".env.link")).unwrap();
    assert_eq!(link, Path::new(".env"));
}

#[test]
fn a_copy_never_leaves_the_worktree_through_a_link() {
    let desk = Desk::new();
    let outside = desk.root.join("outside");
    fs::create_dir(&outside).unwrap();
    symlink(&outside, desk.app().join("secrets")).unwrap();
    git(&desk.app(), &["add", "-f", "secrets"]);
    commit(&desk.app(), &[]);
    fs::remove_file(desk.app().join("secrets")).unwrap();
    write(
        &desk.app(),
        &[(INCLUDE_FILE, "secrets/**\n"), ("secrets/key", "s")],
    );
    let made = desk.create("Fix it");
    assert!(made.problems[0].contains("secrets/key"));
    assert!(!outside.join("key").exists());
}

fn hook(desk: &Desk, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    let path = desk.app().join(".git/hooks/post-checkout");
    write(&desk.app(), &[(".git/hooks/post-checkout", script)]);
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn a_worktree_that_fails_leaves_nothing_behind() {
    let desk = Desk::new();
    hook(&desk, "#!/bin/sh\necho 'fatal: no tool' >&2\nexit 3\n");
    let error = create(&desk.app(), "Fix it", &[], None, &Cancel::default()).unwrap_err();
    assert!(format!("{error:#}").contains("no tool"), "{error:#}");
    desk.assert_untouched();
}

#[test]
fn a_cancelled_worktree_leaves_nothing_behind() {
    let desk = Desk::new();
    hook(&desk, "#!/bin/sh\ntouch started\nsleep 20\n");
    let cancel = Cancel::default();
    let maker = thread::spawn({
        let (folder, cancel) = (desk.app(), cancel.clone());
        move || create(&folder, "Fix it", &[], None, &cancel)
    });
    let started = desk.root.join(".polar-code/worktrees/app/fix-it/started");
    while !started.exists() {
        assert!(!maker.is_finished());
        thread::sleep(Duration::from_millis(5));
    }
    cancel.cancel();
    assert!(maker.join().unwrap().is_err());
    desk.assert_untouched();
}

#[test]
fn an_untouched_worktree_goes_with_its_branch() {
    let desk = Desk::new();
    write(&desk.app(), &[(INCLUDE_FILE, ".env\n"), (".env", "KEY=1")]);
    let worktree = desk.worktree();
    write(
        &worktree.path,
        &[("target/debug/app", "built"), (".env.log", "made again")],
    );
    assert_eq!(worktree.fate(), NOTHING_LOST);
    assert!(worktree.path.is_dir(), "asking changes nothing");
    assert_eq!(worktree.remove().unwrap(), NOTHING_LOST);
    desk.assert_untouched();
}

#[test]
fn files_that_are_not_committed_keep_the_worktree() {
    let desk = Desk::new();
    let worktree = desk.worktree();
    git(&desk.app(), &["config", "status.showUntrackedFiles", "no"]);
    write(&worktree.path, &[("new.txt", "")]);
    assert_stays(&worktree, "a file that is not committed");
    write(&worktree.path, &[("src/main.rs", "changed")]);
    assert_stays(&worktree, "2 files that are not committed");
}

#[test]
fn ignored_files_keep_the_worktree_unless_the_repository_has_the_same() {
    let desk = Desk::new();
    let worktree = desk.worktree();
    write(&worktree.path, &[("secrets/key", "s"), (".env", "KEY=1")]);
    assert_stays(&worktree, ".env, secrets/");
    write(&desk.app(), &[("secrets/key", "s"), (".env", "KEY=2")]);
    assert_stays(&worktree, "nowhere else: .env");
    fs::remove_file(desk.app().join(".env")).unwrap();
    symlink(worktree.path.join(".env"), desk.app().join(".env")).unwrap();
    assert_stays(&worktree, "nowhere else: .env");
    fs::remove_file(desk.app().join(".env")).unwrap();
    write(&desk.app(), &[(".env", "KEY=1")]);
    assert_eq!(worktree.remove().unwrap(), NOTHING_LOST);
}

#[test]
fn a_branch_with_unmerged_commits_outlives_its_worktree() {
    let desk = Desk::new();
    let worktree = desk.worktree();
    commit(&worktree.path, &[("a", "")]);
    commit(&worktree.path, &[("b", "")]);
    let tip = git(&worktree.path, &["rev-parse", "HEAD"]);
    let pushed = format!("refs/remotes/origin/{}", worktree.branch);
    git(&desk.app(), &["update-ref", &pushed, &tip]);
    let fate = worktree.remove().unwrap();
    assert_eq!(
        fate,
        Fate::Goes {
            unmerged_commits: 2
        }
    );
    assert!(!worktree.path.exists());
    assert_eq!(desk.branches(), ["main", "polar/fix-it"]);
}

#[test]
fn a_merged_branch_goes_too() {
    let desk = Desk::new();
    let worktree = desk.worktree();
    commit(&worktree.path, &[("a", "")]);
    git(&desk.app(), &["merge", "-q", &worktree.branch]);
    assert_eq!(worktree.remove().unwrap(), NOTHING_LOST);
    desk.assert_untouched();
}

#[test]
fn a_branch_the_agent_made_itself_is_left_alone() {
    let desk = Desk::new();
    let worktree = desk.worktree();
    git(&worktree.path, &["checkout", "-q", "-b", "its-own"]);
    commit(&worktree.path, &[("a", "")]);
    assert_eq!(worktree.remove().unwrap(), NOTHING_LOST);
    assert_eq!(desk.branches(), ["its-own", "main"]);
}

#[test]
fn commits_on_no_branch_keep_the_worktree() {
    let desk = Desk::new();
    let worktree = desk.worktree();
    git(&worktree.path, &["checkout", "-q", "--detach"]);
    assert_eq!(worktree.fate(), NOTHING_LOST);
    commit(&worktree.path, &[("a", "")]);
    assert_stays(&worktree, "on no branch");
}

#[test]
fn a_locked_worktree_stays() {
    let desk = Desk::new();
    let worktree = desk.worktree();
    let path = worktree.path.to_str().unwrap();
    git(&desk.app(), &["worktree", "lock", path]);
    assert_stays(&worktree, "locked");
}

#[test]
fn a_folder_that_lost_its_link_to_git_is_never_judged_by_another_repository() {
    let desk = Desk::new();
    let worktree = desk.worktree();
    git(&desk.root, &["init", "-q"]);
    write(&desk.root, &[(".gitignore", "*\n")]);
    write(&worktree.path, &[("new.txt", "")]);
    fs::remove_file(worktree.path.join(".git")).unwrap();
    assert_stays(&worktree, "git does not know it");
}

#[test]
fn a_worktree_deleted_by_hand_is_only_forgotten() {
    let desk = Desk::new();
    let worktree = desk.worktree();
    fs::remove_dir_all(&worktree.path).unwrap();
    assert_eq!(worktree.remove().unwrap(), NOTHING_LOST);
    assert_eq!((desk.registered(), desk.branches().len()), (0, 1));
}

fn put_away(worktree: &Worktree) -> Worktree {
    let left_at = worktree.ready_to_go();
    assert!(left_at.is_some(), "{:?}", worktree.fate());
    worktree.set_aside().unwrap().finish().unwrap();
    assert!(!worktree.path.exists());
    Worktree {
        left_at,
        ..worktree.clone()
    }
}

fn bring_back(worktree: &Worktree) -> Vec<String> {
    worktree.bring_back(&Cancel::default()).unwrap()
}

fn head(folder: &Path) -> (String, String) {
    let branch = git(folder, &["branch", "--show-current"]);
    (branch, git(folder, &["rev-parse", "HEAD"]))
}

#[test]
fn a_merged_worktree_comes_back_as_it_was_after_its_branch_is_gone() {
    let desk = Desk::new();
    write(&desk.app(), &[(INCLUDE_FILE, ".env\n"), (".env", "KEY=1")]);
    let worktree = desk.worktree();
    commit(&worktree.path, &[("a", "")]);
    let before = head(&worktree.path);
    git(&desk.app(), &["merge", "-q", &worktree.branch]);
    let gone = put_away(&worktree);
    desk.assert_untouched();
    commit(&desk.app(), &[("later", "")]);

    assert_eq!(bring_back(&gone), Vec::<String>::new());
    assert_eq!(head(&worktree.path), before);
    assert!(worktree.path.join(".env").is_file());
    assert!(!worktree.path.join("later").exists());
    assert_eq!(worktree.fate(), NOTHING_LOST);
}

fn squash_merged(desk: &Desk) -> Worktree {
    let worktree = desk.worktree();
    commit(&worktree.path, &[("a", "")]);
    git(&desk.app(), &["merge", "-q", "--squash", &worktree.branch]);
    git(&desk.app(), &["commit", "-q", "-m", "Fix it (#42)"]);
    Worktree {
        merged: Some(head(&worktree.path).1),
        ..worktree
    }
}

fn kept_refs(desk: &Desk) -> String {
    git(&desk.app(), &["for-each-ref", MERGED])
}

#[test]
fn a_squash_merged_branch_goes_and_its_commit_is_kept_for_the_chat() {
    let desk = Desk::new();
    let worktree = squash_merged(&desk);
    let before = head(&worktree.path);
    let gone = put_away(&worktree);
    desk.assert_untouched();
    git(&desk.app(), &["reflog", "expire", "--expire=now", "--all"]);
    git(&desk.app(), &["gc", "-q", "--prune=now"]);

    bring_back(&gone);
    assert_eq!(head(&worktree.path), before);
    assert_eq!(kept_refs(&desk), "");

    let gone = put_away(&worktree);
    assert_ne!(kept_refs(&desk), "");
    assert_eq!(gone.remove().unwrap(), NOTHING_LOST);
    assert_eq!(kept_refs(&desk), "");
}

#[test]
fn a_squash_merged_branch_stays_once_it_has_commits_that_were_not_merged() {
    let desk = Desk::new();
    let worktree = squash_merged(&desk);
    commit(&worktree.path, &[("b", "")]);
    let fate = Fate::Goes {
        unmerged_commits: 1,
    };
    assert_eq!(worktree.remove().unwrap(), fate);
    assert_eq!(desk.branches(), ["main", "polar/fix-it"]);

    let desk = Desk::new();
    let elsewhere = Worktree {
        merged: Some("f".repeat(40)),
        ..squash_merged(&desk)
    };
    assert_eq!(elsewhere.remove().unwrap(), fate);
    assert_eq!(desk.branches(), ["main", "polar/fix-it"]);
}

#[test]
fn a_worktree_comes_back_on_its_branch_with_what_was_added_since() {
    let desk = Desk::new();
    let worktree = desk.worktree();
    commit(&worktree.path, &[("a", "")]);
    let gone = put_away(&worktree);
    assert_eq!(desk.branches(), ["main", "polar/fix-it"]);
    git(&desk.app(), &["checkout", "-q", &worktree.branch]);
    commit(&desk.app(), &[("b", "")]);
    let error = gone.bring_back(&Cancel::default()).unwrap_err();
    assert!(format!("{error:#}").contains("already"), "{error:#}");
    assert!(!worktree.path.exists());
    git(&desk.app(), &["checkout", "-q", "main"]);
    bring_back(&gone);
    assert!(worktree.path.join("b").exists());
}

#[test]
fn a_worktree_comes_back_on_what_the_agent_had_checked_out() {
    let desk = Desk::new();
    let worktree = desk.worktree();
    git(&worktree.path, &["checkout", "-q", "-b", "its-own"]);
    commit(&worktree.path, &[("a", "")]);
    let before = head(&worktree.path);
    let gone = put_away(&worktree);
    bring_back(&gone);
    assert_eq!(head(&worktree.path), before);

    git(&worktree.path, &["checkout", "-q", "--detach", "HEAD~1"]);
    let before = head(&worktree.path);
    let gone = put_away(&worktree);
    bring_back(&gone);
    assert_eq!(head(&worktree.path), before);
}

#[test]
fn a_worktree_with_something_to_lose_is_not_ready_to_go() {
    let desk = Desk::new();
    let worktree = desk.worktree();
    write(&worktree.path, &[("new.txt", "")]);
    assert_eq!(worktree.ready_to_go(), None);
}

#[test]
fn a_worktree_deleted_by_hand_comes_back_from_what_git_remembers() {
    let desk = Desk::new();
    let worktree = desk.worktree();
    git(&worktree.path, &["checkout", "-q", "--detach"]);
    commit(&worktree.path, &[("a", "")]);
    let before = head(&worktree.path);
    fs::remove_dir_all(&worktree.path).unwrap();
    bring_back(&worktree);
    assert_eq!(head(&worktree.path), before);
}

#[test]
fn a_worktree_nobody_remembers_comes_back_once_its_branch_is_made_again() {
    let desk = Desk::new();
    let worktree = desk.worktree();
    worktree.remove().unwrap();
    let error = worktree.bring_back(&Cancel::default()).unwrap_err();
    let error = error.to_string();
    assert!(error.contains("polar/fix-it is gone too"), "{error}");
    desk.assert_untouched();
    let command = &error[error.find("git -C").unwrap()..].replace("<commit>", "main");
    let shell = Command::new("/bin/sh").args(["-c", command]).output();
    assert!(shell.unwrap().status.success(), "{command}");
    bring_back(&worktree);
    assert!(worktree.path.join("src/main.rs").exists());
}

#[test]
fn what_took_the_place_of_a_worktree_is_left_alone() {
    let desk = Desk::new();
    let gone = put_away(&desk.worktree());
    write(&gone.path, &[("mine", "")]);
    let error = gone.bring_back(&Cancel::default()).unwrap_err();
    assert!(error.to_string().contains("something else"), "{error}");
    assert!(gone.path.join("mine").exists());
    assert_eq!(desk.branches(), ["main"]);
}

#[test]
fn a_worktree_that_fails_to_come_back_leaves_nothing_and_can_be_tried_again() {
    let desk = Desk::new();
    let gone = put_away(&desk.worktree());
    hook(&desk, "#!/bin/sh\nexit 3\n");
    assert!(gone.bring_back(&Cancel::default()).is_err());
    desk.assert_untouched();
    hook(&desk, "#!/bin/sh\n");
    bring_back(&gone);
}

#[test]
fn a_worktree_that_came_back_meanwhile_is_not_taken_away() {
    let desk = Desk::new();
    let worktree = desk.worktree();
    let left_at = worktree.ready_to_go();
    let aside = worktree.set_aside().unwrap();
    let gone = Worktree {
        left_at,
        ..worktree.clone()
    };
    bring_back(&gone);
    aside.finish().unwrap();
    assert!(worktree.path.join("src/main.rs").exists());
    assert_eq!((desk.registered(), desk.branches().len()), (1, 2));
    let home = worktree.path.parent().unwrap();
    assert_eq!(fs::read_dir(home).unwrap().count(), 1);
}

#[test]
fn a_submodule_comes_back_too() {
    let desk = Desk::new();
    let worktree = desk.with_submodule();
    git(&desk.app(), &["submodule", "update", "-q", "--init"]);
    let gone = put_away(&worktree);
    assert_eq!(bring_back(&gone), Vec::<String>::new());
    assert!(worktree.path.join("lib/src/main.rs").exists());
}

#[test]
fn the_name_of_a_worktree_that_may_come_back_is_not_given_away() {
    let desk = Desk::new();
    let gone = put_away(&desk.worktree());
    let named = [gone.path.clone()];
    let other = create(&desk.app(), "Fix it", &named, None, &Cancel::default()).unwrap();
    assert!(other.worktree.path.ends_with("fix-it-2"));
}

#[test]
fn a_worktree_saved_before_it_could_be_put_away_still_loads() {
    let old = r#"{"path":"/t/a","source":"/a","branch":"polar/a","base":"abc"}"#;
    let worktree: Worktree = serde_json::from_str(old).unwrap();
    assert_eq!(worktree.left_at, None);
    assert_eq!(serde_json::to_string(&worktree).unwrap(), old);
}

const NOW: u64 = 1_000 * 24 * 60 * 60 * 1000;
const DAY: u64 = 24 * 60 * 60 * 1000;

fn finished(worktree: &Worktree, ago: u64) -> ThreadMeta {
    let harness = HarnessId::new("replay");
    let folder = worktree.path.clone();
    let mut chat = ThreadMeta::new(ThreadId::generate(), "Fix it", harness, folder.clone());
    chat.work_in(worktree.clone(), folder);
    chat.completed_at = Some(NOW - ago);
    chat.updated_at = NOW - ago;
    chat.created_at = NOW - 2 * DAY;
    chat
}

fn due_now(chats: &[ThreadMeta]) -> Vec<ThreadId> {
    let due = due(chats, NOW, |_| false);
    due.into_iter().map(|(chat, _)| chat).collect()
}

#[test]
fn a_worktree_is_put_away_a_day_after_its_chat_is_completed() {
    let desk = Desk::new();
    let worktree = desk.worktree();
    let chat = finished(&worktree, DAY);
    let chats = [chat.clone()];
    assert_eq!(due_now(&chats), std::slice::from_ref(&chat.id));
    assert!(due(&chats, NOW, |id| *id == chat.id).is_empty(), "in use");
    assert!(due_now(&[finished(&worktree, DAY - 1)]).is_empty());
    let mut open = chat;
    open.completed_at = None;
    assert!(due_now(&[open]).is_empty());
    worktree.remove().unwrap();
    assert!(due_now(&chats).is_empty(), "it is gone already");
}

#[test]
fn a_worktree_others_still_work_in_is_not_put_away() {
    let desk = Desk::new();
    let worktree = desk.worktree();
    let parent = finished(&worktree, DAY);
    let mut subagent = finished(&worktree, DAY);
    subagent.worktree = None;
    subagent.completed_at = None;
    subagent.working_dir = worktree.path.join("src");
    let chats = [parent.clone(), subagent.clone()];
    let quiet = std::slice::from_ref(&parent.id);
    assert_eq!(due_now(&chats), quiet, "it has been quiet");
    assert!(due(&chats, NOW, |id| *id == subagent.id).is_empty());
    subagent.updated_at = NOW - 1;
    assert!(due_now(&[parent, subagent]).is_empty());
}

#[test]
fn a_path_two_chats_name_belongs_to_the_later_one() {
    let desk = Desk::new();
    let worktree = desk.worktree();
    let first = finished(&worktree, DAY);
    let mut second = finished(&worktree, DAY);
    second.created_at += 1;
    second.completed_at = None;
    let mut chats = [first, second.clone()];
    let holds = |chats: &[ThreadMeta]| holder(&worktree.path, chats).unwrap().id.clone();
    assert_eq!(holds(&chats), second.id);
    assert!(due_now(&chats).is_empty());
    chats[1].completed_at = Some(NOW - DAY);
    assert_eq!(due_now(&chats), [second.id]);
}

#[test]
fn a_repository_that_is_gone_keeps_the_worktree() {
    let desk = Desk::new();
    let worktree = desk.worktree();
    fs::rename(desk.app(), desk.root.join("renamed")).unwrap();
    assert_stays(&worktree, "could not be checked");
}

#[test]
fn a_clean_submodule_does_not_hold_the_worktree() {
    let desk = Desk::new();
    let worktree = desk.with_submodule();
    assert!(worktree.path.join("lib/src/main.rs").exists());
    assert_eq!(worktree.remove().unwrap(), NOTHING_LOST);
    desk.assert_untouched();
}

#[test]
fn a_submodule_older_than_its_remote_branches_is_not_mistaken_for_work() {
    let desk = Desk::new();
    let worktree = desk.with_submodule();
    let library = worktree.path.join("lib");
    git(&library, &["update-ref", "-d", "refs/remotes/origin/HEAD"]);
    git(&library, &["update-ref", "-d", "refs/remotes/origin/main"]);
    assert_eq!(worktree.fate(), NOTHING_LOST);
}

#[test]
fn work_in_a_submodule_keeps_the_worktree() {
    let desk = Desk::new();
    let worktree = desk.with_submodule();
    let library = worktree.path.join("lib");
    write(&library, &[(".env", "KEY=1")]);
    assert_stays(&worktree, "a submodule");
    fs::remove_file(library.join(".env")).unwrap();

    git(&library, &["checkout", "-q", "-b", "local"]);
    commit(&library, &[("a", "")]);
    git(&library, &["checkout", "-q", "--detach", "HEAD~1"]);
    assert_stays(&worktree, "a submodule");
    git(&worktree.path, &["submodule", "deinit", "-q", "--all"]);
    assert_stays(&worktree, "a submodule");
}

#[test]
fn files_in_an_empty_submodule_folder_keep_the_worktree() {
    let desk = Desk::new();
    let worktree = desk.with_submodule();
    git(&worktree.path, &["submodule", "deinit", "-q", "--all"]);
    assert_eq!(worktree.fate(), NOTHING_LOST);
    write(&worktree.path, &[("lib/notes.txt", "")]);
    assert_stays(&worktree, "a submodule");
}

#[test]
fn a_submodule_is_filled_from_the_original_without_its_remote() {
    let desk = Desk::new();
    let library = desk.repository("library");
    let url = library.to_str().unwrap();
    git(
        &desk.app(),
        &["submodule", "add", "-q", "--name", "a name", url, "lib"],
    );
    commit(&desk.app(), &[]);
    let settings = git(&desk.app(), &["config", "--local", "--list"]);
    fs::remove_dir_all(&library).unwrap();

    let made = desk.create("Fix it");
    assert_eq!(made.problems, Vec::<String>::new());
    let copy = made.worktree.path.join("lib");
    assert!(copy.join("src/main.rs").exists());
    assert_eq!(git(&copy, &["config", "remote.origin.url"]), url);
    assert_eq!(git(&desk.app(), &["config", "--local", "--list"]), settings);
    assert_eq!(made.worktree.remove().unwrap(), NOTHING_LOST);
}

#[test]
fn a_submodule_commit_the_original_lacks_is_left_to_its_remote() {
    let desk = Desk::new();
    let library = desk.repository("library");
    let url = library.to_str().unwrap();
    git(&desk.app(), &["submodule", "add", "-q", url, "lib"]);
    commit(&desk.app(), &[]);
    commit(&library, &[("new", "")]);
    let newer = git(&library, &["rev-parse", "HEAD"]);
    let pin = format!("160000,{newer},lib");
    git(&desk.app(), &["update-index", "--cacheinfo", &pin]);
    git(&desk.app(), &["commit", "-q", "-m", "Move the pin"]);

    let made = desk.create("Fix it");
    assert!(made.problems[0].contains("submodules are not complete"));
    assert!(made.worktree.path.join("src/main.rs").exists());
    git(&made.worktree.path, &["submodule", "update", "-q"]);
    assert!(made.worktree.path.join("lib/new").exists());
}

#[test]
fn a_removal_cut_short_is_finished_later() {
    let desk = Desk::new();
    let worktree = desk.worktree();
    let home = worktree.path.parent().unwrap();
    write(home, &[(".removing-1-old/target/big", ""), ("mine/a", "")]);
    finish_removals(&desk.root.join("app/src"));
    assert!(!home.join(".removing-1-old").exists());
    assert!(home.join("mine/a").exists() && worktree.path.is_dir());
}

impl Desk {
    fn elsewhere(&self) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let app = self.app();
        git(&root, &["clone", "-q", app.to_str().unwrap(), "app"]);
        git(&root.join("app"), &["remote", "remove", "origin"]);
        Self {
            _folder: folder,
            root,
        }
    }

    fn send(&self, folder: &Path, own: Option<&Worktree>, there: &Self) -> parcel::Unpacked {
        let known = parcel::commits_in(&there.app()).unwrap().unwrap();
        let carried = parcel::pack(folder, own, &known).unwrap();
        let sent = serde_json::to_string(&carried).unwrap();
        let carried = serde_json::from_str(&sent).unwrap();
        let refs = git(&self.app(), &["for-each-ref", "refs/polar-code"]);
        assert_eq!(refs, "");
        parcel::unpack(&carried, &there.app(), "Moved chat", &[], None).unwrap()
    }
}

fn read(folder: &Path, file: &str) -> String {
    fs::read_to_string(folder.join(file)).unwrap()
}

#[test]
fn a_worktree_moves_with_its_commits_and_what_is_not_committed_and_back() {
    let here = Desk::new();
    let there = here.elsewhere();
    let mine = here.worktree();
    commit(&mine.path, &[("notes.md", "one"), ("old.md", "old")]);
    write(
        &mine.path,
        &[
            ("notes.md", "two"),
            ("new/file with space.md", "new"),
            (".env", "secret"),
        ],
    );
    fs::remove_file(mine.path.join("old.md")).unwrap();
    let before = git(&mine.path, &["status", "--porcelain"]);

    let landed = here.send(&mine.path, Some(&mine), &there).created;
    let theirs = landed.worktree;
    assert!(theirs.path.starts_with(&there.root));
    assert_eq!(theirs.branch, mine.branch);
    assert_eq!(
        git(&theirs.path, &["rev-parse", "HEAD"]),
        git(&mine.path, &["rev-parse", "HEAD"])
    );
    assert_eq!(git(&theirs.path, &["status", "--porcelain"]), before);
    assert_eq!(git(&mine.path, &["status", "--porcelain"]), before);
    assert_eq!(read(&theirs.path, "notes.md"), "two");
    assert_eq!(read(&theirs.path, "new/file with space.md"), "new");
    assert!(!theirs.path.join("old.md").exists());
    assert!(!theirs.path.join(".env").exists(), "git ignores it");
    assert_eq!(git(&there.app(), &["status", "--porcelain"]), "");

    git(&mine.path, &["reset", "-q", "--hard"]);
    git(&mine.path, &["clean", "-qfdx"]);
    assert_eq!(
        mine.remove().unwrap(),
        Fate::Goes {
            unmerged_commits: 1
        }
    );
    commit(&theirs.path, &[("more.md", "more")]);
    let back = there.send(&theirs.path, Some(&theirs), &here).created;
    assert_eq!(back.worktree.path, mine.path);
    assert_eq!(back.worktree.branch, mine.branch);
    assert_eq!(read(&back.worktree.path, "more.md"), "more");
    assert_eq!(
        git(&here.app(), &["rev-parse", &mine.branch]),
        git(&theirs.path, &["rev-parse", "HEAD"])
    );
}

#[test]
fn a_chat_in_the_repository_itself_moves_to_a_worktree_and_leaves_both_checkouts_alone() {
    let here = Desk::new();
    let there = here.elsewhere();
    commit(&here.app(), &[("ahead.md", "not there yet")]);
    write(&here.app(), &[("src/main.rs", "half done")]);
    let landed = here.send(&here.app(), None, &there).created;
    assert_eq!(landed.worktree.branch, "polar/moved-chat");
    assert_eq!(read(&landed.working_dir, "src/main.rs"), "half done");
    assert_eq!(read(&landed.working_dir, "ahead.md"), "not there yet");
    assert_eq!(read(&there.app(), "src/main.rs"), "fn main() {}");
    assert_eq!(read(&here.app(), "src/main.rs"), "half done");
    assert!(!there.app().join("ahead.md").exists());
}

#[test]
fn a_moved_worktree_still_knows_where_its_work_began() {
    let here = Desk::new();
    let there = here.elsewhere();
    let mine = here.worktree();
    commit(&mine.path, &[("mine.md", "mine")]);
    let landed = here.send(&mine.path, Some(&mine), &there);
    let tip = landed.created.worktree.base.clone();
    assert_ne!(tip, mine.base);
    assert_eq!(landed.worktree_begun_with(&mine).base, mine.base);
    let missing = Worktree {
        base: "a".repeat(40),
        ..mine.clone()
    };
    assert_eq!(landed.worktree_begun_with(&missing).base, tip);
}

#[test]
fn nothing_is_sent_that_the_other_machine_has() {
    let here = Desk::new();
    let there = here.elsewhere();
    commit(&there.app(), &[("theirs.md", "only there")]);
    let mine = here.worktree();
    let known = parcel::commits_in(&there.app()).unwrap().unwrap();
    let carried = parcel::pack(&mine.path, Some(&mine), &known).unwrap();
    assert_eq!((carried.uncommitted, carried.bundle), (None, None));
}

#[test]
fn an_edit_in_the_same_second_as_the_commit_comes_along() {
    let here = Desk::new();
    let there = here.elsewhere();
    let app = here.app();
    git(&app, &["config", "core.trustctime", "false"]);
    commit(&app, &[("notes.md", "one")]);
    let notes = app.join("notes.md");
    let at = fs::metadata(&notes).unwrap().modified().unwrap();
    fs::write(&notes, "two").unwrap();
    for file in [notes, app.join(".git/index")] {
        let file = fs::File::options().write(true).open(file).unwrap();
        file.set_modified(at).unwrap();
    }
    let landed = here.send(&app, None, &there).created;
    assert_eq!(read(&landed.working_dir, "notes.md"), "two");
}

#[test]
fn a_repository_is_known_by_its_history_and_not_by_its_name() {
    let here = Desk::new();
    let there = here.elsewhere();
    commit(&here.app(), &[("new.md", "new")]);
    let history = parcel::history_of(&here.app(), None).unwrap();
    let find = |likely: &str| {
        let names = crate::paths::visible_folders(&there.root);
        parcel::repository_with(&history, &there.root, likely, &names)
    };
    assert_eq!(find("app").as_deref(), Some("app"));

    fs::rename(there.app(), there.root.join("renamed")).unwrap();
    let stranger = there.app();
    fs::create_dir(&stranger).unwrap();
    git(&stranger, &["init", "-q"]);
    commit(&stranger, &[("other.md", "other")]);
    fs::create_dir_all(there.root.join("renamed/inside")).unwrap();
    assert_eq!(find("app").as_deref(), Some("renamed"));

    let newer = there.root.join("z-newer");
    let from = here.app();
    git(
        &there.root,
        &["clone", "-q", from.to_str().unwrap(), "z-newer"],
    );
    assert_eq!(find("app").as_deref(), Some("z-newer"), "it has more of it");
    assert_eq!(find("renamed").as_deref(), Some("renamed"));

    fs::remove_dir_all(newer).unwrap();
    fs::remove_dir_all(there.root.join("renamed")).unwrap();
    assert_eq!(find("app"), None);
}

#[test]
fn a_branch_that_went_on_there_is_left_alone() {
    let here = Desk::new();
    let there = here.elsewhere();
    let mine = here.worktree();
    commit(&mine.path, &[("mine.md", "mine")]);
    git(&there.app(), &["checkout", "-q", "-b", &mine.branch]);
    commit(&there.app(), &[("theirs.md", "theirs")]);
    git(&there.app(), &["checkout", "-q", "main"]);
    let theirs = git(&there.app(), &["rev-parse", &mine.branch]);
    let landed = here.send(&mine.path, Some(&mine), &there).created;
    assert_eq!(landed.worktree.branch, "polar/moved-chat");
    assert_eq!(git(&there.app(), &["rev-parse", &mine.branch]), theirs);
}

#[test]
fn a_worktree_that_was_put_away_moves_from_its_branch() {
    let here = Desk::new();
    let there = here.elsewhere();
    let mut mine = here.worktree();
    commit(&mine.path, &[("mine.md", "mine")]);
    mine.left_at = mine.ready_to_go();
    mine.set_aside().unwrap().finish().unwrap();
    assert!(!mine.is_there());
    let landed = here.send(&mine.path, Some(&mine), &there).created;
    assert_eq!(landed.worktree.branch, mine.branch);
    assert_eq!(read(&landed.working_dir, "mine.md"), "mine");
}

#[test]
fn what_would_be_lost_on_the_way_is_refused() {
    let here = Desk::new();
    let refused = |because: &str| {
        let known = parcel::commits_in(&here.app()).unwrap().unwrap();
        let error = parcel::pack(&here.app(), None, &known).unwrap_err();
        assert!(error.to_string().contains(because), "{error}");
        assert_eq!(git(&here.app(), &["for-each-ref", "refs/polar-code"]), "");
    };
    let stranger = tempfile::tempdir().unwrap();
    git(stranger.path(), &["init", "-q"]);
    assert_eq!(parcel::commits_in(stranger.path()).unwrap(), None);
    commit(stranger.path(), &[("other.md", "other")]);
    let known = parcel::commits_in(stranger.path()).unwrap().unwrap();
    let error = parcel::pack(&here.app(), None, &known).unwrap_err();
    assert!(error.to_string().contains("another repository"), "{error}");

    let inner = here.app().join("inner");
    fs::create_dir(&inner).unwrap();
    git(&inner, &["init", "-q"]);
    commit(&inner, &[("a.md", "a")]);
    refused("a repository of its own");
    fs::remove_dir_all(&inner).unwrap();

    git(&here.app(), &["checkout", "-q", "-b", "side"]);
    commit(&here.app(), &[("src/main.rs", "side")]);
    git(&here.app(), &["checkout", "-q", "main"]);
    commit(&here.app(), &[("src/main.rs", "main")]);
    let merge = Command::new("git")
        .arg("-C")
        .arg(here.app())
        .args(["merge", "-q", "side"])
        .output()
        .unwrap();
    assert!(!merge.status.success());
    refused("not finished");
}

#[test]
fn a_changed_submodule_does_not_move() {
    let desk = Desk::new();
    let worktree = desk.with_submodule();
    let known = parcel::commits_in(&desk.app()).unwrap().unwrap();
    parcel::pack(&worktree.path, Some(&worktree), &known).unwrap();
    write(&worktree.path.join("lib"), &[("src/main.rs", "changed")]);
    let error = parcel::pack(&worktree.path, Some(&worktree), &known).unwrap_err();
    assert!(error.to_string().contains("submodule"), "{error}");
}

#[test]
fn a_move_that_fails_or_is_undone_leaves_the_other_repository_as_it_was() {
    let here = Desk::new();
    let there = here.elsewhere();
    let mine = here.worktree();
    commit(&mine.path, &[("mine.md", "one")]);
    here.send(&mine.path, Some(&mine), &there).undo();
    there.assert_untouched();

    let old = git(&here.app(), &["rev-parse", "main"]);
    git(&there.app(), &["branch", &mine.branch, &old]);
    here.send(&mine.path, Some(&mine), &there).undo();
    assert_eq!(git(&there.app(), &["rev-parse", &mine.branch]), old);
    assert_eq!(there.registered(), 0);

    git(&there.app(), &["branch", "-D", &mine.branch]);
    commit(&mine.path, &[("mine.md", "never sent")]);
    let known = parcel::commits_in(&there.app()).unwrap().unwrap();
    let mut carried = parcel::pack(&mine.path, Some(&mine), &known).unwrap();
    carried.bundle = None;
    assert!(parcel::unpack(&carried, &there.app(), "Moved chat", &[], None).is_err());
    carried.tip = "--help".into();
    assert!(parcel::unpack(&carried, &there.app(), "Moved chat", &[], None).is_err());
    there.assert_untouched();
}
