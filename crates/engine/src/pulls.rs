use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;

use polar_core::pulls::{
    self, Checkout, FailedCheck, Following, Next, PullChange, PullLink, PullReport, PullRequest,
    Repository, State, Step, Tone, Trouble,
};
use polar_core::{
    Activity, ChatState, Environment, MergedChats, Message, ThreadId, ThreadMeta, now_millis,
};
use polar_forge::{Budget, Forge};
use polar_mcp::{Call, PullTool, ToolOutput};

use self::opening::Job;
use crate::office::{Change, Office};

mod following;
mod opening;
mod starting;

pub use following::{Which, follow};
pub use opening::{draft, open_request, prepare, push, stage, stop, tell};
pub use starting::find_start;

const LOOK_AGAIN_AFTER: u64 = 10 * 60 * 1_000;
const AFTER_A_PUSH: u64 = 10 * 1_000;
const FRESH_FOR: u64 = 5 * 1_000;
const OLD_AFTER: u64 = 60 * 1_000;
const MOST_LOOKS_AT_ONCE: usize = 2;
const MOST_REMOTES: usize = 3;
const MOST_LOGS: usize = 5;

pub type Told<T> = Box<dyn FnOnce(T) + Send>;

type Decide = Box<dyn FnOnce(&PullReport) -> Result<PullChange, String> + Send>;

pub struct Pulls {
    forge: Arc<dyn Forge>,
    known: HashMap<ThreadId, Known>,
    rests_until: u64,
    merged_chats: MergedChats,
    begun: u64,
    has_begun: bool,
    environment: Surroundings,
}

pub type Surroundings = Arc<dyn Fn() -> Environment + Send + Sync>;

