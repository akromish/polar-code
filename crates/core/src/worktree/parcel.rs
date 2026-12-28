use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use super::on_request::FromRequest;
use super::put_away::Start;
use super::removal::registrations;
use super::{Created, Source, Worktree, claim, complete, home_of, short_name, submodules};
use crate::git::{Cancel, Git};
use crate::message::as_base64;

const NEWEST_COMMITS: &str = "--max-count=2000";
const FIRST_COMMITS: &str = "--max-parents=0";
const MOST_BYTES: usize = 50 * 1024 * 1024;
const MOVING_REF: &str = "refs/polar-code/moving";
const NO_HOOKS: &str = "core.hooksPath=/dev/null";
const UNFINISHED: [(&str, &str); 6] = [
    ("MERGE_HEAD", "a merge"),
    ("CHERRY_PICK_HEAD", "a cherry-pick"),
    ("REVERT_HEAD", "a revert"),
    ("rebase-merge", "a rebase"),
    ("rebase-apply", "a rebase"),
    ("BISECT_LOG", "a bisect"),
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Carried {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub tip: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uncommitted: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle: Option<Bundle>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Bundle(#[serde(with = "as_base64")] Vec<u8>);

pub struct Unpacked {
    pub created: Created,
    repository: PathBuf,
    branch_was_at: Option<String>,
}

pub fn commits_in(folder: &Path) -> Result<Option<Vec<String>>> {
    let Ok(source) = Source::of(folder) else {
        return Ok(None);
    };
    let git = Git::at(&source.root);
    let everywhere = ["--branches", "--remotes", "--tags", "HEAD"];
    let list = |which: &'static str| git.line(["rev-list", which].into_iter().chain(everywhere));
    let (newest, first) = (list(NEWEST_COMMITS)?, list(FIRST_COMMITS)?);
    let mut commits: Vec<String> = newest.lines().map(str::to_owned).collect();
    commits.extend(first.lines().map(str::to_owned));
    commits.sort();
    commits.dedup();
    Ok(Some(commits))
}

pub fn history_of(folder: &Path, own: Option<&Worktree>) -> Result<Vec<String>> {
    let (root, tip) = match own.filter(|worktree| !worktree.is_there()) {
        Some(away) => {
            let tip = stands_at(away, &Git::at(&away.source))?.0;
            (away.source.clone(), tip)
        }
        None => match Source::of(folder) {
            Ok(source) => (source.root, source.commit),
            Err(_) => return Ok(Vec::new()),
        },
    };
    let git = Git::at(&root);
    let mut commits = git.line(["rev-list", NEWEST_COMMITS, &tip])?;
    commits.push('\n');
    commits.push_str(&git.line(["rev-list", FIRST_COMMITS, &tip])?);
    Ok(commits.lines().map(str::to_owned).collect())
}

pub fn repository_with(
    history: &[String],
    base: &Path,
    likely: &str,
    names: &[String],
) -> Option<String> {
    let newest_in = |name: &str| {
        let folder = base.join(name).canonicalize().ok()?;
        let source = Source::of(&folder).ok()?;
        if source.root.canonicalize().ok()? != folder {
            return None;
        }
        let shared = in_common(&Git::at(&source.root), history).ok()?;
        history.iter().position(|commit| shared.contains(commit))
    };
    if newest_in(likely).is_some() {
        return Some(likely.to_owned());
    }
    let others = names.iter().filter(|name| *name != likely);
    others
        .filter_map(|name| Some((newest_in(name)?, name)))
        .min()
        .map(|(_, name)| name.clone())
}

pub fn pack(folder: &Path, own: Option<&Worktree>, known: &[String]) -> Result<Carried> {
    let cancel = Cancel::default();
    if let Some(away) = own.filter(|worktree| !worktree.is_there()) {
        let git = Git::until_cancelled(&away.source, &cancel);
        let (tip, branch) = stands_at(away, &git)?;
        return bundled(&git, tip, branch, None, known);
    }
    let source = Source::of(folder)?;
    let git = Git::until_cancelled(&source.root, &cancel);
    refuse_what_cannot_move(&git)?;
    let uncommitted = uncommitted(&source.root, &cancel, &source.commit)?;
    let branch = own.and(source.branch);
    bundled(&git, source.commit, branch, uncommitted, known)
}

fn stands_at(away: &Worktree, git: &Git) -> Result<(String, Option<String>)> {
    let registered = away.registration(git)?;
    Ok(match away.start(git, registered.as_ref())? {
        Start::Branch(name) => {
            let commit = format!("refs/heads/{name}^{{commit}}");
            (git.line(["rev-parse", "--verify", &commit])?, Some(name))
        }
        Start::NewBranch { name, commit } => (commit, Some(name)),
        Start::Commit(commit) => (commit, None),
    })
}

fn refuse_what_cannot_move(git: &Git) -> Result<()> {
    for (file, what) in UNFINISHED {
        let path = git.line(["rev-parse", "--path-format=absolute", "--git-path", file])?;
        if Path::new(&path).symlink_metadata().is_ok() {
            bail!("{what} is not finished in its folder. Finish or abort it first");
        }
    }
    if !git.run(["ls-files", "--unmerged", "-z"])?.is_empty() {
        bail!("its folder has files with conflicts. Resolve them first");
    }
    let status = git.run([
        "status",
        "--porcelain=v2",
        "-z",
        "--untracked-files=no",
        "--ignore-submodules=none",
    ])?;
    let has_submodule_work = status
        .split(|byte| *byte == 0)
        .filter(|entry| entry.starts_with(b"1 ") || entry.starts_with(b"2 "))
        .filter_map(|entry| entry.split(|byte| *byte == b' ').nth(2))
        .any(|submodule| submodule.starts_with(b"S") && submodule != b"S...");
    if has_submodule_work {
        bail!("a submodule in its folder has changes, which cannot come along. Commit them first");
    }
    Ok(())
}

fn uncommitted(root: &Path, cancel: &Cancel, tip: &str) -> Result<Option<String>> {
    let git = Git::until_cancelled(root, cancel);
    let scratch = tempfile::tempdir()?;
    let index = scratch.path().join("index");
    let original = git.line(["rev-parse", "--path-format=absolute", "--git-path", "index"])?;
    if Path::new(&original).is_file() {
        fs::copy(&original, &index)?;
        let written_at = fs::metadata(&original)?.modified()?;
        fs::File::options()
            .write(true)
            .open(&index)?
            .set_modified(written_at)?;
    }
    let git = git.with("GIT_INDEX_FILE", &index);
    git.run(["-c", "core.safecrlf=false", "add", "--all"])
        .context("its uncommitted changes could not be read")?;
    let tree = git.line(["write-tree"])?;
    let committed = git.line(["rev-parse", "--verify", &format!("{tip}^{{tree}}")])?;
    if tree == committed {
        return Ok(None);
    }
    let known = submodules(&git, tip)?;
    for repository in submodules(&git, &tree)? {
        if !known.iter().any(|known| known.path == repository.path) {
            bail!(
                "{} is a repository of its own, which cannot come along. Move it out of the \
                 folder or ignore it first",
                repository.path.display()
            );
        }
    }
    git.line([
        "-c",
        "user.name=Polar Code",
        "-c",
        "user.email=polar-code@localhost",
        "commit-tree",
        "--no-gpg-sign",
        "-p",
        tip,
        "-m",
        "Uncommitted changes",
        &tree,
    ])
    .map(Some)
}

fn bundled(
    git: &Git,
    tip: String,
    branch: Option<String>,
    uncommitted: Option<String>,
    known: &[String],
) -> Result<Carried> {
    let shared = in_common(git, known)?;
    if shared.is_empty() {
        bail!("the folder of that name on the other machine is another repository");
    }
    let wanted = uncommitted.as_ref().unwrap_or(&tip);
    let without = |args: &[&str]| {
        let mut args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        args.push("--not".to_owned());
        args.extend(shared.iter().cloned());
        args
    };
    let missing = git.line(without(&["rev-list", "--count", wanted]))?;
    let bundle = match missing == "0" {
        true => None,
        false => {
            let name = format!("{MOVING_REF}/{}", uuid::Uuid::now_v7());
            git.run(["update-ref", &name, wanted])?;
            let bundle = git.run(without(&["bundle", "create", "--quiet", "-", &name]));
            git.run(["update-ref", "-d", &name])?;
            Some(Bundle(bundle?))
        }
    };
    if let Some(Bundle(bytes)) = &bundle
        && bytes.len() > MOST_BYTES
    {
        let megabytes = |bytes: usize| bytes.div_ceil(1024 * 1024);
        bail!(
            "its work is {} MB that the other machine does not have, and {} MB can move at once. \
             Push its branch, and fetch it there first",
            megabytes(bytes.len()),
            megabytes(MOST_BYTES)
        );
    }
    Ok(Carried {
        branch,
        tip,
        uncommitted,
        bundle,
    })
}

fn in_common(git: &Git, known: &[String]) -> Result<Vec<String>> {
    let known: Vec<&str> = known
        .iter()
        .map(String::as_str)
        .filter(|commit| is_commit_id(commit))
        .collect();
    if known.is_empty() {
        return Ok(Vec::new());
    }
    let look = ["rev-list", "--ignore-missing", "--no-walk"];
    let found = git.line(look.into_iter().chain(known))?;
    Ok(found.lines().map(str::to_owned).collect())
}

fn is_commit_id(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub fn unpack(
    carried: &Carried,
    folder: &Path,
    title: &str,
    named: &[PathBuf],
    request: Option<&FromRequest>,
) -> Result<Unpacked> {
    let mut commits = std::iter::once(&carried.tip).chain(&carried.uncommitted);
    if !commits.all(|commit| is_commit_id(commit)) {
        bail!("what arrived does not name its commits");
    }
    let cancel = Cancel::default();
    let source = Source::of(folder)?;
    let git = Git::until_cancelled(&source.root, &cancel);
    if let Some(Bundle(bytes)) = &carried.bundle {
        let file = tempfile::NamedTempFile::new()?;
        fs::write(file.path(), bytes)?;
        git.run([
            OsStr::new("bundle"),
            OsStr::new("unbundle"),
            file.path().as_os_str(),
        ])
        .context("the commits could not be added to the repository")?;
    }
    if let Some(uncommitted) = &carried.uncommitted
        && git.line(["rev-parse", "--verify", &format!("{uncommitted}^")])? != carried.tip
    {
        bail!("the uncommitted changes that arrived belong to another commit");
    }
    let source = Source {
        commit: git.line([
            "rev-parse",
            "--verify",
            &format!("{}^{{commit}}", carried.tip),
        ])?,
        ..source
    };
    let request = request.map(|request| request.known_in(&source.root));
    let request = request.transpose()?;
    let kept = match &carried.branch {
        Some(branch) => keep_branch(&git, &source, branch, named, request.as_ref())?,
        None => None,
    };
    let (worktree, branch_was_at) = match kept {
        Some(kept) => kept,
        None => (claim(&git, &source, title, named)?, None),
    };
    let worktree = Worktree {
        request: request.map(Box::new),
        ..worktree
    };
    let mut unpacked = Unpacked {
        repository: source.root.clone(),
        branch_was_at,
        created: Created {
            working_dir: worktree.path.join(&source.inside),
            worktree,
            problems: Vec::new(),
            goes_with_chat: true,
        },
    };
    match unpacked.fill(&git, carried, &cancel) {
        Ok(problems) => {
            unpacked.created.problems = problems;
            Ok(unpacked)
        }
        Err(error) => {
            unpacked.undo();
            Err(error)
        }
    }
}

type Kept = Option<(Worktree, Option<String>)>;

fn keep_branch(
    git: &Git,
    source: &Source,
    branch: &str,
    named: &[PathBuf],
    request: Option<&FromRequest>,
) -> Result<Kept> {
    if !git.succeeds(["check-ref-format", "--branch", branch])? {
        return Ok(None);
    }
    let name = format!("refs/heads/{branch}");
    let exists = git.succeeds(["show-ref", "--verify", "--quiet", "--", &name])?;
    let was_at = match exists {
        false => {
            let made = git.run(["branch", "--no-track", "--", branch, &source.commit]);
            if made.is_err() {
                return Ok(None);
            }
            None
        }
        true => {
            let in_use = registrations(git)?
                .iter()
                .any(|other| other.branch.as_ref() == Some(&name));
            let old = git.line(["rev-parse", "--verify", &name])?;
            let goes_on = ["merge-base", "--is-ancestor", &old, &source.commit];
            let is_another = request.is_some_and(|request| !request.is_on(git, branch));
            if in_use || is_another || !git.succeeds(goes_on)? {
                return Ok(None);
            }
            git.run(["update-ref", &name, &source.commit, &old])?;
            Some(old)
        }
    };
    let home = home_of(source)?;
    let short = short_name(branch.rsplit('/').next().unwrap_or(branch));
    let path = (1..)
        .map(|number| match number {
            1 => home.join(&short),
            _ => home.join(format!("{short}-{number}")),
        })
        .find(|path| !named.contains(path) && path.symlink_metadata().is_err())
        .context("no name is free")?;
    let worktree = Worktree {
        path,
        source: source.repository.clone(),
        branch: branch.to_owned(),
        base: source.commit.clone(),
        from: source.branch.clone(),
        left_at: None,
        merged: None,
        request: None,
    };
    Ok(Some((worktree, was_at)))
}

impl Unpacked {
    pub fn worktree_begun_with(&self, own: &Worktree) -> Worktree {
        let landed = self.created.worktree.clone();
        let git = Git::at(&self.repository);
        let is_part = ["merge-base", "--is-ancestor", &own.base, &landed.base];
        if !is_commit_id(&own.base) || !git.succeeds(is_part).unwrap_or(false) {
            return landed;
        }
        Worktree {
            base: own.base.clone(),
            from: own.from.clone(),
            merged: own.merged.clone(),
            ..landed
        }
    }

    fn fill(&self, git: &Git, carried: &Carried, cancel: &Cancel) -> Result<Vec<String>> {
        let worktree = &self.created.worktree;
        worktree.mark_branch(git)?;
        if let Some(home) = worktree.path.parent() {
            fs::create_dir_all(home)?;
        }
        let add: [OsString; 7] = [
            "-c".into(),
            NO_HOOKS.into(),
            "worktree".into(),
            "add".into(),
            "--".into(),
            worktree.path.clone().into(),
            worktree.branch.clone().into(),
        ];
        git.run(add).context("The worktree could not be made")?;
        if let Some(uncommitted) = &carried.uncommitted {
            let inside = Git::until_cancelled(&worktree.path, cancel);
            inside
                .run(["-c", NO_HOOKS, "read-tree", "--reset", "-u", uncommitted])
                .and_then(|_| inside.run(["-c", NO_HOOKS, "reset", "--quiet", "--mixed"]))
                .context("The uncommitted changes could not be put back")?;
        }
        complete(&self.repository, worktree, cancel)
    }

    pub fn undo(&self) {
        let worktree = &self.created.worktree;
        let Some(old) = &self.branch_was_at else {
            return worktree.undo(&worktree.base);
        };
        worktree.clear();
        let name = format!("refs/heads/{}", worktree.branch);
        Git::at(&self.repository)
            .run(["update-ref", &name, old, &worktree.base])
            .ok();
        worktree.remove_empty_folders();
    }
}
