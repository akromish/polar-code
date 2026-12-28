use std::path::PathBuf;

use anyhow::{Context as _, Result};
use gpui::{AppContext as _, Context, SharedString, Window};
use polar_core::moving::{self, Arrival};
use polar_core::{ThreadId, ThreadMeta, paths};
use polar_engine::office;
use polar_remote::wire::LetGo;
use polar_remote::{Ask, End, Journey, Moved};

use super::{Question, Workspace};
use crate::home_view::THIS_MAC;
use crate::thread_view::{Destination, Moves, machine_in_words};

struct Folders {
    base: PathBuf,
    own: PathBuf,
}

impl Workspace {
    pub(super) fn moves_of(&self, id: &ThreadId) -> Moves {
        let Some(meta) = self.threads.get(id).filter(|_| !self.machines.is_empty()) else {
            return Moves::default();
        };
        let here = Destination {
            name: None,
            label: THIS_MAC.into(),
            problem: None,
            lacks: self.lacks_harness_of(meta, None),
        };
        let others = self.machines.iter().map(|known| {
            let name = known.machine.name.clone();
            Destination {
                label: name.clone().into(),
                problem: known.waiting(),
                lacks: self.lacks_harness_of(meta, Some(&name)),
                name: Some(name),
            }
        });
        let mut places: Vec<Destination> = std::iter::once(here).chain(others).collect();
        places.sort_by(|one, other| one.name.cmp(&other.name));
        Moves {
            places,
            moving_to: self
                .moving
                .get(id)
                .map(|to| machine_in_words(to.as_deref())),
        }
    }

    pub(super) fn lacks_harness_of(
        &self,
        meta: &ThreadMeta,
        on: Option<&str>,
    ) -> Option<SharedString> {
        let harnesses = match on {
            None => &self.harnesses,
            Some(name) => &self.machine(name)?.harnesses,
        };
        if harnesses.get(&meta.harness).is_some() {
            return None;
        }
        let known = self
            .harnesses_of(meta)
            .and_then(|known| known.get(&meta.harness));
        let name = known.map_or(meta.harness.to_string(), |known| known.name().to_owned());
        Some(format!("{name} is not installed there").into())
    }

    pub(crate) fn ask_to_move(
        &mut self,
        id: &ThreadId,
        to: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialog.is_some() || self.asking.is_some() || self.moving.contains_key(id) {
            return;
        }
        match self.may_move(id, to.as_deref(), window, cx) {
            Ok(()) => {
                let question = Question::Move {
                    chat: id.clone(),
                    to,
                };
                self.ask(question, window, cx);
            }
            Err(error) => {
                self.problem = Some(format!("This chat cannot move now. {error:#}").into());
                cx.notify();
            }
        }
    }

    fn may_move(
        &mut self,
        id: &ThreadId,
        to: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let places = self.moves_of(id).places;
        let place = places.iter().find(|place| place.name.as_deref() == to);
        let place = place.context("That machine was removed.")?;
        if let Some(problem) = &place.problem {
            anyhow::bail!("{}: {problem}", place.label);
        }
        let meta = self.threads.get(id).context("It has been deleted.")?;
        if self.is_offline(meta) {
            anyhow::bail!("The machine it is on cannot be reached.");
        }
        if meta.machine.is_none() {
            return office::ready_to_move(&self.desk(window, cx), id).map(drop);
        }
        let thread = self.open.get(id).map(|open| open.thread.read(cx));
        moving::may_leave(meta, thread.map(|thread| thread.state()))
    }

    fn end_at(&self, machine: Option<&str>) -> Option<(End, Folders)> {
        match machine {
            None => {
                let folders = Folders {
                    base: self.base.clone().unwrap_or(self.chat_folders.clone()),
                    own: self.chat_folders.clone(),
                };
                Some((End::Here(self.store.clone()), folders))
            }
            Some(name) => {
                let known = self.machine(name)?;
                let link = known.place.link.clone();
                let folders = Folders {
                    base: known.folder.clone(),
                    own: paths::chat_folders_in(&known.place.home),
                };
                Some((End::There(link), folders))
            }
        }
    }

