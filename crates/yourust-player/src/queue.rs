//! Playback queue state machine for YouRust.

/// Single playable item in the playback queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueItem {
    /// Stream URL or local file path passed to mpv `loadfile` for audio mode.
    pub url: String,
    /// Optional paired Official Music Video (`OMV`) watch URL for video mode.
    pub video_url: Option<String>,
    /// Optional human-readable track title.
    pub title: Option<String>,
    /// Optional opaque track ID (e.g. YouTube video ID).
    pub id: Option<String>,
}

impl QueueItem {
    /// Creates a queue item from a URL or file path.
    pub fn from_url(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            video_url: None,
            title: None,
            id: None,
        }
    }

    /// Attaches an optional paired Music Video watch URL for video mode.
    pub fn with_video_url(mut self, video_url: impl Into<String>) -> Self {
        self.video_url = Some(video_url.into());
        self
    }

    /// Returns the active URL for `mode` (paired `video_url` in Video mode if set, else `url`).
    pub fn active_url(&self, mode: crate::MediaMode) -> &str {
        match mode {
            crate::MediaMode::Audio => &self.url,
            crate::MediaMode::Video => self.video_url.as_deref().unwrap_or(&self.url),
        }
    }

    /// Attaches an optional display title.
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Attaches an optional track identifier.
    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }
}

/// Queue repeat behavior when reaching the end of a track or queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RepeatMode {
    #[default]
    Off,
    One,
    All,
    /// Replays the current track once, then resumes sequential playback.
    Once,
    /// Plays the remaining tracks in random order without revisiting them.
    Shuffle,
}

/// An edit expressed in queue storage indices, independent of the current shuffle order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueEdit {
    Move { from: usize, to: usize },
    Remove(usize),
    KeepCurrent,
}

impl QueueEdit {
    /// Where an index moves when an item is removed and inserted at its new position.
    pub fn index_after_move(index: usize, from: usize, to: usize) -> usize {
        if index == from {
            to
        } else if from < index && index <= to {
            index - 1
        } else if to <= index && index < from {
            index + 1
        } else {
            index
        }
    }
}

/// Ordered playback queue with current cursor and repeat mode.
#[derive(Debug, Default, Clone)]
pub struct PlayQueue {
    items: Vec<QueueItem>,
    current: Option<usize>,
    repeat: RepeatMode,
    shuffle_order: Vec<usize>,
}

impl PlayQueue {
    /// Creates an empty queue.
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces the entire queue and selects `start_index` if in bounds.
    pub fn set_queue(&mut self, items: Vec<QueueItem>, start_index: usize) -> Option<&QueueItem> {
        self.items = items;
        if self.items.is_empty() {
            self.current = None;
        } else {
            self.current = Some(start_index.min(self.items.len() - 1));
        }
        if self.repeat == RepeatMode::Shuffle {
            self.shuffle_order = (0..self.items.len()).collect();
            if let Some(index) = self.current {
                self.shuffle_order.swap(0, index);
                fastrand::shuffle(&mut self.shuffle_order[1..]);
            }
        }
        self.current()
    }

    /// Appends an item to the end of the queue.
    pub fn push(&mut self, item: QueueItem) {
        if self.repeat == RepeatMode::Shuffle {
            self.shuffle_order.push(self.items.len());
        }
        self.items.push(item);
    }

    /// Inserts an item immediately after the current track (or at the start if idle).
    pub fn insert_next(&mut self, item: QueueItem) {
        let pos = match self.current {
            Some(idx) => (idx + 1).min(self.items.len()),
            None => 0,
        };
        self.items.insert(pos, item);
        if self.repeat == RepeatMode::Shuffle {
            let insert_at = self.shuffle_cursor().map_or(0, |index| index + 1);
            for index in &mut self.shuffle_order {
                if *index >= pos {
                    *index += 1;
                }
            }
            self.shuffle_order.insert(insert_at, pos);
        }
    }

