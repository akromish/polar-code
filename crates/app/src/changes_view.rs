use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::Result;
use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, FocusHandle, KeyDownEvent, ListAlignment,
    ListOffset, ListState, MouseButton, MouseDownEvent, MouseMoveEvent, Role, SharedString,
    Subscription, Task, WeakEntity, Window, div, list, prelude::*, px,
};
use polar_core::changes::{
    ChangedFile, Changes, DiffLine, How, LineKind, Look, Shown, Side, Wanted, lines_of,
};
use polar_core::pulls::{Opening, PullLink, ask_for_one};
use polar_core::{FileLink, Message};

use crate::panel::WORKTREE_IS_AWAY;
use crate::pull_attempt::{AttemptEvent, PullAsk, PullAttempt, answered};
use crate::pull_form::{FormEvent, PullForm};
use crate::theme;
use crate::thread::Thread;
use crate::ui::{self, Icon, OpenFile, button, compact_icon_button, control, pane, segments};

pub const CONTEXT: &str = "ChangesView";
pub const LOOK_AGAIN: Duration = Duration::from_secs(2);
const TIMES_AS_LONG: u32 = 10;
const PREPARE_AGAIN: Duration = Duration::from_secs(10);
const OVERDRAW: f32 = 600.;
const LINES_THAT_START_OPEN: usize = 400;
const FILE_ROW_HEIGHT: f32 = 36.;
const LINE_HEIGHT: f32 = 18.;
const NUMBER_WIDTH: f32 = 44.;
const CHOSEN_MARK: f32 = 2.;
const TAB: &str = "    ";

