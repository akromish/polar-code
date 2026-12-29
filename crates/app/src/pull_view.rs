use std::collections::{HashMap, HashSet};

use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, FocusHandle, FontWeight, Rgba, Role,
    ScrollHandle, SharedString, Subscription, Window, div, prelude::*, px,
};
use polar_core::pulls::{
    self, Check, Comment, Follow, Following, Next, Outcome, Proposal, PullChange, Remark,
    ReviewThread, Site, State, Step, Tone, Trouble, Verdict, WHAT_FOLLOWING_DOES,
};
use polar_core::{FileLink, PullLink, PullReport, PullRequest, age_label, now_millis};

use crate::pull_attempt::{Answer, AttemptEvent, PullAsk, PullAttempt, answered};
use crate::theme;
use crate::thread::Thread;
use crate::ui::{
    self, Folders, Icon, OpenFile, button, compact_icon_button, control, disclosure, icon_button,
    pane, quiet_icon_button,
};

mod replies;

use replies::Reply;

pub const PULL_REQUEST: &str = "Pull request";
const LOOK_AGAIN_WHILE_CHECKING: u64 = 30 * 1_000;
const LOOK_AGAIN: u64 = 60 * 1_000;
const ROW_HEIGHT: f32 = 28.;
const LOG_HEIGHT: f32 = 240.;
const COMMIT_LENGTH: usize = 7;

pub enum PullEvent {
    Ask(PullAsk),
    AddToChat(String),
    Propose(Proposal),
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Fold {
    Check(String, Option<u64>),
    Settled,
    Remark(String),
    Commits,
    Description,
}

enum Log {
    Reading,
    Text {
        text: SharedString,
        scroll: ScrollHandle,
    },
    Problem(SharedString),
}

pub struct PullView {
    thread: Entity<Thread>,
    links: Vec<PullLink>,
    following: Option<Following>,
    is_in_turn: bool,
    report: Option<PullReport>,
    problem: Option<SharedString>,
    refused: Option<SharedString>,
    refused_in: Option<String>,
    replies: HashMap<String, Reply>,
    looked_at: Option<u64>,
    is_looking: bool,
    is_asking: bool,
    is_at_work_on_it: bool,
    changing: Option<PullChange>,
    folded_over: HashSet<Fold>,
    logs: HashMap<u64, Log>,
    focus_handle: FocusHandle,
    attempt: Entity<PullAttempt>,
    _events: [Subscription; 3],
}

impl EventEmitter<PullEvent> for PullView {}

pub fn ink(tone: Tone) -> Rgba {
    match tone {
        Tone::Good => theme::success(),
        Tone::Quiet => theme::muted(),
        Tone::Notable => theme::accent(),
        Tone::Bad => theme::danger(),
    }
}

pub fn spoken(link: &PullLink) -> String {
    format!(
        "{} {}",
        link.repository.site().request_title(),
        link.label()
    )
}

fn ago(at: u64) -> String {
    match age_label(at, now_millis()).as_str() {
        "now" => "just now".to_owned(),
        age => format!("{age} ago"),
    }
}

fn under_way(change: &PullChange, site: Site) -> SharedString {
    let words = match change {
        PullChange::Merge { .. } => "Merging\u{2026}",
        PullChange::UpdateBranch { .. } => "Updating\u{2026}",
        PullChange::MergeWhenReady { .. } | PullChange::StopWaiting | PullChange::MarkAsReady => {
            return format!("Asking {}\u{2026}", site.name()).into();
        }
        PullChange::Reply { .. } => "Sending\u{2026}",
        PullChange::Resolve { .. } => "Resolving\u{2026}",
    };
    words.into()
}

fn heading(text: &'static str) -> Div {
    div()
        .pt_4()
        .pb_1()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme::muted())
        .child(text)
}

fn note(text: impl Into<SharedString>) -> Div {
    div().text_color(theme::muted()).child(text.into())
}

fn card() -> Div {
    div()
        .rounded(px(theme::CARD_RADIUS))
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface())
        .overflow_hidden()
}

