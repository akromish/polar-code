use std::collections::HashSet;

use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, FontWeight, Role, SharedString,
    Subscription, Toggled, Window, div, prelude::*, px,
};
use polar_core::changes::How;
use polar_core::pulls::{FileToCommit, NewCommit, NewRequest, Opening, Words};

use crate::changes_view::counted;
use crate::composer;
use crate::pull_attempt::{AttemptEvent, PullAsk, PullAttempt, answered};
use crate::theme;
use crate::thread::Thread;
use crate::ui::{
    self, Choice, LineInput, LineInputEvent, Placement, TextInput, TextInputEvent, button,
    check_slot, control, field_border, menu, popup,
};

const BACK: &str = "Back to changes";
const LINE_FIELD_HEIGHT: f32 = 34.;
const DESCRIPTION_ROWS: usize = 8;
const FILE_HEIGHT: f32 = 32.;
const FILES_HEIGHT: f32 = 10. * FILE_HEIGHT;
const FILES_WITHOUT_A_SHORTCUT: usize = 3;

pub enum FormEvent {
    Ask(PullAsk),
    Look,
    Back,
    Opened,
}

pub struct PullForm {
    thread: Entity<Thread>,
    opening: Opening,
    base: String,
    title: Entity<LineInput>,
    text: Entity<TextInput>,
    message: Entity<LineInput>,
    left_out: HashSet<String>,
    is_draft: bool,
    is_writing: bool,
    written_by: Option<String>,
    is_choosing_base: bool,
    attempt: Entity<PullAttempt>,
    _events: Vec<Subscription>,
}

impl EventEmitter<FormEvent> for PullForm {}

fn heading(words: &'static str) -> Div {
    div().text_color(theme::muted()).child(words)
}

fn small(words: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(theme::SMALL_SIZE))
        .text_color(theme::muted())
        .child(words.into())
}

fn field(is_focused: bool) -> Div {
    div()
        .rounded(px(theme::CONTROL_RADIUS))
        .border_1()
        .border_color(field_border(is_focused))
        .bg(theme::surface())
}

fn line_field(input: &Entity<LineInput>, window: &Window, cx: &App) -> Div {
    field(input.read(cx).is_focused(window, cx))
        .h(px(LINE_FIELD_HEIGHT))
        .flex()
        .items_center()
        .child(input.clone())
}

fn part(name: &'static str, body: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1p5()
        .child(heading(name))
        .child(body)
}

impl PullForm {
    pub fn new(
        thread: Entity<Thread>,
        opening: Opening,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let title = cx.new(|cx| {
            LineInput::new("What the change does, in one line", window, cx).named("Title")
        });
        let text = cx.new(|cx| {
            TextInput::document(
                "Why it is made, and what it does",
                DESCRIPTION_ROWS,
                window,
                cx,
            )
            .named("Description")
        });
        let message = cx.new(|cx| {
            LineInput::new("What the commit does, in one line", window, cx).named("Commit message")
        });
        let attempt = cx.new(|_| PullAttempt::default());
        let mut _events = vec![
            cx.observe(&thread, |_, _, cx| cx.notify()),
            cx.observe(&attempt, |_, _, cx| cx.notify()),
            cx.subscribe(&attempt, |_, _, event, cx| match event {
                AttemptEvent::Ask(ask) => cx.emit(FormEvent::Ask(ask.clone())),
                AttemptEvent::Done(_) => cx.emit(FormEvent::Opened),
                AttemptEvent::Failed => cx.emit(FormEvent::Look),
                AttemptEvent::Told => {}
            }),
            cx.subscribe(&text, |this, _, event, cx| {
                if let TextInputEvent::Changed = event {
                    this.edited(cx);
                }
            }),
        ];
        _events.extend([&title, &message].map(|field| {
            cx.subscribe(field, |this, _, event, cx| {
                if let LineInputEvent::Changed(_) = event {
                    this.edited(cx);
                }
            })
        }));
        Self {
            thread,
            base: opening.base.clone(),
            opening,
            title,
            text,
            message,
            left_out: HashSet::new(),
            is_draft: false,
            is_writing: false,
            written_by: None,
            is_choosing_base: false,
            attempt,
            _events,
        }
    }

