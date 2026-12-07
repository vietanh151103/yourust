//! Audio playback module for YouRust wrapping `libmpv2` on a dedicated OS thread.

pub mod engine;
pub mod queue;

pub use engine::{
    build_ytdl_raw_options, EndReason, PlaybackState, PlayerCommand, PlayerConfig, PlayerError,
    PlayerEvent, PlayerHandle,
};
pub use queue::{PlayQueue, QueueItem, RepeatMode};

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File};
    use std::io::Write;
    use std::path::Path;
    use std::time::{Duration, Instant};

    fn write_test_wav(path: &Path, duration_secs: f32) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let sample_rate: u32 = 44_100;
        let channels: u16 = 2;
        let bits_per_sample: u16 = 16;
        let num_frames = (sample_rate as f32 * duration_secs) as u32;
        let data_bytes = num_frames * u32::from(channels) * u32::from(bits_per_sample / 8);
        let riff_size = 36 + data_bytes;
        let byte_rate = sample_rate * u32::from(channels) * u32::from(bits_per_sample / 8);
        let block_align = channels * (bits_per_sample / 8);

        let mut f = File::create(path)?;
        f.write_all(b"RIFF")?;
        f.write_all(&riff_size.to_le_bytes())?;
        f.write_all(b"WAVE")?;
        f.write_all(b"fmt ")?;
        f.write_all(&16u32.to_le_bytes())?;
        f.write_all(&1u16.to_le_bytes())?; // PCM
        f.write_all(&channels.to_le_bytes())?;
        f.write_all(&sample_rate.to_le_bytes())?;
        f.write_all(&byte_rate.to_le_bytes())?;
        f.write_all(&block_align.to_le_bytes())?;
        f.write_all(&bits_per_sample.to_le_bytes())?;
        f.write_all(b"data")?;
        f.write_all(&data_bytes.to_le_bytes())?;

        let frame = [0u8; 4];
        for _ in 0..num_frames {
            f.write_all(&frame)?;
        }
        Ok(())
    }

    #[test]
    fn plays_local_wav_updates_position_and_shuts_down_cleanly() {
        let wav_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("test-tmp")
            .join("t2-test-tone.wav");
        write_test_wav(&wav_path, 1.5).expect("create test wav");

        let config = PlayerConfig {
            audio_device_null: true,
            ..Default::default()
        };
        let (mut player, events) = PlayerHandle::spawn(config).expect("spawn player");

        let url = wav_path.to_str().expect("utf8 path").to_string();
        player
            .play_track(QueueItem::from_url(url).with_title("Test Tone"))
            .expect("send play_track");

        let mut saw_playing = false;
        let mut saw_position = false;
        let mut saw_volume_change = false;
        let mut saw_paused = false;
        let mut saw_eof = false;
        let mut sent_controls = false;

        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            match events.recv_timeout(Duration::from_millis(100)) {
                Ok(PlayerEvent::StateChanged(PlaybackState::Playing)) => {
                    saw_playing = true;
                    if !sent_controls {
                        sent_controls = true;
                        player.set_volume(55).expect("set volume");
                        player.pause().expect("pause");
                        player.resume().expect("resume");
                        player.seek_absolute(1.0).expect("seek near end");
                    }
                }
                Ok(PlayerEvent::StateChanged(PlaybackState::Paused)) => {
                    saw_paused = true;
                }
                Ok(PlayerEvent::VolumeChanged(55)) => {
                    saw_volume_change = true;
                }
                Ok(PlayerEvent::Position {
                    position_secs,
                    duration_secs,
                }) => {
                    if position_secs > 0.0 {
                        saw_position = true;
                    }
                    if let Some(dur) = duration_secs {
                        assert!(dur > 1.0 && dur < 2.0);
                    }
                }
                Ok(PlayerEvent::TrackEnded {
                    reason: EndReason::Eof,
                    ..
                }) => {
                    saw_eof = true;
                    break;
                }
                Ok(PlayerEvent::Error(e)) => panic!("unexpected player error: {e}"),
                Ok(_) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }

        player.shutdown();
        let _ = fs::remove_file(&wav_path);

        assert!(saw_playing, "expected Playing state");
        assert!(saw_paused, "expected Paused state");
        assert!(saw_volume_change, "expected VolumeChanged(55)");
        assert!(saw_position, "expected Position event with >0.0s");
        assert!(saw_eof, "expected TrackEnded(Eof)");
    }
}
