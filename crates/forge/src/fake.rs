use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, MutexGuard, PoisonError};

use polar_core::pulls::{
    Comment, Gate, Merging, Method, NewRequest, PullChange, Review, Site, State, Trouble,
};
use polar_core::{PullRequest, Repository};

use crate::{Budget, Forge, Found, Read};

#[derive(Default)]
pub struct FakeForge {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    requests: Vec<PullRequest>,
    trouble: Option<Trouble>,
    budget: Option<Budget>,
    looked_up: Vec<String>,
    reads: usize,
    changes: Vec<PullChange>,
    created: Vec<NewRequest>,
    loses_answers: bool,
    held: Option<Receiver<()>>,
    can_push: Vec<String>,
    asked_about: Vec<String>,
}

impl FakeForge {
    pub const HOST: &str = "github.com";
    pub const GITLAB: &str = "gitlab.com";
    pub const YOU: &str = "you";

    pub fn request() -> PullRequest {
        PullRequest {
            id: "PR_42".into(),
            repository: Repository::new(Self::HOST, "acme", "app").expect("a plain name"),
            number: 42,
            title: "Add a cache".into(),
            author: "sam".into(),
            text: String::new(),
            state: State::Open,
            is_draft: false,
            is_queued: false,
            branch: "polar/cache".into(),
            from: Repository::new(Self::HOST, "acme", "app"),
            can_push: true,
            base: "main".into(),
            commit: "a".repeat(40),
            gate: Gate::Clear,
            merging: Merging {
                is_allowed: true,
                methods: vec![Method::Squash, Method::Merge],
                can_wait: true,
                can_update_branch: true,
                can_mark_ready: true,
                ..Merging::default()
            },
            review: Review::NotNeeded,
            checks: Vec::new(),
            needs_approval: false,
            threads: Vec::new(),
            remarks: Vec::new(),
            commits: Vec::new(),
        }
    }

    pub fn merge_request() -> PullRequest {
        let shop = Repository::new(Self::GITLAB, "acme/web", "shop");
        let request = Self::request();
        PullRequest {
            id: "gid://gitlab/MergeRequest/42".into(),
            repository: shop.clone().expect("a plain name"),
            from: shop,
            merging: Merging {
                can_update_branch: false,
                ..request.merging.clone()
            },
            ..request
        }
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn put(&self, request: PullRequest) {
        let mut inner = self.inner();
        inner
            .requests
            .retain(|known| known.number != request.number);
        inner.requests.push(request);
    }

    pub fn fail_with(&self, trouble: Option<Trouble>) {
        self.inner().trouble = trouble;
    }

    pub fn leave(&self, budget: Budget) {
        self.inner().budget = Some(budget);
    }

    pub fn reads(&self) -> usize {
        self.inner().reads
    }

    pub fn changes(&self) -> Vec<PullChange> {
        self.inner().changes.clone()
    }

    pub fn created(&self) -> Vec<NewRequest> {
        self.inner().created.clone()
    }

    pub fn hold_next_read(&self) -> Sender<()> {
        let (release, held) = mpsc::channel();
        self.inner().held = Some(held);
        release
    }

    pub fn let_push(&self, login: &str) {
        self.inner().can_push.push(login.to_owned());
    }

    pub fn asked_about(&self) -> Vec<String> {
        self.inner().asked_about.clone()
    }

    pub fn lose_answers(&self) {
        self.inner().loses_answers = true;
    }

    pub fn looked_up(&self) -> Vec<String> {
        self.inner().looked_up.clone()
    }
}

impl Forge for FakeForge {
    fn serves(&self, host: &str) -> Option<Site> {
        match host {
            Self::HOST => Some(Site::GitHub),
            Self::GITLAB => Some(Site::GitLab),
            _ => None,
        }
    }

    fn find(&self, repository: &Repository, branch: &str) -> Result<Vec<Found>, Trouble> {
        let mut inner = self.inner();
        inner.looked_up.push(branch.to_owned());
        if let Some(trouble) = &inner.trouble {
            return Err(trouble.clone());
        }
        let on_branch = |request: &&PullRequest| {
            request.state == State::Open
                && request.branch == branch
                && request.repository.is_same(repository)
        };
        let found = inner
            .requests
            .iter()
            .filter(on_branch)
            .map(|request| Found {
                number: request.number,
                head: request.from.clone(),
            });
        Ok(found.collect())
    }

