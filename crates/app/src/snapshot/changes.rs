use std::fs;
use std::path::Path;

use super::chats::Crew;
use super::*;
use crate::changes_view::{ChangesView, LOOK_AGAIN};

const SIZE: (f32, f32) = (1280., 900.);
const CACHE: &str = "src/tiles/cache.rs";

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

fn checkout_with_changes(folder: &Path) {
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

fn chat_about(store: &ThreadStore, folder: &Path) {
    let id = ThreadId::generate();
    let harness = HarnessId::new("claude");
    let mut meta = ThreadMeta::new(id, "Cache the tiles", harness, folder.to_owned());
    meta.repo = Some("app".into());
    store.save_meta(&meta).unwrap();
}

fn open_changes(folder: &Path) -> (Harnessed, Entity<ChangesView>) {
    checkout_with_changes(folder);
    let mut app = open_workspace_changed(
        vec![Arc::new(Crew::default())],
        SIZE,
        |store| chat_about(store, folder),
        |_| {},
    );
    with_app_keys(&mut app);
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            let id = workspace.threads()[0].id.clone();
            workspace.select(id, window, cx);
        })
        .unwrap();
    app.press("cmd-shift-g");
    let (panel, open) = panel_of(&mut app);
    assert!(open, "the panel is open");
    let view = app.cx.update(|cx| panel.read(cx).changes()).unwrap();
    app.wait_until("the changes are read", |cx| {
        view.read(cx).paths() == ["docs/tiles.md", "notes.txt", CACHE, "src/tiles/name.rs"]
    });
    (app, view)
}

fn look_again(app: &mut Harnessed) {
    app.cx.capture_screenshot(app.window.into()).unwrap();
    app.cx.run_until_parked();
    app.cx.advance_clock(LOOK_AGAIN);
    app.cx.run_until_parked();
}

fn has_chosen(app: &mut Harnessed, view: &Entity<ChangesView>) -> bool {
    app.cx.update(|cx| view.read(cx).has_chosen())
}

#[test]
fn chosen_lines_of_a_change_go_into_the_chat() {
    let work = tempfile::tempdir().unwrap();
    let (mut app, view) = open_changes(&work.path().join("app"));
    app.press("down shift-down shift-down");
    let window = app.window;
    app.cx
        .update(|cx| crate::ui::apply_theme(crate::theme::Scheme::Light, cx));
    app.cx.capture_screenshot(window.into()).unwrap();
    app.save_snapshot("changes-chosen-light.png", SIZE);
    app.cx
        .update(|cx| crate::ui::apply_theme(crate::theme::Scheme::Dark, cx));
    app.cx.capture_screenshot(window.into()).unwrap();
    app.save_snapshot("changes-chosen.png", SIZE);

    app.press("cmd-l");
    let text = composer_text(&mut app);
    assert!(
        text.contains("From the changes in `docs/tiles.md`, lines 1 to 3"),
        "{text}"
    );
    assert!(text.contains("```diff\n+# Tiles\n"), "{text}");
    assert!(!has_chosen(&mut app, &view), "it is in the chat now");
}

#[test]
fn chosen_lines_stay_chosen_until_their_file_changes() {
    let work = tempfile::tempdir().unwrap();
    let folder = work.path().join("app");
    let (mut app, view) = open_changes(&folder);
    app.press("down shift-down");
    assert!(has_chosen(&mut app, &view));
    fs::write(folder.join("another.txt"), "new\n").unwrap();
    look_again(&mut app);
    app.wait_until("another file is listed", |cx| {
        view.read(cx).paths().contains(&"another.txt".to_owned())
    });
    assert!(has_chosen(&mut app, &view));
    fs::write(folder.join("docs/tiles.md"), "# Tiles\n").unwrap();
    look_again(&mut app);
    app.wait_until("nothing is chosen any more", |cx| {
        !view.read(cx).has_chosen()
    });
}
