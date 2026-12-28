use std::fs;

use anyhow::{Context as _, Result};

use super::checkout::{Remote, repository_of};
use super::opening::{Blocked, Failure, FileToCommit, Material, NewCommit, Opening, Stage};
use super::{Checkout, Site};
use crate::changes::{self, Changes, Look, Side, Start, Wanted};
use crate::git::Git;
use crate::login::Environment;
use crate::program::{Cancel, Finished};
use crate::worktree::nul_paths;

const MOST_BASES: usize = 30;
const LONGEST_TEMPLATE: u64 = 64 * 1024;
const USUAL_BRANCHES: [&str; 2] = ["main", "master"];
const GITHUB_TEMPLATES: [&str; 2] = ["pull_request_template.md", "pull_request_template.txt"];
const GITLAB_TEMPLATES: [&str; 1] = ["default.md"];
const PLACES_OF_A_TEMPLATE: [(&str, &[&str]); 4] = [
    (".github", &GITHUB_TEMPLATES),
    (".", &GITHUB_TEMPLATES),
    ("docs", &GITHUB_TEMPLATES),
    (".gitlab/merge_request_templates", &GITLAB_TEMPLATES),
];
const CHOSEN_REMOTE: [&str; 2] = ["gh-resolved", "glab-resolved"];
const HALF_DONE: [&str; 3] = ["MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD"];

fn count(git: &Git, args: &[&str]) -> usize {
    let args = ["rev-list", "--count"].iter().chain(args);
    let count = git.line(args).ok();
    count.and_then(|count| count.parse().ok()).unwrap_or(0)
}

fn setting(git: &Git, name: &str) -> Option<String> {
    git.line(["config", "--get", name]).ok()
}

fn branches_on(git: &Git, remote: &str) -> Vec<String> {
    let within = format!("refs/remotes/{remote}/");
    let args = [
        "for-each-ref",
        "--sort=-committerdate",
        "--format=%(refname)",
        &within,
    ];
    let listed = git.line(args).unwrap_or_default();
    let names = listed.lines().filter_map(|name| name.strip_prefix(&within));
    names
        .filter(|name| *name != "HEAD")
        .map(str::to_owned)
        .collect()
}

fn default_branch(git: &Git, remote: &str, branches: &[String]) -> Option<String> {
    let within = format!("refs/remotes/{remote}/");
    let named = git.line(["symbolic-ref", "--quiet", &format!("{within}HEAD")]);
    let named = named.ok();
    let named = named.as_deref().and_then(|name| name.strip_prefix(&within));
    let is_there = |name: &&str| branches.iter().any(|known| known == name);
    named
        .filter(is_there)
        .or_else(|| USUAL_BRANCHES.into_iter().find(is_there))
        .map(str::to_owned)
}

fn exactly(paths: &[&str]) -> Vec<u8> {
    let mut list = Vec::new();
    for path in paths {
        list.extend_from_slice(b":(literal)");
        list.extend_from_slice(path.as_bytes());
        list.push(0);
    }
    list
}

fn or_refused(stage: Stage, done: Result<Finished>, cancel: &Cancel) -> Result<(), Failure> {
    match done {
        Ok(done) if done.status.success() => Ok(()),
        _ if cancel.is_cancelled() => Err(Failure::stopped(stage)),
        Ok(done) => Err(Failure::new(stage, done.told())),
        Err(error) => Err(Failure::new(stage, format!("{error:#}"))),
    }
}

impl Checkout {
    fn remote_named(&self, name: &str) -> Option<&Remote> {
        self.remotes.iter().find(|remote| remote.name == name)
    }

    pub(crate) fn remote_for(&self, repository: &super::Repository) -> Option<&str> {
        let mut remotes = self.remotes.iter();
        let remote = remotes.find(|remote| remote.repository.is_same(repository))?;
        Some(&remote.name)
    }

    fn pushes_to(&self, git: &Git) -> Option<Remote> {
        let branch = self.branch.as_deref().unwrap_or_default();
        if self.is_on_a_request() {
            let place = setting(git, &format!("branch.{branch}.remote"))?;
            let named = self.remote_named(&place).cloned();
            return named.or_else(|| {
                Some(Remote {
                    repository: repository_of(&place)?,
                    name: place.clone(),
                    url: place,
                })
            });
        }
        let configured = [
            format!("branch.{branch}.pushRemote"),
            "remote.pushDefault".to_owned(),
            format!("branch.{branch}.remote"),
        ];
        configured
            .iter()
            .find_map(|name| self.remote_named(&setting(git, name)?))
            .or_else(|| self.remote_named("origin"))
            .or(self.remotes.first())
            .cloned()
    }

    fn opens_on<'a>(&'a self, git: &Git, pushed_to: &'a Remote) -> &'a Remote {
        let is_chosen = |remote: &&Remote| {
            CHOSEN_REMOTE.iter().any(|resolved| {
                let resolved = format!("remote.{}.{resolved}", remote.name);
                setting(git, &resolved).as_deref() == Some("base")
            })
        };
        let chosen = self.remotes.iter().find(is_chosen);
        chosen
            .or_else(|| self.remote_named("upstream"))
            .unwrap_or(pushed_to)
    }

