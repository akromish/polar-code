use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::{Result, anyhow};
use async_channel::{Receiver, Sender, TryRecvError};
use polar_core::runtime::SessionEvents;
use polar_core::{
    BackgroundTask, Capabilities, ChatRef, ChatState, Created, DEFAULT_TITLE, FollowUp, Harness,
    HarnessEvent, HarnessId, HarnessRegistry, Item, ItemKind, Message, Origin, PermissionMode,
    Publisher, Response, RunSettings, Sent, Session, SessionHandle, SessionOptions, SessionRef,
    Snapshot, ThreadId, ThreadMeta, ThreadRuntime, ThreadStore, ToolStatus, TurnOutcome, Worktree,
};
use polar_harness_testkit::Validator;
use proptest::prelude::*;
use proptest::sample::Index;

const IDS: [&str; 3] = ["claude", "codex", "forgetful"];

const FORGETFUL: usize = 2;

#[derive(Debug, Clone)]
enum Op {
    WholeTurn { fails: bool },
    Send,
    FollowUp(FollowUp),
    ReceiveFromChat,
    SendQueued(Index),
    EditQueued(Index),
    RemoveQueued(Index),
    Interrupt,
    Switch(usize),
    RewindTo(Index),
    Restart,
    EndIdleSession,
    WorktreeDone { works: bool },
    AgentReads,
    AgentReplies,
    AgentStartsTool,
    AgentFinishesTool(Index),
    AgentTakesSteer,
    AgentEndsTurn,
    AgentFails,
    AgentRefuses,
    AgentCrashes,
    AgentStartsTurn,
    AgentTogglesBackground,
    Watch,
    Unwatch,
    Deliver(usize),
    DeliverLate,
}

fn ops() -> impl Strategy<Value = Vec<Op>> {
    let index = any::<Index>;
    let user = prop_oneof![
        8 => prop::bool::weighted(0.25).prop_map(|fails| Op::WholeTurn { fails }),
        4 => Just(Op::Send),
        3 => Just(Op::FollowUp(FollowUp::Steer)),
        2 => Just(Op::FollowUp(FollowUp::Queue)),
        1 => Just(Op::ReceiveFromChat),
        1 => index().prop_map(Op::SendQueued),
        1 => index().prop_map(Op::EditQueued),
        1 => index().prop_map(Op::RemoveQueued),
        2 => Just(Op::Interrupt),
        5 => (0..IDS.len()).prop_map(Op::Switch),
        2 => index().prop_map(Op::RewindTo),
        1 => Just(Op::Restart),
        1 => Just(Op::EndIdleSession),
        1 => Just(Op::Unwatch),
    ];
    let agent = prop_oneof![
        5 => Just(Op::AgentReads),
        3 => Just(Op::AgentReplies),
        2 => Just(Op::AgentStartsTool),
        2 => index().prop_map(Op::AgentFinishesTool),
        3 => Just(Op::AgentTakesSteer),
        6 => Just(Op::AgentEndsTurn),
        1 => Just(Op::AgentFails),
        1 => Just(Op::AgentRefuses),
        1 => Just(Op::AgentCrashes),
        1 => Just(Op::AgentStartsTurn),
        1 => Just(Op::AgentTogglesBackground),
        2 => any::<bool>().prop_map(|works| Op::WorktreeDone { works }),
    ];
    let delivery = prop_oneof![
        6 => Just(Op::Deliver(usize::MAX)),
        2 => (1..4usize).prop_map(Op::Deliver),
        1 => Just(Op::DeliverLate),
        1 => Just(Op::Watch),
    ];
    prop::collection::vec(prop_oneof![3 => user, 4 => agent, 3 => delivery], 1..80)
}

fn whole_turns() -> impl Strategy<Value = Vec<Op>> {
    let op = prop_oneof![
        6 => prop::bool::weighted(0.3).prop_map(|fails| Op::WholeTurn { fails }),
        5 => (0..IDS.len()).prop_map(Op::Switch),
        3 => any::<Index>().prop_map(Op::RewindTo),
        1 => Just(Op::Restart),
        1 => Just(Op::EndIdleSession),
    ];
    prop::collection::vec(op, 1..30)
}

