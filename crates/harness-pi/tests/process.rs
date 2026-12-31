use std::fs;
use std::time::{Duration, Instant};

use polar_core::{
    Harness, HarnessEvent, ModelChoice, PermissionMode, Prompt, SessionHandle, SessionOptions,
    SessionRef, TurnOutcome,
};
use polar_harness_pi::PiHarness;
use polar_harness_testkit::{assert_harness_contract, write_program};

struct Fake {
    dir: tempfile::TempDir,
    harness: PiHarness,
}

fn fake(fixture: &str, settings: &[(&str, &str)]) -> Fake {
    let dir = tempfile::tempdir().unwrap();
    let mut script = format!(
        "#!/bin/sh\nexport FAKE_AGENT_TRANSCRIPT='{}/tests/fixtures/{fixture}.jsonl'\n\
         export FAKE_AGENT_ARGS_FILE='{}'\n",
        env!("CARGO_MANIFEST_DIR"),
        dir.path().join("args").display()
    );
    for (name, value) in settings {
        script.push_str(&format!("export {name}='{value}'\n"));
    }
    script.push_str(&format!(
        "exec '{}' \"$@\"\n",
        env!("CARGO_BIN_EXE_fake-pi")
    ));
    let launcher = dir.path().join("pi");
    write_program(&launcher, &script);
    Fake {
        harness: PiHarness::new(launcher),
        dir,
    }
}

fn options(dir: &tempfile::TempDir) -> SessionOptions {
    let working_dir = dir.path().join("work");
    fs::create_dir_all(&working_dir).unwrap();
    SessionOptions {
        working_dir,
        model: None,
        effort: None,
        toggles: Vec::new(),
        resume: None,
        rewind: false,
        permission_mode: PermissionMode::FullAccess,
        tools: None,
    }
}

fn outcome(handle: &SessionHandle, patience: Duration) -> TurnOutcome {
    let deadline = Instant::now() + patience;
    loop {
        match handle.events.try_recv() {
            Ok(HarnessEvent::TurnEnded { outcome }) => return outcome,
            Ok(_) => {}
            Err(error) if error.is_closed() => panic!("the session closed early"),
            Err(_) => {
                assert!(Instant::now() < deadline, "timed out");
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
}

#[test]
fn follows_the_harness_contract() {
    let fake = fake("text-two-turns", &[("FAKE_AGENT_DELAY_MS", "3")]);
    assert_harness_contract(&fake.harness, options(&fake.dir));
}

#[test]
fn follows_the_contract_when_it_has_to_ask() {
    let fake = fake("questions", &[("FAKE_AGENT_DELAY_MS", "3")]);
    assert_harness_contract(&fake.harness, options(&fake.dir));
}

#[test]
fn a_crash_fails_the_turn_and_says_why() {
    let fake = fake("text-two-turns", &[("FAKE_AGENT_EXIT_AFTER_LINES", "6")]);
    let mut handle = fake.harness.start(options(&fake.dir)).unwrap();
    handle.session.send(&"hi".into()).unwrap();
    let TurnOutcome::Failed { message } = outcome(&handle, Duration::from_secs(10)) else {
        panic!("expected a failure");
    };
    assert!(message.contains("status 3"), "{message}");
    assert!(message.contains("simulated crash"), "{message}");
}

#[test]
fn lists_the_models_pi_offers() {
    let models = fake("models", &[]).harness.models().unwrap();
    assert!(models.len() > 1);
    assert_eq!(models.iter().filter(|model| model.is_default).count(), 1);
}

#[test]
fn answers_a_one_off_prompt_without_the_users_own_setup() {
    let fake = fake("complete", &[]);
    let answer = fake.harness.complete(&Prompt {
        model: ModelChoice {
            model: "local/small".into(),
            effort: None,
        },
        instructions: "Name this chat.".into(),
        text: "Polar bears?".into(),
    });
    assert_eq!(answer.unwrap(), "Polar bears");
    let args = fs::read_to_string(fake.dir.path().join("args")).unwrap();
    assert!(
        args.starts_with("--mode\nrpc\n--no-session\n--no-tools"),
        "{args}"
    );
}

#[test]
fn a_chat_goes_on_in_its_own_session() {
    let fake = fake("text-two-turns", &[]);
    let options = SessionOptions {
        resume: Some(SessionRef {
            native_id: "0199-a".into(),
            resume_cursor: None,
        }),
        ..options(&fake.dir)
    };
    let mut handle = fake.harness.start(options).unwrap();
    handle.session.send(&"hi".into()).unwrap();
    assert_eq!(
        outcome(&handle, Duration::from_secs(10)),
        TurnOutcome::Completed
    );
    let args = fs::read_to_string(fake.dir.path().join("args")).unwrap();
    assert_eq!(args, "--mode\nrpc\n--session-id\n0199-a");
}

#[test]
#[ignore = "calls a real model and uses real quota"]
fn live() {
    let dir = tempfile::tempdir().unwrap();
    let harness = PiHarness::discover(std::env::var_os("POLAR_PI").map(Into::into)).unwrap();
    assert_harness_contract(&harness, options(&dir));
}
