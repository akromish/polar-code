use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use polar_core::moving::{self, Arrival, Landed, Luggage};
use polar_core::{
    Attachment, Beside, Handoff, Harness, HarnessId, HarnessRegistry, Item, ItemKind, Parked,
    SessionRef, ThreadId, ThreadMeta, ThreadRuntime, ThreadStore,
};
use polar_harness_replay::ReplayHarness;

struct Machine {
    dir: tempfile::TempDir,
    store: ThreadStore,
}

impl Machine {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("git/radio")).unwrap();
        let store = ThreadStore::open(dir.path()).unwrap();
        Self { dir, store }
    }

    fn arrival(&self) -> Arrival {
        Arrival {
            chat: ThreadId::generate(),
            base: self.dir.path().join("git"),
            own_folders: self.dir.path().join("own"),
            repo: Some("radio".into()),
            from: None,
            to: Some("pc".into()),
        }
    }

    fn open(&self, meta: ThreadMeta) -> ThreadRuntime {
        let harness: Arc<dyn Harness> = Arc::new(ReplayHarness::demo(Duration::ZERO));
        let mut harnesses = HarnessRegistry::default();
        harnesses.register(harness.clone());
        let mut runtime = ThreadRuntime::open(meta, self.store.clone(), Some(harness)).unwrap();
        runtime.offer_harnesses(harnesses);
        runtime
    }
}

fn session() -> SessionRef {
    SessionRef {
        native_id: "s-1".into(),
        resume_cursor: Some("turn-1".into()),
    }
}

fn chat_on(machine: &Machine) -> ThreadMeta {
    let mut meta = ThreadMeta::new(
        ThreadId::generate(),
        "Fix the radio",
        HarnessId::new(ReplayHarness::ID),
        machine.dir.path().join("git/radio"),
    );
    meta.repo = Some("radio".into());
    meta.session = Some(session());
    meta.parent = Some(ThreadId::generate());
    meta.reports_to = vec![ThreadId::generate()];
    meta.parked = vec![Parked {
        harness: HarnessId::new("codex"),
        session: session(),
        rewound: false,
        seen: "u".into(),
    }];
    machine.store.save_meta(&meta).unwrap();
    let store = &machine.store;
    let image = |bytes| store.save_image(&meta.id, "image/png", bytes).unwrap();
    let (kept, lost) = (image(b"kept"), image(b"lost"));
    fs::remove_file(store.image_path(&meta.id, &lost).unwrap()).unwrap();
    let attached = |file: String| Attachment::Image {
        name: "bear.png".into(),
        media_type: "image/png".into(),
        file,
    };
    let said = |id: &str, text: &str, attachments| Item {
        id: id.into(),
        kind: ItemKind::UserMessage {
            text: text.into(),
            attachments,
            sent_from: Some(session()),
            steered: false,
            origin: None,
        },
    };
    let reply = Item {
        id: "a".into(),
        kind: ItemKind::AssistantMessage {
            text: "It hums.".into(),
        },
    };
    for item in [
        said("u", "Listen", vec![attached(kept), attached(lost)]),
        reply,
        said("u2", "Louder", Vec::new()),
    ] {
        store.append_item(&meta.id, &item).unwrap();
    }
    meta
}

fn moved(from: &Machine, to: &Machine, meta: ThreadMeta) -> (Luggage, Landed) {
    let folder = moving::folder_for(&to.arrival().base, meta.repo.as_deref()).unwrap();
    let known = moving::commits_in(&folder).unwrap();
    let luggage = moving::pack(&from.store, meta, known.as_deref()).unwrap();
    let landed = moving::land(&to.store, luggage.clone(), to.arrival()).unwrap();
    (luggage, landed)
}

#[test]
fn a_chat_arrives_whole_but_without_the_session_it_had() {
    let (mac, pc) = (Machine::new(), Machine::new());
    let (luggage, landed) = moved(&mac, &pc, chat_on(&mac));
    assert_eq!(luggage.images.len(), 1, "a lost image does not stop it");
    assert_eq!(luggage.last_item(), "u2");
    assert!(landed.problems[0].contains("Only the conversation"));

    let meta = pc.store.list().unwrap().remove(0);
    assert_eq!(meta, *landed.meta);
    assert_eq!(meta.working_dir, pc.dir.path().join("git/radio"));
    assert_eq!((&meta.session, &meta.parent), (&None, &None));
    assert!(meta.parked.is_empty() && meta.reports_to.is_empty());
    let handoff = Handoff {
        from: HarnessId::new(ReplayHarness::ID),
        seen: None,
        announced: false,
    };
    assert_eq!(meta.handoff, Some(handoff));

    let items = pc.store.load_items(&meta.id).unwrap();
    assert_eq!(items.len(), 4);
    let ItemKind::MachineChanged { from, to } = &items[3].kind else {
        panic!("the last row says that it moved");
    };
    assert_eq!((from, to.as_deref()), (&None, Some("pc")));
    assert!(items.iter().all(|item| {
        !matches!(
            &item.kind,
            ItemKind::UserMessage {
                sent_from: Some(_),
                ..
            }
        )
    }));

    let mut runtime = pc.open(meta);
    assert!(
        runtime.hands_over(),
        "the next message brings it up to date"
    );
    assert!(runtime.can_rewind_to("u2"));
    let rewound = runtime.rewind_to("u2").unwrap();
    assert_eq!(rewound.message.text, "Louder");
    assert_eq!(runtime.meta().session, None);
    assert!(runtime.meta().handoff.is_some());
}