type Texts = BTreeSet<String>;

fn texts_in(text: &str) -> Texts {
    let is_ours = |word: &&str| {
        word.strip_prefix(['m', 'r'])
            .is_some_and(|number| number.parse::<u32>().is_ok())
    };
    text.split(|letter: char| !letter.is_ascii_alphanumeric())
        .filter(is_ours)
        .map(str::to_owned)
        .collect()
}

struct Saved {
    cursor: String,
    memory: Texts,
}

#[derive(Default)]
struct World {
    count: usize,
    saved: BTreeMap<String, Vec<Saved>>,
    live: Option<Live>,
    reads: Vec<String>,
}

fn look(world: &Mutex<World>) -> MutexGuard<'_, World> {
    world.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Live {
    native_id: String,
    memory: Texts,
    inbox: Option<Message>,
    steers: VecDeque<(String, String)>,
    is_running: bool,
    was_interrupted: bool,
    has_background: bool,
    tools: Vec<String>,
    events: Sender<HarnessEvent>,
    validator: Validator,
}

impl World {
    fn next(&mut self, prefix: &str) -> String {
        self.count += 1;
        format!("{prefix}{}", self.count)
    }

    fn emit(&mut self, event: HarnessEvent) {
        let live = self.live.as_mut().unwrap();
        live.validator
            .observe(&event)
            .expect("the made-up agent keeps to the contract");
        live.events.try_send(event).unwrap();
    }

    fn remember(&mut self, texts: Texts) {
        let cursor = self.next("cursor-");
        let live = self.live.as_mut().unwrap();
        live.memory.extend(texts);
        let saved = Saved {
            cursor: cursor.clone(),
            memory: live.memory.clone(),
        };
        let native_id = live.native_id.clone();
        self.saved.entry(native_id.clone()).or_default().push(saved);
        self.emit(HarnessEvent::SessionUpdated {
            session: SessionRef {
                native_id,
                resume_cursor: Some(cursor),
            },
        });
    }

    fn running(&self) -> bool {
        self.live.as_ref().is_some_and(|live| live.is_running)
    }

    fn waiting(&self) -> bool {
        let waits = |live: &Live| !live.is_running && live.inbox.is_some();
        self.live.as_ref().is_some_and(waits)
    }

    fn start_turn(&mut self) {
        let live = self.live.as_mut().unwrap();
        live.is_running = true;
        live.was_interrupted = false;
        self.emit(HarnessEvent::TurnStarted);
    }

    fn read(&mut self) {
        let message = self.live.as_mut().unwrap().inbox.take().unwrap();
        self.start_turn();
        self.reads.push(message.text.clone());
        let mut texts = texts_in(&message.text);
        texts.extend(texts_in(message.history.as_deref().unwrap_or_default()));
        self.remember(texts);
    }

    fn reply(&mut self) {
        let text = self.next("r");
        let id = self.next("item-");
        let item = |text: &str| Item {
            id: id.clone(),
            kind: ItemKind::AssistantMessage { text: text.into() },
        };
        self.emit(HarnessEvent::ItemStarted { item: item("") });
        for delta in [text.as_str(), " é", " 潜"] {
            self.emit(HarnessEvent::TextDelta {
                item_id: id.clone(),
                delta: delta.into(),
            });
        }
        let whole = format!("{text} é 潜");
        self.emit(HarnessEvent::ItemCompleted { item: item(&whole) });
        self.remember(texts_in(&text));
    }

    fn start_tool(&mut self) {
        let id = self.next("item-");
        self.emit(HarnessEvent::ItemStarted {
            item: tool(&id, ToolStatus::Running),
        });
        self.live.as_mut().unwrap().tools.push(id);
    }

    fn finish_tool(&mut self, index: usize) {
        let id = self.live.as_mut().unwrap().tools.remove(index);
        self.emit(HarnessEvent::ItemCompleted {
            item: tool(&id, ToolStatus::Succeeded),
        });
    }

