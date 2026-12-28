use std::time::Duration;

use async_channel::Sender;
use gpui::{AnyElement, Context, Div, EventEmitter, SharedString, Task, div, prelude::*, px};
use polar_core::Message;
use polar_core::pulls::{
    Attempt, Failure, Follow, NewRequest, Opening, PullChange, PullReport, Stage, Step, Words,
};

use crate::theme;
use crate::ui::{self, button};

const NOBODY_ANSWERED: &str = "There was no answer. Try again.";
pub const LOOK_AT_STAGE: Duration = Duration::from_secs(1);
const PRINTED_HEIGHT: f32 = 240.;

pub type Answer<T> = Sender<Result<T, String>>;

#[derive(Clone)]
pub enum PullAsk {
    Look {
        refresh: bool,
        answer: Answer<PullReport>,
    },
    Step {
        step: Step,
        answer: Answer<()>,
    },
    Follow {
        how: Follow,
        answer: Answer<()>,
    },
    Log {
        job: u64,
        answer: Answer<String>,
    },
    Change {
        change: PullChange,
        answer: Answer<PullReport>,
    },
    Prepare {
        base: Option<String>,
        answer: Answer<Option<Opening>>,
    },
    Draft {
        base: String,
        answer: Answer<Words>,
    },
    Open {
        new: Box<NewRequest>,
        answer: Answer<Attempt>,
    },
    Push {
        answer: Answer<Attempt>,
    },
    Stage {
        answer: Answer<Option<Stage>>,
    },
    Stop {
        answer: Answer<()>,
    },
    Tell {
        message: Message,
        answer: Answer<()>,
    },
}

pub fn answered<V: 'static, T: 'static>(
    cx: &mut Context<V>,
    then: impl FnOnce(&mut V, Result<T, String>, &mut Context<V>) + 'static,
) -> Answer<T> {
    let (answer, answered) = async_channel::bounded(1);
    cx.spawn(async move |this, cx| {
        let answer = match answered.recv().await {
            Ok(answer) => answer,
            Err(_) => Err(NOBODY_ANSWERED.to_owned()),
        };
        this.update(cx, |this, cx| {
            then(this, answer, cx);
            cx.notify();
        })
        .ok();
    })
    .detach();
    answer
}

pub enum AttemptEvent {
    Ask(PullAsk),
    Done(Box<PullReport>),
    Failed,
    Told,
}

#[derive(Default)]
pub struct PullAttempt {
    stage: Option<Stage>,
    is_stopping: bool,
    is_asking: bool,
    failure: Option<Failure>,
    problem: Option<SharedString>,
    _watch: Option<Task<()>>,
}

impl EventEmitter<AttemptEvent> for PullAttempt {}

impl PullAttempt {
    pub fn is_running(&self) -> bool {
        self.stage.is_some()
    }

    #[cfg(test)]
    pub(crate) fn failure(&self) -> Option<&Failure> {
        self.failure.as_ref()
    }

    pub fn open(&mut self, new: NewRequest, cx: &mut Context<Self>) {
        let first = match new.commit {
            Some(_) => Stage::Committing,
            None => Stage::Pushing,
        };
        let new = Box::new(new);
        self.start(first, |answer| PullAsk::Open { new, answer }, cx);
    }

    pub fn push(&mut self, cx: &mut Context<Self>) {
        self.start(Stage::Pushing, |answer| PullAsk::Push { answer }, cx);
    }

