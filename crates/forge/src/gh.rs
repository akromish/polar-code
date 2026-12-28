use std::collections::HashMap;
use std::env;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use polar_core::program::{Finished, Program};
use polar_core::pulls::{NewRequest, PullChange, Trouble};
use polar_core::{PullRequest, Repository};
use serde_json::{Value, json};

use crate::answer::{self, Checks};
use crate::{Forge, Found, Read};

const PATIENCE: Duration = Duration::from_secs(30);
const GITHUB: &str = "github.com";
const GITHUB_ENTERPRISE_CLOUD: &str = ".ghe.com";
const SIGNED_OUT: i32 = 4;
const BAD_CREDENTIALS: &str = "(HTTP 401)";
const NOT_FOUND: &str = "(HTTP 404)";
const FORBIDDEN: &str = "(HTTP 403)";
const TOO_MANY_QUESTIONS: &str = "rate limit";
const PERMISSION_HOLDS_FOR: Duration = Duration::from_secs(60 * 60);
const MOST_PAGES_OF_CHECKS: usize = 10;

#[derive(Debug, Default)]
pub struct GitHub {
    program: Option<PathBuf>,
    signed_in: Mutex<HashMap<String, bool>>,
    can_push: Mutex<HashMap<(String, String), (bool, Instant)>>,
}

fn installed() -> Option<PathBuf> {
    let on_path = env::var_os("PATH");
    let on_path = on_path.iter().flat_map(env::split_paths);
    let usual = ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from);
    let own = dirs::home_dir().map(|home| home.join(".local/bin"));
    on_path
        .chain(own)
        .chain(usual)
        .map(|folder| folder.join("gh"))
        .find(|program| program.is_file())
}

fn is_no(said: &str) -> bool {
    let is_refused = said.contains(FORBIDDEN) && !said.contains(TOO_MANY_QUESTIONS);
    said.contains(NOT_FOUND) || is_refused
}

impl GitHub {
    pub fn at(program: PathBuf) -> Self {
        Self {
            program: Some(program),
            ..Self::default()
        }
    }

    fn command(&self, args: &[&str]) -> Result<Command, Trouble> {
        let program = self.program.clone().or_else(installed);
        let mut command = Command::new(program.ok_or(Trouble::NotInstalled)?);
        command
            .args(args)
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("NO_COLOR", "1")
            .env_remove("GH_DEBUG");
        Ok(command)
    }

    fn is_signed_in(&self, host: &str) -> bool {
        let Ok(command) = self.command(&["auth", "status", "--hostname", host]) else {
            return false;
        };
        let done = Program::new("gh", command).within(PATIENCE).run();
        done.is_ok_and(|done| done.status.success())
    }

    fn ask(&self, host: &str, args: &[&str], input: Option<&Value>) -> Result<Vec<u8>, Trouble> {
        let mut command = self.command(&["api", "--hostname", host])?;
        command.args(args);
        let mut gh = Program::new("gh", command).within(PATIENCE);
        if let Some(input) = input {
            gh = gh.reading(input.to_string().into_bytes());
        }
        let done = gh
            .run()
            .map_err(|error| Trouble::Failed(format!("{error:#}")))?;
        self.checked(host, done, input.is_some())
    }

    fn checked(&self, host: &str, done: Finished, is_query: bool) -> Result<Vec<u8>, Trouble> {
        if done.status.success() {
            return Ok(done.output);
        }
        let said = done.said();
        if done.status.code() == Some(SIGNED_OUT) || said.contains(BAD_CREDENTIALS) {
            let host = host.to_owned();
            return Err(Trouble::SignedOut { host });
        }
        match is_query && done.output.starts_with(b"{") {
            true => Ok(done.output),
            false => Err(Trouble::Failed(said)),
        }
    }

    fn query(&self, host: &str, query: &str, variables: Value) -> Result<Vec<u8>, Trouble> {
        let input = json!({ "query": query, "variables": variables });
        self.ask(host, &["graphql", "--input", "-"], Some(&input))
    }