    fn take_steer(&mut self) {
        let live = self.live.as_mut().unwrap();
        let Some((id, text)) = live.steers.pop_front() else {
            return;
        };
        self.reads.push(text.clone());
        self.emit(HarnessEvent::SteerTaken { id });
        self.remember(texts_in(&text));
    }

    fn end_turn(&mut self, failed: bool) {
        let was_interrupted = self.live.as_ref().unwrap().was_interrupted;
        let outcome = match (failed, was_interrupted) {
            (true, _) => failure(),
            (false, true) => TurnOutcome::Interrupted,
            (false, false) => TurnOutcome::Completed,
        };
        while outcome == TurnOutcome::Completed && !self.live.as_ref().unwrap().tools.is_empty() {
            self.finish_tool(0);
        }
        self.remember(Texts::new());
        let live = self.live.as_mut().unwrap();
        live.tools.clear();
        live.steers.clear();
        live.is_running = false;
        self.emit(HarnessEvent::TurnEnded { outcome });
    }

    fn refuse(&mut self, outcome: TurnOutcome) {
        self.start_turn();
        self.remember(Texts::new());
        let live = self.live.as_mut().unwrap();
        live.inbox = None;
        live.steers.clear();
        live.is_running = false;
        self.emit(HarnessEvent::TurnEnded { outcome });
    }

    fn toggle_background(&mut self) {
        let live = self.live.as_mut().unwrap();
        live.has_background = !live.has_background;
        let tasks = match live.has_background {
            true => vec![BackgroundTask {
                id: "server".into(),
                label: "Run the server".into(),
                command: None,
                output: None,
            }],
            false => Vec::new(),
        };
        self.emit(HarnessEvent::BackgroundChanged { tasks });
    }
}

fn tool(id: &str, status: ToolStatus) -> Item {
    Item {
        id: id.into(),
        kind: ItemKind::ToolCall {
            name: "Bash".into(),
            input: "ls".into(),
            description: None,
            output: None,
            status,
            changes: Vec::new(),
            images: Vec::new(),
        },
    }
}

fn failure() -> TurnOutcome {
    TurnOutcome::Failed {
        message: "Usage limit reached".into(),
    }
}

struct Agent {
    index: usize,
    world: Arc<Mutex<World>>,
}

impl Harness for Agent {
    fn id(&self) -> HarnessId {
        HarnessId::new(IDS[self.index])
    }

    fn name(&self) -> &str {
        IDS[self.index]
    }

    fn capabilities(&self) -> Capabilities {
        let remembers = self.index != FORGETFUL;
        Capabilities {
            resume: remembers,
            rewind: remembers,
            interrupt: true,
            switch_model: true,
            steer: true,
            background: true,
            ..Capabilities::default()
        }
    }

    fn start(&self, options: SessionOptions) -> Result<SessionHandle> {
        let mut world = look(&self.world);
        let (sender, events) = async_channel::unbounded();
        let fresh = world.next("session-");
        let (native_id, memory) = match options.resume {
            None => (fresh, Texts::new()),
            Some(session) => {
                let saved = &world.saved[&session.native_id];
                let at = match options.rewind {
                    true => saved
                        .iter()
                        .find(|saved| Some(&saved.cursor) == session.resume_cursor.as_ref()),
                    false => saved.last(),
                };
                let memory = at.expect("the place to resume from").memory.clone();
                match options.rewind {
                    true => (fresh, memory),
                    false => (session.native_id, memory),
                }
            }
        };
        world.live = Some(Live {
            native_id,
            memory,
            inbox: None,
            steers: VecDeque::new(),
            is_running: false,
            was_interrupted: false,
            has_background: false,
            tools: Vec::new(),
            events: sender,
            validator: Validator::new(self.capabilities()),
        });
        Ok(SessionHandle {
            session: Box::new(Talk(self.world.clone())),
            events,
        })
    }
}

struct Talk(Arc<Mutex<World>>);

impl Drop for Talk {
    fn drop(&mut self) {
        look(&self.0).live = None;
    }
}

impl Session for Talk {
    fn send(&mut self, message: &Message) -> Result<()> {
        let mut world = look(&self.0);
        let live = world.live.as_mut().ok_or_else(|| anyhow!("it crashed"))?;
        assert!(
            live.inbox.is_none() && !live.is_running,
            "a turn is running"
        );
        live.inbox = Some(message.clone());
        Ok(())
    }

