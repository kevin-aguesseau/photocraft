//! Suggested next steps ("pills") at the end of a reply.
//!
//! The model ends each reply with one line `[[suggest: Lift the shadows | Crop from the top]]`
//! (see the instructions in [`crate::prompt`]). The panel shows the text without that line and the
//! suggestions as buttons; while a reply is still streaming, [`visible`] hides the line as it
//! arrives, including a marker that's only partly there.

/// Where the suggestions line starts.
pub const MARKER: &str = "[[suggest:";
/// Most pills shown, and the longest one kept (characters).
pub const MAX_PILLS: usize = 3;
pub const MAX_LEN: usize = 60;

/// The reply's text without the suggestions line, and the suggestions (cleaned, at most
/// [`MAX_PILLS`], duplicates and empty ones dropped). A reply without the line has none.
pub fn split(text: &str) -> (String, Vec<String>) {
    let Some(start) = text.rfind(MARKER) else { return (text.trim_end().to_string(), Vec::new()) };
    let body = text.get(start + MARKER.len()..).unwrap_or_default();
    let body = body.split("]]").next().unwrap_or(body);
    let mut pills: Vec<String> = Vec::new();
    for p in body.split('|') {
        let p = p.trim().trim_matches(|c| c == '"' || c == '“' || c == '”').trim();
        if p.is_empty() || p.chars().count() > MAX_LEN || pills.iter().any(|q| q.eq_ignore_ascii_case(p)) {
            continue;
        }
        pills.push(p.to_string());
        if pills.len() == MAX_PILLS {
            break;
        }
    }
    let before = text.get(..start).unwrap_or_default().trim_end();
    (before.to_string(), pills)
}

/// What to show of a reply that's still arriving: everything before the suggestions line, and
/// not the start of a marker that's still coming in (`…done. [[sugg`).
pub fn visible(text: &str) -> &str {
    if let Some(i) = text.find(MARKER) {
        return text.get(..i).unwrap_or_default().trim_end();
    }
    // a marker cut off at the end of what has arrived so far
    for n in (1..MARKER.len()).rev() {
        if let Some(prefix) = MARKER.get(..n)
            && text.ends_with(prefix)
        {
            return text.get(..text.len() - n).unwrap_or_default().trim_end();
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_becomes_pills_and_leaves_the_text() {
        let (t, p) = split("Darkened the sky a little.\n\n[[suggest: Darken it a bit more | Brighten the tree | Add a subtle vignette]]");
        assert_eq!(t, "Darkened the sky a little.");
        assert_eq!(p, ["Darken it a bit more", "Brighten the tree", "Add a subtle vignette"]);
    }

    #[test]
    fn junk_is_cleaned_and_capped() {
        let long = "x".repeat(MAX_LEN + 1);
        let (_, p) = split(&format!("ok [[suggest: \"One\" |  | one | {long} | Two | Three | Four"));
        assert_eq!(p, ["One", "Two", "Three"], "quotes, empty, duplicate, too long, more than three; no closing brackets");
        assert_eq!(split("No line here.  "), ("No line here.".to_string(), Vec::new()));
        assert_eq!(split("[[suggest:]]").1, Vec::<String>::new());
        // the last line wins if the model wrote the marker twice
        assert_eq!(split("a [[suggest: A]] b [[suggest: B]]").1, ["B"]);
    }

    #[test]
    fn streaming_text_never_shows_the_marker() {
        assert_eq!(visible("Done. [[suggest: More | Less"), "Done.");
        for cut in ["Done. [", "Done. [[", "Done. [[sug", "Done. [[suggest"] {
            assert_eq!(visible(cut), "Done.", "{cut:?}");
        }
        assert_eq!(visible("Values in [brackets] stay"), "Values in [brackets] stay");
        assert_eq!(visible(""), "");
        assert_eq!(visible("é["), "é");
    }
}
