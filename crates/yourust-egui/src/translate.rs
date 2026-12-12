//! Lyric translation / transliteration extras (stubbed types).

#[derive(Clone, Debug, Default)]
pub struct Extras {
    pub roman: Vec<Option<String>>,
    pub trans: Vec<Option<String>>,
}

pub fn non_latin(s: &str) -> bool {
    s.chars()
        .any(|c| c as u32 > 0x024F && !c.is_whitespace() && !c.is_ascii_punctuation())
}
