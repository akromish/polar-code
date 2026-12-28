use std::path::Path;

use polar_core::pulls::{
    Gate, Merging, Method, NewRequest, Next, Outcome, PullChange, Review, Site, State, Step,
    Trouble, end_of_log,
};
use polar_core::{PullRequest, Repository};
use polar_forge::{Forge, Forges, Found, GitHub, GitLab};

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(name)
}

fn gitlab() -> GitLab {
    GitLab::at(fixture("glab"))
}

fn repository(name: &str) -> Repository {
    Repository::new("gitlab.com", "acme/web", name).unwrap()
}

fn fork() -> Repository {
    Repository::new("gitlab.com", "kim", "shop").unwrap()
}

fn request() -> PullRequest {
    gitlab().read(&repository("shop"), 42).unwrap().request
}

#[test]
fn a_merge_request_is_read_with_all_pages_of_its_jobs() {
    let request = request();
    assert_eq!((request.number, request.state), (42, State::Open));
    assert_eq!(request.id, "gid://gitlab/MergeRequest/4200");
    assert_eq!(
        (request.branch.as_str(), request.base.as_str()),
        ("polar/cache", "main")
    );
    assert_eq!(request.commit, "2".repeat(40));
    assert_eq!(request.from, Some(fork()));
    assert!(!request.can_push);
    assert_eq!(
        (request.gate, request.review),
        (Gate::Blocked, Review::Waiting)
    );
    let headlines: Vec<&str> = request.commits.iter().map(|it| &*it.headline).collect();
    assert_eq!(headlines, ["Add a cache", "Read a price once"]);
    let merging = Merging {
        is_allowed: true,
        methods: vec![Method::Squash, Method::FastForward],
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
            (named("test / test"), Outcome::Failed, true, Some(901)),
            (named("test / lint"), Outcome::Failed, false, Some(902)),
            (named("deploy / deploy"), Outcome::Skipped, false, Some(903)),
            (named("deploy / downstream"), Outcome::Running, true, None),
            (named("build / docs"), Outcome::Passed, true, Some(905)),
        ]
    );
    let page = "https://gitlab.com/acme/web/shop/-/jobs/901";
    assert_eq!(request.checks[0].page(), Some(page));
    assert_eq!(request.verdict(0).says, "1 check failed");
}

#[test]
fn only_threads_that_can_be_resolved_and_are_not_ask_for_something() {
    let request = request();
    let threads: Vec<_> = request
        .threads
        .iter()
        .map(|thread| {
            let said = thread.comments.iter();
            let said: Vec<&str> = said.map(|comment| &*comment.author).collect();
            (thread.place(), said, thread.can_reply && thread.can_resolve)
        })
        .collect();
    assert_eq!(
        threads,
        [
            ("src/main.rs:12".to_owned(), vec!["kim", "sam"], true),
            ("the whole request".to_owned(), vec!["ghost"], true),
            ("src/gone.rs".to_owned(), vec!["kim"], true),
        ]
    );
    assert_eq!(request.threads[1].file_in(Path::new("/app")), None);
    let [remark] = &request.remarks[..] else {
        panic!("{:?}", request.remarks);
    };
    assert_eq!(remark.comment.author, "project_7_bot");
    assert!(!remark.comment.is_by_an_app);
}

#[test]
fn a_branch_leads_to_its_requests_and_a_job_to_its_log() {
    let found = gitlab().find(&repository("shop"), "polar/cache").unwrap();
    let one = |number: u64, head: Option<Repository>| Found { number, head };
    assert_eq!(
        found,
        [
            one(42, Some(repository("shop"))),
            one(41, Some(fork())),
            one(40, None),
        ]
    );
    let log = gitlab().log(&repository("shop"), 901).unwrap();
    assert_eq!(
        end_of_log(&log),
        "Executing \"step_script\" stage of the job script\n$ cargo test\n\
         panicked at src/main.rs\nERROR: Job failed: exit code 101"
    );
}

#[test]
fn only_a_developer_of_the_project_is_known_to_push() {
    let gitlab = gitlab();
    let can_push = |login: &str| gitlab.can_push(&repository("shop"), login).unwrap();
    assert!(can_push("kim") && can_push("Kim"));
    for login in ["sam", "kimber", "nobody", "", "kim/../sam"] {
        assert!(!can_push(login), "{login}");
    }
}

