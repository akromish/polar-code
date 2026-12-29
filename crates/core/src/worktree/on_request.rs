use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use super::{Created, Source, Worktree, fill, home_of, short_name};
use crate::git::{Cancel, Git};
use crate::pulls::{Checkout, PullStart, Repository, request_branch_setting};

const FETCHED: &str = "refs/polar-code/requests";
const HEADS: &str = "refs/heads/";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FromRequest {
    pub repository: Repository,
    pub branch: String,
    pub commit: String,
    pub remote: String,
    pub reads: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Repository>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_from_a_fork: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_push: bool,
}

struct Fetched {
    commit: String,
    base: String,
}

pub(super) fn create(
    folder: &Path,
    start: &PullStart,
    named: &[PathBuf],
    cancel: &Cancel,
) -> Result<Created> {
    let source = Source::of(folder)?;
    let git = Git::until_cancelled(&source.root, cancel);
    let checkout = Checkout::of(&source.root)?;
    let remote = checkout.remote_for(&start.repository).with_context(|| {
        let name = source.root.file_name().unwrap_or_default();
        let name = name.to_string_lossy();
        format!("{name} has no remote for {}", start.repository)
    })?;
    let kept = format!("{FETCHED}/{}", start.number);
    let fetched = fetch(&git, start, remote, &kept)
        .with_context(|| format!("{} could not be fetched", start.numbered()));
    let claimed = fetched.and_then(|fetched| {
        let worktree = claim(&git, &source, start, remote, named, &fetched)?;
        Ok((worktree, fetched.commit))
    });
    Git::at(&source.root).run(["update-ref", "-d", &kept]).ok();
    let (worktree, commit) = claimed?;
    let filled = worktree.mark_branch(&git).and_then(|()| {
        let problems = fill(&worktree.careful(git), &source, &worktree, cancel)?;
        cancel.check()?;
        Ok(problems)
    });
    match filled {
        Ok(problems) => Ok(Created {
            working_dir: worktree.path.join(&source.inside),
            worktree,
            problems,
            goes_with_chat: true,
        }),
        Err(error) => {
            worktree.undo(&commit);
            Err(error)
        }
    }
}

fn fetch(git: &Git, start: &PullStart, remote: &str, kept: &str) -> Result<Fetched> {
    let tracked = |branch: &str| format!("refs/remotes/{remote}/{branch}");
    let updated = |branch: &str| format!("+{HEADS}{branch}:{}", tracked(branch));
    let mut args = vec![
        "fetch".to_owned(),
        "--quiet".into(),
        "--no-tags".into(),
        "--no-recurse-submodules".into(),
        remote.into(),
        format!("+{}:{kept}", start.head()),
        updated(&start.base),
    ];
    if !start.is_from_a_fork() {
        args.push(updated(&start.branch));
    }
    git.run(args)?;
    let commit = git.line(["rev-parse", "--verify", &format!("{kept}^{{commit}}")])?;
    let base = git.line(["merge-base", &commit, &tracked(&start.base)]);
    Ok(Fetched {
        base: base.unwrap_or_else(|_| commit.clone()),
        commit,
    })
}

