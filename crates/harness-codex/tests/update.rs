use std::fs;
use std::os::unix::fs::symlink;

use polar_core::{Harness, How, InstalledBy, Version};
use polar_harness_codex::CodexHarness;
use polar_harness_testkit::write_program;

#[test]
fn its_own_install_is_updated_by_its_own_command() {
    let home = tempfile::tempdir().unwrap();
    let standalone = home.path().join(".codex/packages/standalone");
    let current = standalone.join("current");
    for version in ["0.178.0", "0.180.0"] {
        let bin = standalone.join(format!("releases/{version}-aarch64-apple-darwin/bin"));
        fs::create_dir_all(&bin).unwrap();
        let script = format!(
            "#!/bin/sh\ncase \"$1\" in\n--version) echo 'codex-cli {version}' ;;\n\
             update) cat '{}/tests/fixtures/update.txt'; \
             ln -sfn '{}/releases/0.180.0-aarch64-apple-darwin' '{}' ;;\nesac\n",
            env!("CARGO_MANIFEST_DIR"),
            standalone.display(),
            current.display(),
        );
        let file = bin.join("codex");
        write_program(&file, &script);
    }
    symlink(
        standalone.join("releases/0.178.0-aarch64-apple-darwin"),
        &current,
    )
    .unwrap();
    let launcher = home.path().join("codex");
    symlink(current.join("bin/codex"), &launcher).unwrap();
    let harness = CodexHarness::new(Some(launcher));

    let installed = harness.installed().unwrap().unwrap();
    assert_eq!(installed.version, Version::new(0, 178, 0));
    assert_eq!(installed.by, InstalledBy::Itself);
    let way = harness.way_to_update(&installed).unwrap();
    assert_eq!(way.how, How::ByTheApp);

    let latest = Version::new(0, 180, 0);
    assert_eq!(harness.update(latest).unwrap(), latest);
    assert_eq!(harness.installed().unwrap().unwrap().version, latest);
}
