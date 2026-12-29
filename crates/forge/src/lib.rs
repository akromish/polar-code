use polar_core::pulls::{NewRequest, PullChange, Site, Trouble};
use polar_core::{PullRequest, Repository};

mod answer;
mod cli;
mod gh;
mod gitlab;

#[cfg(any(test, feature = "test-support"))]
mod fake;

#[cfg(any(test, feature = "test-support"))]
pub use fake::FakeForge;
pub use gh::GitHub;
pub use gitlab::GitLab;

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
    fn serves(&self, host: &str) -> Option<Site>;

    fn find(&self, repository: &Repository, branch: &str) -> Result<Vec<Found>, Trouble>;

    fn read(&self, repository: &Repository, number: u64) -> Result<Read, Trouble>;

    fn log(&self, repository: &Repository, job: u64) -> Result<String, Trouble>;

    fn can_push(&self, repository: &Repository, login: &str) -> Result<bool, Trouble>;

    fn create(&self, new: &NewRequest, from: &Repository) -> Result<u64, Trouble>;

    fn change(&self, request: &PullRequest, change: &PullChange) -> Result<(), Trouble>;
}

#[derive(Debug, Default)]
pub struct Forges {
    github: GitHub,
    gitlab: GitLab,
}

impl Forges {
    pub fn new(github: GitHub, gitlab: GitLab) -> Self {
        Self { github, gitlab }
    }

    fn of(&self, repository: &Repository) -> &dyn Forge {
        match repository.site() {
            Site::GitHub => &self.github,
            Site::GitLab => &self.gitlab,
        }
    }
}

impl Forge for Forges {
    fn serves(&self, host: &str) -> Option<Site> {
        match Site::guess(host) {
            Site::GitLab => Some(Site::GitLab),
            Site::GitHub => self
                .github
                .serves(host)
                .or_else(|| self.gitlab.serves(host)),
        }
    }

    fn find(&self, repository: &Repository, branch: &str) -> Result<Vec<Found>, Trouble> {
        self.of(repository).find(repository, branch)
    }

    fn read(&self, repository: &Repository, number: u64) -> Result<Read, Trouble> {
        self.of(repository).read(repository, number)
    }

    fn log(&self, repository: &Repository, job: u64) -> Result<String, Trouble> {
        self.of(repository).log(repository, job)
    }

    fn can_push(&self, repository: &Repository, login: &str) -> Result<bool, Trouble> {
        self.of(repository).can_push(repository, login)
    }

    fn create(&self, new: &NewRequest, from: &Repository) -> Result<u64, Trouble> {
        self.of(&new.repository).create(new, from)
    }

    fn change(&self, request: &PullRequest, change: &PullChange) -> Result<(), Trouble> {
        self.of(&request.repository).change(request, change)
    }
}
