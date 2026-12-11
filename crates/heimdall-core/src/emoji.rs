//! Emoji for messages and reactions: short codes such as `:thumbsup:`
//! typed in text become the emoji, and emoji can be found by name.

/// Most emoji [`search`] returns.
pub const MOST_FOUND: usize = 60;

/// Text with each known short code, such as `:thumbsup:` or `:heart:`,
/// turned into its emoji. Anything else between colons, such as a time
/// like 14:02:30, is left as it is.
pub fn expand(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(':') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let code_len = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-')))
            .unwrap_or(after.len());
        let code = &after[..code_len];
        let closed = after[code_len..].starts_with(':');
        match emojis::get_by_shortcode(code)
            .filter(|_| closed && code.chars().any(|c| c.is_ascii_alphabetic()))
        {
            Some(emoji) => {
                out.push_str(emoji.as_str());
                rest = &after[code_len + 1..];
            }
            None => {
                out.push(':');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// An emoji as offered in a list: "👍 thumbs up".
pub fn described(emoji: &emojis::Emoji) -> String {
    format!("{} {}", emoji.as_str(), emoji.name())
}

/// Emoji whose name or short codes hold every word of `query`, such as
/// "thumbs" or "red heart", at most [`MOST_FOUND`].
pub fn search(query: &str) -> Vec<&'static emojis::Emoji> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Vec::new();
    }
    emojis::iter()
        .filter(|e| {
            let name = e.name().to_lowercase();
            words.iter().all(|w| {
                name.contains(w.as_str()) || e.shortcodes().any(|s| s.contains(w.as_str()))
            })
        })
        .take(MOST_FOUND)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_codes_become_emoji() {
        assert_eq!(expand("great :thumbsup: thanks"), "great 👍 thanks");
        assert_eq!(expand(":heart::heart:"), "❤️❤️");
        // Not short codes: left as they are.
        assert_eq!(expand("at 14:02:30"), "at 14:02:30");
        assert_eq!(expand("a :nosuchcode: b"), "a :nosuchcode: b");
        assert_eq!(expand("ratio 1:2"), "ratio 1:2");
        assert_eq!(expand("trailing :"), "trailing :");
        assert_eq!(expand("note: :smile:"), "note: 😄");
    }

    #[test]
    fn emoji_are_found_by_name() {
        let found = search("thumbs up");
        assert!(found.iter().any(|e| e.as_str() == "👍"), "{found:?}");
        assert!(search("red heart").iter().any(|e| e.as_str() == "❤️"));
        assert!(search("  ").is_empty());
        assert!(search("e").len() <= MOST_FOUND);
        assert_eq!(described(emojis::get("👍").unwrap()), "👍 thumbs up");
    }
}
