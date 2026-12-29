use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, bail};

use crate::login::Environment;
pub(crate) use crate::program::Cancel;
use crate::program::{Finished, Program};

const ABOUT_ANOTHER_REPOSITORY: [&str; 12] = [
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_DIR",
    "GIT_GRAFT_FILE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_NAMESPACE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_PREFIX",
    "GIT_REPLACE_REF_BASE",
    "GIT_SHALLOW_FILE",
    "GIT_WORK_TREE",
];

const PATIENCE: Duration = Duration::from_secs(30);

pub(crate) struct Git {
    folder: PathBuf,
    patience: Option<Duration>,
    cancel: Cancel,
    variables: Vec<(&'static str, OsString)>,
    environment: Environment,
}

impl Git {
    pub fn at(folder: &Path) -> Self {
        Self {
            folder: folder.to_owned(),
            patience: Some(PATIENCE),
            cancel: Cancel::default(),
            variables: Vec::new(),
            environment: Environment::default(),
        }
    }

    pub fn until_cancelled(folder: &Path, cancel: &Cancel) -> Self {
        Self {
            folder: folder.to_owned(),
            patience: None,
            cancel: cancel.clone(),
            variables: Vec::new(),
            environment: Environment::default(),
        }
    }

    pub fn within_patience(mut self) -> Self {
        self.patience = Some(PATIENCE);
        self
    }

    pub fn with(mut self, variable: &'static str, value: impl Into<OsString>) -> Self {
        self.variables.push((variable, value.into()));
        self
    }

    pub fn in_environment(mut self, environment: &Environment) -> Self {
        self.environment = environment.clone();
        self
    }

    pub fn run<S: AsRef<OsStr>>(&self, args: impl IntoIterator<Item = S>) -> Result<Vec<u8>> {
        let done = self.finish(args)?;
        if !done.status.success() {
            bail!("git: {}", done.said());
        }
        Ok(done.output)
    }

    pub fn succeeds<S: AsRef<OsStr>>(&self, args: impl IntoIterator<Item = S>) -> Result<bool> {
        Ok(self.finish(args)?.status.success())
    }

    pub fn line<S: AsRef<OsStr>>(&self, args: impl IntoIterator<Item = S>) -> Result<String> {
        let output = String::from_utf8(self.run(args)?).context("git: not text")?;
        Ok(output.trim_end_matches('\n').to_owned())
    }

    fn finish<S: AsRef<OsStr>>(&self, args: impl IntoIterator<Item = S>) -> Result<Finished> {
        self.finish_reading(args, None)
    }

    pub fn finish_reading<S: AsRef<OsStr>>(
        &self,
        args: impl IntoIterator<Item = S>,
        input: Option<Vec<u8>>,
    ) -> Result<Finished> {
        let mut command = Command::new("git");
        self.environment.give_to(&mut command);
        command
            .arg("-C")
            .arg(&self.folder)
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0");
        for name in ABOUT_ANOTHER_REPOSITORY {
            command.env_remove(name);
        }
        command.envs(self.variables.iter().map(|(name, value)| (name, value)));
        #[cfg(test)]
        command.env("GIT_CONFIG_GLOBAL", "/dev/null");
        let mut git = Program::new("git", command).until_cancelled(&self.cancel);
        if let Some(input) = input {
            git = git.reading(input);
        }
        match self.patience {
            Some(patience) => git.within(patience).run(),
            None => git.run(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::Instant;

    use super::*;

    #[test]
    fn a_failure_carries_what_git_said() {
        let folder = tempfile::tempdir().unwrap();
        let error = Git::at(folder.path()).run(["rev-parse", "HEAD"]);
        let error = error.unwrap_err().to_string();
        assert!(error.contains("not a git repository"), "{error}");
        let git = Git::at(folder.path());
        assert!(!git.succeeds(["rev-parse", "HEAD"]).unwrap());
    }

    #[test]
    fn cancelling_stops_git_and_what_it_started() {
        let folder = tempfile::tempdir().unwrap();
        let cancel = Cancel::default();
        let git = Git::until_cancelled(folder.path(), &cancel);
        let started = Instant::now();
        let canceller = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            cancel.cancel();
        });
        let error = git.run(["-c", "alias.wait=!sleep 20", "wait"]).unwrap_err();
        canceller.join().unwrap();
        assert!(error.to_string().contains("cancelled"));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(git.run(["version"]).is_err(), "nothing runs after that");
    }
}
