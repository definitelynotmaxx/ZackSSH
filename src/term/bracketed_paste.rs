//! Detection of the DECSET/DECRST *bracketed paste* mode.
//!
//! Terminals that support bracketed paste ask the application to wrap pasted
//! text in `ESC [ 2 0 0 ~ … ESC [ 2 0 1 ~`. The remote enables the mode with
//! `ESC [ ? 2 0 0 4 h` and disables it with `ESC [ ? 2 0 0 4 l`. The `vt100`
//! crate does not expose this private mode, so we scan the raw byte stream
//! ourselves and remember the state.
//!
//! The scanner is fed every chunk that arrives from the SSH channel and keeps a
//! small tail so a sequence split across two reads is still recognised.

/// `ESC [ ? 2 0 0 4 h` — enable bracketed paste.
const ENABLE: &[u8] = b"\x1b[?2004h";
/// `ESC [ ? 2 0 0 4 l` — disable bracketed paste.
const DISABLE: &[u8] = b"\x1b[?2004l";

/// The longest sequence we must be able to recognise across feed boundaries.
const MAX_SEQ: usize = 8;

/// Tracks whether the remote shell enabled bracketed paste.
#[derive(Debug, Default, Clone)]
pub struct BracketedPaste {
    active: bool,
    /// Trailing bytes that might be the prefix of a sequence split across two
    /// `feed` calls. At most `MAX_SEQ - 1` bytes are kept.
    tail: Vec<u8>,
}

impl BracketedPaste {
    /// Create a scanner in the disabled state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the remote currently wants bracketed pastes.
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Scan `bytes`, updating the mode flag.
    ///
    /// Sequences split across calls are handled by remembering the trailing
    /// bytes between calls.
    pub fn feed(&mut self, bytes: &[u8]) {
        let mut buf = std::mem::take(&mut self.tail);
        buf.extend_from_slice(bytes);

        let mut index = 0;
        while index < buf.len() {
            if buf[index..].starts_with(ENABLE) {
                self.active = true;
                index += ENABLE.len();
            } else if buf[index..].starts_with(DISABLE) {
                self.active = false;
                index += DISABLE.len();
            } else {
                index += 1;
            }
        }

        // Keep a trailing window in case the next chunk completes a sequence.
        let keep = buf.len().min(MAX_SEQ - 1);
        self.tail = buf[buf.len() - keep..].to_vec();
    }
}

/// Normalise line endings in pasted text: `CRLF` and a lone `CR` both become
/// `LF`, which is what remote shells expect.
fn normalize_newlines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(ch);
        }
    }
    out
}

/// Turn clipboard `text` into the bytes to send to the remote.
///
/// Line endings are normalised first. When the remote enabled bracketed paste
/// the text is wrapped in `ESC[200~ … ESC[201~`; otherwise it is sent raw.
pub fn prepare_paste(text: &str, bracketed: bool) -> Vec<u8> {
    let normalized = normalize_newlines(text);
    if bracketed {
        let mut out = Vec::with_capacity(normalized.len() + 12);
        out.extend_from_slice(b"\x1b[200~");
        out.extend_from_slice(normalized.as_bytes());
        out.extend_from_slice(b"\x1b[201~");
        out
    } else {
        normalized.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enable_and_disable_toggle_the_flag() {
        let mut scanner = BracketedPaste::new();
        assert!(!scanner.is_active());

        scanner.feed(b"\x1b[?2004h");
        assert!(scanner.is_active());

        scanner.feed(b"plain output \x1b[?2004l more");
        assert!(!scanner.is_active());

        // Re-enabling works after a disable.
        scanner.feed(b"\x1b[?2004h");
        assert!(scanner.is_active());
    }

    #[test]
    fn sequence_split_across_reads_is_detected() {
        let mut scanner = BracketedPaste::new();
        scanner.feed(b"\x1b[?20");
        assert!(!scanner.is_active());
        scanner.feed(b"04h");
        assert!(scanner.is_active());

        // Split the disable sequence one byte at a time.
        let mut scanner = BracketedPaste::new();
        scanner.feed(b"\x1b[?2004h");
        assert!(scanner.is_active());
        for byte in b"\x1b[?2004l" {
            scanner.feed(&[*byte]);
        }
        assert!(!scanner.is_active());
    }

    #[test]
    fn unrelated_bytes_do_not_change_the_flag() {
        let mut scanner = BracketedPaste::new();
        scanner.feed(b"hello \x1b[?1049h world");
        assert!(!scanner.is_active());
    }

    #[test]
    fn prepare_paste_wraps_only_when_active() {
        assert_eq!(prepare_paste("hi", false), b"hi".to_vec());
        assert_eq!(prepare_paste("hi", true), b"\x1b[200~hi\x1b[201~".to_vec());
    }

    #[test]
    fn prepare_paste_normalizes_line_endings() {
        assert_eq!(prepare_paste("a\r\nb\rc\nd", false), b"a\nb\nc\nd".to_vec());
        assert_eq!(prepare_paste("a\r\nb", true), b"\x1b[200~a\nb\x1b[201~".to_vec());
    }
}
