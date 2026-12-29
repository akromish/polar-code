mod on_request;
pub mod parcel;
mod put_away;
mod removal;
mod upstream;

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::symlink;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::carry::{self, Carried};
use crate::git::{Cancel, Git};
use crate::paths;
use crate::pulls::{Checkout, PullStart, Repository};
use crate::store::ThreadStore;

pub use on_request::FromRequest;
pub use put_away::{LeftAt, due, holder};
pub use removal::{Fate, SetAside, finish_removals};

const FOLDER: &str = ".polar-code/worktrees";
pub(crate) const BRANCH_PREFIX: &str = "polar";
const UNNAMED: &str = "chat";
const LONGEST_NAME: usize = 40;
const SHORT_COMMIT: usize = 7;
const MERGED: &str = "refs/polar-code/merged/";

pub const INCLUDE_FILE: &str = ".worktreeinclude";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Worktree {
    pub path: PathBuf,
    pub source: PathBuf,
    pub branch: String,
    pub base: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_at: Option<LeftAt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<Box<FromRequest>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    root: PathBuf,
    repository: PathBuf,
    inside: PathBuf,
    commit: String,
    branch: Option<String>,
    has_changes: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    repositories: Vec<Repository>,
}

#[derive(Debug)]
pub struct Created {
    pub worktree: Worktree,
    pub working_dir: PathBuf,
    pub problems: Vec<String>,
    pub goes_with_chat: bool,
}

impl Created {
    pub fn left_over(self) -> Option<Worktree> {
        self.goes_with_chat.then_some(self.worktree)
    }
}

#[derive(Debug, Clone)]
pub struct Order {
    work: Work,
    cancel: Cancel,
}

#[derive(Debug, Clone)]
pub(crate) enum Work {
    Make {
        folder: PathBuf,
        title: String,
        chats: ThreadStore,
        carried: Option<Carried>,
        starts_on: Option<Box<PullStart>>,
    },
    BringBack {
        worktree: Worktree,
        working_dir: PathBuf,
        is_own: bool,
    },
}

impl Order {
    pub(crate) fn new(work: Work, cancel: Cancel) -> Self {
        Self { work, cancel }
    }

    pub fn carry_out(self) -> Result<Created> {
        match self.work {
            Work::Make {
                folder,
                title,
                chats,
                carried,
                starts_on,
            } => {
                let named = chats.list()?.into_iter().filter_map(|chat| chat.worktree);
                let named: Vec<PathBuf> = named.map(|worktree| worktree.path).collect();
                let made = match &starts_on {
                    Some(start) => on_request::create(&folder, start, &named, &self.cancel)?,
                    None => create(&folder, &title, &named, carried.as_ref(), &self.cancel)?,
                };
                if self.cancel.is_cancelled() {
                    made.worktree.remove()?;
                }
                self.cancel.check()?;
                Ok(made)
            }
            Work::BringBack {
                worktree,
                working_dir,
                is_own,
            } => {
                let problems = worktree
                    .bring_back(&self.cancel)
                    .with_context(|| worktree.gone_from())?;
                Ok(Created {
                    worktree: Worktree {
                        left_at: None,
                        ..worktree
                    },
                    working_dir,
                    problems,
                    goes_with_chat: is_own,
                })
            }
        }
    }
}

