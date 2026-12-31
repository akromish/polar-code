use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use polar_core::{
    Capabilities, Effort, HarnessEvent, ItemKind, Message, PermissionMode, RequestKind, Response,
    RunSettings, SessionOptions, ToolKind, ToolStatus, TurnOutcome, Upload,
};
use polar_harness_pi::translate::{PERMISSION_MODES, Pi, models, parse, tool_kind};
use polar_harness_testkit::validate;
use polar_json_rpc::{Output, Protocol};
use serde_json::{Value, json};

const CAPABILITIES: Capabilities = Capabilities {
    resume: true,
    interrupt: true,
    switch_model: true,
    permission_modes: &PERMISSION_MODES,
    app_tools: false,
    rewind: false,
    usage: false,
    steer: true,
    background: false,
    plan: false,
};

fn fixture(name: &str) -> Vec<(bool, Value)> {
    let path = format!("{}/tests/fixtures/{name}.jsonl", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|raw| {
            let mut entry: Value = serde_json::from_str(raw).unwrap();
            (entry["dir"] == "out", entry["line"].take())
        })
        .collect()
}

fn options(model: Option<&str>, effort: Option<Effort>) -> SessionOptions {
    SessionOptions {
        working_dir: "/work".into(),
        model: model.map(str::to_owned),
        effort,
        toggles: Vec::new(),
        resume: None,
        rewind: false,
        permission_mode: PermissionMode::FullAccess,
        tools: None,
    }
}

fn receive(pi: &mut Pi, line: &Value) -> Output {
    pi.receive(parse(&line.to_string()).unwrap())
}

fn message(line: &Value) -> Message {
    let words = line["message"].as_str().unwrap();
    let (words, file) = match words.split_once("\n\nAttached: ") {
        Some((words, file)) => (words, Some(file)),
        None => (words, None),
    };
    let mut message = Message::from(words);
    for image in line["images"].as_array().into_iter().flatten() {
        let bytes = BASE64.decode(image["data"].as_str().unwrap()).unwrap();
        let image = Upload::from_image("pixel.png", bytes);
        message.uploads.extend(image);
    }
    let file = file.map(|path| Upload::File { path: path.into() });
    message.uploads.extend(file);
    message
}

fn replay(name: &str, options: SessionOptions) -> Vec<HarnessEvent> {
    let mut pi = Pi::new(options);
    let mut sent = pi.open().messages;
    let mut events = Vec::new();
    let mut open: Vec<String> = Vec::new();
    for (from_agent, line) in fixture(name) {
        let output = match (from_agent, line["type"].as_str().unwrap()) {
            (true, _) => receive(&mut pi, &line),
            (false, "prompt") if !sent.contains(&line) => pi.send(&message(&line)),
            (false, "set_model") => pi.send(&"hello".into()),
            (false, "steer") => pi.steer("steer", &message(&line)).unwrap(),
            (false, "clear_queue") => pi.interrupt(),
            (false, "extension_ui_response") => {
                let answer = match line["confirmed"] == true {
                    true => "Yes",
                    false => line["value"].as_str().unwrap(),
                };
                let answer = Response::Answer(vec![answer.to_owned()]);
                pi.respond(&open.pop().unwrap(), &answer).unwrap()
            }
            _ => Output::default(),
        };
        for event in &output.events {
            if let HarnessEvent::RequestOpened { request } = event {
                open.push(request.id.clone());
            }
        }
        events.extend(output.events);
        sent.extend(output.messages);
        if !from_agent {
            assert!(sent.contains(&line), "{line} was not sent, but {sent:#?}");
        }
    }
    validate(&events, CAPABILITIES).unwrap();
    events
}

fn outcomes(events: &[HarnessEvent]) -> Vec<TurnOutcome> {
    events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::TurnEnded { outcome } => Some(outcome.clone()),
            _ => None,
        })
        .collect()
}

