use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::files::{as_printed, end_of};
use anyhow::{Context, Result, bail};
use rustix::process::{Pid, Signal, kill_process_group};

const POLL: Duration = Duration::from_millis(4);
const TIME_TO_CLEAN_UP: Duration = Duration::from_secs(3);
const TIME_FOR_LAST_WORDS: Duration = Duration::from_millis(500);
const LONGEST_COMPLAINT: usize = 600;
const LONGEST_ACCOUNT: usize = 6_000;
const MOST_LINES: usize = 80;

#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    pub(crate) fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            bail!("It was cancelled.");
        }
        Ok(())
    }
}

pub struct Program {
    name: &'static str,
    command: Command,
    input: Option<Vec<u8>>,
    patience: Option<Duration>,
    cancel: Cancel,
}

pub struct Finished {
    pub status: ExitStatus,
    pub output: Vec<u8>,
    pub complaint: Vec<u8>,
}

impl Program {
    pub fn new(name: &'static str, command: Command) -> Self {
        Self {
            name,
            command,
            input: None,
            patience: None,
            cancel: Cancel::default(),
        }
    }

    pub fn within(self, patience: Duration) -> Self {
        Self {
            patience: Some(patience),
            ..self
        }
    }

    pub fn until_cancelled(self, cancel: &Cancel) -> Self {
        Self {
            cancel: cancel.clone(),
            ..self
        }
    }

    pub fn reading(self, input: Vec<u8>) -> Self {
        Self {
            input: Some(input),
            ..self
        }
    }

    pub fn run(mut self) -> Result<Finished> {
        self.cancel.check()?;
        let stdin = match self.input {
            Some(_) => Stdio::piped(),
            None => Stdio::null(),
        };
        self.command
            .stdin(stdin)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        let mut child = self
            .command
            .spawn()
            .with_context(|| format!("{} could not be started", self.name))?;
        if let (Some(input), Some(mut stdin)) = (self.input.take(), child.stdin.take()) {
            thread::spawn(move || stdin.write_all(&input).ok());
        }
        let output = Reading::of(child.stdout.take());
        let complaint = Reading::of(child.stderr.take());
        let status = self.wait(&mut child)?;
        Ok(Finished {
            status,
            output: output
                .whole()
                .with_context(|| format!("the answer of {} was not read", self.name))?,
            complaint: complaint.so_far(),
        })
    }

    fn wait(&self, child: &mut Child) -> Result<ExitStatus> {
        let started = Instant::now();
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(status);
            }
            if self.cancel.is_cancelled() {
                stop(child);
                self.cancel.check()?;
            }
            if self.patience.is_some_and(|most| started.elapsed() > most) {
                stop(child);
                bail!("{} took too long.", self.name);
            }
            thread::sleep(POLL);
        }
    }
}

impl Finished {
    pub(crate) fn told(&self) -> String {
        let both = [&self.output, &self.complaint];
        let both = both.map(|text| as_printed(&String::from_utf8_lossy(text)).trim().to_owned());
        let both: Vec<String> = both.into_iter().filter(|text| !text.is_empty()).collect();
        match both.is_empty() {
            true => format!("It stopped with {}.", self.status),
            false => end_of(&both.join("\n"), LONGEST_ACCOUNT, MOST_LINES).text,
        }
    }

    pub fn said(&self) -> String {
        let text = String::from_utf8_lossy(&self.complaint);
        let said: Vec<&str> = text
            .lines()
            .map(|line| line.rsplit('\r').next().unwrap_or(line).trim())
            .filter(|line| !line.is_empty())
            .collect();
        let from = said
            .iter()
            .position(|line| {
                ["fatal: ", "error: ", "! ["]
                    .iter()
                    .any(|start| line.starts_with(start))
            })
            .unwrap_or(said.len().saturating_sub(3));
        let short: String = said[from..]
            .join(" ")
            .chars()
            .take(LONGEST_COMPLAINT)
            .collect();
        match short.is_empty() {
            true => format!("it stopped with {}", self.status),
            false => short,
        }
    }
}

pub(crate) fn stop(child: &mut Child) {
    let group = i32::try_from(child.id()).ok().and_then(Pid::from_raw);
    let signal = |signal| group.map(|group| kill_process_group(group, signal));
    signal(Signal::TERM);
    let asked = Instant::now();
    while asked.elapsed() < TIME_TO_CLEAN_UP {
        if !matches!(child.try_wait(), Ok(None)) {
            break;
        }
        thread::sleep(POLL);
    }
    signal(Signal::KILL);
    child.wait().ok();
}

struct Reading {
    heard: Arc<Mutex<Vec<u8>>>,
    ended: Receiver<std::io::Result<()>>,
}

impl Reading {
    fn of(pipe: Option<impl Read + Send + 'static>) -> Self {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let (end, ended) = mpsc::channel();
        if let Some(mut pipe) = pipe {
            let heard = heard.clone();
            thread::spawn(move || {
                let mut chunk = [0; 16 * 1024];
                let result = loop {
                    match pipe.read(&mut chunk) {
                        Ok(0) => break Ok(()),
                        Ok(length) => {
                            if let Ok(mut heard) = heard.lock() {
                                heard.extend_from_slice(&chunk[..length]);
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(error) => break Err(error),
                    }
                };
                end.send(result).ok();
            });
        }
        Self { heard, ended }
    }

    fn whole(self) -> Result<Vec<u8>> {
        self.ended.recv()??;
        Ok(self.take())
    }

    fn so_far(self) -> Vec<u8> {
        self.ended.recv_timeout(TIME_FOR_LAST_WORDS).ok();
        self.take()
    }

    fn take(&self) -> Vec<u8> {
        self.heard
            .lock()
            .map(|mut heard| std::mem::take(&mut *heard))
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(script: &str) -> Program {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        Program::new("sh", command)
    }

    #[test]
    fn a_program_gets_its_input_and_both_its_outputs_are_kept() {
        let input = "a line\n".repeat(40_000).into_bytes();
        let done = shell("cat; echo careful >&2; exit 3")
            .reading(input.clone())
            .run()
            .unwrap();
        assert_eq!(done.output, input);
        assert_eq!(done.said(), "careful");
        assert_eq!(done.status.code(), Some(3));
    }

    #[test]
    fn a_program_that_takes_too_long_is_stopped() {
        let started = Instant::now();
        let patience = Duration::from_millis(100);
        let error = shell("sleep 20").within(patience).run().err().unwrap();
        assert_eq!(error.to_string(), "sh took too long.");
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
