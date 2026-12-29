# Working on neotop

A terminal system monitor in Rust (edition 2024, ratatui and sysinfo). It runs on Linux, macOS and Windows. `README.md` explains what it does and what has been tested.

## Check a change

```sh
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked --release
```

CI runs these on all three systems, so code for one system goes behind `cfg`.

- `neotop json` prints one reading and exits. Use it to check what is collected on a real machine.
- Plain `neotop` is a full-screen program that waits for keys. Don't run it from a script.
- `neotop --demo` shows made-up data (`src/ui/demo.rs`). The screen tests use the same data.
- Don't run `cargo fmt`: the code is not formatted with it, so it would rewrite unrelated lines.

## Where things are

| Path | What it does |
| --- | --- |
| `src/collect/` | reads the machine and produces snapshots |
| `src/model.rs` | the snapshot types that the screen, history, exports and alerts all read |
| `src/ui/app.rs` | screen state, keys and mouse; no drawing |
| `src/ui/draw.rs`, `src/ui/blocks.rs` | drawing |
| `src/ui/tests.rs` | tests that press keys and read the drawn screen |
| `src/alerts.rs`, `src/recorder.rs` | alerts, and the background recorder |
| `src/history.rs` | history on disk |
| `src/actions.rs` | ending programs, priorities, containers and services |
| `src/scan.rs` | the scan of what fills a disk |

## Rules to keep

- Actions on programs, containers and services go through `src/actions.rs`, ask first, and are hidden by `--read-only`.
- Command lines are masked (`src/mask.rs`) before they are saved or exported, unless the user asks for raw ones.
- A mount that is read-only and has no free space, such as an AppImage or a disc image, is not a disk (`real_disk` in `src/collect/mod.rs`). It would always show as full.
- Say in the README only what has really been tested.

## Changes

- Work on a branch (`fix/…`, `feat/…`) and open a pull request to `main`. Titles are one plain sentence that says what changes.
- Words on screen, in comments and in commits are plain and short.
- A tag such as `v0.3.0` publishes a release and must match the version in `Cargo.toml`. Only tag when the owner asks.
