use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use polar_core::pulls::{NewCommit, Next, Stage};
use polar_core::{ModelChoice, Prompt, Worktree};
use polar_forge::FakeForge;

use super::chats::Crew;
use super::pulls::{SIZE, TITLE, chat_with_a_request, go_on, pull_of, save_both, says};
use super::*;
use crate::changes_view::ChangesView;
use crate::pull_form::PullForm;

const REPLY: &str = "<title>Keep the map's tiles between launches</title>\
<commit>Keep tiles on disk for a week</commit>\
<text>The map loaded every tile again at each launch.\n\n\
- Keep tiles on disk\n- Drop them after a week</text>";

#[derive(Clone, Default)]
pub(super) struct Writer(pub(super) Crew);

impl Harness for Writer {
    fn id(&self) -> HarnessId {
        self.0.id()
    }

    fn name(&self) -> &str {
        self.0.name()
    }

    fn capabilities(&self) -> Capabilities {
        self.0.capabilities()
    }

    fn models(&self) -> anyhow::Result<Vec<Model>> {
        self.0.models()
    }

    fn title_model(&self) -> Option<ModelChoice> {
        Some(ModelChoice {
            model: "haiku".into(),
            effort: None,
        })
    }

    fn complete(&self, _: &Prompt) -> anyhow::Result<String> {
        Ok(REPLY.to_owned())
    }

    fn start(&self, options: SessionOptions) -> anyhow::Result<SessionHandle> {
        self.0.start(options)
    }
}

fn write(folder: &Path, name: &str, text: &str) {
    let path = folder.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

pub(super) fn checkout_to_open(work: &Path) -> PathBuf {
    let (hub, folder) = (work.join("hub.git"), work.join("app"));
    git(work, &["init", "-q", "--bare", hub.to_str().unwrap()]);
    fs::create_dir_all(&folder).unwrap();
    git(&folder, &["init", "-q", "-b", "main"]);
    git(&folder, &["config", "user.name", "A"]);
    git(&folder, &["config", "user.email", "a@example.com"]);
    write(&folder, "src/tiles.rs", "pub fn load() {}\n");
    git(&folder, &["add", "--all"]);
    git(&folder, &["commit", "-q", "-m", "First"]);
    let remote = "git@github.com:acme/app.git";
    git(&folder, &["remote", "add", "origin", remote]);
    let hub = hub.to_str().unwrap();
    git(&folder, &["config", "remote.origin.pushurl", hub]);
    for branch in ["main", "release"] {
        let known = format!("refs/remotes/origin/{branch}");
        git(&folder, &["update-ref", &known, "HEAD"]);
    }
    git(&folder, &["switch", "-q", "-c", "polar/cache"]);
    write(
        &folder,
        "src/tiles.rs",
        "pub fn load() {}\npub fn keep() {}\n",
    );
    git(&folder, &["commit", "-q", "--all", "-m", "Keep tiles"]);
    write(&folder, "src/cache.rs", "pub struct Cache;\n");
    write(
        &folder,
        "src/tiles.rs",
        "pub fn load() {}\npub fn hold() {}\n",
    );
    write(&folder, "notes.txt", "Ask about the lock.\n");
    folder
}

pub(super) fn chat_in(store: &ThreadStore, folder: &Path, is_alone: bool) {
    let harness = HarnessId::new("claude");
    let id = ThreadId::generate();
    let mut meta = ThreadMeta::new(id, TITLE, harness, folder.to_owned());
    meta.repo = Some("app".into());
    meta.worktree = is_alone.then(|| Worktree {
        path: folder.to_owned(),
        source: folder.parent().unwrap().join("source"),
        branch: "polar/cache".into(),
        base: git(folder, &["rev-parse", "main"]),
        left_at: None,
        from: Some("main".into()),
        merged: None,
        request: None,
    });
    store.save_meta(&meta).unwrap();
}

pub(super) fn hook(folder: &Path, name: &str, script: &str) {
    let path = folder.join(".git/hooks").join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn open_first(app: &mut Harnessed) {
    with_app_keys(app);
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            let id = workspace.threads()[0].id.clone();
            workspace.select(id, window, cx);
        })
        .unwrap();
}

struct Rig {
    app: Harnessed,
    crew: Crew,
    forge: Arc<FakeForge>,
    view: Entity<ChangesView>,
}

