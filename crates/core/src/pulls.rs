use std::fmt;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::event::{Item, ItemKind, ToolStatus};

mod checkout;
mod following;
mod merging;
mod opening;
mod publish;
mod request;
mod start;

pub use checkout::Checkout;
pub(crate) use checkout::request_branch_setting;
pub use following::{Follow, Following, MOST_NEWS_IN_A_ROW, News, Paused, WHAT_FOLLOWING_DOES};
pub use merging::{Merging, Method, Proposal, PullChange};
pub use opening::{
    Attempt, Blocked, Failure, FileToCommit, Material, NewCommit, NewRequest, Opening, Said, Stage,
    Words, ask_for_one, prompt_for,
};
pub use request::{FailedCheck, end_of_log, news_message, quoted, request_for, written};
pub use start::{PullStart, mentioned};

const OPENS_A_PULL_REQUEST: &str = "gh pr create";
const LONGEST_NAME: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Repository {
    host: String,
    owner: String,
    name: String,
}

fn is_plain(name: &str) -> bool {
    let allowed = |letter: char| letter.is_ascii_alphanumeric() || "-_.".contains(letter);
    !name.is_empty()
        && name.len() <= LONGEST_NAME
        && name.chars().all(allowed)
        && !name.starts_with('-')
        && !name.chars().all(|letter| letter == '.')
}

fn known_host(host: &str) -> String {
    let host = host.to_ascii_lowercase();
    match host.as_str() {
        "www.github.com" | "ssh.github.com" => "github.com".to_owned(),
        _ => host,
    }
}

impl Repository {
    pub fn new(host: &str, owner: &str, name: &str) -> Option<Self> {
        let is_named = is_plain(host) && is_plain(owner) && is_plain(name);
        is_named.then(|| Self {
            host: known_host(host),
            owner: owner.to_owned(),
            name: name.to_owned(),
        })
    }

    pub fn of_remote(url: &str) -> Option<Self> {
        let (host, path) = match url.split_once("://") {
            Some(("https" | "http" | "ssh" | "git", rest)) => {
                let (place, path) = rest.split_once('/')?;
                let place = place.rsplit('@').next()?;
                (place.split(':').next()?, path)
            }
            Some(_) => return None,
            None => {
                let (place, path) = url.split_once(':')?;
                (place.rsplit('@').next()?, path)
            }
        };
        let path = path.trim_matches('/');
        let (owner, name) = path.strip_suffix(".git").unwrap_or(path).split_once('/')?;
        Self::new(host, owner, name)
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    fn on_host(self, host: &str) -> Option<Self> {
        Self::new(host, &self.owner, &self.name)
    }

    pub fn is_same(&self, other: &Self) -> bool {
        self.host == other.host
            && self.owner.eq_ignore_ascii_case(&other.owner)
            && self.name.eq_ignore_ascii_case(&other.name)
    }

    pub fn address(&self, number: u64) -> String {
        format!("https://{self}/pull/{number}")
    }

    pub fn pull_in(address: &str) -> Option<(Self, u64)> {
        let path = address.strip_prefix("https://")?.trim_end_matches('/');
        let mut parts = path.split('/');
        let repository = Self::new(parts.next()?, parts.next()?, parts.next()?)?;
        let is_pull = parts.next() == Some("pull");
        let number = parts.next()?.parse().ok()?;
        (is_pull && parts.next().is_none()).then_some((repository, number))
    }
}

impl fmt::Display for Repository {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}/{}", self.host, self.owner, self.name)
    }
}

impl From<Repository> for String {
    fn from(repository: Repository) -> Self {
        repository.to_string()
    }
}

