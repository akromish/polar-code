use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::{
    Check, Comment, Gate, Outcome, PullLink, PullRequest, Remark, Repository, ReviewThread, counted,
};
use crate::chats::Origin;
use crate::event::{Item, ItemKind};

pub const MOST_NEWS_IN_A_ROW: usize = 5;

const MINUTE: u64 = 60 * 1_000;
const CHECKS_END_WITHIN: u64 = 5 * MINUTE;
const A_REVIEW_ARRIVES_WITHIN: u64 = 2 * MINUTE;

pub const WHAT_FOLLOWING_DOES: &str = "Sends failed checks, conflicts and comments to the agent, \
                                       which fixes and pushes";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Follow {
    On,
    Off,
    GoOn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Paused {
    Stopped,
    Failed,
    Limit,
    Restarted,
}

impl Paused {
    pub fn says(self) -> String {
        match self {
            Self::Stopped => "Paused, because the turn was stopped".to_owned(),
            Self::Failed => "Paused, because the last turn failed".to_owned(),
            Self::Limit => {
                format!("Paused after {MOST_NEWS_IN_A_ROW} messages without one from you")
            }
            Self::Restarted => "Paused, because Polar Code was started again".to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Following {
    repository: Repository,
    number: u64,
    on_since: u64,
    counts_since: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    paused: Option<Paused>,
    #[serde(default, skip_serializing_if = "Told::is_nothing")]
    told: Told,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Told {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    commit: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    checks: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    conflicts: bool,
    #[serde(default)]
    comments_until: u64,
}

impl Told {
    fn is_nothing(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct News {
    commit: String,
    failed: Vec<String>,
    conflicts: bool,
    threads: Vec<ReviewThread>,
    remarks: Vec<Remark>,
    new_comments: usize,
    left_out: usize,
    comments_until: Option<u64>,
}

impl News {
    pub fn has_failed_checks(&self) -> bool {
        !self.failed.is_empty()
    }

    pub fn has_conflicts(&self) -> bool {
        self.conflicts
    }

    pub fn threads(&self) -> &[ReviewThread] {
        &self.threads
    }

    pub fn remarks(&self) -> &[Remark] {
        &self.remarks
    }

    pub fn left_out(&self) -> usize {
        self.left_out
    }

    fn is_nothing(&self) -> bool {
        self.failed.is_empty() && !self.conflicts && self.new_comments == 0
    }

    pub fn about(&self, base: &str, failed_checks: usize) -> String {
        let mut parts = Vec::new();
        if self.conflicts {
            parts.push(format!("Conflicts with {base}"));
        }
        if self.has_failed_checks() {
            parts.push(counted(failed_checks, "check failed", "checks failed"));
        }
        if self.new_comments > 0 {
            parts.push(counted(self.new_comments, "new comment", "new comments"));
        }
        parts.join(", ")
    }
}

impl Following {
    pub fn new(link: &PullLink, now: u64) -> Self {
        Self {
            repository: link.repository.clone(),
            number: link.number,
            on_since: now,
            counts_since: now,
            paused: None,
            told: Told::default(),
        }
    }

    pub fn for_an_agent(link: &PullLink, now: u64) -> Self {
        Self {
            counts_since: 0,
            ..Self::new(link, now)
        }
    }

    pub fn is_about(&self, link: &PullLink) -> bool {
        link.is(&self.repository, self.number)
    }

    pub fn is_of(&self, request: &PullRequest) -> bool {
        self.number == request.number && self.repository.is_same(&request.repository)
    }

    pub fn paused(&self) -> Option<Paused> {
        self.paused
    }

    pub fn is_going(&self) -> bool {
        self.paused.is_none()
    }

    pub fn pause(&mut self, because: Paused) -> bool {
        let changed = self.is_going();
        self.paused.get_or_insert(because);
        changed
    }

    pub fn hear_the_user(&mut self) -> bool {
        self.paused.take().is_some()
    }

    pub fn go_on(&mut self, now: u64) {
        if self
            .paused
            .take()
            .is_some_and(|because| because != Paused::Restarted)
        {
            self.told.checks.clear();
            self.told.conflicts = false;
        }
        self.counts_since = now;
    }

    pub fn is_worn_out(&self, items: &[Item]) -> bool {
        let is_theirs =
            |item: &&Item| matches!(item.kind, ItemKind::UserMessage { origin: None, .. });
        let is_news = |item: &&Item| {
            let origin = match &item.kind {
                ItemKind::UserMessage { origin, .. } => origin.as_ref(),
                _ => None,
            };
            matches!(origin, Some(Origin::PullRequest { is_news: true, .. }))
                && item.made_at().is_none_or(|made| made >= self.counts_since)
        };
        let since_theirs = items.iter().rev().take_while(|item| !is_theirs(item));
        since_theirs.filter(is_news).count() >= MOST_NEWS_IN_A_ROW
    }

    pub fn tell(&mut self, news: News) {
        if self.told.commit != news.commit {
            self.told.commit = news.commit;
            self.told.checks.clear();
            self.told.conflicts = false;
        }
        self.told.checks.extend(news.failed);
        self.told.conflicts |= news.conflicts;
        let until = self.told.comments_until;
        self.told.comments_until = until.max(news.comments_until.unwrap_or_default());
    }

    fn knows_check(&self, request: &PullRequest, check: &Check) -> bool {
        self.told.commit == request.commit && self.told.checks.contains(&check.title())
    }

    fn knows_conflicts(&self, request: &PullRequest) -> bool {
        self.told.commit == request.commit && self.told.conflicts
    }

    fn is_new(&self, comment: &Comment) -> bool {
        comment.at.is_some_and(|at| at > self.told.comments_until)
    }

    fn is_new_remark(&self, remark: &Remark) -> bool {
        let is_recent = || remark.comment.at.is_some_and(|at| at > self.on_since);
        self.is_new(&remark.comment) && (remark.wants_changes || is_recent())
    }

    pub fn says(&self, request: &PullRequest, not_pushed: usize, is_in_turn: bool) -> String {
        if let Some(because) = self.paused {
            return because.says();
        }
        if is_in_turn {
            return "News waits until this turn has ended".to_owned();
        }
        let is_current = not_pushed == 0;
        let failed: Vec<&Check> = request.checks_that_failed().collect();
        let says = if is_current && failed.iter().any(|check| !self.knows_check(request, check)) {
            match request.still_checks() {
                true => "The agent is told when the other checks end",
                false => "The agent is about to be told",
            }
        } else if is_current && (!failed.is_empty() || self.knows_conflicts(request)) {
            "The agent was told"
        } else {
            "Failed checks, conflicts and comments go to the agent"
        };
        says.to_owned()
    }
}

impl PullRequest {
    fn checks_that_failed(&self) -> impl Iterator<Item = &Check> {
        self.failed_checks()
            .filter(|check| check.outcome == Outcome::Failed)
    }

    fn still_checks(&self) -> bool {
        self.checks_that_count()
            .any(|check| check.outcome == Outcome::Running)
    }

    pub fn writers_to_look_up(&self, following: &Following) -> BTreeSet<&str> {
        let in_threads = self
            .threads
            .iter()
            .filter(|thread| {
                let mut comments = thread.comments.iter();
                comments.any(|comment| following.is_new(comment))
            })
            .flat_map(|thread| &thread.comments);
        let in_remarks = self
            .remarks
            .iter()
            .filter(|remark| following.is_new_remark(remark))
            .map(|remark| &remark.comment);
        in_threads
            .chain(in_remarks)
            .filter(|comment| !comment.is_by_an_app)
            .map(|comment| comment.author.as_str())
            .collect()
    }

    pub fn news(
        &self,
        following: &Following,
        not_pushed: usize,
        can_push: Option<&BTreeSet<String>>,
        now: u64,
    ) -> Option<News> {
        if !self.state.is_open() || !self.can_push || !following.is_of(self) {
            return None;
        }
        let mut news = News {
            commit: self.commit.clone(),
            ..News::default()
        };
        if not_pushed == 0 {
            news.failed = self.failed_news(following, now);
            news.conflicts = self.gate == Gate::Conflicts && !following.knows_conflicts(self);
        }
        if let Some(can_push) = can_push {
            self.add_comments(&mut news, following, can_push, now);
        }
        (!news.is_nothing()).then_some(news)
    }

    fn failed_news(&self, following: &Following, now: u64) -> Vec<String> {
        let failed: Vec<&Check> = self
            .checks_that_failed()
            .filter(|check| !following.knows_check(self, check))
            .collect();
        let first = failed.iter().filter_map(|check| check.ended_at).min();
        let has_waited = first.is_some_and(|first| now >= first.saturating_add(CHECKS_END_WITHIN));
        match self.still_checks() && !has_waited {
            true => Vec::new(),
            false => failed.iter().map(|check| check.title()).collect(),
        }
    }

    fn add_comments(
        &self,
        news: &mut News,
        following: &Following,
        can_push: &BTreeSet<String>,
        now: u64,
    ) {
        let is_heard =
            |comment: &Comment| comment.is_by_an_app || can_push.contains(&comment.author);
        let mut threads = Vec::new();
        let mut left_out = 0;
        let mut new = Vec::new();
        for thread in &self.threads {
            let heard = thread.comments.iter().filter(|comment| is_heard(comment));
            let heard: Vec<Comment> = heard.cloned().collect();
            let before = new.len();
            let news = heard.iter().filter(|comment| following.is_new(comment));
            new.extend(news.filter_map(|comment| comment.at));
            if new.len() > before {
                left_out += thread.comments.len() - heard.len();
                threads.push(ReviewThread {
                    comments: heard,
                    ..thread.clone()
                });
            }
        }
        let remarks = self.remarks.iter();
        let remarks: Vec<Remark> = remarks
            .filter(|remark| following.is_new_remark(remark) && is_heard(&remark.comment))
            .cloned()
            .collect();
        new.extend(remarks.iter().filter_map(|remark| remark.comment.at));
        let Some(latest) = new.iter().max().copied() else {
            return;
        };
        if now < latest.saturating_add(A_REVIEW_ARRIVES_WITHIN) {
            return;
        }
        news.threads = threads;
        news.remarks = remarks;
        news.new_comments = new.len();
        news.left_out = left_out;
        news.comments_until = Some(latest);
    }
}

#[cfg(test)]
#[path = "following/tests.rs"]
mod tests;
