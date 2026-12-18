//! Server-sent events, parsed incrementally from whatever byte chunks arrive.
//!
//! Lines end with LF or CRLF; `event:` names the next event, `data:` lines are joined with LF, a
//! blank line dispatches, `:` lines are comments. A line longer than [`MAX_LINE`] is an error so a
//! broken server can't grow the buffer without bound.

/// Longest accepted line (a `response.completed` event carries the whole response).
pub const MAX_LINE: usize = 32 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}

#[derive(Default)]
pub struct Parser {
    buf: Vec<u8>,
    event: Option<String>,
    data: Option<String>,
}

impl Parser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add bytes; returns the events completed by them.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<SseEvent>, String> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        let mut start = 0;
        while let Some(i) = self.buf.get(start..).and_then(|rest| rest.iter().position(|b| *b == b'\n')) {
            let end = start + i;
            let line = self.buf.get(start..end).unwrap_or_default();
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let line = String::from_utf8_lossy(line).into_owned();
            start = end + 1;
            self.line(&line, &mut out);
        }
        self.buf.drain(..start.min(self.buf.len()));
        if self.buf.len() > MAX_LINE {
            return Err("the server sent an over-long line".into());
        }
        Ok(out)
    }

    fn line(&mut self, line: &str, out: &mut Vec<SseEvent>) {
        if line.is_empty() {
            if let Some(data) = self.data.take() {
                out.push(SseEvent { event: self.event.take(), data });
            }
            self.event = None;
            return;
        }
        if line.starts_with(':') {
            return;
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "event" => self.event = Some(value.to_string()),
            "data" => match &mut self.data {
                Some(d) => {
                    d.push('\n');
                    d.push_str(value);
                }
                None => self.data = Some(value.to_string()),
            },
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_split_across_chunks_and_line_endings() {
        let mut p = Parser::new();
        let mut all = Vec::new();
        for chunk in ["event: a\r\nda", "ta: {\"x\":", "1}\r\n\r\n: comment\n", "data: one\ndata: two\n\n", "data: tail"] {
            all.extend(p.feed(chunk.as_bytes()).unwrap());
        }
        assert_eq!(all, vec![SseEvent { event: Some("a".into()), data: "{\"x\":1}".into() }, SseEvent { event: None, data: "one\ntwo".into() },]);
        // the unterminated event is only dispatched by its blank line
        assert_eq!(p.feed(b"\n\n").unwrap(), vec![SseEvent { event: None, data: "tail".into() }]);
    }

    #[test]
    fn blank_lines_without_data_dispatch_nothing() {
        let mut p = Parser::new();
        assert!(p.feed(b"\n\nevent: x\n\n").unwrap().is_empty());
    }

    #[test]
    fn binary_junk_does_not_panic() {
        let mut p = Parser::new();
        let junk: Vec<u8> = (0..=255u8).cycle().take(5000).collect();
        let _ = p.feed(&junk);
        let _ = p.feed(b"\n\n");
    }
}
