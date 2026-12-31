use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use polar_core::{Model, Prompt};
use polar_json_rpc::{Caller, Incoming, Protocol};
use serde_json::{Value, json};

use crate::NAME;
use crate::translate::{Pi, failure_message, models as listed, reply_text, set_model_params};

const ANSWER_TIMEOUT: Duration = Duration::from_secs(30);
const COMPLETE_TIMEOUT: Duration = Duration::from_secs(60);

const COMPLETE_ARGS: [&str; 8] = [
    "--no-session",
    "--no-tools",
    "--no-extensions",
    "--no-skills",
    "--no-prompt-templates",
    "--no-context-files",
    "--no-mcp",
    "--system-prompt",
];

pub(crate) fn models(mut command: Command) -> Result<Vec<Model>> {
    command.args(["--no-session", "--no-extensions", "--no-mcp"]);
    let mut pi = Caller::start_on(Pi::WIRE, NAME, command)?;
    let state = pi.call("get_state", json!({}), ANSWER_TIMEOUT)?;
    let found = pi.call("get_available_models", json!({}), ANSWER_TIMEOUT)?;
    Ok(listed(&found["models"], &state))
}

pub(crate) fn complete(mut command: Command, prompt: &Prompt) -> Result<String> {
    command.args(COMPLETE_ARGS).arg(&prompt.instructions);
    let mut pi = Caller::start_on(Pi::WIRE, NAME, command)?;
    let model = set_model_params(&prompt.model.model);
    pi.call("set_model", model, ANSWER_TIMEOUT)?;
    pi.call(
        "set_thinking_level",
        json!({ "level": "off" }),
        ANSWER_TIMEOUT,
    )?;
    let message = json!({ "message": prompt.text });
    pi.call("prompt", message, ANSWER_TIMEOUT)?;

    let deadline = Instant::now() + COMPLETE_TIMEOUT;
    let mut last = Value::Null;
    loop {
        let Incoming::Notification { method, mut params } = pi.next(deadline)? else {
            continue;
        };
        match method.as_str() {
            "message_end" if params["message"]["role"] == "assistant" => {
                last = params["message"].take();
            }
            "agent_settled" => break,
            _ => {}
        }
    }
    if let Some(problem) = failure_message(&last) {
        bail!("Pi could not answer: {problem}");
    }
    match reply_text(&last) {
        text if text.trim().is_empty() => bail!("Pi answered nothing."),
        text => Ok(text),
    }
}
