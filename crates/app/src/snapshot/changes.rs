use std::fs;
use std::path::Path;

use polar_core::changes::Side;

use super::chats::Crew;
use super::*;
use crate::changes_view::ChangesView;
use crate::workspace::PULL_TICK;

const SIZE: (f32, f32) = (1280., 900.);

const BEFORE: &str = "use std::fs;

pub struct Cache {
    folder: PathBuf,
}

impl Cache {
    pub fn load(&self, tile: Tile) -> Option<Image> {
        let guard = self.lock();
        let bytes = fs::read(self.path(tile)).ok()?;
        drop(guard);
        Image::decode(&bytes)
    }

    fn path(&self, tile: Tile) -> PathBuf {
        self.folder.join(tile.name())
    }

    pub fn clear(&self) {
        fs::remove_dir_all(&self.folder).ok();
    }
}
";

pub(super) fn checkout_with_changes(folder: &Path) {
    let write = |name: &str, text: &str| {
        let path = folder.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    fs::create_dir_all(folder).unwrap();
    git(folder, &["init", "-q", "-b", "main"]);
    write("src/tiles/cache.rs", BEFORE);
    write("src/tiles/old_name.rs", &BEFORE.repeat(2));
    write("notes.txt", "Remember the tiles.\n");
    git(folder, &["add", "--all"]);
    git(folder, &["commit", "-q", "-m", "First"]);
    git(folder, &["switch", "-q", "-c", "polar/cache"]);
    git(
        folder,
        &["mv", "src/tiles/old_name.rs", "src/tiles/name.rs"],
    );
    git(folder, &["rm", "-q", "notes.txt"]);
    git(folder, &["commit", "-q", "-m", "Tidy up"]);
    let after = BEFORE
        .replace("        let guard = self.lock();\n", "")
        .replace(
            "        drop(guard);\n",
            "        let _guard = self.lock();\n",
        )
        .replace(
            ".ok();\n",
            ".expect(\"the cache's own folder, which nothing else in this program writes to\");\n",
        );
    write("src/tiles/cache.rs", &after);
    write("docs/tiles.md", "# Tiles\n\nThey are kept for a week.\n");
}

pub(super) fn chat_about(store: &ThreadStore, folder: &Path) {
    let id = ThreadId::generate();
    let harness = HarnessId::new("claude");
    let mut meta = ThreadMeta::new(id, "Cache the tiles", harness, folder.to_owned());
    meta.repo = Some("app".into());
    store.save_meta(&meta).unwrap();
}

fn changes_of(app: &mut Harnessed) -> Entity<ChangesView> {
    let (panel, open) = panel_of(app);
    assert!(open, "the panel is open");
    let shown = app.cx.update(|cx| panel.read(cx).changes_shown().cloned());
    shown.expect("the changes are in front")
}

pub(super) fn paths(cx: &App, view: &Entity<ChangesView>) -> Vec<String> {
    let changes = view.read(cx).changes();
    let files = changes.into_iter().flat_map(|changes| &changes.files);
    files.map(|file| file.path.clone()).collect()
}

pub(super) fn has_lines(cx: &App, view: &Entity<ChangesView>, path: &str) -> bool {
    let changes = view.read(cx).changes();
    let mut files = changes.into_iter().flat_map(|changes| &changes.files);
    files.any(|file| file.path == path && file.diff.is_some())
}

#[test]
fn what_a_chat_changed_is_read_beside_it_and_lines_of_it_go_into_the_chat() {
    let work = tempfile::tempdir().unwrap();
    let folder = work.path().join("app");
    checkout_with_changes(&folder);
    let mut app = open_workspace_changed(
        vec![Arc::new(Crew::default())],
        SIZE,
        |store| chat_about(store, &folder),
        |_| {},
    );
    with_app_keys(&mut app);
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            let id = workspace.threads()[0].id.clone();
            workspace.select(id, window, cx);
        })
        .unwrap();
    app.press("cmd-j");
    app.save_snapshot("panel-changes.png", SIZE);
    app.press("c");
    let view = changes_of(&mut app);
    let cache = "src/tiles/cache.rs";
    app.wait_until("the changes are read", |cx| {
        paths(cx, &view) == ["docs/tiles.md", "notes.txt", cache, "src/tiles/name.rs"]
    });
    app.save_snapshot("changes-closed.png", SIZE);

    let toggle = |app: &mut Harnessed, path: &str| {
        app.cx
            .update(|cx| view.update(cx, |view, cx| view.toggle(path, cx)));
    };
    for path in [cache, "src/tiles/name.rs", "docs/tiles.md"] {
        toggle(&mut app, path);
    }
    app.wait_until("the files are open", |cx| {
        has_lines(cx, &view, cache) && has_lines(cx, &view, "docs/tiles.md")
    });
    toggle(&mut app, "docs/tiles.md");
    app.press("down shift-down shift-down");
    let window = app.window;
    app.cx
        .update(|cx| crate::ui::apply_theme(crate::theme::Scheme::Light, cx));
    app.cx.capture_screenshot(window.into()).unwrap();
    app.save_snapshot("changes-light.png", SIZE);
    app.cx
        .update(|cx| crate::ui::apply_theme(crate::theme::Scheme::Dark, cx));
    app.cx.capture_screenshot(window.into()).unwrap();
    app.save_snapshot("changes.png", SIZE);

    app.press("cmd-l");
    let text = composer_text(&mut app);
    assert!(
        text.contains("From the changes in `src/tiles/cache.rs`, lines 6 to 8"),
        "{text}"
    );
    assert!(text.contains("```diff\n"), "{text}");
    let has_chosen = app.cx.update(|cx| view.read(cx).has_chosen());
    assert!(!has_chosen, "what was added is no longer chosen");

    app.cx.update(|cx| {
        view.update(cx, |view, cx| view.choose_side(Side::NotCommitted, cx));
    });
    app.wait_until("only what is not committed is listed", |cx| {
        paths(cx, &view) == ["docs/tiles.md", cache]
    });
    app.save_snapshot("changes-not-committed.png", SIZE);

    git(&folder, &["add", "--all"]);
    git(&folder, &["commit", "-q", "-m", "Cache"]);
    app.cx
        .update(|cx| view.update(cx, |view, cx| view.look(cx)));
    app.wait_until("everything is committed", |cx| {
        view.read(cx).changes().is_some() && paths(cx, &view).is_empty()
    });
    app.save_snapshot("changes-none.png", SIZE);
}