    fn rest_of_checks(
        &self,
        request: &mut PullRequest,
        mut next: Option<String>,
    ) -> Result<(), Trouble> {
        for _ in 0..MOST_PAGES_OF_CHECKS {
            let Some(after) = next else {
                break;
            };
            let repository = &request.repository;
            let variables = json!({
                "owner": repository.owner(),
                "name": repository.name(),
                "number": request.number,
                "after": after,
            });
            let text = self.query(repository.host(), answer::CHECKS, variables)?;
            let page: Checks = answer::more_checks(&text)?;
            request.checks.extend(page.checks);
            next = page.next;
        }
        Ok(())
    }
}

impl Forge for GitHub {
    fn serves(&self, host: &str) -> bool {
        if host == GITHUB || host.ends_with(GITHUB_ENTERPRISE_CLOUD) {
            return true;
        }
        let known = |known: &HashMap<String, bool>| known.get(host).copied();
        let signed_in = || {
            self.signed_in
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
        };
        if let Some(is_signed_in) = known(&signed_in()) {
            return is_signed_in;
        }
        let is_signed_in = self.is_signed_in(host);
        signed_in().insert(host.to_owned(), is_signed_in);
        is_signed_in
    }

    fn find(&self, repository: &Repository, branch: &str) -> Result<Vec<Found>, Trouble> {
        let variables = json!({
            "owner": repository.owner(),
            "name": repository.name(),
            "branch": branch,
        });
        let text = self.query(repository.host(), answer::FIND, variables)?;
        answer::found(repository, &text)
    }

    fn read(&self, repository: &Repository, number: u64) -> Result<Read, Trouble> {
        let variables = json!({
            "owner": repository.owner(),
            "name": repository.name(),
            "number": number,
        });
        let text = self.query(repository.host(), answer::READ, variables)?;
        let (mut read, next) = answer::read(repository, &text)?;
        self.rest_of_checks(&mut read.request, next)?;
        Ok(read)
    }

    fn log(&self, repository: &Repository, job: u64) -> Result<String, Trouble> {
        let (owner, name) = (repository.owner(), repository.name());
        let path = format!("repos/{owner}/{name}/actions/jobs/{job}/logs");
        let log = self.ask(repository.host(), &[&path], None)?;
        Ok(String::from_utf8_lossy(&log).into_owned())
    }

    fn can_push(&self, repository: &Repository, login: &str) -> Result<bool, Trouble> {
        let is_plain = |letter: char| letter.is_ascii_alphanumeric() || "-_".contains(letter);
        if login.is_empty() || !login.chars().all(is_plain) {
            return Ok(false);
        }
        let known = || self.can_push.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (repository.to_string(), login.to_owned());
        if let Some((can_push, asked)) = known().get(&key)
            && asked.elapsed() < PERMISSION_HOLDS_FOR
        {
            return Ok(*can_push);
        }
        let (owner, name) = (repository.owner(), repository.name());
        let path = format!("repos/{owner}/{name}/collaborators/{login}/permission");
        let can_push = match self.ask(repository.host(), &[&path], None) {
            Ok(text) => answer::may_push(&text)?,
            Err(Trouble::Failed(said)) if is_no(&said) => false,
            Err(trouble) => return Err(trouble),
        };
        known().insert(key, (can_push, Instant::now()));
        Ok(can_push)
    }

    fn create(&self, new: &NewRequest, from: &Repository) -> Result<u64, Trouble> {
        let into = &new.repository;
        let path = format!("repos/{}/{}/pulls", into.owner(), into.name());
        let args = ["--method", "POST", &path, "--input", "-"];
        let text = self.ask(into.host(), &args, Some(&answer::wanted(new, from)))?;
        answer::created(&text)
    }

    fn change(&self, request: &PullRequest, change: &PullChange) -> Result<(), Trouble> {
        let (mutation, input) = answer::asking(request, change);
        let host = request.repository.host();
        let text = self.query(host, mutation, json!({ "input": input }))?;
        answer::changed(&text)
    }
}
