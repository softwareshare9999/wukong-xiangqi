//! Minimal UCI front end, mirroring `src/engine/uci.js`.
//!
//! Supported commands: `uci`, `isready`, `ucinewgame`, `position`, `go`,
//! `stop`, `quit`, `setoption name Hash value <MB>` and the non-UCI `perft`.

use std::io::{self, BufRead};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use crate::{Engine, TimeControl, RED, START_FEN, VERSION};

/// Runs the UCI protocol loop until `quit` or end of input.
pub fn run() {
    let mut engine = Engine::new();
    engine.set_verbose(true);
    load_default_book(&mut engine);

    let stop_flag = Arc::new(AtomicBool::new(false));
    engine.set_stop_flag(Arc::clone(&stop_flag));

    let engine = Arc::new(Mutex::new(engine));

    println!("\n  Wukong Xiangqi - Rust UCI mode - v{}\n\n", VERSION);

    let stdin = io::stdin();
    let mut search: Option<JoinHandle<()>> = None;

    for line in stdin.lock().lines() {
        let line = match line {
            Ok(line) => line,
            Err(_) => break,
        };
        let command = line.trim();
        if command.is_empty() {
            continue;
        }

        if command == "uci" {
            println!("id name Wukong (Rust) {}", VERSION);
            println!("id author Code Monkey King");
            println!("option name Hash type spin default 16 min 4 max 128");
            println!("option name OwnBook type check default true");
            println!("option name BookFile type string default book.txt");
            println!("uciok");
        } else if command == "isready" {
            println!("readyok");
        } else if command == "quit" {
            stop_flag.store(true, Ordering::SeqCst);
            join_search(&mut search, &stop_flag);
            break;
        } else if command == "ucinewgame" {
            join_search(&mut search, &stop_flag);
            engine.lock().unwrap().set_board(START_FEN);
        } else if command == "stop" {
            stop_flag.store(true, Ordering::SeqCst);
            join_search(&mut search, &stop_flag);
        } else if let Some(rest) = command.strip_prefix("setoption") {
            join_search(&mut search, &stop_flag);
            handle_setoption(&mut engine.lock().unwrap(), rest.trim());
        } else if let Some(rest) = command.strip_prefix("position") {
            join_search(&mut search, &stop_flag);
            handle_position(&mut engine.lock().unwrap(), rest.trim());
        } else if let Some(rest) = command.strip_prefix("go") {
            join_search(&mut search, &stop_flag);

            let time_control = {
                let guard = engine.lock().unwrap();
                parse_go(rest.trim(), guard.side())
            };
            let depth = if time_control.depth > 0 {
                time_control.depth
            } else {
                64
            };

            stop_flag.store(false, Ordering::SeqCst);

            let shared = Arc::clone(&engine);
            search = Some(thread::spawn(move || {
                let mut engine = shared.lock().unwrap();
                engine.set_time_control(time_control);
                engine.search(depth);
            }));
        } else if let Some(rest) = command.strip_prefix("perft") {
            join_search(&mut search, &stop_flag);
            let depth = rest.trim().parse::<i32>().unwrap_or(1);
            engine.lock().unwrap().perft(depth);
        }
    }

    stop_flag.store(true, Ordering::SeqCst);
    join_search(&mut search, &stop_flag);
}

/// Stops a running search (if any) and waits for it to finish.
fn join_search(handle: &mut Option<JoinHandle<()>>, stop_flag: &AtomicBool) {
    if let Some(handle) = handle.take() {
        stop_flag.store(true, Ordering::SeqCst);
        let _ = handle.join();
        stop_flag.store(false, Ordering::SeqCst);
    }
}

fn handle_setoption(engine: &mut Engine, rest: &str) {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    let Some(value_index) = tokens.iter().position(|token| *token == "value") else {
        return;
    };
    let name = tokens
        .iter()
        .skip_while(|token| **token != "name")
        .skip(1)
        .take_while(|token| **token != "value")
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    let value = tokens[value_index + 1..].join(" ");

    if name.eq_ignore_ascii_case("hash") {
        if let Ok(mb) = value.trim().parse::<u32>() {
            engine.set_hash_size(mb);
        }
    } else if name.eq_ignore_ascii_case("ownbook") {
        engine.set_own_book(value.trim().eq_ignore_ascii_case("true"));
    } else if name.eq_ignore_ascii_case("bookfile") && !value.trim().is_empty() {
        engine.set_book_file(value.trim());
    }
}

/// Loads `opening_book.txt` or `book.txt` from the working directory when
/// present, so a packaged engine finds its book without any configuration.
fn load_default_book(engine: &mut Engine) {
    for candidate in ["opening_book.txt", "book.txt"] {
        if std::path::Path::new(candidate).is_file() && engine.set_book_file(candidate) {
            return;
        }
    }
}

fn handle_position(engine: &mut Engine, rest: &str) {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.is_empty() {
        return;
    }

    let moves_index = tokens.iter().position(|token| *token == "moves");
    let (position, moves) = match moves_index {
        Some(index) => (tokens[..index].join(" "), tokens[index + 1..].join(" ")),
        None => (tokens.join(" "), String::new()),
    };

    let fen = position.strip_prefix("fen ").unwrap_or(position.as_str());
    if position.starts_with("fen ") || position.contains('/') {
        engine.set_board(fen);
    } else {
        engine.set_board(START_FEN);
    }

    if !moves.is_empty() {
        engine.load_moves(&moves);
    }

    if engine.verbose() {
        engine.print_board();
    }
}

fn parse_go(rest: &str, side: u8) -> TimeControl {
    let mut time_control = TimeControl::default();
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    let is_red = side == RED;

    let mut index = 0;
    while index < tokens.len() {
        match tokens[index] {
            "wtime" => {
                if is_red {
                    time_control.time = parse_number(tokens.get(index + 1)).unwrap_or(-1);
                }
                index += 2;
            }
            "btime" => {
                if !is_red {
                    time_control.time = parse_number(tokens.get(index + 1)).unwrap_or(-1);
                }
                index += 2;
            }
            "winc" => {
                if is_red {
                    time_control.inc = parse_number(tokens.get(index + 1)).unwrap_or(0);
                }
                index += 2;
            }
            "binc" => {
                if !is_red {
                    time_control.inc = parse_number(tokens.get(index + 1)).unwrap_or(0);
                }
                index += 2;
            }
            "movestogo" => {
                if let Some(value) = parse_number(tokens.get(index + 1)) {
                    time_control.movestogo = value;
                }
                index += 2;
            }
            "movetime" => {
                time_control.movetime = parse_number(tokens.get(index + 1)).unwrap_or(-1);
                index += 2;
            }
            "depth" => {
                time_control.depth = parse_number(tokens.get(index + 1)).unwrap_or(-1) as i32;
                index += 2;
            }
            "infinite" => {
                time_control.infinite = true;
                index += 1;
            }
            "ponder" => index += 1,
            "nodes" | "mate" => index += 2,
            _ => index += 1,
        }
    }

    time_control
}

fn parse_number(token: Option<&&str>) -> Option<i64> {
    token.and_then(|value| value.parse::<i64>().ok())
}