    fn not_committed_yet(&self) -> Result<Option<Changes>> {
        let wanted = Wanted {
            folder: self.folder.clone(),
            start: None,
            side: Side::NotCommitted,
            seen: None,
        };
        Ok(match changes::look(&wanted)? {
            Look::Changes(changes) => Some(changes),
            Look::Same | Look::Gone | Look::NotARepository => None,
        })
    }

    pub fn opening(
        &self,
        is_alone: bool,
        started_from: Option<&str>,
        base: Option<&str>,
    ) -> Result<Option<Opening>> {
        let git = Git::at(&self.folder);
        let Some(pushed_to) = self.pushes_to(&git) else {
            return Ok(None);
        };
        let into = self.opens_on(&git, &pushed_to);
        let is_within_one = into.repository.is_same(&pushed_to.repository);
        let mut bases = branches_on(&git, &into.name);
        let default = default_branch(&git, &into.name, &bases);
        let own = self.name_there().filter(|_| is_within_one);
        let on_default = own.is_some() && own == default.as_deref();
        let is_a_base = |name: &&str| bases.iter().any(|known| known == name);
        let asked = base.filter(is_a_base);
        let begun = started_from.filter(is_a_base);
        let base = asked
            .or(begun.filter(|begun| Some(*begun) != own))
            .or(default.as_deref());
        let Some(base) = base.map(str::to_owned) else {
            return Ok(None);
        };
        let on_remote = format!("refs/remotes/{}/{base}", into.name);
        let Some(changes) = self.not_committed_yet()? else {
            return Ok(None);
        };
        let commits = count(&git, &["HEAD", "--not", &on_remote]);
        if commits == 0 && changes.files.is_empty() {
            return Ok(None);
        }
        let is_half_done = |name: &&str| {
            let args = ["rev-parse", "--verify", "--quiet", name];
            git.succeeds(args).unwrap_or(false)
        };
        let blocked = match self.name_there() {
            None => Some(Blocked::NoBranch),
            Some(branch) if on_default || own == Some(&base) => {
                Some(Blocked::SharedBranch(branch.to_owned()))
            }
            Some(_) if HALF_DONE.iter().any(is_half_done) => Some(Blocked::HalfDone),
            Some(_) if !is_alone && !changes.files.is_empty() => Some(Blocked::SharedFolder),
            Some(_) => None,
        };
        let mut notes = Vec::new();
        let site = into.repository.site();
        notes.extend(self.brought_along(&git, started_from, &base, &on_remote, site));
        match changes.left_out {
            0 => {}
            1 => notes.push("1 more file is not listed and stays uncommitted.".to_owned()),
            more => notes.push(format!(
                "{more} more files are not listed and stay uncommitted."
            )),
        }
        bases.retain(|name| *name != base && Some(name.as_str()) != own);
        bases.insert(0, base.clone());
        if let Some(default) = default.filter(|default| *default != base) {
            bases.retain(|name| *name != default);
            bases.insert(1, default);
        }
        bases.truncate(MOST_BASES);
        let files = changes.files.into_iter().map(|file| FileToCommit {
            path: file.path,
            how: file.how,
            added: file.added,
            removed: file.removed,
        });
        Ok(Some(Opening {
            repository: into.repository.clone(),
            from: pushed_to.repository.clone(),
            branch: self.name_there().unwrap_or_default().to_owned(),
            base,
            bases,
            commits,
            files: files.collect(),
            notes,
            blocked,
        }))
    }

    fn brought_along(
        &self,
        git: &Git,
        started_from: Option<&str>,
        base: &str,
        on_remote: &str,
        site: Site,
    ) -> Option<String> {
        let start = started_from.unwrap_or(base);
        if self.branch.as_deref() == Some(start) {
            return None;
        }
        let local = format!("refs/heads/{start}");
        let shared = git.line(["merge-base", "HEAD", &local]).ok()?;
        let commits = match count(git, &[&shared, "--not", on_remote]) {
            0 => return None,
            1 => "1 commit".to_owned(),
            commits => format!("{commits} commits"),
        };
        Some(match start == base {
            true => format!("Includes {commits} of {base} not on {} yet.", site.name()),
            false => format!("Includes {commits} of {start}, where this branch started."),
        })
    }