#[derive(Default)]
struct Known {
    report: PullReport,
    looked_at: Option<u64>,
    seen: u64,
    again_at: Option<u64>,
    is_looking: bool,
    waiting: Vec<Told<PullReport>>,
    settled: u64,
    finishing: Option<Finishing>,
    job: Option<Job>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Finishing {
    merged: Merged,
    rested: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Merged {
    branch: String,
    commit: String,
}

impl Pulls {
    pub fn new(forge: Arc<dyn Forge>) -> Self {
        Self {
            forge,
            known: HashMap::new(),
            rests_until: 0,
            merged_chats: MergedChats::default(),
            begun: 0,
            has_begun: false,
            environment: Arc::new(Environment::default),
        }
    }

    pub fn forge(&self) -> Arc<dyn Forge> {
        self.forge.clone()
    }

    pub fn work_in(&mut self, environment: Surroundings) {
        self.environment = environment;
    }

    pub fn is_at_work(&self) -> bool {
        self.known.values().any(|known| known.job.is_some())
    }

    pub fn after_a_merge(&mut self, choice: MergedChats) {
        self.merged_chats = choice;
    }

    fn begin(&mut self) -> u64 {
        self.begun += 1;
        self.begun
    }

    pub fn look_soon(&mut self, now: u64) {
        for known in self.known.values_mut() {
            let is_old = |looked: u64| now.saturating_sub(looked) > OLD_AFTER;
            if known.looked_at.is_some_and(is_old) {
                known.again_at = Some(now);
            }
        }
    }

    fn looking(&self) -> usize {
        self.known.values().filter(|known| known.is_looking).count()
    }
}

#[derive(Clone)]
struct Errand {
    number: u64,
    forge: Arc<dyn Forge>,
    folder: PathBuf,
    is_alone: bool,
    started_from: Option<String>,
    links: Vec<PullLink>,
    following: Option<Following>,
    opened: Vec<(Repository, u64)>,
    refresh: bool,
    previous: PullReport,
}

struct Looked {
    number: u64,
    links: Vec<PullLink>,
    report: PullReport,
    followed: Option<PullReport>,
    budget: Option<Budget>,
    merged: Vec<Merged>,
}

fn unread(repository: Repository, number: u64) -> PullLink {
    PullLink {
        repository,
        number,
        branch: String::new(),
        state: State::Open,
        says: String::new(),
        tone: Tone::Quiet,
    }
}

impl Errand {
    fn checkout(&self) -> Option<Checkout> {
        if !self.folder.is_dir() {
            return None;
        }
        let mut checkout = Checkout::of(&self.folder).ok()?;
        checkout.keep_hosts(|host| self.forge.serves(host));
        Some(checkout)
    }

    fn found(&self, checkout: &Checkout) -> Result<Vec<(Repository, u64)>, Trouble> {
        let Some(branch) = checkout
            .branch
            .as_ref()
            .filter(|_| !checkout.is_on_a_request())
        else {
            return Ok(Vec::new());
        };
        let has_one = |link: &PullLink| link.is_open() && link.branch == *branch;
        if !self.is_alone || self.links.iter().any(has_one) {
            return Ok(Vec::new());
        }
        let mut found = Vec::new();
        let mut trouble = None;
        for repository in checkout.repositories.iter().take(MOST_REMOTES) {
            match self.forge.find(repository, branch) {
                Ok(open) => found.extend(
                    open.into_iter()
                        .filter(|open| open.head.as_ref().is_some_and(|head| checkout.has(head)))
                        .map(|open| (repository.clone(), open.number)),
                ),
                Err(problem) => trouble = Some(problem),
            }
        }
        match (found.is_empty(), trouble) {
            (true, Some(trouble)) => Err(trouble),
            _ => Ok(found),
        }
    }

    fn run(mut self) -> Looked {
        let checkout = self.checkout();
        let mut trouble = None;
        let mut new = std::mem::take(&mut self.opened);
        if let Some(checkout) = &checkout {
            new.retain(|(repository, _)| checkout.has(repository));
            match self.found(checkout) {
                Ok(found) => new.extend(found),
                Err(problem) => trouble = Some(problem),
            }
            if checkout.repositories.is_empty() {
                trouble = Some(Trouble::NoRepository);
            }
        } else {
            new.clear();
        }
        let mut links = std::mem::take(&mut self.links);
        for (repository, number) in new {
            match links.iter_mut().find(|link| link.is(&repository, number)) {
                Some(known) => known.state = State::Open,
                None => links.push(unread(repository, number)),
            }
        }

        let mut read = Vec::new();
        let mut merged = Vec::new();
        let mut budget = None;
        for link in &mut links {
            if link.is_open() {
                match self.read(link, checkout.as_ref(), &mut budget) {
                    Ok(report) => {
                        let request = report.request.iter();
                        let request = request.filter(|request| request.state == State::Merged);
                        merged.extend(request.map(|request| Merged {
                            branch: request.branch.clone(),
                            commit: request.commit.clone(),
                        }));
                        read.push(report);
                    }
                    Err(problem) => trouble = Some(problem),
                }
            }
        }
        links.retain(|link| !link.branch.is_empty());

        let is_about = |report: &PullReport, link: &PullLink| {
            let request = report.request.as_ref();
            request.is_some_and(|request| link.is(&request.repository, request.number))
        };
        let followed = read.iter().find(|report| {
            let following = self.following.as_ref();
            let request = report.request.as_ref();
            request.is_some_and(|request| following.is_some_and(|it| it.is_of(request)))
        });
        let followed = followed.cloned();
        let shown = pulls::shown(&links).cloned();
        let report = shown.and_then(|mut link| {
            if let Some(report) = read.into_iter().find(|report| is_about(report, &link)) {
                return Some(report);
            }
            let previous = is_about(&self.previous, &link).then(|| self.previous.clone());
            if link.is_open() || (previous.is_some() && !self.refresh) {
                return previous;
            }
            match self.read(&mut link, checkout.as_ref(), &mut budget) {
                Ok(report) => {
                    let known = links
                        .iter_mut()
                        .find(|known| known.is(&link.repository, link.number));
                    if let Some(known) = known {
                        *known = link;
                    }
                    Some(report)
                }
                Err(problem) => {
                    trouble = Some(problem);
                    previous
                }
            }
        });
        Looked {
            number: self.number,
            links,
            report: PullReport {
                trouble,
                ..report.unwrap_or_default()
            },
            followed,
            budget,
            merged,
        }
    }

    fn read(
        &self,
        link: &mut PullLink,
        checkout: Option<&Checkout>,
        budget: &mut Option<Budget>,
    ) -> Result<PullReport, Trouble> {
        let read = self.forge.read(&link.repository, link.number)?;
        *budget = read.budget.or(*budget);
        let request = read.request;
        let not_pushed = checkout.map_or(0, |checkout| {
            checkout.not_pushed(&request.branch, &request.commit)
        });
        let not_committed = checkout.map_or(0, |checkout| checkout.not_committed(&request.branch));
        *link = request.link(not_pushed);
        Ok(PullReport {
            request: Some(request),
            not_pushed,
            not_committed,
            read_at: Some(now_millis()),
            trouble: None,
        })
    }
}

fn not_linked_yet(meta: &ThreadMeta, state: Option<&ChatState>) -> Vec<(Repository, u64)> {
    let items = state.map_or(&[][..], |state| state.transcript().items());
    let mut opened = pulls::opened_by_a_command(items);
    opened.retain(|(repository, number)| {
        let mut links = meta.pull_requests.iter();
        !links.any(|link| link.is(repository, *number))
    });
    opened
}

fn errand(office: &mut dyn Office, id: &ThreadId, refresh: bool) -> Option<Errand> {
    let opened = not_linked_yet(office.meta_of(id).ok()?, office.state(id));
    let meta = office.meta_of(id).ok()?;
    let (folder, is_alone) = (meta.working_dir.clone(), meta.worktree.is_some());
    let started_from = meta.worktree.as_ref().and_then(|own| own.from.clone());
    let links = meta.pull_requests.clone();
    let following = meta.following.clone().filter(Following::is_going);
    let pulls = office.pulls();
    let number = pulls.begin();
    let known = pulls.known.get(id);
    Some(Errand {
        number,
        forge: pulls.forge.clone(),
        folder,
        is_alone,
        started_from,
        links,
        following,
        opened,
        refresh,
        previous: known.map(|known| known.report.clone()).unwrap_or_default(),
    })
}

pub fn look(office: &mut dyn Office, id: &ThreadId, refresh: bool, told: Option<Told<PullReport>>) {
    let now = now_millis();
    let Some(seen) = office.meta_of(id).ok().map(|meta| meta.updated_at) else {
        if let Some(told) = told {
            told(PullReport::default());
        }
        return;
    };
    let known = office.pulls().known.entry(id.clone()).or_default();
    let is_fresh = |looked: u64| now.saturating_sub(looked) < FRESH_FOR;
    let is_enough = known.looked_at.is_some_and(is_fresh) && known.seen == seen;
    if !refresh && !known.is_looking && is_enough && told.is_some() {
        if let Some(told) = told {
            told(known.report.clone());
        }
        return;
    }
    known.waiting.extend(told);
    if std::mem::replace(&mut known.is_looking, true) {
        return;
    }
    known.seen = seen;
    known.again_at = None;
    let Some(errand) = errand(office, id, refresh) else {
        return;
    };
    let id = id.clone();
    let can_take_news = office
        .meta_of(&id)
        .is_ok_and(|meta| following::can_take_news(meta, office.state(&id)));
    office.in_background(Box::new(move || {
        let forge = errand.forge.clone();
        let followed = errand.following.clone().filter(|_| can_take_news);
        let looked = errand.run();
        let news = followed
            .zip(looked.followed.as_ref())
            .and_then(|(followed, report)| following::gather(&*forge, followed, report));
        Box::new(move |office: &mut dyn Office| {
            let is_latest = settle(office, &id, looked, true);
            if let Some(news) = news.filter(|_| is_latest) {
                following::bring(office, &id, news);
            }
        })
    }));
}

fn settle(office: &mut dyn Office, id: &ThreadId, looked: Looked, was_looking: bool) -> bool {
    let Looked {
        number,
        links,
        report,
        followed: _,
        budget,
        merged,
    } = looked;
    let pulls = office.pulls();
    if let Some(budget) = budget {
        pulls.rests_until = match budget.is_short() {
            true => budget.resets_at,
            false => 0,
        };
    }
    let completes = pulls.merged_chats == MergedChats::Complete;
    let known = pulls.known.entry(id.clone()).or_default();
    let waiting = match was_looking {
        true => {
            known.is_looking = false;
            std::mem::take(&mut known.waiting)
        }
        false => Vec::new(),
    };
    if number < known.settled {
        let report = known.report.clone();
        for told in waiting {
            told(report.clone());
        }
        return false;
    }
    known.settled = number;
    known.report = report.clone();
    known.looked_at = Some(now_millis());
    if let Some(merged) = merged.last().filter(|_| completes) {
        known.finishing = Some(Finishing {
            merged: merged.clone(),
            rested: None,
        });
    }
    for Merged { branch, commit } in merged {
        office.change(id, Change::Merged { branch, commit });
    }
    if office
        .meta_of(id)
        .is_ok_and(|meta| meta.pull_requests != links)
    {
        office.change(id, Change::PullRequests(links));
    }
    following::end_if_settled(office, id);
    finish(office, id);
    for told in waiting {
        told(report.clone());
    }
    true
}

#[derive(Debug, PartialEq, Eq)]
enum Rest {
    Never,
    Later { rested: Option<u64> },
    Now,
}

fn rest(meta: &ThreadMeta, state: Option<&ChatState>, rested: Option<u64>) -> Rest {
    let has_more_to_do = meta.pull_requests.iter().any(PullLink::is_open);
    if meta.is_completed() || has_more_to_do || !meta.queue.is_empty() {
        return Rest::Never;
    }
    let activity = state.map_or(Activity::Idle, ChatState::activity);
    let has_moved_on = rested.is_some_and(|rested| rested != meta.updated_at);
    match activity {
        Activity::Working | Activity::Asking if rested.is_none() => Rest::Later { rested: None },
        Activity::Working | Activity::Asking => Rest::Never,
        _ if has_moved_on => Rest::Never,
        Activity::Idle if meta.unseen.is_none() => Rest::Now,
        Activity::Idle | Activity::Background => Rest::Later {
            rested: Some(meta.updated_at),
        },
    }
}

fn finish(office: &mut dyn Office, id: &ThreadId) {
    let known = office.pulls().known.get_mut(id);
    let Some(Finishing { merged, rested }) = known.and_then(|known| known.finishing.take()) else {
        return;
    };
    let Ok(meta) = office.meta_of(id) else {
        return;
    };
    match rest(meta, office.state(id), rested) {
        Rest::Never => {}
        Rest::Later { rested } => {
            if let Some(known) = office.pulls().known.get_mut(id) {
                known.finishing = Some(Finishing { merged, rested });
            }
        }
        Rest::Now => {
            let (folder, rested) = (meta.working_dir.clone(), Some(meta.updated_at));
            let id = id.clone();
            office.in_background(Box::new(move || {
                let has_work = Checkout::of(&folder).is_ok_and(|checkout| {
                    checkout.not_committed(&merged.branch) > 0
                        || checkout.not_pushed(&merged.branch, &merged.commit) > 0
                });
                Box::new(move |office: &mut dyn Office| {
                    let is_at_rest = office
                        .meta_of(&id)
                        .is_ok_and(|meta| rest(meta, office.state(&id), rested) == Rest::Now);
                    if is_at_rest && !has_work {
                        office.change(&id, Change::Completed(true));
                    }
                })
            }));
        }
    }
}

enum Due {
    No,
    Skip,
    Look,
    AfterATurn,
}

fn due(meta: &ThreadMeta, state: Option<&ChatState>, known: Option<&Known>, now: u64) -> Due {
    if meta.is_completed() || known.is_some_and(|known| known.is_looking) {
        return Due::No;
    }
    let again_at = known.and_then(|known| known.again_at);
    if again_at.is_some_and(|again| again <= now) {
        return Due::Look;
    }
    let is_settled = !state.is_some_and(|state| state.activity().is_in_turn());
    let has_news = is_settled && known.is_none_or(|known| known.seen != meta.updated_at);
    if meta.pull_requests.iter().any(PullLink::is_open) {
        let Some(looked) = known.and_then(|known| known.looked_at) else {
            return Due::Look;
        };
        let is_waiting = following::is_followed(meta) && is_settled;
        let request = known.and_then(|known| known.report.request.as_ref());
        let wait = match is_waiting {
            true => following::look_again_after(request.is_some_and(PullRequest::is_checking)),
            false => LOOK_AGAIN_AFTER,
        };
        return match (has_news, now.saturating_sub(looked) >= wait) {
            (true, _) => Due::AfterATurn,
            (false, true) => Due::Look,
            (false, false) => Due::No,
        };
    }
    if state.is_none() || !has_news {
        return Due::No;
    }
    match meta.worktree.is_some() || !not_linked_yet(meta, state).is_empty() {
        true => Due::AfterATurn,
        false => Due::Skip,
    }
}

pub fn look_at_what_is_due(office: &mut dyn Office, now: u64, which: Which) {
    following::pause_after_a_restart(office);
    let chats: Vec<ThreadMeta> = office.chats().to_vec();
    let pulls = office.pulls();
    pulls.known.retain(|id, known| {
        let is_there = chats.iter().any(|meta| meta.id == *id);
        if let Some(job) = known.job.as_ref().filter(|_| !is_there) {
            job.cancel();
        }
        is_there
    });
    let finishing = pulls
        .known
        .iter()
        .filter(|(_, known)| known.finishing.is_some());
    let finishing: Vec<ThreadId> = finishing.map(|(id, _)| id.clone()).collect();
    for id in finishing {
        finish(office, &id);
    }
    let pulls = office.pulls();
    if pulls.rests_until > now {
        return;
    }
    let mut room = MOST_LOOKS_AT_ONCE.saturating_sub(pulls.looking());
    let is_wanted = |meta: &ThreadMeta| which == Which::All || following::is_followed(meta);
    for meta in chats.into_iter().filter(is_wanted) {
        if room == 0 {
            return;
        }
        let known = office.pulls().known.remove(&meta.id);
        let due = due(&meta, office.state(&meta.id), known.as_ref(), now);
        let known_now = &mut office.pulls().known;
        match due {
            Due::No => {
                if let Some(known) = known {
                    known_now.insert(meta.id, known);
                }
            }
            Due::Skip => {
                let mut known = known.unwrap_or_default();
                known.seen = meta.updated_at;
                known_now.insert(meta.id, known);
            }
            Due::Look | Due::AfterATurn => {
                known_now.insert(meta.id.clone(), known.unwrap_or_default());
                look(office, &meta.id, false, None);
                room -= 1;
                let is_after_a_turn = matches!(due, Due::AfterATurn);
                if let Some(known) = office.pulls().known.get_mut(&meta.id)
                    && is_after_a_turn
                {
                    known.again_at = Some(now + AFTER_A_PUSH);
                }
            }
        }
    }
}

fn failed_checks(forge: &dyn Forge, request: &PullRequest) -> Vec<FailedCheck> {
    let failed: Vec<_> = request.failed_checks().collect();
    thread::scope(|scope| {
        let reading: Vec<_> = failed
            .iter()
            .enumerate()
            .map(|(index, check)| {
                let job = check.job.filter(|_| index < MOST_LOGS);
                let log = move |job| forge.log(&request.repository, job).ok();
                scope.spawn(move || job.and_then(log).map(|log| pulls::end_of_log(&log)))
            })
            .collect();
        failed
            .iter()
            .zip(reading)
            .map(|(check, log)| FailedCheck {
                check: (*check).clone(),
                log: log.join().ok().flatten().filter(|log| !log.is_empty()),
            })
            .collect()
    })
}

fn message_for(step: Step, report: &PullReport, forge: &dyn Forge) -> Result<Message, String> {
    if let Some(trouble) = &report.trouble {
        return Err(trouble.to_string());
    }
    let request = report.request.as_ref();
    let request = request.ok_or("This chat has no pull request.")?;
    let verdict = request.verdict(report.not_pushed);
    if verdict.next != Some(Next::Ask(step)) {
        return Err(format!(
            "Nothing was sent, because the {} has changed. It now says \"{}\".",
            request.site().request(),
            verdict.says
        ));
    }
    let failed = match step {
        Step::FixChecks => failed_checks(forge, request),
        Step::ResolveConflicts | Step::AddressComments => Vec::new(),
    };
    Ok(pulls::request_for(step, request, &failed))
}

pub fn ask_the_agent(
    office: &mut dyn Office,
    id: &ThreadId,
    step: Step,
    told: Told<Result<(), String>>,
) {
    let Some(errand) = errand(office, id, true) else {
        return told(Err("This chat has been deleted.".to_owned()));
    };
    let id = id.clone();
    office.in_background(Box::new(move || {
        let forge = errand.forge.clone();
        let looked = errand.run();
        let message = message_for(step, &looked.report, &*forge);
        Box::new(move |office: &mut dyn Office| {
            settle(office, &id, looked, false);
            told(message.and_then(|message| hand_over(office, &id, message)));
        })
    }));
}

fn hand_over(office: &mut dyn Office, id: &ThreadId, message: Message) -> Result<(), String> {
    office.open(id).map_err(|error| format!("{error:#}"))?;
    let mut message = Some(message);
    let mut was_sent = false;
    let problem = office.with_chat(id, &mut |chat| {
        was_sent = message
            .take()
            .is_some_and(|message| chat.hand_over(message));
    });
    match was_sent {
        true => Ok(()),
        false => Err(problem.unwrap_or_else(|| "The message was not sent.".to_owned())),
    }
}

pub fn read_log(
    office: &mut dyn Office,
    id: &ThreadId,
    job: u64,
    told: Told<Result<String, String>>,
) {
    let meta = office.meta_of(id).ok();
    let link = meta.and_then(|meta| pulls::shown(&meta.pull_requests).cloned());
    let Some(link) = link else {
        return told(Err("This chat has no pull request.".to_owned()));
    };
    let forge = office.pulls().forge.clone();
    office.in_background(Box::new(move || {
        let log = forge.log(&link.repository, job);
        let log = log.map(|log| pulls::end_of_log(&log));
        Box::new(move |_: &mut dyn Office| told(log.map_err(|trouble| trouble.to_string())))
    }));
}

pub fn change_request(
    office: &mut dyn Office,
    id: &ThreadId,
    change: PullChange,
    told: Told<Result<PullReport, String>>,
) {
    carry_out(office, id, Box::new(move |_| Ok(change)), told);
}

fn carry_out(
    office: &mut dyn Office,
    id: &ThreadId,
    decide: Decide,
    told: Told<Result<PullReport, String>>,
) {
    let Some(errand) = errand(office, id, true) else {
        return told(Err("This chat has been deleted.".to_owned()));
    };
    let id = id.clone();
    office.in_background(Box::new(move || {
        let mut looked = errand.clone().run();
        let decided = decide(&looked.report)
            .and_then(|change| Ok((looked.report.allows(&change)?.clone(), change)));
        let changed = decided.and_then(|(request, change)| {
            let sent = errand.forge.change(&request, &change);
            let again = Errand {
                links: looked.links.clone(),
                opened: Vec::new(),
                previous: looked.report.clone(),
                ..errand
            };
            let before = std::mem::replace(&mut looked, again.run());
            looked.merged.splice(..0, before.merged);
            let now = looked.report.request.as_ref();
            let is_done = now.is_some_and(|request| change.is_done_in(request));
            match sent {
                Err(trouble) if !is_done => Err(trouble.to_string()),
                _ => Ok(looked.report.clone()),
            }
        });
        Box::new(move |office: &mut dyn Office| {
            looked.number = office.pulls().begin();
            settle(office, &id, looked, false);
            if changed.is_ok()
                && let Some(known) = office.pulls().known.get_mut(&id)
            {
                known.again_at = Some(now_millis() + AFTER_A_PUSH);
            }
            told(changed);
        })
    }));
}

pub fn answer_pull_tool(office: &mut dyn Office, call: Call, id: &ThreadId, tool: PullTool) {
    match tool {
        PullTool::Follow { on } => call.answer(following::follow_for_agent(office, id, on)),
        PullTool::Read => read_for_agent(office, call, id),
        PullTool::Create(wish) => opening::open_for_agent(office, call, id, wish),
        PullTool::Merge {
            commit,
            method,
            when_ready,
        } => {
            let decide = move |report: &PullReport| {
                let only_here = report.only_here();
                if !only_here.is_empty() {
                    return Err(format!(
                        "Nothing was merged, because this checkout has work that is not in the \
                         request: {}. Commit and push it if it belongs there, or ask the user.",
                        only_here.join(" and ")
                    ));
                }
                let usual = report.request.as_ref().map(PullRequest::first_method);
                let method = method.or(usual).ok_or("This chat has no pull request.")?;
                Ok(match when_ready {
                    true => PullChange::MergeWhenReady { method, commit },
                    false => PullChange::Merge { method, commit },
                })
            };
            let told = |merged: Result<PullReport, String>| {
                call.answer(match merged {
                    Ok(report) => ToolOutput::text(what_became_of_it(&report)),
                    Err(problem) => ToolOutput::error(problem),
                });
            };
            carry_out(office, id, Box::new(decide), Box::new(told));
        }
    }
}

fn what_became_of_it(report: &PullReport) -> String {
    let Some(request) = &report.request else {
        return "Done.".to_owned();
    };
    let (site, number, base) = (request.site().name(), request.numbered(), &request.base);
    let says = report.says().unwrap_or_default();
    let mut told = match request.waits_to_merge() {
        true => format!(
            "Not merged yet. {site} merges {number} into {base} by itself once nothing is in \
             the way. It now says \"{says}\". Do not wait for it."
        ),
        false if request.state == State::Merged => format!("Merged {number} into {base}."),
        false => format!("{site} took it. {number} now says \"{says}\"."),
    };
    for warning in report.warnings() {
        told.push(' ');
        told.push_str(&warning);
    }
    told
}

fn read_for_agent(office: &mut dyn Office, call: Call, id: &ThreadId) {
    let Some(errand) = errand(office, id, true) else {
        return call.answer(ToolOutput::error("This chat has been deleted."));
    };
    let id = id.clone();
    office.in_background(Box::new(move || {
        let forge = errand.forge.clone();
        let looked = errand.run();
        let request = looked.report.request.as_ref();
        let failed = request.map(|request| failed_checks(&*forge, request));
        let written = pulls::written(&looked.report, &failed.unwrap_or_default());
        Box::new(move |office: &mut dyn Office| {
            settle(office, &id, looked, false);
            call.answer(match written {
                Ok(text) => ToolOutput::text(text),
                Err(problem) => ToolOutput::error(problem),
            });
        })
    }));
}
