use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use polar_core::message::encoded;
use polar_core::{
    Choice, Effort, FileChange, HarnessEvent, Image, Item, ItemKind, Message, Model,
    PermissionMode, Request, RequestKind, Response, RunSettings, SessionOptions, SessionRef,
    ToolKind, ToolStatus, TurnOutcome,
};
use polar_json_rpc::{Incoming, Output, Protocol, Wire, error_text};
use serde_json::{Value, json};

pub const PERMISSION_MODES: [PermissionMode; 1] = [PermissionMode::FullAccess];

const COMMAND: &str = "Command";
const READ: &str = "Read";
const EDIT: &str = "Edit";
const WRITE: &str = "Write";
const SEARCH: &str = "Search";
const FIND: &str = "Find";
const LIST: &str = "List";

const YES: &str = "Yes";
const NO: &str = "No";

const LEVELS: [(&str, Effort); 5] = [
    ("low", Effort::Low),
    ("medium", Effort::Medium),
    ("high", Effort::High),
    ("xhigh", Effort::ExtraHigh),
    ("max", Effort::Max),
];

pub fn tool_kind(tool_name: &str) -> ToolKind {
    match tool_name {
        COMMAND => ToolKind::Command,
        READ => ToolKind::Read,
        EDIT | WRITE => ToolKind::Edit,
        SEARCH | FIND | LIST => ToolKind::Search,
        _ => ToolKind::Other,
    }
}

pub fn parse(line: &str) -> Option<Incoming> {
    let mut message: Value = serde_json::from_str(line).ok()?;
    let kind = message["type"].as_str()?.to_owned();
    Some(match kind.as_str() {
        "response" => Incoming::Answer {
            id: message["id"].take(),
            result: match message["success"] == true {
                true => Ok(message["data"].take()),
                false => Err(json!({ "message": message["error"].take() })),
            },
        },
        "extension_ui_request" => Incoming::Request {
            id: message["id"].take(),
            method: text(&message["method"]).to_owned(),
            params: message,
        },
        _ => Incoming::Notification {
            method: kind,
            params: message,
        },
    })
}

pub fn command(id: Value, kind: &str, mut fields: Value) -> Value {
    fields["id"] = id;
    fields["type"] = json!(kind);
    fields
}

pub fn set_model_params(model: &str) -> Value {
    let (provider, id) = model.split_once('/').unwrap_or(("", model));
    json!({ "provider": provider, "modelId": id })
}

fn level(effort: Effort) -> &'static str {
    let found = LEVELS.iter().find(|(_, known)| *known == effort);
    found.map_or("medium", |(name, _)| name)
}

fn efforts(model: &Value) -> Vec<Effort> {
    if model["reasoning"] != true {
        return Vec::new();
    }
    let is_offered = |name: &str| match model["thinkingLevelMap"].get(name) {
        Some(mapped) => !mapped.is_null(),
        None => !matches!(name, "xhigh" | "max"),
    };
    LEVELS
        .iter()
        .filter(|(name, _)| is_offered(name))
        .map(|(_, effort)| *effort)
        .collect()
}

fn model_id(model: &Value) -> Option<String> {
    let (provider, id) = (model["provider"].as_str()?, model["id"].as_str()?);
    Some(format!("{provider}/{id}"))
}

fn provider_name(id: &str) -> &str {
    match id {
        "openrouter" => "OpenRouter",
        "anthropic" => "Anthropic",
        "openai" => "OpenAI",
        "openai-codex" => "OpenAI Codex",
        "github-copilot" => "GitHub Copilot",
        "google" => "Google",
        id => id,
    }
}

pub fn models(found: &Value, state: &Value) -> Vec<Model> {
    let in_use = model_id(&state["model"]);
    let level_in_use = LEVELS
        .iter()
        .find(|(name, _)| state["thinkingLevel"] == *name)
        .map(|(_, effort)| *effort);
    list(found)
        .filter_map(|model| {
            let id = model_id(model)?;
            let efforts = efforts(model);
            let name = model["name"].as_str().or(model["id"].as_str())?;
            Some(Model {
                name: format!("{}/{name}", provider_name(text(&model["provider"]))),
                description: String::new(),
                is_default: in_use.as_deref() == Some(id.as_str()),
                default_effort: level_in_use.filter(|effort| efforts.contains(effort)),
                efforts,
                toggles: Vec::new(),
                id,
            })
        })
        .collect()
}

