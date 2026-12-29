use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use async_channel::Sender;
use polar_core::delegation::due_reports;
use polar_core::{
    Capabilities, FollowUp, Harness, HarnessEvent, HarnessId, HarnessRegistry, ItemKind, Message,
    PermissionMode, Response, Session, SessionHandle, SessionOptions, SessionRef, ThreadId,
    ThreadMeta, ThreadStore, TurnOutcome,
};
use polar_engine::{Action, AppTools, Engine, EngineOptions, Input};
use polar_forge::FakeForge;
use polar_mcp::{BridgeArgs, Call, Request, bridge_args};
use proptest::prelude::*;
use serde_json::json;

#[derive(Default)]
struct World {
    live: HashMap<String, Live>,
    tokens: HashMap<String, String>,
    outstanding: usize,
    count: usize,
}

struct Live {
    events: Sender<HarnessEvent>,
    stopped: bool,
}

struct Manual {
    world: Arc<Mutex<World>>,
    cursor: bool,
}

struct Talk {
    chat: String,
    world: Arc<Mutex<World>>,
}

fn emit(world: &mut World, chat: &str, event: HarnessEvent) {
    world.live[chat].events.try_send(event).unwrap();
    world.outstanding += 1;
}

impl Harness for Manual {
    fn id(&self) -> HarnessId {
        HarnessId::new("manual")
    }
    fn name(&self) -> &str {
        "Manual"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            resume: true,
            rewind: self.cursor,
            interrupt: true,
            steer: true,
            app_tools: true,
            ..Capabilities::default()
        }
    }
    fn start(&self, options: SessionOptions) -> Result<SessionHandle> {
        let mut args = vec![String::new()];
        args.extend(options.tools.unwrap().args);
        let BridgeArgs { chat, token, .. } = bridge_args(&args).unwrap();
        let (events, receiver) = async_channel::unbounded();
        let mut world = self.world.lock().unwrap();
        world.tokens.insert(chat.clone(), token);
        world.live.insert(
            chat.clone(),
            Live {
                events,
                stopped: false,
            },
        );
        Ok(SessionHandle {
            session: Box::new(Talk {
                chat,
                world: self.world.clone(),
            }),
            events: receiver,
        })
    }
}

impl Drop for Talk {
    fn drop(&mut self) {
        let mut world = self.world.lock().unwrap();
        world.live.remove(&self.chat);
        world.outstanding += 1;
    }
}

impl Session for Talk {
    fn send(&mut self, _: &Message) -> Result<()> {
        let mut world = self.world.lock().unwrap();
        world.live.get_mut(&self.chat).unwrap().stopped = false;
        emit(&mut world, &self.chat, HarnessEvent::TurnStarted);
        Ok(())
    }
    fn steer(&mut self, id: &str, _: &Message) -> Result<()> {
        let event = HarnessEvent::SteerTaken { id: id.into() };
        emit(&mut self.world.lock().unwrap(), &self.chat, event);
        Ok(())
    }
    fn respond(&mut self, _: &str, _: Response) -> Result<()> {
        Ok(())
    }
    fn interrupt(&mut self) -> Result<()> {
        let mut world = self.world.lock().unwrap();
        world.live.get_mut(&self.chat).unwrap().stopped = true;
        Ok(())
    }
    fn set_permission_mode(&mut self, _: PermissionMode) -> Result<()> {
        Ok(())
    }
}

struct Rig {
    engine: Engine,
    inputs: Receiver<Input>,
    world: Arc<Mutex<World>>,
    cursor: bool,
    chats: Vec<ThreadId>,
    dir: tempfile::TempDir,
}