    fn read(&self, repository: &Repository, number: u64) -> Result<Read, Trouble> {
        let mut inner = self.inner();
        inner.reads += 1;
        if let Some(trouble) = &inner.trouble {
            return Err(trouble.clone());
        }
        let is_it = |request: &&PullRequest| {
            request.number == number && request.repository.is_same(repository)
        };
        let request = inner.requests.iter().find(is_it).cloned();
        let missing = || Trouble::Failed("There is no such pull request.".to_owned());
        let read = Read {
            request: request.ok_or_else(missing)?,
            budget: inner.budget,
        };
        let held = inner.held.take();
        drop(inner);
        if let Some(held) = held {
            held.recv().ok();
        }
        Ok(read)
    }

    fn log(&self, _: &Repository, job: u64) -> Result<String, Trouble> {
        Ok(format!(
            "job {job}\n##[error]Process completed with exit code 1.\n"
        ))
    }

    fn can_push(&self, _: &Repository, login: &str) -> Result<bool, Trouble> {
        let mut inner = self.inner();
        inner.asked_about.push(login.to_owned());
        match &inner.trouble {
            Some(trouble) => Err(trouble.clone()),
            None => Ok(inner.can_push.iter().any(|known| known == login)),
        }
    }

    fn create(&self, new: &NewRequest, _: &Repository) -> Result<u64, Trouble> {
        let mut inner = self.inner();
        if let Some(trouble) = &inner.trouble {
            return Err(trouble.clone());
        }
        inner.created.push(new.clone());
        let numbers = inner.requests.iter().map(|request| request.number);
        let number = numbers.max().unwrap_or(41) + 1;
        inner.requests.push(PullRequest {
            id: format!("PR_{number}"),
            repository: new.repository.clone(),
            number,
            title: new.title.clone(),
            text: new.text.clone(),
            is_draft: new.is_draft,
            branch: new.branch.clone(),
            from: Some(new.repository.clone()),
            base: new.base.clone(),
            ..Self::request()
        });
        match inner.loses_answers {
            true => Err(Trouble::Failed("the connection was reset".into())),
            false => Ok(number),
        }
    }

    fn change(&self, request: &PullRequest, change: &PullChange) -> Result<(), Trouble> {
        let mut inner = self.inner();
        if let Some(trouble) = &inner.trouble {
            return Err(trouble.clone());
        }
        inner.changes.push(change.clone());
        let loses_answers = inner.loses_answers;
        let mut known = inner.requests.iter_mut();
        let known = known.find(|known| known.id == request.id);
        let known = known.ok_or_else(|| Trouble::Failed("There is no such node.".to_owned()))?;
        let moved = || Trouble::Failed("Head branch was modified. Review and try again.".into());
        match change {
            PullChange::Merge { commit, .. }
            | PullChange::MergeWhenReady { commit, .. }
            | PullChange::UpdateBranch { commit }
                if *commit != known.commit =>
            {
                return Err(moved());
            }
            PullChange::Merge { .. } if !known.merging.has_queue => known.state = State::Merged,
            PullChange::Merge { .. } => known.is_queued = true,
            PullChange::MergeWhenReady { .. } => known.merging.is_waiting = true,
            PullChange::StopWaiting => {
                known.is_queued = false;
                known.merging.is_waiting = false;
            }
            PullChange::MarkAsReady => known.is_draft = false,
            PullChange::UpdateBranch { .. } => {
                known.commit = "b".repeat(40);
                known.gate = Gate::Unknown;
            }
            PullChange::Reply { thread, text } => {
                let mut threads = known.threads.iter_mut();
                if let Some(thread) = threads.find(|known| known.id == *thread) {
                    thread.comments.push(Comment {
                        author: Self::YOU.into(),
                        text: text.clone(),
                        at: Some(polar_core::now_millis()),
                        is_by_an_app: false,
                    });
                }
            }
            PullChange::Resolve { thread } => known.threads.retain(|known| known.id != *thread),
        }
        match loses_answers {
            true => Err(Trouble::Failed("the connection was reset".into())),
            false => Ok(()),
        }
    }
}
