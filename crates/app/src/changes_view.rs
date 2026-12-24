use std::collections::BTreeSet;
use std::ops::RangeInclusive;

use gpui::{
    AnyElement, App, Context, Div, Entity, FocusHandle, KeyDownEvent, ListAlignment, ListOffset,
    ListState, MouseButton, MouseDownEvent, MouseMoveEvent, Role, SharedString, Subscription,
    Window, div, list, prelude::*, px,
};
use polar_core::changes::{Changed, Changes, Count, Kind, Line, Mark, Seen, Side, Wanted};
use polar_core::{FileLink, now_millis};

use crate::theme;
use crate::thread::Thread;
use crate::ui::{
    self, Icon, OpenFile, compact_icon_button, disclosure, pane, quiet_icon_button, segments,
};

pub const CHANGES: &str = "Changes";
pub const CONTEXT: &str = "ChangesView";

const LOOK_AGAIN: u64 = 30_000;
const LOOK_AGAIN_AT_WORK: u64 = 4_000;
const OVERDRAW: f32 = 400.;
const ROW_HEIGHT: f32 = 28.;
const LINE_HEIGHT: f32 = 16.;
const NUMBER_WIDTH: f32 = 40.;
const MARK_WIDTH: f32 = 14.;
const CHOSEN_MARK: f32 = 2.;
const TAB: &str = "    ";

#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    File(usize),
    Line { file: usize, line: usize },
    Gap,
    Note(SharedString),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    path: String,
    line: Option<usize>,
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

pub struct ChangesView {
    thread: Entity<Thread>,
    side: Side,
    open: BTreeSet<String>,
    changes: Option<Changes>,
    print: Option<u64>,
    problem: Option<SharedString>,
    is_looking: bool,
    looks_again: bool,
    looked_at: Option<u64>,
    was_at_work: bool,
    rows: Vec<Row>,
    list: ListState,
    chosen: Option<Chosen>,
    is_choosing: bool,
    focus_handle: FocusHandle,
    _thread: Subscription,
}

fn rows_of(changes: &Changes, open: &BTreeSet<String>) -> Vec<Row> {
    let mut rows = Vec::new();
    for (index, file) in changes.files.iter().enumerate() {
        rows.push(Row::File(index));
        if !open.contains(&file.path) {
            continue;
        }
        if let Some(was) = &file.was {
            rows.push(Row::Note(format!("It was {was}.").into()));
        }
        let Some(diff) = &file.diff else {
            rows.push(Row::Note(match file.count {
                Some(_) => "Reading\u{2026}".into(),
                None => file.why_no_lines().into(),
            }));
            continue;
        };
        if diff.lines.is_empty() {
            rows.push(Row::Note(file.why_no_lines().into()));
        }
        for (line, shown) in diff.lines.iter().enumerate() {
            if shown.follows_gap {
                rows.push(Row::Gap);
            }
            rows.push(Row::Line { file: index, line });
        }
        if diff.hidden > 0 {
            let more = format!("{} more lines are not shown here.", diff.hidden);
            rows.push(Row::Note(more.into()));
        }
    }
    if changes.hidden > 0 {
        let more = format!("{} more files are not shown here.", changes.hidden);
        rows.push(Row::Note(more.into()));
    }
    rows
}

fn word(kind: Kind) -> Option<&'static str> {
    match kind {
        Kind::Added => Some("new"),
        Kind::Renamed => Some("renamed"),
        Kind::Deleted => Some("deleted"),
        Kind::Modified => None,
    }
}

fn spoken(file: &Changed) -> String {
    let word = word(file.kind).unwrap_or("changed");
    match file.count {
        Some(Count { added, removed }) => {
            format!("{}, {word}, {added} added, {removed} removed", file.path)
        }
        None => format!("{}, {word}", file.path),
    }
}

fn counted(Count { added, removed }: Count) -> Div {
    let number = |sign: char, count: usize, ink| {
        (count > 0).then(|| div().text_color(ink).child(format!("{sign}{count}")))
    };
    div()
        .flex_none()
        .flex()
        .gap_1p5()
        .font_family(theme::MONO_FONT)
        .text_size(px(theme::SMALL_SIZE))
        .children(number('+', added, theme::success()))
        .children(number('\u{2212}', removed, theme::danger()))
}

