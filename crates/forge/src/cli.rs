use std::collections::HashMap;
use std::env;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use polar_core::Repository;
use polar_core::program::{Finished, Program};
use polar_core::pulls::{Site, Trouble};
use serde_json::Value;

const PATIENCE: Duration = Duration::from_secs(30);
const PERMISSION_HOLDS_FOR: Duration = Duration::from_secs(60 * 60);
const STRANGER_FOR: Duration = Duration::from_secs(10 * 60);

type Permissions = HashMap<(String, String), (bool, Instant)>;

#[derive(Debug)]
pub struct Cli {
    site: Site,
    program: Option<PathBuf>,
    signed_in: Mutex<HashMap<String, (bool, Instant)>>,
    can_push: Mutex<Permissions>,
}

fn installed(name: &str) -> Option<PathBuf> {
    let on_path = env::var_os("PATH");
    let on_path = on_path.iter().flat_map(env::split_paths);
    let usual = ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from);
    let own = dirs::home_dir().map(|home| home.join(".local/bin"));
    on_path
        .chain(own)
        .chain(usual)
        .map(|folder| folder.join(name))
        .find(|program| program.is_file())
}

fn locked<T>(kept: &Mutex<T>) -> MutexGuard<'_, T> {
    kept.lock().unwrap_or_else(PoisonError::into_inner)
}

fn keep_quiet(site: Site, command: &mut Command) {
    let (set, unset): (&[(&str, &str)], &[&str]) = match site {
        Site::GitHub => (
            &[("GH_PROMPT_DISABLED", "1"), ("GH_NO_UPDATE_NOTIFIER", "1")],
            &["GH_DEBUG"],
        ),
        Site::GitLab => (
            &[
                ("NO_PROMPT", "true"),
                ("GLAB_NO_PROMPT", "true"),
                ("GLAB_CHECK_UPDATE", "false"),
                ("GLAB_SEND_TELEMETRY", "false"),
            ],
            &["DEBUG", "GLAB_DEBUG", "GLAB_DEBUG_HTTP"],
        ),
    };
    command.env("NO_COLOR", "1").envs(set.iter().copied());
    for name in unset {
        command.env_remove(name);
    }
}

impl Cli {
    pub fn new(site: Site, program: Option<PathBuf>) -> Self {
        Self {
            site,
            program,
            signed_in: Mutex::default(),
            can_push: Mutex::default(),
        }
    }

    pub fn run(&self, args: &[&str], input: Option<&Value>) -> Result<Finished, Trouble> {
        let name = self.site.program();
        let program = self.program.clone().or_else(|| installed(name));
        let mut command = Command::new(program.ok_or(Trouble::NotInstalled(self.site))?);
        command.args(args);
        keep_quiet(self.site, &mut command);
        let mut program = Program::new(name, command).within(PATIENCE);
        if let Some(input) = input {
            program = program.reading(input.to_string().into_bytes());
        }
        program
            .run()
            .map_err(|error| Trouble::Failed(format!("{error:#}")))
    }

    pub fn signed_out(&self, host: &str) -> Trouble {
        Trouble::SignedOut {
            site: self.site,
            host: host.to_owned(),
        }
    }

    pub fn is_signed_in(&self, host: &str) -> bool {
        let done = self.run(&["auth", "status", "--hostname", host], None);
        done.is_ok_and(|done| done.status.success())
    }

    pub fn knows(&self, host: &str) -> bool {
        let known = locked(&self.signed_in).get(host).copied();
        if let Some((is_signed_in, asked)) = known
            && (is_signed_in || asked.elapsed() < STRANGER_FOR)
        {
            return is_signed_in;
        }
        let is_signed_in = self.is_signed_in(host);
        locked(&self.signed_in).insert(host.to_owned(), (is_signed_in, Instant::now()));
        is_signed_in
    }

    pub fn can_push(
        &self,
        repository: &Repository,
        login: &str,
        ask: impl FnOnce() -> Result<bool, Trouble>,
    ) -> Result<bool, Trouble> {
        let key = (repository.to_string(), login.to_owned());
        let known = locked(&self.can_push).get(&key).copied();
        if let Some((can_push, asked)) = known
            && asked.elapsed() < PERMISSION_HOLDS_FOR
        {
            return Ok(can_push);
        }
        let can_push = ask()?;
        locked(&self.can_push).insert(key, (can_push, Instant::now()));
        Ok(can_push)
    }
}
