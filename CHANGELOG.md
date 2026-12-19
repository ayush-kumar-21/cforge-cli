# Changelog

## Unreleased

(nothing yet)

## 0.2.4 — 2026-12-19

### Library index
- Tags that separate numbers with underscores (`curl-8_24_0`) are read as versions, so the lockfile matches them.
- A changed `patch` is applied to the file as the library shipped it; before, an already cached source was patched a second time or refused.

## 0.2.3 — 2026-12-19

### Library index
- Recipes can patch a release that no longer compiles: `patch = [{ file = "include/x.h", find = "old", replace = "new" }]` replaces exact text once, before building; the text must be found exactly once, and the patch is part of the library's build key.

## 0.2.2 — 2026-12-18

### Library index
- Recipes can generate headers from the templates a library ships: `generate = { "config.h.in" = "config.h" }` filled from `config = { HAVE_ZLIB = true, ... }` (and `config_windows`). Understands `#cmakedefine`, `#cmakedefine01`, autoconf `#undef NAME` and `@NAME@`. This is what TagLib's `config.h` needed.

### Project settings
- `[build]` in `cforge.toml`: `include = [...]` adds `-I` folders (relative to the project) and `defines = [...]` adds `-D` flags, for projects whose code includes from `src/` or needs a version define. Unknown keys under `[build]` are an error.

## 0.2.1 — 2026-12-12

### Library index
- Recipes can say `copy = { "scripts/pnglibconf.h.prebuilt" = "pnglibconf.h" }`: files copied inside the library's folder before it is built (headers a library ships as `*.prebuilt` or `*.in`). Both paths must stay inside the library; an existing target is left alone.

## 0.2.0 — 2026-12-08

### Vendoring
- `cforge vendor` locks and fetches every library, then copies each archive (named by its sha256) and the index recipe it was built from into `vendor/`. While `vendor/` exists, builds look there before the cache and the network, and use the vendored recipe for a locked version, so the project builds with an empty cache, no network and no index (`--frozen` included). The hashes in `cforge.lock` are still checked: a vendored file that does not match is refused. Run it again to refresh; files the lock no longer lists are removed. Commit the folder.

### Library index
- Recipes can say `defines_windows` and `public_defines_windows`: the same as `defines`/`public_defines`, only when building on Windows (for a library that needs a different switch there).

### Release trust
- Release binaries carry a signed build-provenance attestation (`gh attestation verify <file> --repo ayush-kumar-21/cforge-cli`); each release also publishes `SHA256SUMS` and a CycloneDX SBOM (`cforge-sbom.cdx.json`). Code signing is still not done.

