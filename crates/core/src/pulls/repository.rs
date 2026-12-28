use std::fmt;

use serde::{Deserialize, Serialize};

const LONGEST_NAME: usize = 100;
const MOST_GROUPS: usize = 21;
const GITLAB_PAGES: &str = "/-/merge_requests/";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Site {
    #[default]
    GitHub,
    GitLab,
}

impl Site {
    pub fn guess(host: &str) -> Self {
        let first = host.split('.').next().unwrap_or_default();
        match first.starts_with("gitlab") {
            true => Self::GitLab,
            false => Self::GitHub,
        }
    }

    pub fn is_github(&self) -> bool {
        *self == Self::GitHub
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub",
            Self::GitLab => "GitLab",
        }
    }

    pub fn request(self) -> &'static str {
        match self {
            Self::GitHub => "pull request",
            Self::GitLab => "merge request",
        }
    }

    pub fn request_title(self) -> &'static str {
        match self {
            Self::GitHub => "Pull request",
            Self::GitLab => "Merge request",
        }
    }

    pub fn queue(self) -> &'static str {
        match self {
            Self::GitHub => "merge queue",
            Self::GitLab => "merge train",
        }
    }

    pub fn program(self) -> &'static str {
        match self {
            Self::GitHub => "gh",
            Self::GitLab => "glab",
        }
    }

    pub fn numbered(self, number: u64) -> String {
        match self {
            Self::GitHub => format!("#{number}"),
            Self::GitLab => format!("!{number}"),
        }
    }

    pub(super) fn tag(self) -> &'static str {
        match self {
            Self::GitHub => "from_github",
            Self::GitLab => "from_gitlab",
        }
    }

    fn mark(self) -> &'static str {
        match self {
            Self::GitHub => "github:",
            Self::GitLab => "gitlab:",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Repository {
    site: Site,
    host: String,
    owner: String,
    name: String,
}

fn is_plain(name: &str) -> bool {
    let allowed = |letter: char| letter.is_ascii_alphanumeric() || "-_.".contains(letter);
    !name.is_empty()
        && name.len() <= LONGEST_NAME
        && name.chars().all(allowed)
        && !name.starts_with('-')
        && !name.chars().all(|letter| letter == '.')
}

fn known_host(host: &str) -> String {
    let host = host.to_ascii_lowercase();
    match host.as_str() {
        "www.github.com" | "ssh.github.com" => "github.com".to_owned(),
        "www.gitlab.com" | "altssh.gitlab.com" => "gitlab.com".to_owned(),
        _ => host,
    }
}

impl Repository {
    pub fn new(host: &str, owner: &str, name: &str) -> Option<Self> {
        let groups = owner.split('/').count();
        let is_named = is_plain(host) && owner.split('/').all(is_plain) && is_plain(name);
        let host = known_host(host);
        let site = match groups {
            1 => Site::guess(&host),
            _ => Site::GitLab,
        };
        let is_possible = groups == 1 || host != "github.com";
        (is_named && is_possible && groups < MOST_GROUPS).then(|| Self {
            site,
            host,
            owner: owner.to_owned(),
            name: name.to_owned(),
        })
    }

    pub fn of_remote(url: &str) -> Option<Self> {
        let (host, path) = match url.split_once("://") {
            Some(("https" | "http" | "ssh" | "git", rest)) => {
                let (place, path) = rest.split_once('/')?;
                let place = place.rsplit('@').next()?;
                (place.split(':').next()?, path)
            }
            Some(_) => return None,
            None => {
                let (place, path) = url.split_once(':')?;
                (place.rsplit('@').next()?, path)
            }
        };
        let path = path.trim_matches('/');
        Self::at(host, path.strip_suffix(".git").unwrap_or(path))
    }

    fn at(host: &str, path: &str) -> Option<Self> {
        let (owner, name) = path.rsplit_once('/')?;
        Self::new(host, owner, name)
    }

    pub fn on(self, site: Site) -> Self {
        Self { site, ..self }
    }

    pub fn site(&self) -> Site {
        self.site
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn path(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }

    pub(super) fn on_host(self, host: &str) -> Option<Self> {
        Self::new(host, &self.owner, &self.name)
    }

    pub fn is_same(&self, other: &Self) -> bool {
        self.host == other.host
            && self.owner.eq_ignore_ascii_case(&other.owner)
            && self.name.eq_ignore_ascii_case(&other.name)
    }

    pub fn numbered(&self, number: u64) -> String {
        self.site.numbered(number)
    }

    pub fn address(&self, number: u64) -> String {
        match self.site {
            Site::GitHub => format!("https://{self}/pull/{number}"),
            Site::GitLab => format!("https://{self}{GITLAB_PAGES}{number}"),
        }
    }

    pub fn pull_in(address: &str) -> Option<(Self, u64)> {
        let page = address.strip_prefix("https://")?.trim_end_matches('/');
        let (site, place, number) = match page.split_once(GITLAB_PAGES) {
            Some((place, number)) => (Site::GitLab, place, number),
            None => {
                let (place, number) = page.split_once("/pull/")?;
                (Site::GitHub, place, number)
            }
        };
        let (host, path) = place.split_once('/')?;
        let repository = Self::at(host, path)?;
        let is_possible = site == Site::GitLab || !repository.owner.contains('/');
        let number = number.parse().ok()?;
        is_possible.then(|| (repository.on(site), number))
    }
}

impl fmt::Display for Repository {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}/{}", self.host, self.owner, self.name)
    }
}

