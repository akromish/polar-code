use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use polar_core::program::Finished;
use polar_core::pulls::{NewRequest, PullChange, Site, Trouble};
use polar_core::{PullRequest, Repository};
use serde_json::{Value, json};

use crate::cli::Cli;
use crate::{Forge, Found, Read};

mod answer;

use answer::Merge;

const BAD_CREDENTIALS: &str = "(HTTP 401)";
const IS_JSON: [&str; 4] = ["--header", "Content-Type: application/json", "--input", "-"];
const MOST_PAGES_OF_JOBS: usize = 10;
const LOOKS_FOR_A_MERGE: usize = 20;
const BETWEEN_LOOKS: Duration = Duration::from_secs(1);

#[derive(Debug)]
pub struct GitLab {
    glab: Cli,
}

impl Default for GitLab {
    fn default() -> Self {
        Self {
            glab: Cli::new(Site::GitLab, None),
        }
    }
}

fn place(repository: &Repository) -> String {
    format!("projects/{}", repository.path().replace('/', "%2F"))
}

fn about(repository: &Repository, number: u64) -> Value {
    json!({ "path": repository.path(), "number": number.to_string() })
}

impl GitLab {
    pub fn at(program: PathBuf) -> Self {
        Self {
            glab: Cli::new(Site::GitLab, Some(program)),
        }
    }

    fn ask(&self, host: &str, args: &[&str], input: Option<&Value>) -> Result<Vec<u8>, Trouble> {
        let mut args = [&["api", "--hostname", host], args].concat();
        if input.is_some() {
            args.extend(IS_JSON);
        }
        let done = self.glab.run(&args, input)?;
        self.checked(host, done, input.is_some())
    }

    fn checked(&self, host: &str, done: Finished, is_told: bool) -> Result<Vec<u8>, Trouble> {
        if done.status.success() {
            return Ok(done.output);
        }
        let said = done.said();
        if said.contains(BAD_CREDENTIALS) {
            return Err(self.glab.signed_out(host));
        }
        match is_told && done.output.starts_with(b"{") {
            true => Ok(done.output),
            false => Err(Trouble::Failed(said)),
        }
    }

    fn query(&self, host: &str, query: &str, variables: Value) -> Result<Vec<u8>, Trouble> {
        let input = json!({ "query": query, "variables": variables });
        self.ask(host, &["graphql"], Some(&input))
    }

    fn or_unseen<T>(&self, host: &str, found: Option<T>) -> Result<T, Trouble> {
        found.ok_or_else(|| match self.glab.is_signed_in(host) {
            true => answer::missing(),
            false => self.glab.signed_out(host),
        })
    }

    fn rest_of_jobs(
        &self,
        request: &mut PullRequest,
        mut next: Option<String>,
    ) -> Result<(), Trouble> {
        for _ in 0..MOST_PAGES_OF_JOBS {
            let Some(after) = next else {
                break;
            };
            let host = request.repository.host();
            let mut variables = about(&request.repository, request.number);
            variables["after"] = json!(after);
            let text = self.query(host, answer::JOBS, variables)?;
            let page = answer::more_jobs(host, &text)?;
            request.checks.extend(page.checks);
            next = page.next;
        }
        Ok(())
    }

    fn have_it_checked(&self, repository: &Repository, number: u64) {
        let path = format!("{}/merge_requests/{number}", place(repository));
        self.ask(repository.host(), &[&path], None).ok();
    }

    fn wait_for_the_merge(&self, request: &PullRequest) -> Result<(), Trouble> {
        let repository = &request.repository;
        for _ in 0..LOOKS_FOR_A_MERGE {
            let variables = about(repository, request.number);
            let text = self.query(repository.host(), answer::MERGED, variables);
            match text.and_then(|text| answer::merge(&text)) {
                Ok(Merge::Ongoing) => thread::sleep(BETWEEN_LOOKS),
                Ok(Merge::Failed(why)) => return Err(Trouble::Failed(why)),
                Ok(Merge::Over) | Err(_) => break,
            }
        }
        Ok(())
    }

    fn stop_waiting(&self, request: &PullRequest) -> Result<(), Trouble> {
        let path = format!(
            "{}/merge_requests/{}/cancel_merge_when_pipeline_succeeds",
            place(&request.repository),
            request.number
        );
        let args = ["--method", "POST", &path];
        answer::stopped(&self.ask(request.repository.host(), &args, None)?)
    }
}

impl Forge for GitLab {
    fn serves(&self, host: &str) -> Option<Site> {
        let is_named_so = Site::guess(host) == Site::GitLab;
        (is_named_so || self.glab.knows(host)).then_some(Site::GitLab)
    }

    fn find(&self, repository: &Repository, branch: &str) -> Result<Vec<Found>, Trouble> {
        let host = repository.host();
        let variables = json!({ "path": repository.path(), "branch": branch });
        let text = self.query(host, answer::FIND, variables)?;
        self.or_unseen(host, answer::found(host, &text)?)
    }

    fn read(&self, repository: &Repository, number: u64) -> Result<Read, Trouble> {
        let host = repository.host();
        let text = self.query(host, answer::READ, about(repository, number))?;
        let read = self.or_unseen(host, answer::read(repository, &text)?)?;
        let mut request = read.request;
        if read.is_unchecked {
            self.have_it_checked(repository, number);
        }
        self.rest_of_jobs(&mut request, read.next)?;
        Ok(Read {
            request,
            budget: None,
        })
    }

    fn log(&self, repository: &Repository, job: u64) -> Result<String, Trouble> {
        let path = format!("{}/jobs/{job}/trace", place(repository));
        let log = self.ask(repository.host(), &[&path], None)?;
        Ok(String::from_utf8_lossy(&log).into_owned())
    }

    fn can_push(&self, repository: &Repository, login: &str) -> Result<bool, Trouble> {
        let is_plain = |letter: char| letter.is_ascii_alphanumeric() || "-_.".contains(letter);
        if login.is_empty() || !login.chars().all(is_plain) {
            return Ok(false);
        }
        self.glab.can_push(repository, login, || {
            let host = repository.host();
            let variables = json!({ "path": repository.path(), "login": login });
            let text = self.query(host, answer::MEMBERS, variables)?;
            self.or_unseen(host, answer::may_push(login, &text)?)
        })
    }

    fn create(&self, new: &NewRequest, from: &Repository) -> Result<u64, Trouble> {
        let into = &new.repository;
        let target = match from.is_same(into) {
            true => None,
            false => Some(answer::project_id(&self.ask(
                into.host(),
                &[&place(into)],
                None,
            )?)?),
        };
        let path = format!("{}/merge_requests", place(from));
        let wanted = answer::wanted(new, target);
        let text = self.ask(into.host(), &["--method", "POST", &path], Some(&wanted))?;
        answer::created(&text)
    }

    fn change(&self, request: &PullRequest, change: &PullChange) -> Result<(), Trouble> {
        if *change == PullChange::StopWaiting {
            return self.stop_waiting(request);
        }
        let Some((mutation, input)) = answer::asking(request, change) else {
            let says = "Polar Code does not rebase a branch on GitLab.";
            return Err(Trouble::Failed(says.to_owned()));
        };
        let host = request.repository.host();
        let text = self.query(host, mutation, json!({ "input": input }))?;
        answer::changed(&text)?;
        match change {
            PullChange::Merge { .. } if !request.merging.has_queue => {
                self.wait_for_the_merge(request)
            }
            _ => Ok(()),
        }
    }
}
