use std::collections::BTreeSet;

use polar_core::pulls::{self, Follow, Following, News, Paused, PullLink, PullReport, PullRequest};
use polar_core::{ChatState, Message, ThreadId, ThreadMeta, now_millis};
use polar_forge::Forge;
use polar_mcp::ToolOutput;

use super::failed_checks;
use crate::office::{Change, Office, deliver};

const LOOK_AGAIN: u64 = 2 * 60 * 1_000;
const LOOK_AGAIN_WHILE_CHECKING: u64 = 30 * 1_000;
const MOST_WRITERS: usize = 50;

const NO_OPEN_REQUEST: &str = "This chat has no open pull request.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    All,
    Followed,
}

pub(super) struct Gathered {
    following: Following,
    news: News,
    message: Message,
}

pub(super) fn look_again_after(is_checking: bool) -> u64 {
    match is_checking {
        true => LOOK_AGAIN_WHILE_CHECKING,
        false => LOOK_AGAIN,
    }
}

pub(super) fn is_followed(meta: &ThreadMeta) -> bool {
    meta.following.as_ref().is_some_and(Following::is_going)
}

pub(super) fn can_take_news(meta: &ThreadMeta, state: Option<&ChatState>) -> bool {
    let is_in_turn = state.is_some_and(|state| state.activity().is_in_turn());
    !is_in_turn && meta.queue.is_empty() && !meta.is_completed()
}

fn who_can_push(
    forge: &dyn Forge,
    request: &PullRequest,
    following: &Following,
) -> Option<BTreeSet<String>> {
    let mut can_push = BTreeSet::new();
    let writers = request.writers_to_look_up(following);
    for writer in writers.into_iter().take(MOST_WRITERS) {
        if forge.can_push(&request.repository, writer).ok()? {
            can_push.insert(writer.to_owned());
        }
    }
    Some(can_push)
}

pub(super) fn gather(
    forge: &dyn Forge,
    following: Following,
    report: &PullReport,
) -> Option<Gathered> {
    let request = report.request.as_ref()?;
    let can_push = who_can_push(forge, request, &following);
    let news = request.news(
        &following,
        report.not_pushed,
        can_push.as_ref(),
        now_millis(),
    )?;
    let failed = match news.has_failed_checks() {
        true => failed_checks(forge, request),
        false => Vec::new(),
    };
    let message = pulls::news_message(&news, request, &failed);
    Some(Gathered {
        following,
        news,
        message,
    })
}

fn change(office: &mut dyn Office, id: &ThreadId, change: impl FnOnce(&mut Following)) {
    let following = office
        .meta_of(id)
        .ok()
        .and_then(|meta| meta.following.clone());
    if let Some(mut following) = following {
        change(&mut following);
        office.change(id, Change::Following(Some(following)));
    }
}

fn pause(office: &mut dyn Office, id: &ThreadId, because: Paused) {
    change(office, id, |following| {
        following.pause(because);
    });
}

pub(super) fn bring(office: &mut dyn Office, id: &ThreadId, gathered: Gathered) {
    let Gathered {
        following,
        news,
        message,
    } = gathered;
    let is_still_wanted = |office: &dyn Office| {
        office.meta_of(id).is_ok_and(|meta| {
            meta.following.as_ref() == Some(&following) && can_take_news(meta, office.state(id))
        })
    };
    if !is_still_wanted(office) {
        return;
    }
    if let Err(error) = office.open(id) {
        office.report(format!("{error:#}"));
        return pause(office, id, Paused::Failed);
    }
    let items = office.state(id).map(|state| state.transcript().items());
    if items.is_some_and(|items| following.is_worn_out(items)) {
        return pause(office, id, Paused::Limit);
    }
    match deliver(office, id, message) {
        Ok(()) => change(office, id, |following| following.tell(news)),
        Err(_) => pause(office, id, Paused::Failed),
    }
}

pub(super) fn end_if_settled(office: &mut dyn Office, id: &ThreadId) {
    let has_ended = office.meta_of(id).is_ok_and(|meta| {
        let is_open = |following: &Following| {
            let mut links = meta.pull_requests.iter();
            links.any(|link| link.is_open() && following.is_about(link))
        };
        meta.following.as_ref().is_some_and(|it| !is_open(it))
    });
    if has_ended {
        office.change(id, Change::Following(None));
    }
}

pub(super) fn pause_after_a_restart(office: &mut dyn Office) {
    if std::mem::replace(&mut office.pulls().has_begun, true) {
        return;
    }
    let followed = office.chats().iter().filter(|meta| is_followed(meta));
    let followed: Vec<ThreadId> = followed.map(|meta| meta.id.clone()).collect();
    for id in followed {
        pause(office, &id, Paused::Restarted);
    }
}

fn open_request(meta: &ThreadMeta) -> Option<&PullLink> {
    pulls::shown(&meta.pull_requests).filter(|link| link.is_open())
}

fn begin(
    office: &mut dyn Office,
    id: &ThreadId,
    following: impl FnOnce(&PullLink, u64) -> Following,
) -> Result<(), String> {
    let meta = office.meta_of(id).map_err(|error| format!("{error:#}"))?;
    if meta.is_completed() {
        return Err("This chat is completed. Reopen it to follow its pull request.".to_owned());
    }
    let link = open_request(meta).ok_or(NO_OPEN_REQUEST)?.clone();
    let known = office.pulls().known.get(id);
    let request = known.and_then(|known| known.report.request.as_ref());
    if request
        .is_some_and(|request| link.is(&request.repository, request.number) && !request.can_push)
    {
        return Err(format!(
            "You cannot push to the branch of this {}, so nothing that the agent fixes would get \
             there.",
            link.repository.site().request()
        ));
    }
    let following = following(&link, now_millis());
    office.change(id, Change::Following(Some(following)));
    look_at_once(office, id);
    Ok(())
}

fn look_at_once(office: &mut dyn Office, id: &ThreadId) {
    let known = office.pulls().known.entry(id.clone()).or_default();
    known.again_at = Some(now_millis());
}

pub fn follow(office: &mut dyn Office, id: &ThreadId, how: Follow) -> Result<(), String> {
    pause_after_a_restart(office);
    match how {
        Follow::On => begin(office, id, Following::new),
        Follow::Off => {
            office.change(id, Change::Following(None));
            Ok(())
        }
        Follow::GoOn => {
            change(office, id, |following| following.go_on(now_millis()));
            look_at_once(office, id);
            Ok(())
        }
    }
}

pub(super) fn follow_for_agent(office: &mut dyn Office, id: &ThreadId, on: bool) -> ToolOutput {
    pause_after_a_restart(office);
    let following = office
        .meta_of(id)
        .ok()
        .and_then(|meta| meta.following.as_ref());
    let paused = following.map(Following::paused);
    let done = match (on, paused) {
        (true, Some(Some(because))) => Err(format!(
            "It is followed already. {}. Only the user can let it go on, in the Pull request tab \
             or by writing to this chat.",
            because.says()
        )),
        (true, Some(None)) => Ok("It is followed already."),
        (true, None) => begin(office, id, Following::for_an_agent).map(|()| {
            "Followed. Failed checks, conflicts and comments by people who can push come to this \
             chat as messages, each in a turn of its own. Do not wait for them or look again \
             yourself."
        }),
        (false, _) => follow(office, id, Follow::Off).map(|()| "No longer followed."),
    };
    match done {
        Ok(text) => ToolOutput::text(text),
        Err(problem) => ToolOutput::error(problem),
    }
}
