use std::fs;
use std::path::{Path, PathBuf};

use super::Base;
use crate::changes::{Changes, Look, Side, Start, Wanted, look};
use crate::git::Git;
use crate::harness::HarnessId;
use crate::thread::{ThreadId, ThreadMeta};
use crate::worktree;

fn git(folder: &Path, args: &[&str]) -> String {
    let identity = ["-c", "user.name=Test", "-c", "user.email=test@example.com"];
    Git::at(folder).line(identity.iter().chain(args)).unwrap()
}

fn commit(folder: &Path, name: &str, text: &str) -> String {
    fs::write(folder.join(name), text).unwrap();
    git(folder, &["add", "--all"]);
    git(folder, &["commit", "--quiet", "-m", name]);
    git(folder, &["rev-parse", "HEAD"])
}

fn repository(place: &Path) -> (PathBuf, String) {
    let app = place.join("app");
    fs::create_dir(&app).unwrap();
    git(&app, &["init", "--quiet", "-b", "main"]);
    let first = commit(&app, "a.txt", "one\n");
    (app, first)
}

fn seen(wanted: &Wanted) -> Changes {
    match look(wanted).unwrap() {
        Look::Changes(changes) => changes,
        other => panic!("{other:?}"),
    }
}

fn since(folder: &Path, start: Option<Start>) -> Changes {
    seen(&Wanted {
        folder: folder.to_owned(),
        start,
        side: Side::Branch,
        seen: None,
    })
}

fn paths(changes: &Changes) -> Vec<&str> {
    let files = changes.files.iter();
    files.map(|file| file.path.as_str()).collect()
}

fn told(base: Option<Base>) -> (String, String) {
    let base = base.unwrap();
    (base.label().to_owned(), base.commit)
}

#[test]
fn a_branch_is_compared_with_where_it_left_its_base_also_after_a_merge_from_it() {
    let place = tempfile::tempdir().unwrap();
    let (app, first) = repository(place.path());
    let chat = worktree::create(&app, "Cache it", &[], None, &Default::default()).unwrap();
    let folder = chat.working_dir.clone();
    assert_eq!(chat.worktree.from.as_deref(), Some("main"));

    commit(&folder, "mine.txt", "committed\n");
    fs::write(folder.join("more.txt"), "not yet\n").unwrap();
    let id = ThreadId::generate();
    let mut meta = ThreadMeta::new(id, "Cache it", HarnessId::new("claude"), folder.clone());
    meta.worktree = Some(chat.worktree.clone());
    let changes = seen(&Wanted::of(&meta, Side::Branch, None));
    assert_eq!(paths(&changes), ["mine.txt", "more.txt"]);
    assert_eq!(told(changes.base), ("main".into(), first.clone()));
    let not_committed = seen(&Wanted::of(&meta, Side::NotCommitted, None));
    assert_eq!(paths(&not_committed), ["more.txt"]);

    let second = commit(&app, "theirs.txt", "from main\n");
    git(&folder, &["merge", "--quiet", "--no-edit", "main"]);
    let changes = seen(&Wanted::of(&meta, Side::Branch, None));
    assert_eq!(paths(&changes), ["mine.txt", "more.txt"]);
    assert_eq!(told(changes.base).1, second);

    let start = |branch: Option<&str>| {
        Some(Start {
            branch: branch.map(str::to_owned),
            commit: first.clone(),
        })
    };
    let older = since(&folder, start(None));
    assert_eq!(told(older.base), (second[..7].to_owned(), second));
    let gone = since(&folder, start(Some("deleted")));
    assert_eq!(told(gone.base).1, first);
}

#[test]
fn without_a_worktree_the_default_branch_is_the_base() {
    let place = tempfile::tempdir().unwrap();
    let (app, first) = repository(place.path());
    assert_eq!(since(&app, None).base, None);

    let hub = place.path().join("hub.git");
    git(&app, &["init", "--quiet", "--bare", hub.to_str().unwrap()]);
    git(&app, &["remote", "add", "origin", hub.to_str().unwrap()]);
    git(&app, &["push", "--quiet", "origin", "main"]);
    commit(&app, "a.txt", "one\ntwo\n");
    let changes = since(&app, None);
    assert_eq!(paths(&changes), ["a.txt"]);
    assert_eq!(told(changes.base), ("origin/main".into(), first));

    git(&app, &["switch", "--quiet", "-c", "feature"]);
    commit(&app, "b.txt", "b\n");
    let changes = since(&app, None);
    assert_eq!(paths(&changes), ["b.txt"]);
    assert_eq!(told(changes.base).0, "main");
}
