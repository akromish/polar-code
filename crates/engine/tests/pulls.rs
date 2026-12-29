use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use polar_core::pulls::{
    Check, Gate, Method, Outcome, PullChange, ReviewThread, Site, State, Step, Trouble,
};
use polar_core::{
    HarnessId, HarnessRegistry, ItemKind, MergedChats, Message, Origin, PullLink, PullReport,
    ThreadId, ThreadMeta, ThreadStore, Worktree, now_millis,
};
use polar_engine::pulls::{
    Which, answer_pull_tool, ask_the_agent, change_request, look, look_at_what_is_due, read_log,
};
use polar_engine::{Action, Engine, EngineOptions, Input};
use polar_forge::{Budget, FakeForge};
use polar_harness_replay::ReplayHarness;
use polar_mcp::{Call, Content, PullTool, Request, ToolOutput};

#[path = "pulls/following.rs"]
mod following;
#[path = "pulls/opening.rs"]
mod opening;
#[path = "pulls/starting.rs"]
mod starting;

const PATIENCE: Duration = Duration::from_secs(10);
const BRANCH: &str = "polar/cache";
const MINUTE: u64 = 60_000;

const TALKS: &str = r#"{"type":"turn_started"}
{"type":"item_started","item":{"id":"msg","kind":"assistant_message","text":""}}
{"type":"text_delta","item_id":"msg","delta":"Done."}
{"type":"item_completed","item":{"id":"msg","kind":"assistant_message","text":"Done."}}
{"type":"turn_ended","outcome":{"status":"completed"}}"#;

const OPENS: &str = r#"{"type":"turn_started"}
{"type":"item_started","item":{"id":"t","kind":"tool_call","name":"Bash","input":"gh pr create --fill","output":null,"status":"running"}}
{"type":"item_completed","item":{"id":"t","kind":"tool_call","name":"Bash","input":"gh pr create --fill","output":"https://github.com/acme/app/pull/42\n","status":"succeeded"}}
{"type":"turn_ended","outcome":{"status":"completed"}}"#;

struct Rig {
    engine: Engine,
    inputs: Receiver<Input>,
    forge: Arc<FakeForge>,
    dir: tempfile::TempDir,
}

fn git(folder: &Path, args: &[&str]) {
    let done = Command::new("git")
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(done.status.success(), "{done:?}");
}

fn rig(script: &str) -> Rig {
    rig_that_writes(script, None)
}

fn rig_that_writes(script: &str, reply: Option<&str>) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("app");
    std::fs::create_dir(&folder).unwrap();
    git(&folder, &["init", "--quiet", "-b", BRANCH]);
    let remote = "git@github.com:acme/app.git";
    git(&folder, &["remote", "add", "origin", remote]);
    let commit = ["commit", "--quiet", "--allow-empty", "-m", "One"];
    git(&folder, &commit);
    git(
        &folder,
        &["update-ref", "refs/remotes/origin/polar/cache", "HEAD"],
    );
    let mut harnesses = HarnessRegistry::default();
    let mut replay = ReplayHarness::from_jsonl(script, Duration::from_millis(2)).unwrap();
    if let Some(reply) = reply {
        replay = replay.with_title(reply);
    }
    harnesses.register(Arc::new(replay));
    let forge = Arc::new(FakeForge::default());
    let (sender, inputs) = mpsc::channel();
    let engine = Engine::new(EngineOptions {
        store: ThreadStore::open(&dir.path().join("data")).unwrap(),
        harnesses,
        tools: None,
        forge: forge.clone(),
        post: Arc::new(move |input| {
            sender.send(input).ok();
        }),
    })
    .unwrap();
    Rig {
        engine,
        inputs,
        forge,
        dir,
    }
}

impl Rig {
    fn folder(&self) -> PathBuf {
        self.dir.path().join("app")
    }

