use std::path::PathBuf;

use polar_core::program::Finished;
use polar_core::pulls::{NewRequest, PullChange, Site, Trouble};
use polar_core::{PullRequest, Repository};
use serde_json::{Value, json};

use crate::answer::{self, Checks};
use crate::cli::Cli;
use crate::{Forge, Found, Read};

const GITHUB: &str = "github.com";
const GITHUB_ENTERPRISE_CLOUD: &str = ".ghe.com";
const SIGNED_OUT: i32 = 4;
const BAD_CREDENTIALS: &str = "(HTTP 401)";
const NOT_FOUND: &str = "(HTTP 404)";
const FORBIDDEN: &str = "(HTTP 403)";
const TOO_MANY_QUESTIONS: &str = "rate limit";
const MOST_PAGES_OF_CHECKS: usize = 10;

#[derive(Debug)]
pub struct GitHub {
    gh: Cli,
}

impl Default for GitHub {
    fn default() -> Self {
        Self {
            gh: Cli::new(Site::GitHub, None),
        }
    }
}

fn is_no(said: &str) -> bool {
    let is_refused = said.contains(FORBIDDEN) && !said.contains(TOO_MANY_QUESTIONS);
    said.contains(NOT_FOUND) || is_refused
}

impl GitHub {
    pub fn at(program: PathBuf) -> Self {
        Self {
            gh: Cli::new(Site::GitHub, Some(program)),
        }
    }

    fn ask(&self, host: &str, args: &[&str], input: Option<&Value>) -> Result<Vec<u8>, Trouble> {
        let args = [&["api", "--hostname", host], args].concat();
        let done = self.gh.run(&args, input)?;
        self.checked(host, done, input.is_some())
    }

    fn checked(&self, host: &str, done: Finished, is_query: bool) -> Result<Vec<u8>, Trouble> {
        if done.status.success() {
            return Ok(done.output);
        }
        let said = done.said();
        if done.status.code() == Some(SIGNED_OUT) || said.contains(BAD_CREDENTIALS) {
            return Err(self.gh.signed_out(host));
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
    fn serves(&self, host: &str) -> Option<Site> {
        let is_known = host == GITHUB || host.ends_with(GITHUB_ENTERPRISE_CLOUD);
        (is_known || self.gh.knows(host)).then_some(Site::GitHub)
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
        self.gh.can_push(repository, login, || {
            let (owner, name) = (repository.owner(), repository.name());
            let path = format!("repos/{owner}/{name}/collaborators/{login}/permission");
            match self.ask(repository.host(), &[&path], None) {
                Ok(text) => answer::may_push(&text),
                Err(Trouble::Failed(said)) if is_no(&said) => Ok(false),
                Err(trouble) => Err(trouble),
            }
        })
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