impl Rig {
    fn new(cursor: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let world = Arc::<Mutex<World>>::default();
        let mut harnesses = HarnessRegistry::default();
        harnesses.register(Arc::new(Manual {
            world: world.clone(),
            cursor,
        }));
        let (sender, inputs) = mpsc::channel();
        let tools = AppTools::start_at(dir.path().join("t.sock"), "/bin/false".into()).unwrap();
        let engine = Engine::new(EngineOptions {
            store: ThreadStore::open(dir.path()).unwrap(),
            harnesses,
            tools: Some(tools.0),
            forge: Arc::new(FakeForge::default()),
            post: Arc::new(move |input| {
                sender.send(input).ok();
            }),
        })
        .unwrap();
        Self {
            engine,
            inputs,
            world,
            cursor,
            chats: Vec::new(),
            dir,
        }
    }

    fn take(&mut self, input: Input) {
        self.engine.take(input);
        while self.world.lock().unwrap().outstanding > 0 {
            let input = self.inputs.recv_timeout(Duration::from_secs(5)).unwrap();
            self.world.lock().unwrap().outstanding -= 1;
            self.engine.take(input);
        }
    }

    fn start(&mut self, parent: Option<usize>) -> usize {
        let mut meta = ThreadMeta::new(
            ThreadId::generate(),
            format!("chat {}", self.chats.len()),
            HarnessId::new("manual"),
            self.dir.path().join("work"),
        );
        if let Some(parent) = parent {
            meta.parent = Some(self.chats[parent].clone());
            meta.set_reports_to(&self.chats[parent]);
        }
        self.chats.push(meta.id.clone());
        self.take(Box::new(|engine| {
            engine.start(meta, Message::from("go")).unwrap();
        }));
        self.chats.len() - 1
    }

    fn end(&mut self, chat: usize) {
        let id = self.chats[chat].to_string();
        {
            let mut world = self.world.lock().unwrap();
            let outcome = match world.live[&id].stopped {
                true => TurnOutcome::Interrupted,
                false => TurnOutcome::Completed,
            };
            if self.cursor {
                world.count += 1;
                let session = SessionRef {
                    native_id: id.clone(),
                    resume_cursor: Some(world.count.to_string()),
                };
                emit(&mut world, &id, HarnessEvent::SessionUpdated { session });
            }
            emit(&mut world, &id, HarnessEvent::TurnEnded { outcome });
        }
        self.take(Box::new(|_| {}));
    }

    fn user_stops(&mut self, chat: usize) {
        let id = self.chats[chat].clone();
        self.take(Box::new(move |engine| engine.stop(&id)));
    }

    fn act(&mut self, chat: usize, action: Action) {
        let id = self.chats[chat].clone();
        self.take(Box::new(move |engine| {
            engine.act(&id, action).ok();
        }));
    }

    fn rewind(&mut self, chat: usize) {
        let items = self.engine.watch(&self.chats[chat]).unwrap().snapshot.items;
        let first = items
            .iter()
            .find(|item| matches!(item.kind, ItemKind::UserMessage { .. }));
        if let Some(item) = first {
            self.act(chat, Action::RewindTo(item.id.clone()));
        }
    }

    fn delete(&mut self, chat: usize) {
        let id = self.chats.remove(chat);
        self.take(Box::new(move |engine| engine.delete(&id, false).unwrap()));
    }

    fn tool(&mut self, caller: usize, tool: &str, arguments: serde_json::Value) {
        let chat = self.chats[caller].to_string();
        let token = self.world.lock().unwrap().tokens[&chat].clone();
        let (call, answer) = Call::new(Request {
            chat,
            token,
            tool: tool.into(),
            arguments,
        });
        self.take(Box::new(|engine| engine.answer_tool_call(call)));
        assert!(!answer.is_empty());
    }

    fn agent_stops(&mut self, caller: usize, chat: usize) {
        let chat = self.chats[chat].to_string();
        self.tool(caller, "chat_stop", json!({ "chat": chat }));
    }

    fn agent_sends(&mut self, caller: usize, chat: usize) {
        let chat = self.chats[chat].to_string();
        self.tool(
            caller,
            "chat_send",
            json!({ "chat": chat, "message": "and?" }),
        );
    }

    fn is_busy(&self, chat: usize) -> bool {
        let id = &self.chats[chat];
        self.engine
            .listed()
            .any(|(meta, glance)| meta.id == *id && glance.busy)
    }

