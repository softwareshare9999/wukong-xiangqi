use std::path::PathBuf;

use wukong_xiangqi::book::Book;
use wukong_xiangqi::{move_to_string, Engine, START_FEN};

fn to_keys(moves: &[&str]) -> Vec<String> {
    moves.iter().map(|mv| mv.to_string()).collect()
}

const SAMPLE: &str = r#"
'H2E2 h9g7 h0g2 i9h9',
"h2e2 h9g7 h0g2 i9h9",
h2e2 h9g7 b0c2 h7e7
h2e2 b9c7 h0g2
c3c4 c9e7 h2e2
"#;

#[test]
fn parses_quoted_plain_and_commented_lines() {
    let book = Book::parse(SAMPLE);
    // the uppercase line is malformed and therefore dropped
    assert_eq!(book.len(), 4);
}

#[test]
fn probe_picks_the_most_common_continuation() {
    let book = Book::parse(SAMPLE);
    assert_eq!(book.probe(&[]), Some("h2e2"));
    assert_eq!(book.probe(&to_keys(&["h2e2"])), Some("h9g7"));
    assert_eq!(book.probe(&to_keys(&["h2e2", "h9g7"])), Some("h0g2"));
}

#[test]
fn probe_returns_none_outside_the_book() {
    let book = Book::parse(SAMPLE);
    assert_eq!(book.probe(&to_keys(&["a0a1"])), None);
    // full line consumed
    assert_eq!(book.probe(&to_keys(&["c3c4", "c9e7", "h2e2"])), None);
}

#[test]
fn search_plays_the_book_move() {
    let mut engine = Engine::new();
    engine.set_hash_size(4);
    engine.set_board(START_FEN);
    engine.set_book(Book::parse(SAMPLE));

    let best = engine.search(6);
    assert_eq!(move_to_string(best), "h2e2");
}

#[test]
fn disabled_book_falls_back_to_search() {
    let mut engine = Engine::new();
    engine.set_hash_size(4);
    engine.set_board(START_FEN);
    engine.set_book(Book::parse(SAMPLE));
    engine.set_own_book(false);

    let best = engine.search(4);
    assert_ne!(best, 0);
    assert!(engine.generate_legal_moves().contains(&best));
}

#[test]
fn engine_ignores_illegal_book_moves() {
    let mut engine = Engine::new();
    engine.set_hash_size(4);
    engine.set_board(START_FEN);
    // e0e5 cannot be played by the king on the first move.
    engine.set_book(Book::parse("e0e5\n"));

    let best = engine.search(4);
    assert_ne!(move_to_string(best), "e0e5");
    assert!(engine.generate_legal_moves().contains(&best));
}

#[test]
fn loads_the_repository_book_when_present() {
    let mut path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    path.pop();
    path.push("opening_book_generator/opening_book.txt");
    if !path.is_file() {
        return;
    }

    let book = Book::load(&path).expect("book file is readable");
    assert_eq!(book.len(), 15);
    assert_eq!(book.probe(&[]), Some("h2e2"));
    assert_eq!(book.probe(&to_keys(&["h2e2"])), Some("h9g7"));
}
