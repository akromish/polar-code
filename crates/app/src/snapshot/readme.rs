use image::{Rgba, RgbaImage};
use serde_json::json;

use super::chats::{Crew, rename, told, toolbox_of};
use super::*;
use crate::theme::{self, Scheme};

const SIZE: (f32, f32) = (1212., 833.);
const CORNER: f32 = 16.;
const LIGHT_RADIUS: f32 = 7.;
const LIGHTS: [(f32, [u8; 3]); 3] = [
    (23., [0xff, 0x5f, 0x57]),
    (46., [0xfe, 0xbc, 0x2e]),
    (69., [0x28, 0xc8, 0x40]),
];
const LIGHTS_FROM_TOP: f32 = 24.5;

const ANSWER: &str =
    "An upload goes live in four steps. I started one agent on each half, and will put \
their work together when both are done.

```mermaid
flowchart LR
    A[Upload] --> B{Seen before?}
    B -->|Yes| C[Skip it]
    B -->|No| D[Check the video]
    D --> E[Review]
    E -->|Approved| F[Live]
    E -->|Rejected| G[Tell the author]
```

- **Upload and check** are in `upload.rs`, with a test for each way in.
- **Review** waits for a person, so nothing goes live by itself.";

fn over(under: Rgba<u8>, ink: [u8; 3], share: f32) -> Rgba<u8> {
    let mix = |at: usize| {
        (f32::from(under.0[at]) * (1. - share) + f32::from(ink[at]) * share).round() as u8
    };
    Rgba([mix(0), mix(1), mix(2), under.0[3]])
}

fn as_a_window(mut picture: RgbaImage, edge: gpui::Rgba) -> RgbaImage {
    let scale = picture.width() as f32 / SIZE.0;
    let edge = [edge.r, edge.g, edge.b].map(|channel| (channel * 255.).round() as u8);
    for (x, y, pixel) in picture.enumerate_pixels_mut() {
        let (x, y) = ((x as f32 + 0.5) / scale, (y as f32 + 0.5) / scale);
        for (center, color) in LIGHTS {
            let away = (x - center).hypot(y - LIGHTS_FROM_TOP);
            let share = ((LIGHT_RADIUS - away) * scale + 0.5).clamp(0., 1.);
            *pixel = over(*pixel, color, share);
        }
        let past = |at: f32, end: f32| (at - (end - CORNER)).max(CORNER - at);
        let (right, down) = (past(x, SIZE.0), past(y, SIZE.1));
        let depth = match right > 0. && down > 0. {
            true => CORNER - right.hypot(down),
            false => CORNER - right.max(down),
        };
        if depth < 1. {
            *pixel = over(*pixel, edge, 1.);
        }
        pixel.0[3] = ((depth * scale + 0.5).clamp(0., 1.) * 255.).round() as u8;
    }
    picture
}

fn seed(store: &ThreadStore) {
    let chat = |title: &str, harness: &str, model: &str, minutes: u64, unseen: bool| {
        let id = HarnessId::new(harness);
        let mut meta = ThreadMeta::new(ThreadId::generate(), title, id, "/tmp".into());
        meta.model = Some(model.into());
        meta.updated_at -= minutes * 60_000;
        meta.status_changed_at = Some(meta.updated_at);
        meta.unseen = unseen.then_some(polar_core::Unseen::Reply);
        meta
    };
    let mut done = chat("Release notes", "claude", "opus", 600, false);
    done.completed_at = Some(done.updated_at);
    for meta in [
        chat("Faster checks on Linux", "codex", "gpt", 4, true),
        chat("Why the cache misses", "pi", "openrouter", 26, false),
        chat("Tidy the settings screen", "opencode", "any", 95, false),
        done,
    ] {
        store.save_meta(&meta).unwrap();
    }
}

#[test]
#[ignore = "writes the pictures of the README into docs/screenshots"]
fn readme_pictures() {
    let crew = Crew::default();
    let sockets = tempfile::tempdir().unwrap();
    let socket = sockets.path().join("tools.sock");
    let tools = polar_engine::AppTools::start_at(socket, "/Applications/Polar Code".into());
    let mut app = open_workspace_changed(vec![Arc::new(crew.clone())], SIZE, seed, |options| {
        options.app_tools = Some(tools.unwrap())
    });
    with_app_keys(&mut app);
    let home = app.home();
    app.wait_until("the models are listed", |cx| {
        home.read(cx).model_id().is_some()
    });
    let (thread, _) = app.start_chat("Build the upload flow. Let two agents share the work.");
    let chat = app
        .cx
        .update(|cx| thread.read(cx).state().meta().id.clone());
    rename(&mut app, &chat, "Upload flow");
    let toolbox = toolbox_of(&mut app, sockets, chat);
    for (title, model) in [("Upload and check", "Opus 5.5"), ("Review", "Sonnet 5.5")] {
        let arguments = json!({
            "task": "Build it.", "title": title, "worktree": false, "model": model,
        });
        told(&mut app, &toolbox, "chat_start", arguments);
    }
    crew.reply(0, ANSWER);
    app.cx.run_until_parked();
    for (scheme, name) in [(Scheme::Light, "chat-light"), (Scheme::Dark, "chat-dark")] {
        app.cx.update(|cx| crate::ui::apply_theme(scheme, cx));
        for _ in 0..3 {
            app.cx.run_until_parked();
            app.cx.capture_screenshot(app.window.into()).unwrap();
        }
        let shot = app.cx.capture_screenshot(app.window.into()).unwrap();
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/screenshots")
            .join(format!("{name}.png"));
        as_a_window(shot, theme::border()).save(path).unwrap();
    }
}
