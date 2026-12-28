use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::Result;

use super::{Repository, Site};
use crate::git::Git;
use crate::program::Program;
use crate::worktree::nul_paths;

const REQUEST_BRANCH: &str = "polar-code-request-branch";
const PATIENCE_WITH_SSH: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Remote {
    pub name: String,
    pub url: String,
    pub repository: Repository,
}

#[derive(Debug, Clone)]
pub struct Checkout {
    pub(super) folder: PathBuf,
    pub(super) remotes: Vec<Remote>,
    pub repositories: Vec<Repository>,
    pub branch: Option<String>,
    pub(super) request_branch: Option<String>,
}

pub(crate) fn request_branch_setting(branch: &str) -> String {
    format!("branch.{branch}.{REQUEST_BRANCH}")
}

fn host_behind(alias: &str) -> Option<String> {
    let mut ssh = Command::new("ssh");
    ssh.args(["-G", "--", alias]);
    let answer = Program::new("ssh", ssh).within(PATIENCE_WITH_SSH).run();
    let answer = String::from_utf8(answer.ok()?.output).ok()?;
    let found = answer
        .lines()
        .find_map(|line| line.strip_prefix("hostname "))?;
    Some(found.trim().to_owned())
}

pub(super) fn repository_of(url: &str) -> Option<Repository> {
    let named = Repository::of_remote(url)?;
    if named.host().contains('.') {
        return Some(named);
    }
    let host = host_behind(named.host())?;
    named.on_host(&host)
}

impl Checkout {
    pub fn of(folder: &Path) -> Result<Self> {
        let git = Git::at(folder);
        let mut remotes = Vec::new();
        let mut repositories: Vec<Repository> = Vec::new();
        for line in git.line(["remote", "--verbose"])?.lines() {
            let url = line
                .strip_suffix(" (fetch)")
                .and_then(|line| line.split_once('\t'));
            let found = url.and_then(|(name, url)| Some((name, url, repository_of(url)?)));
            let Some((name, url, found)) = found else {
                continue;
            };
            if !repositories.iter().any(|known| known.is_same(&found)) {
                repositories.push(found.clone());
            }
            remotes.push(Remote {
                name: name.to_owned(),
                url: url.to_owned(),
                repository: found,
            });
        }
        let branch = git.line(["symbolic-ref", "--quiet", "--short", "HEAD"]);
        let branch = branch.ok();
        let request_branch = branch.as_deref().and_then(|branch| {
            let setting = request_branch_setting(branch);
            git.line(["config", "--local", "--get", &setting]).ok()
        });
        Ok(Self {
            folder: folder.to_owned(),
            remotes,
            repositories,
            branch,
            request_branch,
        })
    }

    pub fn keep_hosts(&mut self, site_of: impl Fn(&str) -> Option<Site>) {
        let on_its_site = |repository: Repository| {
            let site = site_of(repository.host())?;
            Some(repository.on(site))
        };
        let repositories = std::mem::take(&mut self.repositories).into_iter();
        self.repositories = repositories.filter_map(on_its_site).collect();
        let remotes = std::mem::take(&mut self.remotes).into_iter();
        let on_its_site = |remote: Remote| {
            let mut known = self.repositories.iter();
            let known = known.find(|known| known.is_same(&remote.repository))?;
            let repository = known.clone();
            Some(Remote {
                repository,
                ..remote
            })
        };
        self.remotes = remotes.filter_map(on_its_site).collect();
    }

    pub fn name_there(&self) -> Option<&str> {
        self.request_branch.as_deref().or(self.branch.as_deref())
    }

    pub fn is_on_a_request(&self) -> bool {
        self.request_branch.is_some()
    }

    pub fn has(&self, repository: &Repository) -> bool {
        let mut known = self.repositories.iter();
        known.any(|known| known.is_same(repository))
    }

