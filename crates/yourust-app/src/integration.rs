//! Glue between the UI state and optional system integrations (Discord Rich Presence worker).

use log::{debug, warn};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use yourust_platform::{DiscordActivity, DiscordRpcClient};

/// Discord rate-limits presence updates (about 5 per 20 s); keep a safe gap.
const DISCORD_MIN_UPDATE_GAP: Duration = Duration::from_secs(5);
/// Wait before retrying when Discord is not running.
const DISCORD_RECONNECT_GAP: Duration = Duration::from_secs(60);

enum DiscordCommand {
    Update(Option<Box<DiscordActivity>>),
    Stop,
}

/// Background worker owning the Discord IPC connection.
///
/// Sleeps on its channel while idle; coalesces bursts of updates; never spins.
pub struct DiscordWorker {
    tx: Sender<DiscordCommand>,
    thread: Option<JoinHandle<()>>,
}

impl DiscordWorker {
    /// Spawns the worker for the given Discord application client id.
    pub fn spawn(client_id: String) -> Option<Self> {
        let (tx, rx) = mpsc::channel::<DiscordCommand>();
        let thread = thread::Builder::new()
            .name("yourust-discord".to_string())
            .spawn(move || {
                let mut client: Option<DiscordRpcClient<std::fs::File>> = None;
                let mut pending: Option<Option<Box<DiscordActivity>>> = None;
                let mut last_sent: Option<Instant> = None;
                let mut last_connect_fail: Option<Instant> = None;
                loop {
                    let wait = match (&pending, last_sent) {
                        (Some(_), Some(t)) => DISCORD_MIN_UPDATE_GAP.saturating_sub(t.elapsed()),
                        (Some(_), None) => Duration::ZERO,
                        (None, _) => Duration::from_secs(3600),
                    };
                    match rx.recv_timeout(wait) {
                        Ok(DiscordCommand::Update(act)) => {
                            pending = Some(act);
                            continue;
                        }
                        Ok(DiscordCommand::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => {}
                    }
                    let Some(act) = pending.take() else {
                        continue;
                    };
                    if client.is_none() {
                        if last_connect_fail.is_some_and(|t| t.elapsed() < DISCORD_RECONNECT_GAP) {
                            continue;
                        }
                        match DiscordRpcClient::connect(&client_id) {
                            Ok(c) => client = Some(c),
                            Err(err) => {
                                debug!("Discord RPC not available: {err}");
                                last_connect_fail = Some(Instant::now());
                                continue;
                            }
                        }
                    }
                    if let Some(ref mut c) = client {
                        if let Err(err) = c.set_activity(act.as_deref()) {
                            warn!("Discord RPC update failed, will reconnect: {err}");
                            client = None;
                        }
                    }
                    last_sent = Some(Instant::now());
                }
                if let Some(mut c) = client {
                    let _ = c.set_activity(None);
                }
            })
            .ok()?;
        Some(Self {
            tx,
            thread: Some(thread),
        })
    }

    /// Queues a presence update (`None` clears it).
    pub fn update(&self, activity: Option<DiscordActivity>) {
        let _ = self.tx.send(DiscordCommand::Update(activity.map(Box::new)));
    }
}

impl Drop for DiscordWorker {
    fn drop(&mut self) {
        let _ = self.tx.send(DiscordCommand::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Builds a Discord activity from the current playback state.
pub fn build_discord_activity(
    title: &str,
    artist: &str,
    playing: bool,
    position_secs: f64,
    duration_secs: f64,
) -> DiscordActivity {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (start_unix, end_unix) = if playing && position_secs.is_finite() && position_secs >= 0.0 {
        let start = now - position_secs.round() as i64;
        let end = (duration_secs.is_finite() && duration_secs > 1.0)
            .then(|| start + duration_secs.round() as i64);
        (Some(start), end)
    } else {
        (None, None)
    };
    let state = if playing {
        artist.to_string()
    } else {
        format!("Tạm dừng • {artist}")
    };
    DiscordActivity {
        details: title.to_string(),
        state,
        start_unix,
        end_unix,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_playing_and_paused_activities() {
        let playing = build_discord_activity("Song", "Artist", true, 30.0, 200.0);
        let (Some(start), Some(end)) = (playing.start_unix, playing.end_unix) else {
            panic!("playing activity must have timestamps");
        };
        assert_eq!(end - start, 200);
        assert_eq!(playing.state, "Artist");

        let paused = build_discord_activity("Song", "Artist", false, 30.0, 200.0);
        assert!(paused.start_unix.is_none() && paused.end_unix.is_none());
        assert!(paused.state.starts_with("Tạm dừng"));
    }
}