    fn start(&mut self, has_its_own_worktree: bool) -> ThreadId {
        let harness = HarnessId::new(ReplayHarness::ID);
        let mut meta = ThreadMeta::new(ThreadId::generate(), "Cache", harness, self.folder());
        meta.worktree = has_its_own_worktree.then(|| Worktree {
            path: self.folder(),
            source: self.dir.path().join("source"),
            branch: BRANCH.into(),
            base: "a".repeat(40),
            left_at: None,
            from: None,
            merged: None,
            request: None,
        });
        let id = meta.id.clone();
        self.engine
            .start(meta, Message::from("Add a cache"))
            .unwrap();
        self.engine.take(Box::new(|_| {}));
        id
    }

    fn until(&mut self, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !done(self) {
            let left = deadline.saturating_duration_since(Instant::now());
            let input = self.inputs.recv_timeout(left).expect("this never happened");
            self.engine.take(input);
        }
    }

    fn until_idle(&mut self, id: &ThreadId) {
        self.until(|rig| {
            let mut listed = rig.engine.listed();
            listed.any(|(meta, glance)| meta.id == *id && !glance.busy)
        });
    }

    fn asked<T: Send + 'static>(
        &mut self,
        ask: impl FnOnce(&mut Engine, Box<dyn FnOnce(T) + Send>) + Send + 'static,
    ) -> T {
        let answer = Arc::new(Mutex::new(None));
        let told = answer.clone();
        self.engine.take(Box::new(move |engine| {
            ask(
                engine,
                Box::new(move |answer| *told.lock().unwrap() = Some(answer)),
            );
        }));
        let waiting = answer.clone();
        self.until(move |_| waiting.lock().unwrap().is_some());
        answer.lock().unwrap().take().unwrap()
    }

    fn look(&mut self, id: &ThreadId) -> PullReport {
        let id = id.clone();
        self.asked(move |engine, told| look(engine, &id, true, Some(told)))
    }

    fn time_passes(&mut self, now: u64) {
        self.time_passes_for(now, Which::All);
    }

    fn time_passes_for(&mut self, now: u64, which: Which) {
        self.engine.take(Box::new(move |engine| {
            look_at_what_is_due(engine, now, which)
        }));
        std::thread::sleep(Duration::from_millis(150));
        while let Ok(input) = self.inputs.try_recv() {
            self.engine.take(input);
        }
    }

    fn ready(script: &str) -> (Self, ThreadId) {
        let mut rig = rig(script);
        rig.forge.put(FakeForge::request());
        let id = rig.start(true);
        rig.until_idle(&id);
        rig.look(&id);
        (rig, id)
    }

    fn until_read(&self, times: usize) {
        let deadline = Instant::now() + PATIENCE;
        while self.forge.reads() < times {
            assert!(Instant::now() < deadline, "nothing was read");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn see(&mut self, id: &ThreadId) {
        self.engine.act(id, Action::MarkSeen).unwrap();
    }

    fn change(&mut self, id: &ThreadId, change: PullChange) -> Result<PullReport, String> {
        let id = id.clone();
        self.asked(move |engine, told| change_request(engine, &id, change, told))
    }

    fn call(&mut self, id: &ThreadId, tool: PullTool) -> ToolOutput {
        let (call, answer) = Call::new(Request {
            chat: id.to_string(),
            token: String::new(),
            tool: String::new(),
            arguments: serde_json::Value::Null,
        });
        let id = id.clone();
        self.engine.take(Box::new(move |engine| {
            answer_pull_tool(engine, call, &id, tool);
        }));
        self.until(|_| !answer.is_empty());
        answer.try_recv().unwrap()
    }

    fn is_completed(&self, id: &ThreadId) -> bool {
        self.engine.meta(id).unwrap().is_completed()
    }

    fn links(&self, id: &ThreadId) -> Vec<PullLink> {
        self.engine.meta(id).unwrap().pull_requests.clone()
    }

    fn says(&self, id: &ThreadId) -> Vec<String> {
        self.links(id).iter().map(PullLink::label).collect()
    }
}

fn with_a_failed_check() -> polar_core::PullRequest {
    let mut request = FakeForge::request();
    request.checks = vec![Check {
        name: "test".into(),
        workflow: Some("CI".into()),
        outcome: Outcome::Failed,
        is_required: true,
        job: Some(7),
        address: None,
        ended_at: None,
    }];
    request
}

#[test]
fn a_chat_in_its_own_worktree_finds_the_request_of_its_branch_when_a_turn_ends() {
    let mut rig = rig(TALKS);
    let id = rig.start(true);
    rig.time_passes(now_millis());
    rig.until_idle(&id);
    let now = now_millis();
    rig.time_passes(now);
    assert!(rig.links(&id).is_empty());
    let looked = rig.forge.looked_up().len();
    assert!(looked > 0);
    rig.time_passes(now + 1);
    assert_eq!(rig.forge.looked_up().len(), looked, "nothing has happened");

    rig.forge.put(with_a_failed_check());
    rig.time_passes(now + 11_000);
    assert_eq!(rig.says(&id), ["#42 1 check failed"]);
    let updated_at = rig.engine.meta(&id).unwrap().updated_at;
    let saved = rig.dir.path().join("data");
    let saved = ThreadStore::open(&saved).unwrap().load_meta(&id).unwrap();
    assert_eq!(saved.pull_requests, rig.links(&id));
    assert_eq!(
        saved.updated_at, updated_at,
        "news of a request is not activity"
    );
}

#[test]
fn in_a_shared_checkout_only_the_command_that_opened_a_request_links_it() {
    let mut quiet = rig(TALKS);
    quiet.forge.put(FakeForge::request());
    let id = quiet.start(false);
    quiet.until_idle(&id);
    quiet.time_passes(now_millis());
    assert!(quiet.forge.looked_up().is_empty());
    assert!(quiet.look(&id).request.is_none());
    assert!(quiet.links(&id).is_empty());

    let mut opens = rig(OPENS);
    opens.forge.put(FakeForge::request());
    let id = opens.start(false);
    opens.until_idle(&id);
    opens.time_passes(now_millis());
    assert_eq!(opens.says(&id), ["#42 Ready to merge"]);
    assert!(opens.forge.looked_up().is_empty());
}

#[test]
fn a_request_of_a_repository_that_is_not_a_remote_is_never_linked() {
    let mut rig = rig(OPENS);
    let elsewhere = "git@github.com:someone/else.git";
    git(&rig.folder(), &["remote", "set-url", "origin", elsewhere]);
    rig.forge.put(FakeForge::request());
    let id = rig.start(false);
    rig.until_idle(&id);
    rig.time_passes(now_millis());
    assert!(rig.links(&id).is_empty());
    assert_eq!(rig.forge.reads(), 0);
}

#[test]
fn an_open_request_is_looked_at_now_and_then_and_a_merged_one_no_more() {
    let mut rig = rig(TALKS);
    rig.forge.put(FakeForge::request());
    let id = rig.start(true);
    rig.until_idle(&id);
    rig.look(&id);
    let now = now_millis();
    let reads = rig.forge.reads();
    rig.time_passes(now + 5 * MINUTE);
    assert_eq!(rig.forge.reads(), reads);

    let budget = Budget {
        limit: 5000,
        remaining: 100,
        resets_at: now + 30 * MINUTE,
    };
    rig.forge.leave(budget);
    rig.time_passes(now + 11 * MINUTE);
    assert_eq!(rig.forge.reads(), reads + 1);
    rig.time_passes(now + 25 * MINUTE);
    assert_eq!(rig.forge.reads(), reads + 1, "little is left of the limit");

    let mut merged = FakeForge::request();
    merged.state = State::Merged;
    rig.forge.put(merged);
    rig.time_passes(now + 31 * MINUTE);
    assert_eq!(rig.says(&id), ["#42 Merged"]);
    let reads = rig.forge.reads();
    rig.time_passes(now + 90 * MINUTE);
    assert_eq!(rig.forge.reads(), reads);
}

#[test]
fn a_look_that_fails_keeps_what_was_known() {
    let mut rig = rig(TALKS);
    rig.forge.put(FakeForge::request());
    let id = rig.start(true);
    rig.until_idle(&id);
    let known = rig.look(&id);
    assert_eq!(known.trouble, None);
    rig.forge
        .fail_with(Some(Trouble::Failed("no route to host".into())));
    let still = rig.look(&id);
    assert_eq!(still.request, known.request);
    assert_eq!(still.read_at, known.read_at);
    assert_eq!(
        still.trouble,
        Some(Trouble::Failed("no route to host".into()))
    );
    assert_eq!(rig.says(&id), ["#42 Ready to merge"]);
}

#[test]
fn the_agent_is_given_the_failed_checks_with_their_logs() {
    let mut rig = rig(TALKS);
    rig.forge.put(with_a_failed_check());
    let id = rig.start(true);
    rig.until_idle(&id);
    rig.look(&id);

    let chat = id.clone();
    let log = rig.asked(move |engine, told| read_log(engine, &chat, 7, told));
    let end = "job 7\nProcess completed with exit code 1.".to_owned();
    assert_eq!(log, Ok(end.clone()));

    let chat = id.clone();
    let sent = rig.asked(move |engine, told| ask_the_agent(engine, &chat, Step::FixChecks, told));
    assert_eq!(sent, Ok(()));
    rig.until_idle(&id);
    let items = rig.engine.watch(&id).unwrap().snapshot.items;
    let told = items.iter().find_map(|item| match &item.kind {
        ItemKind::UserMessage {
            text,
            origin: Some(origin),
            ..
        } => Some((text, origin)),
        _ => None,
    });
    let (text, origin) = told.expect("the chat got a message");
    assert!(text.contains(&end), "{text}");
    let about = "1 check failed".to_owned();
    assert_eq!(
        *origin,
        Origin::PullRequest {
            site: Site::GitHub,
            number: 42,
            about,
            is_news: false
        }
    );
}

#[test]
fn a_merge_request_on_gitlab_is_found_told_of_and_merged_in_gitlabs_words() {
    let mut rig = rig(TALKS);
    let remote = "git@gitlab.com:acme/web/shop.git";
    let set = ["remote", "set-url", "origin", remote];
    git(&rig.folder(), &set);
    let request = FakeForge::merge_request();
    rig.forge.put(request.clone());
    let id = rig.start(true);
    rig.until_idle(&id);
    rig.look(&id);
    assert_eq!(rig.says(&id), ["!42 Ready to merge"]);
    assert_eq!(
        rig.links(&id)[0].repository.to_string(),
        "gitlab.com/acme/web/shop"
    );

    let read = rig.call(&id, PullTool::Read);
    let read = text(&read);
    assert!(read.starts_with("Merge request !42 of this chat"), "{read}");
    assert!(read.contains("<from_gitlab>"), "{read}");
    let merge = PullTool::Merge {
        commit: request.commit,
        method: None,
        when_ready: false,
    };
    let merged = rig.call(&id, merge);
    let merged = text(&merged);
    assert!(merged.starts_with("Merged !42 into main."), "{merged}");
}

#[test]
fn nothing_is_sent_about_a_request_that_has_moved_on() {
    let mut rig = rig(TALKS);
    rig.forge.put(with_a_failed_check());
    let id = rig.start(true);
    rig.until_idle(&id);
    rig.look(&id);
    rig.forge.put(FakeForge::request());
    let chat = id.clone();
    let sent = rig.asked(move |engine, told| ask_the_agent(engine, &chat, Step::FixChecks, told));
    assert!(sent.unwrap_err().contains("It now says \"Ready to merge\""));
    assert_eq!(rig.says(&id), ["#42 Ready to merge"]);
}

fn merge() -> PullChange {
    PullChange::Merge {
        method: Method::Squash,
        commit: FakeForge::request().commit,
    }
}

fn merge_tool(commit: &str, when_ready: bool) -> PullTool {
    PullTool::Merge {
        commit: commit.into(),
        method: None,
        when_ready,
    }
}

fn text(output: &ToolOutput) -> &str {
    match &output.content[..] {
        [Content::Text { text }] => text,
        other => panic!("not one text: {other:?}"),
    }
}

#[test]
fn a_chat_whose_request_is_merged_is_completed_and_remembers_the_commit() {
    let (mut rig, id) = Rig::ready(TALKS);
    rig.see(&id);
    let report = rig.change(&id, merge()).unwrap();
    assert_eq!(report.request.unwrap().state, State::Merged);
    assert_eq!(rig.forge.changes(), [merge()]);
    rig.until(|rig| rig.is_completed(&id));
    assert_eq!(rig.says(&id), ["#42 Merged"]);
    let worktree = rig.engine.meta(&id).unwrap().worktree.clone().unwrap();
    assert_eq!(worktree.merged, Some(FakeForge::request().commit));

    rig.engine.act(&id, Action::SetCompleted(false)).unwrap();
    rig.look(&id);
    rig.time_passes(now_millis() + MINUTE);
    assert!(!rig.is_completed(&id), "it is completed only once");
}

#[test]
fn a_merged_chat_is_kept_open_until_its_reply_is_read_and_for_good_if_told_so() {
    let (mut rig, id) = Rig::ready(TALKS);
    rig.change(&id, merge()).unwrap();
    rig.time_passes(now_millis());
    assert!(!rig.is_completed(&id), "its reply has not been read");
    rig.see(&id);
    rig.time_passes(now_millis());
    assert!(rig.is_completed(&id));

    let (mut rig, id) = Rig::ready(TALKS);
    rig.change(&id, merge()).unwrap();
    let action = Action::Submit {
        message: Message::from("One more thing"),
        how: Default::default(),
    };
    rig.engine.act(&id, action).unwrap();
    rig.until_idle(&id);
    rig.see(&id);
    rig.time_passes(now_millis());
    assert!(!rig.is_completed(&id), "the user went on with it");

    let (mut rig, id) = Rig::ready(TALKS);
    rig.engine.after_a_merge(MergedChats::Keep);
    rig.see(&id);
    rig.change(&id, merge()).unwrap();
    rig.time_passes(now_millis());
    assert!(!rig.is_completed(&id));
}

#[test]
fn a_chat_with_work_that_is_not_in_the_merge_stays_open() {
    let (mut rig, id) = Rig::ready(TALKS);
    rig.see(&id);
    std::fs::write(rig.folder().join("new.txt"), "text").unwrap();
    let report = rig.change(&id, merge()).unwrap();
    assert_eq!(report.not_committed, 1);
    rig.time_passes(now_millis());
    assert!(!rig.is_completed(&id));
}

#[test]
fn a_closed_request_completes_nothing() {
    let (mut rig, id) = Rig::ready(TALKS);
    rig.see(&id);
    let mut closed = FakeForge::request();
    closed.state = State::Closed;
    rig.forge.put(closed);
    rig.look(&id);
    rig.time_passes(now_millis());
    assert_eq!(rig.says(&id), ["#42 Closed"]);
    assert!(!rig.is_completed(&id));
}

#[test]
fn a_merge_whose_answer_was_lost_counts_and_one_of_a_branch_that_moved_is_not_tried() {
    let (mut rig, id) = Rig::ready(TALKS);
    rig.forge.lose_answers();
    let report = rig.change(&id, merge()).unwrap();
    assert_eq!(report.request.unwrap().state, State::Merged);

    let (mut rig, id) = Rig::ready(TALKS);
    let mut moved = FakeForge::request();
    moved.commit = "c".repeat(40);
    rig.forge.put(moved);
    let refused = rig.change(&id, merge()).unwrap_err();
    assert!(refused.contains("at another commit"), "{refused}");
    assert_eq!(rig.forge.changes(), []);
}

#[test]
fn a_reply_is_sent_once_also_if_its_answer_was_lost_and_a_thread_is_resolved() {
    let (mut rig, id) = Rig::ready(TALKS);
    let mut request = FakeForge::request();
    request.threads = vec![ReviewThread {
        id: "t1".into(),
        path: "src/main.rs".into(),
        line: None,
        is_outdated: false,
        can_reply: true,
        can_resolve: true,
        comments: Vec::new(),
    }];
    rig.forge.put(request);
    rig.forge.lose_answers();
    let reply = PullChange::Reply {
        thread: "t1".into(),
        text: "It is faster.".into(),
    };
    let report = rig.change(&id, reply.clone()).unwrap();
    let said = &report.request.unwrap().threads[0].comments;
    assert_eq!((said.len(), &*said[0].text), (1, "It is faster."));
    let refused = rig.change(&id, reply.clone()).unwrap_err();
    assert!(refused.contains("already ends"), "{refused}");

    let resolve = PullChange::Resolve {
        thread: "t1".into(),
    };
    let report = rig.change(&id, resolve.clone()).unwrap();
    assert!(report.request.unwrap().threads.is_empty());
    assert!(rig.change(&id, resolve.clone()).is_err());
    assert_eq!(rig.forge.changes(), [reply, resolve]);
}

#[test]
fn a_look_that_began_before_a_merge_does_not_undo_what_the_merge_found() {
    let (mut rig, id) = Rig::ready(TALKS);
    let release = rig.forge.hold_next_read();
    let reads = rig.forge.reads();
    let late = Arc::new(Mutex::new(None));
    let (chat, told) = (id.clone(), late.clone());
    rig.engine.take(Box::new(move |engine| {
        let told = move |report: PullReport| *told.lock().unwrap() = Some(report);
        look(engine, &chat, true, Some(Box::new(told)));
    }));
    rig.until_read(reads + 1);
    rig.change(&id, merge()).unwrap();
    drop(release);
    let waiting = late.clone();
    rig.until(move |_| waiting.lock().unwrap().is_some());
    let report = late.lock().unwrap().take().unwrap();
    assert_eq!(report.request.unwrap().state, State::Merged);
    assert_eq!(rig.says(&id), ["#42 Merged"]);
}

#[test]
fn an_agent_merges_only_the_commit_it_names_and_nothing_is_left_behind() {
    let (mut rig, id) = Rig::ready(TALKS);
    let commit = FakeForge::request().commit;
    let read = rig.call(&id, PullTool::Read);
    assert!(text(&read).contains(&format!("Its latest commit: {commit}")));

    let refused = rig.call(&id, merge_tool("abc", false));
    assert!(refused.is_error && text(&refused).contains(&commit));
    let file = rig.folder().join("new.txt");
    std::fs::write(&file, "text").unwrap();
    let refused = rig.call(&id, merge_tool(&commit, false));
    assert!(refused.is_error);
    assert!(text(&refused).contains("1 file that is not committed"));
    assert_eq!(rig.forge.changes(), []);

    std::fs::remove_file(file).unwrap();
    let merged = rig.call(&id, merge_tool(&commit, false));
    assert_eq!(text(&merged), "Merged #42 into main.");
    assert_eq!(rig.forge.changes(), [merge()]);
}

#[test]
fn an_agent_can_leave_the_merge_to_github() {
    let (mut rig, id) = Rig::ready(TALKS);
    let mut blocked = FakeForge::request();
    blocked.gate = Gate::Blocked;
    rig.forge.put(blocked);
    let commit = FakeForge::request().commit;
    let refused = rig.call(&id, merge_tool(&commit, false));
    assert!(refused.is_error, "{refused:?}");
    let left = rig.call(&id, merge_tool(&commit, true));
    assert!(text(&left).starts_with("Not merged yet."), "{left:?}");
    let report = rig.change(&id, PullChange::StopWaiting).unwrap();
    assert!(!report.request.unwrap().waits_to_merge());
}
