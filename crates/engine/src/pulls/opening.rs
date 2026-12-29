use std::sync::{Arc, Mutex, PoisonError};

use polar_core::pulls::{
    self, Attempt, Checkout, Failure, NewRequest, Opening, PullLink, PullReport, Said, Stage,
    State, Tone, Trouble, Words, prompt_for,
};
use polar_core::{Cancel, Environment, Message, Model, ThreadId, now_millis};
use polar_forge::Forge;
use polar_mcp::{Call, NewPullRequest, ToolOutput};

use super::{AFTER_A_PUSH, Errand, Looked, Told, errand, hand_over, settle};
use crate::office::{Office, writer_for};

const DELETED: &str = "This chat has been deleted.";

#[derive(Clone)]
pub(super) struct Job {
    cancel: Cancel,
    stage: Arc<Mutex<Stage>>,
}

impl Job {
    fn new(stage: Stage) -> Self {
        Self {
            cancel: Cancel::default(),
            stage: Arc::new(Mutex::new(stage)),
        }
    }

    pub(super) fn cancel(&self) {
        self.cancel.cancel();
    }

    fn is_at(&self, stage: Stage) {
        *self.stage.lock().unwrap_or_else(PoisonError::into_inner) = stage;
    }
}

struct Carried {
    attempt: Attempt,
    was_there: bool,
}

type Decide = Box<dyn FnOnce(&Opening) -> Result<NewRequest, String> + Send>;

enum Task {
    Open {
        base: Option<String>,
        decide: Decide,
    },
    Push,
}

struct Worker {
    errand: Errand,
    job: Job,
    environment: Environment,
}

struct Refused(Result<Failure, String>);

impl From<Failure> for Refused {
    fn from(failure: Failure) -> Self {
        Self(Ok(failure))
    }
}

impl From<&str> for Refused {
    fn from(problem: &str) -> Self {
        Self(Err(problem.to_owned()))
    }
}

impl From<String> for Refused {
    fn from(problem: String) -> Self {
        Self(Err(problem))
    }
}

fn open_one(forge: &dyn Forge, opening: &Opening) -> Result<Option<u64>, Trouble> {
    let found = forge.find(&opening.repository, &opening.branch)?;
    let is_ours = |head: &polar_core::Repository| head.is_same(&opening.from);
    Ok(found
        .into_iter()
        .find(|open| open.head.as_ref().is_some_and(is_ours))
        .map(|open| open.number))
}

impl Errand {
    fn checkout_on_a_site(&self) -> Result<Checkout, String> {
        let checkout = self
            .checkout()
            .ok_or("The chat's folder is not there, or is not in a git repository.")?;
        match checkout.repositories.is_empty() {
            true => Err(Trouble::NoRepository.to_string()),
            false => Ok(checkout),
        }
    }

    fn opening(&self, checkout: &Checkout, base: Option<&str>) -> Result<Option<Opening>, String> {
        checkout
            .opening(self.is_alone, self.started_from.as_deref(), base)
            .map_err(|error| format!("{error:#}"))
    }
}

impl Worker {
    fn run(self, task: Task) -> Result<(Looked, bool), Refused> {
        let checkout = self.errand.checkout_on_a_site()?;
        let (new, opening) = match task {
            Task::Push => {
                let link = pulls::shown(&self.errand.links);
                let link = link.ok_or("This chat has no pull request.")?;
                if checkout.name_there() != Some(&link.branch) {
                    return Err(format!(
                        "Nothing was pushed, because {} is not what is checked out here now.",
                        link.branch
                    )
                    .into());
                }
                self.push(&checkout)?;
                return Ok((self.errand.run(), false));
            }
            Task::Open { base, decide } => {
                let opening = self.errand.opening(&checkout, base.as_deref())?;
                let opening = opening.ok_or_else(|| {
                    "There is nothing to open a pull request for yet: no commit and no changed \
                     file."
                        .to_owned()
                })?;
                (decide(&opening)?, opening)
            }
        };
        let forge = self.errand.forge.clone();
        let found = open_one(&*forge, &opening).map_err(|trouble| trouble.to_string())?;
        if let Some(commit) = &new.commit {
            self.job.is_at(Stage::Committing);
            checkout.commit(commit, &self.environment, &self.job.cancel)?;
        }
        self.push(&checkout)?;
        if self.job.cancel.is_cancelled() {
            return Err(Failure::stopped(Stage::Creating).into());
        }
        let number = match found {
            Some(number) => number,
            None => {
                self.job.is_at(Stage::Creating);
                forge.create(&new, &opening.from).or_else(|trouble| {
                    let found = open_one(&*forge, &opening).ok().flatten();
                    found.ok_or_else(|| Failure::new(Stage::Creating, trouble.to_string()))
                })?
            }
        };
        let mut errand = self.errand;
        if !errand
            .links
            .iter()
            .any(|link| link.is(&new.repository, number))
        {
            errand.links.push(PullLink {
                repository: new.repository,
                number,
                branch: new.branch,
                state: State::Open,
                says: String::new(),
                tone: Tone::Quiet,
            });
        }
        Ok((errand.run(), found.is_some()))
    }

