use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::BufReader;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use polar_core::delegation::Outline;
use polar_core::pulls::{Attempt, Opening, Words};
use polar_core::{
    Fate, FileLink, HarnessId, HarnessRegistry, Load, MessageSearch, PullReport, Query, Source,
    ThreadId, ThreadStore, Transcript, Version, carry, changes, files, moving, paths, worktree,
};
use polar_engine::pulls::{self, Told, Which};
use polar_engine::{AppTools, Engine, EngineOptions, Input, Notice, Office, office};
use polar_forge::Forge;
use polar_mcp::{AppTool, Call, ToolOutput};
use serde::Serialize;
use serde_json::{Value, json};

use crate::harnesses::HarnessInfo;
use crate::wire::{
    ActReply, Ask, BUILD, Bytes, Greeting, HostStatus, Listed, Naming, PROTOCOL, ToApp, ToHost,
    Welcome, read_frame, write_frame,
};

const SILENCE_MEANS_GONE: Duration = Duration::from_secs(45);
pub const CLIENT_IS_FORGOTTEN_AFTER: Duration = Duration::from_secs(24 * 60 * 60);
const MODELS_ARE_FRESH_FOR: Duration = Duration::from_secs(10 * 60);
const LAST_WORDS_TAKE: Duration = Duration::from_secs(1);
const LOOK_AT_PULL_REQUESTS_EVERY: Duration = Duration::from_secs(5);
const NOT_INSTALLED: &str = "this harness is not installed";
const NOBODY_TO_SHOW: &str = "The app that shows this chat is not connected to this machine right now, so nothing can be shown.";

type Discover = Box<dyn Fn() -> HarnessRegistry + Send>;

pub type ReadLoad = Arc<dyn Fn() -> Result<Load> + Send + Sync>;

pub struct HostOptions {
    pub store: ThreadStore,
    pub discover: Discover,
    pub tools: Option<(AppTools, async_channel::Receiver<Call>)>,
    pub forge: Arc<dyn Forge>,
    pub home: PathBuf,
    pub load: ReadLoad,
    pub client_is_forgotten_after: Duration,
}

#[derive(Clone)]
pub struct Host {
    events: Sender<Event>,
}

enum Event {
    Input(Input),
    Call(Call),
    Arrived { connection: u64, out: Out },
    Frame { connection: u64, frame: ToHost },
    Left(u64),
    Done(Done),
    Updated { harness: HarnessId, done: Done },
    TimeToLook,
}

struct Done {
    client: String,
    id: u64,
    result: Answer,
}

type Answer = Result<Value, String>;

struct Out {
    frames: Sender<Arc<ToApp>>,
    stream: UnixStream,
    writing: thread::JoinHandle<()>,
}

struct Connection {
    out: Out,
    client: Option<String>,
    watching: HashSet<ThreadId>,
}

fn new_run() -> String {
    uuid::Uuid::new_v4().to_string()
}

struct Client {
    run: String,
    connection: Option<u64>,
    settled: u64,
    answers: BTreeMap<u64, Option<Answer>>,
    left: Option<Instant>,
}

struct Desk {
    engine: Engine,
    discover: Discover,
    load: ReadLoad,
    store: ThreadStore,
    home: PathBuf,
    run: String,
    client_is_forgotten_after: Duration,
    events: Sender<Event>,
    connections: BTreeMap<u64, Connection>,
    clients: HashMap<String, Client>,
    panel_calls: HashMap<u64, (u64, Call)>,
    last_panel_call: u64,
    messages: Arc<Mutex<MessageSearch>>,
    models_asked: Option<Instant>,
    tidied: HashSet<PathBuf>,
    updating: HashSet<HarnessId>,
}

