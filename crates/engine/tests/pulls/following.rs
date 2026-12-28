use polar_core::pulls::{Comment, Follow, Paused, Remark};
use polar_engine::pulls::follow;
use polar_harness_replay::ReplayHarness;

use super::*;

const FAILS: &str = r#"{"type":"turn_started"}
{"type":"turn_ended","outcome":{"status":"failed","message":"The limit of your plan is reached."}}"#;

const RUNS_ON: &str = r#"{"type":"turn_started"}
{"type":"item_started","item":{"id":"msg","kind":"assistant_message","text":""}}"#;

fn failing_at(commit: char) -> polar_core::PullRequest {
    polar_core::PullRequest {
        commit: commit.to_string().repeat(40),
        ..with_a_failed_check()
    }
}

fn remark(id: &str, author: &str, at: u64) -> Remark {
    Remark {
        id: id.into(),
        wants_changes: true,
        comment: Comment {
            author: author.into(),
            text: format!("{author} would name it otherwise."),
            at: Some(at),
            is_by_an_app: false,
        },
    }
}

impl Rig {
    fn follows(script: &str, request: polar_core::PullRequest) -> (Self, ThreadId) {
        let (mut rig, id) = Self::ready(script);
        rig.forge.put(request);
        rig.follow(&id, Follow::On).unwrap();
        (rig, id)
    }

    fn follow(&mut self, id: &ThreadId, how: Follow) -> Result<(), String> {
        let id = id.clone();
        self.asked(move |engine, told| told(follow(engine, &id, how)))
    }

    fn news(&mut self, id: &ThreadId) -> Vec<String> {
        let items = self.engine.watch(id).unwrap().snapshot.items;
        let about = items.into_iter().filter_map(|item| match item.kind {
            ItemKind::UserMessage {
                origin:
                    Some(Origin::PullRequest {
                        about,
                        is_news: true,
                        ..
                    }),
                ..
            } => Some(about),
            _ => None,
        });
        about.collect()
    }

    fn paused(&self, id: &ThreadId) -> Option<Paused> {
        let following = self.engine.meta(id).unwrap().following.as_ref();
        following.expect("it is followed").paused()
    }

    fn later(&mut self, id: &ThreadId, minutes: u64) {
        self.time_passes(now_millis() + minutes * MINUTE);
        self.until_idle(id);
    }

    fn write(&mut self, id: &ThreadId, text: &str) {
        let action = Action::Submit {
            message: Message::from(text),
            how: Default::default(),
        };
        self.engine.act(id, action).unwrap();
        self.engine.take(Box::new(|_| {}));
    }

    fn after_a_restart(self) -> Self {
        let Self {
            engine, forge, dir, ..
        } = self;
        drop(engine);
        let store = ThreadStore::open(&dir.path().join("data")).unwrap();
        let harness = ReplayHarness::from_jsonl(TALKS, Duration::from_millis(2)).unwrap();
        let mut harnesses = HarnessRegistry::default();
        harnesses.register(Arc::new(harness));
        let (sender, inputs) = mpsc::channel();
        let engine = Engine::new(EngineOptions {
            store,
            harnesses,
            tools: None,
            forge: forge.clone(),
            post: Arc::new(move |input| {
                sender.send(input).ok();
            }),
        });
        Self {
            engine: engine.unwrap(),
            inputs,
            forge,
            dir,
        }
    }
}

#[test]
fn news_is_told_once_and_again_only_about_another_commit() {
    let (mut rig, id) = Rig::ready(TALKS);
    rig.forge.put(failing_at('a'));
    rig.later(&id, 11);
    assert!(rig.news(&id).is_empty(), "nobody asked for it");

    rig.follow(&id, Follow::On).unwrap();
    rig.later(&id, 0);
    assert_eq!(rig.news(&id), ["1 check failed"]);
    for minutes in [1, 3, 6, 9] {
        rig.later(&id, minutes);
    }
    assert_eq!(rig.news(&id).len(), 1);

    rig.forge.put(failing_at('b'));
    rig.later(&id, 12);
    assert_eq!(rig.news(&id), ["1 check failed", "1 check failed"]);

    rig.follow(&id, Follow::Off).unwrap();
    rig.forge.put(failing_at('c'));
    rig.later(&id, 30);
    assert_eq!(rig.news(&id).len(), 2);
}

#[test]
fn only_who_can_push_is_heard() {
    let mut request = FakeForge::request();
    let said_at = now_millis() - 10 * MINUTE;
    request.remarks = vec![remark("r1", "eve", said_at)];
    let (mut rig, id) = Rig::follows(TALKS, request.clone());
    rig.forge.let_push("sam");
    rig.later(&id, 0);
    assert_eq!(rig.forge.asked_about(), ["eve"]);
    assert!(rig.news(&id).is_empty());

    request.remarks.push(remark("r2", "sam", said_at + 1));
    rig.forge.put(request);
    rig.later(&id, 3);
    assert_eq!(rig.news(&id), ["1 new comment"]);
    let items = rig.engine.watch(&id).unwrap().snapshot.items;
    let is_quoted = |name: &str| {
        let wrote = format!("{name} wrote:");
        items.iter().any(|item| {
            matches!(&item.kind, ItemKind::UserMessage { text, .. } if text.contains(&wrote))
        })
    };
    assert!(is_quoted("sam") && !is_quoted("eve"));
}

#[test]
fn news_waits_until_the_turn_is_over_and_is_read_again_then() {
    let mut rig = rig(RUNS_ON);
    rig.forge.put(failing_at('a'));
    let id = rig.start(true);
    rig.look(&id);
    rig.follow(&id, Follow::On).unwrap();
    for minutes in [0, 11, 22] {
        rig.time_passes(now_millis() + minutes * MINUTE);
    }
    assert!(rig.news(&id).is_empty());
    let meta = rig.engine.meta(&id).unwrap();
    assert!(meta.queue.is_empty(), "nothing old waits to be sent");
    assert_eq!(rig.paused(&id), None);
}

