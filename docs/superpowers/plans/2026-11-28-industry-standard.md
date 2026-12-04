# Faster Builds, Standard Layout and Names Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make cforge faster, with standard names and a standard project layout, without breaking existing commands.

**Architecture:** Changes stay inside the current modules. Old names are converted to new ones where they're parsed, so the rest of the code only knows the new ones. A hash file in each build-mode folder decides whether CMake setup runs again.

**Tech Stack:** Rust 2021 (MSRV 1.85), CMake 3.16+.

**Spec:** `docs/superpowers/specs/2026-11-28-industry-standard-design.md`

## Global Constraints
- No new dependencies. `Cargo.lock` is unchanged.
- Every old command, template name and `--profile` value still works, with no warning.
- CMake 3.16 is the floor.
- Existing projects' `CMakeLists.txt` is never rewritten by these changes.
- Each task ends with `cargo test`, `cargo clippy --all-targets --locked -- -D warnings` and `cargo fmt --check` passing, then a commit on branch `industry-standard`. No push or merge.

- Compiler order: `toolchain.txt`, `CC`/`CXX`, then Clang on macOS and GCC elsewhere.

## Review Focus
1. Mode, compiler or `PKG_CONFIG_PATH` changes after a build: setup reruns (Task 3).
2. `CMakeCache.txt` is deleted but the hash file remains: setup reruns (Task 3).
3. Setup fails: no hash is saved, so the next build retries (Task 3).
4. `x_test` exists under both `src/` and `tests/`: cforge stops with a message naming both paths, before CMake reports a duplicate target (Task 4).
5. `cforge run app -- --release`: the program gets `--release`, and cforge stays in debug (Task 2).

---

### Task 1: Names

**Files:** Modify `src/main.rs`, `src/templates/mod.rs`, `src/templates/rust.rs`; test in the same files.

**Interfaces — Produces:**
- `templates::TEMPLATES = ["console-app","library","header-only-library","tested-app","network-service"]`
- `templates::canonical_template(name: &str) -> Option<&'static str>`
- `templates::validate_template(name: &str) -> &'static str` (returns the new name or exits with a usage error)
- `templates::prompt_template() -> (Option<String>, String)` (the renamed `prompt_choice`)

- [ ] **Step 1:** Capture the baseline before any code change. Build the release binary, scaffold `new-cpp-app bench --template cli` in the scratchpad, add 20 single-file programs to `src/`, then time a clean `cforge build` and a second unchanged one (3 runs each). Record the median times for Task 5.
- [ ] **Step 2:** Write the failing test.
```rust
#[test]
fn old_and_new_template_names_resolve_to_the_new_name() {
    for (old, new) in [("cli","console-app"),("lib","library"),("header-lib","header-only-library"),
                       ("test","tested-app"),("server","network-service")] {
        assert_eq!(canonical_template(old), Some(new));
        assert_eq!(canonical_template(new), Some(new));
    }
    assert_eq!(canonical_template("nope"), None);
}
```
- [ ] **Step 3:** Run `cargo test old_and_new_template`; expect a compile failure.
- [ ] **Step 4:** Implement it. Rust templates reuse `canonical_template`. Update every `match` and the `lib_type` prompt condition to the new names.
- [ ] **Step 5:** In `main.rs`, accept `"fmt" | "format"`. Keep the `new-*-app` arms. In `new`, show the template menu whenever `--template` is absent (`prompt_template` already returns none outside a terminal). Update help and examples to preferred names, with one line under help listing the old ones.
- [ ] **Step 6:** Run the checks, then commit `feat: standard template and command names`.

### Task 2: Build modes

**Files:** Modify `src/flags.rs`, `src/config.rs`, `src/build.rs`, `src/packaging.rs`, `src/codetools.rs`, `src/ffi.rs`, `src/main.rs` (help); modify `tests/scaffold_and_build.rs`.

**Interfaces — Produces:**
- `Flags::mode(&self) -> Profile` (Debug when unset)
- `Profile::dir_name(&self) -> &'static str` (`debug`, `release`, `relwithdebinfo`)
- `Config::mode_dir(&self, mode: Profile) -> PathBuf`

