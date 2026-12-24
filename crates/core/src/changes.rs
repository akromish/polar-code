mod patch;

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::files::{MAX_TEXT_BYTES, fenced_as};
use crate::git::Git;
use crate::thread::ThreadMeta;
use crate::worktree::{literally, nul_paths};

pub use patch::{Line, Mark};

const MOST_FILES: usize = 500;
const MOST_LINES: usize = 3_000;
const SHORT_COMMIT: usize = 7;
const USUAL_BRANCHES: [&str; 2] = ["main", "master"];
const PLAINLY: [&str; 7] = [
    "diff",
    "--no-ext-diff",
    "--no-textconv",
    "--no-color",
    "--no-relative",
    "--submodule=short",
    "--find-renames",
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    #[default]
    Branch,
    NotCommitted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Start {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub commit: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wanted {
    pub folder: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<Start>,
    pub side: Side,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Base {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub commit: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Added,
    Modified,
    Renamed,
    Deleted,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Count {
    pub added: usize,
    pub removed: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Diff {
    pub lines: Vec<Line>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub hidden: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Changed {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<String>,
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<Count>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<Diff>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Changes {
    pub root: PathBuf,
    pub side: Side,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<Base>,
    pub files: Vec<Changed>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub hidden: usize,
    pub total: Count,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    pub print: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<Changes>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unavailable {
    PutAway,
    NoFolder,
    NoRepository,
    Failed(String),
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

impl fmt::Display for Unavailable {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::PutAway => write!(
                formatter,
                "This chat's worktree was put away. Send a message to bring it back."
            ),
            Self::NoFolder => write!(formatter, "This chat's folder is not there."),
            Self::NoRepository => write!(formatter, "This chat's folder is not a git repository."),
            Self::Failed(reason) => write!(formatter, "The changes could not be read: {reason}"),
        }
    }
}

impl Wanted {
    pub fn of(meta: &ThreadMeta, side: Side, open: Vec<String>, known: Option<u64>) -> Self {
        let start = meta.worktree.as_ref().map(|worktree| Start {
            branch: worktree.from.clone(),
            commit: worktree.base.clone(),
        });
        Self {
            folder: meta.working_dir.clone(),
            start,
            side,
            open,
            known,
        }
    }
}

impl Base {
    pub fn label(&self) -> &str {
        let short = || self.commit.get(..SHORT_COMMIT).unwrap_or(&self.commit);
        self.branch.as_deref().unwrap_or_else(short)
    }
}

impl Changed {
    pub fn first_line(&self) -> Option<u32> {
        let mut lines = self.diff.as_ref()?.lines.iter();
        lines
            .find(|line| line.mark == Mark::Added)
            .and_then(|line| line.new)
    }

    pub fn why_no_lines(&self) -> &'static str {
        match (self.count, self.kind) {
            (None, _) => "This file is not text, or too large to show here.",
            (Some(_), Kind::Added) => "The new file is empty.",
            (Some(_), Kind::Deleted) => "The file was empty.",
            (Some(_), Kind::Renamed) => "Only its name changed.",
            (Some(_), Kind::Modified) => "Only its permissions changed.",
        }
    }

    pub fn quoted(&self, chosen: RangeInclusive<usize>) -> Option<String> {
        let start = *chosen.start();
        let lines = self.diff.as_ref()?.lines.get(chosen)?;
        let numbers = |of: fn(&Line) -> Option<u32>| {
            let mut found = lines.iter().filter_map(of);
            let first = found.next()?;
            Some((first, found.next_back().unwrap_or(first)))
        };
        let (what, (first, last)) = match numbers(|line| line.new) {
            Some(numbers) => ("line", numbers),
            None => ("removed line", numbers(|line| line.old)?),
        };
        let place = match first == last {
            true => format!("{what} {first}"),
            false => format!("{what}s {first} to {last}"),
        };
        let mut text = String::new();
        for (index, line) in (start..).zip(lines) {
            if line.follows_gap && index > start {
                text.push_str("@@\n");
            }
            text.push(line.mark.sign());
            text.push_str(&line.text);
            text.push('\n');
        }
        let fenced = fenced_as("diff", &text);
        Some(format!(
            "From the changes in `{}`, {place}:\n\n{fenced}",
            self.path
        ))
    }
}

pub fn look(wanted: &Wanted) -> Result<Seen, Unavailable> {
    if !wanted.folder.is_dir() {
        return Err(match wanted.start {
            Some(_) => Unavailable::PutAway,
            None => Unavailable::NoFolder,
        });
    }
    let git = Git::at(&wanted.folder);
    let failed = |error: anyhow::Error| Unavailable::Failed(format!("{error:#}"));
    let is_inside = git.succeeds(["rev-parse", "--is-inside-work-tree"]);
    if !is_inside.map_err(failed)? {
        return Err(Unavailable::NoRepository);
    }
    let changes = read(&git, wanted).map_err(failed)?;
    let mut hasher = DefaultHasher::new();
    changes.hash(&mut hasher);
    let print = hasher.finish();
    Ok(Seen {
        print,
        changes: (wanted.known != Some(print)).then_some(changes),
    })
}

fn read(git: &Git, wanted: &Wanted) -> Result<Changes> {
    let root = PathBuf::from(git.line(["rev-parse", "--show-toplevel"])?);
    let git = Git::at(&root);
    let head = commit_of(&git, "HEAD");
    let base = head
        .as_ref()
        .and_then(|head| base(&git, head, wanted.start.as_ref()));
    let (side, before) = match (&base, wanted.side) {
        (Some(base), Side::Branch) => (Side::Branch, base.commit.clone()),
        _ => (Side::NotCommitted, head.map_or_else(|| nothing(&git), Ok)?),
    };
    let mut args = PLAINLY.to_vec();
    args.extend(["--raw", "--numstat", "-z", &before, "--"]);
    let mut files = patch::files(&git.run(args)?).context("git's list was not understood")?;
    let others = git.run(["ls-files", "-z", "--others", "--exclude-standard"])?;
    for path in nul_paths(&others) {
        let path = path.to_string_lossy().into_owned();
        files.entry(path.clone()).or_insert(Changed {
            path,
            was: None,
            kind: Kind::Added,
            count: None,
            diff: None,
        });
    }
    let untracked: HashSet<_> = nul_paths(&others).map(Path::to_string_lossy).collect();
    let hidden = files.len().saturating_sub(MOST_FILES);
    let mut total = Count::default();
    let mut shown = Vec::new();
    for (index, mut file) in files.into_values().enumerate() {
        let is_open = wanted.open.contains(&file.path);
        if index < MOST_FILES && untracked.contains(file.path.as_str()) {
            if let Some(text) = text_of(&root.join(&file.path)) {
                let diff = patch::all_added(&text);
                file.count = Some(Count {
                    added: diff.len(),
                    removed: 0,
                });
                file.diff = is_open.then(|| cut(diff));
            }
        } else if index < MOST_FILES && is_open && file.count.is_some() {
            file.diff = Some(diff_of(&git, &before, &file)?);
        }
        if let Some(Count { added, removed }) = file.count {
            total.added += added;
            total.removed += removed;
        }
        if index < MOST_FILES {
            shown.push(file);
        }
    }
    Ok(Changes {
        root,
        side,
        base,
        files: shown,
        hidden,
        total,
    })
}

fn cut(mut lines: Vec<Line>) -> Diff {
    let hidden = lines.len().saturating_sub(MOST_LINES);
    lines.truncate(MOST_LINES);
    Diff { lines, hidden }
}

fn diff_of(git: &Git, before: &str, file: &Changed) -> Result<Diff> {
    let mut args: Vec<OsString> = PLAINLY.map(OsString::from).to_vec();
    let rest = ["--unified=3", "--inter-hunk-context=0", before, "--"];
    args.extend(rest.map(OsString::from));
    let paths = file.was.iter().chain([&file.path]);
    args.extend(paths.map(|path| literally(Path::new(path))));
    Ok(cut(patch::lines(&git.run(args)?)))
}

fn text_of(path: &Path) -> Option<String> {
    let details = path.symlink_metadata().ok()?;
    if details.is_symlink() {
        let target = fs::read_link(path).ok()?;
        return Some(target.to_string_lossy().into_owned());
    }
    if !details.is_file() || details.len() > MAX_TEXT_BYTES {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    (!bytes.contains(&0)).then(|| String::from_utf8_lossy(&bytes).into_owned())
}

fn commit_of(git: &Git, name: &str) -> Option<String> {
    let commit = format!("{name}^{{commit}}");
    git.line(["rev-parse", "--verify", "--quiet", &commit]).ok()
}

fn nothing(git: &Git) -> Result<String> {
    git.line(["hash-object", "-t", "tree", "/dev/null"])
}

fn base(git: &Git, head: &str, start: Option<&Start>) -> Option<Base> {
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

type Files = BTreeMap<String, Changed>;

#[cfg(test)]
mod tests;
