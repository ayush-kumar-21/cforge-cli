# cforge Manual

Complete reference for `cforge`. For installation and a first-project
walkthrough, see the [README](README.md).

Every command is also documented in the tool itself:

```sh
cforge --help              # full command list
cforge <command> -h        # detailed help for one command
cforge toolchain use -h    # subcommands have their own help too
```

---

## Contents

- [Concepts](#concepts)
- [Project files](#project-files)
- [cforge.toml](#cforgetoml)
- [How a project is built](#how-a-project-is-built)
- [Global options](#global-options)
- [Command reference](#command-reference)
- [Templates](#templates)
- [Recipes](#recipes)
- [Troubleshooting](#troubleshooting)

---

## Concepts

**cforge is one program.** It runs your system's C or C++ compiler directly,
works out which files need rebuilding, compiles them in parallel, and links.
It does not use CMake, Make, Ninja or a package manager.

**One manifest, one lock file.** `cforge.toml` describes the project and
`cforge.lock` records the exact versions of libraries. cforge edits both through
commands, so you rarely open them. Commit both.

**Convention over configuration.** Sources go in `src/`, public headers in
`include/`, test programs in `tests/`. Nothing needs registering.

**One language per project.** C or C++ for now. More languages are planned.

**Missing tools install themselves.** If there is no C/C++ compiler, cforge
installs one the first time a command needs it.

---

## Project files

```
myapp/
  cforge.toml        the manifest
  cforge.lock        the lock file (generated)
  src/               sources; src/bin/ holds extra programs
  include/           public headers, included as "name/file.h"
  tests/<name>/      one test program per folder
  build/<mode>/      output: debug, release or relwithdebinfo
```

Inside `build/<mode>/`: `obj/` holds object files and their header lists, and
`.cforge-state` records what was built, so unchanged files are skipped. All of
it is safe to delete.

---

## cforge.toml

```toml
[project]
name = "hello"          # letters, digits, '_', '-' and '.'
version = "0.1.0"
language = "cpp"        # c | cpp
standard = "c++17"      # see 'Language standard'
kind = "bin"            # bin | lib | header-only

[toolchain]             # optional; written by 'cforge toolchain use'
c = "gcc"
cxx = "clang++"

[paths]                 # folders, relative to the project; these are the defaults
src = "src"
include = "include"
tests = "tests"
build = "build"

[link]                  # optional system libraries, added as -l<name> when linking
libs = ["m"]            # every platform
windows = ["ws2_32"]    # Windows only

[dependencies]          # libraries (next stage)
[dev-dependencies]
```

`[paths]` entries must be plain folder names inside the project: no `..`, no
absolute paths, no leading `-`. A `cforge.toml` that breaks this is refused
with a message naming the file and the problem.

### Language standard

| Language | Values | Default |
|---|---|---|
| C | `c89` `c99` `c11` `c17` `c23` | `c17` |
| C++ | `c++11` `c++14` `c++17` `c++20` `c++23` | `c++17` |

Set it with `--std` on `new`/`init`, change it with `cforge std <value>`, or
override it for one run with `cforge build --std <value>`. A compiler too old
for a value fails with its own message; `cforge std list` shows which values
your compiler accepts.

---

## How a project is built

- **Programs.** With `kind = "bin"`, every file under `src/` (except `src/bin/`)
  is linked into one program named after the project. `src/bin/<name>.c` or a
  folder `src/bin/<name>/` makes another program, linked from its own files
  only (plus the library, for `kind = "lib"`).
- **Libraries.** With `kind = "lib"`, the same files become a static library
  `build/<mode>/lib<name>.a`.
- **Header-only.** Nothing is compiled from `src/`; examples go in `src/bin/`.
- **Tests.** Each folder under `tests/` is one program: its files plus the
  project's code. For `kind = "bin"`, files named `main.*` in `src/` are left
  out so the test can bring its own `main`. A test passes when it exits 0.
- **Flags.** `-std=<standard> -Wall -Wextra -Wpedantic -I include`, plus `-O0 -g`
  (debug), `-O2 -DNDEBUG` (release) or `-O2 -g -DNDEBUG` (relwithdebinfo).
  `CFLAGS` / `CXXFLAGS` from the environment are added to compiling and linking.
  `CC` / `CXX` may include arguments, such as `ccache cc`.
- **Up to date.** For every step cforge records a hash of the command line, the
  inputs, the headers the compiler reported (`-MMD`), the compiler program itself (so
  an upgraded compiler rebuilds), and the output. Changing
  one header rebuilds only the files that include it; an output damaged by an
  interrupted build is rebuilt.
- **Compiler.** The `[toolchain]` pin, else `CC`/`CXX`, else GCC (Clang on
  macOS). A pin must be a compiler name or a path outside the project, with no
  arguments. MSVC (`cl`) is not supported yet.

---

## Global options

Recognized anywhere on the command line, before or after the command word.

| Option | Effect |
|---|---|
| `-h`, `--help` | Show help. Alone: the global screen. After a command: that command's help |
| `-V`, `--version` | Print the version (`--verbose` adds compiler/platform info) |
| `-v`, `--verbose` | Verbose output. `-vv` also echoes every command cforge runs |
| `-q`, `--quiet` | Suppress cforge's own status messages. Compiler errors still show |
| `--release` | Optimized build. The default is debug |
| `--profile <name>` | `debug`, `release` or `relwithdebinfo`. Can't contradict `--release` |
| `--std <value>` | Language standard for this run (or for `new`/`init`) |
| `--jobs <n>` | Parallel build jobs. The default is all CPU cores |
| `--no-color` | Disable ANSI color. `NO_COLOR` in the environment does the same |
| `--dry-run` | Print what would happen without doing it |

---

## Command reference

### Project setup

**`cforge new <name> [--lang c|cpp] [--std <v>] [--template <t>] [--git]`**
Creates `<name>/` with `cforge.toml`, `cforge.lock`, `src/` and `include/`. In a
terminal, a missing `--lang` or `--template` shows a menu; in a script the
defaults are `cpp` and no template. `--git` also runs `git init` and writes a
`.gitignore` for the build folder; without it, no repository is created. Inside
an existing repository `--git` does nothing. The shortcuts `new-c-app` and
`new-cpp-app` still work.

**`cforge init [--lang c|cpp] [--std <v>] [--git]`**
Starts a project in the current folder. The language comes from the sources in
`src/` when they are all one language. An existing `cforge.toml` is never
overwritten.

**`cforge migrate`**
Converts a project made by an older cforge (`langs.txt`, `libs.txt`,
`toolchain.txt`, `.cforge.toml`, a generated `CMakeLists.txt`). It writes
`cforge.toml` and `cforge.lock`, prints notes about anything that now works
differently, and lists the old files you can delete; it deletes nothing. It
stops, changing nothing, for a hand-written `CMakeLists.txt`, for Objective-C,
and when `langs.txt` names two languages.

**`cforge info`** shows the project: language, standard, kind, compiler,
folders, libraries.

### Build and run

**`cforge build [target...]`** builds every program, library and test. Naming
targets checks that they exist. Output goes to `build/<mode>/`.

**`cforge run <target> [-- <args>...]`** builds, then runs a program. Arguments
after `--` go to it, and its exit code becomes cforge's. A test program runs by
its folder name.

**`cforge test [filter]`** builds and runs the test programs, printing
`PASS name` or `FAIL name (exit N)`; the exit code is 1 if any failed.

**`cforge clean [--all]`** removes `build/<mode>/` for the selected mode.
`--all` removes the whole build folder. It only deletes folders cforge made, and
refuses a build folder that is a link leaving the project.

**`cforge install`, `cforge package`, `cforge compdb`**: `compdb` writes
`compile_commands.json`. `install` and `package` are not available yet.

### Language standard

**`cforge std <value>`** sets `standard` in `cforge.toml`. **`cforge std list`**
shows the values and whether the compiler supports each. The older form
`cforge std set cxx 20` still works.

### Toolchain

**`cforge doctor`** checks the compilers and that the project's standard is
supported. **`cforge toolchain list`** shows detected compilers and the pin.
**`cforge toolchain install <lang> [--compiler gcc|clang|mingw] [--version <v>]`**
installs one. **`cforge toolchain use <lang> <compiler>`** pins it in
`cforge.toml` (`<lang>` is `c` or `cpp`). **`cforge toolchain default`** removes
the pin. **`cforge toolchain remove <compiler>`** uninstalls one and refuses
while it is still pinned.

### Code tools

**`cforge generate <name>`** creates an empty `src/<name>.c` or `.cpp`.
**`cforge fmt [path...]`** runs `clang-format -i`, and **`cforge lint [path...]`**
runs `clang-tidy`, over `src`, `include` and `tests` by default (`format` is the
older name for `fmt`).

### Tool management

**`cforge self-update`** updates cforge. **`cforge self-uninstall`** removes
cforge and its PATH entry; your projects are untouched.

### Not available yet

`add`, `remove`, `lock`, `sync`, `update`, `install` and `package` print
"not available yet". Objective-C, Objective-C++, `new-rust-app` and `bindings`
were removed for now. `lang` and `config` are gone: the language and folders live
in `cforge.toml`.

---

## Templates

`cforge new <name> --template <t>`, in C or C++:

| Template | Kind | You get |
|---|---|---|
| `console-app` | bin | A command-line app with a small command dispatcher |
| `library` | lib | A static library with a public header in `include/<name>/` |
| `header-only-library` | header-only | A header-only library and an example in `src/bin/<name>_example/` |
| `tested-app` | bin | An app and a test program in `tests/<name>_test/` |
| `network-service` | bin | A minimal TCP echo server (`run <name> -- 8080`) |

All build without warnings and need no libraries. Older names `cli`, `lib`,
`header-lib`, `test`, `server` still work. `--lib-type static` is accepted;
`shared` is not supported yet.

---

## Recipes

```sh
cforge new app --lang c --std c11 --git     # a C11 project in a git repo
cforge build --release && build/release/app # optimized build
cforge test --release                       # tests keep assert() on in release
cforge toolchain use cpp clang++            # use Clang for this project
cforge std c++23                            # move to a newer standard
cforge migrate                              # move an older project over
```

---

## Troubleshooting

| Symptom | Try this |
|---|---|
| `no cforge.toml` | `cforge init` here, or `cforge migrate` for an older project |
| `... is a C++ file but this project's language is c` | A project has one language; rename the file or change `language` |
| `a hand-written CMakeLists.txt` | cforge no longer builds CMake projects; start a cforge project and move the sources over |
| `... resolves outside the project` | The build folder is a link leaving the project; point `[paths] build` at a real folder |
| `[toolchain] pins ..., which isn't allowed` | Use a compiler name or an absolute path outside the project, no arguments |
| Standard not supported | `cforge std list`, then `cforge std <lower value>` or upgrade the compiler |
| Stale or confusing build errors | `cforge clean --all`, then `cforge build` |
| Editor sees no include paths | `cforge compdb` |

Add `-vv` to any command to echo every compiler command.
