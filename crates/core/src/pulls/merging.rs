use serde::{Deserialize, Serialize};

use super::{Gate, Next, PullReport, PullRequest, ReviewThread, Site, State, counted};

const SHORT_COMMIT: usize = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    Merge,
    Squash,
    Rebase,
    FastForward,
}

impl Method {
    pub const ALL: [Self; 4] = [Self::Merge, Self::Squash, Self::Rebase, Self::FastForward];

    pub fn label(self) -> &'static str {
        match self {
            Self::Merge => "Merge commit",
            Self::Squash => "Squash",
            Self::Rebase => "Rebase",
            Self::FastForward => "Fast-forward",
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Squash => "squash",
            Self::Rebase => "rebase",
            Self::FastForward => "fast-forward",
        }
    }

    pub fn named(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|method| method.word() == word)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Merging {
    pub is_allowed: bool,
    pub methods: Vec<Method>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_queue: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_wait: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_waiting: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_update_branch: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_mark_ready: bool,
}

impl Merging {
    pub(super) fn has_a_way(&self) -> bool {
        self.is_allowed && (self.has_queue || !self.methods.is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PullChange {
    Merge { method: Method, commit: String },
    MergeWhenReady { method: Method, commit: String },
    StopWaiting,
    MarkAsReady,
    UpdateBranch { commit: String },
    Reply { thread: String, text: String },
    Resolve { thread: String },
}

impl PullChange {
    fn commit(&self) -> Option<&str> {
        match self {
            Self::Merge { commit, .. }
            | Self::MergeWhenReady { commit, .. }
            | Self::UpdateBranch { commit } => Some(commit),
            Self::StopWaiting | Self::MarkAsReady | Self::Reply { .. } | Self::Resolve { .. } => {
                None
            }
        }
    }

    pub fn thread(&self) -> Option<&str> {
        match self {
            Self::Reply { thread, .. } | Self::Resolve { thread } => Some(thread),
            _ => None,
        }
    }

    fn method(&self) -> Option<Method> {
        match self {
            Self::Merge { method, .. } | Self::MergeWhenReady { method, .. } => Some(*method),
            _ => None,
        }
    }

    pub fn is_done_in(&self, request: &PullRequest) -> bool {
        match self {
            Self::Merge { commit, .. } => {
                let is_merged = request.state == State::Merged && request.commit == *commit;
                is_merged || (request.merging.has_queue && request.waits_to_merge())
            }
            Self::MergeWhenReady { .. } => {
                request.state == State::Merged || request.waits_to_merge()
            }
            Self::StopWaiting => request.state.is_open() && !request.waits_to_merge(),
            Self::MarkAsReady => !request.is_draft,
            Self::UpdateBranch { commit } => request.commit != *commit,
            Self::Reply { thread, text } => {
                let thread = request.thread(thread);
                thread.is_some_and(|thread| thread.ends_with(text))
            }
            Self::Resolve { thread } => request.thread(thread).is_none(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    pub question: String,
    pub consequence: String,
    pub warnings: Vec<String>,
    pub methods: Vec<Method>,
    pub commit: String,
}

impl ReviewThread {
    fn ends_with(&self, text: &str) -> bool {
        let last = self.comments.last();
        last.is_some_and(|last| last.text.trim() == text.trim())
    }

    fn allows(&self, change: &PullChange, site: Site) -> Result<(), String> {
        let site = site.name();
        match change {
            PullChange::Reply { text, .. } if text.trim().is_empty() => {
                Err("The reply is empty.".to_owned())
            }
            PullChange::Reply { text, .. } if self.ends_with(text) => Err(
                "Nothing was sent, because the thread already ends with these words.".to_owned(),
            ),
            PullChange::Reply { .. } if !self.can_reply => Err(format!(
                "Nothing was sent, because {site} does not let you reply here."
            )),
            PullChange::Resolve { .. } if !self.can_resolve => Err(format!(
                "Nothing was changed, because {site} does not let you resolve this."
            )),
            _ => Ok(()),
        }
    }
}

impl PullRequest {
    pub fn thread(&self, id: &str) -> Option<&ReviewThread> {
        self.threads.iter().find(|thread| thread.id == id)
    }

    pub fn can_be_merged(&self) -> bool {
        self.standing(0, 0).next == Some(Next::Merge)
    }

    pub fn waits_to_merge(&self) -> bool {
        self.state.is_open() && (self.is_queued || self.merging.is_waiting)
    }

    pub fn may_wait_to_merge(&self) -> bool {
        let is_worth_it = self.merging.has_queue || self.gate != Gate::Clear;
        let can_wait = self.merging.can_wait && self.merging.has_a_way() && is_worth_it;
        self.waits_to_merge() || (self.state.is_open() && !self.is_draft && can_wait)
    }

    pub fn first_method(&self) -> Method {
        let first = self.merging.methods.first();
        first.copied().unwrap_or(Method::Merge)
    }

    pub fn short_commit(&self) -> &str {
        self.commit.get(..SHORT_COMMIT).unwrap_or(&self.commit)
    }
}

impl PullReport {
    pub fn only_here(&self) -> Vec<String> {
        let files = (self.not_committed > 0).then(|| {
            counted(
                self.not_committed,
                "file that is not committed",
                "files that are not committed",
            )
        });
        let commits = (self.not_pushed > 0).then(|| {
            counted(
                self.not_pushed,
                "commit that is not pushed",
                "commits that are not pushed",
            )
        });
        files.into_iter().chain(commits).collect()
    }

    pub fn warnings(&self) -> Vec<String> {
        let Some(request) = &self.request else {
            return Vec::new();
        };
        let mut warnings = Vec::new();
        let only_here = self.only_here();
        if !only_here.is_empty() {
            warnings.push(format!("Not in it: {}.", only_here.join(" and ")));
        }
        if !request.threads.is_empty() {
            let open = counted(
                request.threads.len(),
                "comment is still open",
                "comments are still open",
            );
            warnings.push(format!("{open}."));
        }
        let checks = request.checks.iter();
        let optional = checks
            .filter(|check| check.outcome.is_bad() && request.is_optional(check))
            .count();
        if optional > 0 {
            let failed = counted(optional, "optional check failed", "optional checks failed");
            warnings.push(format!("{failed}."));
        }
        warnings
    }

    pub fn proposal(&self) -> Option<Proposal> {
        let request = self
            .request
            .as_ref()
            .filter(|request| request.can_be_merged())?;
        let (number, base, commit) = (request.numbered(), &request.base, request.short_commit());
        let (site, queue) = (request.site().name(), request.site().queue());
        let (question, consequence, methods) = match request.merging.has_queue {
            true => (
                format!("Put {number} in the {queue}?"),
                format!("{site} merges commit {commit} into {base} when its turn comes."),
                Vec::new(),
            ),
            false => (
                format!("Merge {number} into {base}?"),
                format!("{site} merges it at commit {commit}. This cannot be undone here."),
                request.merging.methods.clone(),
            ),
        };
        Some(Proposal {
            question,
            consequence,
            warnings: self.warnings(),
            methods,
            commit: request.commit.clone(),
        })
    }

    pub fn allows(&self, change: &PullChange) -> Result<&PullRequest, String> {
        if let Some(trouble) = &self.trouble {
            return Err(trouble.to_string());
        }
        let request = self.request.as_ref();
        let request = request.ok_or("This chat has no pull request.")?;
        if let Some(thread) = change.thread() {
            let thread = request.thread(thread);
            thread
                .ok_or("Nothing was sent, because this thread is no longer open.")?
                .allows(change, request.site())?;
            return Ok(request);
        }
        let says = self.says().unwrap_or_default();
        if change
            .commit()
            .is_some_and(|commit| commit != request.commit)
        {
            return Err(format!(
                "Nothing was changed, because the branch is at another commit now, {}. It now \
                 says \"{says}\".",
                request.commit
            ));
        }
        if let Some(method) = change.method()
            && !request.merging.has_queue
            && !request.merging.methods.contains(&method)
        {
            return Err(format!(
                "Nothing was merged, because this repository does not allow the method {}.",
                method.word()
            ));
        }
        let is_possible = match change {
            PullChange::Merge { .. } => request.can_be_merged(),
            PullChange::MergeWhenReady { .. } => {
                request.may_wait_to_merge() && !request.waits_to_merge()
            }
            PullChange::StopWaiting => request.waits_to_merge(),
            PullChange::MarkAsReady => request.state.is_open() && request.is_draft,
            PullChange::UpdateBranch { .. } => {
                request.state.is_open() && request.gate == Gate::Behind
            }
            PullChange::Reply { .. } | PullChange::Resolve { .. } => true,
        };
        match is_possible {
            true => Ok(request),
            false => Err(format!(
                "Nothing was changed, because that is not possible right now. The {} says \
                 \"{says}\".",
                request.site().request()
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pulls::tests::{check, request, thread};
    use crate::pulls::{Outcome, Review, Trouble};

    fn report(change: impl Fn(&mut PullRequest)) -> PullReport {
        let mut request = request();
        change(&mut request);
        PullReport {
            request: Some(request),
            ..PullReport::default()
        }
    }

    fn merge(method: Method) -> PullChange {
        PullChange::Merge {
            method,
            commit: request().commit,
        }
    }

    fn when_ready() -> PullChange {
        PullChange::MergeWhenReady {
            method: Method::Squash,
            commit: request().commit,
        }
    }

    #[test]
    fn a_merge_names_what_it_leaves_behind() {
        let mut report = report(|request| {
            request.threads = vec![thread("Why?")];
            request.checks = vec![
                check("test", Outcome::Passed, true),
                check("size", Outcome::Failed, false),
            ];
        });
        report.not_committed = 1;
        report.not_pushed = 2;
        let proposal = report.proposal().unwrap();
        assert_eq!(proposal.question, "Merge #42 into main?");
        assert_eq!(proposal.methods, [Method::Squash, Method::Merge]);
        assert_eq!(
            proposal.warnings,
            [
                "Not in it: 1 file that is not committed and 2 commits that are not pushed.",
                "1 comment is still open.",
                "1 optional check failed.",
            ]
        );
        report.request.as_mut().unwrap().merging.has_queue = true;
        let proposal = report.proposal().unwrap();
        assert_eq!(proposal.question, "Put #42 in the merge queue?");
        assert!(proposal.methods.is_empty());
    }

    #[test]
    fn a_merge_is_offered_only_where_nothing_but_comments_and_local_work_is_in_the_way() {
        let is_offered = |change: &dyn Fn(&mut PullRequest)| {
            let report = report(change);
            let request = report.request.as_ref().unwrap();
            assert_eq!(request.can_be_merged(), report.proposal().is_some());
            assert_eq!(
                request.can_be_merged(),
                report.allows(&merge(Method::Squash)).is_ok()
            );
            request.can_be_merged()
        };
        assert!(is_offered(&|_| {}));
        assert!(is_offered(&|request| request.threads = vec![thread("Why?")]));
        assert!(!is_offered(&|request| request.merging.is_allowed = false));
        assert!(!is_offered(&|request| request.is_draft = true));
        assert!(!is_offered(&|request| request.is_queued = true));
        assert!(!is_offered(&|request| request.state = State::Merged));
        assert!(!is_offered(&|request| request.gate = Gate::Blocked));
        assert!(!is_offered(&|request| request.gate = Gate::Unknown));
        assert!(!is_offered(&|request| {
            request.review = Review::ChangesRequested;
        }));
        assert!(!is_offered(&|request| {
            request.checks = vec![check("test", Outcome::Running, false)];
        }));
    }

    #[test]
    fn a_change_is_only_for_the_commit_it_names_and_for_what_stands_now() {
        let ready = report(|_| {});
        assert!(ready.allows(&merge(Method::Merge)).is_ok());
        let refused = ready.allows(&merge(Method::Rebase)).unwrap_err();
        assert!(refused.contains("the method rebase"), "{refused}");
        let moved = report(|request| request.commit = "b".repeat(40));
        let refused = moved.allows(&merge(Method::Squash)).unwrap_err();
        assert!(refused.contains(&"b".repeat(40)), "{refused}");
        let mut unread = report(|_| {});
        unread.trouble = Some(Trouble::NotInstalled(Site::GitHub));
        assert!(unread.allows(&merge(Method::Squash)).is_err());
        assert!(
            PullReport::default()
                .allows(&PullChange::MarkAsReady)
                .is_err()
        );

        let commit = request().commit;
        let update = PullChange::UpdateBranch { commit };
        assert!(ready.allows(&update).is_err());
        assert!(
            report(|request| request.gate = Gate::Behind)
                .allows(&update)
                .is_ok()
        );
        assert!(ready.allows(&PullChange::MarkAsReady).is_err());
        let draft = report(|request| request.is_draft = true);
        assert!(draft.allows(&PullChange::MarkAsReady).is_ok());
    }

    #[test]
    fn waiting_to_merge_is_offered_while_something_is_in_the_way_or_there_is_a_queue() {
        let ready = report(|_| {});
        assert!(ready.allows(&when_ready()).is_err());
        let blocked = report(|request| request.gate = Gate::Blocked);
        assert!(blocked.allows(&when_ready()).is_ok());
        assert!(blocked.allows(&PullChange::StopWaiting).is_err());
        let not_allowed = report(|request| {
            request.gate = Gate::Blocked;
            request.merging.can_wait = false;
        });
        assert!(not_allowed.allows(&when_ready()).is_err());
        assert!(
            report(|request| request.merging.has_queue = true)
                .allows(&when_ready())
                .is_ok()
        );
        for waits in [
            report(|request| request.merging.is_waiting = true),
            report(|request| request.is_queued = true),
        ] {
            assert!(waits.allows(&when_ready()).is_err());
            assert!(waits.allows(&PullChange::StopWaiting).is_ok());
        }
    }

    #[test]
    fn a_thread_is_answered_and_resolved_where_github_allows_it_and_only_once() {
        let reply = |text: &str| PullChange::Reply {
            thread: "t1".into(),
            text: text.into(),
        };
        let resolve = PullChange::Resolve {
            thread: "t1".into(),
        };
        let open = report(|request| request.threads = vec![thread("Why?")]);
        assert!(open.allows(&reply("It is faster.")).is_ok());
        assert!(open.allows(&resolve).is_ok());
        assert!(open.allows(&reply(" \n")).is_err());
        assert!(open.allows(&reply("Why?\n")).is_err());
        assert!(report(|_| {}).allows(&resolve).is_err());
        let not_mine = report(|request| {
            request.threads = vec![ReviewThread {
                can_reply: false,
                can_resolve: false,
                ..thread("Why?")
            }];
        });
        assert!(not_mine.allows(&reply("It is faster.")).is_err());
        assert!(not_mine.allows(&resolve).is_err());

        let mut now = open.request.unwrap();
        assert!(!reply("It is faster.").is_done_in(&now));
        assert!(!resolve.is_done_in(&now));
        let answered = thread("It is faster.").comments;
        now.threads[0].comments.extend(answered);
        assert!(reply("It is faster.\n").is_done_in(&now));
        now.threads.clear();
        assert!(resolve.is_done_in(&now));
        assert!(!reply("It is faster.").is_done_in(&now));
    }

    #[test]
    fn a_change_whose_answer_was_lost_is_known_by_what_stands_now() {
        let mut now = request();
        let merge = merge(Method::Squash);
        assert!(!merge.is_done_in(&now));
        now.state = State::Merged;
        assert!(merge.is_done_in(&now));
        assert!(when_ready().is_done_in(&now));
        now.commit = "b".repeat(40);
        assert!(!merge.is_done_in(&now));
    }
}