impl From<Repository> for String {
    fn from(repository: Repository) -> Self {
        let guessed = repository.clone().on_host(&repository.host);
        let is_guessed = guessed.is_some_and(|guessed| guessed.site == repository.site);
        match is_guessed {
            true => repository.to_string(),
            false => format!("{}{repository}", repository.site.mark()),
        }
    }
}

impl TryFrom<String> for Repository {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let marked = [Site::GitHub, Site::GitLab]
            .into_iter()
            .find_map(|site| Some((site, text.strip_prefix(site.mark())?)));
        let plain = marked.map_or(text.as_str(), |(_, plain)| plain);
        let found = plain
            .split_once('/')
            .and_then(|(host, path)| Self::at(host, path));
        let found = found.ok_or_else(|| format!("{text:?} does not name a repository"))?;
        Ok(match marked {
            Some((site, _)) => found.on(site),
            None => found,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(repository: &Repository) -> String {
        let text = serde_json::to_string(repository).unwrap();
        let read: Repository = serde_json::from_str(&text).unwrap();
        assert_eq!(read, *repository);
        text
    }

    #[test]
    fn a_repository_on_gitlab_may_lie_in_groups_within_groups() {
        for url in [
            "git@gitlab.com:acme/web/shop.git",
            "https://token@gitlab.com/acme/web/shop",
            "ssh://git@altssh.gitlab.com:443/acme/web/shop.git",
        ] {
            let found = Repository::of_remote(url).unwrap();
            assert_eq!(found.to_string(), "gitlab.com/acme/web/shop", "{url}");
            assert_eq!((found.owner(), found.name()), ("acme/web", "shop"));
            assert_eq!(found.site(), Site::GitLab);
        }
        for url in [
            "git@github.com:acme/web/shop.git",
            "git@gitlab.com:acme//shop.git",
            "git@gitlab.com:acme/../shop.git",
            "git@gitlab.com:shop.git",
        ] {
            assert_eq!(Repository::of_remote(url), None, "{url}");
        }
    }

    #[test]
    fn the_site_is_guessed_from_the_host_and_kept_where_the_guess_is_wrong() {
        let named = |host: &str| Repository::new(host, "acme", "app").unwrap();
        assert_eq!(named("github.com").site(), Site::GitHub);
        assert_eq!(named("gitlab.acme.dev").site(), Site::GitLab);
        assert_eq!(named("git.acme.dev").site(), Site::GitHub);

        assert_eq!(saved(&named("github.com")), "\"github.com/acme/app\"");
        assert_eq!(saved(&named("gitlab.com")), "\"gitlab.com/acme/app\"");
        let own = named("git.acme.dev").on(Site::GitLab);
        assert_eq!(saved(&own), "\"gitlab:git.acme.dev/acme/app\"");
        assert_eq!(own.to_string(), "git.acme.dev/acme/app");
        assert!(own.is_same(&named("git.acme.dev")));
        let odd = named("gitlab.acme.dev").on(Site::GitHub);
        assert_eq!(saved(&odd), "\"github:gitlab.acme.dev/acme/app\"");
    }

    #[test]
    fn a_merge_request_has_an_address_that_leads_back_to_it() {
        let shop = Repository::new("git.acme.dev", "acme/web", "shop").unwrap();
        let address = shop.address(7);
        assert_eq!(
            address,
            "https://git.acme.dev/acme/web/shop/-/merge_requests/7"
        );
        assert_eq!(Repository::pull_in(&address), Some((shop, 7)));
        let own = "https://git.acme.dev/acme/app/-/merge_requests/7";
        let (found, _) = Repository::pull_in(own).unwrap();
        assert_eq!(found.site(), Site::GitLab);
        for address in [
            "https://gitlab.com/acme/app/-/merge_requests/new",
            "https://gitlab.com/acme/app/-/issues/7",
            "https://git.acme.dev/acme/web/shop/pull/7",
            "http://gitlab.com/acme/app/-/merge_requests/7",
        ] {
            assert_eq!(Repository::pull_in(address), None, "{address}");
        }
    }
}
