//! Byte-budget string truncation that never splits a UTF-8 character.
//!
//! Slicing a `&str` or calling `String::truncate` at a raw byte offset panics
//! when the offset lands inside a multi-byte character, which accented text,
//! curly quotes and emoji in LLM output hit routinely. `str::floor_char_boundary`
//! would cover this, but it was stabilized after the crate's MSRV (1.84).

/// Largest char boundary in `s` that is `<= index`, clamped to `s.len()`.
pub fn floor_char_boundary(s: &str, index: usize) -> usize {
    if index >= s.len() {
        return s.len();
    }
    let mut end = index;
    // Terminates: 0 is always a char boundary.
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    end
}

/// Smallest char boundary in `s` that is `>= index`, clamped to `s.len()`.
pub fn ceil_char_boundary(s: &str, index: usize) -> usize {
    if index >= s.len() {
        return s.len();
    }
    let mut start = index;
    // Terminates: `s.len()` is always a char boundary.
    while !s.is_char_boundary(start) {
        start += 1;
    }
    start
}

/// Longest prefix of `s` that is at most `max_bytes` long.
pub fn prefix(s: &str, max_bytes: usize) -> &str {
    &s[..floor_char_boundary(s, max_bytes)]
}

/// Longest suffix of `s` that is at most `max_bytes` long.
pub fn suffix(s: &str, max_bytes: usize) -> &str {
    &s[ceil_char_boundary(s, s.len().saturating_sub(max_bytes))..]
}

/// Truncates `s` in place to at most `max_bytes`.
pub fn truncate(s: &mut String, max_bytes: usize) {
    let end = floor_char_boundary(s, max_bytes);
    s.truncate(end);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_backs_off_to_the_start_of_a_split_character() {
        // "é" is two bytes, so byte 2 falls inside it.
        assert_eq!(prefix("aé", 2), "a");
        assert_eq!(prefix("aé", 3), "aé");
        assert_eq!(prefix("héllo", 100), "héllo");
        assert_eq!(prefix("🙂x", 3), "");
    }

    #[test]
    fn suffix_advances_to_the_end_of_a_split_character() {
        assert_eq!(suffix("éa", 2), "a");
        assert_eq!(suffix("éa", 3), "éa");
        assert_eq!(suffix("abc", 0), "");
    }

    #[test]
    fn truncate_never_panics_inside_a_character() {
        let mut s = "é".repeat(10);
        truncate(&mut s, 7);
        assert_eq!(s, "é".repeat(3));
        let mut ascii = String::from("abcdef");
        truncate(&mut ascii, 3);
        assert_eq!(ascii, "abc");
    }
}
