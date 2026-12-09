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
}

/// Ordered playback queue with current cursor and repeat mode.
#[derive(Debug, Default, Clone)]
pub struct PlayQueue {
    items: Vec<QueueItem>,
    current: Option<usize>,
    repeat: RepeatMode,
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
        self.current()
    }

    /// Appends an item to the end of the queue.
    pub fn push(&mut self, item: QueueItem) {
        self.items.push(item);
    }

    /// Inserts an item immediately after the current track (or at the start if idle).
    pub fn insert_next(&mut self, item: QueueItem) {
        let pos = match self.current {
            Some(idx) => (idx + 1).min(self.items.len()),
            None => 0,
        };
        self.items.insert(pos, item);
    }

    /// Removes the item at `index`, adjusting the current cursor if needed.
    pub fn remove(&mut self, index: usize) -> Option<QueueItem> {
        if index >= self.items.len() {
            return None;
        }
        let removed = self.items.remove(index);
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
        self.repeat = mode;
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
        match self.current {
            None => {
                self.current = Some(0);
            }
            Some(idx) if idx + 1 < self.items.len() => {
                self.current = Some(idx + 1);
            }
            Some(_) => match self.repeat {
                RepeatMode::All => self.current = Some(0),
                RepeatMode::Off | RepeatMode::One => return None,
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
            RepeatMode::Off | RepeatMode::All => self.next_track(),
        }
    }

    /// Moves to the previous track.
    pub fn previous(&mut self) -> Option<&QueueItem> {
        if self.items.is_empty() {
            self.current = None;
            return None;
        }
        match self.current {
            None => {
                self.current = Some(0);
            }
            Some(0) => match self.repeat {
                RepeatMode::All => self.current = Some(self.items.len() - 1),
                RepeatMode::Off | RepeatMode::One => return None,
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