    /// Removes the item at `index`, adjusting the current cursor if needed.
    pub fn remove(&mut self, index: usize) -> Option<QueueItem> {
        if index >= self.items.len() {
            return None;
        }
        let removed = self.items.remove(index);
        if self.repeat == RepeatMode::Shuffle {
            self.shuffle_order.retain(|&entry| entry != index);
            for entry in &mut self.shuffle_order {
                if *entry > index {
                    *entry -= 1;
                }
            }
        }
        if self.items.is_empty() {
            self.current = None;
        } else if let Some(cur) = self.current {
            if index < cur {
                self.current = Some(cur - 1);
            } else if index == cur {
                self.current = Some(cur.min(self.items.len() - 1));
            }
        }
        Some(removed)
    }

    /// Clears all items and resets the current cursor.
    pub fn clear(&mut self) {
        self.items.clear();
        self.current = None;
        self.shuffle_order.clear();
    }

    /// Applies an edit and reports whether the loaded track has to be replaced.
    pub(crate) fn edit(&mut self, edit: QueueEdit) -> Option<bool> {
        match edit {
            QueueEdit::Move { from, to } if from < self.len() && to < self.len() && from != to => {
                if self.repeat == RepeatMode::Shuffle {
                    let source = self.shuffle_order.iter().position(|&index| index == from)?;
                    let destination = self.shuffle_order.iter().position(|&index| index == to)?;
                    self.shuffle_order.remove(source);
                    self.shuffle_order.insert(destination, from);
                } else {
                    let item = self.items.remove(from);
                    self.items.insert(to, item);
                    self.current = self
                        .current
                        .map(|index| QueueEdit::index_after_move(index, from, to));
                }
                Some(false)
            }
            QueueEdit::Remove(index) => {
                let replacing = self.current == Some(index);
                let successor = replacing.then(|| self.upcoming_index(1)).flatten();
                self.remove(index)?;
                if replacing {
                    self.current = successor.map(|next| if next > index { next - 1 } else { next });
                }
                Some(replacing)
            }
            QueueEdit::KeepCurrent => {
                if let Some(index) = self.current {
                    let item = self.items.remove(index);
                    self.set_queue(vec![item], 0);
                } else {
                    self.clear();
                }
                Some(false)
            }
            _ => None,
        }
    }

    /// Returns the currently selected item, if any.
    pub fn current(&self) -> Option<&QueueItem> {
        self.current.and_then(|idx| self.items.get(idx))
    }

    /// Returns a mutable reference to the currently selected item, if any.
    pub fn current_mut(&mut self) -> Option<&mut QueueItem> {
        self.current.and_then(|idx| self.items.get_mut(idx))
    }

    /// Returns the current cursor index.
    pub fn current_index(&self) -> Option<usize> {
        self.current
    }

    /// Returns the number of items in the queue.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Returns true if the queue has no items.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Returns all queued items.
    pub fn items(&self) -> &[QueueItem] {
        &self.items
    }

    /// Returns the active repeat mode.
    pub fn repeat_mode(&self) -> RepeatMode {
        self.repeat
    }

    /// Updates the repeat mode.
    pub fn set_repeat_mode(&mut self, mode: RepeatMode) {
        if self.repeat == mode {
            return;
        }
        self.repeat = mode;
        self.shuffle_order.clear();
        if mode == RepeatMode::Shuffle {
            self.shuffle_order.extend(0..self.items.len());
            let start = self.current.map_or(0, |index| index + 1);
            fastrand::shuffle(&mut self.shuffle_order[start..]);
        }
    }

    /// Returns the playback order in shuffle mode, using the original queue indices.
    pub fn shuffled_indices(&self) -> Option<&[usize]> {
        (self.repeat == RepeatMode::Shuffle).then_some(self.shuffle_order.as_slice())
    }

    fn shuffle_cursor(&self) -> Option<usize> {
        let current = self.current?;
        self.shuffle_order
            .iter()
            .position(|&index| index == current)
    }