- [ ] **Step 1:** Write failing tests in `flags.rs` and `config.rs`.
```rust
let (f, _) = extract(&s(&["build", "--release"]));
assert_eq!(f.mode(), Profile::Release);
let (f, _) = extract(&s(&["build"]));
assert_eq!(f.mode(), Profile::Debug);
let (f, _) = extract(&s(&["--release", "--profile", "release", "build"]));
assert_eq!(f.mode(), Profile::Release);
assert_eq!(Config::default().mode_dir(Profile::Release), Path::new("build").join("release"));
```
- [ ] **Step 2:** Run `cargo test`; expect a compile failure.
- [ ] **Step 3:** Implement. `--release` with a different `--profile` is a `usage_error`, in either order. `--` splitting already happens first, which covers Review Focus 5.
- [ ] **Step 4:** Use `mode_dir` for build, run, test, install, package, compdb and non-`--all` clean. `clean --all` removes `build_dir()`. Always pass `-DCMAKE_BUILD_TYPE`. `compdb` passes the absolute project folder instead of `..` and creates nested folders. Error messages name the real folder and the mode.
- [ ] **Step 5:** In the generated `bindings/build.rs`, link against `<build>/<mode>`, reading Cargo's `PROFILE` variable (`release` or `debug`).
- [ ] **Step 6:** Update the custom-directory test to expect `out/debug/proj`. Add an ignored test: `build --release` creates `build/release/proj`, and `run proj --release -- greet` and `compdb` succeed.
- [ ] **Step 7:** Run the checks and `cargo test --test scaffold_and_build -- --ignored --test-threads=1`. Commit `feat: debug/release modes with separate folders`.

### Task 3: Speed

**Files:** Modify `src/build.rs`.

**Interfaces — Consumes:** `Config::mode_dir`, `sha256::hex`.
**Produces:**
- `configure_fingerprint(root: &Path, args: &[String], pkg_config_path: &str) -> String`
- `is_configured(build_dir: &Path, fingerprint: &str) -> bool` (needs `CMakeCache.txt` and a matching `.cforge-fingerprint`)
- `build_named_targets(build_dir: &Path, targets: &[String])`

- [ ] **Step 1:** Write failing tests using `resolve_tests::scratch_dir`.
```rust
let a = configure_fingerprint(&base, &args, "");
assert_eq!(a, configure_fingerprint(&base, &args, ""));
assert_ne!(a, configure_fingerprint(&base, &["-DCMAKE_BUILD_TYPE=Release".into()], ""));
assert_ne!(a, configure_fingerprint(&base, &args, "/x"));
fs::write(base.join("src/new.c"), "").unwrap();
assert_ne!(a, configure_fingerprint(&base, &args, ""));
// repeat the "changes it" assertion for a nested src file and for editing
// CMakeLists.txt, .cforge.toml, langs.txt, libs.txt and toolchain.txt
fs::write(build.join(".cforge-fingerprint"), &a).unwrap();
assert!(!is_configured(&build, &a));          // no CMakeCache.txt
fs::write(build.join("CMakeCache.txt"), "").unwrap();
assert!(is_configured(&build, &a));
assert!(!is_configured(&build, "different"));
```
- [ ] **Step 2:** Run `cargo test fingerprint`; expect a compile failure.
- [ ] **Step 3:** Implement. Hash the listed file contents and the sorted recursive paths (including `.cforge_lib` contents) under the configured source and header folders. Task 4 adds the tests folder. Delete the old hash file before running setup, and write the new one only on success. A dry run writes nothing.
- [ ] **Step 4:** Rewrite `generate_cforge_config` use so it writes only when its content changes.
- [ ] **Step 5:** Replace the per-target loop with one `cmake --build . --parallel <n> --target <all>` call, including FFI libraries. `n` is `--jobs` or `std::thread::available_parallelism()`. With no targets, skip the call, because an empty `--target` is an error. Print the `Built ...` lines after success. A failure message lists the requested targets.
- [ ] **Step 6:** Add an ignored test: build, add `src/extra.c` with a `main`, build again, and assert `build/debug/extra_c` exists. Also break `CMakeLists.txt`, assert the build fails and no hash file exists, restore it, and assert the build passes.
- [ ] **Step 7:** Run all checks including ignored tests. Commit `perf: one parallel build call; skip unchanged CMake setup`.

### Task 4: Project layout and warnings

**Files:** Modify `src/config.rs`, `src/cmake.rs`, `src/build.rs`, `src/codetools.rs`, `src/project.rs`, `src/main.rs`, `src/templates/{c,cpp,objc,objcpp}.rs`, `tests/scaffold_and_build.rs`.

**Interfaces — Produces:**
- `Paths.tests: String` (default `"tests"`; `config set tests <dir>`; shown by `config show`; written as `CFORGE_TESTS`)
- `cmake::supports_tests_dir(cmakelists: &str) -> bool` (true when it contains `CFORGE_TESTS`)

