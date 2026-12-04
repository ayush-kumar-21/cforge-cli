# cforge: a self-contained build tool for C and C++

## Intent
cforge becomes a single Rust program that manages a whole C/C++ project by itself,
the way uv does for Python: one manifest, one lock file, one tool. It no longer
wraps CMake, Make, Ninja, CTest, CPack, Homebrew, apt or vcpkg. Written for
beginners (the author is a student) as much as professionals: few commands, no
setup, clear errors.

## Goals
- Build C and C++ projects by driving the system compiler directly.
- `cforge.toml` (manifest) and `cforge.lock` (exact resolved versions), both managed
  by commands, never hand-edited unless the user wants to.
- Libraries fetched, verified and built by cforge itself.
- Tests, formatting, packaging done by cforge.
- Keep what PR #7 gave: new names, `build/<mode>/`, compiler choice (GCC default,
  Clang on macOS, `toolchain use` pin, `CC`/`CXX`), warnings on by default.

## Non-goals / anti-goals
- Other languages now. Objective-C, Objective-C++ and the Rust starter are removed
  until added back later. The code is organised so a language is one module.
- Writing a compiler. GCC or Clang from the system is required (cforge still
  installs one if missing, as today).
- A hosted library registry (later; the manifest format does not block it).
- Building libraries that need configure-time generated headers (OpenSSL,
  autotools or CMake libraries) from source. Those use the system copy.
- Failure: a beginner needs to know what a lock file or a toolchain is to build.

## Approaches
1. **Direct compiler driving, own scheduler. Chosen.** cforge scans sources, runs
   the compiler with `-MMD -MF` to learn each file's headers, rebuilds only what
   changed, compiles in parallel, links.
2. Generate Ninja files. Less code, but still an outside build tool; rejected.
Libraries: **A. git/tarball sources + hash, own builder. Chosen.** B. central
registry: deferred. System libraries are found by cforge (pkg-config `.pc` files
and standard folders) without calling a package manager.

## 1. Manifest: `cforge.toml`
```toml
[project]
name = "hello"
version = "0.1.0"
language = "cpp"          # c | cpp
standard = "c++17"
kind = "bin"              # bin | lib | header-only

[dependencies]
fmt   = { git = "https://github.com/fmtlib/fmt", tag = "10.2.1" }
zlib  = { url = "https://zlib.net/zlib-1.3.1.tar.gz", sha256 = "..." }
sqlite3 = { system = true }

[dependencies.zlib.build]           # only for libraries without their own cforge.toml
sources = ["*.c"]
include = ["."]

[dev-dependencies]                   # tests only
[profile.release]
opt-level = 2
```
**Language standard (approved addition):** `standard` sets it per project
(`c89`, `c99`, `c11`, `c17`, `c23`; `c++11`, `c++14`, `c++17`, `c++20`, `c++23`).
`new`/`init` take `--std <value>`; `cforge std <value>` changes it later;
`build --std <value>` overrides it for one run. cforge checks the chosen compiler
supports it (existing `std` probe) and says which are available if not. Default
when unset: `c17` for C, `c++17` for C++. Dependencies are built with their own
declared standard, not the project's.

Paths default by convention (`src/<name>/`, `include/<name>/`, `tests/`). The
manifest replaces `langs.txt`, `libs.txt`, `toolchain.txt`, `.cforge.toml`,
`deps.lock`, `.cforge_config.cmake`. The compiler pin lives in `[toolchain]`.

## 2. Lock file: `cforge.lock`
Written by cforge. For each dependency: resolved commit or tarball hash, source
URL, and the hash of the fetched contents. `build` uses it and refuses to run if
a hash mismatches. Commit it to version control.

## 3. Commands (uv-style)
`init` (current folder) and `new <name>` create a project; `add <lib>` and
`remove <lib>` edit the manifest and lock; `lock` re-resolves; `sync` fetches and
builds dependencies to match the lock; `update [lib]` bumps versions; `build`,
`run`, `test`, `clean`, `fmt`, `lint`, `package`, `doctor`, `toolchain`, `std`,
`tree` (dependency list) keep their meaning. `build` and `run` do `lock` and
`sync` automatically if needed. Old template names and flags keep working.
`cforge migrate` converts an old project (text files and `.cforge.toml`) to
`cforge.toml`. Projects with a hand-written `CMakeLists.txt` are not supported;
`migrate` says so plainly and changes nothing.

## 4. Git
`init` and `new` never create a git repository by default. `--git` creates one
(`git init`, plus a `.gitignore` with `build/`). If `git` is not installed,
`--git` fails with a clear message and the project is still created.

## 5. Build engine
- Plan: one compile step per source file, one link step per target (bin, static
  library; shared library optional later).
- Incremental: a step reruns if its source, any header from its depfile, its
  command line (flags, compiler path and version), or its inputs changed. Hashes
  with the existing SHA-256 code, stored in `build/<mode>/.cforge-state`.
- Parallel: a thread pool sized by `--jobs` or CPU count; output of failures
  printed once, in order; the first error stops new work.
- Compiler: existing selection order. Flags: `-Wall -Wextra -Wpedantic` (`/W4`
  for MSVC), debug `-O0 -g`, release `-O2 -DNDEBUG`. Output stays in
  `build/<mode>/`.
- Tests: each folder under `tests/` is one program; `cforge test` builds and runs
  them all and reports pass/fail by exit code.
- Dependencies are built into the shared cache (`~/.cache/cforge`) keyed by
  version, compiler and flags, so a second project reuses them.
- Package: `.tar.gz` (Unix) or `.zip` (Windows) of the binaries plus license and
  readme, using Rust archive code (small crates: `flate2`, `tar`, `zip`; and
  `ureq` for downloads, vendored TLS via `rustls`). These are Rust libraries
  linked into cforge, not outside tools.

## 6. Safety
Downloads need a hash for tarballs and a pinned tag or commit for git; the lock
checks them. Extraction rejects paths that escape the target folder. Existing
guards (`clean --all`, compiler pin) stay.

## Constraints
Rust 2021, MSRV 1.85. New crates only the ones named above. macOS verified
locally; Linux and Windows via CI.

## Order of work (each gets its own plan)
1. Manifest, lock format, `init`/`new`/`migrate`, `--git`, build engine for
   projects with no dependencies, tests.
2. Libraries: fetch, verify, build, cache, `add`/`remove`/`lock`/`sync`/`update`,
   system libraries.
3. Packaging, format/lint, doctor, docs, removal of CMake code.

## Left to the builder
Module layout, exact TOML field spellings beyond the sketch, error wording, depfile
parsing details, the scheduler's internals.
