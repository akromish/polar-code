use std::path::Path;

use polar_core::pulls::{
    Check, Comment, Commit, Follow, Gate, Method, Next, Outcome, Paused, PullChange, Remark,
    Review, ReviewThread, Site, Step, Trouble,
};
use polar_core::{PullReport, PullRequest};
use polar_forge::FakeForge;

use super::chats::Crew;
use super::*;
use crate::pull_view::PullView;
use crate::workspace::PULL_TICK;

pub(super) const SIZE: (f32, f32) = (1280., 1100.);
pub(super) const TITLE: &str = "Cache the tiles";

pub(super) fn checkout(folder: &Path) {
    std::fs::create_dir_all(folder).unwrap();
    git(folder, &["init", "-q", "-b", "polar/cache"]);
    git(folder, &["commit", "-q", "--allow-empty", "-m", "First"]);
    let remote = "git@github.com:acme/app.git";
    git(folder, &["remote", "add", "origin", remote]);
    let pushed = "refs/remotes/origin/polar/cache";
    git(folder, &["update-ref", pushed, "HEAD"]);
}

fn check(name: &str, outcome: Outcome, job: u64) -> Check {
    Check {
        name: name.into(),
        workflow: Some("CI".into()),
        outcome,
        is_required: name != "size",
        job: Some(job),
        address: Some(format!(
            "https://github.com/acme/app/actions/runs/1/job/{job}"
        )),
        ended_at: Some(now_millis() - 60 * 60 * 1_000),
    }
}

fn comment(author: &str, text: &str) -> Comment {
    Comment {
        author: author.into(),
        text: text.into(),
        at: Some(now_millis() - 2 * 60 * 60 * 1_000),
        is_by_an_app: author.ends_with("-bot"),
    }
}

pub(super) fn with_failed_checks() -> PullRequest {
    PullRequest {
        title: "Cache the map's tiles between launches".into(),
        text: "The map loads its tiles once and keeps them for a week.".into(),
        review: Review::Waiting,
        checks: vec![
            check("format", Outcome::Passed, 1),
            check("clippy", Outcome::Passed, 2),
            check("test (macos)", Outcome::Running, 3),
            check("test (linux)", Outcome::Failed, 4),
            check("size", Outcome::Failed, 5),
            check("docs", Outcome::Skipped, 6),
        ],
        threads: vec![ReviewThread {
            id: "thread-1".into(),
            path: "src/tiles/cache.rs".into(),
            line: Some(118),
            is_outdated: false,
            can_reply: true,
            can_resolve: true,
            comments: vec![
                comment(
                    "sam",
                    "This keeps the lock while it reads the disk. Can `load` run first?",
                ),
                comment("kim", "Agreed, it made the map stutter for me."),
            ],
        }],
        remarks: vec![
            Remark {
                id: "review-1".into(),
                wants_changes: true,
                comment: comment("sam", "Close. One question about the lock."),
            },
            Remark {
                id: "comment-1".into(),
                wants_changes: false,
                comment: comment(
                    "size-bot",
                    "The program grew by **12 KB**.\n\nThat is fine.",
                ),
            },
        ],
        commits: vec![
            Commit {
                id: "4f1c2d9a7b".into(),
                headline: "Keep tiles on disk".into(),
            },
            Commit {
                id: "9b8e7f6a5c".into(),
                headline: "Drop tiles after a week".into(),
            },
        ],
        ..FakeForge::request()
    }
}

pub(super) fn chat_with_a_request(store: &ThreadStore, folder: &Path, request: &PullRequest) {
    let id = ThreadId::generate();
    let harness = HarnessId::new("claude");
    let mut meta = ThreadMeta::new(id.clone(), TITLE, harness, folder.to_owned());
    meta.pull_requests = vec![request.link(0)];
    store.save_meta(&meta).unwrap();
    let said = [
        ItemKind::UserMessage {
            text: "Cache the tiles and open a pull request".into(),
            attachments: Vec::new(),
            sent_from: None,
            steered: false,
            origin: None,
        },
        ItemKind::AssistantMessage {
            text: "It is open as #42.".into(),
        },
        ItemKind::TurnTime { millis: 68_000 },
    ];
    for (index, kind) in said.into_iter().enumerate() {
        let id_of_item = format!("saved-{index}");
        let item = Item {
            id: id_of_item,
            kind,
        };
        store.append_item(&id, &item).unwrap();
    }
}