impl Rig {
    fn open(folder: &Path, is_alone: bool) -> Self {
        let writer = Writer::default();
        let crew = writer.0.clone();
        let forge = Arc::new(FakeForge::default());
        let mut app = open_workspace_changed(
            vec![Arc::new(writer)],
            SIZE,
            |store| chat_in(store, folder, is_alone),
            |options| options.forge = forge.clone(),
        );
        open_first(&mut app);
        app.press("cmd-shift-g");
        let (panel, _) = panel_of(&mut app);
        let view = app.cx.update(|cx| panel.read(cx).changes()).unwrap();
        app.wait_until("it is known what could be opened", |cx| {
            view.read(cx).opening().is_some()
        });
        Self {
            app,
            crew,
            forge,
            view,
        }
    }

    fn form(&mut self) -> Entity<PullForm> {
        let view = self.view.clone();
        self.app
            .window
            .update(&mut self.app.cx, |_, window, cx| {
                view.update(cx, |view, cx| view.open_form(window, cx));
            })
            .unwrap();
        self.app.cx.run_until_parked();
        let form = self.app.cx.update(|cx| view.read(cx).form());
        form.expect("the form is open")
    }

    fn create(&mut self, form: &Entity<PullForm>) {
        self.app
            .cx
            .update(|cx| form.update(cx, |form, cx| form.create(cx)));
    }
}

#[test]
fn a_pull_request_is_opened_from_the_changes_of_a_chat() {
    let work = tempfile::tempdir().unwrap();
    let folder = checkout_to_open(work.path());
    let mut rig = Rig::open(&folder, true);
    rig.app.save_snapshot("changes-to-open.png", SIZE);

    let form = rig.form();
    rig.app.wait_until("the words are written", |cx| {
        !form.read(cx).request(cx).title.is_empty()
    });
    rig.app.cx.update(|cx| {
        form.update(cx, |form, cx| form.leave_out("notes.txt", cx));
    });
    save_both(&mut rig.app, "pull-request-form");
    let asked = rig.app.cx.update(|cx| form.read(cx).request(cx));
    assert_eq!(asked.title, "Keep the map's tiles between launches");
    assert_eq!((asked.base.as_str(), asked.is_draft), ("main", false));
    assert!(asked.text.contains("- Drop them after a week"));
    let commit = NewCommit {
        files: vec!["src/cache.rs".into(), "src/tiles.rs".into()],
        message: "Keep tiles on disk for a week".into(),
    };
    assert_eq!(asked.commit, Some(commit));

    hook(
        &folder,
        "pre-commit",
        "echo 'src/cache.rs: 2 errors' >&2; exit 1",
    );
    rig.create(&form);
    let failed = |cx: &App| {
        let failure = form.read(cx).attempt().read(cx).failure()?;
        Some((failure.stage, failure.said.clone()))
    };
    rig.app
        .wait_until("the hook refuses", |cx| failed(cx).is_some());
    let (stage, said) = rig.app.cx.update(|cx| failed(cx)).unwrap();
    assert_eq!(stage, Stage::Committing);
    assert!(said.contains("2 errors"), "{said}");
    assert_eq!(rig.forge.created(), []);
    save_both(&mut rig.app, "pull-request-form-failed");

    let attempt = rig.app.cx.update(|cx| form.read(cx).attempt().clone());
    rig.app.cx.update(|cx| {
        attempt.update(cx, |attempt, cx| attempt.fix_with_the_agent(cx));
    });
    let crew = rig.crew.clone();
    let sent = || {
        let members = crew.0.lock().unwrap();
        members.iter().flat_map(|member| member.sent.clone()).next()
    };
    rig.app
        .wait_until("the agent is asked", |_| sent().is_some());
    let message = sent().unwrap();
    assert!(message.text.contains("2 errors"), "{}", message.text);
    assert!(matches!(
        message.origin,
        Some(Origin::NewPullRequest { .. })
    ));
    save_both(&mut rig.app, "pull-request-form-waits");
    rig.crew.reply(0, "The two errors are gone.");
    fs::remove_file(folder.join(".git/hooks/pre-commit")).unwrap();
    let (thread, _) = rig.app.active().unwrap();
    rig.app
        .wait_until("the agent is done", |cx| !thread.read(cx).state().is_busy());

    rig.create(&form);
    let (panel, _) = panel_of(&mut rig.app);
    rig.app.wait_until("the pull request is in front", |cx| {
        panel.read(cx).pull_shown().is_some()
    });
    let view = pull_of(&mut rig.app);
    rig.app
        .wait_until("it is read", |cx| says(cx, &view, "Ready to merge"));
    rig.app.save_snapshot("pull-request-created.png", SIZE);
    let created = rig.forge.created();
    assert_eq!(created.len(), 1);
    assert_eq!(created[0].title, asked.title);
    assert_eq!(git(&folder, &["status", "--short"]), "?? notes.txt");
    let pushed = git(&work.path().join("hub.git"), &["rev-parse", "polar/cache"]);
    assert_eq!(pushed, git(&folder, &["rev-parse", "HEAD"]));
    let changes = rig.view.clone();
    rig.app
        .cx
        .update(|cx| assert!(changes.read(cx).form().is_none()));
}