    fn steer(&mut self, id: &str, message: &Message) -> Result<()> {
        let mut world = look(&self.0);
        let live = world.live.as_mut().ok_or_else(|| anyhow!("it crashed"))?;
        if live.is_running || live.inbox.is_some() {
            live.steers.push_back((id.into(), message.text.clone()));
        }
        Ok(())
    }

    fn respond(&mut self, _: &str, _: Response) -> Result<()> {
        Ok(())
    }

    fn interrupt(&mut self) -> Result<()> {
        let mut world = look(&self.0);
        if world.waiting() {
            world.refuse(TurnOutcome::Interrupted);
        } else if let Some(live) = &mut world.live {
            live.was_interrupted = true;
        }
        Ok(())
    }

    fn set_permission_mode(&mut self, _: PermissionMode) -> Result<()> {
        Ok(())
    }

    fn switch_model(&mut self, _: &RunSettings) -> Result<()> {
        Ok(())
    }
}

struct App {
    dir: tempfile::TempDir,
    store: ThreadStore,
    harnesses: HarnessRegistry,
    world: Arc<Mutex<World>>,
    runtime: ThreadRuntime,
    listening: Vec<(u64, Receiver<HarnessEvent>)>,
    kept: Vec<String>,
    taken_back: Texts,
    rewound: Texts,
    may_be_unknown: Texts,
    may_be_read_again: Texts,
    is_paused: bool,
    makes_worktree: bool,
    updated: Vec<usize>,
    publisher: Option<Publisher>,
    mirrors: Vec<ChatState>,
}

impl App {
    fn new(wants_worktree: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = ThreadStore::open(dir.path()).unwrap();
        let world = Arc::new(Mutex::new(World::default()));
        let mut harnesses = HarnessRegistry::default();
        for index in 0..IDS.len() {
            harnesses.register(Arc::new(Agent {
                index,
                world: world.clone(),
            }));
        }
        let mut meta = ThreadMeta::new(
            ThreadId::generate(),
            DEFAULT_TITLE,
            HarnessId::new(IDS[0]),
            dir.path().join("work"),
        );
        meta.wants_worktree = wants_worktree;
        let runtime = open(meta, &store, &harnesses);
        Self {
            dir,
            store,
            harnesses,
            world,
            runtime,
            listening: Vec::new(),
            kept: Vec::new(),
            taken_back: Texts::new(),
            rewound: Texts::new(),
            may_be_unknown: Texts::new(),
            may_be_read_again: Texts::new(),
            is_paused: false,
            makes_worktree: false,
            updated: Vec::new(),
            publisher: None,
            mirrors: Vec::new(),
        }
    }

    fn in_turn(&self) -> bool {
        self.runtime.transcript().is_turn_active()
    }

    fn message(&mut self) -> Message {
        Message::from(look(&self.world).next("m").as_str())
    }

    fn sent(&mut self, sent: Sent) {
        assert!(sent.update.save_error.is_none());
        self.updated.extend(sent.update.change.updated);
        self.makes_worktree |= sent.worktree.is_some();
        self.listen(sent.events);
    }

    fn listen(&mut self, events: Option<SessionEvents>) {
        self.listening
            .extend(events.map(|events| (events.generation, events.receiver)));
    }

    fn run_all(&mut self, ops: &[Op]) {
        for op in ops {
            self.run(op);
            self.check();
        }
    }

