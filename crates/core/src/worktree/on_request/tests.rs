use std::os::unix::fs::PermissionsExt;

use super::*;

const NOT_COPIED: &str = "were not copied, because the request comes from a fork";

struct Hub {
    desk: Desk,
}

impl Hub {
    fn new() -> Self {
        let hub = Self { desk: Desk::new() };
        let (root, app) = (&hub.desk.root, hub.desk.app());
        for owner in ["acme", "sam"] {
            let bare = root.join("hub").join(owner).join("app.git");
            fs::create_dir_all(&bare).unwrap();
            git(&bare, &["init", "-q", "--bare", "-b", "main"]);
        }
        let ssh = root.join("ssh");
        let script = format!(
            "#!/bin/sh\ncd '{}'\nfor last; do :; done\neval \"$last\"\n",
            root.join("hub").display()
        );
        fs::write(&ssh, script).unwrap();
        fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
        for (name, value) in [
            ("core.sshCommand", ssh.to_str().unwrap()),
            ("ssh.variant", "simple"),
            ("user.name", "A"),
            ("user.email", "a@example.com"),
        ] {
            git(&app, &["config", name, value]);
        }
        let origin = "git@github.com:acme/app.git";
        git(&app, &["remote", "add", "origin", origin]);
        git(&app, &["push", "-q", "origin", "main"]);
        hub
    }

    fn app(&self) -> PathBuf {
        self.desk.app()
    }

    fn head_of(&self, owner: &str, name: &str) -> String {
        let bare = self.desk.root.join("hub").join(owner).join("app.git");
        git(&bare, &["rev-parse", name])
    }

    fn propose(&self, start: &PullStart, files: &[(&str, &str)]) -> String {
        let app = self.app();
        git(&app, &["switch", "-q", "-c", "theirs"]);
        commit(&app, files);
        let commit = git(&app, &["rev-parse", "HEAD"]);
        let owner = match start.is_from_a_fork() {
            true => "sam",
            false => "acme",
        };
        let there = format!("HEAD:refs/heads/{}", start.branch);
        let host = start.repository.host();
        let place = format!("git@{host}:{owner}/app.git");
        git(&app, &["push", "-q", &place, &there]);
        let request = format!("HEAD:{}", start.head());
        git(&app, &["push", "-q", "origin", &request]);
        git(&app, &["switch", "-q", "main"]);
        git(&app, &["branch", "-q", "-D", "theirs"]);
        let tracked = format!("refs/remotes/origin/{}", start.branch);
        git(&app, &["update-ref", "-d", &tracked]);
        commit
    }

    fn create(&self, start: &PullStart) -> Created {
        on_request::create(&self.app(), start, &[], &Cancel::default()).unwrap()
    }
}

fn start() -> PullStart {
    PullStart {
        repository: Repository::new("github.com", "acme", "app").unwrap(),
        number: 42,
        title: "Add a cache".into(),
        author: "sam".into(),
        branch: "cache".into(),
        base: "main".into(),
        from: Repository::new("github.com", "acme", "app"),
        can_push: true,
    }
}

fn from_a_fork() -> PullStart {
    PullStart {
        from: Repository::new("github.com", "sam", "app"),
        ..start()
    }
}

fn pushed(folder: &Path) {
    let checkout = Checkout::of(folder).unwrap();
    let environment = crate::login::Environment::default();
    checkout.push(&environment, &Cancel::default()).unwrap();
}

#[test]
fn a_worktree_starts_at_the_request_and_pushes_back_to_its_branch() {
    let hub = Hub::new();
    let base = git(&hub.app(), &["rev-parse", "main"]);
    let commit_there = hub.propose(&start(), &[("cache.rs", "")]);
    commit(&hub.app(), &[("only-here", "")]);

    let made = hub.create(&start());
    let worktree = &made.worktree;
    assert_eq!(made.problems, Vec::<String>::new());
    assert!(worktree.path.ends_with("app/42-add-a-cache"));
    assert_eq!(head(&worktree.path), ("cache".into(), commit_there.clone()));
    assert_eq!(
        (&worktree.base, worktree.from.as_deref()),
        (&base, Some("main"))
    );
    assert_eq!(git(&hub.app(), &["for-each-ref", "refs/polar-code"]), "");

    let checkout = Checkout::of(&worktree.path).unwrap();
    assert_eq!(checkout.not_pushed("cache", &commit_there), 0);
    commit(&worktree.path, &[("more.rs", "")]);
    assert_eq!(checkout.not_pushed("cache", &commit_there), 1);
    pushed(&worktree.path);
    assert_eq!(hub.head_of("acme", "cache"), head(&worktree.path).1);
}

