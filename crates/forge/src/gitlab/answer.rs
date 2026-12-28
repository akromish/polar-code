use polar_core::pulls::{
    Check, Comment, Commit, Gate, Merging, Method, NewRequest, Outcome, PullChange, Remark, Review,
    ReviewThread, State, Trouble,
};
use polar_core::{PullRequest, Repository};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::Found;
use crate::answer::{Checks, Nodes, PageInfo, all, millis};

pub const FIND: &str = include_str!("find.graphql");
pub const READ: &str = concat!(
    include_str!("read.graphql"),
    include_str!("one_job.graphql")
);
pub const JOBS: &str = concat!(
    include_str!("jobs.graphql"),
    include_str!("one_job.graphql")
);
pub const MERGED: &str = include_str!("merged.graphql");
pub const MEMBERS: &str = include_str!("members.graphql");

const NOT_UNDERSTOOD: &str = "GitLab's answer was not understood.";
const MAY_PUSH: u64 = 30;
const TRAIN: &str = "merge_train";
const TRAIN_WHEN_CHECKS_PASS: &str = "add_to_merge_train_when_checks_pass";

#[derive(Deserialize)]
struct Answer<T> {
    data: Option<T>,
    #[serde(default)]
    errors: Vec<Complaint>,
}

#[derive(Deserialize)]
struct Complaint {
    message: String,
}