impl TryFrom<String> for Repository {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let mut parts = text.split('/');
        let mut next = || parts.next().unwrap_or_default();
        let found = Self::new(next(), next(), next());
        match (found, parts.next()) {
            (Some(repository), None) => Ok(repository),
            _ => Err(format!("{text:?} does not name a repository")),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    #[default]
    Open,
    Merged,
    Closed,
}

impl State {
    fn is_open(&self) -> bool {
        *self == Self::Open
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    Good,
    #[default]
    Quiet,
    Notable,
    Bad,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullLink {
    pub repository: Repository,
    pub number: u64,
    pub branch: String,
    #[serde(default, skip_serializing_if = "State::is_open")]
    pub state: State,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub says: String,
    #[serde(default)]
    pub tone: Tone,
}

impl PullLink {
    pub fn is(&self, repository: &Repository, number: u64) -> bool {
        self.number == number && self.repository.is_same(repository)
    }

    pub fn is_open(&self) -> bool {
        self.state.is_open()
    }

    pub fn label(&self) -> String {
        match self.says.is_empty() {
            true => format!("#{}", self.number),
            false => format!("#{} {}", self.number, self.says),
        }
    }
}

pub fn shown(links: &[PullLink]) -> Option<&PullLink> {
    let latest_open = links.iter().rfind(|link| link.is_open());
    latest_open.or(links.last())
}

pub fn opened_by_a_command(items: &[Item]) -> Vec<(Repository, u64)> {
    let mut found: Vec<(Repository, u64)> = Vec::new();
    for item in items {
        let ItemKind::ToolCall {
            input,
            output: Some(output),
            status: ToolStatus::Succeeded,
            ..
        } = &item.kind
        else {
            continue;
        };
        if !input.contains(OPENS_A_PULL_REQUEST) {
            continue;
        }
        let last = output.lines().map(str::trim).rfind(|line| !line.is_empty());
        let opened = last.and_then(Repository::pull_in);
        found.extend(opened.filter(|opened| !found.contains(opened)));
    }
    found
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Running,
    Passed,
    Skipped,
    Failed,
    Cancelled,
}

impl Outcome {
    pub fn is_bad(self) -> bool {
        matches!(self, Self::Failed | Self::Cancelled)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<String>,
    pub outcome: Outcome,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<u64>,
}

impl Check {
    pub fn title(&self) -> String {
        match &self.workflow {
            Some(workflow) => format!("{workflow} / {}", self.name),
            None => self.name.clone(),
        }
    }

    pub fn page(&self) -> Option<&str> {
        let address = self.address.as_deref()?;
        let is_page = address.starts_with("https://") || address.starts_with("http://");
        is_page.then_some(address)
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SortedChecks<'a> {
    pub failed: Vec<&'a Check>,
    pub running: Vec<&'a Check>,
    pub settled: Vec<&'a Check>,
}

impl SortedChecks<'_> {
    pub fn settled_says(&self) -> String {
        let count = |outcome: Outcome| {
            let is_one = |check: &&&Check| check.outcome == outcome;
            self.settled.iter().filter(is_one).count()
        };
        let (passed, skipped) = (count(Outcome::Passed), count(Outcome::Skipped));
        match (passed, skipped) {
            (passed, 0) => format!("{passed} passed"),
            (0, skipped) => format!("{skipped} skipped"),
            (passed, skipped) => format!("{passed} passed, {skipped} skipped"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub author: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_by_an_app: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewThread {
    pub id: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_outdated: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_reply: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_resolve: bool,
    pub comments: Vec<Comment>,
}

impl ReviewThread {
    pub fn place(&self) -> String {
        match self.line {
            Some(line) => format!("{}:{line}", self.path),
            None => self.path.clone(),
        }
    }

    pub fn file_in(&self, folder: &Path) -> Option<PathBuf> {
        let path = Path::new(&self.path);
        let is_inside = |part: Component<'_>| matches!(part, Component::Normal(_));
        let is_named = !self.path.is_empty();
        (is_named && path.components().all(is_inside)).then(|| folder.join(path))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remark {
    pub id: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wants_changes: bool,
    pub comment: Comment,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Commit {
    pub id: String,
    pub headline: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Review {
    #[default]
    NotNeeded,
    Waiting,
    Approved,
    ChangesRequested,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gate {
    #[default]
    Unknown,
    Clear,
    Conflicts,
    Behind,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequest {
    pub id: String,
    pub repository: Repository,
    pub number: u64,
    pub title: String,
    pub author: String,
    pub text: String,
    pub state: State,
    pub is_draft: bool,
    pub is_queued: bool,
    pub branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Repository>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_push: bool,
    pub base: String,
    pub commit: String,
    pub gate: Gate,
    pub merging: Merging,
    pub review: Review,
    pub checks: Vec<Check>,
    pub needs_approval: bool,
    pub threads: Vec<ReviewThread>,
    pub remarks: Vec<Remark>,
    pub commits: Vec<Commit>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    ResolveConflicts,
    FixChecks,
    AddressComments,
}

impl Step {
    pub fn label(self) -> &'static str {
        match self {
            Self::ResolveConflicts => "Resolve conflicts",
            Self::FixChecks => "Fix checks",
            Self::AddressComments => "Address comments",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    Ask(Step),
    Push,
    MarkAsReady,
    UpdateBranch,
    Merge,
}

impl Next {
    pub fn label(self) -> &'static str {
        match self {
            Self::Ask(step) => step.label(),
            Self::Push => "Push",
            Self::MarkAsReady => "Mark as ready",
            Self::UpdateBranch => "Update branch",
            Self::Merge => "Merge",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub says: String,
    pub tone: Tone,
    pub next: Option<Next>,
}

fn counted(count: usize, one: &str, many: &str) -> String {
    match count {
        1 => format!("1 {one}"),
        _ => format!("{count} {many}"),
    }
}

impl PullRequest {
    pub fn address(&self) -> String {
        self.repository.address(self.number)
    }

    fn checks_that_count(&self) -> impl Iterator<Item = &Check> {
        let some_are_required = self.checks.iter().any(|check| check.is_required);
        self.checks
            .iter()
            .filter(move |check| check.is_required || !some_are_required)
    }

    pub fn failed_checks(&self) -> impl Iterator<Item = &Check> {
        self.checks_that_count()
            .filter(|check| check.outcome.is_bad())
    }

    pub fn is_optional(&self, check: &Check) -> bool {
        !check.is_required && self.checks.iter().any(|check| check.is_required)
    }

    pub fn sorted_checks(&self) -> SortedChecks<'_> {
        let mut sorted = SortedChecks::default();
        for check in &self.checks {
            match check.outcome {
                Outcome::Failed | Outcome::Cancelled => sorted.failed.push(check),
                Outcome::Running => sorted.running.push(check),
                Outcome::Passed | Outcome::Skipped => sorted.settled.push(check),
            }
        }
        sorted
    }

    pub fn is_checking(&self) -> bool {
        let is_running = |check: &Check| check.outcome == Outcome::Running;
        self.state.is_open() && self.checks.iter().any(is_running)
    }

    pub fn verdict(&self, not_pushed: usize) -> Verdict {
        self.standing(not_pushed, self.threads.len())
    }

    fn standing(&self, not_pushed: usize, threads: usize) -> Verdict {
        let failed = self.failed_checks().count();
        let is_running = self
            .checks_that_count()
            .any(|check| check.outcome == Outcome::Running);
        let base = &self.base;
        let (says, tone, next) = if self.state == State::Merged {
            ("Merged".to_owned(), Tone::Good, None)
        } else if self.state == State::Closed {
            ("Closed".to_owned(), Tone::Quiet, None)
        } else if not_pushed > 0 {
            let says = counted(not_pushed, "commit not pushed", "commits not pushed");
            (says, Tone::Notable, Some(Next::Push))
        } else if self.is_queued {
            ("In the merge queue".to_owned(), Tone::Quiet, None)
        } else if self.gate == Gate::Conflicts {
            let says = format!("Conflicts with {base}");
            (says, Tone::Bad, Some(Next::Ask(Step::ResolveConflicts)))
        } else if failed > 0 {
            let says = counted(failed, "check failed", "checks failed");
            (says, Tone::Bad, Some(Next::Ask(Step::FixChecks)))
        } else if self.review == Review::ChangesRequested {
            let says = "Changes requested".to_owned();
            (says, Tone::Notable, Some(Next::Ask(Step::AddressComments)))
        } else if threads > 0 {
            let says = counted(threads, "open comment", "open comments");
            (says, Tone::Notable, Some(Next::Ask(Step::AddressComments)))
        } else if self.is_draft {
            let next = self.merging.can_mark_ready.then_some(Next::MarkAsReady);
            ("Draft".to_owned(), Tone::Quiet, next)
        } else if self.needs_approval {
            ("Checks need approval".to_owned(), Tone::Notable, None)
        } else if is_running {
            ("Checks running".to_owned(), Tone::Quiet, None)
        } else if self.review == Review::Waiting {
            ("Waiting for review".to_owned(), Tone::Quiet, None)
        } else {
            match self.gate {
                Gate::Behind => {
                    let can_update = self.merging.can_update_branch;
                    let next = can_update.then_some(Next::UpdateBranch);
                    (format!("Behind {base}"), Tone::Quiet, next)
                }
                Gate::Blocked => {
                    let says = "GitHub does not allow merging yet".to_owned();
                    (says, Tone::Quiet, None)
                }
                Gate::Unknown => ("Checking\u{2026}".to_owned(), Tone::Quiet, None),
                Gate::Clear | Gate::Conflicts => {
                    let next = self.merging.has_a_way().then_some(Next::Merge);
                    ("Ready to merge".to_owned(), Tone::Good, next)
                }
            }
        };
        let pushes = matches!(next, Some(Next::Ask(_) | Next::Push));
        Verdict {
            says,
            tone,
            next: next.filter(|_| self.can_push || !pushes),
        }
    }

    pub fn link(&self, not_pushed: usize) -> PullLink {
        let verdict = self.verdict(not_pushed);
        PullLink {
            repository: self.repository.clone(),
            number: self.number,
            branch: self.branch.clone(),
            state: self.state,
            says: verdict.says,
            tone: verdict.tone,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trouble {
    NoRepository,
    NotInstalled,
    SignedOut { host: String },
    Failed(String),
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoRepository => f.write_str("This folder has no remote on GitHub."),
            Self::NotInstalled => f.write_str("The GitHub CLI, gh, was not found."),
            Self::SignedOut { host } => write!(f, "gh is not signed in to {host}."),
            Self::Failed(problem) => f.write_str(problem),
        }
    }
}

impl std::error::Error for Trouble {}

impl Trouble {
    pub fn remedy(&self) -> Option<String> {
        match self {
            Self::NotInstalled => Some("brew install gh".to_owned()),
            Self::SignedOut { host } => Some(format!("gh auth login --hostname {host}")),
            Self::NoRepository | Self::Failed(_) => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullReport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<PullRequest>,
    #[serde(default)]
    pub not_pushed: usize,
    #[serde(default)]
    pub not_committed: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<Trouble>,
}

impl PullReport {
    pub fn says(&self) -> Option<String> {
        let request = self.request.as_ref()?;
        Some(request.verdict(self.not_pushed).says)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn repository() -> Repository {
        Repository::new("github.com", "acme", "app").unwrap()
    }

    pub(crate) fn check(name: &str, outcome: Outcome, is_required: bool) -> Check {
        Check {
            name: name.into(),
            workflow: Some("CI".into()),
            outcome,
            is_required,
            job: Some(7),
            address: None,
            ended_at: None,
        }
    }

    pub(crate) fn thread(text: &str) -> ReviewThread {
        ReviewThread {
            id: "t1".into(),
            path: "src/main.rs".into(),
            line: Some(12),
            is_outdated: false,
            can_reply: true,
            can_resolve: true,
            comments: vec![Comment {
                author: "sam".into(),
                text: text.into(),
                at: None,
                is_by_an_app: false,
            }],
        }
    }

    pub(crate) fn request() -> PullRequest {
        PullRequest {
            id: "PR_42".into(),
            repository: repository(),
            number: 42,
            title: "Add a cache".into(),
            author: "sam".into(),
            text: String::new(),
            state: State::Open,
            is_draft: false,
            is_queued: false,
            branch: "polar/cache".into(),
            from: Some(repository()),
            can_push: true,
            base: "main".into(),
            commit: "a".repeat(40),
            gate: Gate::Clear,
            merging: Merging {
                is_allowed: true,
                methods: vec![Method::Squash, Method::Merge],
                has_queue: false,
                can_wait: true,
                is_waiting: false,
                can_update_branch: true,
                can_mark_ready: true,
            },
            review: Review::NotNeeded,
            checks: Vec::new(),
            needs_approval: false,
            threads: Vec::new(),
            remarks: Vec::new(),
            commits: Vec::new(),
        }
    }

    #[test]
    fn the_first_thing_in_the_way_is_what_a_request_says() {
        use Outcome::{Cancelled, Failed, Passed, Running};
        let says = |change: &dyn Fn(&mut PullRequest)| {
            let mut request = request();
            change(&mut request);
            let verdict = request.verdict(0);
            (verdict.says, verdict.tone, verdict.next)
        };
        let quiet = |text: &str| (text.to_owned(), Tone::Quiet, None);

        let ready = ("Ready to merge".to_owned(), Tone::Good, Some(Next::Merge));
        assert_eq!(says(&|_| {}), ready);
        assert_eq!(
            says(&|request| request.gate = Gate::Unknown),
            quiet("Checking\u{2026}")
        );
        assert_eq!(
            says(&|request| request.gate = Gate::Blocked),
            quiet("GitHub does not allow merging yet")
        );
        assert_eq!(
            says(&|request| request.gate = Gate::Behind),
            (
                "Behind main".to_owned(),
                Tone::Quiet,
                Some(Next::UpdateBranch)
            )
        );
        let not_mine = |request: &mut PullRequest| request.merging = Merging::default();
        assert_eq!(
            says(&not_mine),
            ("Ready to merge".to_owned(), Tone::Good, None)
        );
        assert_eq!(
            says(&|request| {
                not_mine(request);
                request.gate = Gate::Behind;
            }),
            quiet("Behind main")
        );
        let waiting = |request: &mut PullRequest| {
            request.gate = Gate::Blocked;
            request.review = Review::Waiting;
        };
        assert_eq!(says(&waiting), quiet("Waiting for review"));
        let running = |request: &mut PullRequest| {
            waiting(request);
            request.checks = vec![check("test", Running, true)];
        };
        assert_eq!(says(&running), quiet("Checks running"));
        let unapproved = |request: &mut PullRequest| {
            running(request);
            request.needs_approval = true;
        };
        let approval = ("Checks need approval".to_owned(), Tone::Notable, None);
        assert_eq!(says(&unapproved), approval);
        let draft = |request: &mut PullRequest| {
            unapproved(request);
            request.is_draft = true;
        };
        assert_eq!(
            says(&draft),
            ("Draft".to_owned(), Tone::Quiet, Some(Next::MarkAsReady))
        );
        let commented = |request: &mut PullRequest| {
            draft(request);
            request.threads = vec![thread("Why?")];
        };
        let step = Some(Next::Ask(Step::AddressComments));
        assert_eq!(
            says(&commented),
            ("1 open comment".to_owned(), Tone::Notable, step)
        );
        let refused = |request: &mut PullRequest| {
            commented(request);
            request.review = Review::ChangesRequested;
        };
        assert_eq!(
            says(&refused),
            ("Changes requested".to_owned(), Tone::Notable, step)
        );
        let failed = |request: &mut PullRequest| {
            refused(request);
            request.checks = vec![
                check("test", Failed, true),
                check("lint", Cancelled, true),
                check("build", Passed, true),
            ];
        };
        assert_eq!(
            says(&failed),
            (
                "2 checks failed".to_owned(),
                Tone::Bad,
                Some(Next::Ask(Step::FixChecks))
            )
        );
        let conflicting = |request: &mut PullRequest| {
            failed(request);
            request.gate = Gate::Conflicts;
        };
        assert_eq!(
            says(&conflicting),
            (
                "Conflicts with main".to_owned(),
                Tone::Bad,
                Some(Next::Ask(Step::ResolveConflicts))
            )
        );
        let queued = |request: &mut PullRequest| {
            conflicting(request);
            request.is_queued = true;
        };
        assert_eq!(says(&queued), quiet("In the merge queue"));

        let mut request = request();
        queued(&mut request);
        assert_eq!(request.verdict(1).says, "1 commit not pushed");
        assert_eq!(request.verdict(1).next, Some(Next::Push));
        assert_eq!(request.verdict(2).tone, Tone::Notable);
        request.can_push = false;
        assert_eq!(request.verdict(1).next, None);
        assert_eq!(request.verdict(0).says, "In the merge queue");
        request.is_queued = false;
        assert_eq!(request.verdict(0).next, None);
        request.state = State::Closed;
        assert_eq!(request.verdict(2).says, "Closed");
        request.state = State::Merged;
        assert_eq!(request.verdict(2).tone, Tone::Good);
    }

    #[test]
    fn only_required_checks_count_unless_none_is_marked() {
        let mut request = request();
        request.checks = vec![
            check("test", Outcome::Passed, true),
            check("coverage", Outcome::Failed, false),
            check("preview", Outcome::Running, false),
        ];
        assert_eq!(request.verdict(0).says, "Ready to merge");
        assert!(request.is_checking());
        request.checks[0].is_required = false;
        assert_eq!(request.verdict(0).says, "1 check failed");
    }

    #[test]
    fn checks_that_went_well_are_only_counted() {
        let mut request = request();
        request.checks = vec![
            check("lint", Outcome::Passed, true),
            check("docs", Outcome::Skipped, false),
            check("mac", Outcome::Running, true),
            check("size", Outcome::Failed, false),
            check("linux", Outcome::Passed, true),
        ];
        let sorted = request.sorted_checks();
        assert_eq!(sorted.settled_says(), "2 passed, 1 skipped");
        assert_eq!((sorted.failed.len(), sorted.running.len()), (1, 1));
        assert!(request.is_optional(sorted.failed[0]));
        assert!(!request.is_optional(sorted.running[0]));
    }

    #[test]
    fn a_thread_opens_only_a_file_inside_the_folder() {
        let folder = Path::new("/work/app");
        let mut thread = thread("why?");
        assert_eq!(thread.place(), "src/main.rs:12");
        assert_eq!(thread.file_in(folder), Some(folder.join("src/main.rs")));
        for outside in ["../secret", "src/../../secret", "/etc/passwd", ""] {
            thread.path = outside.into();
            assert_eq!(thread.file_in(folder), None, "{outside}");
        }
    }

    #[test]
    fn only_a_web_page_is_opened_for_a_check() {
        let mut check = check("lint", Outcome::Failed, true);
        assert_eq!(check.page(), None);
        for (address, is_page) in [
            ("https://ci.example.com/7", true),
            ("file:///etc/passwd", false),
            ("x-apple.systempreferences:", false),
        ] {
            check.address = Some(address.into());
            assert_eq!(check.page().is_some(), is_page, "{address}");
        }
    }

    #[test]
    fn a_remote_names_its_repository_however_it_is_written() {
        for url in [
            "https://github.com/acme/app.git",
            "https://github.com/acme/app",
            "https://someone:secret@github.com/acme/app/",
            "git@github.com:acme/app.git",
            "ssh://git@github.com/acme/app.git",
            "ssh://git@ssh.github.com:443/acme/app.git",
        ] {
            assert_eq!(Repository::of_remote(url), Some(repository()), "{url}");
        }
        for url in [
            "/srv/git/app.git",
            "file:///srv/git/app.git",
            "git@github.com:app.git",
            "https://gitlab.com/group/part/app.git",
            "-oProxyCommand=x:acme/app",
            "https://github.com/acme/..",
        ] {
            assert_eq!(Repository::of_remote(url), None, "{url}");
        }
    }

    #[test]
    fn a_saved_repository_is_checked_when_it_is_read() {
        let read = |text: &str| serde_json::from_str::<Repository>(text).ok();
        assert_eq!(read("\"github.com/acme/app\""), Some(repository()));
        assert_eq!(read("\"github.com/acme/app/x\""), None);
        assert_eq!(read("\"github.com/acme\""), None);
        assert_eq!(read("\"evil.com/a?b/c\""), None);
        let written = serde_json::to_string(&repository()).unwrap();
        assert_eq!(written, "\"github.com/acme/app\"");
    }

    #[test]
    fn only_the_command_that_opens_a_request_links_it() {
        let ran = |input: &str, output: &str, status: ToolStatus| Item {
            id: input.into(),
            kind: ItemKind::ToolCall {
                name: "Bash".into(),
                input: input.into(),
                description: None,
                output: Some(output.into()),
                status,
                changes: Vec::new(),
                images: Vec::new(),
            },
        };
        let address = "https://github.com/acme/app/pull/42";
        let created = format!("Creating pull request for polar/cache into main\n\n{address}\n");
        let done = ToolStatus::Succeeded;
        let opened = |items: &[Item]| opened_by_a_command(items);
        let push = "git push -u origin HEAD && gh pr create --fill";
        let found = opened(&[ran(push, &created, done), ran(push, &created, done)]);
        assert_eq!(found, [(repository(), 42)]);

        assert!(opened(&[ran("gh pr view 42", address, done)]).is_empty());
        assert!(opened(&[ran(push, &created, ToolStatus::Failed)]).is_empty());
        let mentioned = format!("{address} already exists");
        assert!(opened(&[ran(push, &mentioned, done)]).is_empty());
        let issue = "https://github.com/acme/app/issues/42";
        assert!(opened(&[ran(push, issue, done)]).is_empty());
    }

    #[test]
    fn the_open_request_linked_last_is_the_one_that_is_shown() {
        let link = |number: u64, state: State| PullLink {
            number,
            state,
            ..request().link(0)
        };
        assert_eq!(shown(&[]), None);
        let links = [
            link(1, State::Merged),
            link(2, State::Open),
            link(3, State::Closed),
        ];
        assert_eq!(shown(&links).map(|link| link.number), Some(2));
        assert_eq!(shown(&links[..1]).map(|link| link.number), Some(1));
        assert_eq!(links[1].label(), "#2 Ready to merge");
    }
}