enum Row {
    File(usize),
    Line {
        file: usize,
        index: usize,
        line: DiffLine,
    },
    Note(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Chosen {
    path: String,
    from: usize,
    to: usize,
}

impl Chosen {
    fn lines(&self) -> RangeInclusive<usize> {
        self.from.min(self.to)..=self.from.max(self.to)
    }
}

pub enum ChangesEvent {
    Ask(PullAsk),
    Opened,
}

#[derive(PartialEq)]
struct Situation {
    mark: Option<u64>,
    links: Vec<PullLink>,
    is_busy: bool,
}

struct Form {
    view: Entity<PullForm>,
    is_shown: bool,
    _events: Subscription,
}

pub struct ChangesView {
    thread: Entity<Thread>,
    side: Side,
    changes: Option<Rc<Changes>>,
    instead: Option<SharedString>,
    opened: HashMap<String, bool>,
    rows: Vec<Row>,
    list: ListState,
    chosen: Option<Chosen>,
    is_choosing: bool,
    is_drawn: bool,
    focus_handle: FocusHandle,
    opening: Option<Opening>,
    prepared: Option<(Situation, Instant)>,
    is_preparing: bool,
    is_outdated: bool,
    form: Option<Form>,
    asking: Entity<PullAttempt>,
    was_asked: bool,
    _watch: Task<()>,
    _asking: [Subscription; 2],
}

impl EventEmitter<ChangesEvent> for ChangesView {}

impl ChangesView {
    pub fn new(thread: Entity<Thread>, cx: &mut Context<Self>) -> Self {
        let asking = cx.new(|_| PullAttempt::default());
        let _asking = [
            cx.observe(&asking, |_, _, cx| cx.notify()),
            cx.subscribe(&asking, |this, _, event, cx| match event {
                AttemptEvent::Ask(ask) => cx.emit(ChangesEvent::Ask(ask.clone())),
                AttemptEvent::Told => this.was_asked = true,
                AttemptEvent::Done(_) | AttemptEvent::Failed => {}
            }),
        ];
        Self {
            thread,
            side: Side::default(),
            changes: None,
            instead: None,
            opened: HashMap::new(),
            rows: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(OVERDRAW)),
            chosen: None,
            is_choosing: false,
            is_drawn: true,
            focus_handle: cx.focus_handle(),
            opening: None,
            prepared: None,
            is_preparing: false,
            is_outdated: false,
            form: None,
            asking,
            was_asked: false,
            _watch: cx.spawn(async move |this, cx| watch(this, cx).await),
            _asking,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        match self.form_shown().cloned() {
            Some(form) => form.update(cx, |form, cx| form.focus(window, cx)),
            None => window.focus(&self.focus_handle, cx),
        }
    }

    fn form_shown(&self) -> Option<&Entity<PullForm>> {
        let form = self.form.as_ref().filter(|form| form.is_shown)?;
        Some(&form.view)
    }

    #[cfg(test)]
    pub(crate) fn form(&self) -> Option<Entity<PullForm>> {
        self.form_shown().cloned()
    }

    #[cfg(test)]
    pub(crate) fn opening(&self) -> Option<&Opening> {
        self.opening.as_ref()
    }

    fn situation(&self, cx: &App) -> Situation {
        let state = self.thread.read(cx).state();
        Situation {
            mark: self.changes.as_ref().map(|changes| changes.mark()),
            links: state.meta().pull_requests.clone(),
            is_busy: state.is_busy(),
        }
    }

    fn prepare_when_due(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let situation = self.situation(cx);
        self.was_asked &= situation.is_busy;
        let is_known = self.prepared.as_ref().is_some_and(|(then, at)| {
            *then == situation && now.duration_since(*at) < PREPARE_AGAIN
        });
        if is_known {
            return;
        }
        self.prepared = Some((situation, now));
        match self.changes.is_some() {
            true => self.prepare(cx),
            false => self.opening = None,
        }
    }

    fn prepare(&mut self, cx: &mut Context<Self>) {
        if self.is_preparing {
            self.is_outdated = true;
            return;
        }
        self.is_preparing = true;
        self.is_outdated = false;
        let form = self.form.as_ref();
        let base = form.map(|form| form.view.read(cx).base().to_owned());
        let answer = answered(cx, |this: &mut Self, answer, cx| {
            this.is_preparing = false;
            if this.is_outdated {
                return this.prepare(cx);
            }
            if let Ok(opening) = answer {
                this.prepared_for(opening, cx);
            }
        });
        cx.emit(ChangesEvent::Ask(PullAsk::Prepare { base, answer }));
    }

    fn prepared_for(&mut self, opening: Option<Opening>, cx: &mut Context<Self>) {
        self.opening = opening;
        if let (Some(form), Some(opening)) = (&self.form, &self.opening) {
            let opening = opening.clone();
            form.view.update(cx, |form, cx| form.show(opening, cx));
        }
    }

    pub(crate) fn open_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(opening) = self.opening.clone() else {
            return;
        };
        self.chosen = None;
        let form = match self.form.take() {
            Some(form) => Form {
                is_shown: true,
                ..form
            },
            None => self.new_form(opening, window, cx),
        };
        form.view.update(cx, |form, cx| form.focus(window, cx));
        self.form = Some(form);
        cx.notify();
    }

    fn new_form(&mut self, opening: Opening, window: &mut Window, cx: &mut Context<Self>) -> Form {
        let thread = self.thread.clone();
        let view = cx.new(|cx| PullForm::new(thread, opening, window, cx));
        let _events = cx.subscribe_in(&view, window, |this, _, event, window, cx| match event {
            FormEvent::Ask(ask) => cx.emit(ChangesEvent::Ask(ask.clone())),
            FormEvent::Look => this.prepare(cx),
            FormEvent::Back => this.close_form(window, cx),
            FormEvent::Opened => {
                let had_keyboard = this.has_keyboard(window, cx);
                this.form = None;
                this.opening = None;
                if had_keyboard {
                    window.focus(&this.focus_handle, cx);
                }
                this.prepare(cx);
                cx.emit(ChangesEvent::Opened);
                cx.notify();
            }
        });
        view.update(cx, |form, cx| form.write(window, cx));
        Form {
            view,
            is_shown: true,
            _events,
        }
    }

    pub(crate) fn close_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.form {
            form.is_shown = false;
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(crate) fn ask_for_a_pull_request(&mut self, cx: &mut Context<Self>) {
        let message: Option<Message> = self.opening.as_ref().map(ask_for_one);
        if let Some(message) = message {
            let asking = self.asking.clone();
            asking.update(cx, |asking, cx| asking.ask_the_agent(message, cx));
        }
    }

    pub fn has_keyboard(&self, window: &Window, cx: &App) -> bool {
        self.focus_handle.contains_focused(window, cx)
    }

    #[cfg(test)]
    pub(crate) fn told(&self) -> Vec<String> {
        let row = |row: &Row| match row {
            Row::File(index) => self
                .changes
                .as_ref()
                .map(|changes| changes.files[*index].path.clone())
                .unwrap_or_default(),
            Row::Line { line, .. } => line.text.clone(),
            Row::Note(note) => (*note).to_owned(),
        };
        self.rows.iter().map(row).collect()
    }

    #[cfg(test)]
    pub(crate) fn paths(&self) -> Vec<String> {
        let files = self.changes.iter().flat_map(|changes| &changes.files);
        files.map(|file| file.path.clone()).collect()
    }

    #[cfg(test)]
    pub(crate) fn has_looked(&self) -> bool {
        self.changes.is_some() || self.instead.is_some()
    }

    #[cfg(test)]
    pub(crate) fn instead(&self) -> Option<SharedString> {
        self.instead.clone()
    }

    fn compare(&mut self, side: Side, cx: &mut Context<Self>) {
        self.side = side;
        self.chosen = None;
        self.look_now(cx);
    }

    fn look_now(&mut self, cx: &mut Context<Self>) {
        self._watch = cx.spawn(async move |this, cx| watch(this, cx).await);
        cx.notify();
    }

    fn look(&self, cx: &mut Context<Self>) -> Task<Result<Look>> {
        let thread = self.thread.read(cx);
        let seen = self.changes.as_ref().map(|changes| changes.mark());
        let wanted = Wanted::of(thread.state().meta(), self.side, seen);
        let disk = thread.disk();
        cx.background_spawn(async move { disk.changes(wanted).await })
    }

    fn saw(&mut self, look: Result<Look>, cx: &mut Context<Self>) {
        self.is_drawn = false;
        cx.notify();
        self.take_in(look, cx);
        self.prepare_when_due(cx);
    }

    fn take_in(&mut self, look: Result<Look>, cx: &Context<Self>) {
        let instead = match look {
            Ok(Look::Same) => return,
            Ok(Look::Changes(changes)) => {
                self.instead = None;
                return self.show(Rc::new(changes));
            }
            Ok(Look::NotARepository) => {
                "This chat's folder is not in a git repository, so there is nothing to compare it \
                 with."
                    .into()
            }
            Ok(Look::Gone) => match self.thread.read(cx).state().meta().worktree.is_some() {
                true => WORKTREE_IS_AWAY.into(),
                false => "This chat's folder is not there any more.".into(),
            },
            Err(_) if self.changes.is_some() => return,
            Err(error) => format!("{error:#}").into(),
        };
        self.instead = Some(instead);
        self.changes = None;
        self.chosen = None;
        self.lay_out();
    }

    fn show(&mut self, changes: Rc<Changes>) {
        let is_as_it_was = self.chosen.as_ref().is_some_and(|chosen| {
            let diff_in = |changes: &Changes| {
                let mut files = changes.files.iter();
                let file = files.find(|file| file.path == chosen.path)?;
                Some(file.shown.clone())
            };
            let before = self.changes.as_deref().and_then(diff_in);
            before.is_some() && before == diff_in(&changes)
        });
        if !is_as_it_was {
            self.chosen = None;
        }
        let place = self.place();
        self.changes = Some(changes);
        self.lay_out();
        if let Some((path, line, offset_in_item)) = place
            && let Some(item_ix) = self.row_of(&path, line)
        {
            self.list.scroll_to(ListOffset {
                item_ix,
                offset_in_item,
            });
        }
    }

    fn place(&self) -> Option<(String, Option<usize>, gpui::Pixels)> {
        let top = self.list.logical_scroll_top();
        let above = self.rows.get(..=top.item_ix)?;
        let (file, line) = above.iter().rev().find_map(|row| match row {
            Row::File(file) => Some((*file, None)),
            Row::Line { file, index, .. } => Some((*file, Some(*index))),
            Row::Note(_) => None,
        })?;
        let path = self.changes.as_ref()?.files.get(file)?.path.clone();
        Some((path, line, top.offset_in_item))
    }

    fn row_of(&self, path: &str, line: Option<usize>) -> Option<usize> {
        let files = &self.changes.as_ref()?.files;
        let wanted = files.iter().position(|file| file.path == path)?;
        let heading = self
            .rows
            .iter()
            .position(|row| matches!(row, Row::File(file) if *file == wanted));
        let exact = self.rows.iter().position(|row| {
            matches!(row, Row::Line { file, index, .. } if *file == wanted && Some(*index) == line)
        });
        exact.or(heading)
    }

    fn is_open(&self, file: &ChangedFile) -> bool {
        let starts_open = file.added + file.removed <= LINES_THAT_START_OPEN;
        self.opened.get(&file.path).copied().unwrap_or(starts_open)
    }

    fn lay_out(&mut self) {
        let mut rows = Vec::new();
        let files = self.changes.iter().flat_map(|changes| &changes.files);
        for (index, file) in files.enumerate() {
            rows.push(Row::File(index));
            if !self.is_open(file) {
                continue;
            }
            match &file.shown {
                Shown::Diff(diff) if diff.is_empty() => rows.push(Row::Note(match file.how {
                    How::Renamed => "Only its name changed.",
                    How::Added | How::Deleted => "It is empty.",
                    How::Changed => "None of its lines changed.",
                })),
                Shown::Diff(diff) => {
                    let lines = lines_of(diff).into_iter().enumerate();
                    rows.extend(lines.map(|(line_index, line)| Row::Line {
                        file: index,
                        index: line_index,
                        line,
                    }));
                }
                Shown::NotText => rows.push(Row::Note("It is not text.")),
                Shown::TooLong => rows.push(Row::Note("Too much changed to show here.")),
            }
        }
        let top = self.list.logical_scroll_top();
        self.rows = rows;
        self.list.reset(self.rows.len());
        self.list.scroll_to(match top.item_ix < self.rows.len() {
            true => top,
            false => ListOffset::default(),
        });
    }

    fn toggle(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(changes) = self.changes.clone() else {
            return;
        };
        let Some(file) = changes.files.get(index) else {
            return;
        };
        self.opened.insert(file.path.clone(), !self.is_open(file));
        self.chosen.take_if(|chosen| chosen.path == file.path);
        self.lay_out();
        cx.notify();
    }

    fn path_of(&self, file: usize) -> Option<&str> {
        let file = self.changes.as_ref()?.files.get(file)?;
        Some(&file.path)
    }

    fn choose(&mut self, file: usize, line: usize, extends: bool, cx: &mut Context<Self>) {
        let Some(path) = self.path_of(file).map(str::to_owned) else {
            return;
        };
        self.chosen = match self.chosen.take() {
            Some(chosen) if extends && chosen.path == path => Some(Chosen { to: line, ..chosen }),
            Some(chosen) if chosen.path == path && chosen.lines() == (line..=line) => None,
            _ => Some(Chosen {
                path,
                from: line,
                to: line,
            }),
        };
        cx.notify();
    }

    fn drag_to(&mut self, file: usize, line: usize, cx: &mut Context<Self>) {
        let is_same_file = self.chosen.as_ref().map(|chosen| chosen.path.as_str());
        if is_same_file != self.path_of(file) {
            return;
        }
        if let Some(chosen) = self.chosen.as_mut().filter(|chosen| chosen.to != line) {
            chosen.to = line;
            cx.notify();
        }
    }

    pub fn has_chosen(&self) -> bool {
        self.chosen.is_some()
    }

    pub fn take_for_chat(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let chosen = self.chosen.take()?;
        cx.notify();
        let mut files = self.changes.as_ref()?.files.iter();
        let file = files.find(|file| file.path == chosen.path)?;
        file.quoted(chosen.lines())
    }

    fn step(&mut self, forward: bool, extends: bool, cx: &mut Context<Self>) {
        let chosen = self.chosen.as_ref();
        let can_be_chosen = |row: &usize| match &self.rows[*row] {
            Row::Line { file, line, .. } => {
                let is_within = !extends
                    || chosen.is_none_or(|chosen| self.path_of(*file) == Some(&chosen.path));
                line.kind != LineKind::Skipped && is_within
            }
            _ => false,
        };
        let current = chosen.and_then(|chosen| self.row_of(&chosen.path, Some(chosen.to)));
        let next = match (current, forward) {
            (Some(row), true) => (row + 1..self.rows.len()).find(can_be_chosen),
            (Some(row), false) => (0..row).rev().find(can_be_chosen),
            (None, _) => {
                let top = self.list.logical_scroll_top().item_ix;
                (top..self.rows.len()).find(can_be_chosen)
            }
        };
        let Some(row) = next else {
            return;
        };
        if let Row::Line { file, index, .. } = self.rows[row] {
            self.choose(file, index, extends, cx);
            self.list.scroll_to_reveal_item(row);
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        if self.form_shown().is_some() {
            return;
        }
        if modifiers.platform || modifiers.control || modifiers.alt {
            return;
        }
        match event.keystroke.key.as_str() {
            "down" => self.step(true, modifiers.shift, cx),
            "up" => self.step(false, modifiers.shift, cx),
            "escape" if self.chosen.is_some() => {
                self.chosen = None;
                cx.notify();
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn render_row(&self, row: usize, cx: &mut Context<Self>) -> AnyElement {
        match self.rows.get(row) {
            Some(Row::File(index)) => self.render_file(*index, cx),
            Some(Row::Line { file, index, line }) => self.render_line(*file, *index, line, cx),
            Some(Row::Note(note)) => div()
                .px_3()
                .py_2()
                .text_size(px(theme::LABEL_SIZE))
                .text_color(theme::muted())
                .child(*note)
                .into_any_element(),
            None => div().into_any_element(),
        }
    }

    fn render_file(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(changes) = self.changes.clone() else {
            return div().into_any_element();
        };
        let file = &changes.files[index];
        let is_open = self.is_open(file);
        let (name, about) = match (&file.was, file.how) {
            (Some(was), _) => (format!("{was} \u{2192} {}", file.path), Some("renamed")),
            (None, How::Added) => (file.path.clone(), Some("new")),
            (None, How::Deleted) => (file.path.clone(), Some("deleted")),
            (None, _) => (file.path.clone(), None),
        };
        let counts = format!("{} added, {} removed", file.added, file.removed);
        let said = [Some(name.as_str()), about, Some(&counts)];
        let said: Vec<&str> = said.into_iter().flatten().collect();
        let toggle = control("changed-file", Role::DisclosureTriangle, said.join(", "))
            .aria_expanded(is_open)
            .aria_value(match is_open {
                true => "expanded",
                false => "collapsed",
            })
            .covering()
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(index, cx)));
        let chevron = match is_open {
            true => Icon::ChevronDown,
            false => Icon::ChevronRight,
        };
        div()
            .id(("changed", index))
            .relative()
            .w_full()
            .h(px(FILE_ROW_HEIGHT))
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .when(index > 0, |row| row.border_t_1())
            .border_color(theme::border())
            .bg(theme::background())
            .hover(|row| row.bg(theme::hover()))
            .text_size(px(theme::LABEL_SIZE))
            .child(toggle)
            .child(
                ui::icon(chevron)
                    .size(px(theme::SMALL_ICON_SIZE))
                    .text_color(theme::muted()),
            )
            .child(ui::title_text(name).flex_1())
            .children(about.map(|about| {
                div()
                    .flex_none()
                    .text_size(px(theme::SMALL_SIZE))
                    .text_color(theme::muted())
                    .child(about)
            }))
            .child(counted(file.added, file.removed))
            .when(file.how != How::Deleted, |row| {
                row.child(
                    compact_icon_button("open-file", Icon::File, "Open the file").on_click(
                        move |_, window, cx| {
                            let file = &changes.files[index];
                            let link = FileLink {
                                path: changes.root.join(&file.path),
                                line: file.first_line(),
                            };
                            window.dispatch_action(Box::new(OpenFile(link)), cx);
                        },
                    ),
                )
            })
            .into_any_element()
    }

    fn render_line(
        &self,
        file: usize,
        index: usize,
        line: &DiffLine,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_chosen = line.kind != LineKind::Skipped
            && self.chosen.as_ref().is_some_and(|chosen| {
                self.path_of(file) == Some(&chosen.path) && chosen.lines().contains(&index)
            });
        let row = div()
            .id(SharedString::from(format!("line-{file}-{index}")))
            .relative()
            .w_full()
            .flex()
            .pr_3()
            .font_family(theme::MONO_FONT)
            .text_size(px(theme::SMALL_SIZE))
            .line_height(px(LINE_HEIGHT));
        let number = div()
            .flex_none()
            .w(px(NUMBER_WIDTH))
            .pr_2()
            .text_right()
            .text_color(theme::muted());
        let (row, sign, how) = match line.kind {
            LineKind::Added => {
                let row = row.bg(theme::added()).text_color(theme::success());
                (row, "+", "added")
            }
            LineKind::Removed => {
                let row = row.bg(theme::removed()).text_color(theme::danger());
                (row, "\u{2212}", "removed")
            }
            LineKind::Same => {
                let row = row.when(is_chosen, |row| row.bg(theme::selected()));
                (row.text_color(theme::text()), "", "kept")
            }
            LineKind::Skipped => {
                let row = row.py_1().bg(theme::surface());
                (row.text_color(theme::muted()), "", "")
            }
        };
        let row = match line.number {
            None => row.child(number.child("\u{22ef}")),
            Some(place) => row
                .role(Role::ListItem)
                .aria_label(format!("Line {place}, {how}: {}", line.text))
                .aria_selected(is_chosen)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.is_choosing = true;
                        this.choose(file, index, event.modifiers.shift, cx);
                    }),
                )
                .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                    this.is_choosing &= event.dragging();
                    if this.is_choosing {
                        this.drag_to(file, index, cx);
                    }
                }))
                .child(number.child(place.to_string())),
        };
        row.when(is_chosen, |row| {
            row.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(CHOSEN_MARK))
                    .bg(theme::accent()),
            )
        })
        .child(div().flex_none().w_4().child(sign))
        .child(div().flex_1().min_w_0().child(line.text.replace('\t', TAB)))
        .into_any_element()
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let base = self.changes.as_ref().and_then(|it| it.base.as_ref());
        let count = self.changes.as_ref().map(|changes| {
            let files = match changes.files.len() + changes.left_out {
                1 => "1 file".to_owned(),
                files => format!("{files} files"),
            };
            let words = match base.filter(|_| self.side == Side::Branch) {
                Some(base) => format!("{files} since {}", base.label()),
                None => files,
            };
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(ui::title_text(words))
                .child(counted(changes.added(), changes.removed()))
        });
        ui::toolbar()
            .gap_2()
            .pl_3()
            .text_size(px(theme::LABEL_SIZE))
            .text_color(theme::muted())
            .child(div().flex_1().min_w_0().children(count))
            .when(base.is_some(), |toolbar| {
                toolbar.child(segments(
                    "changes-side",
                    "Which changes",
                    &[
                        (Side::Branch, "Branch"),
                        (Side::NotCommitted, "Not committed"),
                    ],
                    self.side,
                    move |side, _, cx| this.update(cx, |this, cx| this.compare(side, cx)),
                ))
            })
    }

    fn render_opening(&self, opening: &Opening, cx: &mut Context<Self>) -> Div {
        let was_asked = self.was_asked || self.asking.read(cx).is_asking();
        let words = |words: String| div().flex_1().min_w_0().child(words);
        let request = opening.repository.site().request();
        let (words, step) = match opening.why_blocked() {
            Some(_) if was_asked => (words("The agent was asked".to_owned()), None),
            Some(why) => {
                let ask = button("ask-for-a-pull-request", format!("Ask for a {request}"));
                let ask =
                    ask.on_click(cx.listener(|this, _, _, cx| this.ask_for_a_pull_request(cx)));
                (words(why), Some(ask))
            }
            None => {
                let create = button("new-pull-request", format!("Create {request}"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_form(window, cx)));
                (words(opening.summary()), Some(create))
            }
        };
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            .pl_3()
            .pr_2()
            .py_2()
            .border_t_1()
            .border_color(theme::border())
            .text_size(px(theme::LABEL_SIZE))
            .text_color(theme::muted())
            .child(words)
            .children(step.map(|step| step.text_color(theme::text())))
    }

    fn nothing(&self) -> Option<SharedString> {
        let changes = self.changes.as_ref();
        let words = match (&self.instead, changes) {
            (Some(instead), _) => instead.clone(),
            (None, Some(changes)) if changes.files.is_empty() => {
                match self.side == Side::Branch && changes.base.is_some() {
                    true => "This branch has no changes yet.".into(),
                    false => "Nothing has changed since the last commit.".into(),
                }
            }
            _ => return None,
        };
        Some(words)
    }
}