fn from_the_site(id: String, text: &str) -> AnyElement {
    ui::markdown(
        SharedString::from(id),
        text.to_owned(),
        &Folders::Elsewhere(Vec::new()),
    )
}

impl PullView {
    pub fn new(thread: Entity<Thread>, cx: &mut Context<Self>) -> Self {
        let attempt = cx.new(|_| PullAttempt::default());
        let _events = [
            cx.observe(&thread, |this, _, cx| this.follow(cx)),
            cx.observe(&attempt, |_, _, cx| cx.notify()),
            cx.subscribe(&attempt, |this, _, event, cx| match event {
                AttemptEvent::Ask(ask) => cx.emit(PullEvent::Ask(ask.clone())),
                AttemptEvent::Done(report) => this.show((**report).clone()),
                AttemptEvent::Failed => this.look(false, cx),
                AttemptEvent::Told => {}
            }),
        ];
        let state = thread.read(cx).state();
        let links = state.meta().pull_requests.clone();
        let following = state.meta().following.clone();
        let is_in_turn = state.activity().is_in_turn();
        Self {
            thread,
            links,
            following,
            is_in_turn,
            report: None,
            problem: None,
            refused: None,
            refused_in: None,
            replies: HashMap::new(),
            looked_at: None,
            is_looking: false,
            is_asking: false,
            is_at_work_on_it: false,
            changing: None,
            folded_over: HashSet::new(),
            logs: HashMap::new(),
            focus_handle: cx.focus_handle(),
            attempt,
            _events,
        }
    }

    pub fn label(&self) -> SharedString {
        match self.link() {
            Some(link) => link.repository.numbered(link.number).into(),
            None => PULL_REQUEST.into(),
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus_handle, cx);
    }

    pub fn has_keyboard(&self, window: &Window, cx: &App) -> bool {
        self.focus_handle.contains_focused(window, cx)
    }