impl ChangesView {
    pub fn new(thread: Entity<Thread>, cx: &mut Context<Self>) -> Self {
        let _thread = cx.observe(&thread, |this, thread, cx| {
            let is_at_work = thread.read(cx).state().is_busy();
            if std::mem::replace(&mut this.was_at_work, is_at_work) && !is_at_work {
                this.looked_at = None;
            }
        });
        let was_at_work = thread.read(cx).state().is_busy();
        Self {
            thread,
            side: Side::default(),
            open: BTreeSet::new(),
            changes: None,
            print: None,
            problem: None,
            is_looking: false,
            looks_again: false,
            looked_at: None,
            was_at_work,
            rows: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(OVERDRAW)),
            chosen: None,
            is_choosing: false,
            focus_handle: cx.focus_handle(),
            _thread,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus_handle, cx);
    }

    pub fn has_keyboard(&self, window: &Window, cx: &App) -> bool {
        self.focus_handle.contains_focused(window, cx)
    }

    #[cfg(test)]
    pub(crate) fn changes(&self) -> Option<&Changes> {
        self.changes.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn problem(&self) -> Option<&SharedString> {
        self.problem.as_ref()
    }

    pub fn look(&mut self, cx: &mut Context<Self>) {
        if self.is_looking {
            self.looks_again = true;
            return;
        }
        self.is_looking = true;
        self.looked_at = Some(now_millis());
        let side = self.side;
        let open = self.open.iter().cloned().collect();
        let thread = self.thread.read(cx);
        let wanted = Wanted::of(thread.state().meta(), side, open, self.print);
        let disk = thread.disk();
        let looking = cx.background_spawn(async move { disk.changes(wanted).await });
        cx.spawn(async move |this, cx| {
            let looked = looking.await;
            this.update(cx, |this, cx| {
                this.is_looking = false;
                if side == this.side {
                    match looked {
                        Ok(Ok(seen)) => this.show(seen),
                        Ok(Err(problem)) => this.problem = Some(problem.to_string().into()),
                        Err(error) => this.problem = Some(format!("{error:#}").into()),
                    }
                }
                if std::mem::take(&mut this.looks_again) {
                    this.look(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn look_when_due(&mut self, cx: &mut Context<Self>) {
        let wait = match self.was_at_work {
            true => LOOK_AGAIN_AT_WORK,
            false => LOOK_AGAIN,
        };
        let is_due = |looked: u64| now_millis().saturating_sub(looked) >= wait;
        if self.looked_at.is_none_or(is_due) {
            self.look(cx);
        }
    }

    fn show(&mut self, seen: Seen) {
        self.problem = None;
        self.print = Some(seen.print);
        let Some(changes) = seen.changes else {
            return;
        };
        let place = self.place();
        let is_still_there = self.chosen.as_ref().is_some_and(|chosen| {
            let diff_in = |changes: &Changes| {
                let mut files = changes.files.iter();
                let file = files.find(|file| file.path == chosen.path)?;
                file.diff.clone()
            };
            let before = self.changes.as_ref().and_then(diff_in);
            before.is_some() && before == diff_in(&changes)
        });
        if !is_still_there {
            self.chosen = None;
        }
        self.changes = Some(changes);
        self.lay_out(place);
    }

    fn place(&self) -> Option<(Place, ListOffset)> {
        let top = self.list.logical_scroll_top();
        let changes = self.changes.as_ref()?;
        let (file, line) = self
            .rows
            .get(..=top.item_ix)?
            .iter()
            .rev()
            .find_map(|row| {
                Some(match row {
                    Row::File(file) => (*file, None),
                    Row::Line { file, line } => (*file, Some(*line)),
                    Row::Gap | Row::Note(_) => return None,
                })
            })?;
        let path = changes.files.get(file)?.path.clone();
        Some((Place { path, line }, top))
    }

    fn row_of(&self, place: &Place) -> Option<usize> {
        let changes = self.changes.as_ref()?;
        let is_file = |file: &usize| {
            let file = changes.files.get(*file);
            file.is_some_and(|file| file.path == place.path)
        };
        let is_it = |row: &Row| match (row, place.line) {
            (Row::Line { file, line }, Some(wanted)) => *line == wanted && is_file(file),
            (Row::File(file), None) => is_file(file),
            _ => false,
        };
        let heading = |row: &Row| matches!(row, Row::File(file) if is_file(file));
        let mut rows = self.rows.iter();
        let found = rows.position(is_it);
        found.or_else(|| self.rows.iter().position(heading))
    }

    fn lay_out(&mut self, place: Option<(Place, ListOffset)>) {
        let changes = self.changes.as_ref();
        self.rows = changes
            .map(|changes| rows_of(changes, &self.open))
            .unwrap_or_default();
        self.list.reset(self.rows.len());
        if let Some((place, top)) = place
            && let Some(row) = self.row_of(&place)
        {
            self.list.scroll_to(ListOffset {
                item_ix: row,
                offset_in_item: top.offset_in_item,
            });
        }
    }

    pub(crate) fn toggle(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.open.remove(path) {
            if self.chosen.as_ref().is_some_and(|it| it.path == path) {
                self.chosen = None;
            }
        } else {
            self.open.insert(path.to_owned());
            self.look(cx);
        }
        let place = self.place();
        self.lay_out(place);
        cx.notify();
    }

    pub(crate) fn choose_side(&mut self, side: Side, cx: &mut Context<Self>) {
        if self.side == side {
            return;
        }
        self.side = side;
        self.chosen = None;
        self.look(cx);
        cx.notify();
    }

    pub(crate) fn choose(
        &mut self,
        path: &str,
        line: usize,
        extends: bool,
        cx: &mut Context<Self>,
    ) {
        let before = self.chosen.take();
        self.chosen = match before {
            Some(chosen) if extends && chosen.path == path => Some(Chosen { to: line, ..chosen }),
            Some(chosen) if chosen.path == path && chosen.lines() == (line..=line) => None,
            _ => Some(Chosen {
                path: path.to_owned(),
                from: line,
                to: line,
            }),
        };
        cx.notify();
    }

    fn drag_to(&mut self, path: &str, line: usize, cx: &mut Context<Self>) {
        let chosen = self.chosen.as_mut().filter(|chosen| chosen.path == path);
        if let Some(chosen) = chosen.filter(|chosen| chosen.to != line) {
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
        let Some(changes) = &self.changes else {
            return;
        };
        let chosen = self.chosen.clone();
        let is_open_to = |file: usize| {
            let path = changes.files.get(file).map(|file| &file.path);
            !extends || chosen.as_ref().is_none_or(|it| Some(&it.path) == path)
        };
        let is_line = |row: &usize| match &self.rows[*row] {
            Row::Line { file, .. } => is_open_to(*file),
            _ => false,
        };
        let current = chosen.as_ref().and_then(|chosen| {
            self.row_of(&Place {
                path: chosen.path.clone(),
                line: Some(chosen.to),
            })
        });
        let next = match (current, forward) {
            (Some(row), true) => (row + 1..self.rows.len()).find(is_line),
            (Some(row), false) => (0..row).rev().find(is_line),
            (None, _) => {
                let top = self.list.logical_scroll_top().item_ix;
                (top..self.rows.len()).find(is_line)
            }
        };
        let Some(row) = next else {
            return;
        };
        if let Row::Line { file, line } = self.rows[row] {
            let path = changes.files[file].path.clone();
            self.choose(&path, line, extends, cx);
            self.list.scroll_to_reveal_item(row);
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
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

    fn render_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let changes = self.changes.as_ref();
        let base = changes.and_then(|changes| changes.base.as_ref());
        let since = match (base, self.side) {
            (Some(base), Side::Branch) => format!("since {}", base.label()),
            _ => "since the last commit".to_owned(),
        };
        let this = cx.entity();
        ui::toolbar()
            .gap_2()
            .pl_3()
            .when(base.is_some(), |toolbar| {
                toolbar.child(segments(
                    "changes-side",
                    "Which changes",
                    &[
                        (Side::Branch, "Branch"),
                        (Side::NotCommitted, "Not committed"),
                    ],
                    self.side,
                    move |side, _, cx| this.update(cx, |this, cx| this.choose_side(side, cx)),
                ))
            })
            .child(
                ui::title_text(since)
                    .flex_1()
                    .text_size(px(theme::SMALL_SIZE))
                    .text_color(theme::muted()),
            )
            .children(changes.map(|changes| counted(changes.total)))
            .child(
                quiet_icon_button("look-again", Icon::Reload, "Look again")
                    .flex_none()
                    .on_click(cx.listener(|this, _, _, cx| this.look(cx))),
            )
    }

    fn render_file(&self, index: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let changes = self.changes.as_ref()?;
        let file = changes.files.get(index)?;
        let path = file.path.clone();
        let is_open = self.open.contains(&path);
        let link = (file.kind != Kind::Deleted).then(|| FileLink {
            path: changes.root.join(&path),
            line: file.first_line(),
        });
        let id = SharedString::from(format!("changed-{path}"));
        let toggled = path.clone();
        let heading = disclosure(id, spoken(file), is_open)
            .child(ui::title_text(path.clone()).text_color(theme::text()))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(&toggled, cx)));
        Some(
            div()
                .h(px(ROW_HEIGHT))
                .px_4()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().min_w_0().child(heading))
                .children(
                    word(file.kind)
                        .map(|word| div().flex_none().text_color(theme::muted()).child(word)),
                )
                .children(file.count.map(counted))
                .children(link.map(|link| {
                    let name = format!("Open {path}");
                    let id = SharedString::from(format!("open-{path}"));
                    compact_icon_button(id, Icon::File, name).on_click(move |_, window, cx| {
                        window.dispatch_action(Box::new(OpenFile(link.clone())), cx);
                    })
                }))
                .into_any_element(),
        )
    }

    fn render_line(&self, file: usize, line: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let changed = self.changes.as_ref()?.files.get(file)?;
        let shown: &Line = changed.diff.as_ref()?.lines.get(line)?;
        let is_chosen = self
            .chosen
            .as_ref()
            .is_some_and(|it| it.path == changed.path && it.lines().contains(&line));
        let (ink, ground, how) = match shown.mark {
            Mark::Added => (theme::success(), Some(theme::added()), "added"),
            Mark::Removed => (theme::danger(), Some(theme::removed()), "removed"),
            Mark::Kept => {
                let ground = is_chosen.then(theme::selected);
                (theme::muted(), ground, "kept")
            }
        };
        let number = shown.new.or(shown.old).unwrap_or_default();
        let name = format!("Line {number}, {how}: {}", shown.text);
        let (pressed, dragged) = (changed.path.clone(), changed.path.clone());
        let element = div()
            .id(SharedString::from(format!("line-{line}-{}", changed.path)))
            .role(Role::ListItem)
            .aria_label(name)
            .aria_selected(is_chosen)
            .relative()
            .min_h(px(LINE_HEIGHT))
            .px_4()
            .flex()
            .font_family(theme::MONO_FONT)
            .text_size(px(theme::SMALL_SIZE))
            .line_height(px(LINE_HEIGHT))
            .text_color(ink)
            .when_some(ground, |line, ground| line.bg(ground))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.is_choosing = true;
                    this.choose(&pressed, line, event.modifiers.shift, cx);
                }),
            )
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                this.is_choosing &= event.dragging();
                if this.is_choosing {
                    this.drag_to(&dragged, line, cx);
                }
            }))
            .when(is_chosen, |line| {
                line.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(CHOSEN_MARK))
                        .bg(theme::accent()),
                )
            })
            .child(
                div()
                    .flex_none()
                    .w(px(NUMBER_WIDTH))
                    .pr_2()
                    .text_right()
                    .child(number.to_string()),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(MARK_WIDTH))
                    .child(shown.mark.sign().to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(shown.text.replace('\t', TAB)),
            );
        Some(element.into_any_element())
    }

    fn render_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let row = match self.rows.get(index) {
            Some(Row::File(file)) => self.render_file(*file, cx),
            Some(Row::Line { file, line }) => self.render_line(*file, *line, cx),
            Some(Row::Gap) => Some(
                div()
                    .h(px(LINE_HEIGHT))
                    .flex()
                    .items_center()
                    .child(div().w_full().h(px(1.)).bg(theme::border()))
                    .into_any_element(),
            ),
            Some(Row::Note(text)) => Some(
                div()
                    .px_4()
                    .py_1()
                    .text_size(px(theme::SMALL_SIZE))
                    .text_color(theme::muted())
                    .child(text.clone())
                    .into_any_element(),
            ),
            None => None,
        };
        row.unwrap_or_else(|| div().into_any_element())
    }

    fn render_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let alone = |text: SharedString| {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .p_6()
                .text_center()
                .text_color(theme::muted())
                .child(text)
                .into_any_element()
        };
        match (&self.changes, &self.problem) {
            (None, Some(problem)) => alone(problem.clone()),
            (None, None) => div().flex_1().into_any_element(),
            (Some(changes), None) if changes.files.is_empty() => alone(match changes.side {
                Side::Branch => "This branch has no changes yet.".into(),
                Side::NotCommitted => "Everything is committed.".into(),
            }),
            (Some(_), problem) => {
                let rows = list(
                    self.list.clone(),
                    cx.processor(|this, index: usize, _, cx| this.render_row(index, cx)),
                );
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .children(problem.clone().map(|problem| {
                        div()
                            .flex_none()
                            .px_4()
                            .pt_2()
                            .text_color(theme::danger())
                            .child(problem)
                    }))
                    .child(
                        div()
                            .id("changed-files")
                            .role(Role::List)
                            .aria_label("Changed files")
                            .flex_1()
                            .min_h_0()
                            .py_2()
                            .flex()
                            .flex_col()
                            .child(rows.flex_1().min_h_0()),
                    )
                    .into_any_element()
            }
        }
    }
}

impl Render for ChangesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        pane("changes", Role::Region, CHANGES, &self.focus_handle)
            .key_context(CONTEXT)
            .on_key_down(cx.listener(Self::key_down))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::background())
            .text_size(px(theme::LABEL_SIZE))
            .child(self.render_toolbar(cx))
            .child(self.render_body(cx))
    }
}