#[test]
fn what_was_typed_is_kept_from_the_model_and_from_going_back() {
    let work = tempfile::tempdir().unwrap();
    let folder = checkout_to_open(work.path());
    let mut rig = Rig::open(&folder, true);
    let form = rig.form();
    rig.app.wait_until("the words are written", |cx| {
        !form.read(cx).request(cx).title.is_empty()
    });
    rig.app.press("cmd-a M y shift-tab");
    let title = |cx: &App| form.read(cx).request(cx).title;
    assert_eq!(rig.app.cx.update(|cx| title(cx)), "My");
    rig.app
        .window
        .update(&mut rig.app.cx, |_, window, cx| {
            form.update(cx, |form, cx| form.write(window, cx));
        })
        .unwrap();
    rig.app.cx.run_until_parked();
    assert_eq!(rig.app.cx.update(|cx| title(cx)), "My");

    let view = rig.view.clone();
    rig.app
        .window
        .update(&mut rig.app.cx, |_, window, cx| {
            view.update(cx, |view, cx| view.close_form(window, cx));
        })
        .unwrap();
    assert!(rig.app.cx.update(|cx| view.read(cx).form()).is_none());
    let again = rig.form();
    assert_eq!(again, form);
    assert_eq!(rig.app.cx.update(|cx| title(cx)), "My");
}

#[test]
fn where_the_app_cannot_tell_what_belongs_to_the_chat_the_agent_is_asked() {
    let work = tempfile::tempdir().unwrap();
    let folder = checkout_to_open(work.path());
    let mut rig = Rig::open(&folder, false);
    save_both(&mut rig.app, "changes-ask-for-a-request");
    let view = rig.view.clone();
    rig.app.cx.update(|cx| {
        view.update(cx, |view, cx| view.ask_for_a_pull_request(cx));
    });
    let crew = rig.crew.clone();
    rig.app.wait_until("the agent is asked", |_| {
        let members = crew.0.lock().unwrap();
        members.iter().any(|member| !member.sent.is_empty())
    });
    let message = rig.crew.sent_to(0).remove(0);
    assert!(message.text.contains("into main"), "{}", message.text);
    rig.app
        .save_snapshot("changes-asked-for-a-request.png", SIZE);
}

#[test]
fn a_merge_request_is_opened_for_a_repository_on_gitlab() {
    let work = tempfile::tempdir().unwrap();
    let folder = checkout_to_open(work.path());
    let remote = "git@gitlab.com:acme/web/shop.git";
    git(&folder, &["remote", "set-url", "origin", remote]);
    let mut rig = Rig::open(&folder, true);
    save_both(&mut rig.app, "changes-open-a-merge-request");
    rig.form();
    rig.app.save_snapshot("merge-request-form.png", SIZE);
}

#[test]
fn commits_that_are_only_here_are_pushed_from_the_pull_request() {
    let work = tempfile::tempdir().unwrap();
    let folder = checkout_to_open(work.path());
    git(&folder, &["push", "-q", "origin", "polar/cache"]);
    git(&folder, &["commit", "-q", "--all", "-m", "Hold tiles"]);
    let forge = Arc::new(FakeForge::default());
    let request = FakeForge::request();
    forge.put(request.clone());
    let mut app = open_workspace_changed(
        vec![Arc::new(Crew::default())],
        SIZE,
        |store| chat_with_a_request(store, &folder, &request),
        |options| options.forge = forge.clone(),
    );
    open_first(&mut app);
    app.press("cmd-j p");
    let view = pull_of(&mut app);
    app.wait_until("it is read", |cx| says(cx, &view, "1 commit not pushed"));
    save_both(&mut app, "pull-request-not-pushed");

    hook(&folder, "pre-push", "echo 'the tests fail' >&2; exit 1");
    go_on(&mut app, &view, Next::Push);
    let attempt = app.cx.update(|cx| view.read(cx).attempt().clone());
    app.wait_until("the hook refuses", |cx| {
        let failure = attempt.read(cx).failure();
        failure.is_some_and(|failure| failure.said.contains("the tests fail"))
    });
    save_both(&mut app, "pull-request-push-failed");

    fs::remove_file(folder.join(".git/hooks/pre-push")).unwrap();
    go_on(&mut app, &view, Next::Push);
    app.wait_until("it is pushed", |cx| says(cx, &view, "Ready to merge"));
    let pushed = git(&work.path().join("hub.git"), &["rev-parse", "polar/cache"]);
    assert_eq!(pushed, git(&folder, &["rev-parse", "HEAD"]));
}
