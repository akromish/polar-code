use serde::{Deserialize, Serialize};

use super::{PullLink, PullRequest, Repository, Site, State, Tone};

const AROUND_AN_ADDRESS: &[char] = &['<', '>', '(', ')', '[', ']', '"', '\'', '`', ',', ';', '.'];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullStart {
    pub repository: Repository,
    pub number: u64,
    pub title: String,
    pub author: String,
    pub branch: String,
    pub base: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Repository>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_push: bool,
}

impl PullStart {
    pub fn is(&self, repository: &Repository, number: u64) -> bool {
        self.number == number && self.repository.is_same(repository)
    }

    pub fn head(&self) -> String {
        let place = match self.repository.site() {
            Site::GitHub => "pull",
            Site::GitLab => "merge-requests",
        };
        format!("refs/{place}/{}/head", self.number)
    }

    pub fn numbered(&self) -> String {
        self.repository.numbered(self.number)
    }

    pub fn is_from_a_fork(&self) -> bool {
        let is_ours = |from: &Repository| from.is_same(&self.repository);
        !self.from.as_ref().is_some_and(is_ours)
    }

    pub fn link(&self) -> PullLink {
        PullLink {
            repository: self.repository.clone(),
            number: self.number,
            branch: self.branch.clone(),
            state: State::Open,
            says: String::new(),
            tone: Tone::Quiet,
        }
    }

    pub fn warning(&self) -> Option<String> {
        let from = match &self.from {
            _ if !self.is_from_a_fork() => return None,
            Some(from) => format!("the fork {}", from.path()),
            None => "a fork that is gone".to_owned(),
        };
        Some(format!(
            "{} comes from {from}. Its code can run commands here, and so can the settings an \
             agent reads from it.",
            self.numbered()
        ))
    }
}

impl PullRequest {
    pub fn start(&self) -> Result<PullStart, String> {
        let says = match self.state {
            State::Open => None,
            State::Merged => Some("merged"),
            State::Closed => Some("closed"),
        };
        if let Some(says) = says {
            return Err(format!("{} is {says} already.", self.numbered()));
        }
        Ok(PullStart {
            repository: self.repository.clone(),
            number: self.number,
            title: self.title.clone(),
            author: self.author.clone(),
            branch: self.branch.clone(),
            base: self.base.clone(),
            from: self.from.clone(),
            can_push: self.can_push,
        })
    }
}

pub fn mentioned(text: &str) -> Option<(Repository, u64)> {
    text.split(|letter: char| letter.is_whitespace() || "<>()[]\"`".contains(letter))
        .map(|word| word.trim_matches(AROUND_AN_ADDRESS))
        .filter(|word| word.starts_with("https://"))
        .find_map(|address| {
            let address = address.split(['?', '#']).next()?;
            let mut address = address.trim_end_matches('/');
            loop {
                match Repository::pull_in(address) {
                    Some(found) => return Some(found),
                    None => address = address.rsplit_once('/')?.0,
                }
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pulls::tests::{repository, request};

    #[test]
    fn an_address_is_found_in_what_was_written_whichever_page_it_leads_to() {
        for text in [
            "https://github.com/acme/app/pull/42",
            "Look at https://github.com/acme/app/pull/42/files, please",
            "<https://github.com/acme/app/pull/42#discussion_r7>",
            "[it](https://github.com/acme/app/pull/42/commits/abc?w=1).",
            "https://github.com/acme/app then https://github.com/acme/app/pull/42.",
        ] {
            assert_eq!(mentioned(text), Some((repository(), 42)), "{text}");
        }
        for text in [
            "#42",
            "https://github.com/acme/app/issues/42",
            "https://github.com/acme/app/pull/new",
            "http://github.com/acme/app/pull/42",
        ] {
            assert_eq!(mentioned(text), None, "{text}");
        }
    }

    #[test]
    fn only_a_request_from_elsewhere_comes_with_a_warning() {
        let own = request().start().unwrap();
        assert_eq!(own.warning(), None);
        let fork = Repository::new("github.com", "sam", "app").unwrap();
        for from in [Some(fork), None] {
            let request = PullRequest { from, ..request() };
            let start = request.start().unwrap();
            assert!(start.warning().unwrap().contains("fork"));
        }
        let merged = PullRequest {
            state: State::Merged,
            ..request()
        };
        assert_eq!(merged.start().unwrap_err(), "#42 is merged already.");
    }
}