#[test]
fn a_name_that_is_taken_here_changes_only_the_local_branch() {
    let hub = Hub::new();
    let commit_there = hub.propose(&start(), &[("cache.rs", "")]);
    git(&hub.app(), &["branch", "cache"]);
    let made = hub.create(&start());
    assert_eq!(made.worktree.branch, "cache-42");
    let checkout = Checkout::of(&made.working_dir).unwrap();
    assert_eq!(checkout.name_there(), Some("cache"));
    commit(&made.working_dir, &[("more.rs", "")]);
    assert_eq!(checkout.not_pushed("cache", &commit_there), 1);
    pushed(&made.working_dir);
    assert_eq!(hub.head_of("acme", "cache"), head(&made.working_dir).1);

    let on_main = PullStart {
        branch: "main".into(),
        number: 43,
        ..from_a_fork()
    };
    hub.propose(&on_main, &[("other.rs", "")]);
    let made = hub.create(&on_main);
    assert_eq!(made.worktree.branch, "main-43", "never the base's own name");
}

#[test]
fn a_fork_gets_no_hooks_and_no_ignored_files_and_is_pushed_to_where_it_came_from() {
    let hub = Hub::new();
    let app = hub.app();
    let files = [
        (INCLUDE_FILE, ".env\n"),
        ("on-checkout.sh", "touch hooked\n"),
    ];
    let own = PullStart {
        number: 41,
        branch: "own".into(),
        ..start()
    };
    for start in [&own, &from_a_fork()] {
        hub.propose(start, &files);
    }
    hook(&hub.desk, "#!/bin/sh\n. ./on-checkout.sh\n");
    write(&app, &[(".env", "SECRET=1"), (INCLUDE_FILE, ".env\n")]);

    let trusted = hub.create(&own).worktree.path;
    assert!(trusted.join("hooked").exists());
    assert!(trusted.join(".env").exists());
    let made = hub.create(&from_a_fork());
    let worktree = &made.worktree;
    let is_clean = |worktree: &Worktree| {
        !worktree.path.join("hooked").exists() && !worktree.path.join(".env").exists()
    };
    assert!(made.problems[0].contains(NOT_COPIED), "{:?}", made.problems);
    assert!(is_clean(worktree));

    let gone = put_away(worktree);
    assert_eq!(hub.desk.branches(), ["main", "own"], "it is all on GitHub");
    let problems = bring_back(&gone);
    assert!(problems[0].contains(NOT_COPIED), "{problems:?}");
    assert!(is_clean(worktree));
    commit(&worktree.path, &[("more.rs", "")]);
    pushed(&worktree.path);
    assert_eq!(hub.head_of("sam", "cache"), head(&worktree.path).1);
    assert_ne!(
        hub.head_of("acme", "refs/pull/42/head"),
        head(&worktree.path).1
    );
}

#[test]
fn nothing_is_pushed_for_a_request_whose_branch_is_closed_to_the_user() {
    let hub = Hub::new();
    let start = PullStart {
        can_push: false,
        ..from_a_fork()
    };
    hub.propose(&start, &[("cache.rs", "")]);
    let made = hub.create(&start);
    commit(&made.working_dir, &[("more.rs", "")]);
    let checkout = Checkout::of(&made.working_dir).unwrap();
    let environment = crate::login::Environment::default();
    let refused = checkout.push(&environment, &Cancel::default()).unwrap_err();
    assert!(refused.said.contains("cannot push"), "{}", refused.said);
    let hub = hub.desk.root.join("hub/acme/app.git");
    assert_eq!(git(&hub, &["branch", "--format=%(refname:short)"]), "main");
}

#[test]
fn commits_made_on_a_request_are_not_lost_with_its_worktree() {
    let hub = Hub::new();
    hub.propose(&start(), &[("cache.rs", "")]);
    let made = hub.create(&start());
    assert_eq!(made.worktree.fate(), NOTHING_LOST);
    commit(&made.working_dir, &[("more.rs", "")]);
    let unmerged = Fate::Goes {
        unmerged_commits: 1,
    };
    assert_eq!(made.worktree.remove().unwrap(), unmerged);
    assert_eq!(hub.desk.branches(), ["cache", "main"]);
}