    fn run(&mut self, op: &Op) {
        let sends = matches!(op, Op::Send | Op::ReceiveFromChat | Op::SendQueued(_));
        if sends && !self.in_turn() {
            self.deliver(usize::MAX);
        }
        match op {
            Op::WholeTurn { fails } => {
                let end = match fails {
                    true => Op::AgentFails,
                    false => Op::AgentEndsTurn,
                };
                let all = Op::Deliver(usize::MAX);
                for step in [Op::Send, Op::AgentReads, Op::AgentReplies, end, all] {
                    self.run(&step);
                    self.check();
                }
            }
            Op::Send if !self.in_turn() => {
                let message = self.message();
                let text = message.text.clone();
                if let Ok(sent) = self.runtime.send(message) {
                    self.kept.push(text);
                    self.is_paused = false;
                    self.sent(sent);
                }
            }
            Op::FollowUp(how) if self.in_turn() => {
                let message = self.message();
                self.kept.push(message.text.clone());
                self.runtime.follow_up(message, *how).unwrap();
                self.is_paused = false;
            }
            Op::ReceiveFromChat => {
                let mut message = self.message();
                message.origin = Some(Origin::Chat {
                    chat: ChatRef {
                        id: ThreadId::generate(),
                        title: "Another chat".into(),
                    },
                });
                let text = message.text.clone();
                let starts = !self.in_turn() && !self.runtime.is_queue_paused();
                if let Ok(sent) = self.runtime.receive(message) {
                    self.kept.push(text);
                    self.is_paused &= !starts;
                    self.sent(sent);
                }
            }
            Op::SendQueued(index) => self.send_queued(index),
            Op::EditQueued(index) => {
                if let Some((id, text)) = self.queued(index)
                    && let Ok((_, message)) = self.runtime.edit_queued(&id)
                {
                    assert_eq!(message.text, text);
                    self.take_back(&text);
                }
            }
            Op::RemoveQueued(index) => {
                if let Some((id, text)) = self.queued(index)
                    && self.runtime.remove_queued(&id).is_ok()
                {
                    self.take_back(&text);
                }
            }
            Op::Interrupt => {
                let refuses = look(&self.world).waiting();
                self.may_not_know_last_turn(refuses);
                self.runtime.interrupt().unwrap();
                self.is_paused |= self.in_turn();
            }
            Op::Switch(harness) => {
                let settings = RunSettings {
                    model: Some(format!("{}-model", IDS[*harness])),
                    ..RunSettings::default()
                };
                let _ = self
                    .runtime
                    .switch(&HarnessId::new(IDS[*harness]), settings);
            }
            Op::RewindTo(index) => self.rewind_to(index),
            Op::Restart => self.restart(),
            Op::EndIdleSession => {
                if self.runtime.is_at_rest() {
                    self.runtime.end_session();
                }
            }
            Op::WorktreeDone { works } => self.worktree_done(*works),
            Op::Watch => self.watch(),
            Op::Unwatch => self.unwatch(),
            Op::Deliver(most) => self.deliver(*most),
            Op::DeliverLate => self.deliver_late(),
            _ => self.agent(op),
        }
    }

    fn agent(&mut self, op: &Op) {
        let (waiting, running, tools) = {
            let world = look(&self.world);
            let tools = world.live.as_ref().map_or(0, |live| live.tools.len());
            (world.waiting(), world.running(), tools)
        };
        match op {
            Op::AgentReads if waiting => {
                look(&self.world).read();
                self.check_memory();
            }
            Op::AgentRefuses if waiting => {
                self.may_not_know_last_turn(true);
                look(&self.world).refuse(failure());
            }
            Op::AgentReplies if running => look(&self.world).reply(),
            Op::AgentStartsTool if running => look(&self.world).start_tool(),
            Op::AgentFinishesTool(index) if tools > 0 => {
                look(&self.world).finish_tool(index.index(tools));
            }
            Op::AgentTakesSteer if running => look(&self.world).take_steer(),
            Op::AgentEndsTurn if running => look(&self.world).end_turn(false),
            Op::AgentFails if running => look(&self.world).end_turn(true),
            Op::AgentCrashes => {
                self.may_not_know_last_turn(waiting);
                look(&self.world).live = None;
                self.forgetful_forgets();
            }
            Op::AgentStartsTurn if !running && !waiting && !self.in_turn() => {
                let mut world = look(&self.world);
                let is_heard = |live: &Live| live.events.is_empty();
                if world.live.as_ref().is_some_and(is_heard) {
                    world.start_turn();
                    world.remember(Texts::new());
                }
            }
            Op::AgentTogglesBackground => {
                let mut world = look(&self.world);
                if world.live.is_some() {
                    world.toggle_background();
                }
            }
            _ => {}
        }
    }