pub(super) fn pull_of(app: &mut Harnessed) -> Entity<PullView> {
    let (panel, open) = panel_of(app);
    assert!(open, "the panel is open");
    let shown = app.cx.update(|cx| panel.read(cx).pull_shown().cloned());
    shown.expect("the pull request is in front")
}

pub(super) fn says(cx: &App, view: &Entity<PullView>, wanted: &str) -> bool {
    let report: Option<&PullReport> = view.read(cx).report();
    let request = report.and_then(|report| Some((report, report.request.as_ref()?)));
    request.is_some_and(|(report, request)| request.verdict(report.not_pushed).says == wanted)
}

fn status_of(app: &mut Harnessed) -> String {
    let window = app.window;
    app.cx.update(|cx| {
        let link = window.read(cx).threads()[0].pull_requests[0].clone();
        link.label()
    })
}

#[test]
fn a_pull_request_is_read_in_the_panel_and_the_agent_is_asked_to_fix_it() {
    let work = tempfile::tempdir().unwrap();
    let folder = work.path().join("app");
    checkout(&folder);
    let forge = Arc::new(FakeForge::default());
    let request = with_failed_checks();
    forge.put(request.clone());
    let crew = Crew::default();
    let mut app = open_workspace_changed(
        vec![Arc::new(crew.clone())],
        SIZE,
        |store| chat_with_a_request(store, &folder, &request),
        |options| options.forge = forge.clone(),
    );
    with_app_keys(&mut app);
    let first = app.window;
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            let id = workspace.threads()[0].id.clone();
            workspace.select(id, window, cx);
        })
        .unwrap();
    app.save_snapshot("pull-request-chat.png", SIZE);

    app.press("cmd-j");
    app.save_snapshot("panel-pull-request.png", SIZE);
    app.press("p");
    let view = pull_of(&mut app);
    app.wait_until("the request is read", |cx| {
        says(cx, &view, "1 check failed")
    });
    app.cx
        .update(|cx| view.update(cx, |view, cx| view.open_everything(cx)));
    app.wait_until("the log is read", |cx| {
        let log = view.read(cx).log(4);
        log.is_some_and(|log| log.contains("exit code 1"))
    });
    app.cx.capture_screenshot(first.into()).unwrap();
    app.save_snapshot("pull-request.png", SIZE);
    app.cx
        .update(|cx| crate::ui::apply_theme(crate::theme::Scheme::Light, cx));
    app.cx.capture_screenshot(first.into()).unwrap();
    app.save_snapshot("pull-request-light.png", SIZE);

    app.cx
        .update(|cx| view.update(cx, |view, cx| view.take_step(Step::FixChecks, cx)));
    let sent = |crew: &Crew| {
        let members = crew.0.lock().unwrap();
        let mut sent = members.iter().flat_map(|member| member.sent.clone());
        sent.next()
    };
    app.wait_until("the agent is asked", |_| sent(&crew).is_some());
    let message = sent(&crew).unwrap();
    assert!(message.text.contains("CI / test (linux)"));
    assert!(message.text.contains("exit code 1"), "{}", message.text);
    let (thread, _) = app.active().unwrap();
    app.cx.update(|cx| {
        let state = thread.read(cx).state();
        assert!(state.is_working());
        let is_marked = |item: &Item| {
            let ItemKind::UserMessage { origin, .. } = &item.kind else {
                return false;
            };
            matches!(origin, Some(Origin::PullRequest { number: 42, .. }))
        };
        assert!(state.transcript().items().iter().any(is_marked));
    });
    app.save_snapshot("pull-request-asked.png", SIZE);

    assert_eq!(status_of(&mut app), "#42 1 check failed");
    forge.put(PullRequest {
        title: request.title.clone(),
        ..FakeForge::request()
    });
    app.cx
        .update(|cx| view.update(cx, |view, cx| view.look(true, cx)));
    app.wait_until("it is ready", |cx| says(cx, &view, "Ready to merge"));
    assert_eq!(status_of(&mut app), "#42 Ready to merge");
    app.save_snapshot("pull-request-ready.png", SIZE);
}

