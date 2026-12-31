mod ask;
pub mod translate;
mod update;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, PoisonError};
use std::{env, fs};

use anyhow::{Result, bail};
use polar_core::{
    Capabilities, Harness, HarnessId, Installed, Message, Model, ModelChoice, PermissionMode,
    Prompt, Response, RunSettings, Session, SessionHandle, SessionOptions, ToolKind, Way,
};
use polar_json_rpc::Connection;

use crate::translate::{PERMISSION_MODES, Pi};

const NAME: &str = "Pi";
const BINARY_NAME: &str = "pi";

pub struct PiHarness {
    binary: PathBuf,
    model_in_use: Mutex<Option<String>>,
}

impl PiHarness {
    pub const ID: &str = "pi";

    pub fn new(binary: PathBuf) -> Self {
        Self {
            binary,
            model_in_use: Mutex::new(None),
        }
    }

    pub fn discover(configured: Option<PathBuf>) -> Option<Self> {
        configured.or_else(find_binary).map(Self::new)
    }

    fn rpc(&self, folder: &Path) -> Command {
        let mut command = pi(&self.binary);
        command.args(["--mode", "rpc"]).current_dir(folder);
        command
    }
}

impl Harness for PiHarness {
    fn id(&self) -> HarnessId {
        HarnessId::new(Self::ID)
    }

    fn name(&self) -> &str {
        NAME
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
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
        }
    }

    fn models(&self) -> Result<Vec<Model>> {
        let models = ask::models(self.rpc(&env::temp_dir()))?;
        let in_use = models.iter().find(|model| model.is_default);
        *self
            .model_in_use
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = in_use.map(|model| model.id.clone());
        Ok(models)
    }

    fn tool_kind(&self, tool_name: &str) -> ToolKind {
        translate::tool_kind(tool_name)
    }

    fn title_model(&self) -> Option<ModelChoice> {
        let in_use = self
            .model_in_use
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Some(ModelChoice {
            model: in_use.clone()?,
            effort: None,
        })
    }

    fn complete(&self, prompt: &Prompt) -> Result<String> {
        ask::complete(self.rpc(&env::temp_dir()), prompt)
    }

    fn installed(&self) -> Result<Option<Installed>> {
        update::installed(&self.binary)
    }

    fn way_to_update(&self, installed: &Installed) -> Option<Way> {
        update::way(installed)
    }

    fn start(&self, options: SessionOptions) -> Result<SessionHandle> {
        let mut command = self.rpc(&options.working_dir);
        if let Some(session) = &options.resume {
            command.args(["--session-id", &session.native_id]);
        }
        let (connection, events) = Connection::start(NAME, command, Pi::new(options))?;
        Ok(SessionHandle {
            session: Box::new(PiSession { connection }),
            events,
        })
    }
}

struct PiSession {
    connection: Connection<Pi>,
}

impl Session for PiSession {
    fn send(&mut self, message: &Message) -> Result<()> {
        self.connection.act(|pi| Ok(pi.send(message)))
    }

    fn steer(&mut self, id: &str, message: &Message) -> Result<()> {
        self.connection.act(|pi| pi.steer(id, message))
    }

    fn respond(&mut self, request_id: &str, response: Response) -> Result<()> {
        self.connection.act(|pi| pi.respond(request_id, &response))
    }

    fn interrupt(&mut self) -> Result<()> {
        self.connection.act(|pi| Ok(pi.interrupt()))
    }

    fn set_permission_mode(&mut self, mode: PermissionMode) -> Result<()> {
        if !PERMISSION_MODES.contains(&mode) {
            bail!("Pi does everything without asking. It has no other permission mode.");
        }
        Ok(())
    }

    fn switch_model(&mut self, settings: &RunSettings) -> Result<()> {
        self.connection.act(|pi| Ok(pi.switch_model(settings)))
    }
}

fn pi(binary: &Path) -> Command {
    let mut command = Command::new(binary);
    let beside = binary.parent().map(Path::to_owned);
    let path = env::var_os("PATH").unwrap_or_default();
    let dirs = env::split_paths(&path).chain(beside);
    if let Ok(path) = env::join_paths(dirs) {
        command.env("PATH", path);
    }
    command
}

fn find_binary() -> Option<PathBuf> {
    let on_path = env::var_os("PATH")
        .map(|path| env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default();
    let home = env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let usual = [
        home.join(".local/bin"),
        home.join(".bun/bin"),
        home.join(".npm-global/bin"),
        home.join(".volta/bin"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ];
    on_path
        .into_iter()
        .chain(usual)
        .chain(of_nvm(&home))
        .map(|dir| dir.join(BINARY_NAME))
        .find(|candidate| candidate.is_file())
}

fn of_nvm(home: &Path) -> Vec<PathBuf> {
    let versions = fs::read_dir(home.join(".nvm/versions/node"));
    let mut found: Vec<PathBuf> = versions
        .into_iter()
        .flatten()
        .flatten()
        .map(|version| version.path().join("bin"))
        .collect();
    found.sort_by_key(|bin| {
        let version = bin.parent().and_then(Path::file_name);
        let version = version.and_then(|name| name.to_str()).unwrap_or_default();
        std::cmp::Reverse(polar_core::Version::parse(version.trim_start_matches('v')))
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_node_of_nvm_comes_first() {
        let home = tempfile::tempdir().unwrap();
        for version in ["v9.1.0", "v26.13.1", "v20.0.0"] {
            fs::create_dir_all(home.path().join(".nvm/versions/node").join(version)).unwrap();
        }
        let found = of_nvm(home.path());
        assert_eq!(found.len(), 3);
        assert!(found[0].ends_with("v26.13.1/bin"));
        assert!(found[2].ends_with("v9.1.0/bin"));
        assert_eq!(of_nvm(Path::new("/nowhere")), Vec::<PathBuf>::new());
    }

    #[test]
    fn a_pi_that_node_was_installed_beside_finds_that_node() {
        let command = pi(Path::new("/tools/node/bin/pi"));
        let path = command.get_envs().find(|(name, _)| *name == "PATH");
        let path = path.unwrap().1.unwrap().to_str().unwrap();
        assert!(path.ends_with("/tools/node/bin"), "{path}");
    }
}
