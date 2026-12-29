# `optikos-fuzz`

Standalone [`cargo-fuzz`](https://github.com/rust-fuzz/cargo-fuzz) harness crate for testing `optikos-core` and `optikos-ffi` against unexpected, malformed, or adversarial inputs.

---

## What is Fuzzing (and Why Is This Crate Here)?

Normal unit tests only check inputs *you* remembered to write down (e.g., `"button[name='OK']"`). **Fuzzing** feeds millions of randomly mutated byte sequences (`&[u8]`) into your functions automatically, using coverage feedback from **libFuzzer** to explore branches you never thought of.

If a target **panics**, **aborts**, **hits an out-of-bounds read**, **hangs**, or **runs out of memory**, libFuzzer stops and saves the exact input bytes that caused the crash so you can replay and fix the bug.

---

## Why Is `optikos-fuzz` Isolated from the Root Workspace?

If you look at `fuzz/Cargo.toml`, you will see:

```toml
[workspace]
members = ["."]
```

And a separate `fuzz/Cargo.lock` inside `fuzz/`. This is intentional:

1. **Nightly requirement:** `cargo-fuzz` and libFuzzer require a Rust **nightly** compiler and sanitizer instrumentation flags. Normal builds of `optikos` should stay on stable Rust.
2. **Preventing workspace interference:** Giving `fuzz/` its own `[workspace]` tells Cargo to treat it as a completely separate project so running `cargo test` or `cargo build` at the repo root ignores it.
3. **Not published:** `publish = false` and `version = "0.0.0"` mark it as internal test tooling only.

---

## Prerequisites

Install these once on your machine:

```bash
# 1. Install the Rust nightly toolchain
rustup toolchain install nightly

# 2. Install the cargo-fuzz subcommand
cargo install cargo-fuzz
```

> **Note:** On Windows, libFuzzer / AddressSanitizer support in `cargo-fuzz` can be limited depending on the toolchain target. If you hit linker or sanitizer issues on Windows, run the fuzz targets inside **WSL2 (Ubuntu)** or a Linux environment.

---

## Fuzz Targets

Every target lives in `fuzz/fuzz_targets/` and uses `#![no_main]` plus `fuzz_target!(|data: &[u8]| { ... })`—`libfuzzer-sys` supplies its own `main()` function that generates `data` in a tight loop.

| Target | Source File | Crate Tested | Primary Goal |
| --- | --- | --- | --- |
| `selector_parse` | `fuzz_targets/selector_parse.rs` | `optikos-core` | Catch panics, hangs, or runaway allocations in selector parsing. |
| `ffi_slice_bounds` | `fuzz_targets/ffi_slice_bounds.rs` | `optikos-core` | Catch out-of-bounds reads, bad frame lengths, CRC bugs, and MessagePack panics. |
| `tree_prune_hash` | `fuzz_targets/tree_prune_hash.rs` | `optikos-core` | Catch panics, infinite recursion/loops, or bad state during tree pruning and hashing. |

### 1. `selector_parse` (`fuzz_targets/selector_parse.rs`)

- **How it works:** Calls `std::str::from_utf8(data)`. Invalid UTF-8 byte sequences are skipped; valid UTF-8 strings are passed directly to `optikos_core::query::SelectorQuery::parse(input)`.
- **What it protects against:** Unexpected tokens, unclosed quotes/brackets, deep nesting, empty strings, and unusual Unicode characters.
- **When to expand:** If `SelectorQuery` gains new syntax, operators, or evaluation/matching helpers, consider feeding the parsed query into the matcher as well.

### 2. `ffi_slice_bounds` (`fuzz_targets/ffi_slice_bounds.rs`)

- **How it works (3 stages):**
  1. **Raw outer-frame fuzzing:** Feeds raw, unvalidated `data` straight into `decode_binary_frame::<UiSnapshot>(data)` to verify magic-byte checks, header length checks, schema version rejection, and CRC32 mismatch handling.
  2. **Valid-header inner-payload fuzzing:** Wraps arbitrary `data` in a valid `OPTK` header (`BINARY_FRAME_MAGIC`, `BINARY_FRAME_SCHEMA_VERSION`, `len`, and `crc32fast::hash(data)`). Without this step, the fuzzer would spend almost all its time failing the CRC32 check and rarely reach the inner MessagePack decoder.
  3. **Empty-snapshot baseline:** When `data.is_empty()`, constructs a minimal `UiSnapshot` and runs `encode_binary_frame` plus `encode_snapshot` for `OutputFormat::CompactDsl` and `OutputFormat::Json` to confirm baseline encoding never panics.
- **Important note on naming:** Despite the filename `ffi_slice_bounds.rs`, this target currently tests `optikos_core::codec`'s slice-based binary framing rather than raw `optikos-ffi` C ABI pointers (`OptikosSlice`). When you add direct C ABI pointer/length fuzzing later, either expand this file or create a dedicated target.

### 3. `tree_prune_hash` (`fuzz_targets/tree_prune_hash.rs`)

- **How it works:** Converts raw bytes into a bounded adversarial UI tree of up to **64 nodes** using a small bitmask scheme:
  - **Lower bits (`b % roles.len()`):** Picks a `Role` from a representative list (`Window`, `Group`, `Button`, `TextField`, `Label`, `List`, `ListItem`).
  - **Bit 7 (`b & 0x80 != 0`):** Gives the node a synthetic name (`n{i}_{b}`); otherwise leaves `name` as `None`.
  - **Bit 6 (`b & 0x40 != 0`):** Moves `current` down into the newly pushed child, creating deeper chains instead of flat sibling lists.
- **What it runs:** Passes the generated tree to `prune_and_number_roots` (with default `SnapshotOptions`), then runs `assign_tree_hashes` with a `HashSet` tracking used hashes.
- **Why capped at 64 nodes:** Keeps each fuzz iteration fast while still exercising deep chains, wide sibling lists, and mixed named/unnamed nodes.

---

## Running the Targets

Run these commands from inside the `fuzz/` directory:

```bash
# Run continuously until you press Ctrl+C (or a crash is found)
cargo +nightly fuzz run selector_parse
cargo +nightly fuzz run ffi_slice_bounds
cargo +nightly fuzz run tree_prune_hash
```

### Useful Options

```bash
# Stop automatically after 60 seconds (great for quick checks)
cargo +nightly fuzz run selector_parse -- -max_total_time=60

# Run a fixed number of iterations
cargo +nightly fuzz run tree_prune_hash -- -runs=10000

# Replay a single crash artifact saved by libFuzzer
cargo +nightly fuzz run ffi_slice_bounds fuzz/artifacts/ffi_slice_bounds/<crash-file>
```

---

## Where Generated Files Go

When you run `cargo-fuzz`, libFuzzer creates these directories inside `fuzz/`:

- `fuzz/corpus/<target>/` — Saved inputs that discovered new code paths (the fuzzer reuses these on future runs to start smarter).
- `fuzz/artifacts/<target>/` — Saved inputs that triggered a crash, panic, or timeout.
- `fuzz/target/` — Compiled fuzz binaries and build cache.

Usually `fuzz/target/` and temporary artifacts should stay out of git (check your `.gitignore`).

---

## How to Add a New Fuzz Target

When a new parser, decoder, or unsafe FFI boundary is added to `optikos-core` or `optikos-ffi`:

1. Create a new file in `fuzz/fuzz_targets/<target_name>.rs` with `#![no_main]` and a `fuzz_target!(|data: &[u8]| { ... });` block.
2. Add a matching `[[bin]]` entry to `fuzz/Cargo.toml`:
   ```toml
   [[bin]]
   name = "<target_name>"
   path = "fuzz_targets/<target_name>.rs"
   test = false
   doc = false
   bench = false
   ```
3. Run it with:
   ```bash
   cargo +nightly fuzz run <target_name>
   ```
4. Add a row and short explanation to the **Fuzz Targets** section above.