#[test]
fn what_keeps_a_pull_request_from_being_read_is_said_with_what_to_do() {
    let work = tempfile::tempdir().unwrap();
    let folder = work.path().join("app");
    checkout(&folder);
    let forge = Arc::new(FakeForge::default());
    forge.fail_with(Some(Trouble::SignedOut {
        site: Site::GitHub,
        host: FakeForge::HOST.to_owned(),
    }));
    let mut app = open_workspace_changed(
        vec![Arc::new(Crew::default())],
        SIZE,
        |store| chat_with_a_request(store, &folder, &with_failed_checks()),
        |options| options.forge = forge.clone(),
    );
    with_app_keys(&mut app);
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            let id = workspace.threads()[0].id.clone();
            workspace.select(id, window, cx);
        })
        .unwrap();
    app.press("cmd-j p");
    let view = pull_of(&mut app);
    app.wait_until("it says what is wrong", |cx| {
        let report = view.read(cx).report();
        report.is_some_and(|report| report.trouble.is_some())
    });
    app.save_snapshot("pull-request-signed-out.png", SIZE);

    forge.fail_with(None);
    forge.put(with_failed_checks());
    app.cx
        .update(|cx| view.update(cx, |view, cx| view.look(true, cx)));
    app.wait_until("it is read after all", |cx| {
        says(cx, &view, "1 check failed")
    });

    forge.put(FakeForge::request());
    app.cx
        .update(|cx| view.update(cx, |view, cx| view.take_step(Step::FixChecks, cx)));
    app.wait_until("the new state is shown", |cx| {
        says(cx, &view, "Ready to merge")
    });
    app.cx.update(|cx| {
        let refused = view
            .read(cx)
            .refused()
            .expect("it says why nothing was sent");
        assert!(refused.contains("Nothing was sent"), "{refused}");
    });
    app.save_snapshot("pull-request-refused.png", SIZE);
}

fn with_open_ends() -> PullRequest {
    PullRequest {
        checks: vec![
            check("test (macos)", Outcome::Passed, 1),
            check("size", Outcome::Failed, 2),
        ],
        review: Review::Approved,
        remarks: Vec::new(),
        ..with_failed_checks()
    }
}

fn open_request(forge: &Arc<FakeForge>, folder: &Path, request: &PullRequest) -> Harnessed {
    checkout(folder);
    let repository = &request.repository;
    let remote = format!("git@{}:{}.git", repository.host(), repository.path());
    git(folder, &["remote", "set-url", "origin", &remote]);
    forge.put(request.clone());
    let mut app = open_workspace_changed(
        vec![Arc::new(Crew::default())],
        SIZE,
        |store| chat_with_a_request(store, folder, request),
        |options| options.forge = forge.clone(),
    );
    with_app_keys(&mut app);
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            let id = workspace.threads()[0].id.clone();
            workspace.select(id, window, cx);
        })
        .unwrap();
    app.press("cmd-j p");
    app
}

pub(super) fn go_on(app: &mut Harnessed, view: &Entity<PullView>, next: Next) {
    app.cx
        .update(|cx| view.update(cx, |view, cx| view.go_on(next, cx)));
    app.cx.run_until_parked();
}

pub(super) fn save_both(app: &mut Harnessed, name: &str) {
    use crate::theme::Scheme;
    for (scheme, ending) in [(Scheme::Light, "-light"), (Scheme::Dark, "")] {
        app.cx.update(|cx| crate::ui::apply_theme(scheme, cx));
        let window = app.window;
        app.cx.capture_screenshot(window.into()).unwrap();
        app.save_snapshot(&format!("{name}{ending}.png"), SIZE);
    }
}

