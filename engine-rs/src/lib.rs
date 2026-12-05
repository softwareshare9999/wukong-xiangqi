//! Rust port of the Wukong Xiangqi engine.
//!
//! The original engine is a didactic JavaScript implementation living in
//! `src/engine/wukong.js`. This crate keeps the same board representation,
//! move encoding, evaluation and search algorithm so that search results
//! match the reference implementation, while providing:
//!
//! * a native UCI binary (`wukong`)
//! * a reusable library API
//! * a `cdylib` build for embedding (Android/NDK, C, other hosts)

// Fixed-size const tables are indexed by direction/offset on purpose: the
// indices line up with sibling geometry tables, so iterator rewrites would
// obscure the correspondence with the JavaScript original.
#![allow(clippy::needless_range_loop)]

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::book::Book;

pub mod book;
pub mod ffi;
pub mod uci;

/// Engine version, reported over UCI and by the C API.
pub const VERSION: &str = "1.1";

/// Starting position.
pub const START_FEN: &str = "rnbakabnr/9/1c5c1/p1p1p1p1p/9/9/P1P1P1P1P/1C5C1/9/RNBAKABNR w - - 0 1";

/// Sides to move.
pub const RED: u8 = 0;
pub const BLACK: u8 = 1;
pub const NO_COLOR: u8 = 2;

/// Piece encoding (identical to the JavaScript engine).
pub const EMPTY: u8 = 0;
pub const RED_PAWN: u8 = 1;
pub const RED_ADVISOR: u8 = 2;
pub const RED_BISHOP: u8 = 3;
pub const RED_KNIGHT: u8 = 4;
pub const RED_CANNON: u8 = 5;
pub const RED_ROOK: u8 = 6;
pub const RED_KING: u8 = 7;
pub const BLACK_PAWN: u8 = 8;
pub const BLACK_ADVISOR: u8 = 9;
pub const BLACK_BISHOP: u8 = 10;
pub const BLACK_KNIGHT: u8 = 11;
pub const BLACK_CANNON: u8 = 12;
pub const BLACK_ROOK: u8 = 13;
pub const BLACK_KING: u8 = 14;
pub const OFFBOARD: u8 = 15;

/// Piece types.
const PAWN: u8 = 16;
const ADVISOR: u8 = 17;
const BISHOP: u8 = 18;
const KNIGHT: u8 = 19;
const CANNON: u8 = 20;
const ROOK: u8 = 21;
const KING: u8 = 22;

const PIECE_TYPE: [u8; 15] = [0, 16, 17, 18, 19, 20, 21, 22, 16, 17, 18, 19, 20, 21, 22];
const PIECE_COLOR: [u8; 15] = [2, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1];

/// Board representation: 11x14 mailbox.
pub const BOARD_SIZE: usize = 11 * 14;

/// Search limits / constants.
const MAX_PLY: usize = 64;
const MAX_PLY_SLOTS: usize = 128;
const INFINITY: i32 = 50000;
const MATE_VALUE: i32 = 49000;
const MATE_SCORE: i32 = 48000;
const ALL_MOVES: u8 = 0;
const ONLY_CAPTURES: u8 = 1;

/// Transposition table flags.
const HASH_EXACT: u8 = 0;
const HASH_ALPHA: u8 = 1;
const HASH_BETA: u8 = 2;

/// Move encoding (identical to the JavaScript engine).
///
/// ```text
/// 0x000000FF  source square
/// 0x0000FF00  target square
/// 0x000F0000  source piece
/// 0x00F00000  target piece
/// 0x01000000  capture flag
/// ```
#[inline]
pub fn encode_move(
    source: usize,
    target: usize,
    source_piece: u8,
    target_piece: u8,
    capture: u8,
) -> u32 {
    (source as u32)
        | ((target as u32) << 8)
        | ((source_piece as u32) << 16)
        | ((target_piece as u32) << 20)
        | ((capture as u32) << 24)
}

#[inline]
pub fn get_source_square(mv: u32) -> usize {
    (mv & 0xFF) as usize
}

#[inline]
pub fn get_target_square(mv: u32) -> usize {
    ((mv >> 8) & 0xFF) as usize
}

#[inline]
pub fn get_source_piece(mv: u32) -> u8 {
    ((mv >> 16) & 0xF) as u8
}

#[inline]
pub fn get_target_piece(mv: u32) -> u8 {
    ((mv >> 20) & 0xF) as u8
}

#[inline]
pub fn get_capture_flag(mv: u32) -> u8 {
    ((mv >> 24) & 0x1) as u8
}

/// Square to algebraic coordinate (`e0`, `h2`, ...), `xx` when off board.
pub fn square_to_string(square: usize) -> String {
    if square >= BOARD_SIZE {
        return "xx".to_string();
    }
    let row = square / 11;
    let file = square % 11;
    if (2..=11).contains(&row) && (1..=9).contains(&file) {
        format!("{}{}", (b'a' + file as u8 - 1) as char, 11 - row)
    } else {
        "xx".to_string()
    }
}

/// Move to algebraic coordinate pair (`h2e2`).
pub fn move_to_string(mv: u32) -> String {
    format!(
        "{}{}",
        square_to_string(get_source_square(mv)),
        square_to_string(get_target_square(mv))
    )
}

#[inline]
fn mirror_square(square: usize) -> usize {
    let row = square / 11;
    let file = square % 11;
    // rows 2..=11 mirror onto 11..=2
    (13 - row) * 11 + file
}

/* ------------------------------------------------------------------ */
/*  Geometry                                                          */
/* ------------------------------------------------------------------ */

const UP: i32 = -11;
const DOWN: i32 = 11;
const LEFT: i32 = -1;
const RIGHT: i32 = 1;

const ORTHOGONALS: [i32; 4] = [LEFT, RIGHT, UP, DOWN];
const DIAGONALS: [i32; 4] = [UP + LEFT, UP + RIGHT, DOWN + LEFT, DOWN + RIGHT];

const PAWN_ATTACK_OFFSETS: [[i32; 3]; 2] = [[DOWN, LEFT, RIGHT], [UP, LEFT, RIGHT]];
const PAWN_MOVE_OFFSETS: [[i32; 3]; 2] = [[UP, LEFT, RIGHT], [DOWN, LEFT, RIGHT]];

const KNIGHT_ATTACK_OFFSETS: [[i32; 2]; 4] = [
    [UP + UP + LEFT, LEFT + LEFT + UP],
    [UP + UP + RIGHT, RIGHT + RIGHT + UP],
    [DOWN + DOWN + LEFT, LEFT + LEFT + DOWN],
    [RIGHT + RIGHT + DOWN, DOWN + DOWN + RIGHT],
];

const KNIGHT_MOVE_OFFSETS: [[i32; 2]; 4] = [
    [LEFT + LEFT + UP, LEFT + LEFT + DOWN],
    [RIGHT + RIGHT + UP, RIGHT + RIGHT + DOWN],
    [UP + UP + LEFT, UP + UP + RIGHT],
    [DOWN + DOWN + LEFT, DOWN + DOWN + RIGHT],
];