    fn edited(&self, cx: &mut Context<Self>) {
        self.attempt.update(cx, PullAttempt::forget_the_problem);
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.title.update(cx, |title, cx| title.focus(window, cx));
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    pub fn show(&mut self, opening: Opening, cx: &mut Context<Self>) {
        self.base = opening.base.clone();
        self.opening = opening;
        cx.notify();
    }

    pub fn write(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_writing = true;
        let window = window.window_handle();
        let answer = answered(cx, move |this: &mut Self, answer, cx| {
            this.is_writing = false;
            let Ok(words) = answer else {
                return;
            };
            let form = cx.entity();
            cx.defer(move |cx| {
                window
                    .update(cx, |_, window, cx| {
                        form.update(cx, |form, cx| form.fill_in(words, window, cx));
                    })
                    .ok();
            });
        });
        let base = self.base.clone();
        cx.emit(FormEvent::Ask(PullAsk::Draft { base, answer }));
        cx.notify();
    }

    fn fill_in(&mut self, words: Words, window: &mut Window, cx: &mut Context<Self>) {
        let Words {
            title,
            text,
            commit,
            by,
        } = words;
        let mut was_used = false;
        for (field, words) in [(&self.title, title), (&self.message, commit)] {
            field.update(cx, |field, cx| {
                if field.text(cx).trim().is_empty() {
                    field.set_text(&words, window, cx);
                    was_used = true;
                }
            });
        }
        self.text.update(cx, |field, cx| {
            if field.is_blank(cx) {
                field.set_text(&text, window, cx);
                was_used = true;
            }
        });
        self.written_by = by.filter(|_| was_used);
        cx.notify();
    }

    fn choose_base(&mut self, base: String, cx: &mut Context<Self>) {
        self.is_choosing_base = false;
        cx.notify();
        if base != self.base {
            self.base = base;
            cx.emit(FormEvent::Look);
        }
    }

    fn toggle_file(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.left_out.remove(path) {
            self.left_out.insert(path.to_owned());
        }
        cx.notify();
    }

    fn choose_all(&mut self, all: bool, cx: &mut Context<Self>) {
        self.left_out = match all {
            true => HashSet::new(),
            false => {
                let paths = self.opening.files.iter().map(|file| file.path.clone());
                paths.collect()
            }
        };
        cx.notify();
    }

    fn chosen(&self) -> Vec<String> {
        let files = self.opening.files.iter().map(|file| &file.path);
        let chosen = files.filter(|path| !self.left_out.contains(*path));
        chosen.cloned().collect()
    }

    pub(crate) fn request(&self, cx: &App) -> NewRequest {
        let files = self.chosen();
        let message = self.message.read(cx).text(cx).trim().to_owned();
        NewRequest {
            repository: self.opening.repository.clone(),
            branch: self.opening.branch.clone(),
            base: self.base.clone(),
            title: self.title.read(cx).text(cx).trim().to_owned(),
            text: self.text.read(cx).text(cx).trim().to_owned(),
            is_draft: self.is_draft,
            commit: (!files.is_empty()).then_some(NewCommit { files, message }),
        }
    }

    pub(crate) fn create(&mut self, cx: &mut Context<Self>) {
        let new = self.request(cx);
        let accepted = self.opening.accepts(&new);
        self.attempt.update(cx, |attempt, cx| match accepted {
            Ok(()) => attempt.open(new, cx),
            Err(problem) => attempt.refuse(problem, cx),
        });
    }

    #[cfg(test)]
    pub(crate) fn attempt(&self) -> &Entity<PullAttempt> {
        &self.attempt
    }

    #[cfg(test)]
    pub(crate) fn leave_out(&mut self, path: &str, cx: &mut Context<Self>) {
        self.toggle_file(path, cx);
    }

    fn heading(&self) -> String {
        format!("New {}", self.opening.repository.site().request())
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        ui::toolbar()
            .gap_2()
            .pl_3()
            .text_size(px(theme::LABEL_SIZE))
            .child(
                ui::title_text(self.heading())
                    .flex_1()
                    .font_weight(FontWeight::MEDIUM),
            )
            .child(
                control("back-to-changes", Role::Button, BACK)
                    .flex_none()
                    .px_2()
                    .py_1()
                    .rounded(px(theme::SMALL_RADIUS))
                    .text_color(theme::muted())
                    .hover(|back| back.bg(theme::hover()).text_color(theme::text()))
                    .child(BACK)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(FormEvent::Back))),
            )
    }

    fn render_base(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let bases = &self.opening.bases;
        let choice = match bases.len() > 1 {
            false => div().child(self.base.clone()).into_any_element(),
            true => {
                let trigger = composer::picker(
                    "pull-request-base",
                    "Into",
                    None::<Div>,
                    self.base.clone(),
                    None,
                    theme::text(),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.is_choosing_base = !this.is_choosing_base;
                    cx.notify();
                }));
                let wrapper = div().relative().flex_none().child(trigger);
                wrapper
                    .when(self.is_choosing_base, |wrapper| {
                        let rows = bases
                            .iter()
                            .map(|base| Choice::new(base.clone()).selected(*base == self.base));
                        let offered = bases.clone();
                        let pick = cx.listener(move |this, index: &usize, _, cx| {
                            if let Some(base) = offered.get(*index) {
                                this.choose_base(base.clone(), cx);
                            }
                        });
                        let dismiss = cx.listener(|this, _, _, cx| {
                            this.is_choosing_base = false;
                            cx.notify();
                        });
                        let list = menu("Into", Some("Into"), rows.collect(), pick);
                        wrapper.child(popup(Placement::BelowRight, list, window, dismiss))
                    })
                    .into_any_element()
            }
        };
        let repository = self.opening.is_across_repositories().then(|| {
            small(self.opening.repository.to_string())
                .min_w_0()
                .truncate()
        });
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(heading("Into").flex_1())
            .children(repository)
            .child(choice)
    }

    fn render_file(&self, index: usize, file: &FileToCommit, cx: &mut Context<Self>) -> AnyElement {
        let is_chosen = !self.left_out.contains(&file.path);
        let about = match file.how {
            How::Added => Some("new"),
            How::Deleted => Some("deleted"),
            How::Renamed => Some("renamed"),
            How::Changed => None,
        };
        let counts = format!("{} added, {} removed", file.added, file.removed);
        let said = [Some(file.path.as_str()), about, Some(&counts)];
        let said: Vec<&str> = said.into_iter().flatten().collect();
        let path = file.path.clone();
        control(("file-to-commit", index), Role::CheckBox, said.join(", "))
            .aria_toggled(Toggled::from(is_chosen))
            .h(px(FILE_HEIGHT))
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .when(index > 0, |row| row.border_t_1())
            .border_color(theme::border())
            .hover(|row| row.bg(theme::hover()))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_file(&path, cx)))
            .child(check_slot(is_chosen))
            .child(
                ui::title_text(file.path.clone())
                    .flex_1()
                    .font_family(theme::MONO_FONT)
                    .text_size(px(theme::SMALL_SIZE))
                    .when(!is_chosen, |path| path.text_color(theme::muted())),
            )
            .children(about.map(|about| small(about).flex_none()))
            .child(counted(file.added, file.removed))
            .into_any_element()
    }

    fn render_files(&self, cx: &mut Context<Self>) -> Option<Div> {
        let files = &self.opening.files;
        if files.is_empty() {
            return None;
        }
        let chosen = self.chosen().len();
        let count = match files.len() {
            1 => format!("{chosen} of 1 file"),
            all => format!("{chosen} of {all} files"),
        };
        let has_all = chosen == files.len();
        let shortcut = (files.len() > FILES_WITHOUT_A_SHORTCUT).then(|| {
            let (label, name) = match has_all {
                true => ("None", "Leave all files out"),
                false => ("All", "Choose all files"),
            };
            control("choose-all-files", Role::Button, name)
                .flex_none()
                .with_room_for_focus()
                .rounded(px(theme::SMALL_RADIUS))
                .text_size(px(theme::SMALL_SIZE))
                .text_color(theme::muted())
                .hover(|all| all.text_color(theme::text()))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| this.choose_all(!has_all, cx)))
        });
        let mut rows = Vec::with_capacity(files.len());
        for (index, file) in files.iter().enumerate() {
            rows.push(self.render_file(index, file, cx));
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(heading("Not committed yet").flex_1())
                        .child(small(count).flex_none())
                        .children(shortcut),
                )
                .child(
                    div()
                        .rounded(px(theme::CARD_RADIUS))
                        .border_1()
                        .border_color(theme::border())
                        .bg(theme::surface())
                        .overflow_hidden()
                        .child(ui::scroll_box(
                            "files-to-commit",
                            px(FILES_HEIGHT),
                            div()
                                .id("files-to-commit-list")
                                .role(Role::Group)
                                .aria_label("Files to commit")
                                .flex()
                                .flex_col()
                                .children(rows),
                        )),
                ),
        )
    }

    fn waits_for(&self, has_commit: bool, cx: &App) -> Option<String> {
        if let Some(why) = self.opening.why_blocked() {
            return Some(why);
        }
        let is_working = self.thread.read(cx).state().is_busy();
        (is_working && has_commit).then(|| {
            "The agent is still working here. Nothing can be committed until it is done.".to_owned()
        })
    }

    fn render_end(&self, has_commit: bool, cx: &mut Context<Self>) -> Div {
        let progress = self
            .attempt
            .update(cx, |attempt, cx| attempt.render_progress(cx));
        let waits_for = self.waits_for(has_commit, cx);
        let is_running = progress.is_some();
        let label = match has_commit {
            true => "Commit, push and create",
            false => "Push and create",
        };
        let create = (!is_running && waits_for.is_none()).then(|| {
            button("create-pull-request", label)
                .on_click(cx.listener(|this, _, _, cx| this.create(cx)))
        });
        let draft = (!is_running).then(|| {
            ui::switch("draft", "Draft", self.is_draft).on_click(cx.listener(|this, _, _, cx| {
                this.is_draft = !this.is_draft;
                cx.notify();
            }))
        });
        let site = self.opening.repository.site().name();
        let nothing_leaves = format!("Nothing goes to {site} until you press the button.");
        let footer = match (&self.written_by, self.is_writing) {
            (_, true) => format!("Writing the title and the description\u{2026} {nothing_leaves}"),
            (Some(by), false) => {
                format!("Written by {by} from the diff and this chat. {nothing_leaves}")
            }
            (None, false) => nothing_leaves,
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .min_h(px(LINE_FIELD_HEIGHT))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(div().flex_none().children(draft))
                    .children(
                        waits_for
                            .filter(|_| !is_running)
                            .map(|why| div().min_w_0().text_color(theme::muted()).child(why)),
                    )
                    .children(create)
                    .children(progress),
            )
            .child(small(footer))
    }

    fn render_body(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let has_commit = !self.chosen().is_empty();
        let holds = (self.opening.commits > 0).then(|| small(self.opening.holds()));
        let notes = self.opening.notes.iter().map(|note| small(note.clone()));
        let text = self.text.read(cx).is_focused(window, cx);
        let wrong = self
            .attempt
            .update(cx, |attempt, cx| attempt.render_what_went_wrong(cx));
        div()
            .flex()
            .flex_col()
            .gap_4()
            .p_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(self.render_base(window, cx))
                    .children(holds)
                    .children(notes),
            )
            .child(part("Title", line_field(&self.title, window, cx)))
            .child(part(
                "Description",
                field(text).px_1().py_0p5().child(self.text.clone()),
            ))
            .children(self.render_files(cx))
            .when(has_commit, |form| {
                let message = line_field(&self.message, window, cx);
                form.child(part("Commit message", message))
            })
            .children(wrong)
            .child(self.render_end(has_commit, cx))
    }
}

impl Render for PullForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.render_toolbar(cx))
            .child(
                div()
                    .id("new-pull-request")
                    .role(Role::Form)
                    .aria_label(self.heading())
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .text_size(px(theme::LABEL_SIZE))
                    .child(self.render_body(window, cx)),
            )
    }
}
