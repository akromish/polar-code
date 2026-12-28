use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    AppContext as _, Context, Div, IntoElement as _, ParentElement as _, Styled as _, Task,
};
use gpui::{SharedString, div, px};
use polar_core::pulls::{self, PullStart, Repository};
use polar_remote::Ask;

use super::HomeView;
use crate::theme;
use crate::ui::switch;

pub type FindStart =
    Arc<dyn Fn(&Path, &Repository, u64) -> Result<PullStart, String> + Send + Sync>;

pub(super) type Named = (Repository, u64);

pub(super) struct Asking {
    named: Named,
    machine: Option<String>,
    folder: PathBuf,
    _reading: Task<()>,
}

impl HomeView {
    pub(super) fn text_changed(&mut self, cx: &mut Context<Self>) {
        self.keep_soon(cx);
        let named = pulls::mentioned(&self.input.read(cx).text(cx));
        if named == self.named {
            return;
        }
        self.named = named;
        let is_named = |of: &Named| self.named.as_ref() == Some(of);
        if !self
            .asking
            .as_ref()
            .is_some_and(|asking| is_named(&asking.named))
        {
            self.asking = None;
        }
        let named = self.named.as_ref();
        self.site.draft.drop_request_unless(|start| {
            named.is_some_and(|(repository, number)| start.is(repository, *number))
        });
        cx.notify();
    }

    pub(super) fn offered_request(&self) -> Option<&Named> {
        let source = self.site.draft.source()?;
        let named = self.named.as_ref();
        named.filter(|(repository, _)| {
            source.has(repository) && self.site.wanted_from_here().is_none()
        })
    }

    pub(super) fn forget_what_was_asked_elsewhere(&mut self) {
        let site = &self.site;
        self.asking.take_if(|asking| {
            site.machine != asking.machine || site.draft.folder() != Some(&*asking.folder)
        });
    }

    pub(super) fn toggle_request(&mut self, cx: &mut Context<Self>) {
        self.problem = None;
        cx.notify();
        let is_on = self.asking.take().is_some() || self.site.draft.starts_on().is_some();
        if is_on {
            self.site.draft.start_on(None);
            return self.keep_soon(cx);
        }
        let named = self.offered_request().cloned();
        let Some((named, folder)) = named.zip(self.site.draft.folder().map(Path::to_owned)) else {
            return;
        };
        let (repository, number) = named.clone();
        let asked = folder.clone();
        let read = match &self.site.link {
            Some(link) => {
                let reply = link.ask::<PullStart>(Ask::PullStart {
                    folder: asked,
                    repository,
                    number,
                });
                cx.background_spawn(async move {
                    reply.get().await.map_err(|error| format!("{error:#}"))
                })
            }
            None => {
                let find = self.find_start.clone();
                cx.background_spawn(async move { find(&asked, &repository, number) })
            }
        };
        self.asking = Some(Asking {
            named,
            machine: self.site.machine.clone(),
            folder,
            _reading: cx.spawn(async move |this, cx| {
                let start = read.await;
                this.update(cx, |this, cx| this.request_read(start, cx))
                    .ok();
            }),
        });
    }

    fn request_read(&mut self, start: Result<PullStart, String>, cx: &mut Context<Self>) {
        self.asking = None;
        cx.notify();
        let waiting = self.waiting.take();
        match start {
            Ok(start) => {
                self.site.draft.start_on(Some(start));
                self.keep_soon(cx);
                if let Some(message) = waiting {
                    self.start(message, cx);
                }
            }
            Err(problem) => self.failed(problem.into(), cx),
        }
    }

    pub(super) fn place_of_request(&self) -> Option<SharedString> {
        if let Some(asking) = &self.asking {
            let (repository, number) = &asking.named;
            return Some(format!("Reading {}\u{2026}", repository.numbered(*number)).into());
        }
        let start = self.site.draft.starts_on()?;
        let PullStart { title, author, .. } = start;
        let number = start.numbered();
        Some(format!("New worktree from {number} {title} by {author}").into())
    }

    pub(super) fn render_request(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (repository, number) = self.offered_request()?;
        let (request, number) = (repository.site().request(), repository.numbered(*number));
        let is_on = self.asking.is_some() || self.site.draft.starts_on().is_some();
        let hint = match is_on {
            true => format!("Start without the {request}\u{2019}s commits"),
            false => format!("Start in a new worktree with the {request}\u{2019}s commits"),
        };
        Some(
            div().px_1().child(
                switch("start-on-request", format!("Start on {number}"), is_on)
                    .hint(hint)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_request(cx))),
            ),
        )
    }

    pub(super) fn render_warning(&self) -> Option<Div> {
        let warning = self.site.draft.starts_on()?.warning()?;
        Some(
            div()
                .px_2()
                .text_size(px(theme::LABEL_SIZE))
                .text_color(theme::danger())
                .child(warning.into_any_element()),
        )
    }

    #[cfg(test)]
    pub(crate) fn offers_request(&self) -> Option<u64> {
        self.offered_request().map(|(_, number)| *number)
    }

    #[cfg(test)]
    pub(crate) fn want_request(&mut self, cx: &mut Context<Self>) {
        self.toggle_request(cx);
    }

    #[cfg(test)]
    pub(crate) fn starts_on(&self) -> Option<&PullStart> {
        self.site.draft.starts_on()
    }
}
