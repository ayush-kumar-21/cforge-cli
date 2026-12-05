# Contributing to cforge

Thanks for taking a look. This is a small project — issues and pull requests
are both welcome.

## Getting set up

```sh
git clone https://github.com/ayush-kumar-21/cforge-cli
cd cforge-cli
cargo build
```

You need Rust **1.89 or newer** (the `rust-version` floor in `Cargo.toml`,
set by the `zip` crate, whose older releases have security advisories). A C/C++ compiler is needed to run the
integration tests, since those build real projects.

## Before you open a pull request

Run what CI runs. All seven must pass:

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo test --locked --test scaffold_and_build -- --ignored --test-threads=1
cargo test --locked --test libraries -- --ignored --test-threads=1
cargo test --locked --test packaging -- --ignored --test-threads=1
shellcheck -s sh --severity=warning install.sh && shellcheck --severity=warning uninstall.sh
```

The fourth command is the slow one (~10s): it scaffolds and builds a real
project for every language × template combination through the compiled
binary. It is `#[ignore]`d by default so `cargo test` stays fast, which means
it is also the one most easily forgotten. Run it if you touched anything
under `src/templates/` or `src/engine/`.

The libraries suite uses no network: `src/deps/testserver.rs` is a tiny HTTP
server on 127.0.0.1 (`Reply::Body`, `Redirect`, `Silent`, `Endless`, `Truncated`,
`Status`) that unit tests use through `cfg(test)` and `tests/libraries.rs`
includes by path. Tests point `CFORGE_CACHE` at a temp folder and set
`CFORGE_ALLOW_LOOPBACK_HTTP=1`; GitHub sources are tested by pointing
`Cache::github_base` at the server.

CI additionally runs `cargo audit` and a `cargo check` pinned to the MSRV.

## Code style

`rustfmt.toml` settles formatting — `max_width = 120` and
`use_small_heuristics = "Max"`, matching how the code was already written.
Run `cargo fmt` and don't argue with it.

Beyond that, the codebase has one strong convention: **comments explain why,
not what.** Most non-obvious code here carries a note about the bug or
platform quirk that shaped it. If you work out why something has to be a
certain way, write it down — that context is the expensive part.

## Project layout

| Path | Contents |
|---|---|
| `src/main.rs` | Argument parsing, command dispatch, help text |
| `src/manifest.rs` | `cforge.toml`: reading, writing, validating (folders, name, standards) |
| `src/lockfile.rs` | `cforge.lock` |
| `src/engine/` | The build engine: `plan.rs` (compile/archive/link steps), `state.rs` (what is up to date), `exec.rs` (parallel runner), `depfile.rs` (the compiler's header lists) |
| `src/build.rs` | `build`, `run`, `test`, `clean` on top of the engine |
| `src/project.rs` | `new`, `init`, `info`, `generate`, `std`, `--git` |
| `src/migrate.rs` | `cforge migrate` from older projects |
| `src/toolchain.rs` | Compiler pins and installs |
| `src/platform.rs` | OS detection, compiler choice, process helpers |
| `src/templates/` | `c.rs` and `cpp.rs`, each implementing the same five templates |
| `src/selfmgmt.rs` | `self-update` / `self-uninstall`, checksum verification |
| `src/depcmd.rs` | `add`, `remove`, `lock`, `sync`, `update`, `tree` |
| `src/deps/` | Libraries: `fetch.rs` (guarded download), `archive.rs` (safe extraction), `build.rs` (build and cache), `system.rs` (system libraries), `mod.rs` (cache and lock) |
| `src/package.rs`, `src/install.rs` | `package`; `install`, receipts, `uninstall`, install from source |
| `src/doctor.rs` | `doctor` checks (`checks()` is unit tested with an injectable `Env`) |
| `src/sha256.rs` | SHA-256 for release verification and build state (NIST vectors in-file) |
| `tests/` | Integration tests that scaffold and build real projects |

Anything read from a project's `cforge.toml` is untrusted: a checkout can ship
one. Folders and names are validated in `manifest::load`, compiler pins go
through `toolchain::is_safe_pin`, and cforge only deletes inside the build
folder it made.

## Adding a template

Templates live in `src/templates/c.rs` and `src/templates/cpp.rs`, and all five
categories (`console-app`, `library`, `header-only-library`, `tested-app`,
`network-service`) exist for each. A template should be idiomatic for its
language, not a translation of the other one, and must build without warnings.
Add the matching case to `tests/scaffold_and_build.rs` — a template that is not
built by a test is a template that will quietly stop compiling.

## Reporting bugs

Include your OS, the output of `cforge --version --verbose`, and the output of
`cforge doctor`. If a build failed, run the command again with `-vv` so the
underlying compiler invocation is in the report.

**Security issues do not go in the issue tracker** — see
[SECURITY.md](SECURITY.md) for private reporting.

## Licensing

Contributions are dual-licensed under MIT OR Apache-2.0, matching the project.
By submitting a pull request you agree your work ships under those terms.
