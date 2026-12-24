use serde::{Deserialize, Serialize};

use super::{Changed, Count, Files, Kind};

const LONGEST_LINE: usize = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mark {
    Kept,
    Added,
    Removed,
}

impl Mark {
    pub fn sign(self) -> char {
        match self {
            Self::Kept => ' ',
            Self::Added => '+',
            Self::Removed => '-',
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Line {
    pub mark: Mark,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new: Option<u32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub follows_gap: bool,
    pub text: String,
}

fn shown(text: &str) -> String {
    let mut plain = text
        .chars()
        .filter(|letter| *letter == '\t' || !letter.is_control());
    let mut shown: String = plain.by_ref().take(LONGEST_LINE).collect();
    if plain.next().is_some() {
        shown.push('\u{2026}');
    }
    shown
}

pub(super) fn all_added(text: &str) -> Vec<Line> {
    let lines = (1..).zip(text.lines());
    lines
        .map(|(number, text)| Line {
            mark: Mark::Added,
            old: None,
            new: Some(number),
            follows_gap: false,
            text: shown(text),
        })
        .collect()
}

struct Span {
    next: u32,
    left: u32,
}

impl Span {
    fn of(text: &str) -> Option<Self> {
        let (next, left) = text.split_once(',').unwrap_or((text, "1"));
        Some(Self {
            next: next.parse().ok()?,
            left: left.parse().ok()?,
        })
    }

    fn take(&mut self) -> Option<u32> {
        let number = self.next;
        self.next += 1;
        self.left = self.left.saturating_sub(1);
        Some(number)
    }
}

fn spans(line: &str) -> Option<(Span, Span)> {
    let mut words = line.strip_prefix("@@ ")?.split(' ');
    let old = Span::of(words.next()?.strip_prefix('-')?)?;
    let new = Span::of(words.next()?.strip_prefix('+')?)?;
    Some((old, new))
}

pub(super) fn lines(patch: &[u8]) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut hunk: Option<(Span, Span)> = None;
    let mut follows_gap = false;
    for line in patch.split(|byte| *byte == b'\n') {
        let line = String::from_utf8_lossy(line);
        let Some((old, new)) = hunk
            .as_mut()
            .filter(|(old, new)| old.left > 0 || new.left > 0)
        else {
            hunk = spans(&line);
            follows_gap |= hunk.is_some() && !lines.is_empty();
            continue;
        };
        let (mark, old, new) = match line.as_bytes().first() {
            Some(b'+') => (Mark::Added, None, new.take()),
            Some(b'-') => (Mark::Removed, old.take(), None),
            Some(b' ') | None => (Mark::Kept, old.take(), new.take()),
            Some(_) => continue,
        };
        lines.push(Line {
            mark,
            old,
            new,
            follows_gap: std::mem::take(&mut follows_gap),
            text: shown(line.get(1..).unwrap_or_default()),
        });
    }
    lines
}

pub(super) fn files(listed: &[u8]) -> Option<Files> {
    let mut files = Files::new();
    let mut parts = listed.split(|byte| *byte == 0).map(String::from_utf8_lossy);
    while let Some(part) = parts.next() {
        if part.is_empty() {
            break;
        }
        if part.starts_with(':') {
            let kind = match part.rsplit(' ').next()?.chars().next()? {
                'A' => Kind::Added,
                'D' => Kind::Deleted,
                'R' => Kind::Renamed,
                _ => Kind::Modified,
            };
            let first = parts.next()?.into_owned();
            let (path, was) = match kind {
                Kind::Renamed => (parts.next()?.into_owned(), Some(first)),
                _ => (first, None),
            };
            files.insert(
                path.clone(),
                Changed {
                    path,
                    was,
                    kind,
                    count: None,
                    diff: None,
                },
            );
            continue;
        }
        let mut words = part.splitn(3, '\t');
        let (added, removed, path) = (words.next()?, words.next()?, words.next()?);
        let path = match path.is_empty() {
            true => {
                parts.next()?;
                parts.next()?.into_owned()
            }
            false => path.to_owned(),
        };
        let count = added.parse().ok().zip(removed.parse().ok());
        if let Some(file) = files.get_mut(&path) {
            file.count = count.map(|(added, removed)| Count { added, removed });
        }
    }
    Some(files)
}