    pub fn not_pushed(&self, branch: &str, commit: &str) -> usize {
        if self.name_there() != Some(branch) {
            return 0;
        }
        let git = Git::at(&self.folder);
        let is_an_id = commit.bytes().all(|letter| letter.is_ascii_hexdigit());
        let object = format!("{commit}^{{commit}}");
        let is_here = is_an_id
            && git
                .succeeds(["rev-parse", "--quiet", "--verify", &object])
                .unwrap_or(false);
        let mut args = vec!["rev-list", "--count", "HEAD", "--not", "--remotes"];
        if is_here {
            args.push(commit);
        }
        let count = git.line(args).ok();
        count.and_then(|count| count.parse().ok()).unwrap_or(0)
    }

    pub fn not_committed(&self, branch: &str) -> usize {
        if self.name_there() != Some(branch) {
            return 0;
        }
        let args = [
            "status",
            "--porcelain",
            "-z",
            "--no-renames",
            "--untracked-files=all",
        ];
        let status = Git::at(&self.folder).run(args).unwrap_or_default();
        nul_paths(&status).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(folder: &Path, args: &[&str]) -> String {
        let identity = ["-c", "user.name=Test", "-c", "user.email=test@example.com"];
        let all = identity.iter().chain(args);
        Git::at(folder).line(all).unwrap()
    }

    fn commit(folder: &Path, text: &str) -> String {
        git(folder, &["commit", "--quiet", "--allow-empty", "-m", text]);
        git(folder, &["rev-parse", "HEAD"])
    }

    #[test]
    fn a_checkout_knows_its_repositories_its_branch_and_what_is_only_here() {
        let place = tempfile::tempdir().unwrap();
        let (hub, folder) = (place.path().join("hub.git"), place.path().join("app"));
        std::fs::create_dir(&folder).unwrap();
        git(
            place.path(),
            &["init", "--quiet", "--bare", hub.to_str().unwrap()],
        );
        git(&folder, &["init", "--quiet", "-b", "polar/cache"]);
        let address = "git@github.com:acme/app.git";
        git(&folder, &["remote", "add", "origin", address]);
        git(
            &folder,
            &["remote", "add", "upstream", "https://github.com/Acme/App"],
        );
        git(
            &folder,
            &["remote", "add", "hub", &hub.display().to_string()],
        );
        let first = commit(&folder, "one");

        let checkout = Checkout::of(&folder).unwrap();
        let origin = Repository::new("github.com", "acme", "app").unwrap();
        assert_eq!(checkout.repositories, std::slice::from_ref(&origin));
        assert!(checkout.has(&origin));
        assert_eq!(checkout.branch.as_deref(), Some("polar/cache"));

        let mut elsewhere = checkout.clone();
        let own = Repository::new("git.acme.dev", "acme", "app").unwrap();
        elsewhere.repositories.push(own.clone());
        elsewhere.remotes[1].repository = own.clone();
        elsewhere.keep_hosts(|host| (host == "git.acme.dev").then_some(Site::GitLab));
        assert_eq!(elsewhere.repositories, [own.on(Site::GitLab)]);
        let [remote] = &elsewhere.remotes[..] else {
            panic!("{:?}", elsewhere.remotes);
        };
        assert_eq!(remote.repository.site(), Site::GitLab);

        let only_here = |commit: &str| checkout.not_pushed("polar/cache", commit);
        assert_eq!(only_here(&first), 0);
        assert_eq!(only_here(&"f".repeat(40)), 1);
        assert_eq!(only_here("--all"), 1);
        commit(&folder, "two");
        commit(&folder, "three");
        assert_eq!(only_here(&first), 2);
        assert_eq!(checkout.not_pushed("polar/other", &first), 0);

        git(&folder, &["push", "--quiet", "hub", "HEAD"]);
        assert_eq!(only_here(&first), 0);

        assert_eq!(checkout.not_committed("polar/cache"), 0);
        std::fs::create_dir(folder.join("new")).unwrap();
        for name in ["new/one.txt", "new/two.txt"] {
            std::fs::write(folder.join(name), "text").unwrap();
        }
        assert_eq!(checkout.not_committed("polar/cache"), 2);
        assert_eq!(checkout.not_committed("polar/other"), 0);
    }
}
