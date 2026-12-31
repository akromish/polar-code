use std::path::Path;
use std::{env, fs};

use anyhow::Result;
use polar_core::update::{npm_owns, read_version};
use polar_core::{Channel, Feed, How, Installed, InstalledBy, Way};

const NPM_PACKAGE: &str = "@earendil-works/pi-coding-agent";

pub(crate) fn installed(binary: &Path) -> Result<Option<Installed>> {
    if !npm_owns(&fs::canonicalize(binary)?, NPM_PACKAGE) {
        return Ok(None);
    }
    let mut command = crate::pi(binary);
    command.arg("--version").current_dir(env::temp_dir());
    Ok(read_version(command)?.map(|version| Installed {
        version,
        by: InstalledBy::Npm,
        channel: Channel::Latest,
    }))
}

pub(crate) fn way(installed: &Installed) -> Option<Way> {
    (installed.by == InstalledBy::Npm).then_some(Way {
        feed: Feed::json(
            "https://registry.npmjs.org/@earendil-works/pi-coding-agent/latest",
            "/version",
        ),
        how: How::ByHand("npm install -g @earendil-works/pi-coding-agent@latest"),
    })
}