#[test]
fn a_request_that_cannot_be_fetched_leaves_nothing_behind() {
    let hub = Hub::new();
    let error = on_request::create(&hub.app(), &start(), &[], &Cancel::default()).unwrap_err();
    assert!(
        format!("{error:#}").contains("#42 could not be fetched"),
        "{error:#}"
    );
    hub.desk.assert_untouched();
    git(&hub.app(), &["remote", "remove", "origin"]);
    let error = on_request::create(&hub.app(), &start(), &[], &Cancel::default()).unwrap_err();
    assert_eq!(
        error.to_string(),
        "app has no remote for github.com/acme/app"
    );
}

#[test]
fn a_merge_request_is_fetched_from_where_gitlab_keeps_it() {
    let hub = Hub::new();
    let app = hub.app();
    let bare = hub.desk.root.join("hub/acme/web/app.git");
    fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "-q", "--bare", "-b", "main"]);
    let origin = "git@gitlab.com:acme/web/app.git";
    git(&app, &["remote", "set-url", "origin", origin]);
    let start = PullStart {
        repository: Repository::new("gitlab.com", "acme/web", "app").unwrap(),
        from: Repository::new("gitlab.com", "sam", "app"),
        ..start()
    };
    assert_eq!(start.head(), "refs/merge-requests/42/head");
    let commit_there = hub.propose(&start, &[("cache.rs", "")]);
    git(&app, &["push", "-q", "origin", "main"]);

    let made = hub.create(&start);
    assert_eq!(head(&made.worktree.path).1, commit_there);
    commit(&made.worktree.path, &[("more.rs", "")]);
    pushed(&made.worktree.path);
    let theirs = hub.head_of("sam", "cache");
    assert_eq!(theirs, head(&made.worktree.path).1);
}

#[test]
fn a_chat_that_moves_takes_along_where_its_request_came_from() {
    let hub = Hub::new();
    let there = hub.desk.root.join("pc/git/app");
    fs::create_dir_all(there.parent().unwrap()).unwrap();
    let app = hub.app();
    git(
        &hub.desk.root,
        &[
            "clone",
            "-q",
            app.to_str().unwrap(),
            there.to_str().unwrap(),
        ],
    );
    let origin = "git@github.com:acme/app.git";
    let ssh = hub.desk.root.join("ssh");
    git(&there, &["remote", "rename", "origin", "hub"]);
    git(&there, &["remote", "set-url", "hub", origin]);
    for (name, value) in [
        ("core.sshCommand", ssh.to_str().unwrap()),
        ("ssh.variant", "simple"),
        ("user.name", "A"),
        ("user.email", "a@example.com"),
    ] {
        git(&there, &["config", name, value]);
    }
    git(&there, &["branch", "cache"]);
    let cache_was_at = git(&there, &["rev-parse", "cache"]);
    fs::write(there.join(".git/info/exclude"), "secret\n").unwrap();
    fs::write(there.join("secret"), "key").unwrap();
    fs::write(there.join(".worktreeinclude"), "secret\n").unwrap();

    let start = from_a_fork();
    hub.propose(&start, &[("cache.rs", "")]);
    let made = hub.create(&start).worktree;
    let known = parcel::commits_in(&there).unwrap().unwrap();
    let carried = parcel::pack(&made.path, Some(&made), &known).unwrap();
    let request = made.request.as_deref();
    let landed = parcel::unpack(&carried, &there, "Moved", &[], request).unwrap();

    let worktree = landed.worktree_begun_with(&made);
    assert!(worktree.is_from_a_fork());
    assert_eq!(worktree.request.as_ref().unwrap().remote, "hub");
    assert!(landed.created.problems[0].contains(NOT_COPIED));
    assert!(!worktree.path.join("secret").exists());
    assert_ne!(
        worktree.branch, "cache",
        "a branch of the user's is left alone"
    );
    assert_eq!(git(&there, &["rev-parse", "cache"]), cache_was_at);
    assert_eq!(
        Checkout::of(&worktree.path).unwrap().name_there(),
        Some("cache")
    );
    commit(&worktree.path, &[("more.rs", "")]);
    pushed(&worktree.path);
    assert_eq!(hub.head_of("sam", "cache"), head(&worktree.path).1);

    let hostile = FromRequest {
        reads: "--upload-pack=evil".into(),
        ..made.request.as_deref().unwrap().clone()
    };
    assert!(parcel::unpack(&carried, &there, "Moved", &[], Some(&hostile)).is_err());
}
