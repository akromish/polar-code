use std::future::Future;
use std::time::Duration;

use gpui::{Context, Window};
use polar_core::pulls::{self, Tone};
use polar_core::{MergedChats, ThreadId, ThreadMeta, now_millis};
use polar_engine::pulls::{self as following, Which};
use polar_remote::Ask;

use super::{RowStatus, Workspace};
use crate::pull_attempt::{Answer, PullAsk};
use crate::theme;
use crate::thread::NOT_CONNECTED;

pub(crate) const TICK: Duration = Duration::from_secs(5);

pub(super) fn row_status(meta: &ThreadMeta) -> Option<RowStatus> {
    let link = pulls::shown(&meta.pull_requests)?;
    let color = match link.tone {
        Tone::Good => theme::sidebar_success(),
        Tone::Quiet => theme::sidebar_muted(),
        Tone::Notable => theme::sidebar_accent(),
        Tone::Bad => theme::sidebar_danger(),
    };
    Some(RowStatus::new(link.label(), color).briefly(link.says.clone()))
}

fn pass_on<T: 'static>(
    reply: impl Future<Output = anyhow::Result<T>> + 'static,
    answer: &Answer<T>,
    cx: &Context<Workspace>,
) {
    let answer = answer.clone();
    cx.spawn(async move |_, _| {
        let told = reply.await.map_err(|error| format!("{error:#}"));
        answer.send(told).await.ok();
    })
    .detach();
}

fn tell<T: Send + 'static>(answer: &Answer<T>) -> following::Told<Result<T, String>> {
    let answer = answer.clone();
    Box::new(move |told| {
        answer.try_send(told).ok();
    })
}

impl Workspace {
    pub(super) fn keep_pulls_known(&self, window: &Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let looked = this.update_in(cx, |this, window, cx| this.look_at_pulls(window, cx));
                if looked.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn look_at_pulls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let desk = &mut self.desk(window, cx);
        following::look_at_what_is_due(desk, now_millis(), Which::All);
        if !window.is_window_active() {
            return;
        }
        let open = self
            .active_open()
            .filter(|open| open.panel_open && !self.quran_open);
        let Some(panel) = open.map(|open| open.panel.read(cx)) else {
            return;
        };
        if let Some(view) = panel.pull_shown().cloned() {
            view.update(cx, |view, cx| view.look_when_due(cx));
        }
    }

    pub(super) fn show_pull(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_in_panel(window, cx, |panel, _, cx| panel.open_pull(cx));
    }

    pub(super) fn choose_merged_chats(&mut self, choice: MergedChats) {
        self.merged_chats = choice;
        self.pulls.after_a_merge(choice);
        for known in &self.machines {
            drop(known.place.link.ask::<()>(Ask::AfterAMerge(choice)));
        }
    }

