use wukong_xiangqi::{move_to_string, Engine, START_FEN};

fn perft(fen: &str, depth: i32) -> u64 {
    let mut engine = Engine::new();
    engine.set_hash_size(4);
    engine.set_board(fen);
    engine.perft_nodes(depth)
}

#[test]
fn startpos_perft() {
    assert_eq!(perft(START_FEN, 1), 44);
    assert_eq!(perft(START_FEN, 2), 1_920);
    assert_eq!(perft(START_FEN, 3), 79_666);
}

#[test]
fn middlegame_perft() {
    let fen = "r1ba1a3/4kn3/2n1b4/pNp1p1p1p/4c4/6P2/P1P2R2P/1CcC5/9/2BAKAB2 w - - 0 1";
    assert_eq!(perft(fen, 1), 38);
    assert_eq!(perft(fen, 2), 1_128);
    assert_eq!(perft(fen, 3), 43_929);
}

#[test]
fn deep_perft_matches_reference() {
    // ~3.3M leaves; run with `cargo test --release` for a quick turnaround.
    assert_eq!(perft(START_FEN, 4), 3_290_240);
}

#[test]
fn move_encoding_is_bit_compatible() {
    let engine = Engine::new();
    let mv = engine
        .move_from_string("h2e2")
        .expect("h2e2 is a legal-looking move");
    assert_eq!(mv, 354_411);
    assert_eq!(move_to_string(mv), "h2e2");
}

#[test]
fn legal_move_count_matches_perft_one() {
    let mut engine = Engine::new();
    engine.set_board(START_FEN);
    assert_eq!(engine.generate_legal_moves().len(), 44);
}

#[test]
fn fen_roundtrip() {
    let engine = Engine::new();
    assert_eq!(engine.generate_fen(), START_FEN);
}

#[test]
fn search_returns_legal_move() {
    let mut engine = Engine::new();
    engine.set_hash_size(4);
    engine.set_board(START_FEN);

    let best = engine.search(4);
    let legal = engine.generate_legal_moves();
    assert!(
        legal.contains(&best),
        "bestmove {} is not legal",
        move_to_string(best)
    );
}
