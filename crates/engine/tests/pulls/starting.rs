use std::os::unix::fs::PermissionsExt;

use polar_core::PullRequest;
use polar_core::pulls::Repository;
use polar_engine::pulls::find_start;

use super::*;

fn with_a_hub(rig: &Rig) {
    let (hub, folder) = (rig.dir.path().join("hub"), rig.folder());
    std::fs::create_dir(&hub).unwrap();
    git(&hub, &["init", "--quiet", "--bare", "-b", "main"]);
    let ssh = rig.dir.path().join("ssh");
    let script = "#!/bin/sh\nfor last; do :; done\n${last%% *} HUB\n";
    let script = script.replace("HUB", &format!("'{}'", hub.display()));
    std::fs::write(&ssh, script).unwrap();
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
    git(
        &folder,
        &["config", "core.sshCommand", ssh.to_str().unwrap()],
    );
    git(&folder, &["config", "ssh.variant", "simple"]);
    let refs = ["HEAD:refs/heads/main", "HEAD:refs/pull/42/head"];
    git(&folder, &["push", "--quiet", "origin", refs[0], refs[1]]);
}

fn from_a_fork() -> PullRequest {
    PullRequest {
        from: Repository::new("github.com", "sam", "app"),
        ..FakeForge::request()
    }
}

#[test]
fn a_chat_that_starts_on_a_request_has_it_from_the_first_moment() {
    let mut rig = rig(TALKS);
    with_a_hub(&rig);
    let request = from_a_fork();
    rig.forge.put(request.clone());
    let found = find_start(&*rig.forge, &rig.folder(), &request.repository, 42).unwrap();
    assert!(found.is_from_a_fork());

    let harness = HarnessId::new(ReplayHarness::ID);
    let mut meta = ThreadMeta::new(ThreadId::generate(), "Cache", harness, rig.folder());
    meta.wants_worktree = true;
    meta.starts_on = Some(found);
    let id = meta.id.clone();
    rig.engine.start(meta, Message::from("Review it")).unwrap();
    rig.engine.take(Box::new(|_| {}));
    rig.until(|rig| rig.engine.meta(&id).unwrap().worktree.is_some());
    assert_eq!(rig.says(&id), ["#42"]);
    let meta = rig.engine.meta(&id).unwrap();
    assert_eq!(meta.starts_on, None);
    let branch = meta.worktree.as_ref().unwrap().branch.clone();
    assert_eq!(branch, "polar/cache-42", "the original has that branch");

    rig.until_idle(&id);
    rig.time_passes(now_millis());
    assert_eq!(rig.says(&id), ["#42 Ready to merge"]);
    assert_eq!(rig.links(&id).len(), 1);
    assert!(rig.forge.looked_up().is_empty(), "no branch is looked for");
}

#[test]
fn only_an_open_request_of_one_of_the_remotes_can_be_started_on() {
    let rig = rig(TALKS);
    rig.forge.put(PullRequest {
        state: State::Closed,
        ..FakeForge::request()
    });
    let find = |name: &str| {
        let repository = Repository::new("github.com", "acme", name).unwrap();
        find_start(&*rig.forge, &rig.folder(), &repository, 42).unwrap_err()
    };
    assert_eq!(find("app"), "#42 is closed already.");
    assert_eq!(
        find("else"),
        "This repo has no remote for github.com/acme/else."
    );
    assert_eq!(rig.forge.reads(), 1);
}

#[test]
fn a_request_nobody_here_can_push_to_is_not_followed() {
    let (mut rig, id) = Rig::ready(TALKS);
    rig.forge.put(PullRequest {
        can_push: false,
        ..with_a_failed_check()
    });
    rig.look(&id);
    let refused = polar_engine::pulls::follow(&mut rig.engine, &id, polar_core::pulls::Follow::On);
    assert!(refused.unwrap_err().contains("cannot push"));
    assert_eq!(rig.engine.meta(&id).unwrap().following, None);
}