#[test]
fn chosen_lines_stay_chosen_until_their_file_changes() {
    let work = tempfile::tempdir().unwrap();
    let folder = work.path().join("app");
    checkout_with_changes(&folder);
    let mut app = open_workspace_changed(
        vec![Arc::new(Crew::default())],
        SIZE,
        |store| chat_about(store, &folder),
        |_| {},
    );
    with_app_keys(&mut app);
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            let id = workspace.threads()[0].id.clone();
            workspace.select(id, window, cx);
        })
        .unwrap();
    app.press("cmd-j c");
    let view = changes_of(&mut app);
    let path = "docs/tiles.md";
    app.cx
        .update(|cx| view.update(cx, |view, cx| view.toggle(path, cx)));
    app.wait_until("the file is open", |cx| has_lines(cx, &view, path));
    let choose = |app: &mut Harnessed, line: usize, extends: bool| {
        app.cx
            .update(|cx| view.update(cx, |view, cx| view.choose(path, line, extends, cx)));
    };
    let look = |app: &mut Harnessed| {
        app.cx
            .update(|cx| view.update(cx, |view, cx| view.look(cx)));
    };
    choose(&mut app, 2, false);
    choose(&mut app, 0, true);
    fs::write(folder.join("another.txt"), "new\n").unwrap();
    look(&mut app);
    app.wait_until("another file is listed", |cx| {
        paths(cx, &view).contains(&"another.txt".to_owned())
    });
    assert!(app.cx.update(|cx| view.read(cx).has_chosen()));
    fs::write(folder.join(path), "# Tiles\n").unwrap();
    look(&mut app);
    app.wait_until("nothing is chosen any more", |cx| {
        !view.read(cx).has_chosen()
    });

    fs::remove_dir_all(&folder).unwrap();
    look(&mut app);
    app.wait_until("it says what is wrong", |cx| {
        view.read(cx).problem().is_some()
    });
    assert!(!app.cx.update(|cx| paths(cx, &view).is_empty()));
    app.save_snapshot("changes-problem.png", SIZE);
    app.cx.advance_clock(PULL_TICK);
}
