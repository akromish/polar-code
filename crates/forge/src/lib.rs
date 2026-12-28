use polar_core::pulls::{NewRequest, PullChange, Trouble};
use polar_core::{PullRequest, Repository};

mod answer;
mod gh;

#[cfg(any(test, feature = "test-support"))]
mod fake;

#[cfg(any(test, feature = "test-support"))]
pub use fake::FakeForge;
pub use gh::GitHub;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub number: u64,
    pub head: Option<Repository>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    pub limit: u64,
    pub remaining: u64,
    pub resets_at: u64,
}

impl Budget {
    pub fn is_short(&self) -> bool {
        self.remaining < self.limit / 10
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read {
    pub request: PullRequest,
    pub budget: Option<Budget>,
}

pub trait Forge: Send + Sync {
    fn serves(&self, host: &str) -> bool;

    fn find(&self, repository: &Repository, branch: &str) -> Result<Vec<Found>, Trouble>;

    fn read(&self, repository: &Repository, number: u64) -> Result<Read, Trouble>;

    fn log(&self, repository: &Repository, job: u64) -> Result<String, Trouble>;

    fn can_push(&self, repository: &Repository, login: &str) -> Result<bool, Trouble>;

    fn create(&self, new: &NewRequest, from: &Repository) -> Result<u64, Trouble>;

    fn change(&self, request: &PullRequest, change: &PullChange) -> Result<(), Trouble>;
}