    #[cfg(test)]
    pub(crate) fn report(&self) -> Option<&PullReport> {
        self.report.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn attempt(&self) -> &Entity<PullAttempt> {
        &self.attempt
    }

    #[cfg(test)]
    pub(crate) fn refused(&self) -> Option<&SharedString> {
        self.refused.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn log(&self, job: u64) -> Option<SharedString> {
        match self.logs.get(&job)? {
            Log::Text { text, .. } => Some(text.clone()),
            Log::Reading | Log::Problem(_) => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn open_everything(&mut self, cx: &mut Context<Self>) {
        let request = self.request().cloned();
        for check in request.iter().flat_map(PullRequest::failed_checks) {
            self.toggle(Fold::Check(check.title(), check.job), cx);
        }
        for remark in request.iter().flat_map(|request| &request.remarks) {
            if !remark.wants_changes {
                self.toggle(Fold::Remark(remark.id.clone()), cx);
            }
        }
        for fold in [Fold::Settled, Fold::Commits, Fold::Description] {
            self.toggle(fold, cx);
        }
    }

    fn refuse(&mut self, problem: String) {
        self.refused = Some(problem.into());
        self.refused_in = None;
    }

    fn forget_refusal(&mut self) {
        self.refused = None;
        self.refused_in = None;
    }

    fn link(&self) -> Option<&PullLink> {
        pulls::shown(&self.links)
    }

    fn request(&self) -> Option<&PullRequest> {
        self.report.as_ref()?.request.as_ref()
    }

    fn site(&self) -> Site {
        self.link()
            .map(|link| link.repository.site())
            .unwrap_or_default()
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let state = self.thread.read(cx).state();
        let is_busy = state.is_busy();
        let is_in_turn = state.activity().is_in_turn();
        let following = &state.meta().following;
        let has_moved = is_in_turn != self.is_in_turn || *following != self.following;
        if has_moved {
            self.is_in_turn = is_in_turn;
            self.following = following.clone();
        }
        let links = &state.meta().pull_requests;
        let has_news = *links != self.links;
        if has_news {
            self.links = links.clone();
        }
        let is_done = self.is_at_work_on_it && !is_busy;
        if is_done {
            self.is_at_work_on_it = false;
        }
        if has_news {
            self.look(false, cx);
        }
        if has_news || is_done || has_moved {
            cx.notify();
        }
    }

    fn ask<T: 'static>(
        &self,
        ask: impl FnOnce(Answer<T>) -> PullAsk,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<T, String>, &mut Context<Self>) + 'static,
    ) {
        let answer = answered(cx, then);
        cx.emit(PullEvent::Ask(ask(answer)));
    }

    pub fn look(&mut self, refresh: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.is_looking, true) {
            return;
        }
        self.looked_at = Some(now_millis());
        if refresh {
            self.forget_refusal();
        }
        cx.notify();
        let ask = |answer| PullAsk::Look { refresh, answer };
        self.ask(ask, cx, |this, answer, _| {
            this.is_looking = false;
            match answer {
                Ok(report) => this.show(report),
                Err(problem) => this.problem = Some(problem.into()),
            }
        });
    }

    pub fn look_when_due(&mut self, cx: &mut Context<Self>) {
        let is_checking = self.request().is_some_and(PullRequest::is_checking);
        let wait = match is_checking {
            true => LOOK_AGAIN_WHILE_CHECKING,
            false => LOOK_AGAIN,
        };
        let is_due = |looked: u64| now_millis().saturating_sub(looked) >= wait;
        if self.looked_at.is_none_or(is_due) {
            self.look(false, cx);
        }
    }

    fn show(&mut self, report: PullReport) {
        let checks = report.request.iter().flat_map(|request| &request.checks);
        let jobs: HashSet<u64> = checks.filter_map(|check| check.job).collect();
        self.logs.retain(|job, _| jobs.contains(job));
        self.problem = None;
        self.keep_replies_of(report.request.as_ref());
        self.report = Some(report);
    }

    pub fn take_step(&mut self, step: Step, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.is_asking, true) {
            return;
        }
        self.forget_refusal();
        cx.notify();
        let ask = |answer| PullAsk::Step { step, answer };
        self.ask(ask, cx, |this, answer, cx| {
            this.is_asking = false;
            match answer {
                Ok(()) => {
                    this.is_at_work_on_it = this.thread.read(cx).state().is_busy();
                }
                Err(problem) => {
                    this.refuse(problem);
                    this.look(false, cx);
                }
            }
        });
    }

    pub fn change(&mut self, change: PullChange, cx: &mut Context<Self>) {
        if self.changing.is_some() {
            return;
        }
        self.changing = Some(change.clone());
        self.forget_refusal();
        cx.notify();
        let ask = |answer| PullAsk::Change { change, answer };
        self.ask(ask, cx, |this, answer, cx| {
            let change = this.changing.take();
            match answer {
                Ok(report) => {
                    if let Some(change) = &change {
                        this.was_sent(change, cx);
                    }
                    this.show(report);
                }
                Err(problem) => {
                    let thread = change.as_ref().and_then(PullChange::thread);
                    let thread = thread.map(str::to_owned);
                    this.refuse(problem);
                    this.refused_in = thread;
                    this.look(false, cx);
                }
            }
        });
    }

    fn followed(&self) -> Option<&Following> {
        let link = self.link()?;
        self.following
            .as_ref()
            .filter(|following| following.is_about(link))
    }

    pub(crate) fn follow_up(&mut self, how: Follow, cx: &mut Context<Self>) {
        self.forget_refusal();
        cx.notify();
        let ask = |answer| PullAsk::Follow { how, answer };
        self.ask(ask, cx, |this, answer, _| {
            if let Err(problem) = answer {
                this.refuse(problem);
            }
        });
    }

