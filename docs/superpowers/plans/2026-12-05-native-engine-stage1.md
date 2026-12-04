# Native Engine, Stage 1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** cforge builds, runs and tests dependency-free C and C++ projects by driving GCC/Clang itself, configured by `cforge.toml` and `cforge.lock`, with no CMake.

**Architecture:** A `manifest` module reads and writes `cforge.toml`; a `lockfile` module reads and writes `cforge.lock`; an `engine` module turns a manifest plus the source tree into a list of compile/archive/link steps, skips steps whose inputs are unchanged (content hashes plus compiler-written header lists), and runs the rest on a thread pool. Commands in `main.rs` call the engine. The CMake generator and its build driver are deleted.

**Tech Stack:** Rust 2021, MSRV 1.85, existing crates `toml`, `serde`, `dialoguer`, existing `sha256` module. No new crates in this stage (they arrive in stage 2).

**Spec:** `docs/superpowers/specs/2026-12-05-native-engine-design.md`

**Branch:** work on a new branch `native-engine` created from `industry-standard` (PR #7 is not merged yet). Stages 1 and 2 land together: until stage 2, `add`, `remove`, `deps`, `lock`, `sync`, `update`, `install`, `package`, `compdb`, `bindings` print `"<cmd> is not available yet in this version"` and exit 1. Do not merge before stage 2.

## Global Constraints

- Languages: `c` and `cpp` only. One language per project. Objective-C, Objective-C++, `new-rust-app` and the FFI bindings command are removed (delete the code; git history keeps it).
- Standards accepted: C `c89 c99 c11 c17 c23`; C++ `c++11 c++14 c++17 c++20 c++23`. Defaults `c17` / `c++17`. `new`/`init` take `--std <v>`; `cforge std <v>` changes it; `build --std <v>` overrides for one run. An invalid value is a usage error listing the valid ones.
- Old template names (`cli lib header-lib test server`), `fmt`→`format` alias, `new-c-app`/`new-cpp-app`, `--profile` keep working.
- Build modes and output folder `build/<debug|release|relwithdebinfo>/`; flags: warnings `-Wall -Wextra -Wpedantic`; debug `-O0 -g`; release `-O2 -DNDEBUG`; relwithdebinfo `-O2 -g -DNDEBUG`; env `CFLAGS`/`CXXFLAGS` are appended.
- Compiler: existing order (manifest `[toolchain]` pin, then `CC`/`CXX`, then GCC; Clang on macOS) via `platform::c_compiler()` / `cxx_compiler()`. MSVC (`cl`) is out of scope: a `cl` pin gives a clear error.
- Layout: `src/` sources, `include/` public headers (added with `-I include`), `tests/<name>_test/` one program per folder; extra executables as `src/bin/<name>.c|cpp` or `src/bin/<name>/`; files named `main.*` are excluded when linking tests.
- `init` and `new` never run `git init`; `--git` does (see Task 8).
- Gates before every commit: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`.

## Review Focus

1. Editing one header rebuilds only the files that include it (via the compiler's header list), not everything.
2. Project paths and file names containing spaces build and link correctly.
3. A compile error prints the compiler's own output, exits non-zero, records nothing for the failed file, and the next run retries only that file.
4. A deleted source file leaves no stale object linked; an added one is picked up.
5. An object file left truncated by a killed build is rebuilt (nothing is trusted without a state entry).
6. `--git` inside an existing repository does not create a nested repo.
7. An invalid `standard` (e.g. `c++99`) or a hand-edited broken `cforge.toml` gives a one-line error naming the file and the problem.

---

### Task 1: Manifest (`cforge.toml`) and standards

**Files:**
- Create: `src/manifest.rs`
- Modify: `src/main.rs` (add `mod manifest;`)

**Interfaces:**
- Produces:
  - `pub enum Lang { C, Cpp }` (`as_str() -> &'static str` giving `"c"`/`"cpp"`, `parse(&str) -> Option<Lang>`)
  - `pub enum Kind { Bin, Lib, HeaderOnly }` (serde names `bin`, `lib`, `header-only`)
  - `pub struct Project { pub name: String, pub version: String, pub language: Lang, pub standard: String, pub kind: Kind }`
  - `pub struct Manifest { pub project: Project, pub toolchain: Toolchain, pub paths: Paths, pub dependencies: toml::Table, pub dev_dependencies: toml::Table }`; `Toolchain { pub c: Option<String>, pub cxx: Option<String> }`; `Paths { pub src: String, pub include: String, pub tests: String, pub build: String }` defaulting to `src include tests build`
  - `pub fn load(dir: &Path) -> Result<Manifest, String>`; `impl Manifest { pub fn save(&self, dir: &Path) -> Result<(), String>; pub fn new(name: &str, lang: Lang, kind: Kind, standard: Option<&str>) -> Manifest }`
  - `pub fn valid_standards(lang: Lang) -> &'static [&'static str]`, `pub fn default_standard(lang: Lang) -> &'static str`, `pub fn validate_standard(lang: Lang, value: &str) -> Result<(), String>`

- [ ] **Step 1: Write failing tests** in `src/manifest.rs` `#[cfg(test)]`: `load_reads_minimal_manifest` (name/language/kind only, `standard` omitted → `default_standard`), `save_then_load_round_trips`, `validate_standard_rejects_cpp99_listing_valid_ones` (error contains `c++17`), `c_standards_do_not_accept_cpp_values`, `load_error_names_file_and_problem` (garbage toml → error contains `cforge.toml`), `unknown_dependencies_table_is_preserved_on_save`.
- [ ] **Step 2: Run** `cargo test manifest` — expect FAIL (module missing).
- [ ] **Step 3: Implement** the interface above with serde derives; `load` reads `<dir>/cforge.toml`; errors are `"cforge.toml: <toml error>"`.
- [ ] **Step 4: Run** `cargo test manifest` — expect PASS.
- [ ] **Step 5: Commit** `feat: cforge.toml manifest and language standards`

### Task 2: Lock file (`cforge.lock`)

**Files:**
- Create: `src/lockfile.rs`; Modify: `src/main.rs` (`mod lockfile;`)

**Interfaces:**
- Produces: `pub struct Lock { pub version: u32, pub package: Vec<Locked> }`, `pub struct Locked { pub name: String, pub source: String, pub resolved: String, pub hash: String }`; `Lock::empty() -> Lock` (version 1); `pub fn load(dir: &Path) -> Result<Lock, String>` (missing file → `Lock::empty()`); `impl Lock { pub fn save(&self, dir: &Path) -> Result<(), String> }` writing `cforge.lock` with a first line `# This file is generated by cforge. Do not edit.`

- [ ] **Step 1: Tests:** `missing_file_loads_empty`, `round_trip_keeps_packages_in_order`, `saved_file_starts_with_generated_notice`, `unknown_version_is_an_error` (version 99 → error mentions upgrading cforge).
- [ ] **Step 2: Run** `cargo test lockfile` — FAIL.
- [ ] **Step 3: Implement** with serde + `toml::to_string_pretty`.
- [ ] **Step 4: Run** — PASS. **Step 5: Commit** `feat: cforge.lock format`

### Task 3: Header-list parser

**Files:** Create `src/engine/depfile.rs` and `src/engine/mod.rs` (declares `pub mod depfile;`); Modify `src/main.rs` (`mod engine;`)

**Interfaces:** Produces `pub fn parse(text: &str) -> Vec<PathBuf>`: the prerequisites (not the target) from a Makefile-style `.d` file written by `-MMD -MF`, handling `\`-newline continuations and `\ ` escaped spaces.

- [ ] **Step 1: Tests:** `parses_simple_rule` (`a.o: a.c b.h\n` → `[a.c, b.h]`), `handles_line_continuations`, `handles_escaped_spaces` (`my\ dir/x.h`), `empty_input_gives_empty`.
- [ ] **Step 2: Run** — FAIL. **Step 3: Implement.** **Step 4: PASS.** **Step 5: Commit** `feat(engine): parse compiler header lists`

### Task 4: Build plan

**Files:** Create `src/engine/plan.rs`; Modify `src/engine/mod.rs`

**Interfaces:**
- Consumes: `manifest::Manifest`, `flags::Profile` (`dir_name()`), `platform::c_compiler()/cxx_compiler()`, `toolchain::compiler_for`.
- Produces:
  - `pub enum StepKind { Compile, Archive, Link }` (declaration order is execution order)
  - `pub struct Step { pub kind: StepKind, pub output: PathBuf, pub inputs: Vec<PathBuf>, pub argv: Vec<String>, pub depfile: Option<PathBuf> }`
  - `pub struct Target { pub name: String, pub output: PathBuf, pub is_test: bool, pub is_bin: bool }`
  - `pub struct Plan { pub steps: Vec<Step>, pub targets: Vec<Target> }`
  - `pub struct Options { pub mode: Profile, pub standard: Option<String>, pub tests: bool }`
  - `pub fn plan(m: &Manifest, root: &Path, opts: &Options) -> Result<Plan, String>`
  - `pub fn compile_argv(compiler: &str, lang: Lang, std: &str, mode: Profile, src: &Path, obj: &Path, include: &Path) -> Vec<String>` (pure; unit-testable)

Rules (implement exactly): objects go to `build/<mode>/obj/<path relative to root, `/`→`_`... use the relative path with the extension replaced by `.o`>`; `kind=bin` → one executable named after the project from all `src/` files outside `src/bin/`, plus one executable per entry in `src/bin/`; `kind=lib` → `lib<name>.a` via `ar rcs`; `kind=header-only` → no compile steps. With `opts.tests`, each folder under `tests/` becomes a test executable linking that folder's objects plus the project's non-`main.*` objects (for `lib`, the archive). `.c` uses the C compiler, `.cpp/.cc/.cxx` the C++ compiler; a language mismatch with `manifest.project.language` is an error naming the file. `cl` pin → error "MSVC is not supported yet".

- [ ] **Step 1: Tests** (use a temp dir tree): `compile_argv_debug_gcc_cpp` asserts exact argv contains `-std=c++17 -O0 -g -Wall -Wextra -Wpedantic -I include -MMD -MF <obj>.d -c`; `release_uses_o2_and_ndebug`; `bin_project_plans_one_link_with_all_sources`; `src_bin_entries_become_extra_executables`; `lib_project_plans_archive_not_link`; `tests_exclude_main_when_linking`; `cflags_env_is_appended`; `wrong_extension_for_language_is_error`; `paths_with_spaces_stay_single_argv_entries`.
- [ ] **Step 2: Run** — FAIL. **Step 3: Implement.** **Step 4: PASS.** **Step 5: Commit** `feat(engine): plan compile, archive and link steps`

### Task 5: Staleness state

**Files:** Create `src/engine/state.rs`; Modify `src/engine/mod.rs`

**Interfaces:**
- Consumes: `Step`, `depfile::parse`, `sha256::hex`.
- Produces: `pub struct State { .. }` with `pub fn load(path: &Path) -> State` (missing/corrupt → empty), `pub fn save(&self, path: &Path) -> Result<(), String>`, `pub fn is_fresh(&self, step: &Step) -> bool`, `pub fn record(&mut self, step: &Step)`, `pub fn forget(&mut self, step: &Step)`. A step is fresh only if its output exists, a recorded entry exists, and the hash of (argv + contents of inputs + contents of every header in the step's depfile) equals the recorded one. `// ponytail: hashes file contents every build; switch to mtime+size when projects reach thousands of files` marks the corner cut.

- [ ] **Step 1: Tests:** `unrecorded_step_is_stale`, `recorded_step_is_fresh_until_input_changes`, `header_change_from_depfile_makes_step_stale`, `argv_change_makes_step_stale`, `missing_output_is_stale`, `truncated_object_without_entry_is_stale` (Review Focus 5), `corrupt_state_file_loads_empty`.
- [ ] **Step 2–5:** run FAIL, implement, PASS, commit `feat(engine): incremental build state`

### Task 6: Parallel executor and `engine::build`

**Files:** Create `src/engine/exec.rs`; Modify `src/engine/mod.rs`

**Interfaces:**
- Consumes: `plan::plan`, `State`.
- Produces: `pub fn run(plan: &Plan, state_file: &Path, jobs: usize) -> Result<Summary, String>` where `pub struct Summary { pub ran: usize, pub skipped: usize }`; and `pub fn build(root: &Path, opts: &plan::Options, jobs: Option<usize>) -> Result<(Plan, Summary), String>` (loads manifest and lock, plans, creates `build/<mode>/`, runs, deletes `.o` files in `obj/` that no step produces — Review Focus 4).

Behaviour: run all `Compile` steps on `jobs` threads (default `std::thread::available_parallelism`), then `Archive`, then `Link`; a step runs only if `!state.is_fresh`; on success `record`, on failure `forget` and keep the compiler's stderr, print it once, stop scheduling new steps, return `Err("build failed")`. State is saved even on failure so finished steps are not redone. Quiet prints nothing for skipped steps; otherwise one line per step run (`Compiling src/main.c`).

- [ ] **Step 1: Tests** (integration style, temp project written with `manifest::Manifest::new` + a tiny `main.c`; skip with `if !has_compiler() { return }` using `platform::compiler_present`): `second_build_runs_nothing`, `touching_one_header_rebuilds_only_includers`, `compile_error_fails_and_retry_reruns_only_that_file`, `deleted_source_removes_stale_object`, `directory_with_spaces_builds`.
- [ ] **Step 2–5:** run FAIL, implement, PASS, commit `feat(engine): parallel incremental executor`

### Task 7: Wire commands, remove CMake

**Files:**
- Modify: `src/main.rs`, `src/flags.rs` (add `std: Option<String>` from `--std <v>`), `src/build.rs` (replace with thin `build`, `run`, `test`, `clean` using the engine; keep `walk_files`, `safe_to_remove`, `looks_like_build_dir`, `mode_dir` and their tests), `src/config.rs` (read paths from `Manifest.paths`; delete `.cforge.toml` handling), `src/toolchain.rs` (pin lives in `manifest.toolchain`; keep `is_safe_pin`), `src/doctor.rs` (drop cmake checks), `src/codetools.rs` (`compdb` becomes "not available yet"), `src/packaging.rs` (`install`/`package` become "not available yet"), `src/pkgmgr.rs`/`src/deps_lock.rs` commands become "not available yet" (code stays for stage 2)
- Delete: `src/cmake.rs`, `src/ffi.rs`, `src/templates/objc.rs`, `src/templates/objcpp.rs`, `src/templates/rust.rs`, `new-rust-app`, `new-objc-app`, `new-objcpp-app`, `lang` subcommand (language is in the manifest), `obj_c`/`obj_cpp` handling in `project.rs`
- Test: `src/flags.rs` unit tests, `src/build.rs` unit tests

**Interfaces:**
- Produces: `pub fn build_cmd(targets: &[String])`, `pub fn run_cmd(target: &str, args: &[String])`, `pub fn test_cmd(filter: Option<&str>)`, `pub fn clean_cmd(all: bool)` in `build.rs`. `cforge std <value>` and `cforge std list` in a new `std_cmd(args)` in `project.rs`: `std <value>` validates with `manifest::validate_standard` then saves; `std list` prints the valid standards for the project's language and marks which the selected compiler accepts (reuse `platform::probe_std`); old `std set cxx 20` still works (maps `20`→`c++20`, `17`→`c17`/`c++17` by key).
- `test_cmd` builds with `tests: true`, runs every test executable (optionally those whose name contains `filter`), prints `PASS name` / `FAIL name (exit N)`, exits 1 if any failed, and exits 0 with "no tests found" if none.

- [ ] **Step 1: Tests:** `--std c++20` parses into flags; `--std` without value is a usage error; `std_cmd` rejects `c++99` (call the validating function directly); `clean` of the mode folder removes only that folder; `clean --all` keeps its existing safety tests.
- [ ] **Step 2: Run** — FAIL. **Step 3: Implement**; update `usage()` text (drop removed commands and `lang`; add `std`, `migrate`, `--git`, `--std`). Delete listed files and fix compile errors until `cargo build` is clean.
- [ ] **Step 4: Run** `cargo test` — PASS; `cargo clippy --all-targets -- -D warnings` clean.
- [ ] **Step 5: Commit** `feat: build, run, test and clean use the native engine; remove CMake`

### Task 8: `new`, `init`, `--std`, `--git`, templates

**Files:** Modify `src/project.rs`, `src/templates/mod.rs`, `src/templates/c.rs`, `src/templates/cpp.rs`, `src/main.rs`; Test: unit tests in `src/project.rs`

**Interfaces:**
- Produces: `pub fn git_init(dir: &Path) -> Result<GitOutcome, String>` with `pub enum GitOutcome { Created, AlreadyInRepo, GitMissing }`. It runs `git init` and writes `.gitignore` containing `build/`; if `dir` is already inside a work tree (`git rev-parse --is-inside-work-tree` succeeds) it returns `AlreadyInRepo` without creating anything; if `git` is not found it returns `GitMissing` (the caller prints a note and still exits 0 because the project exists).
- `new <name>` and `init` accept `--git` and `--std <v>`; both write `cforge.toml` (`Manifest::new`, kind from the template: `library`→`Lib`, `header-only-library`→`HeaderOnly`, everything else `Bin`) and an empty `cforge.lock` (`Lock::empty().save`). Without `--lang`, `new` asks for C or C++ (existing `prompt_language`, now only two options); non-interactive default is `cpp`.
- Templates write sources only (no CMake files, no `langs.txt`); `tested-app` writes its tests to `tests/<name>_test/`. Template logic that tests exercise lives in a non-`main` file.
- Remove `templates::test_dir`'s CMake sniffing.

- [ ] **Step 1: Tests:** `git_init_creates_repo_and_gitignore` (temp dir, skip if `git` missing), `git_init_inside_repo_does_not_nest` (Review Focus 6), `new_without_git_flag_creates_no_dot_git` (run the `new` code path against a temp dir and assert `.git` absent), `new_with_std_writes_it_to_manifest`, `new_rejects_invalid_std`, `init_in_existing_manifest_dir_does_not_overwrite`.
- [ ] **Step 2–5:** run FAIL, implement, PASS, commit `feat: new/init write cforge.toml; optional --git and --std`

### Task 9: `migrate`

**Files:** Create `src/migrate.rs`; Modify `src/main.rs`

**Interfaces:** Produces `pub fn migrate(dir: &Path) -> Result<Vec<String>, String>` returning the list of old files now safe to delete. Reads `langs.txt` (exactly one of `c`/`cpp`; two languages or `obj_c`/`obj_cpp` → error naming the unsupported language, changing nothing), `libs.txt` (each → `{ system = true }`), `toolchain.txt` pins (→ `[toolchain]`), `.cforge.toml` paths and standard if present, and `deps.lock` (ignored, listed as deletable). Refuses with "this project uses a hand-written CMakeLists.txt, which cforge no longer builds" when `CMakeLists.txt` exists and does not carry the marker `src/cmake.rs` used for generated files (read the deleted file via `git show HEAD:src/cmake.rs` to find the exact marker before deleting it in Task 7, and record it as a constant here). Refuses if `cforge.toml` already exists. Does not delete anything.

- [ ] **Step 1: Tests** with temp dirs: `migrates_cpp_project_with_libs`, `two_languages_is_error_and_changes_nothing`, `objc_is_error`, `handwritten_cmakelists_is_refused`, `existing_manifest_is_not_overwritten`, `toolchain_pin_moves_to_manifest`.
- [ ] **Step 2–5:** run FAIL, implement, PASS, commit `feat: cforge migrate`

### Task 10: End-to-end tests, docs, changelog

**Files:** Modify `tests/scaffold_and_build.rs` (rewrite for the new flow), `README.md`, `MANUAL.md`, `CONTRIBUTING.md`, `CHANGELOG.md`, `Cargo.toml` (description/keywords: drop "cmake"), `.github/workflows/ci.yml` (drop cmake setup steps)

- [ ] **Step 1: Rewrite the ignored integration tests:** for `{c, cpp}` × `{console-app, library, header-only-library, tested-app, network-service}` run `new --lang <l> --template <t>`, then `build` with `CFLAGS=-Werror CXXFLAGS=-Werror`; for `tested-app` run `cforge test` and assert `PASS`; plus `release_build_uses_release_folder`, `second_build_is_a_no_op` (stdout has no `Compiling`), `std_flag_changes_compiler_standard` (`new --std c++20`, source uses a C++20-only feature and builds; `build --std c++11` of the same fails), `new_makes_no_git_repo_by_default`, `new_with_git_flag_makes_repo`, `migrate_converts_old_project`.
- [ ] **Step 2: Run** `cargo test -- --ignored --test-threads=1` — expect all PASS on this machine.
- [ ] **Step 3: Time** a clean and a no-change build of the 21-program project used for PR #7 (14 cores) and report both against 1.74s/0.20s.
- [ ] **Step 4: Update docs and changelog** (breaking changes: CMake gone, ObjC/ObjC++/Rust starter/bindings removed for now, new manifest and lock files, `migrate`, `--git`, `--std`, `add`/`install`/`package`/`compdb` unavailable until stage 2).
- [ ] **Step 5: Gates** (`fmt`, `clippy -D warnings`, `cargo test`, `cargo +1.85.0 check --all-targets --locked`), then commit `docs: native engine`.