- [ ] **Step 1:** Write failing tests: the default `tests` path; `generate_cmakelists("demo")` contains `CFORGE_TESTS`, `-Wall -Wextra -Wpedantic` and `/W4`; `supports_tests_dir` is false for text without the marker; `resolve_target_in` finds `tests/demo_test/test_main.cpp` as an app target; and with `x_test` in both `src/` and `tests/` it returns `Ambiguous` with both paths.
- [ ] **Step 2:** Run `cargo test`; expect failures.
- [ ] **Step 3:** CMake: each folder under `${CFORGE_TESTS}` with sources of an enabled language becomes an executable plus `add_test`, whatever its name. Test programs aren't installed. Default `CFORGE_TESTS` to `tests` in the fallback block. Guard `CFORGE_TESTS` as empty-safe for an older `.cforge_config.cmake`.
- [ ] **Step 4:** Resolution and discovery search app folders under tests. Before building, a name found in both places exits with both paths. Add tests to the fingerprint and the format/lint roots. `init` creates `tests/` only when the CMake file supports it.
- [ ] **Step 5:** Templates: public headers go to `include/<name>/`, included as `"<name>/<file>.h"`. `tested-app` writes tests to `tests/<name>_test/` when supported, otherwise `src/<name>_test/`. Update status messages. The FFI layout is unchanged.
- [ ] **Step 6:** Update the integration tests to the new template names. Each C-family build also runs with `CFLAGS`/`CXXFLAGS`/`OBJCFLAGS`/`OBJCXXFLAGS` set to `-Werror` (`/WX` is not needed because Windows CI uses clang or gcc). Fix any template warnings. `tested-app` also runs `cforge test` and asserts that CTest ran 1 test. Add an old-layout test: a `CMakeLists.txt` without the marker plus `generate foo --template tested-app` builds and tests from `src/foo_test/`. Keep one test using an old name (`new-c-app proj --template cli`).
- [ ] **Step 7:** Run all checks including ignored tests. Commit `feat: standard layout with tests/ and compiler warnings`.

### Task 4B: Compiler choice (run after Task 2, before Task 3)

**Files:** Modify `src/platform.rs`, `src/toolchain.rs`, `src/build.rs`, `src/doctor.rs`, `src/cmake.rs`, `src/version.rs`.

**Interfaces — Produces:**
- `platform::pick_compiler(os: Os, env: Option<&str>, is_available: &dyn Fn(&str) -> Option<String>, fallback: &str) -> String`, pure; `is_available` maps a family to a real binary
- `platform::c_compiler() -> String`, `platform::cxx_compiler() -> String`

- [ ] **Step 1:** Write failing tests with a fake `is_available`: macOS gives `clang` when both exist; Linux and Windows give the real gcc (including `gcc-16`); both give `clang` without gcc; the fallback is used with neither; a non-empty env value wins on every OS.
- [ ] **Step 2:** Run `cargo test pick_compiler`; expect a compile failure.
- [ ] **Step 3:** Implement. GNU lookup is `resolve_real_gnu_compiler` (extend its range to 20). C++ uses `clang++`/`g++`/`c++` and `CXX`.
- [ ] **Step 4:** `configure_extra_args` always passes both compilers on every OS: the `toolchain.txt` pin, else the pick. Remove the multiple-compiler prompt and `prompt_index`; `ensure_compiler_selected` becomes `ensure_compiler` plus one `-v` status line. Windows install order follows the spec.
- [ ] **Step 5:** Verify on this Mac (Apple clang and gcc-16): `-vv build` passes `clang`; `CC=gcc-16 CXX=g++-16 cforge build` and `toolchain use` each build with GCC.
- [ ] **Step 6:** Run the checks, then commit `feat: pick the platform's default compiler automatically`.

### Task 5: Docs and final verification

**Files:** Modify `README.md`, `MANUAL.md`, `CHANGELOG.md`.

- [ ] **Step 1:** Update docs to preferred names, the new layout, the mode folders and `--release`, with one short table of old names. In the changelog under Unreleased, include the FFI exception: existing `bindings/build.rs` must point at `build/debug` or `build/release`, or it may fail or link a stale library.
- [ ] **Step 2:** Run every command shown in the README's "Your first project" section in the scratchpad.
- [ ] **Step 3:** Repeat the Task 1 timing with the new binary and report both sets of numbers, including any that got no better.
- [ ] **Step 4:** Run `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo test`, the ignored suite, and `git diff --stat main -- Cargo.lock` (expect no output).
- [ ] **Step 5:** Commit `docs: new names, layout and build modes`. Report that Linux and Windows are unverified until CI runs on push.