    pub fn commit(
        &self,
        new: &NewCommit,
        environment: &Environment,
        cancel: &Cancel,
    ) -> Result<(), Failure> {
        let refused = |error: anyhow::Error| Failure::new(Stage::Committing, format!("{error:#}"));
        let changes = self.not_committed_yet().map_err(refused)?;
        let Some(changes) = changes else {
            let gone = "The chat's folder is not there any more.";
            return Err(Failure::new(Stage::Committing, gone.to_owned()));
        };
        let chosen = changes
            .files
            .iter()
            .filter(|file| new.files.contains(&file.path));
        let paths: Vec<&str> = chosen
            .flat_map(|file| [Some(file.path.as_str()), file.was.as_deref()])
            .flatten()
            .collect();
        if paths.is_empty() {
            return Ok(());
        }
        let quick = Git::at(&changes.root);
        let listed = ["ls-files", "--others", "--exclude-standard", "-z"];
        let untracked = quick.run(listed).map_err(refused)?;
        let untracked: Vec<_> = nul_paths(&untracked).collect();
        let is_new = |path: &&str| untracked.iter().any(|new| new.as_os_str() == *path);
        let new_paths: Vec<&str> = paths.iter().copied().filter(is_new).collect();
        let with_paths = |args: &[&str], paths: &[&str]| {
            let from_input = ["--pathspec-from-file=-", "--pathspec-file-nul"];
            let args = args.iter().chain(&from_input);
            quick.finish_reading(args, Some(exactly(paths)))
        };
        if !new_paths.is_empty() {
            let noted = with_paths(&["add", "--intent-to-add"], &new_paths);
            or_refused(Stage::Committing, noted, cancel)?;
        }
        let git = Git::until_cancelled(&changes.root, cancel).in_environment(environment);
        let message = format!("--message={}", new.message.trim());
        let args = [
            "commit",
            "--only",
            &message,
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ];
        let done = git.finish_reading(args, Some(exactly(&paths)));
        let committed = or_refused(Stage::Committing, done, cancel);
        if committed.is_err() && !new_paths.is_empty() {
            with_paths(&["reset", "--quiet"], &new_paths).ok();
        }
        committed
    }

    pub fn push(&self, environment: &Environment, cancel: &Cancel) -> Result<(), Failure> {
        let quick = Git::at(&self.folder);
        let goes_to = self.branch.as_ref().filter(|_| self.is_on_a_request());
        let goes_to = goes_to.and_then(|name| setting(&quick, &format!("branch.{name}.merge")));
        if goes_to.is_some_and(|name| !name.starts_with("refs/heads/")) {
            let closed = "You cannot push to the branch of this request.";
            return Err(Failure::new(Stage::Pushing, closed.to_owned()));
        }
        let (Some(branch), Some(remote)) = (&self.branch, self.pushes_to(&quick)) else {
            let nowhere =
                "There is no branch here to push, or no remote on GitHub or GitLab to push it to.";
            return Err(Failure::new(Stage::Pushing, nowhere.to_owned()));
        };
        let has_upstream = setting(&quick, &format!("branch.{branch}.merge")).is_some();
        let git = Git::until_cancelled(&self.folder, cancel).in_environment(environment);
        let there = self.name_there().unwrap_or(branch);
        let what = format!("refs/heads/{branch}:refs/heads/{there}");
        let mut args = vec!["push"];
        if !has_upstream {
            args.push("--set-upstream");
        }
        args.extend([remote.name.as_str(), &what]);
        or_refused(Stage::Pushing, git.finish_reading(args, None), cancel)
    }

    pub fn template(&self) -> Option<String> {
        let root = Git::at(&self.folder).line(["rev-parse", "--show-toplevel"]);
        let root = std::path::PathBuf::from(root.ok()?);
        PLACES_OF_A_TEMPLATE.iter().find_map(|(place, names)| {
            let entries = fs::read_dir(root.join(place)).ok()?;
            let mut entries = entries.flatten();
            let entry = entries.find(|entry| {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                names.contains(&name.as_str())
            })?;
            let about = entry.metadata().ok()?;
            let is_fine = about.is_file() && about.len() <= LONGEST_TEMPLATE;
            let text = is_fine.then(|| fs::read_to_string(entry.path()).ok());
            text.flatten().filter(|text| !text.trim().is_empty())
        })
    }

    pub fn material(&self, opening: &Opening) -> Result<Material> {
        let git = Git::at(&self.folder);
        let remote = self
            .remotes
            .iter()
            .find(|remote| remote.repository.is_same(&opening.repository));
        let remote = remote.context("the remote is gone")?;
        let on_remote = format!("refs/remotes/{}/{}", remote.name, opening.base);
        let commit = git.line(["rev-parse", "--verify", &on_remote])?;
        let headlines = git.line([
            "log",
            "--no-show-signature",
            "--format=%s",
            "--max-count=50",
            "HEAD",
            "--not",
            &on_remote,
        ])?;
        let wanted = Wanted {
            folder: self.folder.clone(),
            start: Some(Start {
                branch: Some(opening.base.clone()),
                commit,
            }),
            side: Side::Branch,
            seen: None,
        };
        let files = match changes::look(&wanted)? {
            Look::Changes(changes) => changes.files,
            Look::Same | Look::Gone | Look::NotARepository => Vec::new(),
        };
        Ok(Material {
            files,
            headlines,
            template: self.template(),
        })
    }
}

#[cfg(test)]
mod tests;
