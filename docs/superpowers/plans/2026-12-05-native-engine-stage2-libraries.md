# Native Engine Stage 2: Libraries Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** cforge fetches, verifies, builds, caches and links C/C++ libraries by itself, and manages them with `add`, `remove`, `lock`, `sync`, `update` and `tree`.

**Architecture:** A dependency is a source archive (a URL, or a GitHub tag or commit, which is also an archive URL). cforge downloads it with `ureq`, checks it against a SHA-256 in `cforge.lock`, extracts it safely into a shared cache, and builds it with the stage 1 engine as a static library into a per-compiler cache folder. The consumer's plan then adds `-isystem <dep include>` and the dependency archives to the link. System libraries are found through `.pc` files and standard folders, with no package manager.

**Tech Stack:** Rust 2021, MSRV 1.85. New crates, only these four (approved): `ureq` (rustls), `flate2`, `tar`, `zip`.

**Spec:** docs/superpowers/specs/2026-12-05-native-engine-design.md (sections 1, 2, 3, 5 "Dependencies", 6). Stage 1 plan: docs/superpowers/plans/2026-12-05-native-engine-stage1.md.

## Global Constraints

- New crates: only `ureq`, `flate2`, `tar`, `zip`. Pick versions that pass `cargo +1.85.0 check --all-targets --locked`; if the newest does not, take the newest that does and ledger a Ruling.
- No shelling out to `git`, `curl`, `tar`, `pkg-config`, or any package manager. Everything is Rust code in cforge.
- Downloads: `https` only; plain `http` only for loopback (`127.0.0.1`, `::1`, `localhost`) so tests can use a local server. Max download 256 MiB, max extracted 1 GiB, max 100000 entries, connect and read timeouts, at most 5 redirects (each redirect also `https`/loopback).
- Extraction refuses: absolute paths, `..` components, drive prefixes, symlinks, hard links, device files, and any entry that resolves outside the target folder. One leading folder shared by all entries is stripped.
- A tarball dependency needs `sha256` in `cforge.toml`. A git dependency needs `tag` or `rev` (a 40-hex commit); a branch name is refused. Git sources are GitHub only (`https://github.com/<owner>/<repo>`); other hosts use `url`.
- `cforge.lock` records for each dependency: `name`, `source` (the URL actually fetched, or `system`), `resolved` (tag, commit or `system`), `hash` (SHA-256 of the archive bytes). Every use re-checks the archive hash against the lock and refuses on mismatch.
- A fetched dependency's `cforge.toml` is untrusted: same name/folder validation as the project's; its `[toolchain]` is ignored (the consumer's compiler is used); its dependencies are followed (transitive), with a cycle check and a depth limit of 16.
- Dependency names use the project-name charset (`[A-Za-z0-9_.-]`, no leading `-`).
- Dependency headers are added with `-isystem`, so their warnings are not shown. Dependencies are built with their own declared standard, never the project's.
- The cache lives in `$CFORGE_CACHE`, else `~/.cache/cforge` (macOS: `~/Library/Caches/cforge`; Windows: `%LOCALAPPDATA%\cforge`). Cache writes go to a temp folder then `rename`, so a killed run never leaves a half-made entry.
- A build with a complete cache and a matching lock uses no network.
- Rust 2021; `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo test --locked`, and the ignored end-to-end tests stay green. macOS verified locally; Linux and Windows via CI.

## Security bar (as strict as uv's)

Beyond the constraints above, these hold and each has a test:
- Hashes are mandatory and checked on every use; there is no "skip verification" or "allow insecure" option anywhere.
- A dependency URL must not contain credentials (`user:pass@`); such a URL is refused, so secrets can never reach `cforge.toml`, `cforge.lock`, logs or errors. Error messages and `tree` print URLs without query strings.
- cforge never runs anything a dependency ships: no build scripts, no configure steps, no hooks. It only runs the compiler (and `ar`) on the dependency's sources.
- Archive entry names are also refused if they contain `:` (NTFS streams, drive letters), a Windows reserved device name (`CON`, `NUL`, `COM1`...), a trailing dot or space, a control character, or collide with another entry once case is ignored. Extracted files lose setuid, setgid and sticky bits and get mode 0644 (0755 if the archive marked them executable).
- `build`, `run`, `test` and `sync` take `--locked` (fail if the lock does not already cover the manifest, never change it) and `--frozen` (never touch the lock or the network; fail if the cache lacks anything). CI-style use needs no surprises.
- Two dependencies with the same name from different sources, or a dependency named like the project, are errors; a transitive dependency that disagrees with a direct one of the same name is an error naming both sources (no silent pick).
- Cache folders are created with owner-only permissions (0700 on Unix). A cache entry whose `.complete` marker is missing is ignored and rebuilt.
- TLS uses rustls with the bundled web PKI roots; certificate errors are never bypassed.

## Review Focus

1. A hostile archive: `../evil`, absolute path, symlink out, hard link, a huge file (tar bomb), too many entries. Expect a clear refusal and nothing written outside the cache folder.
2. A tampered or swapped archive: the lock hash no longer matches (re-downloaded content differs, or the cached archive was edited). Expect a refusal naming the dependency, never a silent rebuild with different code.
3. An offline build with a full cache and a matching lock. Expect success with no network use; with a missing cache entry, a one-line error that says what to run.
4. Two projects or two cforge processes using one cache at once, and a run killed mid-download or mid-build. Expect no corrupt entries (temp folder plus `rename`).
5. Names and graphs: a dependency with the same name as the project, two dependencies with the same name from different sources, a cycle (`a` needs `b` needs `a`), a header-only dependency, a dependency with no `cforge.toml` and no `[dependencies.<name>.build]` table. Expect a plain error or a sensible default for each.
6. Windows: `.zip` archives, `\` paths inside archives, `.lib`-less MinGW `lib<name>.a`, cache path with spaces.

---

## File Structure

- `src/manifest.rs` (modify): typed dependency entries, validation, add/remove.
- `src/lockfile.rs` (modify): lookup, upsert, remove, "is this lock current for this manifest".
- `src/deps/mod.rs` (create): `resolve`, `sync`, the `Resolved` result handed to the planner; cache paths.
- `src/deps/fetch.rs` (create): download policy, GitHub archive URL, hashing.
- `src/deps/archive.rs` (create): safe `.tar.gz` and `.zip` extraction.
- `src/deps/build.rs` (create): turns an extracted source folder into a built static library.
- `src/deps/system.rs` (create): `.pc` parsing and standard-folder lookup.
- `src/engine/plan.rs`, `src/engine/exec.rs` (modify): consume `Resolved`.
- `src/main.rs` (modify): `add`, `remove`, `lock`, `sync`, `update`, `tree`; `build`/`run`/`test` call `lock` + `sync`.
- `tests/scaffold_and_build.rs`, `tests/libraries.rs` (create): end-to-end tests with a local HTTP server.
- `README.md`, `MANUAL.md`, `CHANGELOG.md`, `Cargo.toml`, `.github/workflows/ci.yml` (modify).

---

### Task 1: Dependency entries in the manifest

**Files:**
- Modify: `src/manifest.rs`
- Test: unit tests in the same file

**Interfaces:**
- Consumes: existing `Manifest.dependencies` / `dev_dependencies: toml::Table`, `validate_names`.
- Produces:
  - `pub enum Source { Git { url: String, tag: Option<String>, rev: Option<String> }, Url { url: String, sha256: String }, System }`
  - `pub struct BuildSpec { pub sources: Vec<String>, pub include: Vec<String>, pub std: Option<String> }`
  - `pub struct Dependency { pub name: String, pub source: Source, pub build: Option<BuildSpec> }`
  - `impl Manifest { pub fn dependencies(&self) -> Result<Vec<Dependency>, String>; pub fn dev_dependencies(&self) -> Result<Vec<Dependency>, String>; pub fn add_dependency(&mut self, dev: bool, d: &Dependency); pub fn remove_dependency(&mut self, name: &str) -> bool }`
  - `load` calls `dependencies()` and `dev_dependencies()` so a bad entry fails with `cforge.toml: ...`.

- [ ] **Step 1: Write the failing tests** (names and assertions)
  - `dependency_entries_parse_all_three_kinds`: a manifest with `fmt = { git = "https://github.com/fmtlib/fmt", tag = "10.2.1" }`, `zlib = { url = "https://x.test/z.tar.gz", sha256 = "<64 hex>" }`, `sqlite3 = { system = true }` gives `Source::Git`, `Source::Url`, `Source::System`.
  - `dependency_needs_exactly_one_source`: `{}`, `{ git = .., url = .. }`, `{ system = true, git = .. }` are errors.
  - `git_dependency_needs_a_tag_or_a_40_hex_rev_and_a_github_url`: no tag and no rev, `tag` and `rev` together, `rev = "main"`, `git = "https://example.com/a/b"` are errors.
  - `url_dependency_needs_https_and_a_64_hex_sha256`: `http://example.com/..` is refused; `http://127.0.0.1:8080/..` is accepted; a short or non-hex `sha256` is refused.
  - `dependency_names_and_build_globs_are_validated`: name `-x`, `a b`, `../x` refused; `build.sources = ["../x.c"]`, `["/etc/x.c"]` refused; `build.include = [".."]` refused.
  - `add_and_remove_round_trip_through_the_file`: `add_dependency` then `save` then `load` gives the same entry; `remove_dependency` returns `true` once and `false` after.
  - `dependency_error_does_not_echo_control_characters` (error text is escaped with `{:?}`).

- [ ] **Step 2: Run to verify they fail.** Run: `cargo test --locked manifest::tests`. Expected: FAIL (items not defined).
- [ ] **Step 3: Implement the types and the functions above** in `src/manifest.rs`. Parse each `toml::Value` entry by hand (field-by-field) so errors name the dependency and the field. The `build` sub-table is `[dependencies.<name>.build]`, read from the same entry table.
- [ ] **Step 4: Run to verify they pass.** Run: `cargo test --locked manifest::tests`. Expected: PASS.
- [ ] **Step 5: Commit.** `git add src/manifest.rs && git commit -m "feat(libraries): typed dependency entries in cforge.toml"`

---

### Task 2: Lock file operations

**Files:**
- Modify: `src/lockfile.rs`

**Interfaces:**
- Consumes: `Lock`, `Locked`; `Dependency`, `Source` (Task 1).
- Produces:
  - `impl Lock { pub fn get(&self, name: &str) -> Option<&Locked>; pub fn upsert(&mut self, l: Locked); pub fn remove(&mut self, name: &str) -> bool; pub fn covers(&self, deps: &[Dependency]) -> bool }`
  - `covers` is true when every dependency has a lock entry whose `source` and `resolved` match what the manifest asks for (a `System` dependency needs `source == "system"`). Extra lock entries (transitive ones) do not matter.
  - Entries are saved sorted by name so the file is stable.

- [ ] **Step 1: Write the failing tests:** `upsert_replaces_by_name_and_save_sorts`, `remove_reports_whether_it_existed`, `covers_is_false_when_tag_or_url_changed`, `covers_is_true_with_extra_transitive_entries`, `system_dependency_is_covered_by_a_system_entry`.
- [ ] **Step 2: Run to verify they fail.** Run: `cargo test --locked lockfile::tests`. Expected: FAIL.
- [ ] **Step 3: Implement** the four methods; sort in `save`.
- [ ] **Step 4: Run to verify they pass.** Expected: PASS.
- [ ] **Step 5: Commit.** `git commit -am "feat(libraries): lock file lookup, upsert, remove, covers"`

---

### Task 3: Safe archive extraction

**Files:**
- Modify: `Cargo.toml` (add `flate2`, `tar`, `zip`)
- Create: `src/deps/mod.rs` (declares `pub mod archive;` only for now), `src/deps/archive.rs`; add `mod deps;` to `src/main.rs`

**Interfaces:**
- Produces: `pub fn extract(bytes: &[u8], dest: &Path) -> Result<(), String>`. It detects gzip-tar by the `1f 8b` magic and zip by `PK`, anything else is an error. `dest` must not exist yet; the function creates it. On any error it removes `dest` again.

- [ ] **Step 1: Write the failing tests.** Also: `refuses_colon_reserved_name_trailing_dot_and_case_collisions`, `strips_setuid_bits_and_sets_modes`. Build archives in the test itself (with the `tar` and `zip` crates, plus hand-built tar headers for the evil ones):
  - `extracts_tar_gz_and_strips_the_single_top_folder` (`lib-1.0/a.c`, `lib-1.0/inc/a.h` give `a.c`, `inc/a.h`).
  - `extracts_zip`.
  - `refuses_parent_directory_entries`, `refuses_absolute_entries`, `refuses_symlink_entries`, `refuses_hard_link_entries` (each: `Err`, `dest` does not exist afterwards, nothing created next to `dest`).
  - `refuses_more_than_the_entry_limit` and `refuses_more_than_the_size_limit` (limits are `const`s the test can lower through a `pub(crate) fn extract_with(bytes, dest, Limits)`).
  - `refuses_unknown_formats`.
- [ ] **Step 2: Run to verify they fail.** Run: `cargo test --locked deps::archive`. Expected: FAIL.
- [ ] **Step 3: Implement** with `flate2::read::GzDecoder` + `tar::Archive` (iterate entries yourself; never call `unpack` on the archive) and `zip::ZipArchive`. For each entry compute the safe relative path from `Component::Normal` parts only; write files with `File::create` under `dest`; count bytes while copying, not from headers.
- [ ] **Step 4: Run to verify they pass; then `cargo +1.85.0 check --all-targets --locked`.** Expected: PASS and OK. If a crate version fails the MSRV check, step the version down and ledger a Ruling.
- [ ] **Step 5: Commit.** `git commit -am "feat(libraries): safe tar.gz and zip extraction"`

---

### Task 4: Download policy

**Files:**
- Modify: `Cargo.toml` (add `ureq` with rustls)
- Create: `src/deps/fetch.rs`; `pub mod fetch;` in `src/deps/mod.rs`

**Interfaces:**
- Consumes: `Source` (Task 1).
- Produces:
  - `pub fn archive_url(source: &Source) -> Result<String, String>`: `Url` gives its url; `Git` with `tag` gives `https://github.com/<o>/<r>/archive/refs/tags/<tag>.tar.gz`; with `rev` gives `https://github.com/<o>/<r>/archive/<rev>.tar.gz`; a trailing `.git` or `/` on the repo is accepted.
  - `pub fn check_url(url: &str) -> Result<(), String>`: https, or http to a loopback host.
  - `pub fn download(url: &str) -> Result<Vec<u8>, String>`: applies `check_url` to the first URL and every redirect, the size limit while reading (not from `Content-Length`), timeouts, redirect limit.
  - `pub fn sha256_hex(bytes: &[u8]) -> String` (re-export of `crate::sha256::hex`).

- [ ] **Step 1: Write the failing tests** using a tiny `std::net::TcpListener` server in the test module (serves fixed bytes, optional redirect, optional endless body): `archive_url_for_github_tag_and_rev_and_dot_git`, `check_url_allows_https_and_loopback_http_only`, `download_returns_the_body`, `download_follows_a_redirect_to_loopback`, `download_refuses_a_redirect_to_plain_http_elsewhere`, `download_stops_at_the_size_limit` (limit lowered through `download_with(url, Limits)`), `download_times_out_on_a_silent_server`, `url_with_credentials_is_refused_and_errors_show_no_query_string`, `unreachable_host_error_names_the_url_and_hints_at_offline` (message says the dependency could not be downloaded and that a filled cache works offline).
- [ ] **Step 2: Run to verify they fail.** Run: `cargo test --locked deps::fetch`. Expected: FAIL.
- [ ] **Step 3: Implement** with a `ureq::Agent` built with redirects disabled so cforge follows them itself and can vet each target.
- [ ] **Step 4: Run to verify they pass; `cargo +1.85.0 check --all-targets --locked`.** Expected: PASS.
- [ ] **Step 5: Commit.** `git commit -am "feat(libraries): download with an https-only policy and limits"`

---

### Task 5: Cache, resolve and sync (sources only)

**Files:**
- Modify: `src/deps/mod.rs`
- Test: unit tests with the local server from Task 4 (move the helper to a `#[cfg(test)] pub mod testserver` in `src/deps/`)

**Interfaces:**
- Consumes: `Dependency`, `Source`, `Lock`, `Locked`, `fetch::*`, `archive::extract`.
- Produces:
  - `pub fn cache_root() -> PathBuf` (`$CFORGE_CACHE`, else the platform default in Global Constraints).
  - `pub struct Fetched { pub name: String, pub dir: PathBuf, pub locked: Locked }`
  - `pub fn lock(m: &Manifest, root: &Path, update: Option<&[String]>) -> Result<Lock, String>`: for every direct dependency (and dev dependency) that the current lock does not cover, or that is named in `update`, download, hash, store, and upsert a `Locked`. Transitive dependencies are added to the lock while building (Task 6) through `resolve_one`. Saves `cforge.lock` only if it changed.
  - `pub fn resolve_one(d: &Dependency, lock: &mut Lock, offline_ok: bool) -> Result<Fetched, String>`: if the lock has the entry and `archives/<hash>` exists, re-hash that file; match gives the extracted folder `sources/<hash>/` (extract if missing); mismatch is an error naming the dependency and both hashes. If the archive is absent, download, compare with the lock (mismatch is the same error), store.
  - Cache layout: `archives/<sha256>`, `sources/<sha256>/` (with a `.complete` file written last). Both created in a temp folder under `cache_root()/tmp/` and renamed into place; if the target already exists after the rename fails, the other writer won, so use theirs.
  - A `Url` dependency's downloaded hash must equal its manifest `sha256` (refuse otherwise, before storing).

- [ ] **Step 1: Write the failing tests:** `first_lock_downloads_and_records_the_hash`, `second_lock_uses_no_network` (server stopped), `url_dependency_with_wrong_sha256_is_refused_and_nothing_is_cached`, `cached_archive_edited_after_locking_is_refused`, `changed_tag_in_manifest_relocks_only_that_dependency`, `update_refetches_even_when_locked` (server now serves different bytes, lock changes), `interrupted_download_leaves_no_cache_entry` (server closes early), `two_threads_resolving_the_same_dependency_both_succeed`, `missing_cache_and_unreachable_network_names_the_command_to_run`.
- [ ] **Step 2: Run to verify they fail.** Run: `cargo test --locked deps::`. Expected: FAIL.
- [ ] **Step 3: Implement** as above. Use `CFORGE_CACHE` set per test to a temp folder (tests set it through a function parameter `cache_root_with(&Path)`, not the process environment, to avoid races).
- [ ] **Step 4: Run to verify they pass.** Expected: PASS.
- [ ] **Step 5: Commit.** `git commit -am "feat(libraries): cache, lock and verify dependency sources"`

---

### Task 6: Building a dependency

**Files:**
- Create: `src/deps/build.rs`; `pub mod build;` in `src/deps/mod.rs`
- Modify: `src/engine/plan.rs` (allow planning with an absolute root and a build folder name; see Interfaces)

**Interfaces:**
- Consumes: `Fetched`, `Manifest`, `BuildSpec`, `engine::exec::build`, `engine::plan::Options`, `toolchain` compiler selection.
- Produces:
  - `pub struct Built { pub name: String, pub include_dirs: Vec<PathBuf>, pub archives: Vec<PathBuf>, pub libs: Vec<String>, pub system_flags: Vec<String> }` (absolute paths).
  - `pub fn build_all(m: &Manifest, root: &Path, mode: Profile, tests: bool) -> Result<Vec<Built>, String>`: resolves direct dependencies (dev dependencies only when `tests`), then each one's own dependencies depth-first (visited set, cycle error naming the loop, depth limit 16), builds each once, returns them in link order (a dependency after the things that use it).
  - How one dependency is built: read `<dir>/cforge.toml` if present (validated like the project's, `[toolchain]` ignored, `kind = header-only` allowed); else use `[dependencies.<name>.build]` (`sources` globs relative to the dir, `include` folders, optional `std`); else if the folder has `include/` and no sources, treat it as header-only; else error saying to add a build table. A synthesized manifest has `kind = lib`, the language chosen from the sources (a mix is an error), `standard` from the spec or the language default, `paths.build = "build-<key8>"` where `key` = SHA-256 of (archive hash, compiler identity from `state::tool_identity`, mode, standard, `CFLAGS`/`CXXFLAGS`). The dependency is then built with the existing `exec::build` against the extracted folder as `root`. `include_dirs` = the dependency's `include` folder(s) (or its `build.include`). A `.complete` check is not needed: the engine's own state makes a finished build a no-op.
  - `plan.rs` change: `Options` gains nothing; instead `exec::build` already takes `root` and the manifest paths, so the only change is that `plan::plan` must accept a manifest whose `paths.build` was made by cforge (it is a plain folder name, so validation already passes). Add a test that proves it. If a source glob matches nothing, the error names the dependency and the glob.

- [ ] **Step 1: Write the failing tests** (they build tiny C libraries served from the local server, so they need a compiler; skip when none, like the stage 1 engine tests):
  - `builds_a_library_that_has_its_own_cforge_toml`, `builds_a_library_from_a_build_table_with_globs`, `header_only_dependency_produces_include_dirs_and_no_archive`, `second_build_is_a_no_op_and_shares_the_cache_between_two_projects`, `different_compiler_flags_use_a_different_build_folder`, `dependency_cforge_toml_toolchain_pin_is_ignored`, `dependency_uses_its_own_standard_not_the_projects`, `transitive_dependency_is_built_and_ordered_after_its_user`, `dependency_cycle_is_an_error_naming_the_loop`, `dependency_with_no_manifest_and_no_build_table_says_what_to_add`, `glob_matching_nothing_names_the_dependency`, `mixed_c_and_cpp_sources_in_a_dependency_is_an_error`.
- [ ] **Step 2: Run to verify they fail.** Run: `cargo test --locked deps::build`. Expected: FAIL.
- [ ] **Step 3: Implement.** Glob support: only `*` and `**`-free simple patterns (`*.c`, `src/*.c`, `dir/*`), written by hand; refuse `..` and absolute patterns.
- [ ] **Step 4: Run to verify they pass.** Expected: PASS.
- [ ] **Step 5: Commit.** `git commit -am "feat(libraries): build dependencies as cached static libraries"`

---

### Task 7: System libraries

**Files:**
- Create: `src/deps/system.rs`; `pub mod system;` in `src/deps/mod.rs`

**Interfaces:**
- Produces: `pub fn find(name: &str, search: &SearchPaths) -> Result<Built, String>` and `pub struct SearchPaths { pub pc_dirs: Vec<PathBuf>, pub lib_dirs: Vec<PathBuf>, pub include_dirs: Vec<PathBuf> }` with `SearchPaths::standard()` (`PKG_CONFIG_PATH`, `/usr/lib/pkgconfig`, `/usr/lib/<triplet>/pkgconfig` found by listing `/usr/lib/*/pkgconfig`, `/usr/share/pkgconfig`, `/usr/local/lib/pkgconfig`, `/opt/homebrew/lib/pkgconfig`, `/opt/homebrew/opt/*/lib/pkgconfig`; MSYS2 `mingw64`/`ucrt64` folders on Windows).
  - Parsing a `.pc` file: `Name`, `Cflags:` (`-I<dir>` becomes an include dir, `-D...` kept as a flag), `Libs:` (`-L<dir>`, `-l<name>`), `Requires:` followed one level deep, `${var}` substitution from `prefix`/`libdir`/`includedir` and `Name=value` lines.
  - No `.pc` file: look for `lib<name>.{a,so,dylib}` in `lib_dirs` and any header folder; found gives `libs=[name]`; not found is an error saying the library is missing and showing the platform's usual install command text (`apt install lib<name>-dev`, `brew install <name>`, `pacman -S mingw-w64-x86_64-<name>`) as text only, never run.

- [ ] **Step 1: Write the failing tests** with fake `.pc` files in a temp folder: `reads_cflags_and_libs`, `substitutes_prefix_variables`, `follows_requires_one_level`, `falls_back_to_lib_name_search`, `missing_library_error_suggests_an_install_command_without_running_it`, `pc_file_with_unterminated_variable_is_an_error_not_a_hang`, `name_with_path_characters_is_refused` (`../x`, `a/b`).
- [ ] **Step 2: Run to verify they fail.** Run: `cargo test --locked deps::system`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run to verify they pass.** Expected: PASS.
- [ ] **Step 5: Commit.** `git commit -am "feat(libraries): find system libraries without a package manager"`

---

### Task 8: Link dependencies into the project's build

**Files:**
- Modify: `src/engine/plan.rs`, `src/engine/exec.rs`, `src/deps/mod.rs`
- Test: unit tests in `plan.rs`; engine tests in `exec.rs`

**Interfaces:**
- Consumes: `deps::build::Built`, `deps::build::build_all`.
- Produces:
  - `plan::plan_with` and `plan::plan` gain a `deps: &[Built]` argument; compile steps add `-isystem <dir>` for each include dir (after `-I include`), link steps add each `archives` path as an input (so the fingerprint covers them) and `-l` for `libs`, plus `system_flags` on compile and link steps. A `kind = lib` project's own tests link the dependencies too.
  - `exec::build(root, opts, jobs)` calls `deps::build::build_all` first (with `tests = opts.tests`) and passes the result to the planner. `remove_stale` and the link-check from stage 1 are unchanged. The dependency step output is printed once ("   Building zlib (cached)" / "   Compiling dependency zlib").
  - `build` on a project whose lock does not cover the manifest runs `deps::lock` first; with no network and a missing cache it fails with the one-line error from Task 5.

- [ ] **Step 1: Write the failing tests:** `plan_adds_isystem_for_dependency_headers`, `plan_links_dependency_archives_after_project_objects`, `dependency_archive_change_relinks_the_project` (touch the archive content; state sees a changed input), `project_warnings_do_not_include_dependency_header_warnings` (end-to-end, ignored: a dependency header with an unused-parameter inline function, project builds with `-Werror`), `dev_dependencies_are_linked_only_for_tests`.
- [ ] **Step 2: Run to verify they fail.** Run: `cargo test --locked engine::`. Expected: FAIL.
- [ ] **Step 3: Implement.** Keep stage 1 behaviour byte-for-byte when `deps` is empty (existing tests must stay green with no edits).
- [ ] **Step 4: Run to verify they pass; run the whole suite.** Expected: PASS, nothing else changed.
- [ ] **Step 5: Commit.** `git commit -am "feat(libraries): projects compile against and link their dependencies"`

---

### Task 9: Commands

**Files:**
- Modify: `src/main.rs`, `src/project.rs` (or a new `src/depcmd.rs` if `main.rs` grows), `tests/scaffold_and_build.rs` (update the stage-gap test)

**Interfaces:**
- Consumes: Tasks 1, 2, 5, 6.
- Produces the command surface:
  - `cforge add <name> --git <url> (--tag <t> | --rev <sha>)`, `cforge add <name> --url <url> --sha256 <hex>`, `cforge add <name> --system`; `--dev` puts it in `[dev-dependencies]`. A bare `cforge add <name>` is a usage error that shows the three forms. After editing the manifest it runs `lock` for that dependency and prints what it recorded.
  - `cforge remove <name>`: removes from the manifest and the lock (nothing else; the cache is shared and keeps its files). Unknown name is an error.
  - `cforge lock`: resolves everything the lock does not cover. `cforge lock --upgrade` is not needed; `update` covers it.
  - `cforge sync`: fetches and builds every dependency for the current mode (`--release` honoured) so a later `build` is a no-op.
  - `cforge update [name]`: refetches and relocks all (or one) dependency.
  - `cforge tree`: prints the project, then each dependency with its source, resolved value and short hash, transitive ones indented (needs the cache; says to run `sync` if a transitive entry is not cached).
  - `build`, `run`, `test` call `lock` then the dependency build automatically (Task 8).
  - `list`, `search`, `deps` still say "gone/not available" with a hint to use `tree` / `add`.
  - Old `[dependencies]` of migrated projects: `migrate` writes `libs.txt` entries as `{ system = true }` (it already does) and now says which of them to review.

- [ ] **Step 1: Write the failing tests** (unit tests on the command functions with a temp project and the local server; CLI tests in `tests/libraries.rs`): `add_git_with_tag_edits_manifest_and_lock`, `add_url_without_sha256_is_a_usage_error_showing_the_forms`, `add_rejects_http_to_a_remote_host`, `add_dev_goes_to_dev_dependencies`, `remove_deletes_manifest_and_lock_entries`, `remove_unknown_name_fails`, `lock_after_manual_manifest_edit_fetches_the_new_dependency`, `update_changes_the_lock_when_the_tag_moved`, `tree_lists_transitive_dependencies_indented`, `sync_then_build_runs_no_dependency_steps`, `build_offline_with_full_cache_succeeds` (server stopped, `CFORGE_CACHE` set), `locked_fails_when_lock_is_out_of_date_and_never_writes_it`, `frozen_never_uses_the_network`, `same_name_from_two_sources_is_an_error_naming_both`, `dependency_named_like_the_project_is_an_error`.
- [ ] **Step 2: Run to verify they fail.** Run: `cargo test --locked`. Expected: FAIL on the new tests only.
- [ ] **Step 3: Implement** the commands; remove `add`, `remove`, `lock`, `sync`, `update` from the "not available yet" list (keep `package`, `install`, `bindings`); update `commands_for_later_stages_say_so_instead_of_failing_oddly` to use `["package", "install"]`.
- [ ] **Step 4: Run to verify they pass; run the whole suite.** Expected: PASS.
- [ ] **Step 5: Commit.** `git commit -am "feat(libraries): add, remove, lock, sync, update and tree"`

---

### Task 10: End to end, docs, CI

**Files:**
- Create: `tests/libraries.rs`
- Modify: `README.md`, `MANUAL.md`, `CHANGELOG.md`, `CONTRIBUTING.md`, `Cargo.toml` (description/keywords only if needed), `.github/workflows/ci.yml`

- [ ] **Step 1: Write the end-to-end tests** (`#[ignore]`, they build with a real compiler and use a local HTTP server and a temp `CFORGE_CACHE`): `c_project_uses_a_tarball_library_with_a_build_table`, `cpp_project_uses_a_header_only_library`, `library_with_its_own_cforge_toml_and_a_transitive_dependency`, `tampered_server_content_is_refused_after_locking`, `hostile_archive_is_refused_and_nothing_is_written_outside_the_cache`, `second_project_reuses_the_built_library` (output shows no dependency compile), `system_library_dependency_links_libm` (`add m --system` or a `.pc` fixture on `PKG_CONFIG_PATH`), `windows_zip_archive_works` (runs everywhere, zip built in the test).
- [ ] **Step 2: Run them.** Run: `cargo test --locked --test libraries -- --ignored --test-threads=1`. Expected: PASS (fix engine bugs found here under TDD, each with its own failing test first).
- [ ] **Step 3: Docs.** README: a "Libraries" section (the three forms of `add`, `lock`/`sync`/`update`/`tree`, the cache location and `CFORGE_CACHE`, system libraries, what is not supported: configure-time generated headers). MANUAL: manifest `[dependencies]` and `[dependencies.<name>.build]` reference, lock file meaning, the security rules (https only, hashes, extraction limits). CHANGELOG: new entries. CONTRIBUTING: how the local test server works. Remove "libraries are the next stage" wording everywhere.
- [ ] **Step 4: CI.** Add `cargo test --locked --test libraries -- --ignored --test-threads=1` to the build job; no network needed.
- [ ] **Step 5: Final gates.** Run: `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo test --locked`, `cargo test --locked --test scaffold_and_build -- --ignored --test-threads=1`, `cargo test --locked --test libraries -- --ignored --test-threads=1`, `cargo +1.85.0 check --all-targets --locked`, `cargo audit --deny warnings`. Expected: all pass.
- [ ] **Step 6: Commit.** `git add -A && git commit -m "docs, ci and end-to-end tests for libraries"`