#[test]
fn a_pull_request_is_merged_after_a_question_and_its_chat_is_completed() {
    let work = tempfile::tempdir().unwrap();
    let forge = Arc::new(FakeForge::default());
    let request = with_open_ends();
    let mut app = open_request(&forge, &work.path().join("app"), &request);
    let view = pull_of(&mut app);
    app.wait_until("the request is read", |cx| {
        says(cx, &view, "1 open comment")
    });
    app.save_snapshot("pull-request-open-comment.png", SIZE);

    let window = app.window;
    let asked = |app: &mut Harnessed| app.cx.update(|cx| window.read(cx).asking_to_merge());
    go_on(&mut app, &view, Next::Merge);
    let proposal = asked(&mut app).expect("it asks first");
    assert_eq!(
        proposal.warnings,
        ["1 comment is still open.", "1 optional check failed."]
    );
    assert_eq!(forge.changes(), []);
    app.window
        .update(&mut app.cx, |workspace, _, cx| {
            workspace.choose_method(Method::Merge, cx);
        })
        .unwrap();
    save_both(&mut app, "pull-request-merge");
    app.press("escape");
    assert!(asked(&mut app).is_none());
    assert_eq!(forge.changes(), []);

    go_on(&mut app, &view, Next::Merge);
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.choose_method(Method::Merge, cx);
            workspace.confirm_question(window, cx);
        })
        .unwrap();
    app.wait_until("it is merged", |cx| says(cx, &view, "Merged"));
    let merge = PullChange::Merge {
        method: Method::Merge,
        commit: request.commit.clone(),
    };
    assert_eq!(forge.changes(), [merge]);
    assert_eq!(status_of(&mut app), "#42 Merged");
    app.save_snapshot("pull-request-merged.png", SIZE);

    let deadline = Instant::now() + Duration::from_secs(10);
    let is_completed = |app: &mut Harnessed| {
        app.cx
            .update(|cx| window.read(cx).threads()[0].is_completed())
    };
    while !is_completed(&mut app) {
        assert!(Instant::now() < deadline, "the chat is completed");
        app.cx.advance_clock(PULL_TICK);
        app.cx.run_until_parked();
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn a_merge_request_on_gitlab_is_shown_and_merged_in_gitlabs_words() {
    let work = tempfile::tempdir().unwrap();
    let forge = Arc::new(FakeForge::default());
    let on_gitlab = FakeForge::merge_request();
    let mut request = PullRequest {
        id: on_gitlab.id,
        repository: on_gitlab.repository,
        from: on_gitlab.from,
        merging: on_gitlab.merging,
        ..with_open_ends()
    };
    request.threads.push(ReviewThread {
        id: "thread-2".into(),
        path: String::new(),
        line: None,
        comments: vec![comment(
            "kim",
            "Please say in the text how long tiles live.",
        )],
        ..request.threads[0].clone()
    });
    let mut app = open_request(&forge, &work.path().join("app"), &request);
    let view = pull_of(&mut app);
    app.wait_until("the request is read", |cx| {
        says(cx, &view, "2 open comments")
    });
    assert_eq!(status_of(&mut app), "!42 2 open comments");
    save_both(&mut app, "merge-request");

    request.threads.clear();
    request.gate = Gate::Blocked;
    forge.put(request);
    app.cx
        .update(|cx| view.update(cx, |view, cx| view.look(true, cx)));
    app.wait_until("something else is in the way", |cx| {
        says(cx, &view, "GitLab does not allow merging yet")
    });
    app.save_snapshot("merge-request-blocked.png", SIZE);
}

#[test]
fn a_comment_is_answered_and_resolved_from_the_tab() {
    let work = tempfile::tempdir().unwrap();
    let forge = Arc::new(FakeForge::default());
    let request = with_open_ends();
    let mut app = open_request(&forge, &work.path().join("app"), &request);
    let view = pull_of(&mut app);
    app.wait_until("the request is read", |cx| {
        says(cx, &view, "1 open comment")
    });
    let on_view =
        |app: &mut Harnessed, act: &dyn Fn(&mut PullView, &mut Window, &mut Context<PullView>)| {
            app.window
                .update(&mut app.cx, |_, window, cx| {
                    view.update(cx, |view, cx| act(view, window, cx));
                })
                .unwrap();
            app.cx.run_until_parked();
        };
    on_view(&mut app, &|view, window, cx| {
        view.start_reply("thread-1", window, cx);
    });
    app.press("y e s");
    app.cx.update(|cx| {
        let field = view.read(cx).reply("thread-1").expect("the field is open");
        assert_eq!(field.read(cx).text(cx), "yes");
    });
    save_both(&mut app, "pull-request-reply");
    assert_eq!(forge.changes(), []);

    let without = PullRequest {
        threads: vec![ReviewThread {
            can_reply: false,
            ..request.threads[0].clone()
        }],
        ..request.clone()
    };
    forge.put(without);
    on_view(&mut app, &|view, _, cx| view.send_reply("thread-1", cx));
    app.wait_until("it says why not", |cx| view.read(cx).refused().is_some());
    app.save_snapshot("pull-request-reply-refused.png", SIZE);
    assert!(
        app.cx
            .update(|cx| view.read(cx).reply("thread-1").is_some())
    );

    forge.put(request);
    on_view(&mut app, &|view, _, cx| view.send_reply("thread-1", cx));
    app.wait_until("the reply is there", |cx| {
        view.read(cx).reply("thread-1").is_none()
    });
    app.save_snapshot("pull-request-replied.png", SIZE);
    on_view(&mut app, &|view, _, cx| view.resolve("thread-1", cx));
    app.wait_until("nothing is open any more", |cx| {
        says(cx, &view, "Ready to merge")
    });
    let thread = "thread-1".to_owned();
    let reply = PullChange::Reply {
        thread: thread.clone(),
        text: "yes".into(),
    };
    assert_eq!(forge.changes(), [reply, PullChange::Resolve { thread }]);
}

#[test]
fn a_pull_request_that_is_not_ready_is_moved_along_and_waits_to_be_merged() {
    let work = tempfile::tempdir().unwrap();
    let forge = Arc::new(FakeForge::default());
    let draft = PullRequest {
        is_draft: true,
        gate: Gate::Blocked,
        ..FakeForge::request()
    };
    let mut app = open_request(&forge, &work.path().join("app"), &draft);
    let view = pull_of(&mut app);
    app.wait_until("the draft is read", |cx| says(cx, &view, "Draft"));
    app.save_snapshot("pull-request-draft.png", SIZE);
    go_on(&mut app, &view, Next::MarkAsReady);
    app.wait_until("it is a draft no more", |cx| {
        says(cx, &view, "GitHub does not allow merging yet")
    });

    let behind = PullRequest {
        gate: Gate::Behind,
        ..FakeForge::request()
    };
    forge.put(behind.clone());
    let look = |app: &mut Harnessed| {
        app.cx
            .update(|cx| view.update(cx, |view, cx| view.look(true, cx)));
    };
    look(&mut app);
    app.wait_until("it is behind", |cx| says(cx, &view, "Behind main"));
    app.save_snapshot("pull-request-behind.png", SIZE);

    let toggle = |app: &mut Harnessed| {
        app.cx
            .update(|cx| view.update(cx, |view, cx| view.wait_to_merge(cx)));
    };
    let is_waiting = |cx: &App| {
        let request = view.read(cx).report().and_then(|it| it.request.as_ref());
        request.is_some_and(PullRequest::waits_to_merge)
    };
    toggle(&mut app);
    app.wait_until("it waits to be merged", |cx| is_waiting(cx));
    save_both(&mut app, "pull-request-when-ready");
    toggle(&mut app);
    app.wait_until("it no longer waits", |cx| !is_waiting(cx));

    go_on(&mut app, &view, Next::UpdateBranch);
    app.wait_until("the branch is updated", |cx| {
        says(cx, &view, "Checking\u{2026}")
    });
    let commit = behind.commit.clone();
    let method = Method::Squash;
    assert_eq!(
        forge.changes(),
        [
            PullChange::MarkAsReady,
            PullChange::MergeWhenReady {
                method,
                commit: commit.clone()
            },
            PullChange::StopWaiting,
            PullChange::UpdateBranch { commit },
        ]
    );
}

#[test]
fn a_merge_of_something_that_changed_meanwhile_is_refused() {
    let work = tempfile::tempdir().unwrap();
    let forge = Arc::new(FakeForge::default());
    let request = FakeForge::request();
    let mut app = open_request(&forge, &work.path().join("app"), &request);
    let view = pull_of(&mut app);
    app.wait_until("it is ready", |cx| says(cx, &view, "Ready to merge"));
    go_on(&mut app, &view, Next::Merge);
    forge.put(PullRequest {
        commit: "c".repeat(40),
        ..request
    });
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.confirm_question(window, cx);
        })
        .unwrap();
    app.wait_until("it says why not", |cx| view.read(cx).refused().is_some());
    app.cx.update(|cx| {
        let refused = view.read(cx).refused().unwrap();
        assert!(refused.contains("another commit"), "{refused}");
    });
    assert_eq!(forge.changes(), []);
    app.save_snapshot("pull-request-merge-refused.png", SIZE);
}

