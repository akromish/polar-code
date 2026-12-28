use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use super::*;
use crate::changes::How;

const BRANCH: &str = "polar/cache";
const ADDRESS: &str = "https://github.com/acme/app";

struct Place {
    dir: tempfile::TempDir,
}

fn git(folder: &Path, args: &[&str]) -> String {
    Git::at(folder).line(args).unwrap()
}

fn commit_all(folder: &Path, message: &str) {
    git(folder, &["add", "--all"]);
    git(
        folder,
        &["commit", "--quiet", "--allow-empty", "-m", message],
    );
}

impl Place {
    fn new() -> Self {
        let place = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        let (hub, folder) = (place.hub(), place.folder());
        let hub_name = hub.to_str().unwrap();
        git(
            place.dir.path(),
            &["init", "--quiet", "--bare", "-b", "main", hub_name],
        );
        std::fs::create_dir(&folder).unwrap();
        git(&folder, &["init", "--quiet", "-b", "main"]);
        git(&folder, &["config", "user.name", "Test"]);
        git(&folder, &["config", "user.email", "test@example.com"]);
        git(&folder, &["remote", "add", "origin", hub_name]);
        place.write("kept.txt", "one\n");
        place.write("moved.txt", &"a line\n".repeat(20));
        place.write("gone.txt", "bye\n");
        commit_all(&folder, "First");
        git(&folder, &["push", "--quiet", "origin", "main"]);
        git(&folder, &["switch", "--quiet", "-c", BRANCH]);
        place
    }

    fn hub(&self) -> PathBuf {
        self.dir.path().join("hub.git")
    }

    fn folder(&self) -> PathBuf {
        self.dir.path().join("app")
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.folder().join(name), text).unwrap();
    }

    fn hook(&self, name: &str, script: &str) {
        let path = self.folder().join(".git/hooks").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn checkout(&self) -> Checkout {
        let repository = crate::pulls::Repository::of_remote(ADDRESS).unwrap();
        let mut checkout = Checkout::of(&self.folder()).unwrap();
        checkout.repositories = vec![repository.clone()];
        checkout.remotes = vec![Remote {
            name: "origin".into(),
            url: ADDRESS.into(),
            repository,
        }];
        checkout
    }

    fn opening(&self, is_alone: bool) -> Opening {
        let found = self.checkout().opening(is_alone, Some("main"), None);
        found.unwrap().expect("there is something to open")
    }

    fn commit(&self, files: &[&str]) -> Result<(), Failure> {
        let new = NewCommit {
            files: files.iter().map(|file| (*file).to_owned()).collect(),
            message: "Chosen files".into(),
        };
        self.checkout()
            .commit(&new, &Environment::default(), &Cancel::default())
    }

    fn push(&self) -> Result<(), Failure> {
        self.checkout()
            .push(&Environment::default(), &Cancel::default())
    }

    fn status(&self) -> String {
        git(&self.folder(), &["status", "--porcelain"])
    }
}

#[test]
fn a_request_holds_the_commits_since_its_base_and_offers_what_is_not_committed() {
    let place = Place::new();
    let nothing = place.checkout().opening(true, Some("main"), None).unwrap();
    assert_eq!(nothing, None);
    commit_all(&place.folder(), "Second");
    place.write("new.txt", "one\ntwo\n");
    let opening = place.opening(true);
    assert_eq!(opening.holds(), "1 commit on polar/cache");
    assert_eq!((opening.base.as_str(), &opening.blocked), ("main", &None));
    assert_eq!(opening.bases, ["main"]);
    let file = FileToCommit {
        path: "new.txt".into(),
        how: How::Added,
        added: 2,
        removed: 0,
    };
    assert_eq!(opening.files, [file]);
    assert_eq!(opening.notes, [] as [&str; 0]);
    let shared = place.opening(false);
    assert_eq!(shared.blocked, Some(Blocked::SharedFolder));
}

#[test]
fn commits_of_the_base_that_are_only_here_are_named() {
    let place = Place::new();
    let folder = place.folder();
    git(&folder, &["switch", "--quiet", "main"]);
    commit_all(&folder, "Only here");
    commit_all(&folder, "Only here too");
    let on_main = place.opening(true);
    assert_eq!(on_main.blocked, Some(Blocked::SharedBranch("main".into())));
    git(&folder, &["branch", "--force", BRANCH, "main"]);
    git(&folder, &["switch", "--quiet", BRANCH]);
    commit_all(&folder, "Mine");
    let notes = place.opening(true).notes;
    assert_eq!(notes, ["Includes 2 commits of main not on GitHub yet."]);
}