    fn push(&self, checkout: &Checkout) -> Result<(), Failure> {
        self.job.is_at(Stage::Pushing);
        checkout.push(&self.environment, &self.job.cancel)
    }
}

fn is_worked_in(office: &dyn Office, id: &ThreadId) -> bool {
    let folder = office.meta_of(id).map(|meta| meta.working_dir.as_path());
    folder.is_ok_and(|folder| {
        let mut chats = office.chats().iter();
        chats.any(|meta| meta.working_dir == folder && office.activity(&meta.id).is_in_turn())
    })
}

fn carry(office: &mut dyn Office, id: &ThreadId, task: Task, told: Told<Result<Carried, String>>) {
    let Some(errand) = errand(office, id, true) else {
        return told(Err(DELETED.to_owned()));
    };
    let pulls = office.pulls();
    let environment = pulls.environment.clone();
    let known = pulls.known.entry(id.clone()).or_default();
    if known.job.is_some() {
        return told(Err("This chat's branch is already on its way.".to_owned()));
    }
    let job = Job::new(match &task {
        Task::Open { .. } => Stage::Committing,
        Task::Push => Stage::Pushing,
    });
    known.job = Some(job.clone());
    let id = id.clone();
    office.in_background(Box::new(move || {
        let worker = Worker {
            errand,
            job,
            environment: environment(),
        };
        let done = worker.run(task);
        Box::new(move |office: &mut dyn Office| {
            if let Some(known) = office.pulls().known.get_mut(&id) {
                known.job = None;
            }
            told(match done {
                Ok((mut looked, was_there)) => {
                    let report = looked.report.clone();
                    looked.number = office.pulls().begin();
                    settle(office, &id, looked, false);
                    if let Some(known) = office.pulls().known.get_mut(&id) {
                        known.again_at = Some(now_millis() + AFTER_A_PUSH);
                    }
                    Ok(Carried {
                        attempt: Attempt::Done(Box::new(report)),
                        was_there,
                    })
                }
                Err(Refused(Ok(failure))) => Ok(Carried {
                    attempt: Attempt::Failed(failure),
                    was_there: false,
                }),
                Err(Refused(Err(problem))) => Err(problem),
            });
        })
    }));
}

pub fn open_request(
    office: &mut dyn Office,
    id: &ThreadId,
    new: NewRequest,
    told: Told<Result<Attempt, String>>,
) {
    if new.commit.is_some() && is_worked_in(office, id) {
        let problem = "Nothing was committed, because the agent is still working in this folder. \
                       Wait until it is done, or stop it.";
        return told(Err(problem.to_owned()));
    }
    let base = Some(new.base.clone());
    let decide = Box::new(move |opening: &Opening| opening.accepts(&new).map(|()| new));
    let told = Box::new(move |done: Result<Carried, String>| told(done.map(|it| it.attempt)));
    carry(office, id, Task::Open { base, decide }, told);
}

pub fn push(office: &mut dyn Office, id: &ThreadId, told: Told<Result<Attempt, String>>) {
    let told = Box::new(move |done: Result<Carried, String>| told(done.map(|it| it.attempt)));
    carry(office, id, Task::Push, told);
}

pub fn stage(office: &mut dyn Office, id: &ThreadId) -> Option<Stage> {
    let job = office.pulls().known.get(id)?.job.as_ref()?;
    let stage = job.stage.lock().unwrap_or_else(PoisonError::into_inner);
    Some(*stage)
}

pub fn stop(office: &mut dyn Office, id: &ThreadId) {
    let known = office.pulls().known.get(id);
    if let Some(job) = known.and_then(|known| known.job.as_ref()) {
        job.cancel();
    }
}