#[test]
fn a_followed_request_tells_the_agent_by_itself_until_a_turn_is_stopped() {
    let work = tempfile::tempdir().unwrap();
    let folder = work.path().join("app");
    checkout(&folder);
    let forge = Arc::new(FakeForge::default());
    let failing = PullRequest {
        checks: vec![check("test (linux)", Outcome::Failed, 4)],
        threads: Vec::new(),
        remarks: Vec::new(),
        ..with_failed_checks()
    };
    forge.put(failing.clone());
    let crew = Crew::default();
    let mut app = open_workspace_changed(
        vec![Arc::new(crew.clone())],
        SIZE,
        |store| chat_with_a_request(store, &folder, &failing),
        |options| options.forge = forge.clone(),
    );
    with_app_keys(&mut app);
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            let id = workspace.threads()[0].id.clone();
            workspace.select(id, window, cx);
        })
        .unwrap();
    app.press("cmd-j p");
    let view = pull_of(&mut app);
    app.wait_until("the request is read", |cx| {
        says(cx, &view, "1 check failed")
    });
    save_both(&mut app, "pull-request-not-followed");

    app.cx
        .update(|cx| view.update(cx, |view, cx| view.follow_up(Follow::On, cx)));
    let sent = |crew: &Crew| {
        let members = crew.0.lock().unwrap();
        let sent = members.iter().flat_map(|member| member.sent.clone());
        sent.collect::<Vec<Message>>()
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while sent(&crew).is_empty() {
        assert!(Instant::now() < deadline, "the agent is told by itself");
        app.cx.advance_clock(PULL_TICK);
        app.cx.run_until_parked();
        thread::sleep(Duration::from_millis(2));
    }
    let told = sent(&crew).remove(0);
    assert!(told.text.contains("CI / test (linux)"), "{}", told.text);
    save_both(&mut app, "pull-request-followed");

    let (thread, _) = app.active().unwrap();
    app.cx
        .update(|cx| thread.update(cx, |thread, cx| thread.interrupt(cx)));
    let paused = |cx: &App| {
        let following = thread.read(cx).state().meta().following.clone();
        following.and_then(|following| following.paused())
    };
    app.wait_until("it is paused", |cx| paused(cx) == Some(Paused::Stopped));
    save_both(&mut app, "pull-request-paused");
    app.cx
        .update(|cx| view.update(cx, |view, cx| view.follow_up(Follow::GoOn, cx)));
    app.wait_until("it goes on", |cx| paused(cx).is_none());
}