    /// Looks at a following track without moving the cursor.
    pub(crate) fn upcoming(&self, offset: usize) -> Option<&QueueItem> {
        self.items.get(self.upcoming_index(offset)?)
    }

    fn upcoming_index(&self, offset: usize) -> Option<usize> {
        if self.repeat == RepeatMode::Shuffle {
            return self
                .shuffle_order
                .get(self.shuffle_cursor()? + offset)
                .copied();
        }
        let current = self.current?;
        let next = current + offset;
        if self.repeat == RepeatMode::All && next >= self.items.len() {
            let wrapped = next % self.items.len();
            return (wrapped != current).then_some(wrapped);
        }
        (next < self.items.len()).then_some(next)
    }

    /// Jumps directly to `index` if valid.
    pub fn jump_to(&mut self, index: usize) -> Option<&QueueItem> {
        if index < self.items.len() {
            self.current = Some(index);
            self.current()
        } else {
            None
        }
    }

    /// Advances to the next track due to user request (`Next`).
    pub fn next_track(&mut self) -> Option<&QueueItem> {
        if self.items.is_empty() {
            self.current = None;
            return None;
        }
        if self.repeat == RepeatMode::Shuffle {
            let next = self.shuffle_cursor().map_or(0, |index| index + 1);
            return self.jump_to(*self.shuffle_order.get(next)?);
        }
        match self.current {
            None => {
                self.current = Some(0);
            }
            Some(idx) if idx + 1 < self.items.len() => {
                self.current = Some(idx + 1);
            }
            Some(_) => match self.repeat {
                RepeatMode::All => self.current = Some(0),
                _ => return None,
            },
        }
        self.current()
    }

    /// Advances automatically when the current track finishes naturally (EOF).
    pub fn advance_on_eof(&mut self) -> Option<&QueueItem> {
        if self.items.is_empty() {
            self.current = None;
            return None;
        }
        match self.repeat {
            RepeatMode::One => self.current(),
            RepeatMode::Once => {
                self.repeat = RepeatMode::Off;
                self.current()
            }
            _ => self.next_track(),
        }
    }

