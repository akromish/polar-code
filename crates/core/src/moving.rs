use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::event::{Attachment, Image, Item, ItemKind};
use crate::handoff::Handoff;
use crate::paths;
use crate::state::ChatState;
use crate::store::ThreadStore;
use crate::thread::{META_VERSION, ThreadId, ThreadMeta};
use crate::transcript::new_item_id;
use crate::worktree::parcel::{self, Carried};
use crate::worktree::{self, Worktree};

pub use crate::worktree::parcel::commits_in;

const FILES_STAYED: &str =
    "Only the conversation moved. The files in the chat's folder are still on the other machine.";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Luggage {
    pub meta: Box<ThreadMeta>,
    pub items: Vec<Item>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<Carried>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Arrival {
    pub chat: ThreadId,
    pub base: PathBuf,
    pub own_folders: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Landed {
    pub meta: Box<ThreadMeta>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
}

impl Luggage {
    pub fn last_item(&self) -> &str {
        self.items.last().map_or("", |item| &item.id)
    }
}

pub fn may_leave(meta: &ThreadMeta, state: Option<&ChatState>) -> Result<()> {
    if let Some(state) = state {
        if state.transcript().is_turn_active() {
            bail!("It is working. Stop it, or wait until its turn has ended.");
        }
        if state.background().running().next().is_some() {
            bail!("It still has work running in the background. Stop that first.");
        }
    }
    if !meta.queue.is_empty() {
        bail!("Messages are waiting in it. Send or remove them first.");
    }
    Ok(())
}

pub fn consequence(meta: &ThreadMeta, from: &str) -> String {
    match &meta.repo {
        None => format!(
            "This chat has no repo attached, so no files will move. Only its conversation goes \
             along. What is in its folder, and any repository it made elsewhere, stays on {from}. \
             The chat is then removed from {from}."
        ),
        Some(repo) => format!(
            "It goes on there with its conversation. If {repo} is a git repository, its commits \
             and uncommitted changes go along, into a new worktree. Otherwise its files stay. \
             The chat is then removed from {from}. Files that git ignores, files outside {repo} \
             and files you attached stay behind."
        ),
    }
}

pub fn folder_for(base: &Path, repo: Option<&str>) -> Result<PathBuf> {
    let Some(repo) = repo else {
        return Ok(base.to_owned());
    };
    let is_inside = Path::new(repo)
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    if repo.is_empty() || !is_inside {
        bail!("\"{repo}\" is not the name of a folder.");
    }
    Ok(base.join(repo))
}

pub fn history_of(meta: &ThreadMeta) -> Result<Vec<String>> {
    parcel::history_of(&meta.working_dir, meta.worktree.as_ref())
}

pub fn repo_with(history: &[String], base: &Path, likely: &str) -> Result<Option<String>> {
    folder_for(base, Some(likely))?;
    if history.is_empty() {
        return Ok(Some(likely.to_owned()));
    }
    let names = paths::visible_folders(base);
    Ok(parcel::repository_with(history, base, likely, &names))
}

pub fn worktree_left_by(id: &ThreadId, chats: &[ThreadMeta]) -> Option<Worktree> {
    let meta = chats.iter().find(|meta| meta.id == *id)?;
    let worktree = meta.worktree.as_ref()?;
    let is_holder = worktree::holder(&worktree.path, chats)?.id == *id;
    let is_shared = chats
        .iter()
        .any(|other| other.id != *id && other.working_dir.starts_with(&worktree.path));
    (is_holder && !is_shared).then(|| worktree.clone())
}

pub fn pack(store: &ThreadStore, meta: ThreadMeta, known: Option<&[String]>) -> Result<Luggage> {
    let mut items = store.load_items(&meta.id)?;
    if items.is_empty() {
        bail!("There is nothing in this chat yet.");
    }
    for item in &mut items {
        if let ItemKind::UserMessage { sent_from, .. } = &mut item.kind {
            *sent_from = None;
        }
    }
    let own = meta.worktree.as_ref();
    let is_away = own.is_some_and(|worktree| !worktree.is_there());
    if !is_away && !meta.working_dir.is_dir() {
        bail!("Its folder {} is gone.", meta.working_dir.display());
    }
    let has_code =
        meta.repo.is_some() && (is_away || worktree::Source::of(&meta.working_dir).is_ok());
    let code = match (has_code, known) {
        (false, _) => None,
        (true, None) => bail!(
            "On the other machine {} is not a git repository with a commit. Clone it there first.",
            meta.repo.as_deref().unwrap_or("the folder for repos")
        ),
        (true, Some(known)) => Some(
            parcel::pack(&meta.working_dir, own, known)
                .map_err(|error| anyhow::anyhow!("Its files could not be packed: {error:#}."))?,
        ),
    };
    let images = images_in(&items)
        .into_iter()
        .filter(|file| {
            let path = store.image_path(&meta.id, file);
            path.is_some_and(|path| path.is_file())
        })
        .collect();
    Ok(Luggage {
        meta: Box::new(meta),
        items,
        images,
        code,
    })
}

fn images_in(items: &[Item]) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for item in items {
        match &item.kind {
            ItemKind::UserMessage { attachments, .. } => {
                found.extend(
                    attachments
                        .iter()
                        .filter_map(|attachment| match attachment {
                            Attachment::Image { file, .. } => Some(file.clone()),
                            Attachment::File { .. } | Attachment::Chat(_) => None,
                        }),
                );
            }
            ItemKind::ToolCall { images, .. } => {
                found.extend(images.iter().filter_map(|image| match image {
                    Image::Saved { file, .. } => Some(file.clone()),
                    Image::Inline { .. } => None,
                }));
            }
            _ => {}
        }
    }
    found
}

pub fn land(store: &ThreadStore, luggage: Luggage, arrival: Arrival) -> Result<Landed> {
    let Luggage {
        meta, items, code, ..
    } = luggage;
    if ThreadId::parse(arrival.chat.as_str()).is_none() {
        bail!("{} is not the name of a chat.", arrival.chat);
    }
    if store.load_meta(&arrival.chat).is_some() {
        bail!("This chat has already arrived.");
    }
    let folder = folder_for(&arrival.base, arrival.repo.as_deref())?;
    let wants_folder = code.is_none() && (arrival.repo.is_none() || !folder.is_dir());
    let (folder, repo) = match wants_folder {
        true => (arrival.own_folders, None),
        false => (folder, arrival.repo),
    };
    if !wants_folder && !folder.is_dir() {
        bail!(
            "There is no folder {} on the other machine.",
            folder.display()
        );
    }
    let unpacked = match &code {
        None => None,
        Some(code) => {
            let named = store.list()?.into_iter().filter_map(|chat| chat.worktree);
            let named: Vec<PathBuf> = named.map(|worktree| worktree.path).collect();
            let request = meta.worktree.as_ref();
            let request = request.and_then(|worktree| worktree.request.as_deref());
            let unpacked = parcel::unpack(code, &folder, &meta.title, &named, request)
                .with_context(|| format!("Its files could not be put into {}", folder.display()))?;
            Some(unpacked)
        }
    };
    let (worktree, working_dir, problems) = match &unpacked {
        None => (None, folder, vec![FILES_STAYED.to_owned()]),
        Some(unpacked) => (
            Some(match &meta.worktree {
                Some(own) => unpacked.worktree_begun_with(own),
                None => unpacked.created.worktree.clone(),
            }),
            unpacked.created.working_dir.clone(),
            unpacked.created.problems.clone(),
        ),
    };
    let from = match &meta.handoff {
        Some(unread) if !unread.announced => unread.from.clone(),
        _ => meta.harness.clone(),
    };
    let meta = ThreadMeta {
        version: META_VERSION,
        id: arrival.chat.clone(),
        repo,
        working_dir,
        worktree,
        wants_worktree: false,
        wants_folder,
        own_folder: false,
        carried: None,
        starts_on: None,
        beside: None,
        session: None,
        rewound: false,
        handoff: Some(Handoff {
            from,
            seen: None,
            announced: false,
        }),
        parked: Vec::new(),
        queue: Vec::new(),
        parent: None,
        reports_to: Vec::new(),
        machine: None,
        ..*meta
    };
    let moved = Item {
        id: new_item_id(),
        kind: ItemKind::MachineChanged {
            from: arrival.from,
            to: arrival.to,
        },
    };
    let saved = fs::create_dir_all(store.thread_dir(&arrival.chat))
        .map_err(anyhow::Error::from)
        .and_then(|()| {
            let mut items = items.iter().chain([&moved]);
            items.try_for_each(|item| store.append_item(&arrival.chat, item))
        })
        .and_then(|()| store.save_meta(&meta));
    if let Err(error) = saved {
        store.delete(&arrival.chat).ok();
        if let Some(unpacked) = unpacked {
            unpacked.undo();
        }
        return Err(error);
    }
    Ok(Landed {
        meta: Box::new(meta),
        problems,
    })
}