fn completed(events: &[HarnessEvent]) -> Vec<ItemKind> {
    events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::ItemCompleted { item } => Some(item.kind.clone()),
            _ => None,
        })
        .collect()
}

fn said(text: &str) -> ItemKind {
    ItemKind::AssistantMessage { text: text.into() }
}

#[test]
fn a_reply_and_its_thoughts_are_streamed_over_two_turns() {
    let events = replay("text-two-turns", options(None, None));
    assert!(matches!(events[0], HarnessEvent::SessionUpdated { .. }));
    let thought = ItemKind::Reasoning {
        text: "Thinking.".into(),
    };
    assert_eq!(
        completed(&events),
        [thought, said("Hello."), said("Hello again.")]
    );
    assert_eq!(
        outcomes(&events),
        [TurnOutcome::Completed, TurnOutcome::Completed]
    );
}

#[test]
fn each_of_pis_tools_becomes_a_step() {
    let events = replay("tools", options(None, None));
    let steps: Vec<_> = completed(&events)
        .into_iter()
        .filter_map(|kind| match kind {
            ItemKind::ToolCall {
                name,
                input,
                status,
                changes,
                output,
                ..
            } => Some((name, input, status, changes, output)),
            _ => None,
        })
        .collect();
    let named: Vec<_> = steps
        .iter()
        .map(|(name, input, status, ..)| (name.as_str(), input.as_str(), *status))
        .collect();
    assert_eq!(
        named,
        [
            ("Command", "echo hi", ToolStatus::Succeeded),
            ("Read", "note.txt", ToolStatus::Succeeded),
            ("Edit", "note.txt", ToolStatus::Succeeded),
            ("Write", "new.txt", ToolStatus::Succeeded),
            ("Read", "missing.txt", ToolStatus::Failed),
        ]
    );
    assert_eq!(steps[0].4.as_deref(), Some("hi\n"));
    assert_eq!(steps[2].3[0].path, "note.txt");
    assert!(steps[2].3[0].diff.contains("-two\n+TWO"));
    assert_eq!(steps[3].3[0].diff, "@@ -0,0 +1,2 @@\n+hello\n+there");
    assert!(steps[4].4.as_ref().unwrap().contains("missing.txt"));
    assert_eq!(tool_kind("Command"), ToolKind::Command);
}

#[test]
fn the_model_and_the_level_are_set_before_the_first_message() {
    let options = options(Some("local/deep/thinker:free"), Some(Effort::ExtraHigh));
    let events = replay("settings", options);
    assert_eq!(completed(&events), [said("Hello.")]);
}

#[test]
fn settings_are_only_sent_again_when_they_change() {
    let mut pi = Pi::new(options(Some("local/small"), None));
    pi.open();
    let kinds = |output: &Output| -> Vec<String> {
        let kind = |line: &Value| line["type"].as_str().unwrap().to_owned();
        output.messages.iter().map(kind).collect()
    };
    let finish = |pi: &mut Pi, output: Output| {
        let id = output.messages[0]["id"].clone();
        receive(pi, &json!({"type": "response", "id": id, "success": true}))
    };
    let first = pi.send(&"one".into());
    assert_eq!(kinds(&first), ["set_model"]);
    let first = finish(&mut pi, first);
    assert_eq!(kinds(&first), ["prompt"]);
    receive(&mut pi, &json!({"type": "agent_start"}));
    receive(&mut pi, &json!({"type": "agent_settled"}));

    assert_eq!(kinds(&pi.send(&"two".into())), ["prompt"]);
    receive(&mut pi, &json!({"type": "agent_start"}));
    receive(&mut pi, &json!({"type": "agent_settled"}));

    pi.switch_model(&RunSettings {
        model: Some("local/small".into()),
        effort: Some(Effort::High),
        toggles: Vec::new(),
    });
    assert_eq!(kinds(&pi.send(&"three".into())), ["set_thinking_level"]);
}

