use std::path::PathBuf;

use gpui::{AppContext as _, Context, Div, Task, Window, div, prelude::*};
use polar_core::{Cancel, Luggage, Message, ThreadMeta, paths};
use polar_remote::{Bring, take_along};

use super::{Question, Workspace};
use crate::home_view::FromHere;
use crate::thread::NOT_CONNECTED;
use crate::ui::switch;

const MOST_NAMED: usize = 12;

pub(super) struct Packing {
    pub(super) meta: ThreadMeta,
    message: Message,
    from: FromHere,
    bring: Bring,
}

pub(super) struct Copying {
    cancel: Cancel,
    _work: Task<()>,
}

impl Packing {
    fn machine(&self) -> &str {
        self.meta.machine.as_deref().unwrap_or_default()
    }

    fn files(&self) -> &[PathBuf] {
        match self.from.is_there {
            true => &[],
            false => &self.bring.luggage.included,
        }
    }

    fn has_something_to_ask(&self) -> bool {
        !self.bring.luggage.changed.is_empty() || !self.files().is_empty()
    }

    pub(super) fn question(&self) -> String {
        format!("Send {} to {}?", self.bring.luggage.name, self.machine())
    }

    pub(super) fn consequence(&self) -> String {
        let machine = self.machine();
        match self.from.is_there {
            true => format!(
                "{machine} gets the commits it lacks, and the chat starts in a new worktree. The \
                 copy there is not touched."
            ),
            false => format!("{machine} gets a copy with its commits."),
        }
    }

    pub(super) fn more(&self) -> Vec<String> {
        let luggage = &self.bring.luggage;
        let changed = &luggage.changed;
        let count = match changed.len() {
            1 => "1 file has".to_owned(),
            count => format!("{count} files have"),
        };
        let submodules = luggage.has_submodules && !self.from.is_there;
        [
            (!changed.is_empty()).then(|| {
                format!(
                    "{count} changes that are not committed: {}.",
                    named(changed)
                )
            }),
            (!self.files().is_empty()).then(|| {
                format!(
                    "Its .worktreeinclude names files that git ignores: {}. They can hold \
                     passwords and keys.",
                    named(self.files())
                )
            }),
            submodules.then(|| "Its submodules are not copied.".to_owned()),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

fn named(files: &[PathBuf]) -> String {
    let shown = files.iter().take(MOST_NAMED);
    let mut names: Vec<String> = shown.map(|file| file.display().to_string()).collect();
    if files.len() > MOST_NAMED {
        names.push(format!("and {} more", files.len() - MOST_NAMED));
    }
    names.join(", ")
}

impl Workspace {
    pub(super) fn pack(
        &mut self,
        meta: ThreadMeta,
        message: Message,
        from: FromHere,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let name = paths::file_name(&from.folder);
        self.home.update(cx, |home, cx| {
            home.starting(format!("Looking at {name}\u{2026}").into(), cx)
        });
        let folder = from.folder.clone();
        let looked = cx.background_spawn(async move { Luggage::of(&folder) });
        cx.spawn_in(window, async move |this, cx| {
            let luggage = looked.await;
            this.update_in(cx, |this, window, cx| {
                let luggage = match luggage {
                    Ok(luggage) => luggage,
                    Err(error) => return this.not_started(format!("{error:#}"), cx),
                };
                let packing = Packing {
                    bring: Bring {
                        luggage,
                        with_changes: false,
                        with_files: !from.is_there,
                    },
                    meta,
                    message,
                    from,
                };
                if !packing.has_something_to_ask() {
                    return this.send_along(packing, window, cx);
                }
                if this.asking.is_some() || this.dialog.is_some() {
                    return this.home.update(cx, |home, cx| home.given_up(cx));
                }
                this.ask(Question::Bring(Box::new(packing)), window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn not_started(&self, problem: String, cx: &mut Context<Self>) {
        self.home
            .update(cx, |home, cx| home.failed(problem.into(), cx));
    }

    pub(super) fn send_along(&mut self, packing: Packing, window: &Window, cx: &mut Context<Self>) {
        let machine = packing.machine().to_owned();
        let Some(known) = self.machine(&machine).filter(|known| known.is_online()) else {
            return self.not_started(format!("{machine} is {NOT_CONNECTED} right now."), cx);
        };
        let Packing {
            mut meta,
            message,
            from,
            bring,
        } = packing;
        let link = known.place.link.clone();
        let route = self.set_up.route(&known.place.ssh);
        let cancel = Cancel::default();
        let doing = match from.is_there {
            true => format!("Sending {} to {machine}\u{2026}", bring.luggage.name),
            false => format!("Copying {} to {machine}\u{2026}", bring.luggage.name),
        };
        self.home.update(cx, |home, cx| {
            home.copying(doing.into(), cancel.clone(), cx)
        });
        let copied = cx.background_spawn({
            let (chat, base, cancel) = (meta.id.clone(), from.base.clone(), cancel.clone());
            async move { take_along(&link, &route, &base, &chat, &bring, &cancel).await }
        });
        let work = cx.spawn_in(window, async move |this, cx| {
            let copied = copied.await;
            this.update_in(cx, |this, window, cx| {
                match copied {
                    Ok(arrived) => {
                        arrived.settle(&mut meta, &from.base);
                        this.home
                            .update(cx, |home, cx| home.copied(&machine, &arrived.repo, cx));
                        this.start_there(&machine, meta, message, window, cx);
                    }
                    Err(error) => this.not_started(format!("{error:#}"), cx),
                }
                cx.notify();
            })
            .ok();
        });
        self.copying = Some(Copying {
            cancel,
            _work: work,
        });
    }

    pub(super) fn stop_copying(&mut self, cx: &mut Context<Self>) {
        if let Some(copying) = self.copying.take() {
            copying.cancel.cancel();
        }
        self.home.update(cx, |home, cx| home.given_up(cx));
    }

    pub(super) fn change_packing(
        &mut self,
        change: impl FnOnce(&mut Bring),
        cx: &mut Context<Self>,
    ) {
        if let Some(Question::Bring(packing)) = &mut self.asking {
            change(&mut packing.bring);
            cx.notify();
        }
    }

    pub(super) fn render_packing(&self, packing: &Packing, cx: &mut Context<Self>) -> Div {
        let Bring {
            luggage,
            with_changes,
            with_files,
        } = &packing.bring;
        let (with_changes, with_files) = (*with_changes, *with_files);
        let changes = (!luggage.changed.is_empty()).then(|| {
            switch("send-changes", "Send the uncommitted changes", with_changes).on_click(
                cx.listener(|this, _, _, cx| {
                    this.change_packing(|bring| bring.with_changes = !bring.with_changes, cx)
                }),
            )
        });
        let files = (!packing.files().is_empty()).then(|| {
            switch("send-files", "Send the ignored files", with_files).on_click(cx.listener(
                |this, _, _, cx| {
                    this.change_packing(|bring| bring.with_files = !bring.with_files, cx)
                },
            ))
        });
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .children(changes)
            .children(files)
    }

    #[cfg(test)]
    pub(crate) fn is_asking_what_to_send(&self) -> bool {
        matches!(self.asking, Some(Question::Bring(_)))
    }

    #[cfg(test)]
    pub(crate) fn send_changes_too(&mut self, cx: &mut Context<Self>) {
        self.change_packing(|bring| bring.with_changes = true, cx);
    }
}