#[test]
fn a_branch_that_began_on_another_one_goes_there_if_github_has_it() {
    let place = Place::new();
    let folder = place.folder();
    commit_all(&folder, "Below");
    git(&folder, &["switch", "--quiet", "-c", "polar/above"]);
    commit_all(&folder, "Above");
    let opening = || {
        let found = place.checkout().opening(true, Some(BRANCH), None);
        found.unwrap().unwrap()
    };
    let before = opening();
    assert_eq!((before.base.as_str(), before.commits), ("main", 2));
    let note = "Includes 1 commit of polar/cache, where this branch started.";
    assert_eq!(before.notes, [note]);
    git(&folder, &["push", "--quiet", "origin", BRANCH]);
    let after = opening();
    assert_eq!((after.base.as_str(), after.commits), (BRANCH, 1));
    assert_eq!(after.bases, [BRANCH, "main"]);
    let chosen = place.checkout().opening(true, Some(BRANCH), Some("main"));
    assert_eq!(chosen.unwrap().unwrap().base, "main");
}

#[test]
fn a_fork_is_pushed_to_and_the_request_opened_where_it_came_from() {
    let place = Place::new();
    let folder = place.folder();
    let upstream = crate::pulls::Repository::of_remote("https://github.com/up/app").unwrap();
    git(&folder, &["update-ref", "refs/remotes/up/trunk", "HEAD"]);
    git(
        &folder,
        &[
            "symbolic-ref",
            "refs/remotes/up/HEAD",
            "refs/remotes/up/trunk",
        ],
    );
    commit_all(&folder, "Mine");
    let mut checkout = place.checkout();
    checkout.repositories.push(upstream.clone());
    checkout.remotes.push(Remote {
        name: "up".into(),
        url: "https://github.com/up/app".into(),
        repository: upstream.clone(),
    });
    let opening = checkout.opening(true, None, None).unwrap().unwrap();
    assert_eq!(opening.base, "main", "a remote of another name is not it");
    git(&folder, &["config", "remote.up.gh-resolved", "base"]);
    let opening = checkout.opening(true, None, None).unwrap().unwrap();
    assert_eq!(opening.repository, upstream);
    assert_eq!(opening.base, "trunk");
    assert!(opening.is_across_repositories());
    git(&folder, &["config", "--unset", "remote.up.gh-resolved"]);
    git(&folder, &["config", "remote.up.glab-resolved", "base"]);
    let opening = checkout.opening(true, None, None).unwrap().unwrap();
    assert_eq!(opening.repository, upstream);
}

#[test]
fn a_template_of_gitlab_is_found_where_gitlab_keeps_it() {
    let place = Place::new();
    let templates = place.folder().join(".gitlab/merge_request_templates");
    std::fs::create_dir_all(&templates).unwrap();
    place.write("default.md", "not a template\n");
    assert_eq!(place.checkout().template(), None);
    std::fs::write(templates.join("Release.md"), "## Release\n").unwrap();
    std::fs::write(templates.join("Default.md"), "## What\n").unwrap();
    let template = place.checkout().template();
    assert_eq!(template.as_deref(), Some("## What\n"));
}

#[test]
fn only_the_chosen_files_are_committed_and_what_was_staged_stays_staged() {
    let place = Place::new();
    let folder = place.folder();
    place.write("kept.txt", "two\n");
    place.write("new.txt", "new\n");
    place.write("*.txt", "a strange name\n");
    place.write("other.txt", "of another chat\n");
    place.write("staged.txt", "staged\n");
    git(&folder, &["add", "staged.txt"]);
    git(&folder, &["mv", "moved.txt", "elsewhere.txt"]);
    std::fs::remove_file(folder.join("gone.txt")).unwrap();
    place
        .commit(&["new.txt", "*.txt", "elsewhere.txt", "gone.txt"])
        .unwrap();
    let args = [
        "show",
        "--no-renames",
        "--name-status",
        "--format=%s",
        "HEAD",
    ];
    let committed = git(&folder, &args);
    let mut lines: Vec<&str> = committed.lines().filter(|line| !line.is_empty()).collect();
    lines.sort_unstable();
    let expected = [
        "A\t*.txt",
        "A\telsewhere.txt",
        "A\tnew.txt",
        "Chosen files",
        "D\tgone.txt",
        "D\tmoved.txt",
    ];
    assert_eq!(lines, expected);
    assert_eq!(place.status(), " M kept.txt\nA  staged.txt\n?? other.txt");
}

