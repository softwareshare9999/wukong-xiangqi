//! Opening book support.
//!
//! The engine ships no book data of its own; this module reads the line book
//! produced by `opening_book_generator/generate_opening_book.js`, i.e. one
//! game per line in coordinate notation:
//!
//! ```text
//! 'h2e2 h9g7 h0g2 i9h9 c3c4 ...',
//! 'h2e2 b9c7 h0g2 h7f7 g3g4 ...',
//! ```
//!
//! Quoting is optional, so plain `h2e2 h9g7 ...` lines work too. Blank lines
//! and `#`/`//` comments are ignored.

use std::collections::HashMap;
use std::path::Path;

/// Book probing stops after this many played moves so the engine never
/// blindly replays an entire recorded game.
pub const BOOK_MAX_PLY: usize = 16;

/// A book token must look like `h2e2`: file, rank, file, rank.
fn is_move_token(token: &str) -> bool {
    let bytes = token.as_bytes();
    bytes.len() == 4
        && matches!(bytes[0], b'a'..=b'i')
        && bytes[1].is_ascii_digit()
        && matches!(bytes[2], b'a'..=b'i')
        && bytes[3].is_ascii_digit()
}

/// A line-based opening book.
#[derive(Default)]
pub struct Book {
    lines: Vec<Vec<String>>,
}

impl Book {
    /// Parses book data. Unknown or malformed tokens are dropped by the probe
    /// step, so loading never fails on a partially invalid file.
    pub fn parse(text: &str) -> Self {
        let mut lines = Vec::new();

        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
                continue;
            }

            let moves: Vec<String> = line
                .split(|c: char| {
                    c.is_whitespace() || c == '\'' || c == '"' || c == ',' || c == '[' || c == ']'
                })
                .map(|token| token.trim_end_matches(';'))
                .filter(|token| !token.is_empty())
                .map(|token| token.to_string())
                .collect();

            // A single malformed token would shift the rest of the line, so
            // drop the whole line instead of guessing.
            if !moves.is_empty() && moves.iter().all(|token| is_move_token(token)) {
                lines.push(moves);
            }
        }

        Book { lines }
    }

    /// Loads and parses a book file.
    pub fn load(path: &Path) -> std::io::Result<Self> {
        let text = std::fs::read_to_string(path)?;
        Ok(Book::parse(&text))
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Number of lines in the book.
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// Returns the most frequent continuation after `history`, which is the
    /// sequence of moves already played in coordinate notation.
    ///
    /// Ties keep the first move seen in the file, so probing is deterministic.
    pub fn probe(&self, history: &[String]) -> Option<&str> {
        if history.len() >= BOOK_MAX_PLY {
            return None;
        }

        let mut counts: HashMap<&str, usize> = HashMap::new();
        let mut order: Vec<&str> = Vec::new();

        for line in &self.lines {
            if line.len() <= history.len() {
                continue;
            }
            if line[..history.len()]
                .iter()
                .zip(history)
                .any(|(book_move, played)| book_move != played)
            {
                continue;
            }

            let candidate = line[history.len()].as_str();
            let entry = counts.entry(candidate).or_insert(0);
            if *entry == 0 {
                order.push(candidate);
            }
            *entry += 1;
        }

        order
            .into_iter()
            .fold(None::<(&str, usize)>, |best, candidate| {
                let count = counts[candidate];
                match best {
                    Some((_, best_count)) if best_count >= count => best,
                    _ => Some((candidate, count)),
                }
            })
            .map(|(candidate, _)| candidate)
    }
}