const BISHOP_MOVE_OFFSETS: [i32; 4] = [
    (UP + LEFT) * 2,
    (UP + RIGHT) * 2,
    (DOWN + LEFT) * 2,
    (DOWN + RIGHT) * 2,
];

/// Board zones: `0` = opponent half, `1` = own half, `2` = palace.
#[rustfmt::skip]
const BOARD_ZONES: [[u8; BOARD_SIZE]; 2] = [
    [
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0,
        0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0,
        0, 1, 1, 1, 2, 2, 2, 1, 1, 1, 0,
        0, 1, 1, 1, 2, 2, 2, 1, 1, 1, 0,
        0, 1, 1, 1, 2, 2, 2, 1, 1, 1, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ],
    [
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 1, 1, 1, 2, 2, 2, 1, 1, 1, 0,
        0, 1, 1, 1, 2, 2, 2, 1, 1, 1, 0,
        0, 1, 1, 1, 2, 2, 2, 1, 1, 1, 0,
        0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0,
        0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ],
];

/* ------------------------------------------------------------------ */
/*  Evaluation parameters                                             */
/* ------------------------------------------------------------------ */

/// Material weights: `P A B N C R K` for red, then black.
#[rustfmt::skip]
const MATERIAL_WEIGHTS: [i32; 15] = [
    0, 30, 120, 120, 270, 285, 600, 6000,
    -30, -120, -120, -270, -285, -600, -6000,
];

#[rustfmt::skip]
const PST_PAWN: [i32; BOARD_SIZE] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 3, 6, 9, 12, 9, 6, 3, 0, 0,
    0, 18, 36, 56, 80, 120, 80, 56, 36, 18, 0,
    0, 14, 26, 42, 60, 80, 60, 42, 26, 14, 0,
    0, 10, 20, 30, 34, 40, 34, 30, 20, 10, 0,
    0, 6, 12, 18, 18, 20, 18, 18, 12, 6, 0,
    0, 2, 0, 8, 0, 8, 0, 8, 0, 2, 0,
    0, 0, 0, -2, 0, 4, 0, -2, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

#[rustfmt::skip]
const PST_KNIGHT: [i32; BOARD_SIZE] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 4, 8, 16, 12, 4, 12, 16, 8, 4, 0,
    0, 4, 10, 28, 16, 8, 16, 28, 10, 4, 0,
    0, 12, 14, 16, 20, 18, 20, 16, 14, 12, 0,
    0, 8, 24, 18, 24, 20, 24, 18, 24, 8, 0,
    0, 6, 16, 14, 18, 16, 18, 14, 16, 6, 0,
    0, 4, 12, 16, 14, 12, 14, 16, 12, 4, 0,
    0, 2, 6, 8, 6, 10, 6, 8, 6, 2, 0,
    0, 4, 2, 8, 8, 4, 8, 8, 2, 4, 0,
    0, 0, 2, 4, 4, -2, 4, 4, 2, 0, 0,
    0, 0, -4, 0, 0, 0, 0, 0, -4, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

#[rustfmt::skip]
const PST_CANNON: [i32; BOARD_SIZE] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 6, 4, 0, -10, -12, -10, 0, 4, 6, 0,
    0, 2, 2, 0, -4, -14, -4, 0, 2, 2, 0,
    0, 2, 2, 0, -10, -8, -10, 0, 2, 2, 0,
    0, 0, 0, -2, 4, 10, 4, -2, 0, 0, 0,
    0, 0, 0, 0, 2, 8, 2, 0, 0, 0, 0,
    0, -2, 0, 4, 2, 6, 2, 4, 0, -2, 0,
    0, 0, 0, 0, 2, 4, 2, 0, 0, 0, 0,
    0, 4, 0, 8, 6, 10, 6, 8, 0, 4, 0,
    0, 0, 2, 4, 6, 6, 6, 4, 2, 0, 0,
    0, 0, 0, 2, 6, 6, 6, 2, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

#[rustfmt::skip]
const PST_ROOK: [i32; BOARD_SIZE] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 14, 14, 12, 18, 16, 18, 12, 14, 14, 0,
    0, 16, 20, 18, 24, 26, 24, 18, 20, 16, 0,
    0, 12, 12, 12, 18, 18, 18, 12, 12, 12, 0,
    0, 12, 18, 16, 22, 22, 22, 16, 18, 12, 0,
    0, 12, 14, 12, 18, 18, 18, 12, 14, 12, 0,
    0, 12, 16, 14, 20, 20, 20, 14, 16, 12, 0,
    0, 6, 10, 8, 14, 14, 14, 8, 10, 6, 0,
    0, 4, 8, 6, 14, 12, 14, 6, 8, 4, 0,
    0, 8, 4, 8, 16, 8, 16, 8, 4, 8, 0,
    0, -2, 10, 6, 14, 12, 14, 6, 10, -2, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

/// `MVV_LVA[attacker * 15 + victim]` (transcribed from the original engine,
/// including its original oddities, so move ordering stays identical).
#[rustfmt::skip]
const MVV_LVA: [i32; 225] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 106, 206, 306, 406, 506, 606, 706,
    0, 0, 0, 0, 0, 0, 0, 0, 105, 205, 305, 405, 505, 605, 705,
    0, 0, 0, 0, 0, 0, 0, 0, 104, 204, 304, 404, 504, 604, 704,
    0, 0, 0, 0, 0, 0, 0, 0, 103, 203, 303, 403, 503, 603, 703,
    0, 0, 0, 0, 0, 0, 0, 0, 102, 202, 302, 402, 502, 602, 702,
    0, 0, 0, 0, 0, 0, 0, 0, 101, 201, 301, 401, 501, 601, 701,
    0, 0, 0, 0, 0, 0, 0, 0, 100, 200, 300, 400, 500, 600, 700,
    0, 106, 206, 306, 406, 506, 606, 706, 0, 0, 0, 0, 0, 0, 0,
    0, 105, 205, 305, 405, 505, 605, 705, 0, 0, 0, 0, 0, 0, 0,
    0, 104, 204, 304, 404, 504, 604, 704, 0, 0, 0, 0, 0, 0, 0,
    0, 103, 203, 303, 403, 503, 603, 705, 0, 0, 0, 0, 0, 0, 0,
    0, 102, 202, 302, 402, 502, 602, 704, 0, 0, 0, 0, 0, 0, 0,
    0, 101, 201, 301, 401, 501, 601, 703, 0, 0, 0, 0, 0, 0, 0,
    0, 100, 200, 300, 400, 500, 600, 700, 0, 0, 0, 0, 0, 0, 0,
];

#[inline]
fn pst_for(index: usize) -> Option<&'static [i32]> {
    match index {
        0 => Some(&PST_PAWN),
        3 => Some(&PST_KNIGHT),
        4 => Some(&PST_CANNON),
        5 => Some(&PST_ROOK),
        _ => None,
    }
}