fn prompt(message: &Message) -> Value {
    let files = message
        .files()
        .map(|path| format!("Attached: {}", path.display()));
    let paths: Vec<String> = message.image_notes().into_iter().chain(files).collect();
    let paths = paths.join("\n");
    let parts = [
        message.history.as_deref().unwrap_or_default(),
        message.text.trim_end(),
        &paths,
    ];
    let parts: Vec<&str> = parts.into_iter().filter(|part| !part.is_empty()).collect();
    let mut fields = json!({ "message": parts.join("\n\n") });
    let images: Vec<Value> = message
        .images()
        .map(|image| {
            json!({
                "type": "image",
                "data": encoded(&image.bytes),
                "mimeType": image.media_type,
            })
        })
        .collect();
    if !images.is_empty() {
        fields["images"] = json!(images);
    }
    fields
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Call {
    State,
    Setting,
    Prompt,
    Steer(String),
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Place {
    Block(u64),
    Tool(String),
}

#[derive(Debug)]
struct Open {
    place: Place,
    item: Item,
    args: Value,
}

pub struct Pi {
    working_dir: PathBuf,
    settings: RunSettings,
    applied: Option<RunSettings>,
    unsent_settings: VecDeque<(&'static str, Value)>,
    queued: Option<Value>,
    calls: u64,
    waiting: HashMap<u64, Call>,
    turn_active: bool,
    is_running: bool,
    interrupt_requested: bool,
    prompt_unread: bool,
    queue_cleared: bool,
    failure: Option<String>,
    messages: u64,
    message_key: String,
    open: Vec<Open>,
    unsent_steers: Vec<(String, Value)>,
    steers: VecDeque<String>,
    asked: HashSet<String>,
    confirms: HashSet<String>,
}

impl Pi {
    pub fn new(options: SessionOptions) -> Self {
        Self {
            working_dir: options.working_dir,
            settings: RunSettings {
                model: options.model,
                effort: options.effort,
                toggles: Vec::new(),
            },
            applied: None,
            unsent_settings: VecDeque::new(),
            queued: None,
            calls: 0,
            waiting: HashMap::new(),
            turn_active: false,
            is_running: false,
            interrupt_requested: false,
            prompt_unread: false,
            queue_cleared: false,
            failure: None,
            messages: 0,
            message_key: String::new(),
            open: Vec::new(),
            unsent_steers: Vec::new(),
            steers: VecDeque::new(),
            asked: HashSet::new(),
            confirms: HashSet::new(),
        }
    }

    pub fn is_turn_active(&self) -> bool {
        self.turn_active
    }

    fn call(&mut self, call: Call, kind: &str, fields: Value) -> Value {
        self.calls += 1;
        self.waiting.insert(self.calls, call);
        command(self.calls.into(), kind, fields)
    }

    pub fn send(&mut self, message: &Message) -> Output {
        self.interrupt_requested = false;
        self.queued = Some(prompt(message));
        self.unsent_settings = self.changed_settings();
        let mut output = Output::events(self.start_turn_if_needed());
        output.extend(self.go_on());
        output
    }

    fn changed_settings(&self) -> VecDeque<(&'static str, Value)> {
        let applied = self.applied.clone().unwrap_or_default();
        let model = self.settings.model.as_ref();
        let model = model.filter(|model| applied.model.as_ref() != Some(*model));
        let effort = self.settings.effort;
        let effort = effort.filter(|effort| model.is_some() || applied.effort != Some(*effort));
        let model = model.map(|model| ("set_model", set_model_params(model)));
        let effort = effort.map(|effort| ("set_thinking_level", json!({ "level": level(effort) })));
        model.into_iter().chain(effort).collect()
    }

    fn go_on(&mut self) -> Output {
        if let Some((kind, fields)) = self.unsent_settings.pop_front() {
            return Output::message(self.call(Call::Setting, kind, fields));
        }
        let Some(prompt) = self.queued.take() else {
            return Output::default();
        };
        self.applied = Some(self.settings.clone());
        self.prompt_unread = true;
        Output::message(self.call(Call::Prompt, "prompt", prompt))
    }

    pub fn switch_model(&mut self, settings: &RunSettings) -> Output {
        self.settings = RunSettings {
            toggles: Vec::new(),
            ..settings.clone()
        };
        Output::default()
    }

    pub fn steer(&mut self, id: &str, message: &Message) -> Result<Output> {
        if !self.turn_active || self.interrupt_requested {
            bail!("Pi has no turn that can take a message.");
        }
        self.unsent_steers.push((id.to_owned(), prompt(message)));
        Ok(self.send_steers())
    }

    fn send_steers(&mut self) -> Output {
        let mut output = Output::default();
        if !self.is_running {
            return output;
        }
        for (id, fields) in std::mem::take(&mut self.unsent_steers) {
            self.steers.push_back(id.clone());
            let message = self.call(Call::Steer(id), "steer", fields);
            output.messages.push(message);
        }
        output
    }

    pub fn interrupt(&mut self) -> Output {
        if !self.turn_active || self.interrupt_requested {
            return Output::default();
        }
        self.interrupt_requested = true;
        if self.queued.is_some() {
            self.applied = None;
            return self.end_turn();
        }
        self.abort()
    }

    fn abort(&mut self) -> Output {
        let mut asked: Vec<String> = self.asked.drain().collect();
        asked.sort();
        let events = asked.iter().map(|id| resolved(id)).collect();
        let mut messages: Vec<Value> = asked.iter().map(|id| cancelled(id)).collect();
        self.confirms.clear();
        self.queue_cleared = true;
        messages.push(self.call(Call::Other, "clear_queue", json!({})));
        messages.push(self.call(Call::Other, "abort", json!({})));
        Output { events, messages }
    }

    pub fn respond(&mut self, request_id: &str, answer: &Response) -> Result<Output> {
        let Response::Answer(answer) = answer else {
            bail!("Pi asked a question, not for permission.");
        };
        if !self.asked.remove(request_id) {
            bail!("That question is no longer waiting for an answer.");
        }
        let answer = answer.first().map(String::as_str).unwrap_or_default();
        let reply = match self.confirms.remove(request_id) {
            true => json!({ "confirmed": answer == YES }),
            false => json!({ "value": answer }),
        };
        Ok(Output {
            events: vec![resolved(request_id)],
            messages: vec![command(request_id.into(), "extension_ui_response", reply)],
        })
    }

    fn start_turn_if_needed(&mut self) -> Vec<HarnessEvent> {
        if self.turn_active {
            return Vec::new();
        }
        self.turn_active = true;
        self.failure = None;
        vec![HarnessEvent::TurnStarted]
    }

    fn end_turn(&mut self) -> Output {
        let outcome = match (self.interrupt_requested, self.failure.take()) {
            (true, _) => TurnOutcome::Interrupted,
            (false, Some(message)) => TurnOutcome::Failed { message },
            (false, None) => TurnOutcome::Completed,
        };
        let mut output = Output::default();
        let queue_cleared = std::mem::take(&mut self.queue_cleared);
        if !self.steers.is_empty() && !queue_cleared {
            let clear = self.call(Call::Other, "clear_queue", json!({}));
            output.messages.push(clear);
        }
        if outcome == TurnOutcome::Completed {
            output
                .events
                .extend(self.asked.iter().map(|id| resolved(id)));
            output.events.extend(self.close_all());
        }
        self.open.clear();
        self.asked.clear();
        self.confirms.clear();
        self.steers.clear();
        self.unsent_steers.clear();
        self.unsent_settings.clear();
        self.queued = None;
        self.turn_active = false;
        self.is_running = false;
        self.interrupt_requested = false;
        self.prompt_unread = false;
        self.waiting
            .retain(|_, call| !matches!(call, Call::Setting | Call::Prompt));
        output.events.push(HarnessEvent::TurnEnded { outcome });
        output
    }

    fn close_all(&mut self) -> Vec<HarnessEvent> {
        std::mem::take(&mut self.open)
            .into_iter()
            .map(|Open { mut item, .. }| {
                if let ItemKind::ToolCall { status, .. } = &mut item.kind {
                    *status = ToolStatus::Cancelled;
                }
                HarnessEvent::ItemCompleted { item }
            })
            .collect()
    }

    fn answered(&mut self, id: &Value, result: Result<Value, Value>) -> Output {
        let Some(call) = id.as_u64().and_then(|id| self.waiting.remove(&id)) else {
            return Output::default();
        };
        match (call, result) {
            (Call::State, Ok(state)) => match state["sessionId"].as_str() {
                Some(id) => Output::events(vec![HarnessEvent::SessionUpdated {
                    session: SessionRef {
                        native_id: id.to_owned(),
                        resume_cursor: None,
                    },
                }]),
                None => Output::default(),
            },
            (Call::Setting, Ok(_)) if self.turn_active => self.go_on(),
            (Call::Setting, Err(error)) if self.queued.is_some() => {
                self.applied = None;
                self.fail_turn(error_text(&error))
            }
            (Call::Prompt, Ok(answer)) => {
                match answer["disposition"] == "handled" && self.turn_active && !self.is_running {
                    true => self.end_turn(),
                    false => Output::default(),
                }
            }
            (Call::Prompt, Err(error)) => self.fail_turn(error_text(&error)),
            (Call::Steer(id), Ok(answer)) if answer["disposition"] == "handled" => {
                self.take_steer(&id)
            }
            (Call::Steer(id), Err(_)) => {
                self.steers.retain(|steer| *steer != id);
                Output::default()
            }
            _ => Output::default(),
        }
    }

    fn fail_turn(&mut self, message: String) -> Output {
        if !self.turn_active {
            return Output::default();
        }
        self.failure = Some(message);
        self.end_turn()
    }

    fn take_steer(&mut self, id: &str) -> Output {
        let Some(position) = self.steers.iter().position(|steer| steer == id) else {
            return Output::default();
        };
        self.steers.remove(position);
        Output::events(vec![HarnessEvent::SteerTaken { id: id.to_owned() }])
    }

    fn notified(&mut self, kind: &str, params: &Value) -> Output {
        if kind == "agent_start" {
            return self.run_started();
        }
        if !self.turn_active {
            return Output::default();
        }
        match kind {
            "agent_settled" => {
                self.interrupt_requested |= params["aborted"] == true;
                self.end_turn()
            }
            "message_start" => self.message_started(&params["message"]),
            "message_update" => Output::events(self.updated(&params["assistantMessageEvent"])),
            "message_end" if params["message"]["role"] == "assistant" => {
                self.failure = failure_message(&params["message"]);
                Output::events(self.close_blocks())
            }
            "tool_execution_start" => Output::events(vec![self.tool_started(params)]),
            "tool_execution_end" => Output::events(self.tool_ended(params)),
            _ => Output::default(),
        }
    }

    fn run_started(&mut self) -> Output {
        let mut output = Output::events(self.start_turn_if_needed());
        let is_first = !std::mem::replace(&mut self.is_running, true);
        output.extend(match self.interrupt_requested && is_first {
            true => self.abort(),
            false => self.send_steers(),
        });
        output
    }

    fn message_started(&mut self, message: &Value) -> Output {
        match message["role"].as_str() {
            Some("user") if std::mem::take(&mut self.prompt_unread) => Output::default(),
            Some("user") => match self.steers.front().cloned() {
                Some(id) => self.take_steer(&id),
                None => Output::default(),
            },
            Some("assistant") => {
                self.messages += 1;
                self.message_key = format!("{}-{}", message["timestamp"], self.messages);
                Output::default()
            }
            _ => Output::default(),
        }
    }

    fn updated(&mut self, update: &Value) -> Vec<HarnessEvent> {
        let index = update["contentIndex"].as_u64().unwrap_or_default();
        match update["type"].as_str() {
            Some("text_delta") => self.stream(index, false, text(&update["delta"])),
            Some("thinking_delta") => self.stream(index, true, text(&update["delta"])),
            Some("text_end") => self.block_ended(index, false, text(&update["content"])),
            Some("thinking_end") => self.block_ended(index, true, text(&update["content"])),
            _ => Vec::new(),
        }
    }

    fn stream(&mut self, index: u64, thinking: bool, delta: &str) -> Vec<HarnessEvent> {
        if delta.is_empty() {
            return Vec::new();
        }
        let mut events = Vec::new();
        let place = Place::Block(index);
        let position = match self.open.iter().position(|open| open.place == place) {
            Some(position) => position,
            None => {
                let item = self.block(index, thinking, String::new());
                events.push(HarnessEvent::ItemStarted { item: item.clone() });
                self.open.push(Open {
                    place,
                    item,
                    args: Value::Null,
                });
                self.open.len() - 1
            }
        };
        let item = &mut self.open[position].item;
        if let Some(streamed) = item.kind.streaming_text_mut() {
            streamed.push_str(delta);
            events.push(HarnessEvent::TextDelta {
                item_id: item.id.clone(),
                delta: delta.to_owned(),
            });
        }
        events
    }

    fn block(&self, index: u64, thinking: bool, text: String) -> Item {
        Item {
            id: format!("{}/{index}", self.message_key),
            kind: match thinking {
                true => ItemKind::Reasoning { text },
                false => ItemKind::AssistantMessage { text },
            },
        }
    }

    fn block_ended(&mut self, index: u64, thinking: bool, content: &str) -> Vec<HarnessEvent> {
        let place = Place::Block(index);
        let item = match self.open.iter().position(|open| open.place == place) {
            Some(position) => self.open.remove(position).item,
            None if content.is_empty() => return Vec::new(),
            None => self.block(index, thinking, content.to_owned()),
        };
        vec![HarnessEvent::ItemCompleted { item }]
    }

    fn close_blocks(&mut self) -> Vec<HarnessEvent> {
        let is_block = |open: &Open| matches!(open.place, Place::Block(_));
        let (blocks, open) = std::mem::take(&mut self.open)
            .into_iter()
            .partition(is_block);
        self.open = open;
        let blocks: Vec<Open> = blocks;
        blocks
            .into_iter()
            .map(|open| HarnessEvent::ItemCompleted { item: open.item })
            .collect()
    }

    fn tool_started(&mut self, params: &Value) -> HarnessEvent {
        let call = text(&params["toolCallId"]);
        let (name, input) = self.named(text(&params["toolName"]), &params["args"]);
        let item = Item {
            id: format!("{}/{call}", self.message_key),
            kind: ItemKind::ToolCall {
                name,
                input,
                description: None,
                output: None,
                status: ToolStatus::Running,
                changes: Vec::new(),
                images: Vec::new(),
            },
        };
        self.open.push(Open {
            place: Place::Tool(call.to_owned()),
            item: item.clone(),
            args: params["args"].clone(),
        });
        HarnessEvent::ItemStarted { item }
    }

    fn tool_ended(&mut self, params: &Value) -> Vec<HarnessEvent> {
        let place = Place::Tool(text(&params["toolCallId"]).to_owned());
        let Some(position) = self.open.iter().position(|open| open.place == place) else {
            return Vec::new();
        };
        let Open { mut item, args, .. } = self.open.remove(position);
        let failed = params["isError"] == true;
        let result = &params["result"];
        if let ItemKind::ToolCall {
            name,
            output,
            status,
            changes,
            images,
            ..
        } = &mut item.kind
        {
            *output = tool_text(&result["content"]);
            *images = tool_images(&result["content"]);
            *status = match failed {
                true => ToolStatus::Failed,
                false => ToolStatus::Succeeded,
            };
            let diff = match name.as_str() {
                _ if failed => None,
                EDIT => result["details"]["patch"].as_str().map(hunks),
                WRITE => args["content"].as_str().map(all_added),
                _ => None,
            };
            changes.extend(diff.map(|diff| FileChange {
                path: self.shorten_path(text(&args["path"])).to_owned(),
                diff,
            }));
        }
        vec![HarnessEvent::ItemCompleted { item }]
    }

    fn named(&self, tool: &str, args: &Value) -> (String, String) {
        let path = self.shorten_path(text(&args["path"])).to_owned();
        let (name, input) = match tool {
            "bash" | "powershell" => (COMMAND, text(&args["command"]).to_owned()),
            "read" => (READ, path),
            "edit" => (EDIT, path),
            "write" => (WRITE, path),
            "grep" => (SEARCH, text(&args["pattern"]).to_owned()),
            "find" => (FIND, text(&args["pattern"]).to_owned()),
            "ls" => (LIST, path),
            other => (other, arguments(args)),
        };
        (name.to_owned(), input)
    }

    fn shorten_path<'a>(&self, value: &'a str) -> &'a str {
        Path::new(value)
            .strip_prefix(&self.working_dir)
            .ok()
            .and_then(Path::to_str)
            .filter(|relative| !relative.is_empty())
            .unwrap_or(value)
    }

    fn requested(&mut self, id: &Value, method: &str, params: &Value) -> Output {
        let id = text(id).to_owned();
        let choices = match method {
            "select" => list(&params["options"])
                .filter_map(Value::as_str)
                .map(|option| Choice::new(option, ""))
                .collect(),
            "confirm" => vec![Choice::new(YES, ""), Choice::new(NO, "")],
            "input" | "editor" => Vec::new(),
            _ => return Output::default(),
        };
        if !self.turn_active || (method == "select" && choices.is_empty()) {
            return Output::message(cancelled(&id));
        }
        if method == "confirm" {
            self.confirms.insert(id.clone());
        }
        self.asked.insert(id.clone());
        let words = [text(&params["title"]), text(&params["message"])];
        let words: Vec<&str> = words.into_iter().filter(|part| !part.is_empty()).collect();
        Output::events(vec![HarnessEvent::RequestOpened {
            request: Request {
                id,
                item_id: None,
                kind: RequestKind::Question {
                    prompt: words.join("\n"),
                    typed: choices.is_empty(),
                    several: false,
                    choices,
                },
            },
        }])
    }
}

impl Protocol for Pi {
    const WIRE: Wire = Wire {
        parse,
        request: command,
    };

    fn open(&mut self) -> Output {
        Output::message(self.call(Call::State, "get_state", json!({})))
    }

    fn receive(&mut self, message: Incoming) -> Output {
        match message {
            Incoming::Answer { id, result } => self.answered(&id, result),
            Incoming::Notification { method, params } => self.notified(&method, &params),
            Incoming::Request { id, method, params } => self.requested(&id, &method, &params),
        }
    }

    fn exited(&mut self, detail: &str) -> Vec<HarnessEvent> {
        self.fail_turn(detail.to_owned()).events
    }
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().map_or(&[][..], Vec::as_slice).iter()
}

fn resolved(request_id: &str) -> HarnessEvent {
    HarnessEvent::RequestResolved {
        request_id: request_id.to_owned(),
    }
}

fn cancelled(request_id: &str) -> Value {
    let reply = json!({ "cancelled": true });
    command(request_id.into(), "extension_ui_response", reply)
}

fn arguments(value: &Value) -> String {
    match value.as_object() {
        Some(fields) if !fields.is_empty() => value.to_string(),
        _ => String::new(),
    }
}

fn hunks(patch: &str) -> String {
    let lines: Vec<&str> = patch
        .lines()
        .skip_while(|line| !line.starts_with("@@"))
        .filter(|line| line.starts_with([' ', '+', '-']) || line.starts_with("@@"))
        .collect();
    lines.join("\n")
}

fn all_added(content: &str) -> String {
    let lines: Vec<String> = content.lines().map(|line| format!("+{line}")).collect();
    match lines.is_empty() {
        true => String::new(),
        false => format!("@@ -0,0 +1,{} @@\n{}", lines.len(), lines.join("\n")),
    }
}

fn tool_text(content: &Value) -> Option<String> {
    let parts: Vec<&str> = list(content)
        .filter(|block| block["type"] == "text")
        .map(|block| text(&block["text"]))
        .filter(|text| !text.is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

fn tool_images(content: &Value) -> Vec<Image> {
    list(content)
        .filter(|block| block["type"] == "image")
        .filter_map(|block| {
            Some(Image::Inline {
                media_type: block["mimeType"].as_str()?.to_owned(),
                data: block["data"].as_str()?.to_owned(),
            })
        })
        .collect()
}

pub fn reply_text(message: &Value) -> String {
    tool_text(&message["content"]).unwrap_or_default()
}

pub fn failure_message(message: &Value) -> Option<String> {
    if message["stopReason"] != "error" {
        return None;
    }
    let said = text(&message["errorMessage"]).trim();
    Some(match said {
        "" => "Pi ended the turn with an unknown error.".to_owned(),
        said => said.to_owned(),
    })
}
