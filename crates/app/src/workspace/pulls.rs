use std::future::Future;
use std::time::Duration;

use gpui::{Context, Window};
use polar_core::pulls::{self, Tone};
use polar_core::{MergedChats, PullReport, ThreadId, ThreadMeta, now_millis};
use polar_engine::pulls as following;
use polar_remote::Ask;

use super::{RowStatus, Workspace};
use crate::pull_view::{Answer, PullAsk};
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
        following::look_at_what_is_due(&mut self.desk(window, cx), now_millis());
        if !window.is_window_active() {
            return;
        }
        let open = self
            .active_open()
            .filter(|open| open.panel_open && !self.quran_open);
        let Some(panel) = open.map(|open| open.panel.read(cx)) else {
            return;
        };
        let (pull, changes) = (panel.pull_shown().cloned(), panel.changes_shown().cloned());
        if let Some(view) = pull {
            view.update(cx, |view, cx| view.look_when_due(cx));
        }
        if let Some(view) = changes {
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
                PullAsk::Log { job, answer } => {
                    let job = *job;
                    pass_on(link.ask(Ask::PullLog { chat, job }).get(), answer, cx);
                }
                PullAsk::Change { change, answer } => {
                    let change = change.clone();
                    pass_on(link.ask(Ask::PullChange { chat, change }).get(), answer, cx);
                }
            };
        }
        let desk = &mut self.desk(window, cx);
        match ask {
            PullAsk::Look { refresh, answer } => {
                let answer = answer.clone();
                let told = move |report: PullReport| {
                    answer.try_send(Ok(report)).ok();
                };
                following::look(desk, id, *refresh, Some(Box::new(told)));
            }
            PullAsk::Step { step, answer } => {
                let answer = answer.clone();
                let told = move |done| {
                    answer.try_send(done).ok();
                };
                following::ask_the_agent(desk, id, *step, Box::new(told));
            }
            PullAsk::Log { job, answer } => {
                let answer = answer.clone();
                let told = move |log| {
                    answer.try_send(log).ok();
                };
                following::read_log(desk, id, *job, Box::new(told));
            }
            PullAsk::Change { change, answer } => {
                let answer = answer.clone();
                let told = move |changed| {
                    answer.try_send(changed).ok();
                };
                following::change_request(desk, id, change.clone(), Box::new(told));
            }
        }
    }
}

fn refuse(ask: &PullAsk, problem: &str) {
    let problem = problem.to_owned();
    match ask {
        PullAsk::Look { answer, .. } => answer.try_send(Err(problem)).ok(),
        PullAsk::Step { answer, .. } => answer.try_send(Err(problem)).ok(),
        PullAsk::Log { answer, .. } => answer.try_send(Err(problem)).ok(),
        PullAsk::Change { answer, .. } => answer.try_send(Err(problem)).ok(),
    };
}
