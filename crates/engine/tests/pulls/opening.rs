use std::os::unix::fs::PermissionsExt;

use polar_core::pulls::{
    Attempt, Blocked, Failure, NewCommit, NewRequest, Opening, Stage, Words, ask_for_one,
};
use polar_engine::pulls::{draft, open_request, prepare, push, stage, stop, tell};
use polar_mcp::NewPullRequest;

use super::*;

const REPLY: &str = "<title>Keep tiles on disk</title><commit>Keep tiles</commit>\
                     <text>The map was slow.</text>";

fn said(folder: &Path, args: &[&str]) -> String {
    let done = Command::new("git")
        .args(args)
        .current_dir(folder)
        .output()
        .unwrap();
    String::from_utf8(done.stdout).unwrap().trim().to_owned()
}

impl Rig {
    fn hub(&self) -> PathBuf {
        self.dir.path().join("hub.git")
    }

    fn about_to_open(own_worktree: bool, reply: Option<&str>) -> (Self, ThreadId) {
        let mut rig = rig_that_writes(TALKS, reply);
        let (hub, folder) = (rig.hub(), rig.folder());
        let hub = hub.to_str().unwrap();
        git(rig.dir.path(), &["init", "--quiet", "--bare", hub]);
        git(&folder, &["config", "remote.origin.pushurl", hub]);
        git(&folder, &["config", "user.name", "Test"]);
        git(&folder, &["config", "user.email", "test@example.com"]);
        let published = "refs/remotes/origin/polar/cache";
        git(&folder, &["update-ref", "-d", published]);
        git(&folder, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        std::fs::write(folder.join("cache.txt"), "one\n").unwrap();
        std::fs::write(folder.join("notes.txt"), "mine\n").unwrap();
        let id = rig.start(own_worktree);
        rig.until_idle(&id);
        (rig, id)
    }

    fn hook(&self, name: &str, script: &str) {
        let path = self.folder().join(".git/hooks").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn opening(&mut self, id: &ThreadId) -> Option<Opening> {
        let id = id.clone();
        self.asked(move |engine, told| prepare(engine, &id, None, told))
            .unwrap()
    }

    fn open_it(&mut self, id: &ThreadId, new: NewRequest) -> Result<Attempt, String> {
        let id = id.clone();
        self.asked(move |engine, told| open_request(engine, &id, new, told))
    }

    fn create_tool(&mut self, id: &ThreadId) -> ToolOutput {
        self.call(
            id,
            PullTool::Create(NewPullRequest {
                title: "Add a cache".into(),
                text: "It was slow.".into(),
                base: None,
                is_draft: false,
            }),
        )
    }
}

fn filled_in(opening: &Opening) -> NewRequest {
    NewRequest {
        repository: opening.repository.clone(),
        branch: opening.branch.clone(),
        base: opening.base.clone(),
        title: "Add a cache".into(),
        text: "It was slow.".into(),
        is_draft: true,
        commit: Some(NewCommit {
            files: vec!["cache.txt".into()],
            message: "Add a cache".into(),
        }),
    }
}

fn done(attempt: Result<Attempt, String>) -> PullReport {
    match attempt {
        Ok(Attempt::Done(report)) => *report,
        other => panic!("it was not opened: {other:?}"),
    }
}

fn failed(attempt: Result<Attempt, String>) -> Failure {
    match attempt {
        Ok(Attempt::Failed(failure)) => failure,
        other => panic!("it did not fail: {other:?}"),
    }
}

#[test]
fn the_chosen_files_are_committed_pushed_and_opened_and_the_chat_is_linked() {
    let (mut rig, id) = Rig::about_to_open(true, None);
    let opening = rig.opening(&id).unwrap();
    assert_eq!(opening.blocked, None);
    assert_eq!(opening.files.len(), 2);
    let new = filled_in(&opening);
    let report = done(rig.open_it(&id, new.clone()));
    assert_eq!(report.request.unwrap().title, "Add a cache");
    assert_eq!(report.not_committed, 1);
    assert_eq!(rig.forge.created(), [new]);
    assert_eq!(rig.says(&id), ["#42 Draft"]);
    let pushed = said(&rig.hub(), &["show", "--name-only", "--format=%s", BRANCH]);
    assert_eq!(pushed, "Add a cache\n\ncache.txt");
    assert_eq!(rig.opening(&id), None, "it is open already");
}

#[test]
fn a_draft_is_written_by_the_model_that_names_chats_or_made_from_the_title() {
    let (mut rig, id) = Rig::about_to_open(true, Some(REPLY));
    let chat = id.clone();
    let words = rig.asked(move |engine, told| draft(engine, &chat, "main".into(), told));
    let words: Words = words.unwrap();
    assert_eq!(words.title, "Keep tiles on disk");
    assert_eq!(words.commit, "Keep tiles");
    assert_eq!(words.text, "The map was slow.");
    assert!(words.by.is_some());

    let (mut rig, id) = Rig::about_to_open(true, None);
    let place = rig.folder().join("pull_request_template.md");
    std::fs::write(place, "## Why\n").unwrap();
    let title = rig.engine.meta(&id).unwrap().title.clone();
    let words = rig.asked(move |engine, told| draft(engine, &id, "main".into(), told));
    let expected = Words::without_a_model(&title, Some("## Why\n".into()));
    assert_eq!(words, Ok(expected));
}

#[test]
fn a_hook_that_fails_stops_everything_after_it_and_goes_to_the_agent() {
    let (mut rig, id) = Rig::about_to_open(true, None);
    let hook = "echo 'lint: 2 errors' >&2\nexit 1";
    rig.hook("pre-commit", hook);
    let opening = rig.opening(&id).unwrap();
    let failure = failed(rig.open_it(&id, filled_in(&opening)));
    assert_eq!(
        failure,
        Failure::new(Stage::Committing, "lint: 2 errors".into())
    );
    assert_eq!(rig.forge.created(), []);
    assert!(said(&rig.hub(), &["branch"]).is_empty());

    let (chat, message) = (id.clone(), failure.as_a_request());
    let sent = rig.asked(move |engine, told| tell(engine, &chat, message, told));
    assert_eq!(sent, Ok(()));
    rig.until_idle(&id);
    let items = rig.engine.watch(&id).unwrap().snapshot.items;
    let is_it = |kind: &ItemKind| {
        matches!(kind, ItemKind::UserMessage { text, origin: Some(Origin::NewPullRequest { .. }), .. }
            if text.contains("lint: 2 errors"))
    };
    assert!(items.iter().any(|item| is_it(&item.kind)));
}

#[test]
fn what_is_done_stays_done_when_the_push_fails_and_the_next_try_goes_on_from_there() {
    let (mut rig, id) = Rig::about_to_open(true, None);
    rig.hook("pre-push", "echo no >&2\nexit 1");
    let opening = rig.opening(&id).unwrap();
    let failure = failed(rig.open_it(&id, filled_in(&opening)));
    assert_eq!(failure.stage, Stage::Pushing);
    let opening = rig.opening(&id).unwrap();
    assert_eq!((opening.commits, opening.files.len()), (1, 1));
    std::fs::remove_file(rig.folder().join(".git/hooks/pre-push")).unwrap();
    let new = NewRequest {
        commit: None,
        ..filled_in(&opening)
    };
    assert_eq!(done(rig.open_it(&id, new)).not_pushed, 0);
}

#[test]
fn a_request_is_opened_once_though_the_answer_was_lost_or_somebody_was_faster() {
    let (mut rig, id) = Rig::about_to_open(true, None);
    rig.forge.lose_answers();
    let opening = rig.opening(&id).unwrap();
    let report = done(rig.open_it(&id, filled_in(&opening)));
    assert_eq!(report.request.unwrap().number, 42);
    assert_eq!(rig.forge.created().len(), 1);

    let (mut rig, id) = Rig::about_to_open(true, None);
    let opening = rig.opening(&id).unwrap();
    rig.forge.put(FakeForge::request());
    let report = done(rig.open_it(&id, filled_in(&opening)));
    assert_eq!(report.request.unwrap().number, 42);
    assert_eq!(rig.forge.created(), []);
}

#[test]
fn nothing_is_done_if_github_cannot_say_whether_there_is_one() {
    let (mut rig, id) = Rig::about_to_open(true, None);
    let opening = rig.opening(&id).unwrap();
    let trouble = Trouble::Failed("no route to host".into());
    rig.forge.fail_with(Some(trouble));
    let refused = rig.open_it(&id, filled_in(&opening)).unwrap_err();
    assert_eq!(refused, "no route to host");
    assert_eq!(rig.opening(&id), Some(opening), "nothing was committed");
}

#[test]
fn stop_ends_a_push_that_hangs() {
    let (mut rig, id) = Rig::about_to_open(true, None);
    let started = rig.dir.path().join("started");
    let script = format!("touch '{}'\nsleep 20", started.display());
    rig.hook("pre-push", &script);
    let opening = rig.opening(&id).unwrap();
    let answer = Arc::new(Mutex::new(None));
    let (chat, told) = (id.clone(), answer.clone());
    let new = filled_in(&opening);
    rig.engine.take(Box::new(move |engine| {
        let told = Box::new(move |done| *told.lock().unwrap() = Some(done));
        open_request(engine, &chat, new, told);
    }));
    let deadline = Instant::now() + PATIENCE;
    while !started.exists() {
        assert!(Instant::now() < deadline, "it was never pushed");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(stage(&mut rig.engine, &id), Some(Stage::Pushing));
    assert!(!rig.engine.is_idle());
    let chat = id.clone();
    let again = rig.asked(move |engine, told| push(engine, &chat, told));
    assert!(again.unwrap_err().contains("already on its way"));
    stop(&mut rig.engine, &id);
    let waiting = answer.clone();
    rig.until(move |_| waiting.lock().unwrap().is_some());
    let failure = failed(answer.lock().unwrap().take().unwrap());
    assert_eq!(failure, Failure::stopped(Stage::Pushing));
    assert!(rig.engine.is_idle());
    assert_eq!(stage(&mut rig.engine, &id), None);
}

#[test]
fn in_a_shared_folder_the_agent_is_asked_and_the_app_commits_nothing() {
    let (mut rig, id) = Rig::about_to_open(false, None);
    let opening = rig.opening(&id).unwrap();
    assert_eq!(opening.blocked, Some(Blocked::SharedFolder));
    let refused = rig.open_it(&id, filled_in(&opening)).unwrap_err();
    assert!(refused.contains("Other chats"), "{refused}");
    let message = ask_for_one(&opening);
    assert!(message.text.contains("into main"), "{}", message.text);
}

#[test]
fn nothing_is_committed_while_a_chat_works_in_the_folder() {
    let (mut rig, id) = Rig::about_to_open(true, None);
    let opening = rig.opening(&id).unwrap();
    let action = Action::Submit {
        message: Message::from("One more thing"),
        how: Default::default(),
    };
    rig.engine.act(&id, action).unwrap();
    let refused = rig.open_it(&id, filled_in(&opening)).unwrap_err();
    assert!(refused.contains("still working"), "{refused}");
}

#[test]
fn commits_that_are_only_here_are_pushed_to_the_request() {
    let (mut rig, id) = Rig::about_to_open(true, None);
    let opening = rig.opening(&id).unwrap();
    done(rig.open_it(&id, filled_in(&opening)));
    git(
        &rig.folder(),
        &["commit", "--quiet", "--allow-empty", "-m", "More"],
    );
    assert_eq!(rig.look(&id).not_pushed, 1);
    let chat = id.clone();
    let report = done(rig.asked(move |engine, told| push(engine, &chat, told)));
    assert_eq!(report.not_pushed, 0);
    let pushed = said(&rig.hub(), &["show", "--no-patch", "--format=%s", BRANCH]);
    assert_eq!(pushed, "More");

    git(&rig.folder(), &["switch", "--quiet", "-c", "another"]);
    let chat = id.clone();
    let refused = rig
        .asked(move |engine, told| push(engine, &chat, told))
        .unwrap_err();
    assert!(refused.contains("not what is checked out"), "{refused}");
    assert_eq!(said(&rig.hub(), &["branch", "--list", "another"]), "");
}

#[test]
fn an_agent_opens_a_request_for_what_it_has_committed() {
    let (mut rig, id) = Rig::about_to_open(false, None);
    let refused = rig.create_tool(&id);
    assert!(refused.is_error);
    assert!(text(&refused).contains("no commits"), "{refused:?}");
    git(&rig.folder(), &["add", "cache.txt"]);
    git(&rig.folder(), &["commit", "--quiet", "-m", "Add a cache"]);
    let opened = rig.create_tool(&id);
    assert_eq!(
        text(&opened),
        "Opened #42 into main: https://github.com/acme/app/pull/42 Not in it: 1 file that is \
         not committed."
    );
    let again = rig.create_tool(&id);
    assert!(text(&again).contains("already has a pull request, #42"));
    assert_eq!(rig.forge.created().len(), 1);
}