#[test]
fn a_hook_that_fails_leaves_everything_as_it_was_and_is_quoted() {
    let place = Place::new();
    place.write("kept.txt", "two\n");
    place.write("new.txt", "new\n");
    let before = place.status();
    let script =
        "git diff --cached --name-only\nprintf '\\033[31mlint: 2 errors\\033[0m\\n'\nexit 1";
    place.hook("pre-commit", script);
    let failure = place.commit(&["new.txt"]).unwrap_err();
    assert_eq!(failure.stage, Stage::Committing);
    assert_eq!(failure.said, "new.txt\nlint: 2 errors");
    assert_eq!(place.status(), before);
}

#[test]
fn a_commit_that_hangs_is_ended_by_stop() {
    let place = Place::new();
    place.write("new.txt", "new\n");
    place.hook("pre-commit", "sleep 20");
    let cancel = Cancel::default();
    let canceller = cancel.clone();
    let stopping = thread::spawn(move || {
        thread::sleep(Duration::from_millis(200));
        canceller.cancel();
    });
    let new = NewCommit {
        files: vec!["new.txt".into()],
        message: "Never".into(),
    };
    let done = place
        .checkout()
        .commit(&new, &Environment::default(), &cancel);
    stopping.join().unwrap();
    assert_eq!(done, Err(Failure::stopped(Stage::Committing)));
    assert_eq!(place.status(), "?? new.txt");
}

#[test]
fn a_branch_is_pushed_under_its_own_name_and_never_by_force() {
    let place = Place::new();
    let folder = place.folder();
    git(&folder, &["branch", "--quiet", "-u", "origin/main"]);
    git(&folder, &["config", "push.default", "upstream"]);
    commit_all(&folder, "Mine");
    let on_main = git(&place.hub(), &["rev-parse", "main"]);
    place.push().unwrap();
    let here = git(&folder, &["rev-parse", "HEAD"]);
    assert_eq!(git(&place.hub(), &["rev-parse", BRANCH]), here);
    assert_eq!(git(&place.hub(), &["rev-parse", "main"]), on_main);

    git(
        &folder,
        &[
            "commit",
            "--quiet",
            "--amend",
            "--allow-empty",
            "-m",
            "Rewritten",
        ],
    );
    let failure = place.push().unwrap_err();
    assert_eq!(failure.stage, Stage::Pushing);
    assert!(failure.said.contains("rejected"), "{}", failure.said);
    assert_eq!(git(&place.hub(), &["rev-parse", BRANCH]), here);
}

#[test]
fn a_new_branch_follows_the_one_it_was_pushed_to() {
    let place = Place::new();
    commit_all(&place.folder(), "Mine");
    place.push().unwrap();
    let args = ["rev-parse", "--abbrev-ref", "@{upstream}"];
    assert_eq!(git(&place.folder(), &args), "origin/polar/cache");
}

#[test]
fn hooks_run_in_the_environment_that_is_given() {
    let place = Place::new();
    place.write("new.txt", "new\n");
    place.hook("pre-commit", "test \"$FROM_THE_SHELL\" = yes");
    assert!(place.commit(&["new.txt"]).is_err());
    let mut variables = vec![("FROM_THE_SHELL".to_owned(), "yes".to_owned())];
    let path = std::env::var("PATH").unwrap();
    variables.push(("PATH".to_owned(), path));
    let environment = Environment::made_of(variables);
    let new = NewCommit {
        files: vec!["new.txt".into()],
        message: "In the shell's environment".into(),
    };
    let done = place
        .checkout()
        .commit(&new, &environment, &Cancel::default());
    assert_eq!(done, Ok(()));
}

#[test]
fn a_draft_is_made_from_all_the_work_and_the_repositorys_template() {
    let place = Place::new();
    let folder = place.folder();
    std::fs::create_dir(folder.join(".github")).unwrap();
    place.write(".github/Pull_Request_Template.md", "## Why\n");
    commit_all(&folder, "Add a template");
    place.write("new.txt", "new\n");
    let material = place.checkout().material(&place.opening(true)).unwrap();
    assert_eq!(material.template.as_deref(), Some("## Why\n"));
    assert_eq!(material.headlines, "Add a template");
    let paths: Vec<&str> = material.files.iter().map(|file| &*file.path).collect();
    assert_eq!(paths, [".github/Pull_Request_Template.md", "new.txt"]);
}
