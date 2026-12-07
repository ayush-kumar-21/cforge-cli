# cforge

**One tool that builds your C and C++ projects, the way `uv` does for Python.**

Create a project, build it, run it, test it. cforge is a single program: it runs
your system's compiler itself, rebuilds only what changed, and keeps a small
`cforge.toml` and a `cforge.lock` next to your code. There is no CMake, no
Makefile, and nothing to configure first.

```sh
cforge new myapp --lang cpp --template console-app
cd myapp
cforge build
cforge run myapp
```

---

## Contents

- [Requirements](#requirements)
- [Install](#install)
- [Your first project](#your-first-project)
- [cforge.toml](#cforgetoml)
- [Everyday commands](#everyday-commands)
- [Project templates](#project-templates)
- [Language standard](#language-standard)
- [Libraries](#libraries)
- [Package and install](#package-and-install)
- [Git](#git)
- [Moving an older project](#moving-an-older-project)
- [Updating and uninstalling](#updating-and-uninstalling)
- [Troubleshooting](#troubleshooting)
- [Platform notes](#platform-notes)

---

## Requirements

**Nothing but a terminal.** If your machine has no C/C++ compiler, cforge
installs one the first time a command needs it.

| Platform | Support |
|---|---|
| macOS (Apple Silicon & Intel) | Yes |
| Linux (any distro) | Yes |
| Windows 10/11 | Yes, as a native binary; no WSL or MSYS2 needed |

**Languages:** C and C++. More languages are planned; Objective-C, Objective-C++
and the Rust starter from older versions are not in this one.

**Not here yet:** code signing for installers
(`.deb`, `.rpm`, `.msi`).

---

## Install

Pick your platform and run one command.

**macOS / Linux**

```sh
curl -fsSL https://raw.githubusercontent.com/ayush-kumar-21/cforge-cli/main/install.sh | sh
```

**Windows** — open PowerShell and run:

```powershell
irm https://raw.githubusercontent.com/ayush-kumar-21/cforge-cli/main/install.ps1 | iex
```

Both commands download a ready-to-run `cforge` binary and add it to your PATH.
No Rust toolchain and no compiling required.

**Then open a new terminal window** so the PATH change takes effect, and check
that it worked:

```sh
cforge --version
cforge --help      # the full command list
```

> **Building from source**: if your platform/CPU combination has no prebuilt
> binary (Linux on ARM, for example), clone this repository and run
> `cargo build --release`. That path does require Rust installed.

---

## Your first project

```sh
cforge new hello --lang cpp --template console-app
cd hello
cforge build          # compiles in parallel, only what changed
cforge run hello -- greet World
cforge test           # runs every program under tests/
```

You get this:

```
hello/
  cforge.toml        the project: name, language, standard, kind
  cforge.lock        exact versions of libraries (empty until you add some)
  src/hello/         your code
  include/           public headers
  tests/             one folder per test program
  benches/           one folder per benchmark program (optional)
  build/debug/       output (build/release with --release)
```

Names: the project keeps the name you type (`my-app` is fine), while folders,
files and code inside use snake_case (`src/my_app/`, `namespace my_app`).

Already have a folder of source files? `cd` into it and run `cforge init`.

---

## cforge.toml

```toml
[project]
name = "hello"
version = "0.1.0"
language = "cpp"        # c | cpp
standard = "c++17"
kind = "bin"            # bin | lib | header-only

[toolchain]             # optional: c = "gcc", cxx = "clang++", or managed = "zig@0.17.1"

[paths]                 # the defaults; change a folder name here
src = "src"
include = "include"
tests = "tests"
build = "build"

[dependencies]          # libraries, see "Libraries" below
```

How a project is built:

- `kind = "bin"`: everything under `src/` is one program named after the
  project. `src/bin/<name>.c` (or a folder `src/bin/<name>/`) makes extra
  programs.
- `kind = "lib"`: everything under `src/` becomes a static library.
- `kind = "header-only"`: nothing to compile; examples go in `src/bin/`.
- Each folder under `tests/` is one test program. A test passes when it exits
  with 0. Files named `main.*` in `src/` are left out when linking tests, so a
  test can have its own `main`.

---

## Everyday commands

| Command | What it does |
|---|---|
| `cforge new <name>` / `cforge init` | Create a project folder / start one in the current folder |
| `cforge build [--release]` | Build everything (debug by default) |
| `cforge build --target <triple>` | Cross-compile with the managed zig, e.g. `x86_64-linux-gnu`, `aarch64-macos`, `x86_64-windows-gnu` |
| `cforge run <target> [-- args]` | Build and run a program |
| `cforge test [filter]` | Build and run the test programs in `tests/` |
| `cforge bench [filter]` | Build (release) and run the programs in `benches/` |
| `cforge check` | Compile every source without linking, to find errors fast |
| `cforge watch [command]` | Run `build`, `check`, `test`, `bench` or `lint` again whenever a file changes |
| `cforge clean [--all]` | Remove this mode's output (`--all`: every mode) |
| `cforge std <value>` | Set the language standard |
| `cforge toolchain use <lang> <compiler>` | Pin the compiler for this project |
| `cforge toolchain use zig [--scope shared\|isolated\|global]` | Build with a compiler cforge downloads itself (see below) |
| `cforge doctor` | Check the compiler, tools and the project |
| `cforge info` | Show the project |

Libraries, packaging and code tools:

| Command | What it does |
|---|---|
| `cforge add` / `remove` / `lock` / `sync` / `update` / `tree` / `search` | Manage libraries (see [Libraries](#libraries)) |
| `cforge outdated` | Tag-pinned git libraries that have a newer release |
| `cforge package` / `install` / `uninstall` | Archive, install and remove (see [Package and install](#package-and-install)) |
| `cforge publish [--tag t] [--public]` | Package and upload to a GitHub release (a draft unless `--public`; needs `gh`) |
| `cforge fmt [--check]` / `cforge lint` | clang-format / clang-tidy over your sources |
| `cforge compdb` | Write `compile_commands.json` for editors |
| `cforge doc` | HTML documentation in `build/doc` (needs Doxygen) |

`cforge --help` lists everything; `cforge <command> -h` explains one command.

**Speed:** cforge asks the compiler which headers each file uses, so editing one
header rebuilds only the files that include it. On a 14-core Mac, a clean build
of a 22-file C++ project takes about 0.75 s (4.9 s on one core) and a build with
nothing changed takes 0.02 s.

---

## Project templates

`cforge new <name> --template <t>` writes a small, working starter program, in
C or C++. All of them build without warnings and need no libraries.

| Template | You get |
|---|---|
| `console-app` | A command-line app with a tiny command dispatcher |
| `library` | A static library with a public header in `include/` |
| `header-only-library` | A header-only library and an example program |
| `tested-app` | An app and a test program in `tests/` |
| `network-service` | A minimal TCP echo server |

Run `cforge new <name>` in a terminal without `--lang` or `--template` and cforge
shows a menu. In a script it uses C++ and no template.

Generated code follows common conventions: snake_case folders, files and
functions, C++ headers as `.hpp` with the API in a namespace named after the
project, C headers as `.h` with a project prefix. `cforge generate <name>` makes
an empty `src/<name>.c` or `.cpp` the same way.

---

## Language standard

```sh
cforge new app --lang cpp --std c++20   # choose it when you create the project
cforge std c++23                        # change it later (written to cforge.toml)
cforge build --std c++14                # for this one build only
cforge std list                         # which ones your compiler supports
```

C: `c89 c99 c11 c17 c23`. C++: `c++11 c++14 c++17 c++20 c++23`. Without a choice,
projects use `c17` or `c++17`.

---

## Git

`new` and `init` do not create a git repository. Ask for one with `--git`:

```sh
cforge new app --git
```

That runs `git init` and writes a `.gitignore` that lists the build folder. Inside an
existing repository it does nothing, so you never get one repository nested in
another.

---

## Moving an older project

Projects made by an older cforge (with `langs.txt`, `libs.txt` and a generated
`CMakeLists.txt`) are converted with:

```sh
cforge migrate
```

It writes `cforge.toml` and `cforge.lock`, tells you anything that now works
differently (for example, every file in `src/` is one program; use `src/bin/`
for more), and lists the old files you can delete. It deletes nothing itself.
A hand-written `CMakeLists.txt` can't be converted, and cforge no longer builds
CMake projects.

---

## Updating and uninstalling

```sh
cforge self-update       # update to the latest release
cforge self-uninstall    # remove cforge and its PATH entry
```

Uninstalling removes only the tool. Projects you built with it are untouched.

If cforge itself is broken and `self-uninstall` will not run, use the uninstall
script directly from a clone of this repository: `./uninstall.sh` on
macOS/Linux, `.\uninstall.ps1` on Windows.

---

### System packages

```sh
cforge package --format deb     # build/package/<name>_<version>_<arch>.deb
cforge package --format rpm     # build/package/<name>-<version>-1.<arch>.rpm
```

Run on Linux. cforge writes both formats itself, so neither `dpkg` nor `rpmbuild`
is needed. Programs install to `/usr/bin`, libraries to `/usr/lib`, headers to
`/usr/include`, LICENSE and README to `/usr/share/doc/<name>`. Describe the
package in `cforge.toml`:

```toml
[project]
description = "One line about it"
maintainer = "Your Name <you@example.org>"
license = "MIT"
```

The same inputs give the same bytes. The `.rpm` is unsigned and needs rpm 4.14
(2017) or newer.

On Windows, `cforge package --format msi` writes `build/package/<name>-<version>.msi`
the same way (no WiX, no SDK): it installs per machine under
`C:\Program Files\<name>\` as `bin\`, `lib\`, `include\` and `doc\`, and
`msiexec /x` removes it. If it ships programs, `bin\` is added to the machine
`PATH` (and taken off again on uninstall). A newer package replaces an older
one of the same project; installing an older one over a newer one is refused.
The version must be numbers like `1.2.3`, and the text fields plain ASCII. It
is not code-signed.

### Shared libraries

```sh
cforge new mylib --lang c --template library --lib-type shared   # or kind = "shared"
cforge build        # build/debug/libmylib.so | libmylib.dylib | mylib.dll
```

`cforge package` and `install` put it in `lib/` (a Windows `.dll` goes in `bin/`
next to the programs that load it). A project that depends on a shared library
links it statically, the way cforge links every library. Its tests link the
library's own objects, so they run without a library path.

### Building for another system

```sh
cforge build --release --target x86_64-linux-gnu     # ELF
cforge build --release --target x86_64-windows-gnu   # app.exe
cforge build --release --target aarch64-macos        # Mach-O
```

The managed zig does the work (fetched on first use), so one machine builds for
all of them with nothing else installed. Output goes to `build/<triple>/<mode>/`
and never touches the native build. Dependencies are built for the target too.
Such programs cannot run here, so `run`, `test` and `install` refuse `--target`.

### A compiler cforge manages

By default cforge uses the compiler on your machine (installing one through
your package manager if there is none). For a build that does not depend on
the machine, let cforge download **zig**, a complete C and C++ compiler with its
own C library, C++ library and linker: no `sudo`, no package manager, no Xcode.

```sh
cforge toolchain use zig                       # shared (default): one copy for every project
cforge toolchain use zig --scope isolated      # a private copy for this project
cforge toolchain use zig --scope global        # back to the compiler on this machine
cforge toolchain install zig@0.17.1            # just fetch it
cforge new app --lang c --compiler zig         # a new project already on it
```

On a machine with **no compiler at all**, cforge fetches zig the same way
instead of running `sudo apt`/`brew`/`winget` (it falls back to those only if
the download is impossible). A zig version cforge does not list yet can be
installed with `--sha256 <hash from ziglang.org/download/index.json>`; a weekly
workflow keeps the built-in list current by opening a pull request.

The download is checked against a SHA-256 built into cforge, comes only from
`ziglang.org`, and is unpacked with the same safe extraction as libraries. Both
managed scopes live in cforge's cache, never inside your project, so a checkout
cannot ship its own "compiler". `cforge.toml` records `managed = "zig@0.17.1"`
and `scope`. Zig's C++ uses libc++, so a C++ library built with libstdc++ will
not link against it: `doctor` and the build say so, and `--scope global` is the
way out.


**Start with `cforge doctor`.** It checks the compiler and that it supports the
project's standard.

| Symptom | Try this |
|---|---|
| `cforge: command not found` after installing | Open a new terminal window so the PATH change takes effect |
| `no cforge.toml` | Run `cforge init` here, or `cforge migrate` for an older project |
| Stale or confusing build errors | `cforge clean --all`, then `cforge build` |
| Wrong compiler being used | `cforge toolchain list`, then `cforge toolchain use <lang> <compiler>` |
| The standard isn't supported | `cforge std list` shows what your compiler accepts |
| Editor sees no include paths | `cforge compdb` writes `compile_commands.json` |

Add `--verbose` (or `-vv` to echo every command) to see what is happening.

---

## Libraries

A library is a source archive. cforge downloads it, checks it against a SHA-256
that it records in `cforge.lock`, builds it with its own engine as a static
library, and links it. Libraries are found by name in the **index** (a folder
of small files in the [cforge-index](https://github.com/ayush-kumar-21/cforge-index) repository), or named by hand.

```sh
cforge search json                       # find libraries; an exact name lists its versions
cforge add fmt                           # newest version, written as fmt = "^12.2.1"
cforge add zlib@^1.3                     # a range: ^1.2  ~1.2  >=1,<2  =1.2.3  *
cforge update fmt                        # newest version the range allows; the lock pins the exact tag
```

By hand, when a library is not in the index:

```sh
cforge add json --git https://github.com/nlohmann/json --tag v3.11.3   # a GitHub tag
cforge add zlib --url https://example.org/zlib-1.3.tar.gz --sha256 <hex>
cforge add m --system                                              # libm, openssl, ...
cforge add testkit --git https://github.com/o/testkit --rev <40-hex commit> --dev
cforge remove json
cforge lock      # fetch what cforge.lock does not cover yet
cforge sync      # fetch and build everything so later builds need no network
cforge update    # fetch again (all, or: cforge update json)
cforge tree      # the project and its libraries, transitive ones indented
cforge outdated  # tag-pinned git libraries with a newer release (needs git)
```

`build`, `run` and `test` lock and build libraries on their own. `--locked`
fails when `cforge.lock` is out of date instead of changing it, and `--frozen`
also forbids the network (for CI).

- **Git sources** are GitHub only, and always a tag or a full commit, never a
  branch. Any other host: use `url`, which needs a `sha256`.
- **Libraries without a `cforge.toml`** get a build table in your manifest:
  ```toml
  [dependencies.zed]
  url = "https://example.org/zed-1.0.tar.gz"
  sha256 = "..."
  [dependencies.zed.build]
  sources = ["src/*.c"]      # `*` inside a name; no `**`
  include = ["include"]
  ```
  `defines = ["NAME", "NAME=value"]` adds `-D` flags. The index carries these
  tables for the libraries it lists, so `cforge add fmt` needs none of this.
  A library with only headers needs none of this; one that ships sources but no
  `cforge.toml` (like fmt) is refused until you add the table.
- **What this does not do (yet).** Libraries are compiled on your machine the
  first time (then cached and shared between your projects; there are no
  prebuilt binaries to download), and a library that needs CMake, autotools or
  configure-time options cannot be built, because cforge never runs another
  build system. When a library has sources but no `cforge.toml`, the error
  prints the build table to paste.
- **System libraries** (`--system`) are found through `pkg-config` files or in
  the usual library folders. If one is missing, cforge prints how to install it
  but never runs an installer.
- **Cache.** Downloads and built libraries are shared by all projects:
  `~/Library/Caches/cforge` (macOS), `$XDG_CACHE_HOME/cforge` or
  `~/.cache/cforge` (Linux), `%LOCALAPPDATA%\cforge` (Windows). `CFORGE_CACHE`
  overrides it. It is safe to delete.
- **Not supported:** libraries that generate headers or configure themselves at
  build time (autoconf/CMake `config.h`), and `**` globs. Vendor those instead.

## Package and install

```sh
cforge package                 # build/package/<name>-<version>-<os>-<arch>.tar.gz (+ .sha256; .zip on Windows)
cforge install                 # this project's programs, library and headers under ~/.local
cforge install --prefix /opt/tools --force
cforge install --git https://github.com/o/tool --tag v1.2.0     # build and install a program
cforge install --url https://example.org/tool-1.2.tar.gz --sha256 <hex> --bin tool
cforge uninstall tool          # removes exactly what install put there
cforge publish                 # package, then a draft GitHub release with the archive (needs gh)
cforge doctor                  # compiler, archiver, cache, lock, libraries, PATH
```

`package` builds in release mode and archives the programs (`bin/`), the static
library (`lib/`), public headers (`include/`), and the LICENSE and README. The
same inputs give the same bytes. `install` writes under a prefix (default
`~/.local`, on Windows `%LOCALAPPDATA%\Programs\cforge`) and records every file
and its hash in a receipt; it never replaces a file it did not install (unless
`--force`), and `uninstall` leaves files you changed since. Installing from a
source follows the same rules as `cforge add` (https, a tag or commit, a
SHA-256 for archives) and never runs anything the project ships.

## Platform notes

- **Compilers:** GCC by default on Linux and Windows, Clang on macOS. If one is
  missing, cforge falls back to the other. Set `CC`/`CXX`, or use
  `cforge toolchain use`, to choose another. `CFLAGS`/`CXXFLAGS` are added to every
  compile. With no compiler at all, cforge installs one (WinLibs GCC through
  `winget` on Windows, falling back to LLVM).
- **MSVC (`cl`)** isn't supported yet.
- **Libraries** are source archives; see [Libraries](#libraries). Nothing a library ships is ever run.

---

## Contributing

Bug reports and pull requests are welcome — see [CONTRIBUTING.md](CONTRIBUTING.md)
for setup, the checks CI runs, and how the codebase is laid out. Security
issues have a [private reporting process](SECURITY.md).

## License

Dual-licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT License ([LICENSE-MIT](LICENSE-MIT))

at your option.
