use anyhow::{Context, Result};

use super::{SHORT_COMMIT, Source};
use crate::git::{Cancel, Git};

const HEADS: &str = "refs/heads/";
const REMOTES: &str = "refs/remotes/";

struct Upstream {
    remote: String,
    branch: String,
    tracked: String,
}

impl Upstream {
    fn of(git: &Git, branch: &str) -> Option<Self> {
        let own = format!("{HEADS}{branch}");
        let format =
            "--format=%(refname)%09%(upstream)%09%(upstream:remotename)%09%(upstream:remoteref)";
        let listed = git.line(["for-each-ref", format, &own]).ok()?;
        listed.lines().find_map(|line| {
            let mut parts = line.split('\t');
            if parts.next()? != own {
                return None;
            }
            let upstream = Self {
                tracked: parts.next()?.to_owned(),
                remote: parts.next()?.to_owned(),
                branch: parts.next()?.to_owned(),
            };
            let is_elsewhere =
                upstream.tracked.starts_with(REMOTES) && upstream.branch.starts_with(HEADS);
            is_elsewhere.then_some(upstream)
        })
    }

    fn name(&self) -> &str {
        self.tracked.strip_prefix(REMOTES).unwrap_or(&self.tracked)
    }

    fn fetch(&self, git: &Git) -> Result<()> {
        git.run([
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-recurse-submodules",
            "--",
            &self.remote,
            &format!("+{}:{}", self.branch, self.tracked),
        ])?;
        Ok(())
    }
}

impl Source {
    pub(super) fn catch_up(&mut self, cancel: &Cancel) -> Result<Option<String>> {
        let git = Git::until_cancelled(&self.root, cancel).within_patience();
        let upstream = self.branch.as_ref();
        let Some(upstream) = upstream.and_then(|branch| Upstream::of(&git, branch)) else {
            return Ok(None);
        };
        let fetched = upstream.fetch(&git);
        cancel.check()?;
        let moved = self.move_to(&git, &upstream);
        cancel.check()?;
        let name = upstream.name();
        Ok(match (fetched, moved) {
            (Err(error), _) => Some(format!(
                "The worktree may be out of date, because {name} could not be fetched. {error:#}"
            )),
            (Ok(()), Err(error)) => Some(format!(
                "The worktree starts at {} and not at the latest {name}. {error:#}",
                self.commit.get(..SHORT_COMMIT).unwrap_or(&self.commit)
            )),
            (Ok(()), Ok(())) => None,
        })
    }

    fn move_to(&mut self, git: &Git, upstream: &Upstream) -> Result<()> {
        let tip = git.line([
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{}^{{commit}}", upstream.tracked),
        ])?;
        let is_within =
            |one: &str, other: &str| git.succeeds(["merge-base", "--is-ancestor", one, other]);
        if is_within(&tip, &self.commit)? {
            return Ok(());
        }
        if !is_within(&self.commit, &tip)? {
            anyhow::bail!("The branch here has commits that are not there.");
        }
        let inside = self
            .inside
            .to_str()
            .context("Its folder has no plain name.")?;
        if !inside.is_empty()
            && !git.succeeds([
                "cat-file",
                "-e",
                &format!("{tip}:{}", inside.trim_end_matches('/')),
            ])?
        {
            anyhow::bail!("The folder {inside} is not in it.");
        }
        self.commit = tip;
        Ok(())
    }
}
