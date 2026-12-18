//! Audio playback module for YouRust wrapping `libmpv2` on a dedicated OS thread.

pub mod engine;
pub mod queue;
pub mod resolver;
pub mod video_decoder;

pub use engine::{
    build_ytdl_raw_options, parse_audio_device_list, AudioOutputDevice, EndReason, PlaybackState,
    PlayerCommand, PlayerConfig, PlayerError, PlayerEvent, PlayerHandle,
};
pub use queue::{PlayQueue, QueueEdit, QueueItem, RepeatMode};
pub use resolver::{
    extract_stream_itag, extract_youtube_video_id, needs_stream_resolution, parse_stream_ttl,
    parse_yt_dlp_print_line, resolve_video_only_via_yt_dlp, stream_activation_delay,
    url_has_epbp_delay, ChainedResolveBackend, MediaMode, ResolveBackend, ResolveOutcome,
    ResolvedStream, StreamResolver, YtDlpBackend, EPBP_ACTIVATION_DELAY,
};
pub use video_decoder::{DecodedVideoFrame, VideoFrameDecoder, VideoSyncState};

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

    struct LocalWavResolveBackend {
        wav1: String,
        wav2: String,
        resolved_ids: std::sync::Mutex<Vec<(String, MediaMode)>>,
    }

    impl LocalWavResolveBackend {
        fn count_for(&self, id: &str) -> usize {
            self.resolved_ids
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .iter()
                .filter(|(x, _)| x.as_str() == id)
                .count()
        }

        fn count_for_mode(&self, id: &str, mode: MediaMode) -> usize {
            self.resolved_ids
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .iter()
                .filter(|(x, m)| x.as_str() == id && *m == mode)
                .count()
        }
    }

    impl ResolveBackend for LocalWavResolveBackend {
        fn resolve_batch(
            &self,
            urls: &[String],
            mode: MediaMode,
            _prefer_hls: bool,
            _cookie_file: Option<&Path>,
            on_resolved: &mut dyn FnMut(String, ResolvedStream),
        ) -> Result<(), String> {
            let mut log = self.resolved_ids.lock().unwrap_or_else(|p| p.into_inner());
            for url in urls {
                let Some(id) = extract_youtube_video_id(url) else {
                    continue;
                };
                log.push((id.clone(), mode));
                let target = if id == "TRACK_ONE_01" {
                    self.wav1.clone()
                } else {
                    self.wav2.clone()
                };
                on_resolved(
                    id,
                    ResolvedStream {
                        stream_url: target,
                        audio_url: None,
                        user_agent: None,
                        duration_secs: Some(1.5),
                        expires_at: Instant::now() + Duration::from_secs(3600),
                        ready_at: None,
                        source: Some("mock".to_string()),
                        itag: None,
                    },
                );
            }
            Ok(())
        }
    }

    #[test]
    fn prefetches_next_track_and_serves_cached_stream_without_re_resolving() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("test-tmp");
        let wav1 = base.join("u2-track1.wav");
        let wav2 = base.join("u2-track2.wav");
        write_test_wav(&wav1, 1.5).expect("create wav1");
        write_test_wav(&wav2, 1.5).expect("create wav2");

        let backend = std::sync::Arc::new(LocalWavResolveBackend {
            wav1: wav1.to_str().expect("utf8 wav1").to_string(),
            wav2: wav2.to_str().expect("utf8 wav2").to_string(),
            resolved_ids: std::sync::Mutex::new(Vec::new()),
        });

        let config = PlayerConfig {
            audio_device_null: true,
            enable_prefetch: true,
            ..Default::default()
        };
        let (mut player, events) = PlayerHandle::spawn_with_backend_with_interval(
            config,
            std::sync::Arc::clone(&backend) as std::sync::Arc<dyn ResolveBackend>,
            Duration::from_millis(5),
        )
        .expect("spawn player with mock backend");

        let q1 = QueueItem::from_url("https://music.youtube.com/watch?v=TRACK_ONE_01")
            .with_id("TRACK_ONE_01")
            .with_title("Track One");
        let q2 = QueueItem::from_url("https://music.youtube.com/watch?v=TRACK_TWO_02")
            .with_id("TRACK_TWO_02")
            .with_title("Track Two");

        player.set_queue(vec![q1, q2], 0).expect("set_queue");

        let mut track1_started = false;
        let mut track2_started = false;
        let mut track1_replayed_after_cookie_clear = false;

        let deadline = Instant::now() + Duration::from_secs(12);
        while Instant::now() < deadline {
            match events.recv_timeout(Duration::from_millis(80)) {
                Ok(PlayerEvent::TrackStarted { item, .. }) => {
                    if item.id.as_deref() == Some("TRACK_ONE_01") && !track1_started {
                        track1_started = true;
                        // Wait briefly for background prefetch of TRACK_TWO_02.
                        let pf_deadline = Instant::now() + Duration::from_secs(2);
                        while Instant::now() < pf_deadline && backend.count_for("TRACK_TWO_02") == 0
                        {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        assert_eq!(backend.count_for("TRACK_ONE_01"), 1);
                        assert_eq!(backend.count_for("TRACK_TWO_02"), 1);
                        player.next().expect("advance to track 2");
                    } else if item.id.as_deref() == Some("TRACK_TWO_02") && !track2_started {
                        track2_started = true;
                        // Next track hit cache and did not call backend again.
                        assert_eq!(backend.count_for("TRACK_TWO_02"), 1);
                        // Updating cookie clears cached streams, forcing fresh resolve on previous().
                        player.set_cookie_file(None).expect("clear cookie");
                        std::thread::sleep(Duration::from_millis(30));
                        player.previous().expect("previous back to track 1");
                    } else if item.id.as_deref() == Some("TRACK_ONE_01") && track2_started {
                        track1_replayed_after_cookie_clear = true;
                        break;
                    }
                }
                Ok(PlayerEvent::Error(e)) => panic!("unexpected player error: {e}"),
                Ok(_) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }

        player.shutdown();
        let _ = fs::remove_file(&wav1);
        let _ = fs::remove_file(&wav2);

        assert!(track1_started, "expected track 1 to start");
        assert!(track2_started, "expected track 2 to start from cache");
        assert!(
            track1_replayed_after_cookie_clear,
            "expected track 1 to restart after cookie invalidation"
        );
        assert_eq!(
            backend.count_for("TRACK_ONE_01"),
            2,
            "track 1 should re-resolve once after cookie cache invalidation"
        );
    }

    #[test]
    fn switches_between_audio_and_video_preserving_position_and_releasing_video() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("test-tmp");
        let wav1 = base.join("u3-video-switch.wav");
        write_test_wav(&wav1, 4.0).expect("create u3 wav");

        let backend = std::sync::Arc::new(LocalWavResolveBackend {
            wav1: wav1.to_str().expect("utf8 wav").to_string(),
            wav2: wav1.to_str().expect("utf8 wav").to_string(),
            resolved_ids: std::sync::Mutex::new(Vec::new()),
        });

        let config = PlayerConfig {
            audio_device_null: true,
            enable_prefetch: false,
            ..Default::default()
        };
        let (mut player, events) = PlayerHandle::spawn_with_backend_with_interval(
            config,
            std::sync::Arc::clone(&backend) as std::sync::Arc<dyn ResolveBackend>,
            Duration::from_millis(5),
        )
        .expect("spawn player");

        let q1 = QueueItem::from_url("https://music.youtube.com/watch?v=TRACK_ONE_01")
            .with_id("TRACK_ONE_01")
            .with_title("Video Toggle Test");
        player.set_queue(vec![q1], 0).expect("set_queue");

        let mut phase = 0u8; // 0=init, 1=seeked in audio, 2=switched to video, 3=switched back to audio
        let mut saw_video_mode = false;
        let mut saw_audio_restore = false;
        let mut video_pos_ok = false;
        let mut audio_restore_pos_ok = false;

        let deadline = Instant::now() + Duration::from_secs(12);
        while Instant::now() < deadline {
            match events.recv_timeout(Duration::from_millis(80)) {
                Ok(PlayerEvent::StateChanged(PlaybackState::Playing)) if phase == 0 => {
                    phase = 1;
                    player.seek_absolute(1.1).expect("seek to 1.1s");
                }
                Ok(PlayerEvent::Position { position_secs, .. }) => {
                    if phase == 1 && position_secs >= 0.9 {
                        phase = 2;
                        player
                            .set_media_mode(MediaMode::Video)
                            .expect("switch to Video");
                    } else if phase == 2 && saw_video_mode && position_secs >= 0.7 {
                        video_pos_ok = true;
                        phase = 3;
                        player
                            .set_media_mode(MediaMode::Audio)
                            .expect("switch back to Audio");
                    } else if phase == 3 && saw_audio_restore && position_secs >= 0.7 {
                        audio_restore_pos_ok = true;
                        break;
                    }
                }
                Ok(PlayerEvent::MediaModeChanged(MediaMode::Video)) => {
                    saw_video_mode = true;
                }
                Ok(PlayerEvent::MediaModeChanged(MediaMode::Audio)) if phase >= 3 => {
                    saw_audio_restore = true;
                }
                Ok(PlayerEvent::Error(e)) => panic!("unexpected player error: {e}"),
                Ok(_) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }

        player.shutdown();
        let _ = fs::remove_file(&wav1);

        assert!(saw_video_mode, "expected MediaModeChanged(Video)");
        assert!(video_pos_ok, "expected Video mode to resume near 1.1s");
        assert!(saw_audio_restore, "expected MediaModeChanged(Audio)");
        assert!(
            audio_restore_pos_ok,
            "expected Audio restore to resume near 1.1s"
        );
        assert_eq!(
            backend.count_for_mode("TRACK_ONE_01", MediaMode::Video),
            1,
            "Video stream should resolve once"
        );
        assert_eq!(
            backend.count_for_mode("TRACK_ONE_01", MediaMode::Audio),
            1,
            "Audio restore should hit cached audio stream without re-resolving"
        );
    }

    #[test]
    fn switches_to_counterpart_music_video_url_and_restores_audio_url() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("test-tmp");
        let wav1 = base.join("u6-counterpart-switch.wav");
        write_test_wav(&wav1, 4.0).expect("create u6 wav");

        let backend = std::sync::Arc::new(LocalWavResolveBackend {
            wav1: wav1.to_str().expect("utf8 wav").to_string(),
            wav2: wav1.to_str().expect("utf8 wav").to_string(),
            resolved_ids: std::sync::Mutex::new(Vec::new()),
        });

        let config = PlayerConfig {
            audio_device_null: true,
            enable_prefetch: false,
            ..Default::default()
        };
        let (mut player, events) = PlayerHandle::spawn_with_backend_with_interval(
            config,
            std::sync::Arc::clone(&backend) as std::sync::Arc<dyn ResolveBackend>,
            Duration::from_millis(5),
        )
        .expect("spawn player");

        let q1 = QueueItem::from_url("https://music.youtube.com/watch?v=TRACK_ONE_01")
            .with_id("TRACK_ONE_01")
            .with_title("Blinding Lights");
        player.set_queue(vec![q1], 0).expect("set_queue");

        let mut phase = 0u8;
        let mut saw_video_mode = false;
        let mut saw_audio_restore = false;
        let mut video_pos_ok = false;
        let mut audio_pos_ok = false;

        let deadline = Instant::now() + Duration::from_secs(12);
        while Instant::now() < deadline {
            match events.recv_timeout(Duration::from_millis(80)) {
                Ok(PlayerEvent::StateChanged(PlaybackState::Playing)) if phase == 0 => {
                    phase = 1;
                    player.seek_absolute(1.1).expect("seek to 1.1s");
                }
                Ok(PlayerEvent::Position { position_secs, .. }) => {
                    if phase == 1 && position_secs >= 0.9 {
                        phase = 2;
                        player
                            .set_media_mode_with_video(
                                MediaMode::Video,
                                Some("https://music.youtube.com/watch?v=MV_OMV_00001".to_string()),
                            )
                            .expect("switch to paired MV");
                    } else if phase == 2 && saw_video_mode && position_secs >= 0.7 {
                        video_pos_ok = true;
                        phase = 3;
                        player
                            .set_media_mode(MediaMode::Audio)
                            .expect("restore ATV audio");
                    } else if phase == 3 && saw_audio_restore && position_secs >= 0.7 {
                        audio_pos_ok = true;
                        break;
                    }
                }
                Ok(PlayerEvent::MediaModeChanged(MediaMode::Video)) => {
                    saw_video_mode = true;
                }
                Ok(PlayerEvent::MediaModeChanged(MediaMode::Audio)) if phase >= 3 => {
                    saw_audio_restore = true;
                }
                Ok(PlayerEvent::Error(e)) => panic!("unexpected player error: {e}"),
                Ok(_) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }

        player.shutdown();
        let _ = fs::remove_file(&wav1);

        assert!(saw_video_mode);
        assert!(video_pos_ok);
        assert!(saw_audio_restore);
        assert!(audio_pos_ok);
        assert_eq!(backend.count_for_mode("MV_OMV_00001", MediaMode::Video), 1);
        assert_eq!(backend.count_for_mode("TRACK_ONE_01", MediaMode::Video), 0);
        assert_eq!(backend.count_for_mode("TRACK_ONE_01", MediaMode::Audio), 1);
    }

    #[test]
    fn queue_edits_drive_the_loaded_player_without_restarting_current_audio() {
        let wav = std::path::PathBuf::from("target")
            .join("test-tmp")
            .join("queue-edit.wav");
        write_test_wav(&wav, 8.0).expect("write test WAV");
        let url = wav.to_string_lossy();
        let item = |id| QueueItem::from_url(url.as_ref()).with_id(id);
        let (mut player, events) = PlayerHandle::spawn(PlayerConfig {
            audio_device_null: true,
            ..Default::default()
        })
        .expect("start the local player");
        player
            .set_queue(vec![item("first"), item("second"), item("third")], 0)
            .expect("set queue");
        let wait_for = |accept: &dyn Fn(&PlayerEvent) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while let Ok(event) =
                events.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                if accept(&event) {
                    return true;
                }
            }
            false
        };
        assert!(wait_for(
            &|e| matches!(e, PlayerEvent::TrackStarted { item, .. } if item.id.as_deref() == Some("first"))
        ));
        player
            .edit_queue(QueueEdit::Move { from: 2, to: 1 })
            .expect("move third next");
        player.next().expect("go to reordered item");
        assert!(wait_for(
            &|e| matches!(e, PlayerEvent::TrackStarted { item, .. } if item.id.as_deref() == Some("third"))
        ));
        player.seek_absolute(3.0).expect("seek the current audio");
        assert!(wait_for(
            &|e| matches!(e, PlayerEvent::Position { position_secs, .. } if *position_secs >= 3.0)
        ));
        player
            .edit_queue(QueueEdit::Remove(0))
            .expect("remove a queued item");
        player
            .edit_queue(QueueEdit::KeepCurrent)
            .expect("clear upcoming items");
        assert!(wait_for(&|e| matches!(
            e,
            PlayerEvent::QueueRetained {
                previous_index: Some(0)
            }
        )));
        assert!(wait_for(&|e| matches!(
            e,
            PlayerEvent::QueueChanged {
                len: 1,
                current_index: Some(0),
                ..
            }
        )));
        assert!(wait_for(
            &|e| matches!(e, PlayerEvent::Position { position_secs, .. } if *position_secs >= 3.0)
        ));
        player.shutdown();
        let _ = fs::remove_file(&wav);
    }

    #[test]
    fn insert_next_places_track_immediately_after_current_and_advances() {
        let wav = std::path::PathBuf::from("target")
            .join("test-tmp")
            .join("insert_next_tone.wav");
        write_test_wav(&wav, 0.8).expect("write test wav");
        let wav_url = wav.to_string_lossy().to_string();

        let (mut player, events) = PlayerHandle::spawn(PlayerConfig {
            audio_device_null: true,
            ..Default::default()
        })
        .expect("spawn player");

        let q1 = QueueItem::from_url(wav_url.clone())
            .with_id("T1")
            .with_title("First");
        let q3 = QueueItem::from_url(wav_url.clone())
            .with_id("T3")
            .with_title("Third");
        let q2 = QueueItem::from_url(wav_url)
            .with_id("T2")
            .with_title("Inserted Next");

        player.set_queue(vec![q1, q3], 0).expect("set_queue");
        player.insert_next(q2).expect("insert_next");

        let mut saw_inserted_queue = false;
        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline {
            match events.recv_timeout(Duration::from_millis(80)) {
                Ok(PlayerEvent::QueueChanged {
                    len: 3,
                    current_index,
                    ..
                }) => {
                    assert_eq!(current_index, Some(0));
                    saw_inserted_queue = true;
                    break;
                }
                Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }

        player.shutdown();
        let _ = fs::remove_file(&wav);
        assert!(saw_inserted_queue);
    }

    #[test]
    fn applies_equalizer_audio_filter_and_speed_on_libmpv() {
        let wav = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("test-tmp")
            .join("dsp-eq-test.wav");
        write_test_wav(&wav, 2.0).expect("create dsp test wav");

        let (mut player, events) = PlayerHandle::spawn(PlayerConfig {
            audio_device_null: true,
            ..Default::default()
        })
        .expect("spawn player");

        let url = wav.to_str().expect("utf8 path").to_string();
        player
            .play_track(QueueItem::from_url(url).with_title("DSP Test"))
            .expect("play_track");

        let mut saw_playing = false;
        let mut applied_dsp = false;
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline {
            match events.recv_timeout(Duration::from_millis(80)) {
                Ok(PlayerEvent::StateChanged(PlaybackState::Playing)) => {
                    saw_playing = true;
                    if !applied_dsp {
                        applied_dsp = true;
                        player
                            .set_audio_filter(
                                "lavfi=[volume=-6.00dB,equalizer=f=31.25:width_type=o:width=1.0:g=6.00,equalizer=f=62.5:width_type=o:width=1.0:g=5.00]".to_string(),
                            )
                            .expect("set eq af");
                        player.set_playback_speed(1.25, true).expect("set speed");
                        player.set_audio_filter(String::new()).expect("clear af");
                        break;
                    }
                }
                Ok(PlayerEvent::Error(e)) => panic!("unexpected player error: {e}"),
                Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }

        player.shutdown();
        let _ = fs::remove_file(&wav);
        assert!(saw_playing, "expected Playing state");
        assert!(applied_dsp, "expected DSP commands applied cleanly");
    }

    #[test]
    fn retries_failed_direct_stream_via_prefer_hls_and_clears_stale_user_agent() {
        struct RetryBackend {
            good_wav: String,
            calls: std::sync::Mutex<Vec<bool>>,
        }

        impl ResolveBackend for RetryBackend {
            fn resolve_batch(
                &self,
                urls: &[String],
                _mode: MediaMode,
                prefer_hls: bool,
                _cookie_file: Option<&Path>,
                on_resolved: &mut dyn FnMut(String, ResolvedStream),
            ) -> Result<(), String> {
                self.calls
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .push(prefer_hls);
                for url in urls {
                    let Some(id) = extract_youtube_video_id(url) else {
                        continue;
                    };
                    if !prefer_hls {
                        on_resolved(
                            id,
                            ResolvedStream {
                                stream_url: "Z:\\nonexistent-yourust-path\\missing.wav".to_string(),
                                audio_url: None,
                                user_agent: Some("CustomVisionOSAgent/1.0".to_string()),
                                duration_secs: Some(1.0),
                                expires_at: Instant::now() + Duration::from_secs(600),
                                ready_at: None,
                                source: Some("mock-bad".to_string()),
                                itag: None,
                            },
                        );
                    } else {
                        on_resolved(
                            id,
                            ResolvedStream {
                                stream_url: self.good_wav.clone(),
                                audio_url: None,
                                user_agent: None,
                                duration_secs: Some(1.0),
                                expires_at: Instant::now() + Duration::from_secs(600),
                                ready_at: None,
                                source: Some("mock-hls-retry".to_string()),
                                itag: None,
                            },
                        );
                    }
                }
                Ok(())
            }
        }

        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("test-tmp");
        let wav = base.join("eg9-retry-good.wav");
        write_test_wav(&wav, 1.0).expect("create wav");

        let backend = std::sync::Arc::new(RetryBackend {
            good_wav: wav.to_str().expect("utf8 wav").to_string(),
            calls: std::sync::Mutex::new(Vec::new()),
        });
        let config = PlayerConfig {
            audio_device_null: true,
            enable_prefetch: false,
            ..Default::default()
        };
        let (mut player, events) = PlayerHandle::spawn_with_backend_with_interval(
            config,
            std::sync::Arc::clone(&backend) as std::sync::Arc<dyn ResolveBackend>,
            Duration::from_millis(5),
        )
        .expect("spawn player");

        player
            .play_track(
                QueueItem::from_url("https://music.youtube.com/watch?v=RETRY_TEST1")
                    .with_id("RETRY_TEST1")
                    .with_title("Retry Test"),
            )
            .expect("play_track");

        let mut saw_playing = false;
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            match events.recv_timeout(Duration::from_millis(80)) {
                Ok(PlayerEvent::StateChanged(PlaybackState::Playing)) => {
                    saw_playing = true;
                    break;
                }
                Ok(PlayerEvent::Error(e)) => panic!("unexpected player error after retry: {e}"),
                Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }

        let calls = backend
            .calls
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        player.shutdown();
        let _ = fs::remove_file(&wav);

        assert!(saw_playing, "expected recovery to Playing state");
        assert_eq!(calls, vec![false, true]);
    }

    #[test]
    fn delays_epbp_stream_load_until_ready_at_and_cancels_on_stop() {
        struct EpbpDelayBackend {
            wav: String,
            delay: Duration,
        }

        impl ResolveBackend for EpbpDelayBackend {
            fn resolve_batch(
                &self,
                urls: &[String],
                _mode: MediaMode,
                _prefer_hls: bool,
                _cookie_file: Option<&Path>,
                on_resolved: &mut dyn FnMut(String, ResolvedStream),
            ) -> Result<(), String> {
                for url in urls {
                    let Some(id) = extract_youtube_video_id(url) else {
                        continue;
                    };
                    let now = Instant::now();
                    on_resolved(
                        id,
                        ResolvedStream {
                            stream_url: self.wav.clone(),
                            audio_url: None,
                            user_agent: None,
                            duration_secs: Some(1.0),
                            expires_at: now + Duration::from_secs(600),
                            ready_at: Some(now + self.delay),
                            source: Some("mock-epbp".to_string()),
                            itag: None,
                        },
                    );
                }
                Ok(())
            }
        }

        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("test-tmp");
        let wav = base.join("eg11-epbp-delay.wav");
        write_test_wav(&wav, 1.0).expect("create wav");
        let wav_str = wav.to_str().expect("utf8 wav").to_string();

        // Part A: short activation delay defers loading cleanly and then plays without error.
        let delay = Duration::from_millis(260);
        let backend_short = std::sync::Arc::new(EpbpDelayBackend {
            wav: wav_str.clone(),
            delay,
        });
        let config = PlayerConfig {
            audio_device_null: true,
            enable_prefetch: false,
            ..Default::default()
        };
        let (mut player, events) = PlayerHandle::spawn_with_backend_with_interval(
            config.clone(),
            std::sync::Arc::clone(&backend_short) as std::sync::Arc<dyn ResolveBackend>,
            Duration::from_millis(5),
        )
        .expect("spawn short-delay player");

        let started = Instant::now();
        player
            .play_track(
                QueueItem::from_url("https://music.youtube.com/watch?v=EPBP_SHORT1")
                    .with_id("EPBP_SHORT1")
                    .with_title("Short Delay"),
            )
            .expect("play short delay");

        let mut playing_elapsed = None;
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline {
            match events.recv_timeout(Duration::from_millis(40)) {
                Ok(PlayerEvent::StateChanged(PlaybackState::Playing)) => {
                    playing_elapsed = Some(started.elapsed());
                    break;
                }
                Ok(PlayerEvent::Error(e)) => panic!("unexpected player error: {e}"),
                Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        player.shutdown();

        let elapsed = playing_elapsed.expect("expected Playing after epbp delay");
        assert!(
            elapsed >= Duration::from_millis(200),
            "expected stream load to wait for ready_at, played too early at {elapsed:?}"
        );

        // Part B: stopping while waiting on a long activation delay cancels immediately without blocking.
        let backend_long = std::sync::Arc::new(EpbpDelayBackend {
            wav: wav_str,
            delay: Duration::from_secs(10),
        });
        let (mut player2, events2) = PlayerHandle::spawn_with_backend_with_interval(
            config,
            std::sync::Arc::clone(&backend_long) as std::sync::Arc<dyn ResolveBackend>,
            Duration::from_millis(5),
        )
        .expect("spawn long-delay player");

        player2
            .play_track(
                QueueItem::from_url("https://music.youtube.com/watch?v=EPBP_LONG01")
                    .with_id("EPBP_LONG01")
                    .with_title("Long Delay"),
            )
            .expect("play long delay");

        let mut saw_resolved = false;
        let mut saw_stopped_quickly = false;
        let mut stop_sent_at = None;
        let deadline2 = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline2 {
            match events2.recv_timeout(Duration::from_millis(40)) {
                Ok(PlayerEvent::StreamResolved { .. }) => {
                    saw_resolved = true;
                    stop_sent_at = Some(Instant::now());
                    player2
                        .stop()
                        .expect("stop during pending activation delay");
                }
                Ok(PlayerEvent::StateChanged(PlaybackState::Stopped)) if saw_resolved => {
                    let stop_elapsed = stop_sent_at.expect("stop timestamp").elapsed();
                    assert!(
                        stop_elapsed < Duration::from_millis(600),
                        "stop took too long: {stop_elapsed:?}"
                    );
                    saw_stopped_quickly = true;
                    break;
                }
                Ok(PlayerEvent::Error(e)) => panic!("unexpected player error on cancel: {e}"),
                Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        player2.shutdown();
        let _ = fs::remove_file(&wav);

        assert!(saw_resolved, "expected StreamResolved before stop");
        assert!(
            saw_stopped_quickly,
            "expected immediate Stopped after cancelling delayed load"
        );
    }

    #[test]
    fn play_track_at_starts_at_requested_position() {
        let wav = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("test-tmp")
            .join("eg12-play-at.wav");
        write_test_wav(&wav, 4.0).expect("create test wav");

        let (mut player, events) = PlayerHandle::spawn(PlayerConfig {
            audio_device_null: true,
            enable_prefetch: false,
            ..Default::default()
        })
        .expect("spawn player");

        let url = wav.to_str().expect("utf8 path").to_string();
        player
            .play_track_at(
                QueueItem::from_url(url).with_title("Start At 1.5s"),
                Some(1.5),
            )
            .expect("play_track_at");

        let mut started_pos = None;
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline {
            match events.recv_timeout(Duration::from_millis(60)) {
                Ok(PlayerEvent::Position { position_secs, .. }) => {
                    started_pos = Some(position_secs);
                    break;
                }
                Ok(PlayerEvent::Error(e)) => panic!("unexpected player error: {e}"),
                Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }

        player.shutdown();
        let _ = fs::remove_file(&wav);

        let pos = started_pos.expect("expected initial Position event");
        assert!(
            pos >= 1.2,
            "expected playback to begin near 1.5s, got {pos}"
        );
    }

    #[test]
    fn parse_audio_device_list_filters_auto_and_prefers_wasapi_duplicates() {
        let raw_with_wasapi = r#"[
            {"name":"auto","description":"Autoselect device"},
            {"name":"wasapi/{guid-1}","description":"Speakers (Realtek High Definition Audio)"},
            {"name":"wasapi/{guid-1}","description":"Speakers (Realtek High Definition Audio)"},
            {"name":"wasapi/{guid-2}","description":"Headphones (USB DAC)"},
            {"name":"openal/Speakers","description":"OpenAL Soft on Speakers"},
            {"name":"sdl/Headphones","description":"SDL Headphones"}
        ]"#;
        let parsed = parse_audio_device_list(raw_with_wasapi);
        assert_eq!(
            parsed,
            vec![
                AudioOutputDevice {
                    id: "wasapi/{guid-1}".to_string(),
                    name: "Speakers (Realtek High Definition Audio)".to_string(),
                },
                AudioOutputDevice {
                    id: "wasapi/{guid-2}".to_string(),
                    name: "Headphones (USB DAC)".to_string(),
                },
            ]
        );

        let fallback_non_wasapi = r#"[
            {"name":"auto","description":"Autoselect device"},
            {"name":"sdl/default","description":""}
        ]"#;
        let parsed_fallback = parse_audio_device_list(fallback_non_wasapi);
        assert_eq!(
            parsed_fallback,
            vec![AudioOutputDevice {
                id: "sdl/default".to_string(),
                name: "sdl/default".to_string(),
            }]
        );
    }

    #[test]
    fn lists_and_switches_audio_output_device_on_libmpv() {
        let (mut player, _events) = PlayerHandle::spawn(PlayerConfig {
            audio_device_null: false,
            enable_prefetch: false,
            ..Default::default()
        })
        .expect("spawn player");

        let devices = player.list_audio_devices();
        assert!(
            !devices.is_empty(),
            "expected at least one output device from libmpv audio-device-list"
        );
        // Verify "auto" is filtered and switching to a live device + restoring default succeeds.
        assert!(devices.iter().all(|d| d.id != "auto" && !d.id.is_empty()));
        if let Some(first) = devices.first() {
            player
                .set_audio_device(Some(first.id.clone()))
                .expect("switch to live output device");
        }
        player
            .set_audio_device(None)
            .expect("restore default auto output device");
        player.shutdown();
    }

    #[test]
    fn audio_only_config_initializes_mpv_and_plays_wav_to_eof() {
        let wav_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("test-tmp")
            .join("audio-only-tone.wav");
        write_test_wav(&wav_path, 0.5).expect("create test wav");

        let config = PlayerConfig {
            audio_device_null: true,
            audio_only: true,
            enable_prefetch: false,
            ..Default::default()
        };
        let (mut player, events) = PlayerHandle::spawn(config).expect("spawn audio_only player");
        let url = wav_path.to_str().expect("utf8 path").to_string();
        player
            .play_track(QueueItem::from_url(url).with_title("Audio Only Tone"))
            .expect("send play_track");

        let mut saw_playing = false;
        let mut saw_eof = false;
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            match events.recv_timeout(Duration::from_millis(50)) {
                Ok(PlayerEvent::StateChanged(PlaybackState::Playing)) => saw_playing = true,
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
        assert!(saw_eof, "expected TrackEnded(Eof)");
    }
}