const PIECE_TO_CHAR: [char; 15] = [
    '.', 'P', 'A', 'B', 'N', 'C', 'R', 'K', 'p', 'a', 'b', 'n', 'c', 'r', 'k',
];

fn char_to_piece(c: char) -> Option<u8> {
    Some(match c {
        'P' => RED_PAWN,
        'A' => RED_ADVISOR,
        'B' | 'E' => RED_BISHOP,
        'N' | 'H' => RED_KNIGHT,
        'C' => RED_CANNON,
        'R' => RED_ROOK,
        'K' => RED_KING,
        'p' => BLACK_PAWN,
        'a' => BLACK_ADVISOR,
        'b' | 'e' => BLACK_BISHOP,
        'n' | 'h' => BLACK_KNIGHT,
        'c' => BLACK_CANNON,
        'r' => BLACK_ROOK,
        'k' => BLACK_KING,
        _ => return None,
    })
}

/* ------------------------------------------------------------------ */
/*  Time control                                                      */
/* ------------------------------------------------------------------ */

/// Search time control, mirrors the `timing` object of the JS engine.
#[derive(Clone, Copy, Debug)]
pub struct TimeControl {
    /// Remaining time for the side to move in milliseconds (-1 = unknown).
    pub time: i64,
    /// Increment for the side to move in milliseconds.
    pub inc: i64,
    /// Moves left until the next time control (defaults to 30).
    pub movestogo: i64,
    /// Fixed time for this move in milliseconds (-1 = not used).
    pub movetime: i64,
    /// Fixed depth (-1 = not used).
    pub depth: i32,
    /// `go infinite`
    pub infinite: bool,
}

impl Default for TimeControl {
    fn default() -> Self {
        TimeControl {
            time: -1,
            inc: 0,
            movestogo: 30,
            movetime: -1,
            depth: -1,
            infinite: false,
        }
    }
}

/* ------------------------------------------------------------------ */
/*  Move list                                                         */
/* ------------------------------------------------------------------ */

#[derive(Clone, Copy)]
struct ScoredMove {
    mv: u32,
    score: i32,
}

const MAX_MOVES: usize = 256;

struct MoveList {
    moves: [ScoredMove; MAX_MOVES],
    len: usize,
}

impl MoveList {
    fn new() -> Self {
        MoveList {
            moves: [ScoredMove { mv: 0, score: 0 }; MAX_MOVES],
            len: 0,
        }
    }

    #[inline]
    fn push(&mut self, mv: u32, score: i32) {
        if self.len < MAX_MOVES {
            self.moves[self.len] = ScoredMove { mv, score };
            self.len += 1;
        }
    }