#[test]
fn it_stops_after_five_in_a_row_until_the_user_writes() {
    let (mut rig, id) = Rig::follows(TALKS, failing_at('0'));
    for (round, commit) in ('1'..='7').enumerate() {
        rig.later(&id, 3 * round as u64);
        rig.forge.put(failing_at(commit));
    }
    assert_eq!(rig.news(&id).len(), 5);
    assert_eq!(rig.paused(&id), Some(Paused::Limit));

    rig.write(&id, "Try it without the lock");
    assert_eq!(rig.paused(&id), None);
    rig.until_idle(&id);
    rig.later(&id, 40);
    assert_eq!(rig.news(&id).len(), 6);
}

#[test]
fn a_turn_that_fails_pauses_it_and_going_on_tells_what_is_still_wrong() {
    let (mut rig, id) = Rig::follows(FAILS, failing_at('a'));
    rig.later(&id, 0);
    assert_eq!(rig.news(&id).len(), 1);
    assert_eq!(rig.paused(&id), Some(Paused::Failed));
    rig.later(&id, 20);
    assert_eq!(rig.news(&id).len(), 1);

    rig.follow(&id, Follow::GoOn).unwrap();
    rig.later(&id, 21);
    assert_eq!(rig.news(&id).len(), 2);
}

#[test]
fn stop_pauses_it() {
    let word = r#"{"type":"text_delta","item_id":"msg","delta":"word "}"#;
    let talks_long = [RUNS_ON, &[word; 2_000].join("\n")].join("\n");
    let mut rig = rig(&talks_long);
    rig.forge.put(failing_at('a'));
    let id = rig.start(true);
    rig.look(&id);
    rig.follow(&id, Follow::On).unwrap();
    rig.engine.act(&id, Action::Interrupt).unwrap();
    rig.until_idle(&id);
    assert_eq!(rig.paused(&id), Some(Paused::Stopped));
    rig.later(&id, 20);
    assert!(rig.news(&id).is_empty());
}

#[test]
fn after_a_restart_it_waits_for_the_user_and_repeats_nothing() {
    let (mut rig, id) = Rig::follows(TALKS, failing_at('a'));
    rig.later(&id, 0);
    assert_eq!(rig.news(&id).len(), 1);

    let mut rig = rig.after_a_restart();
    rig.later(&id, 20);
    assert_eq!(rig.paused(&id), Some(Paused::Restarted));
    rig.follow(&id, Follow::GoOn).unwrap();
    rig.later(&id, 40);
    assert_eq!(rig.paused(&id), None);
    assert_eq!(rig.news(&id).len(), 1);
    rig.forge.put(failing_at('b'));
    rig.later(&id, 60);
    assert_eq!(rig.news(&id).len(), 2);
}

#[test]
fn it_ends_with_the_request_and_with_the_chat() {
    let (mut rig, id) = Rig::follows(TALKS, FakeForge::request());
    let mut merged = FakeForge::request();
    merged.state = State::Merged;
    rig.forge.put(merged);
    rig.later(&id, 3);
    assert_eq!(rig.engine.meta(&id).unwrap().following, None);
    let refused = rig.follow(&id, Follow::On).unwrap_err();
    assert!(refused.contains("no open pull request"), "{refused}");

    let (mut rig, id) = Rig::follows(TALKS, FakeForge::request());
    rig.engine.act(&id, Action::SetCompleted(true)).unwrap();
    assert_eq!(rig.engine.meta(&id).unwrap().following, None);
    assert!(rig.follow(&id, Follow::On).is_err());
}

#[test]
fn a_snoozed_chat_stays_snoozed() {
    let (mut rig, id) = Rig::follows(TALKS, failing_at('a'));
    let snooze = Some(polar_core::Snooze::UntilWoken);
    rig.engine.act(&id, Action::SetSnoozed(snooze)).unwrap();
    rig.later(&id, 0);
    assert_eq!(rig.news(&id).len(), 1);
    assert_eq!(rig.engine.meta(&id).unwrap().snoozed, snooze);
}

#[test]
fn without_an_app_only_what_is_followed_is_looked_at() {
    let (mut rig, id) = Rig::ready(TALKS);
    let reads = rig.forge.reads();
    let later = now_millis() + 30 * MINUTE;
    rig.time_passes_for(later, Which::Followed);
    assert_eq!(rig.forge.reads(), reads);

    rig.forge.put(failing_at('a'));
    rig.follow(&id, Follow::On).unwrap();
    rig.time_passes_for(later, Which::Followed);
    rig.until_idle(&id);
    assert_eq!(rig.news(&id).len(), 1);
}

#[test]
fn an_agent_follows_it_but_cannot_get_around_the_limit() {
    let (mut rig, id) = Rig::ready(TALKS);
    let on = rig.call(&id, PullTool::Follow { on: true });
    assert!(text(&on).starts_with("Followed."), "{on:?}");
    for (round, commit) in ('0'..='5').enumerate() {
        rig.forge.put(failing_at(commit));
        rig.later(&id, 3 * (round as u64 + 1));
    }
    assert_eq!(rig.news(&id).len(), 5);
    let refused = rig.call(&id, PullTool::Follow { on: true });
    assert!(refused.is_error && text(&refused).contains("Only the user"));

    rig.call(&id, PullTool::Follow { on: false });
    rig.call(&id, PullTool::Follow { on: true });
    rig.later(&id, 40);
    assert_eq!(rig.news(&id).len(), 5);
    assert_eq!(rig.paused(&id), Some(Paused::Limit));
}