#[test]
fn a_problem_says_what_to_do_about_it() {
    let read = |host: &str, name: &str| {
        let repository = Repository::new(host, "acme/web", name).unwrap();
        gitlab().read(&repository, 42).unwrap_err()
    };
    let signed_out = |host: &str| Trouble::SignedOut {
        site: Site::GitLab,
        host: host.to_owned(),
    };
    assert_eq!(read("gitlab.com", "expired"), signed_out("gitlab.com"));
    let elsewhere = read("gitlab.acme.dev", "hidden");
    assert_eq!(elsewhere, signed_out("gitlab.acme.dev"));
    assert_eq!(
        elsewhere.remedy().unwrap(),
        "glab auth login --hostname gitlab.acme.dev"
    );
    let missing = Trouble::Failed("The merge request was not found on GitLab.".into());
    assert_eq!(read("gitlab.com", "hidden"), missing);
    let absent = gitlab().read(&repository("shop"), 9).unwrap_err();
    assert_eq!(absent, missing);
    assert!(
        read("gitlab.com", "offline")
            .to_string()
            .contains("no route")
    );
}

#[test]
fn a_change_is_done_or_says_why_not() {
    let request = request();
    let forge = gitlab();
    let merge = |commit: &str| PullChange::Merge {
        method: Method::Squash,
        commit: commit.to_owned(),
    };
    forge.change(&request, &merge(&request.commit)).unwrap();
    let refused = forge.change(&request, &merge("moved")).unwrap_err();
    assert!(refused.to_string().contains("not at the anticipated SHA"));
    let stuck = PullRequest {
        number: 43,
        ..request.clone()
    };
    let refused = forge.change(&stuck, &merge("stuck")).unwrap_err();
    assert!(refused.to_string().contains("does not match the push rule"));
    let refused = forge.change(&stuck, &merge("else")).unwrap_err();
    assert!(refused.to_string().contains("does not exist"));

    forge.change(&request, &PullChange::MarkAsReady).unwrap();
    forge.change(&request, &PullChange::StopWaiting).unwrap();
    let refused = forge.change(&stuck, &PullChange::StopWaiting).unwrap_err();
    assert!(refused.to_string().contains("Can not cancel"));
    let thread = request.threads[0].id.clone();
    let resolve = PullChange::Resolve { thread };
    forge.change(&request, &resolve).unwrap();
}

#[test]
fn a_request_is_opened_from_the_branch_or_from_a_fork() {
    let forge = gitlab();
    let mut new = NewRequest {
        repository: repository("shop"),
        branch: "polar/cache".into(),
        base: "main".into(),
        title: "Add a cache".into(),
        text: String::new(),
        is_draft: false,
        commit: None,
    };
    assert_eq!(forge.create(&new, &repository("shop")), Ok(43));
    assert_eq!(forge.create(&new, &fork()), Ok(44));
    new.branch = "taken".into();
    let refused = forge.create(&new, &repository("shop")).unwrap_err();
    assert!(
        refused
            .to_string()
            .starts_with("Another open merge request")
    );
}

#[test]
fn each_host_is_asked_through_the_program_that_knows_it() {
    let forges = Forges::new(GitHub::at(fixture("gh")), gitlab());
    let site = |host: &str| forges.serves(host);
    assert_eq!(site("github.com"), Some(Site::GitHub));
    assert_eq!(site("code.example.com"), Some(Site::GitHub));
    assert_eq!(site("gitlab.com"), Some(Site::GitLab));
    assert_eq!(site("gitlab.example.com"), Some(Site::GitLab));
    assert_eq!(site("git.example.com"), Some(Site::GitLab));
    assert_eq!(site("bitbucket.org"), None);
    let read = forges.read(&repository("shop"), 42).unwrap();
    assert_eq!(read.request.numbered(), "!42");
    let step = Some(Next::Ask(Step::FixChecks));
    assert_eq!(read.request.verdict(0).next, None);
    let mine = PullRequest {
        can_push: true,
        ..read.request
    };
    assert_eq!(mine.verdict(0).next, step);
}
