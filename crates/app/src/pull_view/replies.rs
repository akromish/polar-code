use gpui::{Context, Div, Entity, Subscription, Window, div, prelude::*, px};
use polar_core::PullRequest;
use polar_core::pulls::{PullChange, ReviewThread};

use super::{PullView, note, under_way};
use crate::theme;
use crate::ui::{Submit, TextInput, TextInputEvent, button, field_border};

const REPLY_ROWS: usize = 2;

pub(super) struct Reply {
    field: Entity<TextInput>,
    _events: Subscription,
}

impl PullView {
    pub(crate) fn start_reply(
        &mut self,
        thread: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let site = self.site().name();
        let field = cx.new(|cx| {
            let seen = format!("Seen by everybody on {site}");
            TextInput::document(seen, REPLY_ROWS, window, cx).named("Reply")
        });
        field.update(cx, |field, cx| field.focus(window, cx));
        let about = thread.to_owned();
        let _events = cx.subscribe(&field, move |this, _, event, cx| match event {
            TextInputEvent::Submitted(_, Submit::Alternate) => this.send_reply(&about, cx),
            TextInputEvent::Changed => cx.notify(),
            _ => {}
        });
        self.replies
            .insert(thread.to_owned(), Reply { field, _events });
        cx.notify();
    }

    fn drop_reply(&mut self, thread: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.replies.remove(thread);
        self.forget_refusal_of(thread);
        self.focus(window, cx);
        cx.notify();
    }

    fn forget_refusal_of(&mut self, thread: &str) {
        if self.refused_in.as_deref() == Some(thread) {
            self.forget_refusal();
        }
    }

    pub(crate) fn send_reply(&mut self, thread: &str, cx: &mut Context<Self>) {
        let Some(reply) = self.replies.get(thread) else {
            return;
        };
        let text = reply.field.read(cx).text(cx).trim().to_owned();
        if !text.is_empty() {
            let thread = thread.to_owned();
            self.change(PullChange::Reply { thread, text }, cx);
        }
    }

    pub(crate) fn resolve(&mut self, thread: &str, cx: &mut Context<Self>) {
        let thread = thread.to_owned();
        self.change(PullChange::Resolve { thread }, cx);
    }

    pub(super) fn was_sent(&mut self, change: &PullChange, cx: &Context<Self>) {
        if let PullChange::Reply { thread, text } = change {
            let is_it = |reply: &Reply| reply.field.read(cx).text(cx).trim() == text;
            if self.replies.get(thread).is_some_and(is_it) {
                self.replies.remove(thread);
            }
        }
    }

    pub(super) fn keep_replies_of(&mut self, request: Option<&PullRequest>) {
        if let Some(request) = request {
            self.replies
                .retain(|thread, _| request.thread(thread).is_some());
        }
    }

    #[cfg(test)]
    pub(crate) fn reply(&self, thread: &str) -> Option<&Entity<TextInput>> {
        self.replies.get(thread).map(|reply| &reply.field)
    }

    pub(super) fn render_answering(
        &self,
        index: usize,
        thread: &ReviewThread,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let reply = self.replies.get(&thread.id);
        if reply.is_none() && !thread.can_reply && !thread.can_resolve {
            return None;
        }
        let refused = self.refused.clone().filter(|_| {
            let refused_in = self.refused_in.as_deref();
            refused_in == Some(thread.id.as_str())
        });
        let changing = self
            .changing
            .as_ref()
            .filter(|change| change.thread() == Some(&thread.id))
            .map(|change| under_way(change, self.site()));
        let is_free = self.changing.is_none();
        let answer = |id: &'static str, label: &'static str| button((id, index), label);
        let about = thread.id.clone();
        let steps = match reply {
            Some(reply) => {
                let is_blank = reply.field.read(cx).is_blank(cx);
                let to = about.clone();
                let drop = answer("drop-reply", "Cancel").on_click(
                    cx.listener(move |this, _, window, cx| this.drop_reply(&to, window, cx)),
                );
                let send = (!is_blank).then(|| {
                    answer("send-reply", "Send reply")
                        .on_click(cx.listener(move |this, _, _, cx| this.send_reply(&about, cx)))
                });
                [Some(drop), send]
            }
            None => {
                let to = about.clone();
                let start = thread.can_reply.then(|| {
                    answer("reply", "Reply").on_click(
                        cx.listener(move |this, _, window, cx| this.start_reply(&to, window, cx)),
                    )
                });
                let resolve = thread.can_resolve.then(|| {
                    answer("resolve", "Resolve")
                        .on_click(cx.listener(move |this, _, _, cx| this.resolve(&about, cx)))
                });
                [start, resolve]
            }
        };
        let field = reply.map(|reply| {
            let is_focused = reply.field.read(cx).is_focused(window, cx);
            div()
                .rounded(px(theme::CONTROL_RADIUS))
                .border_1()
                .border_color(field_border(is_focused))
                .px_1()
                .py_0p5()
                .child(reply.field.clone())
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .px_3()
                .pb_2()
                .children(refused.map(|why| div().text_color(theme::danger()).child(why)))
                .children(field)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap_2()
                        .min_h(px(crate::ui::ICON_BUTTON_SIZE))
                        .children(changing.map(note))
                        .children(steps.into_iter().flatten().filter(|_| is_free)),
                ),
        )
    }
}