#[derive(Deserialize)]
struct Data<T> {
    project: Option<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Project {
    full_path: String,
}

impl Project {
    fn on(&self, host: &str) -> Option<Repository> {
        let (owner, name) = self.full_path.rsplit_once('/')?;
        Repository::new(host, owner, name)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ByBranch {
    merge_requests: Nodes<OnBranch>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OnBranch {
    iid: String,
    source_project: Option<Project>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ByNumber<T> {
    merge_request: Option<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ToMerge {
    merge_requests_ff_only_enabled: Option<bool>,
    merge_request: Option<Request>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    id: String,
    iid: String,
    title: String,
    description: Option<String>,
    state: String,
    draft: bool,
    auto_merge_enabled: bool,
    auto_merge_strategy: Option<String>,
    available_auto_merge_strategies: Option<Vec<String>>,
    squash_on_merge: bool,
    squash_read_only: bool,
    author: Option<Person>,
    source_branch: String,
    source_project: Option<Project>,
    target_branch: String,
    diff_head_sha: Option<String>,
    conflicts: bool,
    detailed_merge_status: Option<String>,
    merge_ongoing: bool,
    user_permissions: Permissions,
    approved_by: Option<Nodes<Person>>,
    commits: Option<Nodes<OneCommit>>,
    head_pipeline: Option<Pipeline>,
    notes: Option<Nodes<Note>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Permissions {
    can_merge: bool,
    create_note: bool,
    push_to_source_branch: bool,
    update_merge_request: bool,
}

#[derive(Deserialize)]
struct Person {
    username: String,
}

#[derive(Deserialize)]
struct OneCommit {
    sha: String,
    title: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OnlyJobs {
    head_pipeline: Option<Pipeline>,
}

#[derive(Deserialize)]
struct Pipeline {
    jobs: Option<Jobs>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Jobs {
    page_info: PageInfo,
    nodes: Option<Vec<Option<Job>>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Job {
    id: Option<String>,
    name: Option<String>,
    kind: String,
    status: Option<String>,
    allow_failure: bool,
    finished_at: Option<String>,
    web_path: Option<String>,
    stage: Option<Stage>,
}

#[derive(Deserialize)]
struct Stage {
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Note {
    id: String,
    body: String,
    system: bool,
    created_at: Option<String>,
    resolvable: bool,
    resolved: bool,
    author: Option<Person>,
    discussion: Option<Discussion>,
    position: Option<Position>,
    user_permissions: NotePermissions,
}

#[derive(Deserialize)]
struct Discussion {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Position {
    new_path: Option<String>,
    old_path: Option<String>,
    new_line: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NotePermissions {
    resolve_note: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OnlyMerge {
    state: String,
    merge_ongoing: bool,
    merge_error: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Members {
    project_members: Option<Nodes<Member>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Member {
    access_level: Option<Access>,
    user: Option<Person>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Access {
    integer_value: Option<u64>,
}

pub struct Read {
    pub request: PullRequest,
    pub next: Option<String>,
    pub is_unchecked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Merge {
    Ongoing,
    Over,
    Failed(String),
}

pub fn missing() -> Trouble {
    Trouble::Failed("The merge request was not found on GitLab.".to_owned())
}

fn not_understood(error: impl std::fmt::Display) -> Trouble {
    Trouble::Failed(format!("{NOT_UNDERSTOOD} {error}"))
}

fn parsed<T: DeserializeOwned>(text: &[u8]) -> Result<T, Trouble> {
    serde_json::from_slice(text).map_err(not_understood)
}

fn data<T: DeserializeOwned>(text: &[u8]) -> Result<T, Trouble> {
    let answer: Value = parsed(text)?;
    let complained = refusal(&answer);
    let answer: Answer<T> = serde_json::from_value(answer).map_err(not_understood)?;
    let mut complaints = answer.errors.into_iter().map(|error| error.message);
    match (complaints.next(), answer.data) {
        (Some(complaint), _) => Err(Trouble::Failed(complaint)),
        (None, Some(data)) => Ok(data),
        (None, None) => Err(Trouble::Failed(complained)),
    }
}

fn project<T: DeserializeOwned>(text: &[u8]) -> Result<Option<T>, Trouble> {
    Ok(data::<Data<T>>(text)?.project)
}

fn named(person: Option<Person>) -> String {
    person.map_or_else(|| "ghost".to_owned(), |person| person.username)
}

fn outcome(status: &str) -> Outcome {
    match status {
        "SUCCESS" => Outcome::Passed,
        "FAILED" => Outcome::Failed,
        "CANCELED" | "CANCELING" => Outcome::Cancelled,
        "SKIPPED" | "MANUAL" => Outcome::Skipped,
        _ => Outcome::Running,
    }
}

impl Job {
    fn number(&self) -> Option<u64> {
        let id = self.id.as_deref().filter(|_| self.kind == "BUILD")?;
        id.strip_prefix("gid://gitlab/Ci::Build/")?.parse().ok()
    }

    fn check(self, host: &str) -> Check {
        let page = self.web_path.as_deref();
        let page = page.filter(|path| path.starts_with('/') && !path.starts_with("//"));
        Check {
            job: self.number(),
            address: page.map(|path| format!("https://{host}{path}")),
            workflow: self.stage.and_then(|stage| stage.name),
            outcome: outcome(self.status.as_deref().unwrap_or_default()),
            is_required: !self.allow_failure,
            ended_at: self.finished_at.as_deref().and_then(millis),
            name: self.name.unwrap_or_default(),
        }
    }
}

fn checks(host: &str, pipeline: Option<Pipeline>) -> Checks {
    let Some(jobs) = pipeline.and_then(|pipeline| pipeline.jobs) else {
        return Checks::default();
    };
    let nodes = jobs.nodes.into_iter().flatten().flatten();
    Checks {
        checks: nodes.map(|job| job.check(host)).collect(),
        next: jobs.page_info.next(),
    }
}

fn comments(notes: Vec<Note>, can_reply: bool) -> (Vec<ReviewThread>, Vec<Remark>) {
    let mut threads: Vec<(ReviewThread, bool)> = Vec::new();
    let mut remarks = Vec::new();
    for note in notes.into_iter().filter(|note| !note.system) {
        let comment = Comment {
            author: named(note.author),
            text: note.body,
            at: note.created_at.as_deref().and_then(millis),
            is_by_an_app: false,
        };
        let Some(discussion) = note.discussion.filter(|_| note.resolvable) else {
            remarks.push(Remark {
                id: note.id,
                wants_changes: false,
                comment,
            });
            continue;
        };
        let known = threads
            .iter_mut()
            .find(|(thread, _)| thread.id == discussion.id);
        if let Some((thread, is_open)) = known {
            thread.comments.push(comment);
            *is_open |= !note.resolved;
            continue;
        }
        let place = note.position.as_ref();
        let path = place.and_then(|place| place.new_path.clone().or(place.old_path.clone()));
        let thread = ReviewThread {
            id: discussion.id,
            path: path.unwrap_or_default(),
            line: place.and_then(|place| place.new_line),
            is_outdated: false,
            can_reply,
            can_resolve: note.user_permissions.resolve_note,
            comments: vec![comment],
        };
        threads.push((thread, !note.resolved));
    }
    let open = threads.into_iter().filter(|(_, is_open)| *is_open);
    (open.map(|(thread, _)| thread).collect(), remarks)
}

fn methods(request: &Request, is_fast_forward: bool) -> Vec<Method> {
    let usual = match is_fast_forward {
        true => Method::FastForward,
        false => Method::Merge,
    };
    match (request.squash_read_only, request.squash_on_merge) {
        (true, true) => vec![Method::Squash],
        (true, false) => vec![usual],
        (false, true) => vec![Method::Squash, usual],
        (false, false) => vec![usual, Method::Squash],
    }
}

fn gate(request: &Request) -> Gate {
    let status = request.detailed_merge_status.as_deref();
    match status.unwrap_or_default() {
        _ if request.merge_ongoing => Gate::Unknown,
        _ if request.conflicts => Gate::Conflicts,
        "MERGEABLE" => Gate::Clear,
        "CONFLICT" => Gate::Conflicts,
        "NEED_REBASE" => Gate::Behind,
        "" | "UNCHECKED" | "CHECKING" | "PREPARING" | "APPROVALS_SYNCING" => Gate::Unknown,
        _ => Gate::Blocked,
    }
}

fn understood(repository: &Repository, is_fast_forward: bool, request: Request) -> Option<Read> {
    let host = repository.host();
    let methods = methods(&request, is_fast_forward);
    let gate = gate(&request);
    let status = request.detailed_merge_status.as_deref();
    let state = match request.state.as_str() {
        "merged" => State::Merged,
        "closed" => State::Closed,
        _ => State::Open,
    };
    let is_unchecked = state == State::Open && status == Some("UNCHECKED");
    let review = match status {
        Some("REQUESTED_CHANGES") => Review::ChangesRequested,
        Some("NOT_APPROVED") => Review::Waiting,
        _ if all(request.approved_by).next().is_some() => Review::Approved,
        _ => Review::NotNeeded,
    };
    let strategies = request.available_auto_merge_strategies.unwrap_or_default();
    let is_on_a_train = |strategy: &String| {
        let strategy = strategy.to_lowercase();
        strategy == TRAIN || strategy == TRAIN_WHEN_CHECKS_PASS
    };
    let strategy = request.auto_merge_strategy.unwrap_or_default();
    let is_queued = request.auto_merge_enabled && strategy.eq_ignore_ascii_case(TRAIN);
    let may = request.user_permissions;
    let Checks { checks, next } = checks(host, request.head_pipeline);
    let (threads, remarks) = comments(all(request.notes).collect(), may.create_note);
    let mut commits: Vec<Commit> = all(request.commits)
        .map(|commit| Commit {
            id: commit.sha,
            headline: commit.title.unwrap_or_default(),
        })
        .collect();
    commits.reverse();
    let from = request.source_project.as_ref();
    let request = PullRequest {
        id: request.id,
        repository: repository.clone(),
        number: request.iid.parse().ok()?,
        title: request.title,
        author: named(request.author),
        text: request.description.unwrap_or_default(),
        state,
        is_draft: request.draft,
        is_queued,
        branch: request.source_branch,
        from: from
            .and_then(|from| from.on(host))
            .map(|from| from.on(repository.site())),
        can_push: may.push_to_source_branch,
        base: request.target_branch,
        commit: request.diff_head_sha.unwrap_or_default(),
        gate,
        merging: Merging {
            is_allowed: may.can_merge,
            methods,
            has_queue: strategies.iter().any(is_on_a_train),
            can_wait: may.can_merge && !strategies.is_empty(),
            is_waiting: request.auto_merge_enabled && !is_queued,
            can_update_branch: false,
            can_mark_ready: may.update_merge_request,
        },
        review,
        checks,
        needs_approval: false,
        threads,
        remarks,
        commits,
    };
    Some(Read {
        request,
        next,
        is_unchecked,
    })
}

pub fn found(host: &str, text: &[u8]) -> Result<Option<Vec<Found>>, Trouble> {
    let Some(found) = project::<ByBranch>(text)? else {
        return Ok(None);
    };
    let found = found.merge_requests.all().filter_map(|request| {
        Some(Found {
            number: request.iid.parse().ok()?,
            head: request.source_project.and_then(|from| from.on(host)),
        })
    });
    Ok(Some(found.collect()))
}

pub fn read(repository: &Repository, text: &[u8]) -> Result<Option<Read>, Trouble> {
    let Some(found) = project::<ToMerge>(text)? else {
        return Ok(None);
    };
    let is_fast_forward = found.merge_requests_ff_only_enabled.unwrap_or(false);
    let request = found.merge_request;
    Ok(request.and_then(|request| understood(repository, is_fast_forward, request)))
}

pub fn more_jobs(host: &str, text: &[u8]) -> Result<Checks, Trouble> {
    let found = project::<ByNumber<OnlyJobs>>(text)?;
    let request = found.and_then(|found| found.merge_request);
    let request = request.ok_or_else(missing)?;
    Ok(checks(host, request.head_pipeline))
}

pub fn merge(text: &[u8]) -> Result<Merge, Trouble> {
    let found = project::<ByNumber<OnlyMerge>>(text)?;
    let request = found.and_then(|found| found.merge_request);
    let request = request.ok_or_else(missing)?;
    let error = request.merge_error.filter(|error| !error.trim().is_empty());
    Ok(match (request.state.as_str(), error) {
        ("merged", _) => Merge::Over,
        _ if request.merge_ongoing => Merge::Ongoing,
        (_, Some(error)) => Merge::Failed(error),
        (_, None) => Merge::Over,
    })
}

pub fn may_push(login: &str, text: &[u8]) -> Result<Option<bool>, Trouble> {
    let found = project::<Members>(text)?;
    Ok(found.map(|found| {
        all(found.project_members).any(|member| {
            let user = member.user.as_ref();
            let is_it = user.is_some_and(|user| user.username.eq_ignore_ascii_case(login));
            let level = member.access_level.and_then(|level| level.integer_value);
            is_it && level.is_some_and(|level| level >= MAY_PUSH)
        })
    }))
}

fn without_commands(text: &str) -> String {
    let is_letter = |letter: char| letter.is_ascii_alphanumeric() || letter == '_';
    let lines = text.trim().lines().map(|line| {
        let command = line.trim_start();
        let is_command = command.strip_prefix('/').is_some_and(|rest| {
            let word = rest.trim_start_matches(is_letter);
            word.len() < rest.len() && !word.starts_with(['/', '.', '-'])
        });
        match is_command {
            true => format!("{}\\{command}", &line[..line.len() - command.len()]),
            false => line.to_owned(),
        }
    });
    lines.collect::<Vec<_>>().join("\n")
}

pub fn asking(request: &PullRequest, change: &PullChange) -> Option<(&'static str, Value)> {
    let about = json!({
        "projectPath": request.repository.path(),
        "iid": request.number.to_string(),
    });
    let merge = |method: &Method, commit: &str, strategy: Option<&str>| {
        let mut input = about.clone();
        input["sha"] = json!(commit);
        input["squash"] = json!(*method == Method::Squash);
        if let Some(strategy) = strategy {
            input["strategy"] = json!(strategy);
        }
        (include_str!("merge.graphql"), input)
    };
    let on_the_train = match request.gate {
        Gate::Clear => "MERGE_TRAIN",
        _ => "ADD_TO_MERGE_TRAIN_WHEN_CHECKS_PASS",
    };
    let has_queue = request.merging.has_queue;
    Some(match change {
        PullChange::Merge { method, commit } => {
            merge(method, commit, has_queue.then_some(on_the_train))
        }
        PullChange::MergeWhenReady { method, commit } => {
            let alone = "MERGE_WHEN_CHECKS_PASS";
            let strategy = if has_queue { on_the_train } else { alone };
            merge(method, commit, Some(strategy))
        }
        PullChange::Reply { thread, text } => (
            include_str!("reply.graphql"),
            json!({
                "noteableId": request.id,
                "discussionId": thread,
                "body": without_commands(text),
            }),
        ),
        PullChange::Resolve { thread } => (
            include_str!("resolve.graphql"),
            json!({ "id": thread, "resolve": true }),
        ),
        PullChange::MarkAsReady => {
            let mut input = about.clone();
            input["draft"] = json!(false);
            (include_str!("mark_ready.graphql"), input)
        }
        PullChange::StopWaiting | PullChange::UpdateBranch { .. } => return None,
    })
}

pub fn changed(text: &[u8]) -> Result<(), Trouble> {
    let answer: Value = data(text)?;
    if answer["changed"].is_null() {
        return Err(Trouble::Failed(NOT_UNDERSTOOD.to_owned()));
    }
    let refused = answer["changed"]["errors"].as_array();
    let refused = refused.into_iter().flatten().filter_map(Value::as_str);
    match refused.collect::<Vec<_>>().join(" ") {
        said if said.is_empty() => Ok(()),
        said => Err(Trouble::Failed(said)),
    }
}

pub fn stopped(text: &[u8]) -> Result<(), Trouble> {
    let answer: Value = parsed(text)?;
    match answer["status"].as_str() {
        Some("error") => Err(Trouble::Failed(refusal(&answer))),
        _ => Ok(()),
    }
}

pub fn project_id(text: &[u8]) -> Result<u64, Trouble> {
    let answer: Value = parsed(text)?;
    let id = answer["id"].as_u64();
    id.ok_or_else(|| Trouble::Failed(refusal(&answer)))
}

pub fn wanted(new: &NewRequest, target: Option<u64>) -> Value {
    let title = new.title.trim();
    let mut wanted = json!({
        "title": match new.is_draft {
            true => format!("Draft: {title}"),
            false => title.to_owned(),
        },
        "description": without_commands(&new.text),
        "source_branch": new.branch,
        "target_branch": new.base,
    });
    if let Some(target) = target {
        wanted["target_project_id"] = json!(target);
    }
    wanted
}

fn words(value: &Value) -> Vec<String> {
    match value {
        Value::String(text) => vec![text.clone()],
        Value::Array(all) => all.iter().flat_map(words).collect(),
        Value::Object(fields) => {
            let of_field = |(field, value): (&String, &Value)| {
                let said = words(value).into_iter();
                said.map(|said| format!("{field} {said}"))
                    .collect::<Vec<_>>()
            };
            fields.iter().flat_map(of_field).collect()
        }
        _ => Vec::new(),
    }
}

fn refusal(answer: &Value) -> String {
    let said = [&answer["message"], &answer["error"]].into_iter();
    let said = said.map(words).find(|said| !said.is_empty());
    said.map_or_else(|| NOT_UNDERSTOOD.to_owned(), |said| said.join(" "))
}

pub fn created(text: &[u8]) -> Result<u64, Trouble> {
    let answer: Value = parsed(text)?;
    let number = answer["iid"].as_u64();
    number.ok_or_else(|| Trouble::Failed(refusal(&answer)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FakeForge;

    fn input(request: &PullRequest, change: &PullChange) -> Value {
        asking(request, change).unwrap().1
    }

    #[test]
    fn a_merge_waits_or_boards_the_train_as_the_project_does_it() {
        let mut request = FakeForge::merge_request();
        let commit = request.commit.clone();
        let now = PullChange::Merge {
            method: Method::Merge,
            commit: commit.clone(),
        };
        let later = PullChange::MergeWhenReady {
            method: Method::Squash,
            commit: commit.clone(),
        };
        let mut expected = json!({
            "projectPath": "acme/web/shop",
            "iid": "42",
            "sha": commit,
            "squash": false,
        });
        assert_eq!(input(&request, &now), expected);
        expected["squash"] = json!(true);
        expected["strategy"] = json!("MERGE_WHEN_CHECKS_PASS");
        assert_eq!(input(&request, &later), expected);

        request.merging.has_queue = true;
        assert_eq!(input(&request, &now)["strategy"], "MERGE_TRAIN");
        request.gate = Gate::Blocked;
        let strategy = "ADD_TO_MERGE_TRAIN_WHEN_CHECKS_PASS";
        assert_eq!(input(&request, &later)["strategy"], strategy);
    }

    #[test]
    fn what_is_written_never_works_as_a_command() {
        let text = "/merge\nSee /usr/bin/env and\n/usr/bin/env\n  /approve now\n/ alone";
        let safe = "\\/merge\nSee /usr/bin/env and\n/usr/bin/env\n  \\/approve now\n/ alone";
        assert_eq!(without_commands(text), safe);
        let reply = PullChange::Reply {
            thread: "gid://gitlab/Discussion/a".into(),
            text: " /close ".into(),
        };
        let input = input(&FakeForge::merge_request(), &reply);
        assert_eq!(input["body"], "\\/close");
    }

    #[test]
    fn a_new_request_names_its_branch_and_the_project_it_goes_to() {
        let new = NewRequest {
            repository: FakeForge::merge_request().repository,
            branch: "polar/cache".into(),
            base: "main".into(),
            title: " Add a cache ".into(),
            text: "It was slow.\n/assign @kim\n".into(),
            is_draft: true,
            commit: None,
        };
        let mut expected = json!({
            "title": "Draft: Add a cache",
            "description": "It was slow.\n\\/assign @kim",
            "source_branch": "polar/cache",
            "target_branch": "main",
        });
        assert_eq!(wanted(&new, None), expected);
        expected["target_project_id"] = json!(7);
        assert_eq!(wanted(&new, Some(7)), expected);
    }

    #[test]
    fn a_refusal_is_quoted_in_whichever_form_it_comes() {
        let said = |text: &str| created(text.as_bytes()).unwrap_err().to_string();
        assert_eq!(said(r#"{"message":["Taken: !5"]}"#), "Taken: !5");
        assert_eq!(
            said(r#"{"message":{"title":["can't be blank"]}}"#),
            "title can't be blank"
        );
        let missing = r#"{"error":"target_branch is missing"}"#;
        assert_eq!(said(missing), "target_branch is missing");
        assert_eq!(said("{}"), NOT_UNDERSTOOD);
    }
}