fn branch_for(git: &Git, start: &PullStart) -> Result<String> {
    let refs = git.line(["for-each-ref", "--format=%(refname)", HEADS])?;
    let taken: Vec<String> = refs
        .lines()
        .filter_map(|name| name.strip_prefix(HEADS))
        .map(str::to_lowercase)
        .collect();
    let is_free = |name: &str| {
        let name = name.to_lowercase();
        let is_within = |one: &str, other: &str| {
            let rest = one.strip_prefix(other);
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        !taken
            .iter()
            .any(|taken| is_within(taken, &name) || is_within(&name, taken))
    };
    let number = start.number;
    let own = (start.branch != start.base).then(|| start.branch.clone());
    let numbered = [
        format!("{}-{number}", start.branch),
        format!("pull-{number}"),
    ];
    let more = (2..).map(|again| format!("pull-{number}-{again}"));
    for name in own.into_iter().chain(numbered).chain(more) {
        let is_a_name = !name.starts_with('-')
            && git.succeeds(["check-ref-format", &format!("{HEADS}{name}")])?;
        if is_a_name && is_free(&name) {
            return Ok(name);
        }
    }
    anyhow::bail!("no name is free")
}

fn claim(
    git: &Git,
    source: &Source,
    start: &PullStart,
    remote: &str,
    named: &[PathBuf],
    fetched: &Fetched,
) -> Result<Worktree> {
    let home = home_of(source)?;
    let name = short_name(&format!("{} {}", start.number, start.title));
    let path = (1..)
        .map(|number| match number {
            1 => home.join(&name),
            _ => home.join(format!("{name}-{number}")),
        })
        .find(|path| !named.contains(path) && path.symlink_metadata().is_err())
        .context("no name is free")?;
    let branch = branch_for(git, start)?;
    git.run(["branch", "--no-track", "--", &branch, &fetched.commit])?;
    Ok(Worktree {
        path,
        source: source.repository.clone(),
        branch,
        base: fetched.base.clone(),
        from: Some(start.base.clone()),
        left_at: None,
        merged: None,
        request: Some(Box::new(FromRequest {
            repository: start.repository.clone(),
            branch: start.branch.clone(),
            commit: fetched.commit.clone(),
            remote: remote.to_owned(),
            reads: start.head(),
            from: start.from.clone(),
            is_from_a_fork: start.is_from_a_fork(),
            can_push: start.can_push,
        })),
    })
}

fn address_of(remote: &str, repository: &Repository) -> Option<String> {
    let known = Repository::of_remote(remote)?;
    let (before, after) = remote.rsplit_once(&known.path())?;
    Some(format!("{before}{}{after}", repository.path()))
}

fn is_a_ref(git: &Git, name: &str) -> Result<bool> {
    Ok(name.starts_with("refs/") && git.succeeds(["check-ref-format", name])?)
}

impl FromRequest {
    pub(super) fn known_in(&self, root: &Path) -> Result<Self> {
        let git = Git::at(root);
        let there = format!("{HEADS}{}", self.branch);
        if !is_a_ref(&git, &self.reads)? || !is_a_ref(&git, &there)? {
            bail!("what arrived does not name its request");
        }
        let checkout = Checkout::of(root)?;
        let remote = checkout.remote_for(&self.repository);
        let elsewhere = || format!("https://{}.git", self.repository);
        Ok(Self {
            remote: remote.map_or_else(elsewhere, str::to_owned),
            ..self.clone()
        })
    }

    pub(super) fn is_on(&self, git: &Git, branch: &str) -> bool {
        let marked = git.line([
            "config",
            "--local",
            "--get",
            &request_branch_setting(branch),
        ]);
        marked.is_ok_and(|marked| marked == self.branch)
    }

    fn pushes_to(&self, git: &Git) -> Result<(String, String)> {
        let fork = self.from.as_ref().filter(|_| self.is_from_a_fork);
        if !self.can_push || (self.is_from_a_fork && fork.is_none()) {
            return Ok((self.remote.clone(), self.reads.clone()));
        }
        let there = format!("{HEADS}{}", self.branch);
        let Some(fork) = fork else {
            return Ok((self.remote.clone(), there));
        };
        let url = format!("remote.{}.url", self.remote);
        let url = git.line(["config", "--get", &url]);
        let address = address_of(url.as_deref().unwrap_or(&self.remote), fork);
        let address = address.unwrap_or_else(|| format!("https://{fork}.git"));
        Ok((address, there))
    }
}

impl Worktree {
    pub fn is_from_a_fork(&self) -> bool {
        let request = self.request.as_ref();
        request.is_some_and(|request| request.is_from_a_fork)
    }

    pub(crate) fn name_there(&self) -> &str {
        let request = self.request.as_ref();
        request.map_or(&self.branch, |request| &request.branch)
    }

    pub(super) fn careful(&self, git: Git) -> Git {
        match self.is_from_a_fork() {
            true => git
                .with("GIT_CONFIG_COUNT", "1")
                .with("GIT_CONFIG_KEY_0", "core.hooksPath")
                .with("GIT_CONFIG_VALUE_0", "/dev/null"),
            false => git,
        }
    }

    pub(super) fn mark_branch(&self, git: &Git) -> Result<()> {
        let Some(request) = &self.request else {
            return Ok(());
        };
        let (remote, merge) = request.pushes_to(git)?;
        let branch = &self.branch;
        for (name, value) in [
            (format!("branch.{branch}.remote"), &remote),
            (format!("branch.{branch}.merge"), &merge),
            (request_branch_setting(branch), &request.branch),
        ] {
            git.run(["config", "--local", &name, value])?;
        }
        Ok(())
    }
}
