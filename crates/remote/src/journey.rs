use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use polar_core::moving::{self, Arrival, Landed, Luggage};
use polar_core::{ThreadId, ThreadMeta, ThreadStore};

use crate::link::Link;
use crate::wire::{Ask, Bytes};

#[derive(Clone)]
pub enum End {
    Here(ThreadStore),
    There(Link),
}

pub struct Journey {
    pub meta: ThreadMeta,
    pub from: End,
    pub to: End,
    pub arrival: Arrival,
}

pub struct Moved {
    pub landed: Landed,
    pub last_item: String,
}

impl Journey {
    pub async fn travel(self) -> Result<Moved> {
        let chat = self.arrival.chat.clone();
        let to = self.to.clone();
        let arrived = self.carry().await;
        if arrived.is_err() {
            to.forget(chat).await.ok();
        }
        arrived
    }

    async fn carry(self) -> Result<Moved> {
        let Self {
            meta,
            from,
            to,
            mut arrival,
        } = self;
        let left = meta.id.clone();
        if let Some(repo) = &meta.repo {
            let history = from.history_of(&meta).await?;
            let found = to.repo_with(history, &arrival.base, repo).await?;
            let found = found.with_context(|| {
                format!(
                    "No folder in {} there is a copy of the repository {repo}. Clone it there first.",
                    arrival.base.display()
                )
            })?;
            arrival.repo = Some(found);
        }
        let known = match &arrival.repo {
            Some(repo) => {
                let folder = moving::folder_for(&arrival.base, Some(repo))?;
                to.commits_in(folder).await?
            }
            None => None,
        };
        let luggage = from.pack(meta, known).await?;
        for file in &luggage.images {
            let bytes = from.image(&left, file).await?;
            to.keep_image(&arrival.chat, file, bytes).await?;
        }
        let last_item = luggage.last_item().to_owned();
        let landed = to.land(luggage, arrival).await?;
        Ok(Moved { landed, last_item })
    }
}

impl End {
    async fn history_of(&self, meta: &ThreadMeta) -> Result<Vec<String>> {
        match self {
            Self::Here(_) => moving::history_of(meta),
            Self::There(link) => link.ask(Ask::HistoryOf(meta.id.clone())).get().await,
        }
    }

    async fn repo_with(
        &self,
        history: Vec<String>,
        base: &Path,
        likely: &str,
    ) -> Result<Option<String>> {
        match self {
            Self::Here(_) => moving::repo_with(&history, base, likely),
            Self::There(link) => {
                let ask = Ask::RepoWith {
                    history,
                    base: base.to_owned(),
                    likely: likely.to_owned(),
                };
                link.ask(ask).get().await
            }
        }
    }

    async fn commits_in(&self, folder: PathBuf) -> Result<Option<Vec<String>>> {
        match self {
            Self::Here(_) => moving::commits_in(&folder),
            Self::There(link) => link.ask(Ask::CommitsIn(folder)).get().await,
        }
    }

    async fn pack(&self, meta: ThreadMeta, known: Option<Vec<String>>) -> Result<Luggage> {
        match self {
            Self::Here(store) => moving::pack(store, meta, known.as_deref()),
            Self::There(link) => {
                let chat = meta.id;
                link.ask(Ask::Pack { chat, known }).get().await
            }
        }
    }

    async fn image(&self, chat: &ThreadId, file: &str) -> Result<Bytes> {
        match self {
            Self::Here(store) => {
                let path = store.image_path(chat, file);
                let path = path.context("this is not the name of an image")?;
                Ok(Bytes(std::fs::read(path)?))
            }
            Self::There(link) => {
                let (chat, file) = (chat.clone(), file.to_owned());
                link.ask(Ask::Image { chat, file }).get().await
            }
        }
    }

    async fn keep_image(&self, chat: &ThreadId, file: &str, bytes: Bytes) -> Result<()> {
        match self {
            Self::Here(store) => store.keep_image(chat, file, &bytes.0),
            Self::There(link) => {
                let (chat, file) = (chat.clone(), file.to_owned());
                link.ask(Ask::KeepImage { chat, file, bytes }).get().await
            }
        }
    }

    async fn land(&self, luggage: Luggage, arrival: Arrival) -> Result<Landed> {
        match self {
            Self::Here(store) => moving::land(store, luggage, arrival),
            Self::There(link) => {
                let luggage = Box::new(luggage);
                link.ask(Ask::Land { luggage, arrival }).get().await
            }
        }
    }

    pub async fn forget(&self, chat: ThreadId) -> Result<()> {
        match self {
            Self::Here(store) => {
                let worktree = store.load_meta(&chat).and_then(|meta| meta.worktree);
                store.delete(&chat)?;
                worktree.map_or(Ok(()), |worktree| worktree.remove().map(drop))
            }
            Self::There(link) => {
                let with_worktree = true;
                link.ask(Ask::Delete {
                    chat,
                    with_worktree,
                })
                .get()
                .await
            }
        }
    }
}