    fn undelivered(&self) -> Vec<(String, Vec<String>)> {
        let listed: Vec<_> = self.engine.listed().collect();
        let metas: Vec<ThreadMeta> = listed.iter().map(|(meta, _)| (*meta).clone()).collect();
        let busy = |id: &ThreadId| listed.iter().any(|(meta, now)| meta.id == *id && now.busy);
        metas
            .iter()
            .filter(|meta| !busy(&meta.id))
            .map(|meta| {
                let due = due_reports(&meta.id, &metas, busy);
                let from = due.iter().map(|from| from.title.clone()).collect();
                (meta.title.clone(), from)
            })
            .filter(|(_, due): &(_, Vec<String>)| !due.is_empty())
            .collect()
    }

    fn check(&self) {
        assert_eq!(self.undelivered(), [], "ready reports that nobody delivers");
    }
}

#[test]
fn stopping_a_waiting_subagent_lets_its_report_go() {
    for cursor in [false, true] {
        let mut rig = Rig::new(cursor);
        let parent = rig.start(None);
        let middle = rig.start(Some(parent));
        let lowest = rig.start(Some(middle));
        rig.end(middle);
        rig.end(parent);
        rig.check();
        rig.user_stops(middle);
        rig.end(lowest);
        assert!(!rig.is_busy(middle) && !rig.is_busy(lowest));
        assert!(
            rig.is_busy(parent),
            "cursor {cursor}: the parent never got the report"
        );
    }
}

#[test]
fn rewinding_a_waiting_subagent_lets_its_report_go() {
    let mut rig = Rig::new(true);
    let parent = rig.start(None);
    let middle = rig.start(Some(parent));
    let lowest = rig.start(Some(middle));
    rig.end(middle);
    rig.end(parent);
    rig.rewind(middle);
    rig.end(lowest);
    rig.check();
}

#[test]
fn an_agent_that_stops_the_last_one_it_waited_for_gets_the_other_reports() {
    for cursor in [false, true] {
        let mut rig = Rig::new(cursor);
        let parent = rig.start(None);
        let done = rig.start(Some(parent));
        let slow = rig.start(Some(parent));
        rig.end(done);
        rig.agent_stops(parent, slow);
        rig.end(slow);
        rig.end(parent);
        rig.check();
    }
}

#[derive(Debug, Clone, Copy)]
enum Op {
    Start,
    End,
    UserSends,
    UserStops,
    Rewind,
    AgentStops,
    AgentSends,
    Delete,
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]
    #[test]
    fn no_report_is_left_lying(
        cursor in any::<bool>(),
        ops in prop::collection::vec((prop_oneof![
            3 => Just(Op::Start), 5 => Just(Op::End), 2 => Just(Op::UserSends), 1 => Just(Op::UserStops),
            1 => Just(Op::Rewind), 1 => Just(Op::AgentStops), 1 => Just(Op::AgentSends), 1 => Just(Op::Delete),
        ], 0..4usize, 0..4usize), 1..30),
    ) {
        let mut rig = Rig::new(cursor);
        rig.start(None);
        for (op, a, b) in ops {
            let (a, b) = (a % rig.chats.len(), b % rig.chats.len());
            let busy = rig.is_busy(a);
            match op {
                Op::Start if busy && rig.chats.len() < 4 => { rig.start(Some(a)); }
                Op::End if busy => rig.end(a),
                Op::UserSends if !busy => rig.act(a, Action::Submit {
                    message: Message::from("more"), how: FollowUp::Queue }),
                Op::UserStops => rig.user_stops(a),
                Op::Rewind if !busy => rig.rewind(a),
                Op::AgentStops if busy && a != b => rig.agent_stops(a, b),
                Op::AgentSends if busy && a != b => rig.agent_sends(a, b),
                Op::Delete if a > 0 => rig.delete(a),
                _ => {}
            }
            rig.check();
        }
    }
}