    /// Moves to the previous track.
    pub fn previous(&mut self) -> Option<&QueueItem> {
        if self.items.is_empty() {
            self.current = None;
            return None;
        }
        if self.repeat == RepeatMode::Shuffle {
            let previous = self.shuffle_cursor()?.checked_sub(1)?;
            return self.jump_to(*self.shuffle_order.get(previous)?);
        }
        match self.current {
            None => {
                self.current = Some(0);
            }
            Some(0) => match self.repeat {
                RepeatMode::All => self.current = Some(self.items.len() - 1),
                _ => return None,
            },
            Some(idx) => {
                self.current = Some(idx - 1);
            }
        }
        self.current()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_items() -> Vec<QueueItem> {
        vec![
            QueueItem::from_url("track://1").with_title("One"),
            QueueItem::from_url("track://2").with_title("Two"),
            QueueItem::from_url("track://3").with_title("Three"),
        ]
    }

    #[test]
    fn editing_sequential_queue_keeps_loaded_track_and_changes_what_plays_next() {
        let mut queue = PlayQueue::new();
        queue.set_queue(sample_items(), 0);
        assert_eq!(queue.edit(QueueEdit::Move { from: 2, to: 1 }), Some(false));
        assert_eq!(
            queue.current().expect("retained current track").url,
            "track://1"
        );
        assert_eq!(
            queue.upcoming(1).expect("next queued track").url,
            "track://3"
        );
        assert_eq!(queue.edit(QueueEdit::Remove(1)), Some(false));
        assert_eq!(
            queue.advance_on_eof().expect("next track after EOF").url,
            "track://2"
        );
        assert_eq!(queue.edit(QueueEdit::KeepCurrent), Some(false));
        assert_eq!(queue.current_index(), Some(0));
        assert_eq!(
            queue.current().expect("retained current track").url,
            "track://2"
        );
        assert!(queue.upcoming(1).is_none());
    }

    #[test]
    fn shuffled_edits_follow_the_visible_order_and_preserve_item_indices() {
        let mut queue = PlayQueue::new();
        queue.set_queue(sample_items(), 0);
        queue.set_repeat_mode(RepeatMode::Shuffle);
        let order = queue.shuffled_indices().expect("shuffle order").to_vec();
        assert_eq!(
            queue.edit(QueueEdit::Move {
                from: order[2],
                to: order[1]
            }),
            Some(false)
        );
        assert_eq!(queue.current_index(), Some(order[0]));
        assert_eq!(
            queue.shuffled_indices().expect("shuffle order"),
            &[order[0], order[2], order[1]]
        );
        let expected = queue.items()[order[2]].url.clone();
        assert_eq!(queue.edit(QueueEdit::Remove(order[0])), Some(true));
        assert_eq!(
            queue.current().expect("retained current track").url,
            expected
        );
    }

    #[test]
    fn queue_navigation_and_repeat_modes() {
        let mut q = PlayQueue::new();
        assert!(q.is_empty());

        let first = q.set_queue(sample_items(), 0).expect("first item");
        assert_eq!(first.url, "track://1");
        assert_eq!(q.current_index(), Some(0));

        assert_eq!(q.next_track().expect("second").url, "track://2");
        assert_eq!(q.next_track().expect("third").url, "track://3");
        assert!(q.next_track().is_none());

        q.set_repeat_mode(RepeatMode::One);
        assert_eq!(q.advance_on_eof().expect("repeat one").url, "track://3");

        q.set_repeat_mode(RepeatMode::All);
        assert_eq!(q.advance_on_eof().expect("wrap to start").url, "track://1");
        assert_eq!(q.previous().expect("wrap to end").url, "track://3");
    }

    #[test]
    fn repeat_once_replays_one_time_then_advances() {
        let mut queue = PlayQueue::new();
        queue.set_queue(sample_items(), 0);
        queue.set_repeat_mode(RepeatMode::Once);

        assert_eq!(queue.advance_on_eof().expect("replay").url, "track://1");
        assert_eq!(queue.repeat_mode(), RepeatMode::Off);
        assert_eq!(queue.advance_on_eof().expect("advance").url, "track://2");
    }

    #[test]
    fn shuffled_order_keeps_current_track_and_honors_play_next() {
        let mut queue = PlayQueue::new();
        queue.set_repeat_mode(RepeatMode::Shuffle);
        queue.set_queue(sample_items(), 2);
        queue.insert_next(QueueItem::from_url("track://inserted"));

        assert_eq!(queue.current_index(), Some(2));
        assert_eq!(queue.upcoming(1).expect("preview").url, "track://inserted");
        assert_eq!(
            queue.next_track().expect("inserted").url,
            "track://inserted"
        );
        assert_eq!(queue.previous().expect("original").url, "track://3");

        let remaining: std::collections::HashSet<_> =
            std::iter::from_fn(|| queue.next_track().map(|item| item.url.clone())).collect();
        assert_eq!(remaining.len(), 3);
        assert!(!remaining.contains("track://3"));
        queue.set_repeat_mode(RepeatMode::Off);
        assert!(queue.shuffled_indices().is_none());
        assert_eq!(queue.items()[0].url, "track://1");
    }

    #[test]
    fn insert_next_and_remove_adjust_cursor() {
        let mut q = PlayQueue::new();
        q.set_queue(sample_items(), 1);
        q.insert_next(QueueItem::from_url("track://inserted"));
        assert_eq!(q.len(), 4);
        assert_eq!(q.next_track().expect("inserted").url, "track://inserted");
        assert_eq!(q.current_index(), Some(2));

        let removed = q.remove(0).expect("remove index 0");
        assert_eq!(removed.url, "track://1");
        assert_eq!(q.current_index(), Some(1));
        assert_eq!(q.current().expect("still inserted").url, "track://inserted");
    }
}