    fn queued(&self, index: &Index) -> Option<(String, String)> {
        let queue = self.runtime.queue();
        let entry = (!queue.is_empty()).then(|| index.get(queue))?;
        Some((entry.id.clone(), entry.text.clone()))
    }

    fn send_queued(&mut self, index: &Index) {
        let Some((id, _)) = self.queued(index) else {
            return;
        };
        let steers = self.runtime.can_steer();
        if let Ok(sent) = self.runtime.send_queued(&id) {
            self.is_paused &= steers;
            self.sent(sent);
        }
    }

    fn take_back(&mut self, text: &str) {
        self.kept.retain(|kept| kept != text);
        self.taken_back.insert(text.to_owned());
    }

    fn rewind_to(&mut self, index: &Index) {
        let items = self.runtime.transcript().items();
        let can = |item: &&Item| self.runtime.can_rewind_to(&item.id);
        let targets: Vec<String> = items
            .iter()
            .filter(can)
            .map(|item| item.id.clone())
            .collect();
        if targets.is_empty() || self.in_turn() {
            return;
        }
        let before = said(items);
        self.runtime.rewind_to(index.get(&targets)).unwrap();
        let after = said(self.runtime.transcript().items());
        for text in before.into_iter().filter(|text| !after.contains(text)) {
            self.kept.retain(|kept| *kept != text);
            self.rewound.insert(text);
        }
    }

