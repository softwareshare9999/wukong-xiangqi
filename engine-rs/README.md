# Wukong Xiangqi — Rust engine

Native port of the JavaScript engine in [`../src/engine/wukong.js`](../src/engine/wukong.js).
It keeps the original board representation, move encoding, evaluation and search
algorithm, so it plays exactly the same moves: at fixed depth it produces
identical scores, node counts and principal variations (see [Validation](#validation)).

Two artifacts are built from this crate:

| Artifact | Purpose |
| --- | --- |
| `wukong-engine` | UCI command line engine (`wukong-engine.exe` on Windows) |
| `wukong_xiangqi` | library crate, `rlib` + `cdylib` for embedding (Android/NDK, C, Swift, ...) |

## Prebuilt binaries (CI)

The GitHub Actions workflow [`.github/workflows/build-engine.yml`](../.github/workflows/build-engine.yml)
builds every target on each push to `main`, packs them into a single archive in
its last step, and keeps it as a downloadable artifact named
`wukong-xiangqi-engine-<version>.zip` (run page → *Artifacts*).

Targets produced by the workflow:

| Folder in the archive | Contents |
| --- | --- |
| `windows-x64/`, `windows-x86/` | `wukong-engine.exe`, `wukong_xiangqi.dll`, `book.txt` |
| `linux-x64/`, `linux-arm64/` | `wukong-engine`, `libwukong_xiangqi.so`, `book.txt` |
| `linux-x64-static/` | `wukong-engine` (statically linked, runs on any x64 Linux), `book.txt` |
| `macos-arm64/`, `macos-x64/` | `wukong-engine`, `libwukong_xiangqi.dylib`, `book.txt` |
| `macos-universal/` | fat Mach-O binary + dylib (arm64 + x86_64), `book.txt` |
| `android/arm64-v8a`, `armeabi-v7a`, `x86_64`, `x86` | `libwukong_xiangqi.so` |
| `SHA256SUMS.txt` | checksums of every packaged file |

Pushing a tag matching `v*` also attaches the same zip to a GitHub release.

## Requirements

* Rust 1.70 or newer (stable toolchain, `rustup` recommended).

## Build and run natively

```powershell
cd engine-rs
cargo build --release
```

Outputs (depending on the host):

| Host | Engine binary | Shared library |
| --- | --- | --- |
| Windows | `target\release\wukong-engine.exe` | `target\release\wukong_xiangqi.dll` |
| Linux | `target/release/wukong-engine` | `target/release/libwukong_xiangqi.so` |
| macOS | `target/release/wukong-engine` | `target/release/libwukong_xiangqi.dylib` |

`cargo test --release` runs the perft suite (depth 4 from the start position,
~3.3M nodes) in well under a second.

## Using it as an engine

The binary speaks UCI, so it can be registered in any UCI GUI (Arena, CuteChess)
or in Winboard/XBoard through the `uci2wb` adapter, exactly like the JavaScript
engine. A manual session looks like this:

```text
uci
isready
position startpos moves h2e2
go depth 8
quit
```

Supported commands:

* `uci`, `isready`, `ucinewgame`, `quit`
* `setoption name Hash value <4..128>` (transposition table size in MiB)
* `setoption name OwnBook value <true|false>` and `setoption name BookFile value <path>`
* `position [startpos | fen <fen>] [moves <move> ...]`
* `go [depth <n>] [movetime <ms>] [wtime <ms> btime <ms> winc <ms> binc <ms> movestogo <n>] [infinite]`
* `stop` — aborts `go infinite` and returns the best move found so far
* `perft <depth>` — non-UCI debug command

## Opening book

Books are **not** compiled into the binary; the engine reads a data file. That
is the same situation as the JavaScript engine, which has no book code at all,
but the Rust engine adds probing:

| UCI option | Meaning |
| --- | --- |
| `OwnBook` | `true` (default) probes the book at the root; `false` always searches |
| `BookFile` | path to the book, default `book.txt` |

On start-up `opening_book.txt` and then `book.txt` are looked up in the working
directory (next to the binary when launched from its folder), so the book
shipped in the release archive is picked up automatically:

```text
info string loaded book book.txt (15 lines)
info string book move h2e2
bestmove h2e2
```

The book format is one position line per game — exactly the file produced by
[`../opening_book_generator/generate_opening_book.js`](../opening_book_generator/generate_opening_book.js):

```text
'h2e2 h9g7 h0g2 i9h9 c3c4 ...',
'h2e2 b9c7 h0g2 h7f7 g3g4 ...',
```

Quoting and commas are optional, plain `h2e2 h9g7 ...` lines work, and `#`/`//`
comments are ignored. Probing returns the most frequent continuation of the
current move history and stops after 16 plies, so the engine never replays a
whole recorded game. A book move is validated against the move generator, so a
stale or corrupted entry falls back to normal search.

To use a book built from your own games, regenerate the file with the JavaScript
generator and pass it explicitly:

```text
setoption name BookFile value C:\books\my_opening_book.txt
```

There is no universal Xiangqi book format (neither ElephantEye `.dat` nor
commercial GUI books can be read directly), so books have to be in the line
format above.

## Cross-compiling

The crate has no C dependencies, so only a standard Rust target and a linker
are required.

| Target | Triple | Notes |
| --- | --- | --- |
| Windows x64 | `x86_64-pc-windows-msvc` | `rustup target add x86_64-pc-windows-msvc` |
| Windows x86 | `i686-pc-windows-msvc` | `rustup target add i686-pc-windows-msvc` |
| Windows from Linux/macOS | `x86_64-pc-windows-gnu` | needs `mingw-w64` |
| Linux x64 | `x86_64-unknown-linux-gnu` | native on Linux |
| Linux x64 (static) | `x86_64-unknown-linux-musl` | portable single binary |
| Linux ARM64 | `aarch64-unknown-linux-gnu` | needs an aarch64 cross toolchain |
| macOS Intel / Apple Silicon | `x86_64-apple-darwin`, `aarch64-apple-darwin` | must be built on macOS (SDK licence) |
| Android arm64 | `aarch64-linux-android` | NDK, see below |
| Android armv7 | `armv7-linux-androideabi` | NDK |
| Android x64 | `x86_64-linux-android` | NDK |
| Android x86 | `i686-linux-android` | NDK |

Example for a static Linux binary:

```bash
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl --bin wukong-engine
```

`*-musl` targets can only produce the static binary (`cdylib` is unsupported
there). When cross-linking musl from Windows or macOS, point Cargo at the
toolchain's bundled linker:

```powershell
$env:CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER = 'rust-lld'
```

## Android

Android builds the library (`cdylib`), not a console binary. Install the target
and point the script at your NDK:

```powershell
rustup target add aarch64-linux-android
.\scripts\build-android.ps1 -NdkPath "C:\Android\Sdk\ndk\26.1.10909125"
```

The script sets the NDK clang as linker/`CC`/`AR` and produces
`target\aarch64-linux-android\release\libwukong_xiangqi.so`. Add
`-Target armv7-linux-androideabi`, `-Target x86_64-linux-android` or
`-Target i686-linux-android` for other ABIs.

The exported symbols use a plain C ABI (`src/ffi.rs`), so you can call them from
a JNI wrapper, JNA, a `cxx` bridge or a small `jni` crate:

```c
Engine *engine = wukong_new();
wukong_set_fen(engine, "rnbakabnr/9/1c5c1/p1p1p1p1p/9/9/P1P1P1P1P/1C5C1/9/RNBAKABNR w - - 0 1");
uint32_t best = wukong_best_move(engine, 8);   /* encoded move */
char text[8];
wukong_move_to_string(best, text, sizeof text); /* "h2e2" */
wukong_make_move(engine, best);
wukong_free(engine);
```

Search output is silent by default in the library API; the UCI front end turns
printing on.

## Library usage from Rust

```rust
use wukong_xiangqi::{move_to_string, Engine, START_FEN};

let mut engine = Engine::new();
engine.set_board(START_FEN);
let best = engine.search(8);
println!("best move: {}", move_to_string(best));
```

## Validation

Perft numbers are taken from [`../res/xiangqi_perft.txt`](../res/xiangqi_perft.txt):

| Position | Depth 1 | Depth 2 | Depth 3 | Depth 4 |
| --- | --- | --- | --- | --- |
| start position | 44 | 1,920 | 79,666 | 3,290,240 |
| `r1ba1a3/4kn3/2n1b4/pNp1p1p1p/4c4/6P2/P1P2R2P/1CcC5/9/2BAKAB2 w - - 0 1` | 38 | 1,128 | 43,929 | 1,339,047 |

Search equivalence was checked against the JavaScript engine for the same
positions and depths: every `info` line (score, node count and PV) and the final
`bestmove` are identical, while the Rust build runs roughly three times faster
than Node.js.

Builds verified from this repository: `wukong-engine.exe` (Windows x64, run and
compared against the JS engine) and a static `wukong-engine` ELF binary
(`x86_64-unknown-linux-musl`). The macOS and Android targets use the same
sources and only require their respective SDK/NDK linkers.

## Layout

```text
engine-rs/
├── Cargo.toml
├── src/
│   ├── lib.rs        engine: board, move generation, evaluation, search, perft
│   ├── uci.rs        UCI protocol loop
│   ├── ffi.rs        C ABI for embedding
│   └── main.rs       binary entry point
├── tests/
│   └── perft.rs      perft and API regression tests
└── scripts/
    └── build-android.ps1
```

## Intentional differences from the JavaScript engine

* `id name` reports `Wukong (Rust) 1.1`.
* Opening book support (`OwnBook`/`BookFile`) is new; with no book file loaded
  the search is unchanged.
* The debug `time: ... / depth: ...` line printed by `go` is not emitted, and
  the board dump after `position` is the only remaining non-UCI output (it
  matches the JavaScript engine and is tolerated by GUIs).
* `go infinite` works: the search keeps deepening until `stop` is received.