#[test]
fn a_message_that_waits_or_an_empty_chat_keeps_it_where_it_is() {
    let mac = Machine::new();
    let mut meta = chat_on(&mac);
    assert!(moving::may_leave(&meta, None).is_ok());
    let queued = r#"[{"id":"q","text":"Later"}]"#;
    meta.queue = serde_json::from_str(queued).unwrap();
    let error = moving::may_leave(&meta, None).unwrap_err();
    assert!(error.to_string().contains("waiting"), "{error}");

    let mut runtime = mac.open(chat_on(&mac));
    runtime.send("Go").unwrap();
    let error = moving::may_leave(runtime.meta(), Some(runtime.state())).unwrap_err();
    assert!(error.to_string().contains("working"), "{error}");

    let mut empty = chat_on(&mac);
    empty.id = ThreadId::generate();
    assert!(moving::pack(&mac.store, empty, None).is_err());
}

#[test]
fn what_another_machine_says_cannot_leave_the_folder_for_repos() {
    let (mac, pc) = (Machine::new(), Machine::new());
    let base = Path::new("/git");
    for repo in ["../etc", "/etc", "", "a/../../b"] {
        assert!(moving::folder_for(base, Some(repo)).is_err(), "{repo}");
    }
    let luggage = moving::pack(&mac.store, chat_on(&mac), None).unwrap();
    let mut arrival = pc.arrival();
    arrival.chat = serde_json::from_str("\"../../evil\"").unwrap();
    assert!(moving::land(&pc.store, luggage.clone(), arrival.clone()).is_err());
    assert!(pc.store.keep_image(&arrival.chat, "a.png", b"x").is_err());
    let id = ThreadId::generate();
    assert!(pc.store.keep_image(&id, "../a.png", b"x").is_err());

    fs::remove_dir(pc.dir.path().join("git/radio")).unwrap();
    arrival.chat = ThreadId::generate();
    arrival.repo = Some("../etc".into());
    assert!(moving::land(&pc.store, luggage, arrival).is_err());
    assert!(pc.store.list().unwrap().is_empty());
}

#[test]
fn a_chat_whose_files_stay_gets_a_folder_of_its_own() {
    let (mac, pc) = (Machine::new(), Machine::new());
    fs::remove_dir(pc.dir.path().join("git/radio")).unwrap();
    let mut meta = chat_on(&mac);
    meta.beside = Some(Beside {
        chat: ThreadId::generate(),
        was_read: true,
    });
    let (_, landed) = moved(&mac, &pc, meta);
    assert!(landed.problems[0].contains("Only the conversation"));
    assert_eq!((&landed.meta.repo, &landed.meta.beside), (&None, &None));
    assert!(landed.meta.wants_folder);
    let mut runtime = pc.open(*landed.meta);
    runtime.send("Go on").unwrap();
    let folder = &runtime.meta().working_dir;
    assert!(folder.is_dir() && folder.starts_with(pc.dir.path().join("own")));
    assert!(runtime.meta().own_folder);
}

#[test]
fn a_chat_without_a_repo_says_before_and_after_that_no_files_move() {
    let (mac, pc) = (Machine::new(), Machine::new());
    let mut meta = chat_on(&mac);
    let asked = moving::consequence(&meta, "this Mac");
    assert!(asked.contains("If radio is a git repository"), "{asked}");
    meta.repo = None;
    let asked = moving::consequence(&meta, "this Mac");
    assert!(asked.contains("no files will move"), "{asked}");
    assert!(asked.contains("stays on this Mac"), "{asked}");

    let luggage = moving::pack(&mac.store, meta, None).unwrap();
    assert!(luggage.code.is_none());
    let arrival = Arrival {
        repo: None,
        ..pc.arrival()
    };
    let landed = moving::land(&pc.store, luggage, arrival).unwrap();
    assert!(landed.problems[0].contains("Only the conversation"));
    assert_eq!(landed.meta.worktree, None, "the handoff goes by this");
}

#[test]
fn a_chat_goes_on_with_another_harness_where_its_own_is_missing() {
    let (mac, pc) = (Machine::new(), Machine::new());
    let mut meta = chat_on(&mac);
    meta.harness = HarnessId::new("claude");
    let (_, landed) = moved(&mac, &pc, meta);
    let mut harnesses = HarnessRegistry::default();
    harnesses.register(Arc::new(ReplayHarness::demo(Duration::ZERO)));
    let mut runtime = ThreadRuntime::open(*landed.meta, pc.store.clone(), None).unwrap();
    runtime.offer_harnesses(harnesses);
    assert!(runtime.send("Go on").is_err());
    let replay = HarnessId::new(ReplayHarness::ID);
    let offered: Vec<HarnessId> = runtime
        .state()
        .harness_choices()
        .map(|harness| harness.id())
        .collect();
    assert_eq!(offered, std::slice::from_ref(&replay));
    runtime.switch(&replay, Default::default()).unwrap();
    runtime.send("Go on").unwrap();
    let items = runtime.state().transcript().items();
    assert!(items.iter().any(|item| {
        matches!(&item.kind, ItemKind::HarnessSwitched { from, to }
            if from.as_str() == "claude" && *to == replay)
    }));
}
