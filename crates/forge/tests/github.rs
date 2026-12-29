use std::path::Path;

use polar_core::Repository;
use polar_core::pulls::{
    Gate, Merging, Method, NewRequest, Next, Outcome, PullChange, Review, Site, State, Step,
    Trouble,
};
use polar_forge::{Budget, Forge, Forges, Found, GitHub};

fn github() -> GitHub {
    GitHub::at(Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/gh"))
}

fn repository(name: &str) -> Repository {
    Repository::new("github.com", "acme", name).unwrap()
}

#[test]
fn a_request_is_read_with_all_pages_of_its_checks() {
    let read = github().read(&repository("app"), 42).unwrap();
    let budget = Budget {
        limit: 5000,
        remaining: 4321,
        resets_at: 1_798_110_000_000,
    };
    assert_eq!(read.budget, Some(budget));
    assert!(!budget.is_short());

    let request = read.request;
    assert_eq!((request.number, request.state), (42, State::Open));
    assert_eq!(request.title, "Add a cache");
    assert_eq!(
        (request.branch.as_str(), request.base.as_str()),
        ("polar/cache", "main")
    );
    assert_eq!(request.commit, "2".repeat(40));
    assert_eq!(request.author, "sam");
    assert_eq!(request.from, Some(repository("app")));
    assert!(request.can_push);
    assert_eq!(
        (request.gate, request.review),
        (Gate::Blocked, Review::ChangesRequested)
    );
    assert!(request.needs_approval && !request.is_draft && !request.is_queued);
    assert_eq!(request.commits.len(), 2);
    assert_eq!(request.id, "PR_kwDOAAAAAc4AAAAq");
    let merging = Merging {
        is_allowed: true,
        methods: vec![Method::Squash, Method::Merge],
        can_wait: true,
        can_mark_ready: true,
        ..Merging::default()
    };
    assert_eq!(request.merging, merging);

    let checks: Vec<_> = request
        .checks
        .iter()
        .map(|check| (check.title(), check.outcome, check.is_required, check.job))
        .collect();
    let named = |title: &str| title.to_owned();
    assert_eq!(
        checks,
        [
            (named("CI / test"), Outcome::Failed, true, Some(101)),
            (named("CI / lint"), Outcome::Cancelled, true, Some(102)),
            (named("CI / build"), Outcome::Passed, true, Some(103)),
            (named("CI / docs"), Outcome::Skipped, false, Some(104)),
            (named("CI / e2e"), Outcome::Running, false, Some(105)),
            (named("deploy/preview"), Outcome::Running, false, None),
            (named("security"), Outcome::Skipped, false, None),
            (named("legacy"), Outcome::Failed, false, None),
        ]
    );
    let verdict = request.verdict(0);
    assert_eq!(verdict.says, "2 checks failed");
    assert_eq!(verdict.next, Some(Next::Ask(Step::FixChecks)));
}

#[test]
fn only_what_is_still_open_or_still_stands_is_kept_of_a_review() {
    let request = github().read(&repository("app"), 42).unwrap().request;
    let threads: Vec<_> = request
        .threads
        .iter()
        .map(|thread| (thread.path.as_str(), thread.line, thread.is_outdated))
        .collect();
    assert_eq!(
        threads,
        [
            ("src/cache.rs", Some(12), false),
            ("src/main.rs", None, true)
        ]
    );
    let authors = request.threads[0].comments.iter();
    let authors: Vec<_> = authors.map(|comment| comment.author.as_str()).collect();
    assert_eq!(authors, ["kim", "ghost"]);
    let allowed = request.threads.iter();
    let allowed: Vec<_> = allowed.map(|it| (it.can_reply, it.can_resolve)).collect();
    assert_eq!(allowed, [(true, true), (false, false)]);

    let remarks: Vec<_> = request
        .remarks
        .iter()
        .map(|remark| {
            let comment = &remark.comment;
            (&*comment.author, &*comment.text, remark.wants_changes)
        })
        .collect();
    assert_eq!(
        remarks,
        [
            ("sam", "Not yet.", false),
            ("kim", "", true),
            ("coverage", "Coverage fell.", false),
            ("sam", "Good now.", false),
        ]
    );
}

#[test]
fn a_comment_says_when_it_was_published_and_whether_an_app_wrote_it() {
    let request = github().read(&repository("app"), 42).unwrap().request;
    let apps = request.remarks.iter().filter(|it| it.comment.is_by_an_app);
    let apps: Vec<_> = apps.map(|remark| remark.comment.author.as_str()).collect();
    assert_eq!(apps, ["coverage"]);
    assert_eq!(request.threads[0].comments[0].at, Some(1_798_106_460_000));
    let ended = request.checks.iter().map(|check| check.ended_at.is_some());
    let ended: Vec<bool> = ended.collect();
    assert_eq!(ended, [true, true, true, true, false, true, true, true]);
}

#[test]
fn github_says_who_can_push_and_a_no_is_not_mistaken_for_silence() {
    let github = github();
    let can_push = |name: &str, login: &str| github.can_push(&repository(name), login);
    assert_eq!(can_push("app", "kim"), Ok(true));
    assert_eq!(can_push("app", "sam"), Ok(false));
    assert_eq!(can_push("app", "stranger"), Ok(false));
    assert_eq!(can_push("fork", "kim"), Ok(false));
    assert_eq!(can_push("app", "../../user"), Ok(false));
    assert!(can_push("app", "busy").is_err());
}

#[test]
fn a_branch_is_looked_up_with_where_its_requests_come_from() {
    let found = github().find(&repository("app"), "polar/cache").unwrap();
    let from = |number: u64, owner: Option<&str>| Found {
        number,
        head: owner.and_then(|owner| Repository::new("github.com", owner, "app")),
    };
    assert_eq!(
        found,
        [
            from(42, Some("acme")),
            from(43, Some("other")),
            from(44, None)
        ]
    );
}

#[test]
fn a_host_is_served_if_it_is_github_or_gh_is_signed_in_there() {
    let github = github();
    for host in ["github.com", "acme.ghe.com", "code.example.com"] {
        assert_eq!(github.serves(host), Some(Site::GitHub), "{host}");
    }
    assert_eq!(github.serves("gitlab.com"), None);
}

#[test]
fn a_log_is_asked_for_by_its_job() {
    let log = github().log(&repository("app"), 101).unwrap();
    assert_eq!(log, "repos/acme/app/actions/jobs/101/logs\n");
}

#[test]
fn a_request_is_opened_once_and_a_refusal_says_why() {
    let open = |branch: &str| {
        let into = repository("app");
        let new = NewRequest {
            repository: into.clone(),
            branch: branch.into(),
            base: "main".into(),
            title: "Add a cache".into(),
            text: String::new(),
            is_draft: false,
            commit: None,
        };
        github().create(&new, &into)
    };
    assert_eq!(open("polar/cache"), Ok(43));
    let refused = open("taken").unwrap_err().to_string();
    assert_eq!(refused, "A pull request already exists for acme:taken.");
}

#[test]
fn a_merge_that_github_refuses_says_why() {
    let request = github().read(&repository("app"), 42).unwrap().request;
    let merge = |commit: &str| {
        let change = PullChange::Merge {
            method: Method::Squash,
            commit: commit.into(),
        };
        github().change(&request, &change)
    };
    assert_eq!(merge(&request.commit), Ok(()));
    let refused = merge("moved").unwrap_err().to_string();
    assert!(refused.contains("Head branch was modified"), "{refused}");
}

#[test]
fn what_went_wrong_is_told_apart() {
    let trouble = |name: &str| github().read(&repository(name), 42).unwrap_err();
    let host = "github.com".to_owned();
    let signed_out = Trouble::SignedOut {
        site: Site::GitHub,
        host,
    };
    assert_eq!(trouble("signed-out"), signed_out);
    assert_eq!(trouble("expired"), signed_out);
    assert_eq!(
        trouble("missing").to_string(),
        "Could not resolve to a Repository with the name 'acme/missing'."
    );
    assert!(trouble("offline").to_string().contains("no route to host"));
}

#[test]
#[ignore = "asks with the gh or glab that is signed in here, and only reads"]
fn live_a_request_is_read() {
    let wanted = std::env::var("POLAR_CODE_PULL_REQUEST").expect("the address of a pull request");
    let (repository, number) =
        Repository::pull_in(&wanted).expect("an address on GitHub or GitLab");
    let forges = Forges::default();
    let read = forges.read(&repository, number).unwrap();
    println!("{:?}\n{:#?}", read.budget, read.request.verdict(0));
    let found = forges.find(&repository, &read.request.branch).unwrap();
    println!("{found:#?}");
    let job = read.request.checks.iter().find_map(|check| check.job);
    if let Some(job) = job {
        let log = forges.log(&repository, job).unwrap();
        println!("{}", polar_core::pulls::end_of_log(&log));
    }
}
