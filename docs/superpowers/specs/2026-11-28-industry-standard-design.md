# cforge: faster builds, standard layout, standard names

## Intent
Make cforge faster and bring it up to industry standard for everyone, from
beginners to professionals: familiar names and layout, defaults that need no options.

## Goals
Faster builds; safe defaults; a standard layout for new projects; clearer command
and template names.

**Not goals:** new languages or features, new dependencies, migrating existing
projects, changing how `add` or `deps` work.
**Failure:** an existing command or script stops working.

## Approaches
1. **New names, old ones still work. Chosen.** Nothing typed today breaks; costs a
   small amount of alias code.
2. Clean break. Simpler code, but breaks existing scripts.

## 1. Speed
- One `cmake --build . --parallel <jobs> --target a b c` call for all targets,
  including FFI libraries. `<jobs>` is `--jobs`, else the CPU count.
- Skip the CMake setup step when nothing relevant changed. cforge saves a hash in
  the build folder, using the existing SHA-256 code, of: setup arguments,
  `PKG_CONFIG_PATH`, `CMakeLists.txt`, `.cforge.toml`, `langs.txt`, `libs.txt`,
  `toolchain.txt`, and the list of file paths under the source, tests and header
  folders. The list matters because old `CMakeLists.txt` files don't notice new
  source files. The hash is saved only after setup succeeds.
- Time a clean build and a no-change build before and after, and report both.

## 2. Build modes
- Debug is the default. `--release` is new. `--profile` still works.
- Output goes to `<build>/debug`, `<build>/release` or `<build>/relwithdebinfo`.
  `<build>` is still configurable.
- `build`, `run`, `test`, `install`, `package` and `compdb` use the selected
  mode's folder. So after `build --release`, packaging is `package --release`.
- `clean` cleans the selected mode. `clean --all` removes all of `<build>`.
- `compdb` passes the real project folder to CMake instead of `..`.
- **One compatibility exception:** Rust bindings already generated look in
  `build/`. Their owners must point `bindings/build.rs` at `build/debug` or
  `build/release`. Newly generated bindings follow Cargo's debug/release mode, so
  build the C++ side in the matching mode. Document this in the changelog.
  Otherwise they could silently link a stale library left in `build/`.

## Compiler choice (added at plan approval)
- cforge picks the compiler itself and no longer asks.
- Order: `toolchain.txt` (`toolchain use`), then the `CC`/`CXX` variables, then
  the platform default.
- Defaults: macOS uses Clang, even if GCC is also installed. Linux and Windows use
  real GCC, falling back to Clang if there is no GCC. Linux then falls back to
  `cc`/`c++`.
- A `gcc` that is really Clang does not count as GCC.
- With no compiler on Windows: MSYS2 users get GCC through pacman, as before.
  Otherwise cforge installs GCC (WinLibs) through winget, and installs LLVM only if
  that fails. Linux still installs the distribution's GCC toolchain.
- `doctor`, `--version` and `std` check the same compiler that builds use.

## 3. New project layout
```
src/<name>/           app or library code
include/<name>/       public headers   (#include "<name>/<file>.h")
tests/<name>_test/    tests
build/<mode>/
```
- The new `CMakeLists.txt` builds each folder under `tests/` as one test program
  and registers it with CTest. A new `tests` path setting defaults to `tests`.
- `cforge build`, `build <x>_test` and `run <x>_test` find tests there too.
- `format` and `lint` include the tests folder.
- It turns on warnings (`-Wall -Wextra -Wpedantic`, or `/W4` for MSVC), but does
  not treat them as errors. All C-family templates must build without warnings.
- If an existing `CMakeLists.txt` lacks tests-folder support, `generate` keeps
  putting tests under `src/`, so they still build.
- Single source files directly in `src/` keep working.
- The Rust FFI file layout stays the same.

## 4. Names
| Preferred | Old name, still accepted |
|---|---|
| `console-app` | `cli` |
| `library` | `lib` |
| `header-only-library` | `header-lib` |
| `tested-app` | `test` |
| `network-service` | `server` |
| `new <name> --lang <lang>` | `new-c-app`, `new-cpp-app`, `new-objc-app`, `new-objcpp-app` |
| `fmt` | `format` |
| `--release` | `--profile release` |

- The template names also apply to `generate` and `new-rust-app`.
- Help, menus, messages, README and the manual show only preferred names, apart
  from one short note listing the old ones. Old names print no warning.
- `new <name> --lang <lang>` without `--template` now shows the template menu in an
  interactive terminal, as the shortcuts do. In scripts it creates a bare project,
  as before.
- Giving both `--release` and a different `--profile` is an error.

## Checks
- Unit tests: old and new names, mode folders, and when setup is skipped or rerun
  (including after adding a source file).
- Build tests: every template under its new name with warnings treated as failures
  in the test, `cforge test` for `tested-app`, a release build, and an
  old-layout project that still builds.
- Existing tests, `cargo clippy -D warnings` and `cargo fmt --check` pass.
- Locally this verifies macOS only. Linux and Windows need CI, which runs on push.

## Left to the builder
Internal code structure, message wording, and the order of the work.