pub fn prepare(
    office: &mut dyn Office,
    id: &ThreadId,
    base: Option<String>,
    told: Told<Result<Option<Opening>, String>>,
) {
    let Some(errand) = errand(office, id, false) else {
        return told(Err(DELETED.to_owned()));
    };
    office.in_background(Box::new(move || {
        let opening = match errand.checkout() {
            Some(checkout) => errand.opening(&checkout, base.as_deref()),
            None => Ok(None),
        };
        let is_open = |opening: &Opening| {
            let mut links = errand.links.iter();
            links.any(|link| link.is_open() && link.branch == opening.branch)
        };
        let opening = opening.map(|found| found.filter(|opening| !is_open(opening)));
        Box::new(move |_: &mut dyn Office| told(opening))
    }));
}

pub fn draft(
    office: &mut dyn Office,
    id: &ThreadId,
    base: String,
    told: Told<Result<Words, String>>,
) {
    let Some(errand) = errand(office, id, false) else {
        return told(Err(DELETED.to_owned()));
    };
    let Ok(meta) = office.meta_of(id) else {
        return told(Err(DELETED.to_owned()));
    };
    let title = meta.title.clone();
    let writer = writer_for(office, meta).map(|(harness, choice)| {
        let models = office.models().get(&harness.id());
        let is_it = |model: &&Model| model.id == choice.model;
        let known = models.and_then(|models| models.iter().find(is_it));
        let name = known.map_or_else(|| choice.model.clone(), |model| model.name.clone());
        (harness, choice, name)
    });
    let said = office
        .state(id)
        .map(|state| Said::of(state.transcript().items()));
    let (store, id) = (office.store().clone(), id.clone());
    office.in_background(Box::new(move || {
        let checkout = errand.checkout();
        let template = checkout.as_ref().and_then(Checkout::template);
        let written = writer.and_then(|(harness, model, name)| {
            let checkout = checkout.as_ref()?;
            let opening = errand.opening(checkout, Some(&base)).ok()??;
            let material = checkout.material(&opening).ok()?;
            let said = said.unwrap_or_else(|| Said::of(&store.load_items(&id).unwrap_or_default()));
            let prompt = prompt_for(model, &opening, &material, &said);
            Words::from_reply(&harness.complete(&prompt).ok()?, &name)
        });
        let words = written.unwrap_or_else(|| Words::without_a_model(&title, template));
        Box::new(move |_: &mut dyn Office| told(Ok(words)))
    }));
}

pub fn tell(
    office: &mut dyn Office,
    id: &ThreadId,
    message: Message,
    told: Told<Result<(), String>>,
) {
    let sent = hand_over(office, id, message);
    told(sent);
}

pub(super) fn open_for_agent(
    office: &mut dyn Office,
    call: Call,
    id: &ThreadId,
    wish: NewPullRequest,
) {
    let base = wish.base.clone();
    let decide = Box::new(move |opening: &Opening| {
        let new = NewRequest {
            repository: opening.repository.clone(),
            branch: opening.branch.clone(),
            base: wish.base.unwrap_or_else(|| opening.base.clone()),
            title: wish.title,
            text: wish.text,
            is_draft: wish.is_draft,
            commit: None,
        };
        opening.accepts_from_agent(&new).map(|()| new)
    });
    let told = Box::new(move |done: Result<Carried, String>| {
        call.answer(match done {
            Ok(Carried {
                attempt: Attempt::Done(report),
                was_there,
            }) => ToolOutput::text(what_was_opened(&report, was_there)),
            Ok(Carried {
                attempt: Attempt::Failed(failure),
                ..
            }) => ToolOutput::error(format!("{}\n{}", failure.heading(), failure.said)),
            Err(problem) => ToolOutput::error(problem),
        });
    });
    carry(office, id, Task::Open { base, decide }, told);
}

fn what_was_opened(report: &PullReport, was_there: bool) -> String {
    let Some(request) = &report.request else {
        return "It is open, but it could not be read back yet.".to_owned();
    };
    let (number, address, base) = (request.numbered(), request.address(), &request.base);
    let mut told = match was_there {
        true => format!(
            "This branch already has a {}, {number} into {base}: {address}. The branch was \
             pushed. Its title and text were left as they are.",
            request.site().request()
        ),
        false => format!("Opened {number} into {base}: {address}"),
    };
    for warning in report.warnings() {
        told.push(' ');
        told.push_str(&warning);
    }
    told
}