    fn worktree_done(&mut self, works: bool) {
        if !std::mem::take(&mut self.makes_worktree) {
            return;
        }
        let path = self.dir.path().join("tree");
        let made = works.then(|| {
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join(".git"), "").unwrap();
            Created {
                worktree: Worktree {
                    path: path.clone(),
                    source: "/work/app".into(),
                    branch: "polar/tree".into(),
                    base: "abc".into(),
                    from: None,
                    left_at: None,
                    merged: None,
                    request: None,
                },
                working_dir: path,
                problems: Vec::new(),
                goes_with_chat: true,
            }
        });
        let prepared = self
            .runtime
            .worktree_made(made.ok_or_else(|| anyhow!("The disk is full.")));
        assert!(prepared.update.save_error.is_none());
        self.listen(prepared.events);
        if let Some(message) = prepared.returned {
            self.take_back(&message.text);
            self.is_paused = true;
        }
    }

    fn restart(&mut self) {
        let undelivered: Vec<HarnessEvent> = self
            .listening
            .iter()
            .flat_map(|(_, events)| std::iter::from_fn(|| events.try_recv().ok()))
            .collect();
        for event in undelivered {
            if let HarnessEvent::SteerTaken { id } = event
                && let Some(entry) = self.runtime.queue().iter().find(|entry| entry.id == id)
            {
                self.may_be_read_again.insert(entry.text.clone());
            }
        }
        self.may_not_know_last_turn(self.in_turn());
        self.listening.clear();
        self.makes_worktree = false;
        look(&self.world).live = None;
        self.forgetful_forgets();
        if self.store.log_len(&self.runtime.meta().id) > 0 {
            let meta = self.store.load_meta(&self.runtime.meta().id).unwrap();
            self.runtime = open(meta, &self.store, &self.harnesses);
            let was_watched = self.publisher.is_some();
            self.unwatch();
            if was_watched {
                self.watch();
            }
            self.is_paused = !self.runtime.queue().is_empty();
        }
    }

    fn may_not_know_last_turn(&mut self, applies: bool) {
        if !applies {
            return;
        }
        let items = self.runtime.transcript().items();
        let starts =
            |item: &Item| matches!(item.kind, ItemKind::UserMessage { steered: false, .. });
        let start = items.iter().rposition(starts).unwrap_or(0);
        self.may_be_unknown.extend(said(&items[start..]));
    }

    fn forgetful_forgets(&mut self) {
        if self.runtime.meta().harness.as_str() == IDS[FORGETFUL] {
            let items = self.runtime.transcript().items();
            self.may_be_unknown.extend(said(items));
        }
    }

    fn deliver(&mut self, most: usize) {
        for _ in 0..most {
            let Some((generation, events)) = self.listening.last().cloned() else {
                return;
            };
            match events.try_recv() {
                Ok(event) => self.hear(generation, Some(event)),
                Err(TryRecvError::Closed) => {
                    self.listening.pop();
                    self.hear(generation, None);
                }
                Err(TryRecvError::Empty) => return,
            }
        }
    }

    fn hear(&mut self, generation: u64, event: Option<HarnessEvent>) {
        let was_in_turn = self.in_turn();
        let ends = matches!(event, None | Some(HarnessEvent::TurnEnded { .. }));
        let fails = matches!(
            event,
            None | Some(HarnessEvent::TurnEnded {
                outcome: TurnOutcome::Failed { .. }
            })
        );
        let update = match event {
            Some(event) => self.runtime.handle_event(generation, event),
            None => {
                self.forgetful_forgets();
                self.runtime.session_closed(generation)
            }
        };
        assert!(update.save_error.is_none(), "{:?}", update.save_error);
        self.updated.extend(update.change.updated);
        let has_ended = ends && was_in_turn && !self.in_turn();
        self.is_paused |= has_ended && (fails || update.problem.is_some());
        if let Some(sent) = self.runtime.send_next() {
            assert!(!self.is_paused, "a paused queue sent a message");
            match sent {
                Ok(sent) => self.sent(sent),
                Err(_) => self.is_paused = true,
            }
        }
        self.follow();
    }

    fn watch(&mut self) {
        let state = self.runtime.state();
        self.publisher.get_or_insert_with(|| Publisher::new(state));
        let mirror = ChatState::from_snapshot(
            across(&Snapshot::of(state)),
            self.harnesses.clone(),
            PathBuf::from("/images"),
        );
        self.mirrors.push(mirror);
    }

    fn unwatch(&mut self) {
        self.publisher = None;
        self.mirrors.clear();
    }

    fn follow(&mut self) {
        let updated = std::mem::take(&mut self.updated);
        let state = self.runtime.state();
        let publisher = self.publisher.as_mut();
        let patch = publisher.and_then(|publisher| publisher.patch(state, &updated));
        let whole = Snapshot::of(state);
        for mirror in &mut self.mirrors {
            if let Some(patch) = &patch {
                mirror.patch(across(patch)).unwrap();
            }
            let shown = Snapshot::of(mirror);
            assert_eq!(shown.items, whole.items, "a mirror shows other items");
            assert_eq!(shown.standing, whole.standing, "a mirror stands elsewhere");
            assert_eq!(
                offers(mirror),
                offers(state),
                "a mirror offers other things"
            );
        }
    }

    fn deliver_late(&mut self) {
        let current = self.listening.pop();
        for (generation, events) in std::mem::take(&mut self.listening) {
            while let Ok(event) = events.try_recv() {
                let before = self.fingerprint();
                self.runtime.handle_event(generation, event);
                assert_eq!(
                    before,
                    self.fingerprint(),
                    "an old session changed the chat"
                );
            }
            let before = self.fingerprint();
            self.runtime.session_closed(generation);
            assert_eq!(
                before,
                self.fingerprint(),
                "an old session changed the chat"
            );
        }
        self.listening.extend(current);
    }

    fn fingerprint(&self) -> (serde_json::Value, Vec<Item>, bool, bool, bool) {
        (
            serde_json::to_value(self.runtime.meta()).unwrap(),
            self.runtime.transcript().items().to_vec(),
            self.in_turn(),
            self.runtime.is_queue_paused(),
            self.runtime.background().is_idle(),
        )
    }

    fn check(&mut self) {
        self.follow();
        self.check_messages();
        self.check_reads();
        self.check_disk();
        let waits = !self.runtime.queue().is_empty();
        assert_eq!(self.runtime.is_queue_paused(), self.is_paused && waits);
        assert!(
            self.in_turn() || self.is_paused || !waits,
            "messages wait for nothing"
        );
    }

    fn check_messages(&self) {
        let sent = self.runtime.transcript().items().iter();
        let sent = sent.filter_map(|item| match &item.kind {
            ItemKind::UserMessage { text, .. } => Some(text.clone()),
            _ => None,
        });
        let queued = self.runtime.queue().iter().map(|entry| entry.text.clone());
        let mut found: Vec<String> = sent.chain(queued).collect();
        found.sort();
        let mut kept = self.kept.clone();
        kept.sort();
        assert_eq!(found, kept, "every message is in one place");
    }

    fn check_reads(&self) {
        let world = look(&self.world);
        let mut seen = Texts::new();
        let is_known = |text: &&String| !self.may_be_read_again.contains(*text);
        for text in world.reads.iter().filter(is_known) {
            assert!(!self.taken_back.contains(text), "{text} was taken back");
            assert!(seen.insert(text.clone()), "{text} was read twice");
        }
    }

    fn check_memory(&self) {
        let world = look(&self.world);
        let memory = &world.live.as_ref().unwrap().memory;
        let known: Texts = memory.union(&self.may_be_unknown).cloned().collect();
        let said: Texts = said(self.runtime.transcript().items())
            .into_iter()
            .collect();
        let missing: Vec<&String> = said.difference(&known).collect();
        assert!(missing.is_empty(), "the agent was not told {missing:?}");
        let undone: Vec<&String> = memory.intersection(&self.rewound).collect();
        assert!(undone.is_empty(), "the agent still knows {undone:?}");
    }

    fn check_disk(&self) {
        let meta = self.runtime.meta();
        if self.store.log_len(&meta.id) == 0 {
            return;
        }
        let saved = self.store.load_meta(&meta.id).unwrap();
        let without_times = |meta: &ThreadMeta| {
            let mut meta = meta.clone();
            meta.status_changed_at = None;
            serde_json::to_value(meta).unwrap()
        };
        assert_eq!(
            without_times(&saved),
            without_times(meta),
            "what is saved is what is shown"
        );
        let transcript = self.runtime.transcript();
        let mut settled: Vec<Item> = transcript
            .items()
            .iter()
            .filter(|item| !transcript.is_open(&item.id))
            .cloned()
            .collect();
        let mut loaded = self.store.load_items(&meta.id).unwrap();
        settled.sort_by(|a, b| a.id.cmp(&b.id));
        loaded.sort_by(|a, b| a.id.cmp(&b.id));
        assert_eq!(loaded, settled);
    }
}