    pub(super) fn answer_pull(
        &mut self,
        id: &ThreadId,
        ask: &PullAsk,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(meta) = self.threads.get(id)
            && meta.machine.is_some()
        {
            let is_offline = self.is_offline(meta);
            let Some(known) = self.machine_of(id) else {
                return;
            };
            if is_offline {
                let problem = format!("{} is {NOT_CONNECTED}.", known.machine.name);
                return refuse(ask, &problem);
            }
            let (link, chat) = (&known.place.link, id.clone());
            return match ask {
                PullAsk::Look { refresh, answer } => {
                    let refresh = *refresh;
                    pass_on(link.ask(Ask::Pull { chat, refresh }).get(), answer, cx);
                }
                PullAsk::Step { step, answer } => {
                    let step = *step;
                    pass_on(link.ask(Ask::PullStep { chat, step }).get(), answer, cx);
                }
                PullAsk::Follow { how, answer } => {
                    let how = *how;
                    pass_on(link.ask(Ask::PullFollow { chat, how }).get(), answer, cx);
                }
                PullAsk::Log { job, answer } => {
                    let job = *job;
                    pass_on(link.ask(Ask::PullLog { chat, job }).get(), answer, cx);
                }
                PullAsk::Change { change, answer } => {
                    let change = change.clone();
                    pass_on(link.ask(Ask::PullChange { chat, change }).get(), answer, cx);
                }
                PullAsk::Prepare { base, answer } => {
                    let base = base.clone();
                    pass_on(link.ask(Ask::PullOpening { chat, base }).get(), answer, cx);
                }
                PullAsk::Draft { base, answer } => {
                    let base = base.clone();
                    pass_on(link.ask(Ask::PullDraft { chat, base }).get(), answer, cx);
                }
                PullAsk::Open { new, answer } => {
                    let new = (**new).clone();
                    pass_on(link.ask(Ask::PullOpen { chat, new }).get(), answer, cx);
                }
                PullAsk::Push { answer } => {
                    pass_on(link.ask(Ask::PullPush(chat)).get(), answer, cx);
                }
                PullAsk::Stage { answer } => {
                    pass_on(link.ask(Ask::PullStage(chat)).get(), answer, cx);
                }
                PullAsk::Stop { answer } => {
                    pass_on(link.ask(Ask::PullStop(chat)).get(), answer, cx);
                }
                PullAsk::Tell { message, answer } => {
                    let message = message.clone();
                    pass_on(link.ask(Ask::PullTell { chat, message }).get(), answer, cx);
                }
            };
        }
        let desk = &mut self.desk(window, cx);
        match ask {
            PullAsk::Look { refresh, answer } => {
                let told = tell(answer);
                let told = Box::new(move |report| told(Ok(report)));
                following::look(desk, id, *refresh, Some(told));
            }
            PullAsk::Step { step, answer } => {
                following::ask_the_agent(desk, id, *step, tell(answer));
            }
            PullAsk::Follow { how, answer } => tell(answer)(following::follow(desk, id, *how)),
            PullAsk::Log { job, answer } => following::read_log(desk, id, *job, tell(answer)),
            PullAsk::Change { change, answer } => {
                following::change_request(desk, id, change.clone(), tell(answer));
            }
            PullAsk::Prepare { base, answer } => {
                following::prepare(desk, id, base.clone(), tell(answer));
            }
            PullAsk::Draft { base, answer } => {
                following::draft(desk, id, base.clone(), tell(answer));
            }
            PullAsk::Open { new, answer } => {
                following::open_request(desk, id, (**new).clone(), tell(answer));
            }
            PullAsk::Push { answer } => following::push(desk, id, tell(answer)),
            PullAsk::Stage { answer } => tell(answer)(Ok(following::stage(desk, id))),
            PullAsk::Stop { answer } => {
                following::stop(desk, id);
                tell(answer)(Ok(()));
            }
            PullAsk::Tell { message, answer } => {
                following::tell(desk, id, message.clone(), tell(answer));
            }
        }
    }
}

fn refuse(ask: &PullAsk, problem: &str) {
    let problem = problem.to_owned();
    match ask {
        PullAsk::Look { answer, .. } => answer.try_send(Err(problem)).ok(),
        PullAsk::Step { answer, .. } => answer.try_send(Err(problem)).ok(),
        PullAsk::Follow { answer, .. } => answer.try_send(Err(problem)).ok(),
        PullAsk::Log { answer, .. } => answer.try_send(Err(problem)).ok(),
        PullAsk::Change { answer, .. } => answer.try_send(Err(problem)).ok(),
        PullAsk::Prepare { answer, .. } => answer.try_send(Err(problem)).ok(),
        PullAsk::Draft { answer, .. } => answer.try_send(Err(problem)).ok(),
        PullAsk::Open { answer, .. } => answer.try_send(Err(problem)).ok(),
        PullAsk::Push { answer } => answer.try_send(Err(problem)).ok(),
        PullAsk::Stage { answer } => answer.try_send(Err(problem)).ok(),
        PullAsk::Stop { answer } => answer.try_send(Err(problem)).ok(),
        PullAsk::Tell { answer, .. } => answer.try_send(Err(problem)).ok(),
    };
}