fn answer(value: impl Serialize) -> Answer {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

fn answered<T: Serialize>(result: Result<T>) -> Answer {
    result
        .map_err(|error| format!("{error:#}"))
        .and_then(answer)
}

impl Host {
    pub fn start(options: HostOptions) -> Result<(Self, thread::JoinHandle<()>)> {
        let (events, inbox) = mpsc::channel();
        let post = {
            let events = events.clone();
            Arc::new(move |input: Input| {
                events.send(Event::Input(input)).ok();
            })
        };
        let (tools, calls) = options.tools.unzip();
        if let Some(calls) = calls {
            let events = events.clone();
            thread::spawn(move || {
                while let Ok(call) = calls.recv_blocking() {
                    if events.send(Event::Call(call)).is_err() {
                        return;
                    }
                }
            });
        }
        let engine = Engine::new(EngineOptions {
            store: options.store.clone(),
            harnesses: (options.discover)(),
            tools,
            forge: options.forge,
            post,
        })?;
        let clock = events.clone();
        thread::spawn(move || {
            while clock.send(Event::TimeToLook).is_ok() {
                thread::sleep(LOOK_AT_PULL_REQUESTS_EVERY);
            }
        });
        let desk = Desk {
            engine,
            discover: options.discover,
            load: options.load,
            messages: Arc::new(Mutex::new(MessageSearch::new(options.store.clone()))),
            store: options.store,
            home: options.home,
            run: new_run(),
            client_is_forgotten_after: options.client_is_forgotten_after,
            events: events.clone(),
            connections: BTreeMap::new(),
            clients: HashMap::new(),
            panel_calls: HashMap::new(),
            last_panel_call: 0,
            models_asked: None,
            tidied: HashSet::new(),
            updating: HashSet::new(),
        };
        let running = thread::Builder::new()
            .name("host".into())
            .spawn(move || desk.run(&inbox))?;
        Ok((Self { events }, running))
    }

    pub fn serve(&self, stream: UnixStream) -> Result<()> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let connection = NEXT.fetch_add(1, Ordering::Relaxed);
        stream.set_read_timeout(Some(SILENCE_MEANS_GONE))?;
        let mut writer = stream.try_clone()?;
        let mut reader = BufReader::new(stream.try_clone()?);
        let (frames, waiting) = mpsc::channel::<Arc<ToApp>>();
        let writing = thread::spawn(move || {
            for frame in waiting {
                if write_frame(&mut writer, &*frame).is_err() {
                    break;
                }
            }
            writer.shutdown(Shutdown::Both).ok();
        });
        let events = self.events.clone();
        events
            .send(Event::Arrived {
                connection,
                out: Out {
                    frames,
                    stream,
                    writing,
                },
            })
            .ok()
            .context("the host has stopped")?;
        thread::spawn(move || {
            while let Ok(Some(frame)) = read_frame::<ToHost>(&mut reader) {
                if events.send(Event::Frame { connection, frame }).is_err() {
                    return;
                }
            }
            events.send(Event::Left(connection)).ok();
        });
        Ok(())
    }
}

impl Desk {
    fn run(mut self, inbox: &Receiver<Event>) {
        while let Ok(event) = inbox.recv() {
            match event {
                Event::Input(input) => self.take(input),
                Event::Call(call) => self.take(Box::new(|engine| engine.answer_tool_call(call))),
                Event::Arrived { connection, out } => {
                    self.connections.insert(
                        connection,
                        Connection {
                            out,
                            client: None,
                            watching: HashSet::new(),
                        },
                    );
                }
                Event::Frame {
                    connection,
                    frame: ToHost::Retire { only_if_idle },
                } => {
                    let retires = !only_if_idle || self.is_idle();
                    self.send(connection, ToApp::Retiring(retires));
                    if retires {
                        return self.retire();
                    }
                }
                Event::Frame { connection, frame } => self.frame(connection, frame),
                Event::Left(connection) => self.left(connection),
                Event::Done(done) => self.done(done),
                Event::Updated { harness, done } => self.updated(&harness, done),
                Event::TimeToLook => {
                    let which = match self.has_an_app() {
                        true => Which::All,
                        false => Which::Followed,
                    };
                    self.take(Box::new(move |engine| engine.look_at_pull_requests(which)));
                }
            }
        }
    }

    fn has_an_app(&self) -> bool {
        let mut connections = self.connections.values();
        connections.any(|connection| connection.client.is_some())
    }

    fn is_idle(&self) -> bool {
        self.engine.is_idle() && self.updating.is_empty()
    }