fn across<T: serde::Serialize + serde::de::DeserializeOwned>(value: &T) -> T {
    serde_json::from_str(&serde_json::to_string(value).unwrap()).unwrap()
}

fn offers(state: &ChatState) -> impl PartialEq + std::fmt::Debug {
    let items = state.transcript().items().iter();
    let can_rewind = |item: &&Item| state.can_rewind_to(&item.id);
    let targets: Vec<String> = items
        .filter(can_rewind)
        .map(|item| item.id.clone())
        .collect();
    (
        (state.activity(), state.is_busy(), state.is_queue_paused()),
        (state.can_steer(), state.can_interrupt(), state.hands_over()),
        (state.chosen(), state.is_switch_waiting(), state.preparing()),
        (state.ended(), state.turn_for().is_zero(), targets),
    )
}

fn said(items: &[Item]) -> Vec<String> {
    let said = items.iter().filter_map(|item| match &item.kind {
        ItemKind::UserMessage { text, .. } | ItemKind::AssistantMessage { text } => Some(text),
        _ => None,
    });
    said.flat_map(|text| texts_in(text)).collect()
}

fn open(meta: ThreadMeta, store: &ThreadStore, harnesses: &HarnessRegistry) -> ThreadRuntime {
    let harness = harnesses.get(&meta.harness);
    let mut runtime = ThreadRuntime::open(meta, store.clone(), harness).unwrap();
    runtime.offer_harnesses(harnesses.clone());
    runtime
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn no_order_of_events_loses_or_repeats_a_message(
        wants_worktree in prop::bool::weighted(0.2),
        ops in ops(),
    ) {
        let mut app = App::new(wants_worktree);
        app.watch();
        app.run_all(&ops);
    }

    #[test]
    fn a_harness_knows_the_chat_after_any_switches_and_rewinds(ops in whole_turns()) {
        App::new(false).run_all(&ops);
    }
}
