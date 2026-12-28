use serde::{Deserialize, Serialize};

use super::Start;
use crate::git::Git;

const SHORT_COMMIT: usize = 7;
const USUAL_BRANCHES: [&str; 2] = ["main", "master"];

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Base {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub commit: String,
}

impl Base {
    pub fn label(&self) -> &str {
        let short = || self.commit.get(..SHORT_COMMIT).unwrap_or(&self.commit);
        self.branch.as_deref().unwrap_or_else(short)
    }
}

pub(super) fn commit_of(git: &Git, name: &str) -> Option<String> {
    let commit = format!("{name}^{{commit}}");
    git.line(["rev-parse", "--verify", "--quiet", &commit]).ok()
}

pub(super) fn find(git: &Git, head: &str, start: Option<&Start>) -> Option<Base> {
    let (branch, mut left) = match start {
        Some(Start {
            branch: Some(branch),
            ..
        }) => (Some(branch.clone()), commits_of(git, branch, true)),
        _ => match default_branch(git) {
            Some(default) => {
                let is_here = checked_out(git).as_ref() == Some(&default);
                let commits = commits_of(git, &default, !is_here);
                let name = match is_here {
                    true => format!("origin/{default}"),
                    false => default,
                };
                (start.is_none().then_some(name), commits)
            }
            None => (None, Vec::new()),
        },
    };
    left.extend(start.and_then(|start| {
        let is_an_id = start.commit.bytes().all(|byte| byte.is_ascii_hexdigit());
        is_an_id.then(|| commit_of(git, &start.commit)).flatten()
    }));
    if left.is_empty() {
        return None;
    }
    let mut args = vec!["merge-base", head];
    args.extend(left.iter().map(String::as_str));
    let commit = git.line(args).ok()?;
    Some(Base { branch, commit })
}

fn commits_of(git: &Git, branch: &str, with_local: bool) -> Vec<String> {
    let local = format!("refs/heads/{branch}");
    let upstream = format!("{local}@{{upstream}}");
    let remote = format!("refs/remotes/origin/{branch}");
    let names = [with_local.then_some(local), Some(upstream), Some(remote)];
    let names = names.into_iter().flatten();
    names.filter_map(|name| commit_of(git, &name)).collect()
}

fn checked_out(git: &Git) -> Option<String> {
    git.line(["symbolic-ref", "--quiet", "--short", "HEAD"])
        .ok()
}

fn default_branch(git: &Git) -> Option<String> {
    let named = git.line(["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"]);
    let named = named.ok().and_then(|name| {
        let name = name.strip_prefix("refs/remotes/origin/")?;
        Some(name.to_owned())
    });
    let usual = || {
        let mut usual = USUAL_BRANCHES.into_iter();
        let found = usual.find(|branch| !commits_of(git, branch, true).is_empty());
        found.map(str::to_owned)
    };
    named.or_else(usual)
}

#[cfg(test)]
mod tests;