    fn retire(self) {
        let writing: Vec<_> = self
            .connections
            .into_values()
            .map(|connection| connection.out.writing)
            .collect();
        let until = Instant::now() + LAST_WORDS_TAKE;
        while Instant::now() < until && !writing.iter().all(thread::JoinHandle::is_finished) {
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn take(&mut self, input: Input) {
        let notices = self.engine.take(input);
        for notice in notices {
            self.tell(notice);
        }
    }

    fn tell(&mut self, notice: Notice) {
        match notice {
            Notice::Chat { id, revision, news } => {
                let frame = Arc::new(ToApp::Chat {
                    chat: id.clone(),
                    revision,
                    news,
                });
                for connection in self.connections.values() {
                    if connection.watching.contains(&id) {
                        connection.out.frames.send(frame.clone()).ok();
                    }
                }
            }
            Notice::Listed { meta, glance } => {
                self.tell_all(ToApp::Listed(Listed { meta, glance }));
            }
            Notice::Gone(id) => {
                for connection in self.connections.values_mut() {
                    connection.watching.remove(&id);
                }
                self.tell_all(ToApp::Gone(id));
            }
            Notice::Models(harness, models) => self.tell_all(ToApp::Models { harness, models }),
            Notice::Problem(problem) => self.tell_all(ToApp::Problem(problem)),
            Notice::Panel { chat, call } => self.show_in_panel(chat, call),
        }
    }

    fn tell_all(&self, frame: ToApp) {
        let frame = Arc::new(frame);
        for connection in self.connections.values() {
            if connection.client.is_some() {
                connection.out.frames.send(frame.clone()).ok();
            }
        }
    }

    fn send(&self, connection: u64, frame: ToApp) {
        if let Some(connection) = self.connections.get(&connection) {
            connection.out.frames.send(Arc::new(frame)).ok();
        }
    }

    fn frame(&mut self, connection: u64, frame: ToHost) {
        match frame {
            ToHost::Hello(greeting) => self.greet(connection, greeting),
            ToHost::Status => {
                let status = HostStatus {
                    protocol: PROTOCOL,
                    build: BUILD.to_owned(),
                    is_idle: self.is_idle(),
                };
                self.send(connection, ToApp::Status(status));
            }
            ToHost::Ping => self.send(connection, ToApp::Pong),
            ToHost::Watch(chat) => self.watch(connection, chat),
            ToHost::Unwatch(chat) => {
                if let Some(connection) = self.connections.get_mut(&connection) {
                    connection.watching.remove(&chat);
                }
                self.stop_watching_unless_watched(&chat);
            }
            ToHost::PanelAnswer { call, output } => {
                if let Some((_, call)) = self.panel_calls.remove(&call) {
                    call.answer(output);
                }
            }
            ToHost::Ask { id, settled, ask } => self.asked(connection, id, settled, ask),
            ToHost::Retire { .. } => {}
        }
    }

    fn greet(&mut self, connection: u64, greeting: Greeting) {
        if greeting.protocol != PROTOCOL {
            let newer = match greeting.protocol > PROTOCOL {
                true => "app",
                false => "host",
            };
            return self.send(
                connection,
                ToApp::Refused(format!(
                    "The {newer} is newer than the other side, and they cannot talk to each other."
                )),
            );
        }
        self.engine.offer_harnesses((self.discover)());
        self.name_with(greeting.naming);
        let folder = paths::expand(&greeting.folder, &self.home);
        if self.tidied.insert(folder.clone()) {
            let base = folder.clone();
            thread::spawn(move || worktree::finish_removals(&base));
        }
        if let Some(client) = self.clients.get_mut(&greeting.client) {
            client.left = None;
        }
        self.forget_old_clients();
        let client = self
            .clients
            .entry(greeting.client.clone())
            .or_insert_with(|| Client {
                run: self.run.clone(),
                connection: None,
                settled: 0,
                answers: BTreeMap::new(),
                left: None,
            });
        let run = client.run.clone();
        if let Some(earlier) = client.connection.replace(connection) {
            self.left(earlier);
        }
        if let Some(connection) = self.connections.get_mut(&connection) {
            connection.client = Some(greeting.client);
        }
        let welcome = Welcome {
            protocol: PROTOCOL,
            build: BUILD.to_owned(),
            run,
            home: self.home.clone(),
            folder,
            harnesses: Office::harnesses(&self.engine)
                .iter()
                .map(|harness| HarnessInfo::of(&**harness))
                .collect(),
            models: Office::models(&self.engine)
                .iter()
                .map(|(harness, models)| (harness.clone(), models.clone()))
                .collect(),
            chats: self
                .engine
                .listed()
                .map(|(meta, glance)| Listed {
                    meta: Box::new(meta.clone()),
                    glance,
                })
                .collect(),
        };
        self.send(connection, ToApp::Welcome(Box::new(welcome)));
        let is_fresh = |asked: Instant| asked.elapsed() < MODELS_ARE_FRESH_FOR;
        if !self.models_asked.is_some_and(is_fresh) {
            self.models_asked = Some(Instant::now());
            self.engine.list_models();
        }
    }

    fn name_with(&mut self, naming: Naming) {
        self.engine.name_chats_with(naming.harness, naming.model);
    }

    fn forget_old_clients(&mut self) {
        let known = self.clients.len();
        let most = self.client_is_forgotten_after;
        self.clients
            .retain(|_, client| client.left.is_none_or(|left| left.elapsed() < most));
        if self.clients.len() < known {
            self.run = new_run();
        }
    }

    fn left(&mut self, id: u64) {
        let Some(connection) = self.connections.remove(&id) else {
            return;
        };
        connection.out.stream.shutdown(Shutdown::Both).ok();
        if let Some(client) = connection
            .client
            .and_then(|client| self.clients.get_mut(&client))
            .filter(|client| client.connection == Some(id))
        {
            client.connection = None;
            client.left = Some(Instant::now());
        }
        for chat in &connection.watching {
            self.stop_watching_unless_watched(chat);
        }
        let asked: Vec<u64> = self
            .panel_calls
            .iter()
            .filter(|(_, (asked, _))| *asked == id)
            .map(|(call, _)| *call)
            .collect();
        for call in asked {
            if let Some((_, call)) = self.panel_calls.remove(&call) {
                call.answer(ToolOutput::error(NOBODY_TO_SHOW));
            }
        }
    }

    fn stop_watching_unless_watched(&mut self, chat: &ThreadId) {
        let is_watched = self
            .connections
            .values()
            .any(|connection| connection.watching.contains(chat));
        if !is_watched {
            self.engine.unwatch(chat);
        }
    }

    fn watch(&mut self, connection: u64, chat: ThreadId) {
        let frame = match self.engine.watch(&chat) {
            Ok(watched) => {
                if let Some(connection) = self.connections.get_mut(&connection) {
                    connection.watching.insert(chat.clone());
                }
                ToApp::Watched {
                    chat,
                    watched: Box::new(watched),
                }
            }
            Err(error) => ToApp::NotWatched {
                chat,
                problem: format!("{error:#}"),
            },
        };
        self.send(connection, frame);
    }

    fn show_in_panel(&mut self, chat: ThreadId, call: Call) {
        let shows_it = |connection: &&u64| self.connections[*connection].watching.contains(&chat);
        let greeted: Vec<&u64> = self
            .connections
            .iter()
            .filter(|(_, connection)| connection.client.is_some())
            .map(|(id, _)| id)
            .collect();
        let chosen = greeted
            .iter()
            .copied()
            .rfind(shows_it)
            .or(greeted.last().copied());
        let Some(connection) = chosen.copied() else {
            return call.answer(ToolOutput::error(NOBODY_TO_SHOW));
        };
        let arguments = match self.located(&chat, &call) {
            Ok(arguments) => arguments,
            Err(problem) => return call.answer(ToolOutput::error(problem)),
        };
        self.last_panel_call += 1;
        let frame = ToApp::Panel {
            call: self.last_panel_call,
            chat,
            tool: call.request.tool.clone(),
            arguments,
        };
        self.panel_calls
            .insert(self.last_panel_call, (connection, call));
        self.send(connection, frame);
    }

    fn located(&self, chat: &ThreadId, call: &Call) -> Result<Value, String> {
        let request = &call.request;
        let Ok(AppTool::OpenFile { path, line }) =
            AppTool::parse(&request.tool, &request.arguments)
        else {
            return Ok(request.arguments.clone());
        };
        let folder = self
            .engine
            .meta(chat)
            .map(|meta| meta.working_dir.clone())
            .unwrap_or_default();
        let link = FileLink::new(path.as_ref(), &folder);
        files::read(&link.path)
            .map_err(|problem| format!("{} could not be opened. {problem}", link.path.display()))?;
        Ok(json!({ "path": link.path, "line": line }))
    }

    fn asked(&mut self, connection: u64, id: u64, settled: u64, ask: Ask) {
        let Some(name) = self
            .connections
            .get(&connection)
            .and_then(|connection| connection.client.clone())
        else {
            return;
        };
        let Some(client) = self.clients.get_mut(&name) else {
            return;
        };
        client.settled = client.settled.max(settled);
        client.answers = client.answers.split_off(&client.settled);
        if id < client.settled {
            return;
        }
        match client.answers.get(&id) {
            Some(Some(result)) => {
                let result = result.clone();
                return self.send(connection, ToApp::Reply { id, result });
            }
            Some(None) => return,
            None => client.answers.insert(id, None),
        };
        if let Some(result) = self.carry_out(ask, &name, id) {
            self.done(Done {
                client: name,
                id,
                result,
            });
        }
    }

    fn done(&mut self, done: Done) {
        let Done { client, id, result } = done;
        let Some(client) = self.clients.get_mut(&client) else {
            return;
        };
        if id < client.settled {
            return;
        }
        client.answers.insert(id, Some(result.clone()));
        if let Some(connection) = client.connection {
            self.send(connection, ToApp::Reply { id, result });
        }
    }

    fn apply<T>(&mut self, run: impl FnOnce(&mut Engine) -> T + Send + 'static) -> Option<T>
    where
        T: Send + 'static,
    {
        let (sender, result) = mpsc::channel();
        self.take(Box::new(move |engine| {
            sender.send(run(engine)).ok();
        }));
        result.recv().ok()
    }

    fn carry_out(&mut self, ask: Ask, client: &str, id: u64) -> Option<Answer> {
        match ask {
            Ask::Start { meta, message } => self
                .apply(move |engine| engine.start(*meta, message))
                .map(answered),
            Ask::Act { chat, action } => self
                .apply(move |engine| engine.act(&chat, action))
                .map(|done| answered(done.map(|(acted, problem)| ActReply { acted, problem }))),
            Ask::Stop(chat) => self.apply(move |engine| engine.stop(&chat)).map(answer),
            Ask::Delete {
                chat,
                with_worktree,
            } => self
                .apply(move |engine| engine.delete(&chat, with_worktree))
                .map(answered),
            Ask::TakeReturned(chat) => Some(answer(self.engine.take_returned(&chat))),
            Ask::NameWith(naming) => {
                self.name_with(naming);
                Some(answer(()))
            }
            Ask::AfterAMerge(choice) => {
                self.engine.after_a_merge(choice);
                Some(answer(()))
            }
            Ask::Outline(chat) => {
                match self.engine.outline(&chat) {
                    Some(outline) => Some(answer(Some(outline))),
                    None => {
                        let store = self.store.clone();
                        self.in_background(client, id, move || {
                            let items = store.load_items(&chat).ok();
                            answer(items.map(|items| {
                                Outline::of(Transcript::from_items(items).last_turn())
                            }))
                        })
                    }
                }
            }
            Ask::Fate(chat) => {
                let worktree = self
                    .engine
                    .meta(&chat)
                    .and_then(|meta| meta.worktree.clone());
                self.in_background(client, id, move || {
                    answer(worktree.map(|worktree| -> Fate { worktree.fate() }))
                })
            }
            Ask::Search(text) => {
                let messages = self.messages.clone();
                let chats: Vec<ThreadId> = self
                    .engine
                    .listed()
                    .map(|(meta, _)| meta.id.clone())
                    .collect();
                self.in_background(client, id, move || {
                    let mut messages = messages.lock().unwrap_or_else(PoisonError::into_inner);
                    let found = Query::parse(&text).map(|query| messages.find(&chats, &query));
                    answer(found.unwrap_or_default().into_iter().collect::<Vec<_>>())
                })
            }
            Ask::Models(harness) => {
                let harness = Office::harnesses(&self.engine).get(&harness);
                self.in_background(client, id, move || {
                    let harness = harness.context(NOT_INSTALLED);
                    answered(harness.and_then(|harness| harness.models()))
                })
            }
            Ask::Usage(harness) => {
                let harness = Office::harnesses(&self.engine).get(&harness);
                self.in_background(client, id, move || {
                    let harness = harness.context(NOT_INSTALLED);
                    answered(harness.and_then(|harness| harness.usage()))
                })
            }
            Ask::Installed(harness) => {
                let harness = Office::harnesses(&self.engine).get(&harness);
                self.in_background(client, id, move || {
                    let harness = harness.context(NOT_INSTALLED);
                    answered(harness.and_then(|harness| harness.installed()))
                })
            }
            Ask::Update { harness, wanted } => self.update(harness, wanted, client, id),
            Ask::Pull { chat, refresh } => {
                let told = self.later(client, id, |report: PullReport| answer(report));
                self.take(Box::new(move |engine| {
                    pulls::look(engine, &chat, refresh, Some(told));
                }));
                None
            }
            Ask::PullStep { chat, step } => {
                let told = self.later(client, id, |done: Result<(), String>| done.and_then(answer));
                self.take(Box::new(move |engine| {
                    pulls::ask_the_agent(engine, &chat, step, told);
                }));
                None
            }
            Ask::PullChange { chat, change } => {
                let told = self.later(client, id, |done: Result<PullReport, String>| {
                    done.and_then(answer)
                });
                self.take(Box::new(move |engine| {
                    pulls::change_request(engine, &chat, change, told);
                }));
                None
            }
            Ask::PullLog { chat, job } => {
                let told = self.later(client, id, |log: Result<String, String>| {
                    log.and_then(answer)
                });
                self.take(Box::new(move |engine| {
                    pulls::read_log(engine, &chat, job, told)
                }));
                None
            }
            Ask::PullOpening { chat, base } => {
                let told = self.later(client, id, |found: Result<Option<Opening>, String>| {
                    found.and_then(answer)
                });
                self.take(Box::new(move |engine| {
                    pulls::prepare(engine, &chat, base, told);
                }));
                None
            }
            Ask::PullDraft { chat, base } => {
                let told = self.later(client, id, |words: Result<Words, String>| {
                    words.and_then(answer)
                });
                self.take(Box::new(move |engine| {
                    pulls::draft(engine, &chat, base, told)
                }));
                None
            }
            Ask::PullOpen { chat, new } => {
                let told = self.later(client, id, |done: Result<Attempt, String>| {
                    done.and_then(answer)
                });
                self.take(Box::new(move |engine| {
                    pulls::open_request(engine, &chat, new, told);
                }));
                None
            }
            Ask::PullStart {
                folder,
                repository,
                number,
            } => {
                let forge = Office::pulls(&mut self.engine).forge();
                self.in_background(client, id, move || {
                    let found = pulls::find_start(&*forge, &folder, &repository, number);
                    found.and_then(answer)
                })
            }
            Ask::PullPush(chat) => {
                let told = self.later(client, id, |done: Result<Attempt, String>| {
                    done.and_then(answer)
                });
                self.take(Box::new(move |engine| pulls::push(engine, &chat, told)));
                None
            }
            Ask::PullStage(chat) => self
                .apply(move |engine| pulls::stage(engine, &chat))
                .map(answer),
            Ask::PullFollow { chat, how } => self
                .apply(move |engine| pulls::follow(engine, &chat, how))
                .map(|done| done.and_then(answer)),
            Ask::PullStop(chat) => self
                .apply(move |engine| pulls::stop(engine, &chat))
                .map(answer),
            Ask::PullTell { chat, message } => {
                let told = self.later(client, id, |done: Result<(), String>| done.and_then(answer));
                self.take(Box::new(move |engine| {
                    pulls::tell(engine, &chat, message, told);
                }));
                None
            }
            Ask::Keep { chat, files } => {
                let store = self.store.clone();
                self.in_background(client, id, move || {
                    let files: Vec<_> = files
                        .into_iter()
                        .map(|file| (file.path, file.bytes))
                        .collect();
                    answered(store.keep_files(&chat, &files))
                })
            }
            Ask::Image { chat, file } => {
                let store = self.store.clone();
                self.in_background(client, id, move || {
                    let path = store.image_path(&chat, &file);
                    answered(
                        path.context("this is not the name of an image")
                            .and_then(|path| Ok(Bytes(std::fs::read(path)?))),
                    )
                })
            }
            Ask::Folders(inside) => {
                self.in_background(client, id, move || answer(paths::visible_folders(&inside)))
            }
            Ask::Source(folder) => {
                self.in_background(client, id, move || answer(Source::of(&folder).ok()))
            }
            Ask::Read(path) => self.in_background(client, id, move || answer(files::read(&path))),
            Ask::List(folder) => {
                self.in_background(client, id, move || answer(files::list(&folder)))
            }
            Ask::Changes(wanted) => {
                self.in_background(client, id, move || answered(changes::look(&wanted)))
            }
            Ask::Stamp(path) => self.in_background(client, id, move || answer(files::stamp(&path))),
            Ask::Tail {
                path,
                most_bytes,
                most_lines,
            } => self.in_background(client, id, move || {
                answer(files::tail(&path, most_bytes, most_lines))
            }),
            Ask::Locate { links, folders } => self.in_background(client, id, move || {
                let located: Vec<_> = links
                    .iter()
                    .map(|link| FileLink::from_url(link, &folders))
                    .collect();
                answer(located)
            }),
            Ask::FindRepo {
                base,
                name,
                identity,
            } => self.in_background(client, id, move || {
                answer(carry::find(&base, &name, &identity))
            }),
            Ask::MakeRoom {
                base,
                name,
                identity,
                chat,
            } => self.in_background(client, id, move || {
                answered(carry::make_room(&base, &name, &identity, &chat))
            }),
            Ask::Unpack { base, delivery } => self.in_background(client, id, move || {
                answered(carry::unpack(&base, &delivery))
            }),
            Ask::Load => {
                let read = self.load.clone();
                self.in_background(client, id, move || answered(read()))
            }
            Ask::HistoryOf(chat) => match office::ready_to_move(&self.engine, &chat) {
                Err(error) => Some(Err(format!("{error:#}"))),
                Ok(meta) => {
                    self.in_background(client, id, move || answered(moving::history_of(&meta)))
                }
            },
            Ask::RepoWith {
                history,
                base,
                likely,
            } => self.in_background(client, id, move || {
                answered(moving::repo_with(&history, &base, &likely))
            }),
            Ask::CommitsIn(folder) => {
                self.in_background(client, id, move || answered(moving::commits_in(&folder)))
            }
            Ask::Pack { chat, known } => match office::ready_to_move(&self.engine, &chat) {
                Err(error) => Some(Err(format!("{error:#}"))),
                Ok(meta) => {
                    let store = self.store.clone();
                    self.in_background(client, id, move || {
                        answered(moving::pack(&store, meta, known.as_deref()))
                    })
                }
            },
            Ask::KeepImage { chat, file, bytes } => {
                let store = self.store.clone();
                self.in_background(client, id, move || {
                    answered(store.keep_image(&chat, &file, &bytes.0))
                })
            }
            Ask::Land { luggage, arrival } => {
                let (store, events) = (self.store.clone(), self.events.clone());
                self.in_background(client, id, move || {
                    let landed = moving::land(&store, *luggage, arrival);
                    if let Ok(landed) = &landed {
                        let meta = (*landed.meta).clone();
                        let adopt: Input = Box::new(move |engine| engine.adopt(meta));
                        events.send(Event::Input(adopt)).ok();
                    }
                    answered(landed)
                })
            }
            Ask::LetGo { chat, last_item } => self
                .apply(move |engine| engine.let_go(&chat, &last_item))
                .map(|gone| answer(gone.map_err(|error| format!("{error:#}")))),
        }
    }

    fn update(
        &mut self,
        id_of_harness: HarnessId,
        wanted: Version,
        client: &str,
        id: u64,
    ) -> Option<Answer> {
        let Some(harness) = Office::harnesses(&self.engine).get(&id_of_harness) else {
            return Some(Err(NOT_INSTALLED.to_owned()));
        };
        if !self.updating.insert(id_of_harness.clone()) {
            let name = harness.name();
            return Some(Err(format!("{name} is already being updated there.")));
        }
        let events = self.events.clone();
        let client = client.to_owned();
        thread::spawn(move || {
            let result = answered(harness.update(wanted));
            let updated = Event::Updated {
                harness: id_of_harness,
                done: Done { client, id, result },
            };
            events.send(updated).ok();
        });
        None
    }

    fn updated(&mut self, harness: &HarnessId, done: Done) {
        self.updating.remove(harness);
        if done.result.is_ok() {
            let harness = harness.clone();
            self.take(Box::new(move |engine| engine.harness_updated(&harness)));
        }
        self.done(done);
    }

    fn later<T: 'static>(
        &self,
        client: &str,
        id: u64,
        result: impl FnOnce(T) -> Answer + Send + 'static,
    ) -> Told<T> {
        let events = self.events.clone();
        let client = client.to_owned();
        Box::new(move |told| {
            let result = result(told);
            events.send(Event::Done(Done { client, id, result })).ok();
        })
    }

    fn in_background(
        &self,
        client: &str,
        id: u64,
        work: impl FnOnce() -> Answer + Send + 'static,
    ) -> Option<Answer> {
        let events = self.events.clone();
        let client = client.to_owned();
        thread::spawn(move || {
            let result = work();
            events.send(Event::Done(Done { client, id, result })).ok();
        });
        None
    }
}
