//! Lightweight leveled stderr logger for YouRust.
//!
//! Avoids heap buffering and never records cookies, tokens, or credentials.

use log::{LevelFilter, Log, Metadata, Record, SetLoggerError};
use serde::{Deserialize, Serialize};
use std::env;
use std::io::{self, Write};
use std::str::FromStr;
use thiserror::Error;

/// Configured log verbosity level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Error,
    Warn,
    #[default]
    Info,
    Debug,
    Trace,
}

impl LogLevel {
    /// Converts `LogLevel` to `log::LevelFilter`.
    pub fn into_level_filter(self) -> LevelFilter {
        match self {
            Self::Error => LevelFilter::Error,
            Self::Warn => LevelFilter::Warn,
            Self::Info => LevelFilter::Info,
            Self::Debug => LevelFilter::Debug,
            Self::Trace => LevelFilter::Trace,
        }
    }
}

/// Errors raised when parsing a log level string.
#[derive(Debug, Error, PartialEq, Eq)]
#[error("invalid log level `{0}`; expected one of: error, warn, info, debug, trace")]
pub struct ParseLogLevelError(String);

impl FromStr for LogLevel {
    type Err = ParseLogLevelError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "error" => Ok(Self::Error),
            "warn" | "warning" => Ok(Self::Warn),
            "info" => Ok(Self::Info),
            "debug" => Ok(Self::Debug),
            "trace" => Ok(Self::Trace),
            other => Err(ParseLogLevelError(other.to_string())),
        }
    }
}

/// Errors raised during global logger initialization.
#[derive(Debug, Error)]
pub enum LogInitError {
    #[error("failed to install global logger: {0}")]
    SetLogger(#[from] SetLoggerError),
}

struct YouRustLogger {
    max_level: LevelFilter,
}

impl Log for YouRustLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= self.max_level
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let mut stderr = io::stderr().lock();
        let _ = writeln!(
            stderr,
            "[{} {}] {}",
            record.level(),
            record.target(),
            record.args()
        );
    }

    fn flush(&self) {
        let _ = io::stderr().flush();
    }
}

/// Resolves the effective log filter, honoring `YOURUST_LOG` when valid.
pub fn resolve_effective_filter(default_level: LogLevel) -> LevelFilter {
    if let Ok(raw) = env::var("YOURUST_LOG") {
        if let Ok(parsed) = LogLevel::from_str(&raw) {
            return parsed.into_level_filter();
        }
    }
    default_level.into_level_filter()
}

/// Installs the global lightweight logger once.
pub fn init_logging(default_level: LogLevel) -> Result<LevelFilter, LogInitError> {
    let filter = resolve_effective_filter(default_level);
    let logger = Box::leak(Box::new(YouRustLogger { max_level: filter }));
    log::set_logger(logger)?;
    log::set_max_level(filter);
    Ok(filter)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_log_levels_case_insensitively() {
        assert_eq!(LogLevel::from_str("INFO"), Ok(LogLevel::Info));
        assert_eq!(LogLevel::from_str(" warning "), Ok(LogLevel::Warn));
        assert_eq!(LogLevel::from_str("debug"), Ok(LogLevel::Debug));
        assert!(LogLevel::from_str("verbose").is_err());
    }
}
