use std::collections::BTreeMap;
use std::env;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use anyhow::Result;

pub const ENVIRONMENT: &str = "environment";

const MARKER: &str = "polar-code environment";
const SHELL_ANSWERS_WITHIN: Duration = Duration::from_secs(8);
const OF_THE_SHELL_ONLY: [&str; 4] = ["PWD", "OLDPWD", "SHLVL", "_"];

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Environment(Option<BTreeMap<String, String>>);

impl Environment {
    pub fn of_login_shell(program: &Path, without: &[&str]) -> Option<Self> {
        let program = program.display().to_string().replace('\'', r"'\''");
        let mut command = Command::new(env::var_os("SHELL")?);
        command
            .arg("-ilc")
            .arg(format!("'{program}' {ENVIRONMENT}"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for name in without {
            command.env_remove(name);
        }
        let mut child = command.spawn().ok()?;
        let mut output = child.stdout.take()?;
        let (sender, printed) = mpsc::channel();
        thread::spawn(move || {
            let mut text = Vec::new();
            output.read_to_end(&mut text).ok();
            sender.send(text).ok();
        });
        let printed = printed.recv_timeout(SHELL_ANSWERS_WITHIN);
        child.kill().ok();
        child.wait().ok();
        Self::printed_in(&String::from_utf8_lossy(&printed.ok()?))
    }

    fn printed_in(printed: &str) -> Option<Self> {
        let mut lines = printed.lines();
        lines.find(|line| *line == MARKER)?;
        let mut variables: BTreeMap<String, String> = serde_json::from_str(lines.next()?).ok()?;
        variables.retain(|name, _| !OF_THE_SHELL_ONLY.contains(&name.as_str()));
        Some(Self(Some(variables)))
    }

    #[cfg(test)]
    pub(crate) fn made_of(variables: impl IntoIterator<Item = (String, String)>) -> Self {
        Self(Some(variables.into_iter().collect()))
    }

    pub fn print() -> Result<()> {
        let variables: BTreeMap<String, String> = env::vars_os()
            .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
            .collect();
        let mut stdout = io::stdout().lock();
        writeln!(stdout, "\n{MARKER}")?;
        writeln!(stdout, "{}", serde_json::to_string(&variables)?)?;
        Ok(())
    }

    pub fn give_to(&self, command: &mut Command) {
        if let Some(variables) = &self.0 {
            command.env_clear().envs(variables);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_environment_is_found_after_what_a_startup_file_prints() {
        let printed =
            format!("Welcome!\n\n{MARKER}\n{{\"PATH\":\"/a:/b\",\"PWD\":\"/home\"}}\nbye\n");
        let found = Environment::printed_in(&printed).unwrap();
        let mut command = Command::new("env");
        found.give_to(&mut command);
        let given: Vec<_> = command.get_envs().collect();
        assert_eq!(given, [("PATH".as_ref(), Some("/a:/b".as_ref()))]);
        assert!(Environment::printed_in("Welcome!\n").is_none());
    }
}