    pub fn go_on(&mut self, next: Next, cx: &mut Context<Self>) {
        let commit = self.request().map(|request| request.commit.clone());
        match (next, commit) {
            (Next::Ask(step), _) => self.take_step(step, cx),
            (Next::Push, _) => {
                self.forget_refusal();
                self.attempt.update(cx, PullAttempt::push);
            }
            (Next::MarkAsReady, _) => self.change(PullChange::MarkAsReady, cx),
            (Next::UpdateBranch, Some(commit)) => {
                self.change(PullChange::UpdateBranch { commit }, cx);
            }
            (Next::Merge, _) => {
                let proposal = self.report.as_ref().and_then(PullReport::proposal);
                if let Some(proposal) = proposal {
                    cx.emit(PullEvent::Propose(proposal));
                }
            }
            (Next::UpdateBranch, None) => {}
        }
    }

    pub(crate) fn wait_to_merge(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.request() else {
            return;
        };
        let change = match request.waits_to_merge() {
            true => PullChange::StopWaiting,
            false => PullChange::MergeWhenReady {
                method: request.first_method(),
                commit: request.commit.clone(),
            },
        };
        self.change(change, cx);
    }

    fn read_log(&mut self, job: u64, cx: &mut Context<Self>) {
        let is_known = |log: &Log| !matches!(log, Log::Problem(_));
        if self.logs.get(&job).is_some_and(is_known) {
            return;
        }
        self.logs.insert(job, Log::Reading);
        let ask = |answer| PullAsk::Log { job, answer };
        self.ask(ask, cx, move |this, answer, _| {
            let log = match answer {
                Ok(text) => {
                    let scroll = ScrollHandle::new();
                    scroll.scroll_to_bottom();
                    Log::Text {
                        text: text.into(),
                        scroll,
                    }
                }
                Err(problem) => Log::Problem(problem.into()),
            };
            this.logs.insert(job, log);
        });
    }

    fn is_open(&self, fold: &Fold, at_first: bool) -> bool {
        self.folded_over.contains(fold) != at_first
    }

    fn toggle(&mut self, fold: Fold, cx: &mut Context<Self>) {
        if let Fold::Check(_, Some(job)) = &fold
            && !self.folded_over.contains(&fold)
        {
            self.read_log(*job, cx);
        }
        if !self.folded_over.remove(&fold) {
            self.folded_over.insert(fold);
        }
        cx.notify();
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let title = match (self.request(), self.link()) {
            (Some(request), _) => format!("{} {}", request.numbered(), request.title),
            (None, Some(link)) => link.repository.numbered(link.number),
            (None, None) => PULL_REQUEST.to_owned(),
        };
        let link = self.link();
        let page = link.map(|link| {
            let site = link.repository.site().name();
            let address = link.repository.address(link.number);
            (format!("Open on {site}"), address)
        });
        ui::toolbar()
            .gap_1()
            .pl_3()
            .child(
                ui::title_text(title)
                    .flex_1()
                    .text_size(px(theme::LABEL_SIZE)),
            )
            .child(
                icon_button("look-again", Icon::Reload, "Look again")
                    .on_click(cx.listener(|this, _, _, cx| this.look(true, cx))),
            )
            .children(page.map(|(label, address)| {
                quiet_icon_button("open-pull-request", Icon::ArrowUpRight, label)
                    .flex_none()
                    .on_click(move |_, _, cx| cx.open_url(&address))
            }))
    }