async fn watch(this: WeakEntity<ChangesView>, cx: &mut gpui::AsyncApp) {
    loop {
        let started = cx.background_executor().now();
        let Ok(look) = this.update(cx, |this, cx| this.look(cx)) else {
            return;
        };
        let look = look.await;
        if this.update(cx, |this, cx| this.saw(look, cx)).is_err() {
            return;
        }
        let took = cx.background_executor().now() - started;
        cx.background_executor()
            .timer(LOOK_AGAIN.max(took * TIMES_AS_LONG))
            .await;
        while let Ok(false) = this.update(cx, |this, _| this.is_drawn) {
            cx.background_executor().timer(LOOK_AGAIN).await;
        }
    }
}

pub fn counted(added: usize, removed: usize) -> impl IntoElement {
    div()
        .flex_none()
        .flex()
        .gap_1p5()
        .text_size(px(theme::SMALL_SIZE))
        .font_family(theme::MONO_FONT)
        .when(added > 0, |counts| {
            counts.child(
                div()
                    .text_color(theme::success())
                    .child(format!("+{added}")),
            )
        })
        .when(removed > 0, |counts| {
            counts.child(
                div()
                    .text_color(theme::danger())
                    .child(format!("\u{2212}{removed}")),
            )
        })
}

impl Render for ChangesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.is_drawn = true;
        if let Some(form) = self.form_shown() {
            return pane("changes", Role::Region, "Changes", &self.focus_handle)
                .key_context(CONTEXT)
                .size_full()
                .bg(theme::background())
                .child(form.clone());
        }
        let problem = self
            .asking
            .update(cx, |asking, cx| asking.render_what_went_wrong(cx));
        let opening = self.opening.as_ref();
        let opening = opening.map(|opening| self.render_opening(opening, cx));
        let body = match self.nothing() {
            Some(words) => ui::centered_words(words)
                .text_size(px(theme::LABEL_SIZE))
                .into_any_element(),
            None => div()
                .id("changed-files")
                .role(Role::List)
                .aria_label("Changed files")
                .size_full()
                .child(
                    list(
                        self.list.clone(),
                        cx.processor(|this, row: usize, _, cx| this.render_row(row, cx)),
                    )
                    .size_full(),
                )
                .into_any_element(),
        };
        let has_toolbar = self.changes.is_some();
        let left_out = self.changes.as_ref().map_or(0, |changes| changes.left_out);
        pane("changes", Role::Region, "Changes", &self.focus_handle)
            .key_context(CONTEXT)
            .on_key_down(cx.listener(Self::key_down))
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::background())
            .when(has_toolbar, |changes| {
                changes.child(self.render_toolbar(cx))
            })
            .child(div().flex_1().min_h_0().child(body))
            .when(left_out > 0, |changes| {
                changes.child(
                    div()
                        .flex_none()
                        .px_3()
                        .py_2()
                        .border_t_1()
                        .border_color(theme::border())
                        .text_size(px(theme::SMALL_SIZE))
                        .text_color(theme::muted())
                        .child(match left_out {
                            1 => "1 more file is not listed.".to_owned(),
                            _ => format!("{left_out} more files are not listed."),
                        }),
                )
            })
            .children(problem.map(|problem| {
                div()
                    .flex_none()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(theme::border())
                    .text_size(px(theme::LABEL_SIZE))
                    .child(problem)
            }))
            .children(opening)
    }
}
