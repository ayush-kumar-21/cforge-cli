# Stage 3: package, install, doctor, tools, cleanup — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans (the user chose inline execution). Steps use checkbox (`- [ ]`) syntax.

**Goal:** `cforge package`, `install` (project and from source), `uninstall`, a fuller `doctor`, project-aware `fmt`/`lint`/`compdb`, and no leftover CMake wording.

**Architecture:** New modules `src/package.rs` (archive writer + file selection), `src/install.rs` (copy into a prefix, receipts, uninstall, install-from-source), extended `src/doctor.rs`, `src/codetools.rs`. Install-from-source reuses `deps::resolve_one` + `exec::build_manifest` (stage 2). One new shared helper `outputs(root, &Manifest, mode) -> Result<Shipped>` decides what a project ships; `package` and `install` both use it.

**Tech Stack:** existing crates only (`flate2`, `tar`, `zip`, `sha256`, `toml`, `serde`). No new dependencies.

**Spec:** `docs/superpowers/specs/2026-12-05-stage3-packaging-design.md` (and the whole-rewrite spec `2026-12-05-native-engine-design.md`).

## Global Constraints
- Rust 2021, MSRV 1.89 (`cargo +1.89.0 check --all-targets --locked`). No new crates.
- Gates every task: `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo test --locked`; at the end also both `--ignored` suites and `cargo audit --deny warnings`.
- Nothing a project ships is ever run (no install scripts/hooks). Anything read from a cloned `cforge.toml` is untrusted.
- Same source rules as `cforge add`: https only, GitHub git sources are a tag or 40-hex commit, url sources need `sha256`.
- Branch `packaging` is cut from `libraries` (PR #10 unmerged). Open the PR against `main` and stop; never merge.
- Error wording is plain; `--dry-run` prints actions and writes nothing.

## Review Focus
1. Install over files cforge did not write (a user's own `~/.local/bin/foo`), through a symlink, or when the prefix itself is a symlink. Expect refusal naming the file, nothing overwritten, nothing written outside the prefix.
2. `uninstall` of a file the user edited or replaced since install. Expect it left alone with a warning, never deleted.
3. `package` determinism and contents: same inputs give identical bytes; no tests, no build intermediates, no dotfiles, no absolute paths; a project with nothing to ship fails clearly.
4. Install-from-source of a hostile project: `kind = "lib"`, a name with `/` or `..`, a `[toolchain]` pin inside the tree, a dependency pointing at an internal host, a tag that now serves different bytes. Expect a plain error each; nothing outside the cache and prefix touched.
5. Interrupted install (killed mid-copy) and two installs at once: no half-written executable at its final path (temp + rename), receipt written last.
6. Windows: `.exe` suffix on programs, `.zip` (not tar) packages, prefix with spaces, `\` in receipt paths.

---

## File Structure
- Create `src/package.rs`: `Shipped`, `shipped()`, `write_archive()`, `cmd()`.
- Create `src/install.rs`: prefix handling, `Receipt`, `install_project()`, `install_source()`, `uninstall()`, `cmd()`.
- Modify `src/doctor.rs`, `src/codetools.rs`, `src/main.rs` (commands, help, dispatch), `src/engine/plan.rs` (only if needed for `compdb` with libraries), docs, CI.
- Tests: unit tests in each module; `tests/packaging.rs` for CLI and `--ignored` end-to-end.

---

### Task 1: `package`

**Files:** Create `src/package.rs`; modify `src/main.rs`; create `tests/packaging.rs`.

**Interfaces:**
- Produces:
  - `pub struct Shipped { pub name: String, pub version: String, pub files: Vec<(PathBuf /*on disk*/, String /*archive path under <name>-<version>/ , '/' separated*/ , bool /*executable*/)> }`
  - `pub fn shipped(root: &Path, m: &Manifest, mode: Profile, plan: &Plan) -> Result<Shipped, String>`: programs (`plan.targets` with `is_bin && !is_test`) → `bin/<file>`; `kind = lib` → `lib/lib<name>.a`; `lib` and `header-only` → every regular file under `[paths] include` → `include/<rel>` (sorted, no symlinks, no dotfiles); first existing of `LICENSE`, `LICENSE.md`, `LICENSE.txt`, `COPYING` and of `README.md`, `README`, `README.txt` at the project root. Errors with "nothing to ship" when there are no programs, no library and no headers.
  - `pub fn write_archive(s: &Shipped, dest: &Path, zip: bool) -> Result<String /*sha256 hex*/, String>`: `.tar.gz` or `.zip`; entries sorted by archive path; mtime 0; modes 0644/0755; no uid/gid names; written to a temp file in `dest`'s folder then renamed; also writes `<dest>.sha256` containing `<hex>  <file name>\n`.
  - `pub fn archive_name(m: &Manifest) -> String` = `<name>-<version>-<os>-<arch>` (`std::env::consts::{OS,ARCH}`).
  - `pub fn cmd(mode_default_release: bool)` wired as `cforge package`.
- Consumes: `engine::exec::build(root, &Options, jobs) -> (Plan, Summary)`, `platform::status`.

- [ ] **Step 1: Failing tests (unit, in `src/package.rs`)** with a temp project dir and hand-made `Plan`/files (no compiler): `shipped_lists_programs_library_headers_license_and_readme`, `shipped_excludes_tests_dotfiles_and_symlinks`, `nothing_to_ship_is_an_error`, `the_archive_is_byte_identical_for_the_same_inputs` (write twice, compare bytes; also compare after touching mtimes on the sources), `tar_entries_are_sorted_with_zero_mtime_and_normal_modes`, `zip_is_used_for_windows_and_has_forward_slashes`, `sha256_file_matches_the_archive`, `archive_name_has_name_version_os_arch`.
- [ ] **Step 2: Run:** `cargo test --locked package` → FAIL (module missing).
- [ ] **Step 3: Implement** per the signatures. Header paths with `..`/absolute components cannot occur (manifest validated) but skip anything whose relative path has a non-normal component. Archive paths are built from validated names only.
- [ ] **Step 4: CLI + help.** `cforge package` builds with `exec::build` (default mode **release**; `--debug`-style override via `--profile`), writes to `<build>/package/<archive_name>.tar.gz|.zip`, prints the path and hash. Remove `package` from the "not available yet" list (keep `bindings`), update `commands_for_later_stages_say_so_instead_of_failing_oddly` to `["install"]` for now (Task 2 removes it). Under `--dry-run` print the file list only.
- [ ] **Step 5: End-to-end `#[ignore]` test in `tests/packaging.rs`:** `package_contains_the_program_and_extracts_cleanly` (new C app → `package` → extract with the `tar` crate → `bin/<name>` exists and runs), `package_of_a_library_ships_headers_and_archive`, `package_twice_is_identical`.
- [ ] **Step 6: Gates, mutation-check the sort/mtime/exclusion logic, commit** `feat(packaging): cforge package`.

### Task 2: `install` (project), receipts, `uninstall`

**Files:** Create `src/install.rs`; modify `src/main.rs`, `tests/packaging.rs`.

**Interfaces:**
- Consumes: `package::shipped`, `package::Shipped`.
- Produces:
  - `pub fn default_prefix() -> PathBuf` (`~/.local`; Windows `%LOCALAPPDATA%\Programs\cforge`; `CFORGE_PREFIX` env overrides, for tests).
  - `pub struct Receipt { name, version, source: String /*"project:<abs path>" or url*/, resolved: String, hash: String /*archive hash or "local"*/, files: Vec<InstalledFile{ path: String /*relative to prefix, '/' */, sha256: String }> }`, stored as TOML at `<prefix>/share/cforge/receipts/<name>.toml` (name validated by `manifest::valid_name`).
  - `pub fn install_files(prefix: &Path, s: &Shipped, force: bool) -> Result<Vec<InstalledFile>, String>`: for each file but LICENSE/README (those go to `share/doc/<name>/`): refuses if the destination exists and is not listed in this project's existing receipt (unless `force`), refuses if any component of the destination is a symlink (canonicalise the prefix once; check each parent), creates parents (0755), writes to a temp file next to the target and renames; programs 0755.
  - `pub fn uninstall(prefix: &Path, name: &str) -> Result<Vec<String>, String>`: reads the receipt, deletes files whose current sha256 equals the recorded one, warns (returns in the Vec) about those that differ or are missing and leaves them, removes the receipt, then empty parent folders inside the prefix only.
  - CLI: `cforge install [--prefix <dir>] [--force]` (project in the current folder, release by default), `cforge uninstall <name> [--prefix <dir>]`.
- The receipt is written last, via temp + rename.

- [ ] **Step 1: Failing tests (unit):** `install_copies_programs_libraries_and_headers_under_the_prefix`, `install_refuses_to_overwrite_a_file_it_did_not_install_and_names_it`, `force_replaces_it`, `install_refuses_when_a_parent_folder_is_a_symlink_and_when_the_target_is_one` (unix), `reinstall_over_its_own_files_works`, `a_killed_copy_leaves_no_partial_file_at_the_final_path` (simulate by a failing second file: first file's temp removed, no receipt), `receipt_is_written_last_and_lists_hashes`, `uninstall_removes_matching_files_and_empty_folders`, `uninstall_leaves_a_modified_file_and_says_so`, `uninstall_unknown_name_fails`, `names_with_path_characters_are_refused`.
- [ ] **Step 2: Run** → FAIL.
- [ ] **Step 3: Implement.** Remove `install` from the "not available yet" list; update the later-stages test to expect only `bindings`.
- [ ] **Step 4: CLI tests + `#[ignore]` e2e:** `install_then_run_from_the_prefix`, `uninstall_removes_it`, `install_never_touches_files_outside_the_prefix`.
- [ ] **Step 5: Gates, mutation checks (the receipt-membership check and symlink check), commit** `feat(packaging): install and uninstall a project`.

### Task 3: `install` from source

**Files:** Modify `src/install.rs`, `src/main.rs`, `tests/packaging.rs`.

**Interfaces:**
- Consumes: `deps::{Cache, resolve_one(cache, &Dependency, &mut Lock, refresh=false, direct=true) -> Fetched{dir,locked,previous}}`, `deps::prepare_build`-style build of a library's own dependencies via `deps::build::build_all`, `exec::build_manifest`, `package::shipped`, `install::install_files`, `parse_add`-style source arguments (reuse `depcmd::parse_add` by calling it with a placeholder name `_` or factor its source part into `depcmd::parse_source(args) -> Result<Source, String>`; prefer the factoring).
- Produces: `pub fn install_source(cache: &Cache, prefix: &Path, source: Source, bin: Option<&str>, force: bool) -> Result<Receipt, String>`.
  Steps: resolve and verify the archive (Locked entry hash printed: "Installing <name> <version> (sha256 …)"); load the extracted folder's `cforge.toml` with `manifest::load` (so its folder/name validation applies); refuse unless `kind = "bin"`; ignore its `[toolchain]` pin (use the machine's compiler, like dependencies do); build its own libraries with `deps::build::build_all`; build in release mode into `build-<key>` inside the extracted source (guarded by the same OS file lock as library builds); select programs (`--bin name` picks one); `install_files`; receipt `source` = the display URL/tag, `hash` = archive hash.

- [ ] **Step 1: Failing tests (unit, local server + real compiler where needed, skipped without `cc`):** `installs_a_program_from_a_url_archive_and_records_the_hash`, `a_library_project_is_refused_with_a_hint_to_use_add`, `a_wrong_sha256_is_refused_and_nothing_is_installed`, `a_tag_that_serves_new_bytes_installs_the_new_bytes_and_the_receipt_hash_changes` (github_base test hook), `its_toolchain_pin_is_ignored`, `bin_flag_selects_one_program`, `a_dependency_of_the_program_on_an_internal_host_is_refused`, `url_without_sha256_is_a_usage_error`, `http_to_a_remote_host_is_refused`.
- [ ] **Step 2: Run** → FAIL. **Step 3: Implement.** **Step 4: `#[ignore]` e2e** in `tests/packaging.rs` with the local server: `install_from_url_then_uninstall`, `install_from_source_twice_is_cached` (second run downloads nothing).
- [ ] **Step 5: Gates, mutation checks (kind check, hash print), commit** `feat(packaging): install a program from source`.

### Task 4: `doctor`

**Files:** Modify `src/doctor.rs`, `src/main.rs` (exit code), `tests/packaging.rs`.

**Interfaces:**
- Produces: `pub struct Finding { level: Level /*Ok|Warn|Problem*/, name: String, detail: String }`, `pub fn checks(root: &Path, cache: &Cache, prefix: &Path) -> Vec<Finding>` (pure enough to unit test), `pub fn run()` prints them and exits 1 if any `Problem`.
- Checks: existing compiler/standard probes (keep wording); `ar` present (Problem); cache folder exists-or-creatable and writable (Problem), its size (Ok detail); `cforge.lock` covers the manifest (Warn "run cforge lock"); every dependency's source is in the cache (Warn "run cforge sync"); system dependencies are found (Problem naming the install hint from `deps::system`); `git` present (Warn, only matters for `--git`); the install prefix `bin` on `PATH` (Warn); no `cforge.toml` → Warn as today.

- [ ] **Step 1: Failing tests:** `a_clean_project_has_no_problems`, `a_missing_ar_is_a_problem` (injectable lookup), `an_out_of_date_lock_is_a_warning_naming_cforge_lock`, `an_uncached_dependency_is_a_warning_naming_cforge_sync`, `a_missing_system_library_is_a_problem_with_a_hint`, `an_unwritable_cache_is_a_problem`, `prefix_bin_not_on_path_is_a_warning`, CLI: `doctor_exits_1_on_a_problem_and_0_on_warnings`.
- [ ] **Step 2–4:** run (FAIL), implement, run (PASS). **Step 5: gates, commit** `feat(doctor): check ar, cache, lock, dependencies, PATH`.

### Task 5: `fmt`, `lint`, `compdb`

**Files:** Modify `src/codetools.rs`, `src/main.rs`, `tests/packaging.rs`.

**Interfaces:**
- `compdb`/`lint` plan with libraries: new `pub fn plan_with_libraries(root, &Manifest, &Options, cache, policy) -> Result<Plan, String>` in `engine::exec` or `codetools` that locks (`deps::lock_for_build`, `Policy::from_flags()`), builds nothing, and passes each library's include folders to the planner using the cached source folders (`Built` with only `include_dirs`/`system_flags`; archives empty). Libraries not cached → one line "run cforge sync" and plan without them.
- `fmt [--check] [paths...]`: default paths = project `src`, `include`, `tests` (never the cache or `build`); `--check` runs `clang-format --dry-run -Werror` and exits 1 on differences.
- `lint [paths...]`: writes `compile_commands.json` into the build folder (not the project root) and runs `clang-tidy -p <build folder>`.
- Missing tool: one line with the install hint; no automatic package-manager install.

- [ ] **Step 1: Failing tests:** `compile_commands_include_library_headers_as_isystem` (local server, no compiler), `fmt_check_exits_1_when_a_file_would_change` (skipped without `clang-format`), `fmt_default_paths_skip_the_build_and_cache_folders`, `lint_writes_the_database_into_the_build_folder`, `missing_tool_prints_a_hint_and_exits_1`.
- [ ] **Step 2–4:** FAIL, implement, PASS. **Step 5:** gates, commit `feat(tools): library-aware compdb, fmt --check, lint -p`.

### Task 6: CMake cleanup, docs, CI, final gates

**Files:** Modify `README.md`, `MANUAL.md`, `CHANGELOG.md`, `CONTRIBUTING.md`, `.github/workflows/ci.yml`, comments/helpers found by `grep -rni cmake src` (keep `migrate`'s detection of old projects and its messages).

- [ ] **Step 1: Failing test:** `no_cmake_wording_outside_migrate` in `tests/packaging.rs`: scans `src/**/*.rs` except `migrate.rs` and the one `build.rs` hint for `cmake` case-insensitively; expected FAIL listing the files.
- [ ] **Step 2: Clean** each hit (rename `resolve_binary` doc "cmake should invoke" → "the build runs", etc.), delete dead code the cleanup exposes.
- [ ] **Step 3: Docs:** README ("Not here yet" section removed; Package/Install sections), MANUAL command reference (`package`, `install`, `uninstall`, `doctor` checks, `fmt --check`, receipts, prefix defaults, safety rules), CHANGELOG, CONTRIBUTING (module map, `tests/packaging.rs`), CI step `cargo test --locked --test packaging -- --ignored --test-threads=1`.
- [ ] **Step 4: Final gates:** `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo test --locked`, `cargo test --locked --test scaffold_and_build -- --ignored --test-threads=1`, `cargo test --locked --test libraries -- --ignored --test-threads=1`, `cargo test --locked --test packaging -- --ignored --test-threads=1`, `cargo +1.89.0 check --all-targets --locked`, `cargo audit --deny warnings`. All pass.
- [ ] **Step 5: Commit** `docs, ci and cleanup for stage 3`.