impl Source {
    pub fn of(folder: &Path) -> Result<Self> {
        let git = Git::at(folder);
        let root = PathBuf::from(git.line(["rev-parse", "--show-toplevel"])?);
        let inside = PathBuf::from(git.line(["rev-parse", "--show-prefix"])?);
        let commit = git
            .line(["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
            .context("the repository has no commit yet")?;
        if !inside.as_os_str().is_empty()
            && !git.succeeds(["rev-parse", "--verify", "--quiet", "HEAD:./"])?
        {
            bail!(
                "{} is not part of the git repository around it",
                paths::abbreviate_home(folder)
            );
        }
        let branch = git
            .line(["symbolic-ref", "--quiet", "--short", "HEAD"])
            .ok();
        let changes = git.run(["status", "--porcelain", "-z", "--untracked-files=normal"])?;
        let checkout = Checkout::of(&root);
        Ok(Self {
            repository: main_checkout(&git)?.unwrap_or_else(|| root.clone()),
            root,
            inside,
            commit,
            branch,
            has_changes: !changes.is_empty(),
            repositories: checkout.map_or(Vec::new(), |checkout| checkout.repositories),
        })
    }

    pub fn has(&self, repository: &Repository) -> bool {
        let mut known = self.repositories.iter();
        known.any(|known| known.is_same(repository))
    }

    pub fn has_changes(&self) -> bool {
        self.has_changes
    }

    pub fn starts_from(&self) -> &str {
        match &self.branch {
            Some(branch) => branch,
            None => self.commit.get(..SHORT_COMMIT).unwrap_or(&self.commit),
        }
    }
}

fn main_checkout(git: &Git) -> Result<Option<PathBuf>> {
    let folders = git.line([
        "rev-parse",
        "--path-format=absolute",
        "--git-dir",
        "--git-common-dir",
    ])?;
    let mut folders = folders.lines();
    if folders.next() == folders.next() {
        return Ok(None);
    }
    let main = removal::registrations(git)?.into_iter().next();
    Ok(main
        .map(|main| main.path)
        .filter(|path| path.join(".git").symlink_metadata().is_ok()))
}

pub fn create(
    folder: &Path,
    title: &str,
    named: &[PathBuf],
    carried: Option<&Carried>,
    cancel: &Cancel,
) -> Result<Created> {
    let mut source = Source::of(folder)?;
    let git = Git::until_cancelled(&source.root, cancel);
    let out_of_date = match carried {
        Some(carried) => {
            source.commit = carried.arrived(&git)?;
            source.branch = None;
            None
        }
        None => source.catch_up(cancel)?,
    };
    let worktree = claim(&git, &source, title, named)?;
    let filled = fill(&git, &source, &worktree, cancel).and_then(|problems| {
        if let Some(changes) = carried.and_then(|carried| carried.changes.as_deref()) {
            carry::put_changes(&Git::until_cancelled(&worktree.path, cancel), changes)?;
        }
        cancel.check()?;
        Ok(problems)
    });
    match filled {
        Ok(mut problems) => {
            if let Some(carried) = carried {
                carried.forget(&source.root);
            }
            problems.splice(..0, out_of_date);
            Ok(Created {
                working_dir: worktree.path.join(&source.inside),
                worktree,
                problems,
                goes_with_chat: true,
            })
        }
        Err(error) => {
            worktree.undo(&source.commit);
            Err(error)
        }
    }
}

fn home_of(source: &Source) -> Result<PathBuf> {
    source
        .repository
        .parent()
        .zip(source.repository.file_name())
        .map(|(parent, name)| parent.join(FOLDER).join(name))
        .context("a repository at the top of a disk cannot have a worktree beside it")
}

fn claim(git: &Git, source: &Source, title: &str, named: &[PathBuf]) -> Result<Worktree> {
    let home = home_of(source)?;
    let name = short_name(title);
    let mut last_error = None;
    for _ in 0..3 {
        let refs = git.line(["for-each-ref", "--format=%(refname)"])?;
        let taken = Taken::new(&refs);
        let (branch, path) = (1..)
            .map(|number| match number {
                1 => name.clone(),
                _ => format!("{name}-{number}"),
            })
            .map(|name| (taken.branch_for(&name), home.join(name)))
            .find(|(branch, path)| {
                !taken.has(branch) && !named.contains(path) && path.symlink_metadata().is_err()
            })
            .context("no name is free")?;
        match git.run(["branch", "--no-track", "--", &branch, &source.commit]) {
            Ok(_) => {
                return Ok(Worktree {
                    path,
                    source: source.repository.clone(),
                    branch,
                    base: source.commit.clone(),
                    from: source.branch.clone(),
                    left_at: None,
                    merged: None,
                    request: None,
                });
            }
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.context("no branch could be made")?)
}

fn fill(git: &Git, source: &Source, worktree: &Worktree, cancel: &Cancel) -> Result<Vec<String>> {
    if let Some(home) = worktree.path.parent() {
        fs::create_dir_all(home).with_context(|| {
            format!(
                "The worktree's folder could not be made at {}",
                paths::abbreviate_home(home)
            )
        })?;
    }
    git.run([
        OsStr::new("worktree"),
        OsStr::new("add"),
        OsStr::new("--"),
        worktree.path.as_os_str(),
        OsStr::new(&worktree.branch),
    ])
    .context("The worktree could not be made")?;
    complete(&source.root, worktree, cancel)
}

fn complete(original: &Path, worktree: &Worktree, cancel: &Cancel) -> Result<Vec<String>> {
    let mut problems = Vec::new();
    if let Err(error) = fetch_submodules(original, worktree, cancel) {
        cancel.check()?;
        problems.push(format!(
            "The worktree's submodules are not complete. {error:#}"
        ));
    }
    if worktree.is_from_a_fork() {
        if original.join(INCLUDE_FILE).is_file() {
            problems.push(format!(
                "The files in {INCLUDE_FILE} were not copied, because the request comes from a \
                 fork."
            ));
        }
        return Ok(problems);
    }
    if let Err(error) = copy_included(original, &worktree.path, cancel) {
        cancel.check()?;
        problems.push(format!(
            "Not everything in {INCLUDE_FILE} was copied. {error:#}"
        ));
    }
    Ok(problems)
}

fn fetch_submodules(original: &Path, worktree: &Worktree, cancel: &Cancel) -> Result<()> {
    let git = worktree.careful(Git::until_cancelled(&worktree.path, cancel));
    let mut in_use = submodules(&git, "HEAD")?;
    in_use.retain(|submodule| {
        let checkout = original.join(&submodule.path);
        checkout.join(".git").symlink_metadata().is_ok()
    });
    if in_use.is_empty() {
        return Ok(());
    }
    let names = submodule_names(&git).unwrap_or_default();
    for submodule in &in_use {
        if let Some(name) = names.get(&submodule.path) {
            clone_from_original(&git, original, worktree, &submodule.path, name)?;
        }
    }
    let mut args: Vec<OsString> = ["submodule", "update", "--init", "--recursive", "--"]
        .map(OsString::from)
        .to_vec();
    args.extend(in_use.iter().map(|submodule| literally(&submodule.path)));
    git.run(args)?;
    Ok(())
}

fn clone_from_original(
    git: &Git,
    original: &Path,
    worktree: &Worktree,
    path: &Path,
    name: &OsStr,
) -> Result<()> {
    let original = original.join(path);
    let Ok(remote) = Git::at(&original).line(["config", "--get", "remote.origin.url"]) else {
        return Ok(());
    };
    let mut from_original = OsString::from("submodule.");
    from_original.push(name);
    from_original.push(".url=");
    from_original.push(&original);
    git.run([
        OsStr::new("-c"),
        OsStr::new("protocol.file.allow=always"),
        OsStr::new("-c"),
        &from_original,
        OsStr::new("submodule"),
        OsStr::new("update"),
        OsStr::new("--init"),
        OsStr::new("--"),
        &literally(path),
    ])
    .ok();
    let copy = worktree.path.join(path);
    if copy.join(".git").symlink_metadata().is_ok() {
        Git::at(&copy).run(["remote", "set-url", "origin", &remote])?;
    }
    Ok(())
}

fn literally(path: &Path) -> OsString {
    let mut literally = OsString::from(":(literal)");
    literally.push(path);
    literally
}

fn submodule_names(git: &Git) -> Result<HashMap<PathBuf, OsString>> {
    let paths = git.run([
        "config",
        "-z",
        "--file",
        ".gitmodules",
        "--get-regexp",
        r"^submodule\..*\.path$",
    ])?;
    Ok(paths
        .split(|byte| *byte == 0)
        .filter_map(|entry| {
            let line = entry.iter().position(|byte| *byte == b'\n')?;
            let name = entry[..line]
                .strip_prefix(b"submodule.")?
                .strip_suffix(b".path")?;
            Some((
                PathBuf::from(OsStr::from_bytes(&entry[line + 1..])),
                OsStr::from_bytes(name).to_owned(),
            ))
        })
        .collect())
}

fn copy_included(from: &Path, to: &Path, cancel: &Cancel) -> Result<()> {
    let mut failed = None;
    for file in included(from, cancel)? {
        cancel.check()?;
        if let Err(error) = copy_into(from, to, &file) {
            failed = failed.or(Some(error.context(file.display().to_string())));
        }
    }
    failed.map_or(Ok(()), Err)
}

pub(crate) fn included(from: &Path, cancel: &Cancel) -> Result<Vec<PathBuf>> {
    let list = from.join(INCLUDE_FILE);
    if !list.is_file() {
        return Ok(Vec::new());
    }
    let git = Git::until_cancelled(from, cancel);
    let mut patterns = OsString::from("--exclude-from=");
    patterns.push(&list);
    let wanted = git.run([
        OsStr::new("ls-files"),
        OsStr::new("-z"),
        OsStr::new("--others"),
        OsStr::new("--ignored"),
        &patterns,
    ])?;
    let not_ignored = git.run(["ls-files", "-z", "--others", "--exclude-standard"])?;
    let not_ignored: HashSet<&Path> = nul_paths(&not_ignored).collect();
    Ok(nul_paths(&wanted)
        .filter(|file| !not_ignored.contains(file))
        .filter(|file| !file.as_os_str().as_bytes().ends_with(b"/"))
        .map(Path::to_owned)
        .collect())
}

fn copy_into(from: &Path, to: &Path, file: &Path) -> Result<()> {
    let mut place = to.to_owned();
    let folders = file.parent().unwrap_or(Path::new(""));
    for part in folders.components() {
        let Component::Normal(part) = part else {
            bail!("it is outside the repository");
        };
        place.push(part);
        match place.symlink_metadata() {
            Ok(found) if found.is_dir() => {}
            Ok(_) => bail!("{} is not a folder there", place.display()),
            Err(_) => fs::create_dir(&place)?,
        }
    }
    let (original, copy) = (from.join(file), to.join(file));
    if copy.symlink_metadata().is_ok() {
        return Ok(());
    }
    match original.symlink_metadata()?.is_symlink() {
        true => symlink(fs::read_link(&original)?, &copy)?,
        false => {
            fs::copy(&original, &copy)?;
        }
    }
    Ok(())
}

struct Submodule {
    path: PathBuf,
    commit: String,
}

fn submodules(git: &Git, tree: &str) -> Result<Vec<Submodule>> {
    let tree = git.run(["ls-tree", "-r", "-z", "--full-tree", tree])?;
    Ok(tree
        .split(|byte| *byte == 0)
        .filter_map(|entry| entry.strip_prefix(b"160000 commit "))
        .filter_map(|entry| {
            let tab = entry.iter().position(|byte| *byte == b'\t')?;
            Some(Submodule {
                commit: String::from_utf8(entry[..tab].to_vec()).ok()?,
                path: PathBuf::from(OsStr::from_bytes(&entry[tab + 1..])),
            })
        })
        .collect())
}

pub(crate) fn nul_paths(output: &[u8]) -> impl Iterator<Item = &Path> {
    output
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| Path::new(OsStr::from_bytes(path)))
}

struct Taken {
    refs: Vec<String>,
    prefix_is_a_branch: bool,
}

impl Taken {
    fn new(refs: &str) -> Self {
        let refs: Vec<String> = refs.lines().map(str::to_lowercase).collect();
        let prefix = format!("refs/heads/{BRANCH_PREFIX}");
        Self {
            prefix_is_a_branch: refs.contains(&prefix),
            refs,
        }
    }

    fn branch_for(&self, name: &str) -> String {
        match self.prefix_is_a_branch {
            true => format!("{BRANCH_PREFIX}-{name}"),
            false => format!("{BRANCH_PREFIX}/{name}"),
        }
    }

    fn has(&self, branch: &str) -> bool {
        let local = format!("refs/heads/{branch}");
        let inside = format!("{local}/");
        let remote = format!("/{branch}");
        self.refs.iter().any(|taken| {
            *taken == local
                || taken.starts_with(&inside)
                || (taken.starts_with("refs/remotes/") && taken.ends_with(&remote))
        })
    }
}

pub(crate) fn short_name(title: &str) -> String {
    let loses_letters = title
        .chars()
        .any(|letter| letter.is_alphabetic() && !letter.is_ascii());
    if loses_letters {
        return UNNAMED.to_owned();
    }
    let kept: String = title
        .chars()
        .filter(|letter| !matches!(letter, '\'' | '"' | '`' | '\u{2019}'))
        .map(|letter| match letter.is_ascii_alphanumeric() {
            true => letter.to_ascii_lowercase(),
            false => ' ',
        })
        .collect();
    let mut name = String::new();
    for word in kept.split_whitespace() {
        let length = name.len() + usize::from(!name.is_empty()) + word.len();
        if length > LONGEST_NAME {
            if name.is_empty() {
                name.extend(word.chars().take(LONGEST_NAME));
            }
            break;
        }
        if !name.is_empty() {
            name.push('-');
        }
        name.push_str(word);
    }
    match name.is_empty() {
        true => UNNAMED.to_owned(),
        false => name,
    }
}

impl Worktree {
    fn undo(&self, commit: &str) {
        self.clear();
        delete_branch(&Git::at(&self.source), &self.branch, commit).ok();
        self.remove_empty_folders();
    }

    fn clear(&self) {
        let git = Git::at(&self.source);
        let unregister = || {
            git.run([
                OsStr::new("worktree"),
                OsStr::new("remove"),
                OsStr::new("--force"),
                OsStr::new("--force"),
                OsStr::new("--"),
                self.path.as_os_str(),
            ])
            .ok()
        };
        if unregister().is_none() && self.path.symlink_metadata().is_ok() {
            fs::remove_dir_all(&self.path).ok();
            unregister();
        }
    }

    fn keep_merged(&self, git: &Git, tip: &str) -> Result<()> {
        let name = format!("{MERGED}{}", self.branch);
        git.run(["update-ref", "--no-deref", &name, tip]).map(drop)
    }

    fn forget_merged(&self, git: &Git) -> Result<()> {
        let name = format!("{MERGED}{}", self.branch);
        git.run(["update-ref", "--no-deref", "-d", &name]).map(drop)
    }

    fn remove_empty_folders(&self) {
        for folder in self.path.ancestors().skip(1).take(3) {
            if fs::remove_dir(folder).is_err() {
                break;
            }
        }
    }
}

fn delete_branch(git: &Git, branch: &str, commit: &str) -> Result<()> {
    let name = format!("refs/heads/{branch}");
    git.run(["update-ref", "--no-deref", "-d", &name, commit])?;
    let settings = format!("branch.{branch}");
    git.succeeds(["config", "--local", "--remove-section", &settings])?;
    Ok(())
}

#[cfg(test)]
mod tests;
