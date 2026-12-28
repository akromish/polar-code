use std::path::Path;

use polar_core::pulls::{Checkout, PullStart, Repository};
use polar_forge::Forge;

pub fn find_start(
    forge: &dyn Forge,
    folder: &Path,
    repository: &Repository,
    number: u64,
) -> Result<PullStart, String> {
    let checkout = Checkout::of(folder).map_err(|error| format!("{error:#}"))?;
    if !checkout.has(repository) || forge.serves(repository.host()).is_none() {
        return Err(format!("This repo has no remote for {repository}."));
    }
    let read = forge.read(repository, number);
    read.map_err(|trouble| trouble.to_string())?.request.start()
}
