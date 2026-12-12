//! Deep link parser stub.

use crate::link::Link;

pub fn parse(arg: &str) -> Option<String> {
    let raw = arg
        .strip_prefix("ytm-rs://jam/")
        .or_else(|| arg.strip_prefix("yourust://jam/"))
        .or_else(|| arg.strip_prefix("https://grapedjuice.github.io/ytm-rs/jam/?c="));
    raw.and_then(crate::jam::normalize_code)
}

pub fn take() -> Vec<Link> {
    Vec::new()
}

pub fn take_show() -> bool {
    false
}
