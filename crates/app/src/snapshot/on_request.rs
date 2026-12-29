use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use polar_core::PullRequest;
use polar_core::pulls::Repository;
use polar_forge::FakeForge;
use polar_harness_replay::ReplayHarness;

use super::{
    Harnessed, git, make_repository, open_workspace_changed, start_in_the_picked_worktree,
};

const SIZE: (f32, f32) = (1100., 720.);
const LINK: &str = "Review https://github.com/acme/app/pull/42/files";

pub(super) fn repository_with_a_request(data: &Path) {
    let repo = make_repository(data);
    let (hub, ssh) = (data.join("hub.git"), data.join("ssh"));
    git(data, &["init", "-q", "--bare", hub.to_str().unwrap()]);
    let script = "#!/bin/sh\nfor last; do :; done\n${last%% *} HUB\n";
    let script = script.replace("HUB", &format!("'{}'", hub.display()));
    fs::write(&ssh, script).unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
    git(&repo, &["config", "core.sshCommand", ssh.to_str().unwrap()]);
    git(&repo, &["config", "ssh.variant", "simple"]);
    let origin = "git@github.com:acme/app.git";
    git(&repo, &["remote", "add", "origin", origin]);
    git(&repo, &["push", "-q", "origin", "main"]);
    git(&repo, &["switch", "-q", "-c", "theirs"]);
    fs::write(repo.join("cache.rs"), "pub struct Cache;\n").unwrap();
    git(&repo, &["add", "--all"]);
    git(&repo, &["commit", "-q", "-m", "Add a cache"]);
    git(&repo, &["push", "-q", "origin", "HEAD:refs/pull/42/head"]);
    git(&repo, &["switch", "-q", "main"]);
    git(&repo, &["branch", "-q", "-D", "theirs"]);
}

pub(super) fn from_a_fork() -> PullRequest {
    PullRequest {
        from: Repository::new("github.com", "sam", "app"),
        ..FakeForge::request()
    }
}

fn write(app: &mut Harnessed, text: &str) {
    let home = app.home();
    app.window
        .update(&mut app.cx, |_, window, cx| {
            let input = home.read(cx).input();
            input.update(cx, |input, cx| {
                input.clear_text(window, cx);
                input.append_paragraph(text, window, cx);
            });
        })
        .unwrap();
    app.cx.run_until_parked();
}

fn offered(forge: &Arc<FakeForge>) -> Harnessed {
    let mut app = open_workspace_changed(
        vec![Arc::new(ReplayHarness::demo(Duration::ZERO))],
        SIZE,
        |_| {},
        |options| options.forge = forge.clone(),
    );
    repository_with_a_request(app._data.path());
    write(&mut app, LINK);
    let home = app.home();
    app.cx.update(|cx| {
        assert_eq!(home.read(cx).offers_request(), None, "no repo is picked");
        home.update(cx, |home, cx| home.pick_repo(Some("jobradar"), cx));
    });
    app.wait_until("the request is offered", |cx| {
        home.read(cx).offers_request() == Some(42)
    });
    assert_eq!(forge.reads(), 0, "nothing is asked before it is wanted");
    app
}

fn switch_on(app: &mut Harnessed) {
    let home = app.home();
    app.cx
        .update(|cx| home.update(cx, |home, cx| home.want_request(cx)));
    app.wait_until("the request is read", |cx| {
        home.read(cx).starts_on().is_some()
    });
}

#[test]
fn a_chat_starts_on_the_request_its_message_links_to() {
    let forge = Arc::new(FakeForge::default());
    forge.put(from_a_fork());
    let mut app = offered(&forge);
    app.save_snapshot("home-request-offered.png", SIZE);
    switch_on(&mut app);
    app.save_snapshot("home-request-from-a-fork.png", SIZE);

    let home = app.home();
    app.cx.update(|cx| {
        let place = home.read(cx).place_shown();
        assert_eq!(place, "New worktree from #42 Add a cache by sam");
    });
    let meta = start_in_the_picked_worktree(&mut app, LINK);
    let worktree = meta.worktree.unwrap();
    assert_eq!(worktree.branch, "polar/cache");
    assert!(worktree.path.join("cache.rs").is_file());
    assert_eq!(meta.pull_requests[0].number, 42);
    app.cx
        .update(|cx| assert!(home.read(cx).starts_on().is_none()));
}

#[test]
fn a_request_is_let_go_with_its_link_and_one_that_is_merged_starts_nothing() {
    let forge = Arc::new(FakeForge::default());
    forge.put(FakeForge::request());
    let mut app = offered(&forge);
    switch_on(&mut app);
    let home = app.home();
    write(&mut app, "Review it");
    app.cx.update(|cx| {
        let home = home.read(cx);
        assert!(home.starts_on().is_none() && home.offers_request().is_none());
        assert!(!home.wants_worktree());
    });

    forge.put(PullRequest {
        state: polar_core::pulls::State::Merged,
        ..FakeForge::request()
    });
    write(&mut app, LINK);
    app.cx
        .update(|cx| home.update(cx, |home, cx| home.want_request(cx)));
    super::send_from_home(&mut app, LINK);
    app.wait_until("it is said", |cx| home.read(cx).problem().is_some());
    app.cx.update(|cx| {
        let home = home.read(cx);
        assert_eq!(home.problem().unwrap(), "#42 is merged already.");
        assert_eq!(home.input_text(cx), LINK);
        assert!(!home.is_starting());
    });
}

#[test]
fn an_emptied_page_offers_no_request() {
    let forge = Arc::new(FakeForge::default());
    let mut app = offered(&forge);
    let home = app.home();
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.new_chat(window, cx);
            home.update(cx, |home, cx| home.pick_repo(Some("jobradar"), cx));
        })
        .unwrap();
    app.wait_until("the repository is found", |cx| {
        home.read(cx).offers_worktree()
    });
    app.cx.update(|cx| {
        let home = home.read(cx);
        assert_eq!(home.input_text(cx), "");
        assert_eq!(home.offers_request(), None);
    });
}