    fn render_verdict(
        &self,
        request: &PullRequest,
        not_pushed: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let Verdict { says, tone, next } = request.verdict(not_pushed);
        let was_asked = self.is_asking || self.is_at_work_on_it;
        let asks = matches!(next, Some(Next::Ask(_)));
        let is_in_a_thread = |change: &PullChange| change.thread().is_some();
        let answers = self.changing.as_ref().is_some_and(is_in_a_thread);
        let waits_for = match &self.changing {
            Some(change) if !answers => Some(under_way(change, request.site())),
            _ => (was_asked && asks).then_some("The agent was asked".into()),
        };
        let pushing = self
            .attempt
            .update(cx, |attempt, cx| attempt.render_progress(cx));
        let is_free = self.changing.is_none() && waits_for.is_none() && pushing.is_none();
        let is_other = next != Some(Next::Merge);
        let merge = (is_other && request.can_be_merged()).then_some(Next::Merge);
        let is_followed = self.followed().is_some();
        let next = next.filter(|_| !(asks && is_followed));
        let steps = merge.into_iter().chain(next);
        let steps = steps.filter(|_| is_free).map(|next| {
            button(next.label(), next.label())
                .on_click(cx.listener(move |this, _, _, cx| this.go_on(next, cx)))
        });
        let read_at = self.report.as_ref().and_then(|report| report.read_at);
        let mut place = format!("{} into {}", request.branch, request.base);
        if let Some(read_at) = read_at {
            place.push_str(&format!(" \u{b7} read {}", ago(read_at)));
        }
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .min_h(px(ui::ICON_BUTTON_SIZE))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(theme::PROSE_SIZE))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(ink(tone))
                            .child(says),
                    )
                    .children(waits_for.map(|word| note(word).flex_none()))
                    .children(pushing)
                    .children(steps),
            )
            .child(note(place).text_size(px(theme::SMALL_SIZE)))
    }

    fn render_follow_up(
        &self,
        request: &PullRequest,
        not_pushed: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let followed = self.followed();
        let is_paused = followed.is_some_and(|following| !following.is_going());
        let says = match followed {
            Some(following) => following.says(request, not_pushed, self.is_in_turn),
            None => WHAT_FOLLOWING_DOES.to_owned(),
        };
        let other = match followed {
            Some(_) => Follow::Off,
            None => Follow::On,
        };
        let says = note(says)
            .flex_1()
            .min_w_0()
            .text_size(px(theme::SMALL_SIZE));
        div()
            .pt_2()
            .flex()
            .items_center()
            .gap_2()
            .child(
                ui::switch("follow-up", "Follow up", followed.is_some())
                    .on_click(cx.listener(move |this, _, _, cx| this.follow_up(other, cx))),
            )
            .child(says)
            .when(is_paused, |row| {
                row.child(
                    button("follow-again", "Go on")
                        .on_click(cx.listener(|this, _, _, cx| this.follow_up(Follow::GoOn, cx))),
                )
            })
    }

    fn render_when_ready(&self, request: &PullRequest, cx: &mut Context<Self>) -> Div {
        let on = request.waits_to_merge();
        let how = match (on, request.merging.has_queue) {
            (true, _) => format!("{} merges it by itself", request.site().name()),
            (false, true) => {
                let queue = request.site().queue();
                format!("Through the {queue} of {}", request.base)
            }
            (false, false) => format!("Method: {}", request.first_method().label()),
        };
        div()
            .pt_2()
            .flex()
            .items_center()
            .gap_2()
            .child(
                ui::switch("merge-when-ready", "Merge when ready", on)
                    .on_click(cx.listener(|this, _, _, cx| this.wait_to_merge(cx))),
            )
            .child(note(how).min_w_0().text_size(px(theme::SMALL_SIZE)))
    }

    fn render_trouble(&self, trouble: &Trouble, cx: &mut Context<Self>) -> Div {
        let place = self.thread.read(cx).place().map(|place| place.name.clone());
        let is_missing = matches!(trouble, Trouble::NotInstalled(_));
        let (advice, command) = match (trouble.remedy(), place) {
            (None, _) => (None, None),
            (Some(command), None) => (Some("Run this in a terminal:".to_owned()), Some(command)),
            (Some(_), Some(place)) if is_missing => (Some(format!("Install it on {place}.")), None),
            (Some(command), Some(place)) => (Some(format!("Run this on {place}:")), Some(command)),
        };
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .child(div().text_color(theme::danger()).child(trouble.to_string()))
            .children(advice.map(note))
            .children(command.map(|command| {
                card()
                    .px_3()
                    .py_1p5()
                    .font_family(theme::MONO_FONT)
                    .text_size(px(theme::SMALL_SIZE))
                    .child(ui::selectable_text("remedy", command, theme::selection()))
            }))
            .child(
                button("try-again", "Try again")
                    .on_click(cx.listener(|this, _, _, cx| this.look(true, cx))),
            )
    }

    fn render_check(
        &self,
        index: usize,
        check: &Check,
        is_optional: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let title = SharedString::from(check.title());
        let name = div().min_w_0().truncate().child(title.clone());
        let fold = Fold::Check(check.title(), check.job);
        let job = check.job.filter(|_| check.outcome.is_bad());
        let open = job.is_some() && self.is_open(&fold, false);
        let heading = match job {
            Some(_) => disclosure(("check", index), title.clone(), open)
                .child(name.text_color(theme::text()))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(fold.clone(), cx)))
                .into_any_element(),
            None => name.into_any_element(),
        };
        let (word, color) = match check.outcome {
            Outcome::Failed => ("failed", theme::danger()),
            Outcome::Cancelled => ("cancelled", theme::muted()),
            Outcome::Running => ("running", theme::muted()),
            Outcome::Passed => ("passed", theme::success()),
            Outcome::Skipped => ("skipped", theme::muted()),
        };
        let page = check.page().map(str::to_owned);
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .min_h(px(ROW_HEIGHT))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(heading))
                    .when(is_optional, |row| row.child(note("optional").flex_none()))
                    .child(div().flex_none().text_color(color).child(word))
                    .children(page.map(|page| {
                        let name = format!("Open {title} in the browser");
                        compact_icon_button(("check-page", index), Icon::ArrowUpRight, name)
                            .on_click(move |_, _, cx| cx.open_url(&page))
                    })),
            )
            .children(job.filter(|_| open).map(|job| self.render_log(job)))
    }

    fn render_log(&self, job: u64) -> Div {
        let body = match self.logs.get(&job) {
            Some(Log::Text { text, scroll }) if !text.is_empty() => div()
                .id(("log", job))
                .max_h(px(LOG_HEIGHT))
                .overflow_y_scroll()
                .track_scroll(scroll)
                .px_3()
                .py_2()
                .font_family(theme::MONO_FONT)
                .text_color(theme::muted())
                .child(ui::selectable_text(
                    ("log-text", job),
                    text.clone(),
                    theme::selection(),
                ))
                .into_any_element(),
            Some(Log::Problem(problem)) => div()
                .px_3()
                .py_2()
                .text_color(theme::danger())
                .child(problem.clone())
                .into_any_element(),
            Some(Log::Text { .. }) => note("The log is empty").px_3().py_2().into_any_element(),
            Some(Log::Reading) | None => note("Reading the log\u{2026}")
                .px_3()
                .py_2()
                .into_any_element(),
        };
        card().mb_2().text_size(px(theme::SMALL_SIZE)).child(body)
    }

    fn render_checks(&self, request: &PullRequest, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if request.checks.is_empty() {
            return Vec::new();
        }
        let sorted = request.sorted_checks();
        let mut rows = vec![heading("Checks").into_any_element()];
        let shown = sorted.failed.iter().chain(&sorted.running);
        for (index, check) in shown.enumerate() {
            let is_optional = request.is_optional(check);
            let row = self.render_check(index, check, is_optional, cx);
            rows.push(row.into_any_element());
        }
        if !sorted.settled.is_empty() {
            let open = self.is_open(&Fold::Settled, false);
            let says = sorted.settled_says();
            rows.push(
                disclosure("settled-checks", says.clone(), open)
                    .child(says)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle(Fold::Settled, cx)))
                    .into_any_element(),
            );
            let first = sorted.failed.len() + sorted.running.len();
            for (index, check) in sorted.settled.iter().enumerate().filter(|_| open) {
                let row = self.render_check(first + index, check, false, cx);
                rows.push(row.into_any_element());
            }
        }
        rows
    }

    fn render_comment(id: String, comment: &Comment) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(comment.author.clone()),
                    )
                    .children(comment.at.map(|at| note(ago(at)).flex_none())),
            )
            .child(from_the_site(id, &comment.text))
    }

    fn render_thread(
        &self,
        index: usize,
        thread: &ReviewThread,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let folder = &self.thread.read(cx).state().meta().working_dir;
        let link = thread.file_in(folder).map(|path| FileLink {
            path,
            line: thread.line,
        });
        let place = SharedString::from(match thread.path.is_empty() {
            true => "On the whole request".to_owned(),
            false => thread.place(),
        });
        let name = ui::title_text(place.clone());
        let place = match link {
            Some(link) => control(("thread-file", index), Role::Link, place)
                .min_w_0()
                .with_room_for_focus()
                .rounded(px(theme::SMALL_RADIUS))
                .text_color(theme::accent())
                .hover(|link| link.underline())
                .on_click(move |_, window, cx| {
                    window.dispatch_action(Box::new(OpenFile(link.clone())), cx);
                })
                .child(name)
                .into_any_element(),
            None => name.into_any_element(),
        };
        let quoted = pulls::quoted(thread);
        let comments = thread.comments.iter().enumerate().map(|(place, comment)| {
            Self::render_comment(format!("thread-{}-{place}", thread.id), comment)
        });
        card()
            .mb_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl_3()
                    .pr_1()
                    .py_1()
                    .border_b_1()
                    .border_color(theme::border())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .font_family(theme::MONO_FONT)
                            .text_size(px(theme::SMALL_SIZE))
                            .child(place),
                    )
                    .when(thread.is_outdated, |header| {
                        header.child(note("outdated").flex_none())
                    })
                    .child(
                        compact_icon_button(("quote-thread", index), Icon::Plus, "Add to chat")
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(PullEvent::AddToChat(quoted.clone()));
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .children(comments),
            )
            .children(self.render_answering(index, thread, window, cx))
            .into_any_element()
    }

    fn render_remark(&self, index: usize, remark: &Remark, cx: &mut Context<Self>) -> AnyElement {
        let Remark {
            id,
            wants_changes,
            comment,
        } = remark;
        let fold = Fold::Remark(id.clone());
        let open = self.is_open(&fold, *wants_changes);
        let first_line = comment.text.lines().find(|line| !line.trim().is_empty());
        let first_line = first_line.unwrap_or_default().trim().to_owned();
        let spoken = match wants_changes {
            true => format!("{} asks for changes", comment.author),
            false => format!("Comment by {}", comment.author),
        };
        div()
            .flex()
            .flex_col()
            .child(
                disclosure(("remark", index), spoken, open)
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme::text())
                            .child(comment.author.clone()),
                    )
                    .when(*wants_changes, |line| {
                        line.child(
                            div()
                                .flex_none()
                                .text_color(theme::accent())
                                .child("asks for changes"),
                        )
                    })
                    .when(!open, |line| {
                        line.child(div().min_w_0().truncate().child(first_line))
                    })
                    .children(comment.at.map(|at| div().flex_none().child(ago(at))))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(fold.clone(), cx))),
            )
            .when(open, |entry| {
                entry.child(
                    div()
                        .pb_2()
                        .child(from_the_site(format!("remark-{id}"), &comment.text)),
                )
            })
            .into_any_element()
    }

    fn render_comments(
        &self,
        request: &PullRequest,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if request.threads.is_empty() && request.remarks.is_empty() {
            return Vec::new();
        }
        let mut rows = vec![heading("Comments").into_any_element()];
        for (index, thread) in request.threads.iter().enumerate() {
            rows.push(self.render_thread(index, thread, window, cx));
        }
        for (index, remark) in request.remarks.iter().enumerate() {
            rows.push(self.render_remark(index, remark, cx));
        }
        rows
    }

    fn render_rest(&self, request: &PullRequest, cx: &mut Context<Self>) -> Div {
        let commits_open = self.is_open(&Fold::Commits, false);
        let text_open = self.is_open(&Fold::Description, false);
        let count = match request.commits.len() {
            1 => "1 commit".to_owned(),
            count => format!("{count} commits"),
        };
        let commits = request.commits.iter().map(|commit| {
            let short = commit.id.get(..COMMIT_LENGTH).unwrap_or(&commit.id);
            div()
                .flex()
                .gap_2()
                .py_0p5()
                .child(
                    note(short.to_owned())
                        .flex_none()
                        .font_family(theme::MONO_FONT)
                        .text_size(px(theme::SMALL_SIZE)),
                )
                .child(div().min_w_0().truncate().child(commit.headline.clone()))
        });
        div()
            .pt_4()
            .flex()
            .flex_col()
            .when(!request.commits.is_empty(), |rest| {
                rest.child(
                    disclosure("commits", count.clone(), commits_open)
                        .child(count)
                        .on_click(cx.listener(|this, _, _, cx| this.toggle(Fold::Commits, cx))),
                )
            })
            .children(commits.filter(|_| commits_open))
            .when(!request.text.trim().is_empty(), |rest| {
                rest.child(
                    disclosure("description", "Description", text_open)
                        .child("Description")
                        .on_click(cx.listener(|this, _, _, cx| this.toggle(Fold::Description, cx))),
                )
                .when(text_open, |rest| {
                    rest.child(from_the_site("description-text".to_owned(), &request.text))
                })
            })
    }

    fn render_body(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut parts = Vec::new();
        let trouble = self
            .report
            .as_ref()
            .and_then(|report| report.trouble.clone());
        let request = self.request();
        let is_told_there =
            |thread: &String| request.is_some_and(|request| request.thread(thread).is_some());
        let is_told_there = self.refused_in.as_ref().is_some_and(is_told_there);
        let refused = self.refused.iter().filter(|_| !is_told_there);
        for problem in refused.chain(&self.problem) {
            let problem = div().text_color(theme::danger()).child(problem.clone());
            parts.push(problem.pb_2().into_any_element());
        }
        let wrong = self
            .attempt
            .update(cx, |attempt, cx| attempt.render_what_went_wrong(cx));
        parts.extend(wrong.map(|wrong| div().pb_4().child(wrong).into_any_element()));
        if let Some(trouble) = &trouble {
            let trouble = self.render_trouble(trouble, cx);
            parts.push(trouble.pb_4().into_any_element());
        }
        let Some(report) = &self.report else {
            if self.problem.is_none() {
                parts.push(note("Looking\u{2026}").into_any_element());
            }
            return parts;
        };
        let Some(request) = &report.request else {
            if trouble.is_none() {
                parts.push(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child("No pull request yet")
                        .child(note(
                            "Create one under Changes, or ask the agent to open one. It shows up \
                             here once there is one for this chat's branch.",
                        ))
                        .into_any_element(),
                );
            }
            return parts;
        };
        let verdict = self.render_verdict(request, report.not_pushed, cx);
        parts.push(verdict.into_any_element());
        let is_completed = self.thread.read(cx).state().meta().is_completed();
        let is_wanted = request.can_push || self.followed().is_some();
        if request.state == State::Open && !is_completed && is_wanted {
            let row = self.render_follow_up(request, report.not_pushed, cx);
            parts.push(row.into_any_element());
        }
        if request.may_wait_to_merge() {
            parts.push(self.render_when_ready(request, cx).into_any_element());
        }
        parts.extend(self.render_checks(request, cx));
        parts.extend(self.render_comments(request, window, cx));
        parts.push(self.render_rest(request, cx).into_any_element());
        parts
    }
}

impl Render for PullView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = self.render_body(window, cx);
        pane(
            "pull-request",
            Role::Region,
            PULL_REQUEST,
            &self.focus_handle,
        )
        .size_full()
        .flex()
        .flex_col()
        .text_size(px(theme::LABEL_SIZE))
        .child(self.render_toolbar(cx))
        .child(
            div()
                .id("pull-request-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_4()
                .flex()
                .flex_col()
                .children(body),
        )
    }
}