    /// Incremental selection sort step used by the search.
    fn sort_next(&mut self, current: usize) {
        for next in current + 1..self.len {
            if self.moves[current].score < self.moves[next].score {
                self.moves.swap(current, next);
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Undo {
    mv: u32,
    hash_key: u32,
    sixty: u16,
}

#[derive(Clone, Copy, Default)]
struct HashEntry {
    hash_key: u32,
    depth: i32,
    flag: u8,
    score: i32,
    best_move: u32,
}

/* ------------------------------------------------------------------ */
/*  Engine                                                            */
/* ------------------------------------------------------------------ */

/// Wukong Xiangqi engine.
pub struct Engine {
    board: [u8; BOARD_SIZE],
    side: usize,
    sixty: u16,
    hash_key: u32,
    king_square: [usize; 2],
    move_stack: Vec<Undo>,
    search_ply: usize,
    game_ply: usize,
    repetition_table: Vec<u32>,

    piece_keys: Vec<u32>,
    side_key: u32,
    random_state: u32,

    hash_table: Vec<HashEntry>,
    hash_entries: usize,

    nodes: u64,
    pv_table: Vec<u32>,
    pv_length: [usize; MAX_PLY_SLOTS + 1],
    killer_moves: [u32; MAX_PLY + MAX_PLY_SLOTS],
    history_moves: Vec<i32>,
    follow_pv: bool,

    stopped: bool,
    stop_deadline: Option<Instant>,
    stop_flag: Arc<AtomicBool>,
    time_control: TimeControl,

    book: Option<Book>,
    own_book: bool,

    verbose: bool,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    /// Creates an engine positioned on the starting position.
    pub fn new() -> Self {
        let mut engine = Engine {
            board: [OFFBOARD; BOARD_SIZE],
            side: RED as usize,
            sixty: 0,
            hash_key: 0,
            king_square: [0, 0],
            move_stack: Vec::with_capacity(1024),
            search_ply: 0,
            game_ply: 0,
            repetition_table: vec![0; 1000],
            piece_keys: Vec::with_capacity(15 * BOARD_SIZE),
            side_key: 0,
            random_state: 1_804_289_383,
            hash_table: Vec::new(),
            hash_entries: 838_860,
            nodes: 0,
            pv_table: vec![0; MAX_PLY_SLOTS * 64 + 64],
            pv_length: [0; MAX_PLY_SLOTS + 1],
            killer_moves: [0; MAX_PLY + MAX_PLY_SLOTS],
            history_moves: vec![0; 15 * BOARD_SIZE],
            follow_pv: false,
            stopped: false,
            stop_deadline: None,
            stop_flag: Arc::new(AtomicBool::new(false)),
            time_control: TimeControl::default(),
            book: None,
            own_book: true,
            verbose: false,
        };
        engine.init_random_keys();
        engine.init_hash_table();
        engine.set_board(START_FEN);
        engine
    }

    /* ---------------------- configuration ---------------------- */

    /// Enables/disables stdout diagnostics (`info`, board dumps, perft output).
    pub fn set_verbose(&mut self, verbose: bool) {
        self.verbose = verbose;
    }

    pub fn verbose(&self) -> bool {
        self.verbose
    }

    /// Shares an external stop flag with the engine (used by the UCI front end).
    pub fn set_stop_flag(&mut self, flag: Arc<AtomicBool>) {
        self.stop_flag = flag;
    }

    pub fn set_time_control(&mut self, time_control: TimeControl) {
        self.time_control = time_control;
    }

    pub fn time_control(&self) -> TimeControl {
        self.time_control
    }

    /// Sets the transposition table size in MiB (clamped to 4..=128).
    pub fn set_hash_size(&mut self, mb: u32) {
        let mb = mb.clamp(4, 128);
        self.hash_entries = (mb as usize * 0x10_0000) / 20;
        self.init_hash_table();
        if self.verbose {
            println!("Set hash table size to {} Mb", mb);
            println!("Hash table initialized with {} entries", self.hash_entries);
        }
    }

    /// Loads an opening book. Returns `false` (keeping the previous book) when
    /// the file cannot be read or contains no lines.
    pub fn set_book_file(&mut self, path: &str) -> bool {
        match Book::load(Path::new(path)) {
            Ok(book) if !book.is_empty() => {
                if self.verbose {
                    println!("info string loaded book {} ({} lines)", path, book.len());
                }
                self.book = Some(book);
                true
            }
            Ok(_) => {
                if self.verbose {
                    println!("info string book {} has no lines", path);
                }
                false
            }
            Err(error) => {
                if self.verbose {
                    println!("info string cannot load book {}: {}", path, error);
                }
                false
            }
        }
    }

    /// Uses a book that was built in memory.
    pub fn set_book(&mut self, book: Book) {
        self.book = Some(book);
    }

    pub fn book(&self) -> Option<&Book> {
        self.book.as_ref()
    }

    /// Enables or disables book probing (enabled by default; a book must be
    /// loaded for it to have any effect).
    pub fn set_own_book(&mut self, enabled: bool) {
        self.own_book = enabled;
    }

    pub fn own_book(&self) -> bool {
        self.own_book
    }

    /// Returns the book move for the current position, if one is available and
    /// legal.
    fn book_move(&self) -> Option<u32> {
        if !self.own_book {
            return None;
        }
        let book = self.book.as_ref()?;
        let history: Vec<String> = self
            .move_stack
            .iter()
            .map(|undo| move_to_string(undo.mv))
            .collect();
        let candidate = book.probe(&history)?;
        self.move_from_string(candidate)
    }
    /* ---------------------- accessors ---------------------- */

    pub fn side(&self) -> u8 {
        self.side as u8
    }

    pub fn sixty(&self) -> u16 {
        self.sixty
    }

    pub fn hash_key(&self) -> u32 {
        self.hash_key
    }

    pub fn king_square(&self, color: u8) -> usize {
        self.king_square[color as usize]
    }

    pub fn piece_at(&self, square: usize) -> u8 {
        self.board[square]
    }

    /// True when `color` is in check.
    pub fn in_check(&self, color: u8) -> bool {
        self.is_square_attacked(self.king_square[color as usize], (color ^ 1) as usize)
    }

    /// Moves played from the current game start, in coordinate notation.
    pub fn moves(&self) -> Vec<String> {
        self.move_stack
            .iter()
            .map(|undo| move_to_string(undo.mv))
            .collect()
    }

    /* ---------------------- board setup ---------------------- */

    fn reset_board(&mut self) {
        for square in 0..BOARD_SIZE {
            let row = square / 11;
            let file = square % 11;
            self.board[square] = if (2..=11).contains(&row) && (1..=9).contains(&file) {
                EMPTY
            } else {
                OFFBOARD
            };
        }
        self.side = RED as usize;
        self.sixty = 0;
        self.hash_key = 0;
        self.king_square = [0, 0];
        self.move_stack.clear();
        self.search_ply = 0;
        self.game_ply = 0;
        self.repetition_table
            .iter_mut()
            .for_each(|entry| *entry = 0);
    }

    /// Loads a position from a FEN string.
    pub fn set_board(&mut self, fen: &str) {
        self.reset_board();

        let mut fields = fen.split_whitespace();
        let placement = fields.next().unwrap_or("");

        let mut row = 2usize;
        let mut file = 1usize;
        for ch in placement.chars() {
            match ch {
                '/' => {
                    row += 1;
                    file = 1;
                }
                '1'..='9' => file += (ch as u8 - b'0') as usize,
                _ => {
                    if let Some(piece) = char_to_piece(ch) {
                        if row < 12 && (1..=9).contains(&file) {
                            let square = row * 11 + file;
                            self.board[square] = piece;
                            match piece {
                                RED_KING => self.king_square[RED as usize] = square,
                                BLACK_KING => self.king_square[BLACK as usize] = square,
                                _ => {}
                            }
                        }
                        file += 1;
                    }
                }
            }
        }

        let rest: Vec<&str> = fen.split_whitespace().collect();
        self.side = if rest.get(1) == Some(&"b") {
            BLACK as usize
        } else {
            RED as usize
        };
        self.sixty = rest.get(4).and_then(|s| s.parse::<u16>().ok()).unwrap_or(0);
        self.hash_key = self.generate_hash_key();
    }

    /// Exports the current position as a FEN string.
    pub fn generate_fen(&self) -> String {
        let mut fen = String::new();
        for row in 2..12 {
            let mut empty = 0;
            for file in 1..10 {
                let piece = self.board[row * 11 + file];
                if piece == EMPTY {
                    empty += 1;
                } else {
                    if empty > 0 {
                        fen.push_str(&empty.to_string());
                        empty = 0;
                    }
                    fen.push(PIECE_TO_CHAR[piece as usize]);
                }
            }
            if empty > 0 {
                fen.push_str(&empty.to_string());
            }
            if row < 11 {
                fen.push('/');
            }
        }
        let side = if self.side == RED as usize { 'w' } else { 'b' };
        format!("{} {} - - {} 1", fen, side, self.sixty)
    }

    /// Renders the board the same way the JavaScript engine does.
    pub fn board_string(&self) -> String {
        let mut out = String::new();
        for rank in 0..14 {
            for file in 0..11 {
                let square = rank * 11 + file;
                if self.board[square] != OFFBOARD {
                    if file == 1 {
                        out.push_str(&format!("{}  ", 11 - rank));
                    }
                    out.push(PIECE_TO_CHAR[self.board[square] as usize]);
                    out.push(' ');
                }
            }
            if rank < 13 {
                out.push('\n');
            }
        }
        out.push_str("   a b c d e f g h i\n\n");
        out.push_str(&format!(
            "   side:           {}\n",
            if self.side == RED as usize { 'r' } else { 'b' }
        ));
        out.push_str(&format!("   sixty:          {}\n", self.sixty));
        out.push_str(&format!("   hash key:      {}\n", self.hash_key as i32));
        out.push_str(&format!(
            "   king squares:  [{}, {}]\n",
            square_to_string(self.king_square[RED as usize]),
            square_to_string(self.king_square[BLACK as usize])
        ));
        out
    }

    /// Prints the board (same layout as `printBoard()` in the JS engine).
    pub fn print_board(&self) {
        print!("{}", self.board_string());
    }

    /* ---------------------- hashing ---------------------- */

    fn random(&mut self) -> u32 {
        let mut number = self.random_state;
        number ^= number.wrapping_shl(13);
        number ^= ((number as i32) >> 17) as u32;
        number ^= number.wrapping_shl(5);
        self.random_state = number;
        number
    }

    fn init_random_keys(&mut self) {
        self.piece_keys.clear();
        self.piece_keys.reserve(15 * BOARD_SIZE);
        for _ in 0..15 * BOARD_SIZE {
            let key = self.random();
            self.piece_keys.push(key);
        }
        self.side_key = self.random();
    }

    fn generate_hash_key(&self) -> u32 {
        let mut key = 0u32;
        for square in 0..BOARD_SIZE {
            let piece = self.board[square];
            if piece != OFFBOARD && piece != EMPTY {
                key ^= self.piece_keys[piece as usize * BOARD_SIZE + square];
            }
        }
        if self.side == RED as usize {
            key ^= self.side_key;
        }
        key
    }

    fn init_hash_table(&mut self) {
        self.hash_table.clear();
        self.hash_table
            .resize(self.hash_entries, HashEntry::default());
    }

    /* ---------------------- attacks ---------------------- */

    /// Bounds-checked board read; off-board squares read as `OFFBOARD`.
    #[inline]
    fn at(&self, square: i32) -> u8 {
        if square < 0 || square as usize >= BOARD_SIZE {
            OFFBOARD
        } else {
            self.board[square as usize]
        }
    }

    fn is_square_attacked(&self, square: usize, color: usize) -> bool {
        let knight = if color == RED as usize {
            RED_KNIGHT
        } else {
            BLACK_KNIGHT
        };
        let rook = if color == RED as usize {
            RED_ROOK
        } else {
            BLACK_ROOK
        };
        let cannon = if color == RED as usize {
            RED_CANNON
        } else {
            BLACK_CANNON
        };
        let king = if color == RED as usize {
            RED_KING
        } else {
            BLACK_KING
        };
        let pawn = if color == RED as usize {
            RED_PAWN
        } else {
            BLACK_PAWN
        };

        // knights
        for direction in 0..4 {
            let blocker = self.at(square as i32 + DIAGONALS[direction]);
            if blocker == EMPTY {
                for offset in 0..2 {
                    let target = self.at(square as i32 + KNIGHT_ATTACK_OFFSETS[direction][offset]);
                    if target == knight {
                        return true;
                    }
                }
            }
        }

        // king, rooks & cannons
        for direction in 0..4 {
            let mut square_index = square as i32 + ORTHOGONALS[direction];
            let mut jump_over = 0;
            loop {
                let piece = self.at(square_index);
                if piece == OFFBOARD {
                    break;
                }
                if jump_over == 0 && (piece == rook || piece == king) {
                    return true;
                }
                if piece != EMPTY {
                    jump_over += 1;
                }
                if jump_over == 2 && piece == cannon {
                    return true;
                }
                square_index += ORTHOGONALS[direction];
            }
        }

        // pawns
        for direction in 0..3 {
            let target = self.at(square as i32 + PAWN_ATTACK_OFFSETS[color][direction]);
            if target == pawn {
                return true;
            }
        }

        false
    }

    /* ---------------------- move generation ---------------------- */

    fn push_move(
        &self,
        move_list: &mut MoveList,
        source: usize,
        target: usize,
        source_piece: u8,
        target_piece: u8,
        only_captures: u8,
    ) {
        if target_piece != EMPTY && PIECE_COLOR[target_piece as usize] as usize == self.side {
            return;
        }
        if target_piece == EMPTY && only_captures != 0 {
            return;
        }

        let mv = if target_piece != EMPTY {
            encode_move(source, target, source_piece, target_piece, 1)
        } else {
            encode_move(source, target, source_piece, target_piece, 0)
        };

        let score = if get_capture_flag(mv) != 0 {
            MVV_LVA[source_piece as usize * 15 + target_piece as usize] + 10000
        } else {
            let ply = self.search_ply.min(self.killer_moves.len() - 1 - MAX_PLY);
            if self.killer_moves[ply] == mv {
                9000
            } else if self.killer_moves[MAX_PLY + ply] == mv {
                8000
            } else {
                self.history_moves[source_piece as usize * BOARD_SIZE + target]
            }
        };

        move_list.push(mv, score);
    }

    fn generate_moves(&self, only_captures: u8) -> MoveList {
        let mut move_list = MoveList::new();

        for source in 0..BOARD_SIZE {
            let piece = self.board[source];
            if piece == OFFBOARD {
                continue;
            }
            if PIECE_COLOR[piece as usize] as usize != self.side {
                continue;
            }

            match PIECE_TYPE[piece as usize] {
                PAWN => {
                    let offsets = PAWN_MOVE_OFFSETS[self.side];
                    for direction in 0..offsets.len() {
                        let target = source as i32 + offsets[direction];
                        let target_piece = self.at(target);
                        if target_piece != OFFBOARD {
                            self.push_move(
                                &mut move_list,
                                source,
                                target as usize,
                                piece,
                                target_piece,
                                only_captures,
                            );
                        }
                        if BOARD_ZONES[self.side][source] != 0 {
                            break;
                        }
                    }
                }
                KING | ADVISOR => {
                    let offsets = if PIECE_TYPE[piece as usize] == KING {
                        ORTHOGONALS
                    } else {
                        DIAGONALS
                    };
                    for direction in 0..4 {
                        let target = source as i32 + offsets[direction];
                        if target < 0 || target as usize >= BOARD_SIZE {
                            continue;
                        }
                        let target_square = target as usize;
                        if BOARD_ZONES[self.side][target_square] == 2 {
                            self.push_move(
                                &mut move_list,
                                source,
                                target_square,
                                piece,
                                self.board[target_square],
                                only_captures,
                            );
                        }
                    }
                }
                BISHOP => {
                    for direction in 0..4 {
                        let target = source as i32 + BISHOP_MOVE_OFFSETS[direction];
                        if target < 0 || target as usize >= BOARD_SIZE {
                            continue;
                        }
                        let target_square = target as usize;
                        let jump_over = source as i32 + DIAGONALS[direction];
                        if BOARD_ZONES[self.side][target_square] != 0 && self.at(jump_over) == EMPTY
                        {
                            self.push_move(
                                &mut move_list,
                                source,
                                target_square,
                                piece,
                                self.board[target_square],
                                only_captures,
                            );
                        }
                    }
                }
                KNIGHT => {
                    for direction in 0..4 {
                        if self.at(source as i32 + ORTHOGONALS[direction]) == EMPTY {
                            for offset in 0..2 {
                                let target = source as i32 + KNIGHT_MOVE_OFFSETS[direction][offset];
                                let target_piece = self.at(target);
                                if target_piece != OFFBOARD {
                                    self.push_move(
                                        &mut move_list,
                                        source,
                                        target as usize,
                                        piece,
                                        target_piece,
                                        only_captures,
                                    );
                                }
                            }
                        }
                    }
                }
                ROOK | CANNON => {
                    let piece_type = PIECE_TYPE[piece as usize];
                    for direction in 0..4 {
                        let mut target = source as i32 + ORTHOGONALS[direction];
                        let mut jump_over = 0;
                        loop {
                            let target_piece = self.at(target);
                            if target_piece == OFFBOARD {
                                break;
                            }

                            if jump_over == 0
                                && ((piece_type == ROOK
                                    && PIECE_COLOR[target_piece as usize] as usize != self.side)
                                    || (piece_type == CANNON && target_piece == EMPTY))
                            {
                                self.push_move(
                                    &mut move_list,
                                    source,
                                    target as usize,
                                    piece,
                                    target_piece,
                                    only_captures,
                                );
                            }

                            if target_piece != EMPTY {
                                jump_over += 1;
                            }
                            if target_piece != EMPTY
                                && piece_type == CANNON
                                && PIECE_COLOR[target_piece as usize] as usize != self.side
                                && jump_over == 2
                            {
                                self.push_move(
                                    &mut move_list,
                                    source,
                                    target as usize,
                                    piece,
                                    target_piece,
                                    only_captures,
                                );
                                break;
                            }

                            target += ORTHOGONALS[direction];
                        }
                    }
                }
                _ => {}
            }
        }

        move_list
    }

    /// Generates legal moves without leaving the board modified.
    pub fn generate_legal_moves(&mut self) -> Vec<u32> {
        let move_list = self.generate_moves(ALL_MOVES);
        let mut legal = Vec::with_capacity(move_list.len);
        for count in 0..move_list.len {
            let mv = move_list.moves[count].mv;
            if self.make_move(mv) {
                legal.push(mv);
                self.take_back();
            }
        }
        legal
    }

    /* ---------------------- make / take back ---------------------- */

    /// Makes a move. Returns `false` (and keeps the board untouched) when the
    /// move is illegal, e.g. leaves the own king in check.
    pub fn make_move(&mut self, mv: u32) -> bool {
        self.search_ply += 1;
        self.game_ply += 1;

        if self.game_ply >= self.repetition_table.len() {
            self.repetition_table.resize(self.game_ply + 1, 0);
        }
        self.repetition_table[self.game_ply] = self.hash_key;

        self.move_stack.push(Undo {
            mv,
            hash_key: self.hash_key,
            sixty: self.sixty,
        });

        let source = get_source_square(mv);
        let target = get_target_square(mv);
        let source_piece = get_source_piece(mv);
        let target_piece = get_target_piece(mv);
        let capture = get_capture_flag(mv) != 0;

        if source >= BOARD_SIZE || target >= BOARD_SIZE {
            self.take_back();
            return false;
        }

        self.board[target] = source_piece;
        self.board[source] = EMPTY;

        self.hash_key ^= self.piece_keys[source_piece as usize * BOARD_SIZE + source];
        self.hash_key ^= self.piece_keys[source_piece as usize * BOARD_SIZE + target];

        if capture {
            self.sixty = 0;
            self.hash_key ^= self.piece_keys[target_piece as usize * BOARD_SIZE + target];
        } else {
            self.sixty = self.sixty.saturating_add(1);
        }

        if self.board[target] == RED_KING || self.board[target] == BLACK_KING {
            self.king_square[self.side] = target;
        }

        self.side ^= 1;
        self.hash_key ^= self.side_key;

        if self.is_square_attacked(self.king_square[self.side ^ 1], self.side) {
            self.take_back();
            false
        } else {
            true
        }
    }

    /// Takes back the last move.
    pub fn take_back(&mut self) {
        let Some(undo) = self.move_stack.pop() else {
            return;
        };

        if self.search_ply > 0 {
            self.search_ply -= 1;
        }
        if self.game_ply > 0 {
            self.game_ply -= 1;
        }

        let mv = undo.mv;
        let source = get_source_square(mv);
        let target = get_target_square(mv);

        self.board[source] = get_source_piece(mv);
        self.board[target] = EMPTY;
        if get_capture_flag(mv) != 0 {
            self.board[target] = get_target_piece(mv);
        }

        if self.board[source] == RED_KING || self.board[source] == BLACK_KING {
            self.king_square[self.side ^ 1] = source;
        }

        self.side ^= 1;
        self.sixty = undo.sixty;
        self.hash_key = undo.hash_key;
    }

    fn make_null_move(&mut self) {
        self.move_stack.push(Undo {
            mv: 0,
            hash_key: self.hash_key,
            sixty: self.sixty,
        });
        self.sixty = 0;
        self.side ^= 1;
        self.hash_key ^= self.side_key;
    }

    fn take_null_move(&mut self) {
        if let Some(undo) = self.move_stack.pop() {
            self.sixty = undo.sixty;
            self.hash_key = undo.hash_key;
            self.side ^= 1;
        }
    }

    /* ---------------------- move notation ---------------------- */

    /// Parses a move in coordinate notation and validates it against the
    /// pseudo-legal move list (same behaviour as the JS `moveFromString`).
    pub fn move_from_string(&self, text: &str) -> Option<u32> {
        let bytes = text.as_bytes();
        if bytes.len() < 4 {
            return None;
        }
        if !matches!(bytes[0], b'a'..=b'i') || !bytes[1].is_ascii_digit() {
            return None;
        }
        if !matches!(bytes[2], b'a'..=b'i') || !bytes[3].is_ascii_digit() {
            return None;
        }

        let source = (11 - (bytes[1] - b'0') as i32) * 11 + (bytes[0] - b'a') as i32 + 1;
        let target = (11 - (bytes[3] - b'0') as i32) * 11 + (bytes[2] - b'a') as i32 + 1;

        let move_list = self.generate_moves(ALL_MOVES);
        for count in 0..move_list.len {
            let mv = move_list.moves[count].mv;
            if get_source_square(mv) as i32 == source && get_target_square(mv) as i32 == target {
                return Some(mv);
            }
        }
        None
    }

    /// Plays a whitespace-separated sequence of coordinate moves.
    pub fn load_moves(&mut self, moves: &str) {
        for token in moves.split_whitespace() {
            if let Some(mv) = self.move_from_string(token) {
                self.make_move(mv);
            }
        }
        self.search_ply = 0;
    }

    /* ---------------------- evaluation ---------------------- */

    fn evaluate(&self) -> i32 {
        let mut score = 0;

        for square in 0..BOARD_SIZE {
            let piece = self.board[square];
            if piece == EMPTY || piece == OFFBOARD {
                continue;
            }

            score += MATERIAL_WEIGHTS[piece as usize];

            let pst_index = (PIECE_TYPE[piece as usize] - 16) as usize;
            if let Some(table) = pst_for(pst_index) {
                if PIECE_COLOR[piece as usize] as usize == RED as usize {
                    score += table[square];
                } else {
                    score -= table[mirror_square(square)];
                }
            }
        }

        if self.side == RED as usize {
            score
        } else {
            -score
        }
    }

    /* ---------------------- transposition table ---------------------- */

    fn hash_index(&self) -> usize {
        (self.hash_key & 0x7FFF_FFFF) as usize % self.hash_entries
    }

    fn read_hash_entry(
        &self,
        alpha: i32,
        beta: i32,
        depth: i32,
        best_move: &mut u32,
    ) -> Option<i32> {
        let entry = &self.hash_table[self.hash_index()];

        if entry.hash_key == self.hash_key {
            if entry.depth >= depth {
                let mut score = entry.score;
                if score < -MATE_SCORE {
                    score += self.search_ply as i32;
                }
                if score > MATE_SCORE {
                    score -= self.search_ply as i32;
                }

                if entry.flag == HASH_EXACT {
                    return Some(score);
                }
                if entry.flag == HASH_ALPHA && score <= alpha {
                    return Some(alpha);
                }
                if entry.flag == HASH_BETA && score >= beta {
                    return Some(beta);
                }
            }

            *best_move = entry.best_move;
        }

        None
    }

    fn write_hash_entry(&mut self, mut score: i32, best_move: u32, depth: i32, flag: u8) {
        let index = self.hash_index();

        if score < -MATE_SCORE {
            score -= self.search_ply as i32;
        }
        if score > MATE_SCORE {
            score += self.search_ply as i32;
        }

        let entry = &mut self.hash_table[index];
        entry.hash_key = self.hash_key;
        entry.score = score;
        entry.flag = flag;
        entry.depth = depth;
        entry.best_move = best_move;
    }

    /* ---------------------- search ---------------------- */

    fn clear_search(&mut self) {
        self.nodes = 0;
        self.stopped = false;
        self.search_ply = 0;
        self.pv_table.iter_mut().for_each(|entry| *entry = 0);
        self.pv_length.iter_mut().for_each(|entry| *entry = 0);
        self.killer_moves.iter_mut().for_each(|entry| *entry = 0);
        self.history_moves.iter_mut().for_each(|entry| *entry = 0);
    }

    fn past_deadline(&self) -> bool {
        self.stop_deadline
            .is_some_and(|deadline| Instant::now() > deadline)
    }

    fn check_time(&mut self) {
        if self.stopped {
            return;
        }
        if self.stop_flag.load(Ordering::Relaxed) || self.past_deadline() {
            self.stopped = true;
        }
    }

    fn is_repetition(&self) -> bool {
        for index in 0..self.game_ply {
            if self.repetition_table[index] == self.hash_key {
                return true;
            }
        }
        false
    }

    fn sort_pv_move(&mut self, move_list: &mut MoveList, best_move: u32) {
        for count in 0..move_list.len {
            if move_list.moves[count].mv == best_move {
                move_list.moves[count].score = 30000;
                return;
            }
        }

        if self.search_ply > 0 && self.follow_pv {
            self.follow_pv = false;
            let pv_move = self.pv_table[self.search_ply];
            for count in 0..move_list.len {
                if move_list.moves[count].mv == pv_move {
                    self.follow_pv = true;
                    move_list.moves[count].score = 20000;
                    break;
                }
            }
        }
    }

    fn store_pv_move(&mut self, mv: u32) {
        self.pv_table[self.search_ply * 64 + self.search_ply] = mv;
        let mut next_ply = self.search_ply + 1;
        while next_ply < self.pv_length[self.search_ply + 1] {
            self.pv_table[self.search_ply * 64 + next_ply] =
                self.pv_table[(self.search_ply + 1) * 64 + next_ply];
            next_ply += 1;
        }
        self.pv_length[self.search_ply] = self.pv_length[self.search_ply + 1];
    }

    fn quiescence(&mut self, mut alpha: i32, beta: i32) -> i32 {
        self.pv_length[self.search_ply] = self.search_ply;
        self.nodes += 1;

        if self.nodes & 2047 == 0 {
            self.check_time();
            if self.stopped {
                return 0;
            }
        }

        if self.search_ply > MAX_PLY - 1 {
            return self.evaluate();
        }

        let evaluation = self.evaluate();

        if evaluation >= beta {
            return beta;
        }
        if evaluation > alpha {
            alpha = evaluation;
        }

        let mut move_list = self.generate_moves(ONLY_CAPTURES);
        self.sort_pv_move(&mut move_list, 0);

        for count in 0..move_list.len {
            move_list.sort_next(count);
            let mv = move_list.moves[count].mv;

            if !self.make_move(mv) {
                continue;
            }
            let score = -self.quiescence(-beta, -alpha);
            self.take_back();

            if self.stopped {
                return 0;
            }
            if score > alpha {
                self.store_pv_move(mv);
                alpha = score;
                if score >= beta {
                    return beta;
                }
            }
        }

        alpha
    }

    fn negamax(&mut self, mut alpha: i32, mut beta: i32, mut depth: i32, null_move: bool) -> i32 {
        if self.search_ply >= MAX_PLY_SLOTS - 1 {
            return self.evaluate();
        }

        self.pv_length[self.search_ply] = self.search_ply;

        let mut best_move = 0u32;
        let mut hash_flag = HASH_ALPHA;
        let pv_node = beta - alpha > 1;
        let mut futility_pruning = false;

        if self.search_ply > 0 {
            if let Some(score) = self.read_hash_entry(alpha, beta, depth, &mut best_move) {
                if !pv_node {
                    return score;
                }
            }
        }

        if self.nodes & 2047 == 0 {
            self.check_time();
            if self.stopped {
                return 0;
            }
        }

        if self.sixty >= 120 {
            return 0;
        }
        if self.search_ply > 0 && self.is_repetition() {
            return -MATERIAL_WEIGHTS[RED_CANNON as usize];
        }
        if depth == 0 {
            self.nodes += 1;
            return self.quiescence(alpha, beta);
        }

        // mate distance pruning
        if alpha < -MATE_VALUE {
            alpha = -MATE_VALUE;
        }
        if beta > MATE_VALUE - 1 {
            beta = MATE_VALUE - 1;
        }
        if alpha >= beta {
            return alpha;
        }

        let mut legal_moves = 0;
        let in_check = self.is_square_attacked(self.king_square[self.side], self.side ^ 1);

        // check extension
        if in_check {
            depth += 1;
        }

        if !in_check && !pv_node {
            let static_eval = self.evaluate();

            // evaluation pruning
            if depth < 3 && (beta - 1).abs() > -MATE_VALUE + 100 {
                let eval_margin = MATERIAL_WEIGHTS[RED_PAWN as usize] * depth;
                if static_eval - eval_margin >= beta {
                    return static_eval - eval_margin;
                }
            }

            if null_move {
                // null move pruning
                if self.search_ply > 0 && depth > 2 && static_eval >= beta {
                    self.make_null_move();
                    let score = -self.negamax(-beta, -beta + 1, depth - 1 - 2, false);
                    self.take_null_move();

                    if self.stopped {
                        return 0;
                    }
                    if score >= beta {
                        return beta;
                    }
                }

                // razoring
                let mut score = static_eval + MATERIAL_WEIGHTS[RED_PAWN as usize];
                if score < beta && depth == 1 {
                    let new_score = self.quiescence(alpha, beta);
                    return if new_score > score { new_score } else { score };
                }
                score += MATERIAL_WEIGHTS[RED_PAWN as usize];
                if score < beta && depth < 4 {
                    let new_score = self.quiescence(alpha, beta);
                    if new_score < beta {
                        return if new_score > score { new_score } else { score };
                    }
                }
            }

            // futility pruning
            let futility_margin = [
                0,
                MATERIAL_WEIGHTS[RED_PAWN as usize],
                MATERIAL_WEIGHTS[RED_KNIGHT as usize],
                MATERIAL_WEIGHTS[RED_CANNON as usize],
            ];
            if depth < 4
                && alpha.abs() < MATE_SCORE
                && static_eval + futility_margin[depth as usize] <= alpha
            {
                futility_pruning = true;
            }
        }

        let mut moves_searched = 0;
        let mut score;
        let mut move_list = self.generate_moves(ALL_MOVES);

        self.sort_pv_move(&mut move_list, best_move);

        for count in 0..move_list.len {
            move_list.sort_next(count);
            let mv = move_list.moves[count].mv;

            if !self.make_move(mv) {
                continue;
            }
            legal_moves += 1;

            if futility_pruning
                && moves_searched > 0
                && get_capture_flag(mv) == 0
                && !self.is_square_attacked(self.king_square[self.side], self.side ^ 1)
            {
                self.take_back();
                continue;
            }

            if moves_searched == 0 {
                score = -self.negamax(-beta, -alpha, depth - 1, true);
            } else {
                let killer1 = self.killer_moves[self.search_ply];
                let killer2 = self.killer_moves[MAX_PLY + self.search_ply];

                // late move reduction
                if !pv_node
                    && moves_searched > 3
                    && depth > 2
                    && !in_check
                    && (get_source_square(mv) != get_source_square(killer1)
                        || get_target_square(mv) != get_target_square(killer1))
                    && (get_source_square(mv) != get_source_square(killer2)
                        || get_target_square(mv) != get_target_square(killer2))
                    && get_capture_flag(mv) == 0
                {
                    score = -self.negamax(-alpha - 1, -alpha, depth - 2, true);
                } else {
                    score = alpha + 1;
                }

                // principal variation search
                if score > alpha {
                    score = -self.negamax(-alpha - 1, -alpha, depth - 1, true);
                    if score > alpha && score < beta {
                        score = -self.negamax(-beta, -alpha, depth - 1, true);
                    }
                }
            }

            self.take_back();
            moves_searched += 1;

            if self.stopped {
                return 0;
            }
            if score > alpha {
                hash_flag = HASH_EXACT;
                best_move = mv;
                alpha = score;
                self.store_pv_move(mv);

                // store history moves
                if get_capture_flag(mv) == 0 {
                    self.history_moves[self.board[get_source_square(mv)] as usize * BOARD_SIZE
                        + get_target_square(mv)] += depth;
                }

                if score >= beta {
                    self.write_hash_entry(beta, best_move, depth, HASH_BETA);

                    if get_capture_flag(mv) == 0 {
                        self.killer_moves[MAX_PLY + self.search_ply] =
                            self.killer_moves[self.search_ply];
                        self.killer_moves[self.search_ply] = mv;
                    }

                    return beta;
                }
            }
        }

        // checkmate or stalemate is a win
        if legal_moves == 0 {
            return -MATE_VALUE + self.search_ply as i32;
        }

        self.write_hash_entry(alpha, best_move, depth, hash_flag);

        alpha
    }

    fn compute_deadline(&self, start: Instant) -> Option<Instant> {
        let tc = &self.time_control;
        if tc.infinite {
            return None;
        }

        let mut movestogo = if tc.movestogo > 0 { tc.movestogo } else { 30 };
        let mut time = tc.time;
        if tc.movetime != -1 {
            time = tc.movetime;
            movestogo = 1;
        }
        if time == -1 {
            return None;
        }

        let time_total = time - 50;
        let mut move_time = time_total / movestogo + tc.inc;
        if tc.inc > 0 && time_total < 5 * tc.inc {
            move_time = 75 * tc.inc / 100;
        }

        let millis = move_time.max(1) as u64;
        Some(start + Duration::from_millis(millis))
    }

    /// Iterative deepening search. Returns the best move, `0` if none was found.
    ///
    /// `depth` is the maximum depth. Prints UCI `info`/`bestmove` lines when
    /// verbose is enabled.
    pub fn search(&mut self, depth: i32) -> u32 {
        let start = Instant::now();
        let deadline = self.compute_deadline(start);

        self.clear_search();
        self.stop_deadline = deadline;

        if let Some(book_move) = self.book_move() {
            if self.verbose {
                println!("info string book move {}", move_to_string(book_move));
                println!("bestmove {}", move_to_string(book_move));
            }
            return book_move;
        }

        let max_depth = depth.max(1);
        let mut last_best_move = 0u32;

        for current_depth in 1..=max_depth {
            last_best_move = self.pv_table[0];
            self.follow_pv = true;
            let score = self.negamax(-INFINITY, INFINITY, current_depth, true);

            if self.stopped || self.past_deadline() {
                break;
            }

            let elapsed = start.elapsed().as_millis();
            let mut info = if (-MATE_VALUE..=-MATE_SCORE).contains(&score) {
                let plies = -(score + MATE_VALUE) / 2 - 1;
                format!(
                    "info score mate {} depth {} nodes {} time {} pv ",
                    plies, current_depth, self.nodes, elapsed
                )
            } else if (MATE_SCORE..=MATE_VALUE).contains(&score) {
                let plies = (MATE_VALUE - score) / 2 + 1;
                format!(
                    "info score mate {} depth {} nodes {} time {} pv ",
                    plies, current_depth, self.nodes, elapsed
                )
            } else {
                format!(
                    "info score cp {} depth {} nodes {} time {} pv ",
                    score, current_depth, self.nodes, elapsed
                )
            };

            for count in 0..self.pv_length[0] {
                info.push_str(&move_to_string(self.pv_table[count]));
                info.push(' ');
            }

            if self.verbose {
                println!("{}", info);
            }

            if info.contains("mate") || info.contains("-49000") {
                break;
            }
        }

        let best_move = if self.stopped {
            last_best_move
        } else {
            self.pv_table[0]
        };

        if self.verbose {
            let notation = if best_move == 0 {
                "0000".to_string()
            } else {
                move_to_string(best_move)
            };
            println!("bestmove {}", notation);
        }

        best_move
    }

    /* ---------------------- perft ---------------------- */

    fn perft_driver(&mut self, depth: i32) -> u64 {
        if depth == 0 {
            return 1;
        }

        let mut nodes = 0;
        let move_list = self.generate_moves(ALL_MOVES);

        for count in 0..move_list.len {
            let mv = move_list.moves[count].mv;
            if !self.make_move(mv) {
                continue;
            }
            nodes += self.perft_driver(depth - 1);
            self.take_back();
        }

        nodes
    }

    /// Counts leaf nodes of the move tree.
    pub fn perft_nodes(&mut self, depth: i32) -> u64 {
        self.perft_driver(depth)
    }

    /// Runs a perft test, printing per-move node counts when verbose.
    pub fn perft(&mut self, depth: i32) -> u64 {
        let start = Instant::now();
        let mut total = 0;

        if self.verbose {
            println!("   Performance test:\n");
        }

        let move_list = self.generate_moves(ALL_MOVES);

        for count in 0..move_list.len {
            let mv = move_list.moves[count].mv;
            if !self.make_move(mv) {
                continue;
            }
            let nodes = self.perft_driver(depth - 1);
            self.take_back();
            total += nodes;

            if self.verbose {
                println!(
                    "   move {}{} {}    nodes: {}",
                    count + 1,
                    if count < 9 { ":  " } else { ": " },
                    move_to_string(mv),
                    nodes
                );
            }
        }

        if self.verbose {
            println!(
                "\n   Depth: {}\n   Nodes: {}\n    Time: {} ms\n",
                depth,
                total,
                start.elapsed().as_millis()
            );
        }

        total
    }
}
