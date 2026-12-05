# Stage 3: package, install, doctor, tools, cleanup — design

Builds on stage 1 (engine) and stage 2 (libraries, PR #10). Spec of record for
the whole rewrite: `2026-12-05-native-engine-design.md` (its stage 3 line).

## Intent
A project can be handed to other people (`package`), put on a machine
(`install`), and the machine can be checked (`doctor`). Same promise as the rest
of cforge: one program, no CMake, no package manager, nothing a downloaded
project ships is ever run.

## Goals
- `cforge package`: one archive of the built outputs.
- `cforge install`: (a) the current project into a prefix; (b) a program from a
  GitHub tag/commit or a hashed https archive, built and installed.
- `cforge uninstall <name>`: removes exactly what `install` put there.
- `cforge doctor`: finds the problems that actually stop a build.
- `fmt`/`lint` that work on the project (and skip libraries), `fmt --check`.
- No leftover CMake wording or helper names; docs and CI updated.

## Non-goals / anti-goals
Shared libraries, cross-compiling, `.deb`/`.rpm`/`.msi`, signing/notarization,
a registry or search, auto-update of installed programs, running anything a
downloaded project ships (no install scripts, no hooks). An install that can
overwrite files cforge did not put there would be a failure.

## Approaches considered (install from source)
1. **Reuse the library machinery** (chosen): fetch with `resolve_one`, verify,
   extract to the shared cache, build with the engine into a keyed folder,
   copy the result. Gets every stage-2 safety rule and caching for free.
2. Throwaway checkout built in a temp folder: simpler to reason about, but
   re-downloads and rebuilds each time and duplicates the security code.
3. Download prebuilt release binaries: needs a release convention; rejected
   (no registry, no trust root).
Chosen by me, not discussed with the user beyond "both" for install.

## Design
**package** — `cforge package [--release|--profile]` (default **release**, my
call: a package is for others). Output `build/package/<name>-<version>-<os>-<arch>.tar.gz`
(`.zip` on Windows) plus `<same>.sha256`. Contents under `<name>-<version>/`:
`bin/` (programs, not tests), `lib/lib<name>.a` (kind lib), `include/` (public
headers, lib and header-only), `LICENSE*`, `README*`. Entries sorted, mtime 0,
modes 0644/0755, no owner: same inputs, same bytes. Only listed things go in,
never "the whole folder". Fails if there is nothing to ship.

**install (project)** — `cforge install [--prefix <dir>] [--release]`: builds,
then copies the same set into `<prefix>/{bin,lib,include}`. Default prefix
`~/.local` (Windows: `%LOCALAPPDATA%\Programs\cforge`; my call). Headers go in
`include/<project>/`-style only if the project's include folder already
namespaces them; otherwise `include/` as is (the project's own layout).

**install (source)** — `cforge install --git <url> (--tag t | --rev sha) | --url <u> --sha256 <h> [--bin name]`.
Same source rules as `add` (GitHub only, https only, hash required for urls).
The project must have a `cforge.toml` with `kind = "bin"`; libraries are
refused with "use `cforge add`". Built in release mode into the cache, using its
own libraries (locked in a lock file inside the cache folder; unlocked
transitive deps are fetched and recorded in the receipt). The resolved archive
hash is printed and stored in the receipt.

**receipts / uninstall** — `<prefix>/share/cforge/receipts/<name>.toml`: name,
version, source, resolved, hash, list of installed files with SHA-256.
`install` refuses to overwrite a file that is not in this project's receipt
(`--force` replaces it) and never writes through symlinks. Copies are temp file
+ rename. `uninstall <name>` deletes only receipt files whose hash still matches
(else warns and leaves them), then the receipt and empty folders.

**doctor** — keeps the compiler/standard checks; adds `ar`, cache folder
writable (and its size), lock covers the manifest, each dependency cached or
fetchable, system libraries found, git present (only matters for `--git`),
the install prefix's `bin` on `PATH`. Exit code 1 if anything is a problem,
0 for warnings only. No auto-fix.

**fmt/lint** — `fmt` and `lint` keep calling `clang-format`/`clang-tidy` (named
in the spec as outside tools), but: default paths exclude cache/dependency
folders, `fmt --check` runs `clang-format --dry-run -Werror`, `lint` writes
compile commands first (including library `-isystem`, which also fixes the
deferred stage-2 `compdb` gap) and passes `-p`. A missing tool prints one
install hint.

**cleanup** — remove CMake wording from comments/helpers/templates/MANUAL
(keep `migrate`'s detection of old projects), delete dead code found by it.

## Safety
Archive writing only includes files the plan names (no globbing the tree, no
symlinks followed). Install paths are built from validated names; the prefix is
canonicalised and files are never written outside it. Source install inherits
stage 2 limits (https only, hash, size, extraction rules, internal-host guard
with the project's own manifest not applying: the source URL typed on the
command line counts as "direct"). Receipts are the only record; no network at
uninstall.

## Left to the builder
Module layout (`package.rs`, `install.rs`, `receipt.rs`), exact receipt field
spellings, doctor output wording, tar/zip writer details.

## Order of work (one plan, tasks)
1. package  2. install (project) + receipts + uninstall  3. install from source
4. doctor  5. fmt/lint/compdb  6. CMake cleanup, docs, CI.