    pub(super) fn move_chat(
        &mut self,
        id: ThreadId,
        to: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_current(window, cx);
        cx.notify();
        let Some(meta) = self.threads.get(&id).cloned() else {
            return;
        };
        let from = self.end_at(meta.machine.as_deref());
        let (Some((from, _)), Some((end, folders))) = (from, self.end_at(to.as_deref())) else {
            self.problem = Some("That machine was removed.".into());
            return;
        };
        let journey = Journey {
            arrival: Arrival {
                chat: ThreadId::generate(),
                base: folders.base,
                own_folders: folders.own,
                repo: None,
                from: meta.machine.clone(),
                to: to.clone(),
            },
            meta: meta.clone(),
            from,
            to: end,
        };
        self.moving.insert(id.clone(), to.clone());
        let travelled = cx.background_spawn(journey.travel());
        cx.spawn_in(window, async move |this, cx| {
            let travelled = travelled.await;
            let landed = this.update_in(cx, |this, window, cx| match travelled {
                Ok(arrived) => Some(this.arrived(&meta, to, arrived, window, cx)),
                Err(error) => {
                    this.moving.remove(&id);
                    let place = machine_in_words(to.as_deref());
                    this.problem = Some(
                        format!("Could not move \"{}\" to {place}. {error:#}", meta.title).into(),
                    );
                    cx.notify();
                    None
                }
            });
            let Ok(Some((landed, last_item))) = landed else {
                return;
            };
            let asked = this.update_in(cx, |this, window, cx| {
                this.let_go(&meta, &last_item, window, cx)
            });
            let Ok(asked) = asked else {
                return;
            };
            let gone = asked.await;
            this.update_in(cx, |this, window, cx| {
                this.moving.remove(&id);
                this.left(&meta, &landed, gone, window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn arrived(
        &mut self,
        left: &ThreadMeta,
        to: Option<String>,
        arrived: Moved,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (ThreadMeta, String) {
        let landed = ThreadMeta {
            machine: to,
            ..*arrived.landed.meta
        };
        if self.threads.get(&landed.id).is_none() {
            self.threads.add(landed.clone());
        }
        let problems = arrived.landed.problems;
        if !problems.is_empty() {
            self.problem = Some(problems.join(" ").into());
        }
        self.go_on_in(&left.id, &landed.id, window, cx);
        (landed, arrived.last_item)
    }

    fn go_on_in(
        &mut self,
        from: &ThreadId,
        to: &ThreadId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let has_draft = self.open.get(from).is_some_and(|open| {
            let input = open.view.read(cx).input();
            input.read(cx).has_draft(cx)
        });
        if has_draft && self.ensure_open(to, window, cx).is_ok() {
            let input_of = |id: &ThreadId| Some(self.open.get(id)?.view.read(cx).input());
            if let (Some(old), Some(new)) = (input_of(from), input_of(to)) {
                let message = old.read(cx).message(cx);
                new.update(cx, |input, cx| input.put_back(message, window, cx));
                old.update(cx, |input, cx| input.clear(window, cx));
            }
        }
        if self.active.as_ref() == Some(from) {
            self.select(to.clone(), window, cx);
        }
        cx.notify();
    }

    fn let_go(
        &mut self,
        left: &ThreadMeta,
        last_item: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Task<Result<LetGo>> {
        let id = &left.id;
        if left.machine.is_some() {
            let Some(known) = self.machine_of(id) else {
                return gpui::Task::ready(Err(anyhow::anyhow!("The machine was removed.")));
            };
            let reply = known.place.link.ask::<LetGo>(Ask::LetGo {
                chat: id.clone(),
                last_item: last_item.to_owned(),
            });
            return cx.background_spawn(reply.get());
        }
        let gone = office::may_let_go(&self.desk(window, cx), id, last_item);
        if gone.is_ok() {
            let worktree = moving::worktree_left_by(id, self.threads.here());
            self.delete(id.clone(), worktree, window, cx);
        }
        gpui::Task::ready(Ok(gone.map_err(|error| format!("{error:#}"))))
    }

    fn left(
        &mut self,
        left: &ThreadMeta,
        landed: &ThreadMeta,
        gone: Result<LetGo>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = &left.title;
        match gone {
            Ok(Ok(())) => {
                if left.machine.is_some() && self.threads.get(&left.id).is_some() {
                    self.forget_chat(&left.id, window, cx);
                }
            }
            Ok(Err(reason)) => {
                self.problem = Some(format!("\"{title}\" was not moved. {reason}").into());
                self.go_on_in(&landed.id, &left.id, window, cx);
                self.forget_chat(&landed.id, window, cx);
                if let Some((end, _)) = self.end_at(landed.machine.as_deref()) {
                    let chat = landed.id.clone();
                    cx.background_spawn(async move { end.forget(chat).await.ok() })
                        .detach();
                }
            }
            Err(error) => {
                let (to, from) = (
                    machine_in_words(landed.machine.as_deref()),
                    machine_in_words(left.machine.as_deref()),
                );
                self.problem = Some(
                    format!(
                        "\"{title}\" is on {to} now, but it may still be on {from} too. {error:#}"
                    )
                    .into(),
                );
            }
        }
    }
}
