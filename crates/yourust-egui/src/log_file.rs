//! Dual logger forwarding filtered records to stderr and `yourust.log` (rotating `yourust.prev.log`).

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const DEFAULT_FILTER: &str = "warn,yourust_egui=info,yourust_source=info";
const CURRENT_LOG: &str = "yourust.log";
const PREVIOUS_LOG: &str = "yourust.prev.log";

/// Returns the active log file path (`<data_dir>/yourust.log`).
pub fn log_path(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join(CURRENT_LOG)
}

/// Initializes logging to both stderr (`env_logger`) and `<data_dir>/yourust.log`.
pub fn init(data_dir: &Path) {
    let inner =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(DEFAULT_FILTER))
            .build();
    let max_level = inner.filter();
    let writer = rotate_logs(data_dir).ok().map(BufWriter::new);
    let dual = DualLogger {
        inner,
        file: Mutex::new(writer),
    };
    if log::set_boxed_logger(Box::new(dual)).is_ok() {
        log::set_max_level(max_level);
    }
}

fn rotate_logs(data_dir: &Path) -> io::Result<File> {
    fs::create_dir_all(data_dir)?;
    let current = data_dir.join(CURRENT_LOG);
    let previous = data_dir.join(PREVIOUS_LOG);
    if current.exists() {
        if let Err(err) = fs::remove_file(&previous)
            && err.kind() != io::ErrorKind::NotFound
        {
            return Err(err);
        }
        fs::rename(&current, &previous)?;
    }
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&current)
}

struct DualLogger {
    inner: env_logger::Logger,
    file: Mutex<Option<BufWriter<File>>>,
}

impl log::Log for DualLogger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        self.inner.enabled(metadata)
    }

    fn log(&self, record: &log::Record<'_>) {
        if !self.inner.matches(record) {
            return;
        }
        self.inner.log(record);
        if let Ok(mut guard) = self.file.lock()
            && let Some(writer) = guard.as_mut()
        {
            let ts = format_utc_timestamp(SystemTime::now());
            let _ = writeln!(
                writer,
                "[{ts} {} {}] {}",
                record.level(),
                record.target(),
                record.args()
            );
            if record.level() <= log::Level::Info {
                let _ = writer.flush();
            }
        }
    }

    fn flush(&self) {
        self.inner.flush();
        if let Ok(mut guard) = self.file.lock()
            && let Some(writer) = guard.as_mut()
        {
            let _ = writer.flush();
        }
    }
}

/// Converts `time` to an ISO-8601 UTC timestamp (`YYYY-MM-DDTHH:MM:SS.mmmZ`).
fn format_utc_timestamp(time: SystemTime) -> String {
    let since_epoch = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let total_secs = since_epoch.as_secs();
    let millis = since_epoch.subsec_millis();
    let days = (total_secs / 86_400) as i64;
    let secs_of_day = (total_secs % 86_400) as u32;
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// Howard Hinnant's civil-from-days algorithm (`days` since 1970-01-01).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::Duration;

    #[test]
    fn formats_utc_timestamp_for_unix_epoch_and_known_date() {
        assert_eq!(format_utc_timestamp(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        // 2026-12-18T11:38:50.123Z -> days since 1970-01-01 = 20805
        let ts = UNIX_EPOCH
            + Duration::from_secs(20_805 * 86_400 + 11 * 3_600 + 38 * 60 + 50)
            + Duration::from_millis(123);
        assert_eq!(format_utc_timestamp(ts), "2026-12-18T11:38:50.123Z");
    }

    #[test]
    fn rotate_logs_moves_previous_log_to_prev() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join(format!("test-log-rotate-{unique}"));
        fs::create_dir_all(&dir).expect("create test log dir");

        {
            let mut f1 = rotate_logs(&dir).expect("first log");
            writeln!(f1, "session-1").expect("write session 1");
        }
        assert!(dir.join(CURRENT_LOG).exists());
        assert!(!dir.join(PREVIOUS_LOG).exists());

        {
            let mut f2 = rotate_logs(&dir).expect("second log");
            writeln!(f2, "session-2").expect("write session 2");
        }
        let prev_text = fs::read_to_string(dir.join(PREVIOUS_LOG)).expect("read prev log");
        let cur_text = fs::read_to_string(dir.join(CURRENT_LOG)).expect("read current log");
        assert!(prev_text.contains("session-1"));
        assert!(cur_text.contains("session-2"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn log_path_points_to_yourust_log() {
        let dir = PathBuf::from(r"C:\Temp\yourust-data");
        assert_eq!(log_path(&dir), dir.join("yourust.log"));
    }
}
