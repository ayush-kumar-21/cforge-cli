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
- [Libraries](#libraries)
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
  include/           public headers, included as "name/file.hpp" (or .h in C)
  tests/<name>/      one test program per folder
  benches/<name>/    one benchmark program per folder (run by `cforge bench`)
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

[build]                 # optional; extra compiler settings for your own code
include = ["src", "third_party"]   # more -I folders, inside the project
defines = ["VERSION=\"2.0\"", "FAST"]  # -D flags, NAME or NAME=value

[dependencies]          # libraries; see 'Libraries'
zed = { url = "https://example.org/zed-1.0.tar.gz", sha256 = "..." }
json = { git = "https://github.com/nlohmann/json", tag = "v3.11.3" }
m = { system = true }

[dev-dependencies]      # linked only for tests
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

## Libraries

### Declaring one

Each entry in `[dependencies]` or `[dev-dependencies]` has exactly one source:

| Source | Form |
|---|---|
| GitHub tag | `{ git = "https://github.com/<owner>/<repo>", tag = "<tag>" }` |
| GitHub commit | `{ git = "https://github.com/<owner>/<repo>", rev = "<40-hex>" }` |
| Archive | `{ url = "https://...", sha256 = "<64-hex>" }` (`.tar.gz`, `.tgz`, `.zip`) |
| System | `{ system = true }` |

Names use letters, digits, `_`, `-` and `.`. A dependency may not be named like
the project, and one name may not appear twice or come from two sources
(including through another library).

A library that has its own `cforge.toml` builds as that says (it must be
`kind = "lib"` or `"header-only"`; its `[dependencies]` are built too, at most
16 levels deep, cycles are errors). Its `[toolchain]` pin is ignored. Any other
library needs a build table:

```toml
[dependencies.zed.build]
sources = ["src/*.c"]   # globs: literal folders and `*` inside a name
include = ["include"]   # default: its include/ folder, if any
std = "c11"             # default: the project's default for its language
defines = ["HAVE_X"]    # -D flags for building the library
public_defines = ["X_STATIC"]    # same, and also for every project that uses it
requires = { fmt = "^11" }       # index libraries it is built against (and shared with the project)
defines_windows = ["W=1"]        # the two defines lists above, only when building on Windows
public_defines_windows = ["X_WIN"]
copy = { "cfg/x.h.prebuilt" = "x.h" }   # files copied inside the library before building
patch = [{ file = "include/x.h", find = "old text", replace = "new text" }]   # fix a release in place, before building
generate = { "config.h.in" = "config.h" }   # templates filled in from `config`, written next to them
config = { HAVE_ZLIB = true, DIR = "/t" }   # values for the templates: true, false, a number or a string
config_windows = { HAVE_ISO_STRDUP = true } # the same, on Windows, over `config`
link = ["m"]                     # system libraries to link (-lm)
link_windows = ["ws2_32"]        # the same, on Windows only
```

With no sources and a headers folder it is header-only; sources in the top folder, `src/`, `source/` or `lib/` without a build table are an error. One language per
library. Headers are added with `-isystem`, so a library's own warnings do not
reach you.

### Patching a release

`patch` is for a release that no longer compiles with current compilers and has no newer tag. Each
item replaces `find` with `replace` in `file` (a plain path inside the library) before it is built.
The text must be found exactly once. cforge keeps the file as shipped (`<file>.cforge-orig`)
and always patches that, so building again, or with a changed recipe, is safe. A missing file or text is an error naming the library, which means the recipe
no longer matches that release.

### Generated headers

Some libraries make `config.h` at build time from a template. `generate` does that from values in
the recipe. In a template, `#cmakedefine NAME [text]` becomes `#define NAME [text]` when `config` gives
`NAME` a value other than 0, OFF, NO, FALSE or empty, and `/* #undef NAME */` otherwise;
`#cmakedefine01 NAME` becomes `#define NAME 1` or `0`; an autoconf `#undef NAME` line becomes
`#define NAME <value>` when `config` has one; `@NAME@` is replaced by its value (nothing if missing).
The file is rewritten before every build and its text is part of the library's build key.

### Vendoring

`cforge vendor` locks and fetches every library (transitive ones too), then copies each
archive into `vendor/archives/<sha256>` and the index recipe it was built from into
`vendor/index/<name>.toml`. Commit `vendor/`. While it exists, cforge looks there before
its cache and the network, and uses the vendored recipe for a locked version, so the project
builds from an empty cache with no network and no index:

```sh
cforge vendor
CFORGE_CACHE=$(mktemp -d) cforge build --frozen    # works anywhere, same bytes
```

The sha256 in `cforge.lock` is still checked against every vendored file, so a changed file
is refused, never trusted because it is in the repository. Run `cforge vendor` again after
`add`, `remove` or `update`; entries the lock no longer lists are removed. `cforge add` and
`cforge update` still use the live index.

### Lock file

`cforge.lock` has one entry per library: `name`, `source` (the URL from the
manifest), `resolved` (tag, commit or URL) and `hash` (SHA-256 of the archive
bytes, or `"system"`). A hash that does not match is an error, never a silent
update; a tag that now serves different bytes is reported with both hashes by
`cforge update`. Commit the file.

### Security rules

- Only `https`. `http` is allowed only to loopback and only with
  `CFORGE_ALLOW_LOOPBACK_HTTP=1` (for tests). No credentials in URLs.
- Downloads are limited to 256 MiB, 5 redirects, and timeouts. Redirects never
  go to `http` or to internal addresses.
- An internal address (loopback, private, link-local, ...) is allowed only when
  your own `cforge.toml` writes it out as an IP or `localhost`. A library's
  dependencies and host names that resolve to one are refused.
- A proxy named by `HTTPS_PROXY`/`ALL_PROXY` is used and may be on a private
  address. Through a proxy the proxy resolves library hosts, so cforge's own
  check of resolved addresses cannot apply to them.
- Archives are checked before anything is written: no `..`, absolute or drive
  paths, no reserved Windows names, no symlinks, hard links or special files, no
  case collisions, limits on size and entry count. Permission bits are reset.
  Files are written into a private folder and renamed into place.
- Nothing a library ships is ever run: no build scripts, no configure steps.
- `.pc` files are read for `-I`, `-L`, `-l` and plain `-D` only; `-D` flags that
  turn off hardening or assertions are ignored.
- Cache folders are owner-only on Unix.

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
| `--locked` | Fail if `cforge.lock` is out of date; never write it |
| `--frozen` | Like `--locked`, and never use the network |

---

## Command reference

### Project setup

**`cforge new <name> [--lang c|cpp] [--std <v>] [--template <t>] [--git]`**
Creates `<name>/` with `cforge.toml`, `cforge.lock`, `src/` and `include/`. In a
terminal, a missing `--lang` or `--template` shows a menu; in a script the
defaults are `cpp` and no template. `--git` also runs `git init` and writes a
`.gitignore` for the build folder; without it, no repository is created. Inside
an existing repository `--git` does nothing.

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

**`cforge check`** compiles every source (programs, libraries, tests and benchmarks)
without archiving or linking, so errors show up sooner than with `build`. Libraries
are still built in full (cached); only your own project skips linking.

**`cforge bench [filter]`** builds `benches/<name>/` programs (release unless
`--profile` says otherwise) and runs each from the project root; a non-zero exit
fails it. `build` and `test` never build benchmarks.

**`cforge watch [build|check|test|bench|lint]`** runs that command (default `build`)
once and again each time a file in `src/`, `include/`, `tests/`, `benches/` or
`cforge.toml` changes. Global flags such as `--release` are passed on.

**`cforge doc`** runs Doxygen over `include/` and `src/` and writes
`build/doc/html/index.html`. Doxygen must be installed; cforge does not install it.

**`cforge outdated`** lists tag-pinned git libraries that have a newer release
(`git ls-remote --tags`; needs git and the network, https only). It changes nothing:
run `cforge add` again to take one. Pre-release tags (rc, beta, ...) are never suggested.

**`cforge publish [--tag <tag>] [--public]`** runs `package`, then creates a GitHub
release `<tag>` (default `v<version>`) with the archive and its `.sha256` through the
GitHub CLI, so cforge never sees a token. The release is a draft unless you pass
`--public`. `--dry-run` prints the `gh` command and uploads nothing.

**`cforge compdb`** writes `compile_commands.json` (library headers included
once the libraries are in the cache; run `cforge sync` first).

### Package and install

**`cforge package [--profile <name>]`** builds (release by default) and writes
`build/package/<name>-<version>-<os>-<arch>.tar.gz` (`.zip` on Windows) and a
`.sha256` file. Inside `<name>-<version>/`: `bin/` programs, `lib/` the static
library (`kind = "lib"`), `include/` public headers (`lib` and `header-only`),
`LICENSE*` and `README*`. Entries are sorted with fixed times and modes, so the
same inputs give the same bytes. Tests and build files are never included.
It fails with "nothing to ship" when there is nothing to put in.

**`cforge install [--prefix <dir>] [--force]`** builds (release) and copies
programs to `<prefix>/bin`, the library to `<prefix>/lib`, headers to
`<prefix>/include`, LICENSE/README to `<prefix>/share/doc/<name>`. The default
prefix is `~/.local` (Windows: `%LOCALAPPDATA%\Programs\cforge`); `CFORGE_PREFIX`
changes it. A file that exists and was not installed by cforge is never
replaced without `--force`; nothing is written through a link; files are
written to a temporary name and renamed; a failed install removes what it
created. A receipt in `<prefix>/share/cforge/receipts/<name>.toml` lists every
file with its SHA-256.

**`cforge install --git <url> (--tag <t> | --rev <sha>)`** or **`--url <url> --sha256 <hex>`**
(with `--bin <name>` to pick one program) downloads, verifies, builds and
installs a program. The project must have a `cforge.toml` with `kind = "bin"`
(a library is refused: use `cforge add`). Its `[toolchain]` pin is ignored, its
libraries are fetched under the same rules as yours except that none of them
counts as one you named yourself (so a library cannot point the build at an
internal host), and the archive's SHA-256 is printed and recorded.

**`cforge uninstall <name> [--prefix <dir>]`** removes the files in the receipt
whose contents still match; files you changed are kept and reported.

**`cforge doctor`** checks the compilers and the project's standard, `ar`, that
the cache is writable, that `cforge.lock` covers `cforge.toml`, that libraries
are in the cache (`cforge sync`) and system libraries are found, `git`, and
(once something was installed) that `<prefix>/bin` is on `PATH`. It exits 1
when something is a problem, 0 when there are only warnings.

### Libraries

**`cforge add <name> --git <url> (--tag <t> | --rev <sha>)`**, **`--url <url> --sha256 <hex>`**
or **`--system`** adds a library (`--dev` for tests only), fetches and locks it;
the manifest changes only if that worked. **`cforge remove <name>`** drops it
from `cforge.toml` and `cforge.lock` (the shared cache keeps its files).
**`cforge lock`** fetches whatever the lock does not cover. **`cforge sync`**
fetches and builds every library for the current mode (`--release` honoured) so
later builds need no network. **`cforge update [name]`** fetches again and
relocks. **`cforge tree`** prints the project and its libraries, transitive
ones indented. The cache location is `CFORGE_CACHE`, else the OS cache folder.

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

**A compiler cforge manages.** **`cforge toolchain install zig[@<version>] [--scope shared|isolated]`**
downloads zig, a complete C and C++ compiler that brings its own C library,
C++ library and linker (no `sudo`, no package manager). **`cforge toolchain use zig [--scope shared|isolated|global]`**
installs it if needed and records `managed = "zig@<version>"` and `scope` under
`[toolchain]`; `global` (or `cforge toolchain use system`) goes back to the
compiler on the machine. `shared` is one copy in cforge's cache for every project
(the default); `isolated` is a private copy for this project, also kept in the
cache (keyed by the project's location), because nothing inside a project is ever
run. The archive must match a SHA-256 built into cforge and comes only from
`ziglang.org`; `--frozen` refuses to download. `cforge toolchain list` shows the
installed copies and `cforge toolchain remove zig[@<version>] [--scope ...]`
deletes one (refused while this project uses it). `managed` cannot be combined
with `c`/`cxx`. Zig's C++ uses libc++, so link against libraries built by the same
compiler (libraries cforge builds are); a prebuilt libstdc++ library needs the
global scope.

### Code tools

**`cforge generate <name>`** creates an empty `src/<name>.c` or `.cpp`.
**`cforge fmt [--check] [path...]`** runs `clang-format -i` (`--check` only
reports and exits 1 if a file would change), and **`cforge lint [path...]`**
runs `clang-tidy` with the project's real compile commands (library headers
included; the database goes to the build folder). Both default to `src`,
`include` and `tests`, skipping hidden folders and the build folder (`format` is
the older name for `fmt`). A missing tool prints one install hint; cforge does
not install it for you.

### Tool management

**`cforge self-update`** updates cforge. **`cforge self-uninstall`** removes
cforge and its PATH entry; your projects are untouched.

### Not available yet

`bindings` prints "not available". `list`, `search` and `deps`
are gone (use `cforge tree` and `cforge add`). Objective-C, Objective-C++, `new-rust-app` and `bindings`
were removed for now. `lang` and `config` are gone: the language and folders live
in `cforge.toml`.

---

## Templates

`cforge new <name> --template <t>`, in C or C++:

| Template | Kind | You get |
|---|---|---|
| `console-app` | bin | A command-line app with a small command dispatcher |
| `library` | lib | A static library with a public header in `include/<name>/` |
| `header-only-library` | header-only | A header-only library and an example in `src/bin/<id>_example/` |
| `tested-app` | bin | An app and a test program in `tests/<id>_test/` |
| `network-service` | bin | A minimal TCP echo server (`run <name> -- 8080`) |

All build without warnings and need no libraries.

**Naming.** The project name is kept as you type it (`my-app` is fine: letters, digits,
`_`, `-` and `.`), in `cforge.toml`, the program and `cforge run my-app`. Everything
generated inside is snake_case: `<id>` is the name in lower snake_case (`my-app` and
`MyApp` both give `my_app`; a leading digit gets a `p`). Folders and files use it
(`src/my_app/`, `include/my_app/my_app.hpp`, `tests/my_app_test/`), and so does the code:
C++ templates put their API in `namespace my_app` and use `.hpp` headers; C templates
prefix functions with `my_app_` and use `.h`. `cforge generate <name>` makes
`src/<id>.c` or `.cpp` the same way.

`--lib-type static` is accepted;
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
| `cforge.lock is out of date` | `cforge lock`, then commit it (with `--locked`/`--frozen` it is never changed for you) |
| `does not match` a hash | The archive changed since it was locked. Check why, then `cforge update <name>` |
| `needs --frozen ... not in the cache` | Run `cforge sync` once while online |
| System library not found | Install it with your package manager (cforge prints a hint); cforge never installs it |

Add `-vv` to any command to echo every compiler command.