    fn start(
        &mut self,
        first: Stage,
        ask: impl FnOnce(Answer<Attempt>) -> PullAsk,
        cx: &mut Context<Self>,
    ) {
        if self.is_running() {
            return;
        }
        self.stage = Some(first);
        self.is_stopping = false;
        self.failure = None;
        self.problem = None;
        let answer = answered(cx, |this: &mut Self, answer, cx| {
            this.stage = None;
            this._watch = None;
            match answer {
                Ok(Attempt::Done(report)) => cx.emit(AttemptEvent::Done(report)),
                Ok(Attempt::Failed(failure)) => {
                    this.failure = Some(failure);
                    cx.emit(AttemptEvent::Failed);
                }
                Err(problem) => {
                    this.problem = Some(problem.into());
                    cx.emit(AttemptEvent::Failed);
                }
            }
        });
        cx.emit(AttemptEvent::Ask(ask(answer)));
        self._watch = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK_AT_STAGE).await;
                if this.update(cx, Self::look_at_stage).is_err() {
                    return;
                }
            }
        }));
        cx.notify();
    }

    fn look_at_stage(&mut self, cx: &mut Context<Self>) {
        let answer = answered(cx, |this: &mut Self, answer, _| {
            if let (Some(stage), Ok(Some(now))) = (&mut this.stage, answer) {
                *stage = now;
            }
        });
        cx.emit(AttemptEvent::Ask(PullAsk::Stage { answer }));
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if !self.is_running() || std::mem::replace(&mut self.is_stopping, true) {
            return;
        }
        let answer = answered(cx, |this: &mut Self, answer, _| {
            if answer.is_err() {
                this.is_stopping = false;
            }
        });
        cx.emit(AttemptEvent::Ask(PullAsk::Stop { answer }));
        cx.notify();
    }

    pub fn refuse(&mut self, problem: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.failure = None;
        self.problem = Some(problem.into());
        cx.notify();
    }

    pub fn forget_the_problem(&mut self, cx: &mut Context<Self>) {
        if self.problem.take().is_some() {
            cx.notify();
        }
    }

    pub fn ask_the_agent(&mut self, message: Message, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.is_asking, true) {
            return;
        }
        let answer = answered(cx, |this: &mut Self, answer, cx| {
            this.is_asking = false;
            this.problem = answer.err().map(Into::into);
            if this.problem.is_none() {
                this.failure = None;
                cx.emit(AttemptEvent::Told);
            }
        });
        cx.emit(AttemptEvent::Ask(PullAsk::Tell { message, answer }));
        cx.notify();
    }

    pub fn is_asking(&self) -> bool {
        self.is_asking
    }

    pub fn fix_with_the_agent(&mut self, cx: &mut Context<Self>) {
        if let Some(failure) = &self.failure {
            self.ask_the_agent(failure.as_a_request(), cx);
        }
    }

    pub fn render_progress(&self, cx: &mut Context<Self>) -> Option<Div> {
        let words = match self.is_stopping {
            true => "Stopping\u{2026}",
            false => self.stage?.label(),
        };
        self.stage?;
        let stop = (!self.is_stopping).then(|| {
            button("stop-attempt", "Stop").on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
        });
        Some(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap_2()
                .child(div().text_color(theme::muted()).child(words))
                .children(stop),
        )
    }

    pub fn render_what_went_wrong(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let problem = self
            .problem
            .clone()
            .map(|problem| div().text_color(theme::danger()).child(problem));
        let failure = self
            .failure
            .as_ref()
            .map(|failure| self.render_failure(failure, cx));
        (problem.is_some() || failure.is_some()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .children(problem)
                .children(failure)
                .into_any_element()
        })
    }

    fn render_failure(&self, failure: &Failure, cx: &mut Context<Self>) -> Div {
        let ink = match failure.was_stopped {
            true => theme::muted(),
            false => theme::danger(),
        };
        let said = failure.said.clone();
        let printed = (!said.trim().is_empty()).then(|| {
            div()
                .rounded(px(theme::CARD_RADIUS))
                .border_1()
                .border_color(theme::border())
                .bg(theme::surface())
                .overflow_hidden()
                .child(ui::scroll_box(
                    "printed",
                    px(PRINTED_HEIGHT),
                    div()
                        .px_3()
                        .py_2()
                        .font_family(theme::MONO_FONT)
                        .text_size(px(theme::SMALL_SIZE))
                        .text_color(theme::muted())
                        .child(ui::selectable_text(
                            "printed-text",
                            said,
                            theme::selection(),
                        )),
                ))
        });
        let fix = failure.is_for_the_agent().then(|| match self.is_asking {
            true => div()
                .text_color(theme::muted())
                .child("Asking the agent\u{2026}")
                .into_any_element(),
            false => button("fix-with-the-agent", "Fix with the agent")
                .on_click(cx.listener(|this, _, _, cx| this.fix_with_the_agent(cx)))
                .into_any_element(),
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_color(ink).child(failure.heading()))
            .children(printed)
            .children(fix.map(|fix| div().flex().child(fix)))
    }
}