### Archives
- A library archive that contains symbolic or hard links (zstd's test folder has one) is now extracted without them instead of being refused whole. The links are never created, so nothing can point out of the folder.

### Library index
- A `[build]` recipe (index entry or a `[dependencies.x.build]` table) can now say `requires = { fmt = "^11" }`, index libraries it is built against: they are fetched, built and linked like any dependency of a library, and share one copy with the rest of the project. And `public_defines = ["NAME"]`, like `defines` but also passed to every project that uses the library. `link = ["m"]` and `link_windows = ["ws2_32"]` name system libraries to link (everywhere / Windows only). Together `requires` and `public_defines` let spdlog use the index's fmt instead of its bundled copy, which linked twice (21 duplicate symbols) in any project that also used fmt.

### Library index
- `cforge add fmt` finds a library by name in the index (the [cforge-index](https://github.com/ayush-kumar-21/cforge-index) repository of `<name>.toml` files; `CFORGE_INDEX` points elsewhere: an https `.tar.gz` or a folder) and records `fmt = { version = "^12.2.1" }`. Version requirements: `^1.2`, `~1.2`, `>=1,<2`, `=1.2.3`, `*`; `cforge add fmt@^11`, or `fmt = "^11"` by hand. The lock pins the exact tag and hash, so builds stay the same until `cforge update` moves it within the range; a locked build needs neither the index nor the network.
- `cforge search [text]` lists index libraries (an exact name also lists its versions); `cforge outdated` also reports index libraries and whether the requirement allows the new version.
- The index carries the build recipe for libraries that have no `cforge.toml` (fmt, zlib, cJSON, ...), so they work without pasting a `[dependencies.x.build]` table. A table in your manifest still wins. New `defines = ["NAME", "NAME=value"]` in that table adds `-D` flags (zlib needs one).
- Two libraries asking the index for the same name agree when the version already chosen satisfies both; otherwise the error names both. There is no backtracking: pin the library in your own manifest to settle it.
- Moving a library to a new version no longer warns that "content changed"; only the same tag with different content does.
- The index keeps itself current: a weekly workflow in that repository adds new upstream releases to every entry and opens a pull request; its CI builds them before merge. Existing rows are never changed. On your machine the index is refreshed from its repository once a day (and by `cforge update`); offline, the cached copy is used.
- Not done: prebuilt binaries (libraries still compile on first use, then are cached).

### System packages
- `cforge package --format deb|rpm` (on Linux) writes a `.deb` or `.rpm` byte for byte, with no new dependency and no dpkg or rpmbuild: programs in `/usr/bin`, libraries in `/usr/lib`, headers in `/usr/include`, docs in `/usr/share/doc/<name>`. New optional `[project]` fields `description`, `maintainer` and `license`. Reproducible output; CI checks the files with the real `dpkg-deb` and `rpm`.
- `cforge package --format msi` (on Windows) writes a Windows Installer package the same way (compound file, database tables and an embedded cabinet, all in Rust): installs per machine under Program Files, removable with `msiexec /x`. The programs' folder goes on the machine `PATH` (and off again on uninstall); a newer package upgrades an older one and an older one is refused. CI installs, upgrades, runs and uninstalls it on a Windows runner.
- On a Mac without the Command Line Tools, the `/usr/bin/clang` stub is no longer taken for a compiler: cforge fetches the managed one instead. CI covers a machine with no compiler on `PATH`.

### Shared libraries
- `kind = "shared"` (or `cforge new --template library --lib-type shared`) builds `.so`, `.dylib` or `.dll` for the system it is built for (also with `--target`): position-independent code, a `@rpath` install name on macOS, shipped in `lib/` (DLLs in `bin/`) by `package` and `install`. A library that is shared is still linked statically when another project depends on it.

### Cross-compiling
- `cforge build --target <triple>` builds for another system with the managed zig (`x86_64-linux-gnu`, `aarch64-linux-gnu`, `x86_64-windows-gnu`, `aarch64-macos`, ...): one machine produces ELF, PE and Mach-O programs. Output is kept apart in `build/<triple>/<mode>/`; dependencies are built for the target too; `run`/`test`/`install` refuse `--target`. A test builds all four targets and checks each file's format.

### Rolling build of main
- Every commit that lands on `main` is tested, built for macOS (arm64, x86_64), Linux and Windows, and published (with checksums) as the rolling `latest` pre-release. `cforge self-update --latest` installs it, verified against its checksum; plain `self-update` still installs the newest numbered release. No version is bumped and `release.yml` is not triggered.

### A compiler cforge manages
- `cforge toolchain use zig [--scope shared|isolated|global]` builds a project with zig, downloaded by cforge itself: no `sudo`, no package manager, nothing needed on the machine. `shared` keeps one copy in cforge's cache for all projects, `isolated` a private copy per project (also in the cache, so a checkout can never ship its own compiler), `global` is the system compiler as before. The download is checked against a SHA-256 built into cforge and comes only from ziglang.org. New `[toolchain] managed` and `scope` settings; `cforge toolchain install|use|remove|list`, `info` and `doctor` know about it.
- A machine with no compiler gets the managed zig instead of a `sudo` package install (the package manager is only the fallback). `cforge new <name> --compiler zig[@v] [--scope ...]` starts a project on it. A version not in cforge's built-in list installs with `--sha256 <hash>` from ziglang.org's index; a weekly workflow (`scripts/update-zig-table.py`) opens a pull request with new releases and refuses to change an existing hash. A leftover half-unpacked folder from a killed install is cleaned up on the next one.
- Linking a C++ library built with libstdc++ against zig now explains the cause and the way out (`--scope global`); `doctor` warns about system libraries in a managed C++ project.
- Security: the archive limits now apply to `.tar.xz` too (only the compiler download may use xz), xz is decoded to a temporary file with a size cap (peak memory no longer scales with the download), and a test pins the dependency list so a new crate cannot slip in unnoticed.
- cforge can now unpack `.tar.xz` archives (one new pure-Rust crate, `lzma-rs`, with size limits so a small file cannot expand without bound).

### Faster builds
- Deciding that nothing changed is about 3.5 times faster (400-file project: 130 ms to 37 ms). Each file's hash is kept with the size and modified time it was taken at and reused while those match (a file edited just after being hashed is always read again), a header shared by many files is hashed once, and the compiler is looked up once per run.
- A speed guard test runs in CI on Linux, macOS and Windows (120 files: a build with nothing changed is 15-17 times cheaper than the first; C++ with heavy standard headers: 465 ms to 28 ms).
- Steps now run as soon as what they need is built, instead of waiting for every compile to finish: a program links while other files still compile, and bigger sources start first.

### Fixes
- A library with sources but no `cforge.toml` now gets an error that includes the `[dependencies.<name>.build]` table to paste, worked out from the library's folders.
- Two installs or uninstalls into one prefix at the same time can no longer interleave; the second says so.
- `uninstall` removes only the folders `install` created, never an empty folder that was already there; a reinstall keeps track of them.
- Installing over a program that came from a different source now warns.
- `fmt` and `lint` no longer skip a source folder such as `src/build/` just because it shares the build folder's name.
- `cforge doctor` recognises the install folder on `PATH` however it is spelled (links, `..`, letter case on Windows).
- Removed the dead `new-objc-app`, `new-objcpp-app` and `new-rust-app` entries.

### New commands
- `cforge check` (compile without linking), `cforge bench` (programs in `benches/`),
  `cforge watch` (re-run build/check/test/bench/lint on changes), `cforge doc`
  (Doxygen), `cforge outdated` (newer tags for git libraries) and `cforge publish`
  (package, then a GitHub release through `gh`; a draft unless `--public`).

### Naming in generated projects
- The project name is kept as typed (`my-app`); folders, files and code symbols
  inside use lower snake_case (`my_app`). C++ templates use `.hpp` headers and a
  namespace instead of prefixed functions. `cforge generate` names files the same
  way and can no longer write outside `src/`.

### Removed
- The old command names `new-c-app`, `new-cpp-app` and `format`, and the old template names `cli`, `lib`, `header-lib`, `test` and `server`. Use `new --lang`, `fmt`, and `console-app`, `library`, `header-only-library`, `tested-app`, `network-service`.

### cforge is now one self-contained program (breaking)
cforge builds C and C++ projects by itself. CMake, Make, Ninja, CTest, CPack and
the OS package managers are no longer used for building.

- **`cforge.toml` and `cforge.lock`** replace `langs.txt`, `libs.txt`,
  `toolchain.txt`, `.cforge.toml`, `deps.lock` and the generated `CMakeLists.txt`.
  Run `cforge migrate` in an older project: it writes the new files, explains
  anything that behaves differently, and deletes nothing. Hand-written
  `CMakeLists.txt` files can't be converted.
- **Build engine.** cforge runs GCC or Clang directly, compiles in parallel, and
  rebuilds only what changed (using the compiler's own header lists). On a
  22-file C++ project on a 14-core Mac a clean build takes 0.75s (4.85s on one
  core) and a build with nothing changed 0.02s. This is a different benchmark from
  the CMake numbers below, not a like-for-like comparison.
- **Language standard.** `new`/`init --std <value>`, `cforge std <value>`, and
  `build --std <value>` for one run. C: `c89`..`c23`; C++: `c++11`..`c++23`.
- **Git.** `new` and `init` never create a repository; `--git` does (and skips
  folders already inside one).
- **One program per project.** Every file in `src/` is one program; extra programs
  go in `src/bin/`. Each folder under `tests/` is a test program. `cforge test`
  runs them itself and reports `PASS`/`FAIL`.
- **Removed for now:** Objective-C, Objective-C++, `new-rust-app`, the FFI
  `bindings`, `--lib-type shared`, `lang`, `config`, and `generate --template`
  (use `new --template`).
- **Libraries.** `add`, `remove`, `lock`, `sync`, `update` and `tree`: libraries
  are source archives (a GitHub tag or commit, an https URL with a SHA-256, or a
  system library), verified against `cforge.lock`, built as cached static
  libraries shared by all projects, and linked. `--locked` and `--frozen` for
  CI. Hardened like uv: https only, hashes, redirect and DNS checks against
  internal hosts, safe extraction with limits, and nothing a library ships is
  ever run. Needs Rust 1.89 to build cforge.
- **Package and install.** `package` writes a reproducible `.tar.gz`/`.zip` of
  programs, library, headers, license and readme with a `.sha256`. `install`
  puts a project (or a program built from a GitHub tag/commit or a hashed
  archive) under a prefix with a receipt; `uninstall` removes exactly that.
  `doctor` checks the archiver, cache, lock, libraries and PATH and exits 1 on
  problems. `fmt --check`; `lint` and `compdb` see library headers; `fmt` and
  `lint` no longer install tools for you. The last CMake wording is gone from
  the code. `list`, `search` and `deps` are gone; use `tree` and `add`.
- **Security.** `cforge.toml` is treated as untrusted input: folders and the
  project name are validated, compiler pins can't carry arguments or point into
  the project, `clean` only deletes folders cforge made, and the build folder
  can't be a link leaving the project.

The notes below describe changes made earlier in this release cycle, while
cforge still used CMake; where they mention CMake, `.cforge.toml`, Objective-C
or `--ffi rust`, the section above supersedes them.

### Faster builds
A plain `cforge build` now compiles everything in parallel on all cores, and
CMake's setup runs only when something affecting it changes. On a 21-program C++
project on a 14-core Mac, a clean build went from 9.13s to 1.88s and a no-change
build from 1.49s to 0.19s (medians of 3).

### Build modes
Debug is the default and `--release` is new. Output now goes to `build/debug`,
`build/release`, or `build/relwithdebinfo`.

**Action needed for existing `--ffi rust` projects:** their `bindings/build.rs`
looks in `build/`. Point it at `build/debug` or `build/release`. Otherwise it
may fail to link, or silently link a stale library left in `build/`.

Scripts that run a binary straight from `build/` need the mode folder too.
`test`, `install`, `package`, and `clean` no longer reuse the last build's mode:
after `build --profile release`, pass the same flag to them, or they act on
debug (a debug package, if a debug build exists). If an old flat `build/` is
left over, `build` warns you; `cforge clean --all` removes it.

### Compiler choice
cforge now picks the compiler without asking: Clang on macOS, GCC on Linux and
Windows. `toolchain use` and `CC`/`CXX` override it. On Windows with no
compiler, it now installs GCC (WinLibs), falling back to LLVM.

### New project layout
Public headers go in `include/<name>/` and tests in `tests/`. New
`CMakeLists.txt` files turn warnings on. Existing ones are left alone.
Generated tests keep `assert` active in release builds.

### Names
Templates are now `console-app`, `library`, `header-only-library`,
`tested-app`, and `network-service`; `format` is `fmt`. Use `new <name> --lang
<lang>` in place of the `new-*-app` shortcuts (`new-rust-app` stays). All old
names still work.

### Safety
- `clean --all` deletes only a CMake build folder inside the project that holds
  no sources.
- `toolchain.txt` can't name a relative path or a program inside the project.
- Symlink loops no longer hang the source scan in `build`, `fmt`, or `lint`.

### Source directory

**Every language now defaults to `src/` instead of `C/`/`CPP/`/`Obj_C/`/
`Obj_CPP/`.** A project is exactly one language (see 0.1.0's notes below), so
naming the source directory after which language it is no longer pulls its
weight — `src/` is what nearly every other ecosystem defaults to, and a C
project showing a folder named `C` read as unusual rather than idiomatic.

Both `c_src` and `cpp_src` (and the two Objective-C keys) can still be set
independently via `.cforge.toml`/`cforge config set` — a project grown into
more than one language with `cforge lang add` shares `src/` by default too
(files are told apart by extension, not by directory), but can be split back
into separate directories the same way.

## 0.1.0 — 2026-08-22

First public release.

cforge sets up, builds, and runs C, C++, Objective-C, and Objective-C++
projects without you writing a `CMakeLists.txt` or remembering CMake's
flags. It generates and drives an ordinary CMake project underneath, so
anything that already works with CMake still works.

### Project setup

- **`cforge new <name>`** scaffolds a project: `CMakeLists.txt`, the
  language's source directory, and `build/`. A project is always exactly one
  language — `c` by default, or whatever `--lang` names, which takes exactly
  one value.
- **Run bare — no `--lang`, no `--template` — from a terminal, `cforge new`
  prompts interactively**, npm-create-style: pick a language, then a starter
  template, both single-select arrow-key menus. Passing `--lang` and/or
  `--template` explicitly skips the corresponding prompt; anywhere without a
  terminal (a script, CI) falls back silently to the default: `c`, no
  template.
- **npm-create-style shortcuts** pick the language for you: `new-c-app`,
  `new-cpp-app`, `new-objc-app`, `new-objcpp-app`, and `new-rust-app` (which
  delegates to `cargo new` — cforge does not build Rust projects itself). An
  arrow-key menu offers a starter template unless `--template` is given.
- **`cforge init`** sets cforge up in a directory of existing sources.
- **`cforge generate <name>`** adds to a project that already exists: a
  single empty source file by default, or — with `--template <name>` — a
  full library, app, or test target, reusing the exact scaffolding `cforge
  new --template` uses. `--lang` is optional on both forms when the project
  has exactly one language enabled, which cforge infers instead of making
  every call spell it out.
- **`cforge lang add`/`cforge lang remove`** grow or shrink a project's
  enabled languages after creation — a deliberate, separate step from `new`,
  for a directory of sources cforge didn't scaffold itself (typically one
  set up via `cforge init`).
- **Five templates per language**, each written in that language's own
  idioms rather than one language's template with a different file
  extension: `cli`, `lib` (`--lib-type static|shared`), `header-lib`, `test`
  (registered with CTest), and `server` (a TCP echo server).
- **`cforge new --ffi rust`** scaffolds a C ABI boundary plus a Rust
  `bindings/` crate that links against it.

### Building

- **No configure step.** `cforge build` configures on first use and reuses
  it; `cforge run`, `cforge test`, `cforge clean`, `cforge install`, and
  `cforge package` cover the rest of the loop.
- **Targets are discovered, not registered.** A source file becomes an
  executable; a directory of same-language sources becomes one executable
  linked from all of them; a `.cforge_lib` marker makes it a library; a
  `*_test` directory name registers it with CTest.
- **Toolchains install themselves.** A package manager, a C/C++ compiler,
  CMake, and Ninja on Windows are installed on demand the first time a
  command needs one. `cforge doctor` diagnoses what is missing.
- **Layout is configurable** through `.cforge.toml` (`cforge config set`),
  and honored consistently by target resolution, `format`, `lint`, `clean`,
  `install`, and `package`.

### Dependencies

- **`cforge add <library>`** installs and links a library through the
  platform's package manager — Homebrew, apt, dnf, pacman, zypper, or apk
  plus pkg-config on Unix, vcpkg on Windows. Candidate package names are
  tried in order rather than giving up on the first miss.
- **`deps.lock`** records the name each library resolved to per platform, so
  `cforge deps sync` reproduces an environment on a fresh checkout or in CI.

### Platforms

macOS, Linux, and Windows, as native binaries — no WSL, MSYS2, or bash
required on Windows, which is the reason cforge is a compiled binary rather
than the shell script it started as.

**Objective-C and Objective-C++ require macOS.** They are Apple platform
languages, and cforge rejects them up front elsewhere rather than
half-working: GNUstep on Linux compiles with GCC's Objective-C frontend,
which predates Objective-C 2.0 and cannot build the templates cforge
scaffolds. C and C++ build everywhere.

### Security

Release binaries ship a `<asset>.sha256` generated on the same runner that
built them. `install.sh`, `install.ps1`, and `cforge self-update` all verify
it and are **fail-closed**: a mismatched checksum, or one that cannot be
fetched at all, aborts and leaves any existing binary untouched. The SHA-256
implementation is std-only and checked against the NIST FIPS 180-4 vectors
in-tree. See [SECURITY.md](SECURITY.md).

Releases are published as GitHub pre-releases while cforge is pre-1.0
(derived from the tag's own major version — no manual flag per release), so
the `releases/latest` shortcut — which specifically excludes pre-releases —
doesn't resolve to anything yet. All three installers resolve the actual
current tag themselves (the fast redirect-based path first, falling back to
the release-list API only when that doesn't point at one) rather than
silently failing to find a release to install.

### Known limitations

- `cforge config set build <dir>` does not locate artifacts on Windows: the
  MSVC generator is multi-config and writes to `<build>/<Config>/`.
- `cforge new --ffi rust` produces a crate whose tests fail on Windows with
  `STATUS_DLL_NOT_FOUND`, because the linked CMake library is a DLL and
  `build/` is on neither the executable's directory nor PATH.

The integration tests for both are scoped to the platforms where they pass,
each with a comment naming the defect.