#[test]
fn a_model_that_is_gone_fails_the_turn_and_sends_nothing() {
    let mut pi = Pi::new(options(Some("local/gone"), None));
    pi.open();
    pi.send(&"hello".into());
    let refused = fixture("unknown-model").pop().unwrap().1;
    let output = receive(&mut pi, &refused);
    assert_eq!(output.messages, Vec::<Value>::new());
    let [TurnOutcome::Failed { message }] = &outcomes(&output.events)[..] else {
        panic!("expected a failure, got {:?}", output.events);
    };
    assert_eq!(message, "Model not found: local/gone");
}

#[test]
fn a_steered_message_is_taken_after_the_tool() {
    let events = replay("steer-tool", options(None, None));
    let place = |wanted: &dyn Fn(&HarnessEvent) -> bool| events.iter().position(wanted).unwrap();
    let taken = place(&|event| matches!(event, HarnessEvent::SteerTaken { .. }));
    let tool = place(&|event| matches!(event, HarnessEvent::ItemCompleted { .. }));
    assert!(tool < taken);
    assert_eq!(outcomes(&events), [TurnOutcome::Completed]);
}

#[test]
fn a_message_not_read_before_a_stop_is_taken_back() {
    let events = replay("steer-interrupt", options(None, None));
    let taken = |event: &HarnessEvent| matches!(event, HarnessEvent::SteerTaken { .. });
    assert!(!events.iter().any(taken));
    assert_eq!(
        outcomes(&events),
        [TurnOutcome::Interrupted, TurnOutcome::Completed]
    );
}

#[test]
fn a_stop_before_pi_has_begun_is_asked_for_again() {
    let mut pi = Pi::new(options(None, None));
    pi.open();
    pi.send(&"hello".into());
    assert_eq!(pi.interrupt().messages.len(), 2);
    let begun = receive(&mut pi, &json!({"type": "agent_start"}));
    assert_eq!(begun.messages[1]["type"], "abort");
    let ended = receive(&mut pi, &json!({"type": "agent_settled", "aborted": true}));
    assert_eq!(outcomes(&ended.events), [TurnOutcome::Interrupted]);
}

#[test]
fn a_failure_says_what_the_model_said() {
    let events = replay("failure", options(None, None));
    let [TurnOutcome::Failed { message }] = &outcomes(&events)[..] else {
        panic!("expected a failure");
    };
    assert!(message.contains("on holiday"), "{message}");
}

#[test]
fn attachments_arrive_with_the_message() {
    replay("attachments", options(None, None));
}

#[test]
fn an_extension_can_ask_the_user() {
    let events = replay("questions", options(None, None));
    let asked: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::RequestOpened { request } => match &request.kind {
                RequestKind::Question {
                    prompt, choices, ..
                } => Some((prompt.as_str(), choices.len())),
                RequestKind::Approval { .. } => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(
        asked,
        [("Allow this command?", 2), ("Sure?\nIt runs a command.", 2)]
    );
}

#[test]
fn models_carry_their_provider_and_the_levels_pi_offers() {
    let lines = fixture("models");
    let data = |command: &str| {
        let is_it = |(_, line): &&(bool, Value)| line["command"] == command;
        lines.iter().find(is_it).unwrap().1["data"].clone()
    };
    let found = models(&data("get_available_models")["models"], &data("get_state"));
    let ids: Vec<_> = found.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(
        ids,
        ["local/small", "local/deep/thinker:free", "local/plain"]
    );
    assert_eq!(found.iter().filter(|model| model.is_default).count(), 1);
    assert_eq!(
        found[0].efforts,
        [Effort::Low, Effort::Medium, Effort::High]
    );
    assert_eq!(
        found[1].efforts,
        [Effort::Medium, Effort::High, Effort::ExtraHigh]
    );
    assert!(found[2].efforts.is_empty());
}
