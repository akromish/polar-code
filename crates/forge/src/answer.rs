use std::collections::HashSet;

use polar_core::pulls::{
    Check, Comment, Commit, Gate, Merging, Method, NewRequest, Outcome, PullChange, Remark, Review,
    ReviewThread, State, Trouble,
};
use polar_core::{PullRequest, Repository};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::{Budget, Found, Read};

pub const FIND: &str = include_str!("find.graphql");

pub const READ: &str = concat!(
    include_str!("read.graphql"),
    include_str!("one_check.graphql")
);

pub const CHECKS: &str = concat!(
    include_str!("checks.graphql"),
    include_str!("one_check.graphql")
);

const NOT_UNDERSTOOD: &str = "GitHub's answer was not understood.";

#[derive(Deserialize)]
struct Answer<T> {
    data: Option<T>,
    #[serde(default)]
    errors: Vec<Complaint>,
    message: Option<String>,
}

#[derive(Deserialize)]
struct Complaint {
    message: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Data<T> {
    repository: Option<T>,
    rate_limit: Option<RateLimit>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RateLimit {
    limit: u64,
    remaining: u64,
    reset_at: String,
}

#[derive(Deserialize)]
pub struct Nodes<T> {
    nodes: Option<Vec<Option<T>>>,
}

impl<T> Nodes<T> {
    pub fn all(self) -> impl Iterator<Item = T> {
        self.nodes.into_iter().flatten().flatten()
    }
}

pub fn all<T>(nodes: Option<Nodes<T>>) -> impl Iterator<Item = T> {
    nodes.into_iter().flat_map(Nodes::all)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ByBranch {
    pull_requests: Nodes<OnBranch>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OnBranch {
    number: u64,
    head_repository: Option<Head>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Head {
    name_with_owner: String,
    viewer_permission: Option<String>,
}

impl Head {
    fn on(&self, host: &str) -> Option<Repository> {
        let (owner, name) = self.name_with_owner.split_once('/')?;
        Repository::new(host, owner, name)
    }
}

fn may_write(permission: Option<&str>) -> bool {
    matches!(permission, Some("ADMIN" | "MAINTAIN" | "WRITE"))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ByNumber<T> {
    pull_request: Option<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ToMerge {
    viewer_permission: Option<String>,
    viewer_default_merge_method: Option<String>,
    merge_commit_allowed: bool,
    squash_merge_allowed: bool,
    rebase_merge_allowed: bool,
    pull_request: Option<Pull>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pull {
    id: String,
    number: u64,
    title: String,
    body: String,
    state: String,
    is_draft: bool,
    is_in_merge_queue: Option<bool>,
    #[serde(default)]
    is_merge_queue_enabled: bool,
    auto_merge_request: Option<Value>,
    viewer_can_enable_auto_merge: bool,
    viewer_can_update_branch: bool,
    viewer_can_update: bool,
    author: Option<Author>,
    head_ref_name: String,
    head_repository: Option<Head>,
    maintainer_can_modify: bool,
    base_ref_name: String,
    head_ref_oid: String,
    mergeable: String,
    merge_state_status: String,
    review_decision: Option<String>,
    commits: Option<Nodes<OnPull<Headline>>>,
    latest: Option<Nodes<OnPull<Suites>>>,
    status_check_rollup: Option<Rollup>,
    review_threads: Option<Nodes<Thread>>,
    reviews: Option<Nodes<Submitted>>,
    comments: Option<Nodes<Said>>,
}

#[derive(Deserialize)]
struct OnPull<T> {
    commit: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Headline {
    oid: String,
    message_headline: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Suites {
    check_suites: Option<Nodes<Suite>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Suite {
    conclusion: Option<String>,
    workflow_run: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OnlyChecks {
    status_check_rollup: Option<Rollup>,
}

#[derive(Deserialize)]
struct Rollup {
    contexts: Contexts,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Contexts {
    page_info: PageInfo,
    nodes: Option<Vec<Option<Context>>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

impl PageInfo {
    pub fn next(self) -> Option<String> {
        self.end_cursor.filter(|_| self.has_next_page)
    }
}

#[derive(Deserialize)]
#[serde(tag = "__typename")]
enum Context {
    #[serde(rename_all = "camelCase")]
    CheckRun {
        name: String,
        status: String,
        conclusion: Option<String>,
        completed_at: Option<String>,
        details_url: Option<String>,
        is_required: bool,
        check_suite: Option<OfWorkflow>,
    },
    #[serde(rename_all = "camelCase")]
    StatusContext {
        context: String,
        state: String,
        created_at: Option<String>,
        target_url: Option<String>,
        is_required: bool,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OfWorkflow {
    workflow_run: Option<WorkflowRun>,
}

#[derive(Deserialize)]
struct WorkflowRun {
    workflow: Workflow,
}

#[derive(Deserialize)]
struct Workflow {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Thread {
    id: String,
    is_resolved: bool,
    is_outdated: bool,
    path: String,
    line: Option<u32>,
    viewer_can_reply: bool,
    viewer_can_resolve: bool,
    comments: Nodes<Said>,
}

#[derive(Deserialize)]
struct Author {
    #[serde(rename = "__typename")]
    kind: String,
    login: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Said {
    id: Option<String>,
    author: Option<Author>,
    body: String,
    published_at: Option<String>,
    #[serde(default)]
    is_minimized: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Submitted {
    id: String,
    author: Option<Author>,
    body: String,
    state: String,
    submitted_at: Option<String>,
    is_minimized: bool,
}

pub fn millis(time: &str) -> Option<u64> {
    let time: jiff::Timestamp = time.parse().ok()?;
    time.as_millisecond().try_into().ok()
}

fn named(author: Option<Author>) -> String {
    author.map_or_else(|| "ghost".to_owned(), |author| author.login)
}

fn comment_by(author: Option<Author>, text: String, at: Option<&str>) -> Comment {
    let is_by_an_app = author.as_ref().is_some_and(|author| author.kind == "Bot");
    Comment {
        author: named(author),
        text,
        at: at.and_then(millis),
        is_by_an_app,
    }
}

impl From<Said> for Comment {
    fn from(said: Said) -> Self {
        comment_by(said.author, said.body, said.published_at.as_deref())
    }
}

fn page(address: Option<String>) -> Option<String> {
    address.filter(|address| address.starts_with("https://") || address.starts_with("http://"))
}

fn job_in(address: &str) -> Option<u64> {
    let (_, after_run) = address.split_once("/actions/runs/")?;
    let mut parts = after_run.split(['/', '?', '#']);
    let is_a_run = parts.next()?.bytes().all(|digit| digit.is_ascii_digit());
    let is_a_job = matches!(parts.next(), Some("job" | "jobs"));
    (is_a_run && is_a_job).then(|| parts.next()?.parse().ok())?
}

fn outcome_of_run(status: &str, conclusion: Option<&str>) -> Outcome {
    if status != "COMPLETED" {
        return Outcome::Running;
    }
    match conclusion {
        Some("SUCCESS") => Outcome::Passed,
        Some("NEUTRAL" | "SKIPPED") => Outcome::Skipped,
        Some("CANCELLED") => Outcome::Cancelled,
        Some("STALE") | None => Outcome::Running,
        Some(_) => Outcome::Failed,
    }
}

fn outcome_of_status(state: &str) -> Outcome {
    match state {
        "SUCCESS" => Outcome::Passed,
        "PENDING" | "EXPECTED" => Outcome::Running,
        _ => Outcome::Failed,
    }
}

impl From<Context> for Check {
    fn from(context: Context) -> Self {
        match context {
            Context::CheckRun {
                name,
                status,
                conclusion,
                completed_at,
                details_url,
                is_required,
                check_suite,
            } => {
                let run = check_suite.and_then(|suite| suite.workflow_run);
                Self {
                    name,
                    workflow: run.map(|run| run.workflow.name),
                    outcome: outcome_of_run(&status, conclusion.as_deref()),
                    is_required,
                    job: details_url.as_deref().and_then(job_in),
                    address: page(details_url),
                    ended_at: completed_at.as_deref().and_then(millis),
                }
            }
            Context::StatusContext {
                context,
                state,
                created_at,
                target_url,
                is_required,
            } => Self {
                name: context,
                workflow: None,
                outcome: outcome_of_status(&state),
                is_required,
                job: None,
                address: page(target_url),
                ended_at: created_at.as_deref().and_then(millis),
            },
        }
    }
}

#[derive(Default)]
pub struct Checks {
    pub checks: Vec<Check>,
    pub next: Option<String>,
}

impl From<Rollup> for Checks {
    fn from(rollup: Rollup) -> Self {
        let Contexts { page_info, nodes } = rollup.contexts;
        let next = page_info.next();
        let nodes = nodes.into_iter().flatten().flatten();
        Self {
            checks: nodes.map(Check::from).collect(),
            next,
        }
    }
}

fn remarks(reviews: Vec<Submitted>, comments: Vec<Said>) -> Vec<Remark> {
    let mut decided = HashSet::new();
    let mut remarks: Vec<Remark> = Vec::new();
    for review in reviews.into_iter().rev() {
        let comment = comment_by(review.author, review.body, review.submitted_at.as_deref());
        let is_opinion = matches!(
            review.state.as_str(),
            "APPROVED" | "CHANGES_REQUESTED" | "DISMISSED"
        );
        let is_latest = is_opinion && decided.insert(comment.author.clone());
        let wants_changes = is_latest && review.state == "CHANGES_REQUESTED";
        let is_shown = !review.is_minimized && review.state != "PENDING";
        if wants_changes || (is_shown && !comment.text.trim().is_empty()) {
            remarks.push(Remark {
                id: review.id,
                wants_changes,
                comment,
            });
        }
    }
    let comments = comments.into_iter().filter(|said| !said.is_minimized);
    remarks.extend(comments.filter_map(|mut said| {
        Some(Remark {
            id: said.id.take()?,
            wants_changes: false,
            comment: said.into(),
        })
    }));
    remarks.sort_by_key(|remark| remark.comment.at);
    remarks
}

fn allowed_methods(found: &ToMerge) -> Vec<Method> {
    let is_allowed = |method: &Method| match method {
        Method::Merge => found.merge_commit_allowed,
        Method::Squash => found.squash_merge_allowed,
        Method::Rebase => found.rebase_merge_allowed,
        Method::FastForward => false,
    };
    let usual = found.viewer_default_merge_method.as_deref();
    let mut methods: Vec<Method> = Method::ALL.into_iter().filter(is_allowed).collect();
    methods.sort_by_key(|method| Some(on_github(*method)) != usual);
    methods
}

fn on_github(method: Method) -> &'static str {
    match method {
        Method::Merge | Method::FastForward => "MERGE",
        Method::Squash => "SQUASH",
        Method::Rebase => "REBASE",
    }
}

fn understood(
    repository: &Repository,
    is_allowed: bool,
    methods: Vec<Method>,
    pull: Pull,
) -> (PullRequest, Option<String>) {
    let gate = match (pull.mergeable.as_str(), pull.merge_state_status.as_str()) {
        ("CONFLICTING", _) | (_, "DIRTY") => Gate::Conflicts,
        ("UNKNOWN", _) => Gate::Unknown,
        (_, "CLEAN" | "HAS_HOOKS" | "UNSTABLE") => Gate::Clear,
        (_, "BEHIND") => Gate::Behind,
        (_, "BLOCKED" | "DRAFT") => Gate::Blocked,
        _ => Gate::Unknown,
    };
    let review = match pull.review_decision.as_deref() {
        Some("APPROVED") => Review::Approved,
        Some("CHANGES_REQUESTED") => Review::ChangesRequested,
        Some("REVIEW_REQUIRED") => Review::Waiting,
        _ => Review::NotNeeded,
    };
    let state = match pull.state.as_str() {
        "MERGED" => State::Merged,
        "CLOSED" => State::Closed,
        _ => State::Open,
    };
    let Checks { checks, next } = pull
        .status_check_rollup
        .map(Checks::from)
        .unwrap_or_default();
    let mut suites = all(pull.latest).flat_map(|on| all(on.commit.check_suites));
    let needs_approval = suites.any(|suite| {
        suite.conclusion.as_deref() == Some("ACTION_REQUIRED") && suite.workflow_run.is_some()
    });
    let threads = all(pull.review_threads)
        .filter(|thread| !thread.is_resolved)
        .map(|thread| ReviewThread {
            id: thread.id,
            path: thread.path,
            line: thread.line,
            is_outdated: thread.is_outdated,
            can_reply: thread.viewer_can_reply,
            can_resolve: thread.viewer_can_resolve,
            comments: thread.comments.all().map(Comment::from).collect(),
        });
    let merging = Merging {
        is_allowed,
        methods,
        has_queue: pull.is_merge_queue_enabled,
        can_wait: pull.viewer_can_enable_auto_merge || pull.is_merge_queue_enabled,
        is_waiting: pull.auto_merge_request.is_some(),
        can_update_branch: pull.viewer_can_update_branch,
        can_mark_ready: pull.viewer_can_update,
    };
    let head = pull.head_repository.as_ref();
    let from = head.and_then(|head| head.on(repository.host()));
    let is_theirs = head.is_some_and(|head| may_write(head.viewer_permission.as_deref()));
    let is_let_in = from.is_some() && is_allowed && pull.maintainer_can_modify;
    let request = PullRequest {
        id: pull.id,
        repository: repository.clone(),
        number: pull.number,
        title: pull.title,
        author: named(pull.author),
        text: pull.body,
        state,
        is_draft: pull.is_draft,
        is_queued: pull.is_in_merge_queue.unwrap_or(false),
        branch: pull.head_ref_name,
        from,
        can_push: is_theirs || is_let_in,
        base: pull.base_ref_name,
        commit: pull.head_ref_oid,
        gate,
        merging,
        review,
        checks,
        needs_approval,
        threads: threads.collect(),
        remarks: remarks(all(pull.reviews).collect(), all(pull.comments).collect()),
        commits: all(pull.commits)
            .map(|on| Commit {
                id: on.commit.oid,
                headline: on.commit.message_headline,
            })
            .collect(),
    };
    (request, next)
}

fn data<T: DeserializeOwned>(text: &[u8]) -> Result<(T, Option<Budget>), Trouble> {
    let answer: Answer<Data<T>> = serde_json::from_slice(text)
        .map_err(|error| Trouble::Failed(format!("{NOT_UNDERSTOOD} {error}")))?;
    let mut complaints = answer.errors.into_iter().map(|error| error.message);
    let complaint = complaints.next().or(answer.message);
    let refused = Trouble::Failed(complaint.unwrap_or_else(|| NOT_UNDERSTOOD.to_owned()));
    let Some(data) = answer.data else {
        return Err(refused);
    };
    let budget = data.rate_limit.and_then(|rate| {
        Some(Budget {
            limit: rate.limit,
            remaining: rate.remaining,
            resets_at: millis(&rate.reset_at)?,
        })
    });
    Ok((data.repository.ok_or(refused)?, budget))
}

fn missing() -> Trouble {
    Trouble::Failed("The pull request was not found on GitHub.".to_owned())
}

pub fn found(repository: &Repository, text: &[u8]) -> Result<Vec<Found>, Trouble> {
    let (found, _) = data::<ByBranch>(text)?;
    let found = found.pull_requests.all().map(|pull| Found {
        number: pull.number,
        head: pull
            .head_repository
            .and_then(|head| head.on(repository.host())),
    });
    Ok(found.collect())
}

pub fn read(repository: &Repository, text: &[u8]) -> Result<(Read, Option<String>), Trouble> {
    let (mut found, budget) = data::<ToMerge>(text)?;
    let pull = found.pull_request.take().ok_or_else(missing)?;
    let permission = found.viewer_permission.as_deref();
    let is_allowed = may_write(permission);
    let methods = allowed_methods(&found);
    let (request, next) = understood(repository, is_allowed, methods, pull);
    Ok((Read { request, budget }, next))
}

pub fn more_checks(text: &[u8]) -> Result<Checks, Trouble> {
    let (found, _) = data::<ByNumber<OnlyChecks>>(text)?;
    Ok(found
        .pull_request
        .ok_or_else(missing)?
        .status_check_rollup
        .map(Checks::from)
        .unwrap_or_default())
}

pub fn asking(request: &PullRequest, change: &PullChange) -> (&'static str, Value) {
    let merge = |method: &Method, commit: &str| {
        json!({
            "pullRequestId": request.id,
            "expectedHeadOid": commit,
            "mergeMethod": on_github(*method),
        })
    };
    let only_the_request = json!({ "pullRequestId": request.id });
    match change {
        PullChange::Merge { method, commit } if !request.merging.has_queue => {
            (include_str!("merge.graphql"), merge(method, commit))
        }
        PullChange::Merge { method, commit } | PullChange::MergeWhenReady { method, commit } => (
            include_str!("merge_when_ready.graphql"),
            merge(method, commit),
        ),
        PullChange::StopWaiting if request.is_queued => (
            include_str!("leave_queue.graphql"),
            json!({ "id": request.id }),
        ),
        PullChange::StopWaiting => (include_str!("stop_waiting.graphql"), only_the_request),
        PullChange::MarkAsReady => (include_str!("mark_ready.graphql"), only_the_request),
        PullChange::UpdateBranch { commit } => (
            include_str!("update_branch.graphql"),
            json!({ "pullRequestId": request.id, "expectedHeadOid": commit }),
        ),
        PullChange::Reply { thread, text } => (
            include_str!("reply.graphql"),
            json!({ "pullRequestReviewThreadId": thread, "body": text.trim() }),
        ),
        PullChange::Resolve { thread } => (
            include_str!("resolve.graphql"),
            json!({ "threadId": thread }),
        ),
    }
}

pub fn wanted(new: &NewRequest, from: &Repository) -> Value {
    let mut wanted = json!({
        "title": new.title.trim(),
        "body": new.text.trim(),
        "head": new.branch,
        "base": new.base,
        "draft": new.is_draft,
    });
    if !from.is_same(&new.repository) {
        wanted["head"] = json!(format!("{}:{}", from.owner(), new.branch));
        wanted["head_repo"] = json!(from.name());
    }
    wanted
}

pub fn created(text: &[u8]) -> Result<u64, Trouble> {
    let answer: Value = serde_json::from_slice(text)
        .map_err(|error| Trouble::Failed(format!("{NOT_UNDERSTOOD} {error}")))?;
    if let Some(number) = answer["number"].as_u64() {
        return Ok(number);
    }
    let reasons = answer["errors"].as_array().into_iter().flatten();
    let reasons = reasons.filter_map(|reason| {
        let words = reason.as_str().or(reason["message"].as_str());
        words.map(str::to_owned).or_else(|| {
            let field = reason["field"].as_str()?;
            Some(format!("{field} is {}", reason["code"].as_str()?))
        })
    });
    let reasons: Vec<String> = reasons.collect();
    let said = match reasons.is_empty() {
        true => answer["message"].as_str().unwrap_or(NOT_UNDERSTOOD).into(),
        false => reasons.join(" "),
    };
    Err(Trouble::Failed(said))
}

pub fn may_push(text: &[u8]) -> Result<bool, Trouble> {
    let answer: Value = serde_json::from_slice(text)
        .map_err(|error| Trouble::Failed(format!("{NOT_UNDERSTOOD} {error}")))?;
    Ok(matches!(
        answer["permission"].as_str(),
        Some("admin" | "maintain" | "write")
    ))
}

pub fn changed(text: &[u8]) -> Result<(), Trouble> {
    let answer: Answer<Value> = serde_json::from_slice(text)
        .map_err(|error| Trouble::Failed(format!("{NOT_UNDERSTOOD} {error}")))?;
    let mut complaints = answer.errors.into_iter().map(|error| error.message);
    match (complaints.next().or(answer.message), answer.data) {
        (Some(complaint), _) => Err(Trouble::Failed(complaint)),
        (None, Some(_)) => Ok(()),
        (None, None) => Err(Trouble::Failed(NOT_UNDERSTOOD.to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FakeForge;

    #[test]
    fn a_new_request_names_its_branch_and_the_fork_it_comes_from() {
        let into = Repository::new("github.com", "acme", "app").unwrap();
        let fork = Repository::new("github.com", "sam", "app").unwrap();
        let new = NewRequest {
            repository: into.clone(),
            branch: "polar/cache".into(),
            base: "main".into(),
            title: " Add a cache ".into(),
            text: "It was slow.\n".into(),
            is_draft: true,
            commit: None,
        };
        let mut expected = json!({
            "title": "Add a cache",
            "body": "It was slow.",
            "head": "polar/cache",
            "base": "main",
            "draft": true,
        });
        assert_eq!(wanted(&new, &into), expected);
        expected["head"] = json!("sam:polar/cache");
        expected["head_repo"] = json!("app");
        assert_eq!(wanted(&new, &fork), expected);
    }

    #[test]
    fn a_refusal_to_open_one_says_why() {
        let refused = |answer: Value| created(answer.to_string().as_bytes()).unwrap_err();
        let failed = |text: &str| Trouble::Failed(text.to_owned());
        let exists = "A pull request already exists for acme:polar/cache.";
        let answer = json!({
            "message": "Validation Failed",
            "errors": [{ "resource": "PullRequest", "code": "custom", "message": exists }],
        });
        assert_eq!(refused(answer), failed(exists));
        let answer = json!({
            "message": "Validation Failed",
            "errors": [{ "resource": "PullRequest", "field": "base", "code": "invalid" }],
        });
        assert_eq!(refused(answer), failed("base is invalid"));
        assert_eq!(
            refused(json!({ "message": "Not Found" })),
            failed("Not Found")
        );
        assert_eq!(created(b"{\"number\": 43}"), Ok(43));
    }

    #[test]
    fn a_change_names_the_request_and_the_commit_it_is_meant_for() {
        let mut request = FakeForge::request();
        let commit = request.commit.clone();
        let asked = |request: &PullRequest, change: PullChange| {
            let (mutation, input) = asking(request, &change);
            let name = mutation.split(['(', ' ']).nth(1).unwrap().to_owned();
            (name, input)
        };
        let merge = PullChange::Merge {
            method: Method::Squash,
            commit: commit.clone(),
        };
        let input = json!({
            "pullRequestId": "PR_42",
            "expectedHeadOid": commit,
            "mergeMethod": "SQUASH",
        });
        let direct = ("Merge".to_owned(), input.clone());
        assert_eq!(asked(&request, merge.clone()), direct);
        let when_ready = PullChange::MergeWhenReady {
            method: Method::Squash,
            commit: commit.clone(),
        };
        let waiting = ("MergeWhenReady".to_owned(), input);
        assert_eq!(asked(&request, when_ready), waiting);
        request.merging.has_queue = true;
        assert_eq!(asked(&request, merge), waiting);

        let only_the_request = json!({ "pullRequestId": "PR_42" });
        let stop = asked(&request, PullChange::StopWaiting);
        assert_eq!(stop, ("StopWaiting".to_owned(), only_the_request.clone()));
        request.is_queued = true;
        let leave = asked(&request, PullChange::StopWaiting);
        assert_eq!(leave, ("LeaveQueue".to_owned(), json!({ "id": "PR_42" })));
        let ready = asked(&request, PullChange::MarkAsReady);
        assert_eq!(ready, ("MarkReady".to_owned(), only_the_request));
        let update = PullChange::UpdateBranch {
            commit: commit.clone(),
        };
        let input = json!({ "pullRequestId": "PR_42", "expectedHeadOid": commit });
        assert_eq!(asked(&request, update), ("UpdateBranch".to_owned(), input));
        let reply = PullChange::Reply {
            thread: "T1".into(),
            text: "It is faster.\n".into(),
        };
        let input = json!({ "pullRequestReviewThreadId": "T1", "body": "It is faster." });
        assert_eq!(asked(&request, reply), ("Reply".to_owned(), input));
        let resolve = PullChange::Resolve {
            thread: "T1".into(),
        };
        let input = json!({ "threadId": "T1" });
        assert_eq!(asked(&request, resolve), ("Resolve".to_owned(), input));
    }
}
