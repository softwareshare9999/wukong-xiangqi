//! C ABI for embedding the engine (Android/NDK, C, other native hosts).
//!
//! Build with `cargo build --release` to get `libwukong.dylib` /
//! `libwukong.so` / `wukong.dll`, then link it from JNI, Swift, C, ...
//! All functions take an opaque `*mut Engine` handle created by
//! [`wukong_new`] and released with [`wukong_free`].

use std::ffi::{c_char, CStr};

use crate::Engine;

/// Creates a new engine positioned on the starting position.
#[no_mangle]
pub extern "C" fn wukong_new() -> *mut Engine {
    Box::into_raw(Box::new(Engine::new()))
}

/// Releases an engine handle.
///
/// # Safety
/// `engine` must come from [`wukong_new`] and must not be used afterwards.
#[no_mangle]
pub unsafe extern "C" fn wukong_free(engine: *mut Engine) {
    if !engine.is_null() {
        drop(Box::from_raw(engine));
    }
}

/// Loads a FEN position. Returns `1` on success, `0` on invalid input.
///
/// # Safety
/// `engine` must be a valid handle, `fen` a NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn wukong_set_fen(engine: *mut Engine, fen: *const c_char) -> i32 {
    if engine.is_null() || fen.is_null() {
        return 0;
    }
    let Ok(text) = CStr::from_ptr(fen).to_str() else {
        return 0;
    };
    (*engine).set_board(text);
    1
}

/// Searches the current position and returns the best move (encoded).
///
/// # Safety
/// `engine` must be a valid handle.
#[no_mangle]
pub unsafe extern "C" fn wukong_best_move(engine: *mut Engine, depth: i32) -> u32 {
    if engine.is_null() {
        return 0;
    }
    (*engine).search(depth)
}

/// Plays a move. Returns `1` when the move was legal, `0` otherwise.
///
/// # Safety
/// `engine` must be a valid handle.
#[no_mangle]
pub unsafe extern "C" fn wukong_make_move(engine: *mut Engine, mv: u32) -> i32 {
    if engine.is_null() {
        return 0;
    }
    if (*engine).make_move(mv) {
        1
    } else {
        0
    }
}

/// Counts leaf nodes (perft) of the current position.
///
/// # Safety
/// `engine` must be a valid handle.
#[no_mangle]
pub unsafe extern "C" fn wukong_perft(engine: *mut Engine, depth: i32) -> u64 {
    if engine.is_null() {
        return 0;
    }
    (*engine).perft_nodes(depth)
}

/// Writes a move in coordinate notation into `buffer` (NUL terminated).
/// Returns the number of bytes written, excluding the terminator.
///
/// # Safety
/// `buffer` must be valid for `len` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn wukong_move_to_string(mv: u32, buffer: *mut c_char, len: usize) -> usize {
    if buffer.is_null() || len == 0 {
        return 0;
    }
    let text = crate::move_to_string(mv);
    let bytes = text.as_bytes();
    let count = bytes.len().min(len - 1);
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer as *mut u8, count);
    *buffer.add(count) = 0;
    count
}
