use std::io::{BufRead, Write};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;
use std::{env, fs, process, thread};

use serde_json::{Value, json};

struct Entry {
    from_agent: bool,
    line: Value,
}

struct Fake {
    entries: Vec<Entry>,
    stdin: Receiver<Value>,
    delay: Duration,
    exit_after_lines: Option<u64>,
    lines_printed: u64,
}

fn main() {
    let path = env::var("FAKE_AGENT_TRANSCRIPT").expect("FAKE_AGENT_TRANSCRIPT is not set");
    let transcript = fs::read_to_string(path).expect("the transcript can be read");
    if let Ok(args_file) = env::var("FAKE_AGENT_ARGS_FILE") {
        let args: Vec<String> = env::args().skip(1).collect();
        fs::write(args_file, args.join("\n")).expect("the arguments can be saved");
    }
    let entries = transcript
        .lines()
        .map(|raw| {
            let mut entry: Value = serde_json::from_str(raw).expect("a transcript line is JSON");
            Entry {
                from_agent: entry["dir"] == "out",
                line: entry["line"].take(),
            }
        })
        .collect();
    let (sender, stdin) = mpsc::channel();
    thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if let Ok(message) = serde_json::from_str(&line)
                && sender.send(message).is_err()
            {
                return;
            }
        }
    });
    Fake {
        entries,
        stdin,
        delay: Duration::from_millis(number("FAKE_AGENT_DELAY_MS").unwrap_or_default()),
        exit_after_lines: number("FAKE_AGENT_EXIT_AFTER_LINES"),
        lines_printed: 0,
    }
    .serve();
}

fn number(name: &str) -> Option<u64> {
    env::var(name).ok()?.parse().ok()
}

impl Fake {
    fn serve(&mut self) {
        let prompts: Vec<usize> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| !entry.from_agent && entry.line["type"] == "prompt")
            .map(|(position, _)| position)
            .collect();
        let mut played = 0;
        while let Ok(message) = self.stdin.recv() {
            self.answer(&message);
            if message["type"] == "prompt" && !prompts.is_empty() {
                let start = prompts[played % prompts.len()] + 1;
                let end = prompts.get(played % prompts.len() + 1).copied();
                self.play(start, end.unwrap_or(self.entries.len()), played);
                played += 1;
            }
        }
    }

    fn answer(&mut self, message: &Value) {
        if message["type"] == "extension_ui_response" {
            return;
        }
        let recorded = self
            .entries
            .iter()
            .find(|entry| {
                entry.from_agent
                    && entry.line["type"] == "response"
                    && entry.line["command"] == message["type"]
            })
            .map(|entry| entry.line.clone());
        let mut answer = recorded.unwrap_or_else(
            || json!({ "type": "response", "command": message["type"], "success": true }),
        );
        answer["id"] = message["id"].clone();
        self.print(&answer);
    }

    fn play(&mut self, start: usize, end: usize, played: usize) {
        for position in start..end {
            let Entry { from_agent, line } = &self.entries[position];
            let (from_agent, mut line) = (*from_agent, line.clone());
            if !from_agent {
                while let Ok(message) = self.stdin.recv() {
                    if self.ends_the_turn(&message) {
                        return;
                    }
                    if message["type"] == line["type"] {
                        break;
                    }
                }
                continue;
            }
            while let Ok(message) = self.stdin.try_recv() {
                if self.ends_the_turn(&message) {
                    return;
                }
            }
            if line["type"] != "response" {
                if line["type"] == "extension_ui_request" {
                    line["id"] = json!(format!("{}-{played}", line["id"]));
                }
                self.print(&line);
            }
        }
    }

    fn ends_the_turn(&mut self, message: &Value) -> bool {
        let is_abort = message["type"] == "abort";
        if is_abort {
            self.print(&json!({ "type": "agent_settled", "aborted": true }));
        }
        self.answer(message);
        is_abort
    }

    fn print(&mut self, line: &Value) {
        let mut stdout = std::io::stdout().lock();
        if writeln!(stdout, "{line}")
            .and_then(|()| stdout.flush())
            .is_err()
        {
            process::exit(0);
        }
        drop(stdout);
        self.lines_printed += 1;
        if self.exit_after_lines == Some(self.lines_printed) {
            eprintln!("fake agent: simulated crash");
            process::exit(3);
        }
        thread::sleep(self.delay);
    }
}
