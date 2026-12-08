mod build;
mod codetools;
mod color;
mod depcmd;
mod deps;
mod docs;
mod doctor;
mod engine;
mod flags;
mod install;
mod lockfile;
mod manifest;
mod migrate;
mod msi;
mod package;
mod platform;
mod project;
mod publish;
mod selfmgmt;
mod sha256;
mod sysinstall;
mod templates;
mod toolchain;
mod version;
mod watch;
mod zig;
mod zig_table;

use manifest::{Kind, Lang};
use platform::os;

pub fn usage() -> ! {
    println!("Usage: cforge <command> [subcommand] [args] [options]");
    println!();
    println!("PROJECT SETUP");
    let row = |cmd: &str, args: &str, desc: &str| println!("    {cmd:<22} {args:<28} {desc}");
    row("new", "<name> [opts]", "Create a project folder; run 'cforge new -h' for options");
    row("init", "[--lang <lang>]", "Start a project in the current folder (writes cforge.toml)");
    row("--git", "", "With new/init: also create a git repository (off by default)");
    row("migrate", "", "Convert a project from an older cforge to cforge.toml");
    row("info", "", "Show the project: language, standard, compiler, folders, libraries");
    println!();
    println!("BUILD & RUN");
    row("build", "[target...]", "Build everything (or check the named targets exist)");
    row("run", "<target> [-- <args>...]", "Build and run a program; args after -- go to it");
    row("test", "[filter]", "Build and run the programs in tests/");
    row("check", "", "Compile every source without linking, to find errors fast");
    row("bench", "[filter]", "Build (release) and run the programs in benches/");
    row("watch", "[build|check|test|bench|lint]", "Run that command again whenever a source file changes");
    row("clean", "[--all]", "Remove this mode's build output (--all removes every mode)");
    println!();
    println!("LIBRARIES");
    row(
        "add",
        "<name>[@ver] [--dev]",
        "Add a library by name from the index, or: --git <url> --tag|--rev, --url <url> --sha256, --system",
    );
    row("search", "[text]", "Find libraries in the index");
    row("remove", "<name>", "Remove a library from cforge.toml and cforge.lock");
    row("lock", "", "Fetch and record whatever cforge.lock does not cover yet");
    row("sync", "", "Fetch and build every library so later builds need no network");
    row("vendor", "", "Copy every locked library into vendor/ so the project builds with no network or index");
    row("update", "[name]", "Fetch libraries again and relock them");
    row("tree", "", "Show the project and its libraries");
    row("outdated", "", "List libraries (index or tag-pinned git) that have a newer release (needs the network)");
    println!();
    println!("PACKAGING");
    row("package", "", "Archive the built programs, library and headers (release by default)");
    row(
        "install",
        "[--prefix <dir>] [--force] [--git <url> --tag|--rev | --url <url> --sha256] [--bin <name>]",
        "Copy the built programs, library and headers under a prefix (default ~/.local); or build and install a program from source",
    );
    row(
        "publish",
        "[--tag <tag>] [--public]",
        "Package, then upload the archive to a GitHub release (a draft unless --public; needs gh)",
    );
    row("uninstall", "<name> [--prefix <dir>]", "Remove what 'install' put there (files you changed are kept)");
    println!();
    println!("LANGUAGE STANDARD");
    row("std", "<value>", "Set the project's standard, e.g. c++20 or c17");
    row("std list", "", "Show the standards and which the compiler supports");
    println!();
    println!("TOOLCHAIN");
    row("toolchain list", "", "Show detected compilers and the project's pin");
    row("toolchain install", "<lang> [opts]", "Install a compiler");
    row("toolchain use", "<lang> <compiler>", "Pin the project's compiler (written to cforge.toml)");
    row("toolchain default", "", "Remove the pin");
    row("toolchain remove", "<compiler>", "Uninstall a compiler (refuses if still pinned)");
    row("doctor", "", "Check the compiler and the project's standard");
    println!();
    println!("CODE");
    row("generate", "<name>", "Create an empty source file in src/");
    row(
        "fmt",
        "[--check] [path...]",
        "Run clang-format over source files (--check changes nothing; exits 1 if any file would change)",
    );
    row("lint", "[path...]", "Run clang-tidy over source files");
    row("compdb", "", "Write compile_commands.json for editors and tools");
    row("doc", "", "Write HTML documentation to build/doc with Doxygen (must be installed)");
    println!();
    println!("TOOL MANAGEMENT");
    row("self-update", "[--latest]", "Reinstall cforge from the latest release (--latest: the newest build of main)");
    row("self-uninstall", "", "Remove cforge and its PATH entry");
    println!();
    println!("GLOBAL OPTIONS");
    row("-h, --help", "", "Show this help; run '<command> -h' for that command's own help");
    row("-V, --version", "", "Print version and exit (--verbose adds compiler/platform info)");
    row("-v, --verbose", "", "Verbose output (-vv also echoes every command)");
    row("-q, --quiet", "", "Suppress cforge's own status messages (compiler errors still show)");
    row("--release", "", "Optimized build (default is debug); each mode has its own folder under build/");
    row("--profile <name>", "", "debug | release | relwithdebinfo");
    row("--std <value>", "", "Language standard for this run (or for 'new'/'init')");
    row("--jobs <n>", "", "Parallel build jobs");
    row(
        "--target <triple>",
        "",
        "build only: cross-compile with the managed zig, e.g. x86_64-linux-gnu, aarch64-macos",
    );
    row("--no-color", "", "Disable ANSI color (also respects NO_COLOR)");
    row("--dry-run", "", "Print actions without executing them");
    row("--locked", "", "Fail if cforge.lock is out of date; never write it");
    row("--frozen", "", "Like --locked, and never use the network");
    println!();
    println!("lang = c | cpp (C and C++ only for now)");
    println!("Run 'cforge new <name>' to scaffold a project folder, or 'cforge init' to use the current one.");
    println!("A missing C/C++ compiler is installed automatically when needed.");
    println!("Detected platform: {:?}", os());
    println!();
    println!("Examples:");
    for line in [
        "cforge new myapp",
        "cforge new myapp --lang cpp --std c++20",
        "cforge new mytool --template console-app",
        "cforge new mylib --template library",
        "cforge new myheaders --template header-only-library",
        "cforge new mytested --template tested-app",
        "cforge new myserver --template network-service",
        "cforge init --lang c",
        "cforge build",
        "cforge build --release",
        "cforge run myapp -- --flag value",
        "cforge test",
        "cforge std c++23",
        "cforge toolchain use cpp clang++",
        "cforge doctor",
        "cforge generate helper",
        "cforge fmt",
        "cforge self-update",
    ] {
        println!("  {line}");
    }
    std::process::exit(0);
}

pub fn usage_error(msg: &str) -> ! {
    eprintln!("{} {msg}", color::red_err("error:"));
    eprintln!("Try 'cforge --help' for more information.");
    std::process::exit(2);
}

/// Per-subcommand `-h`/`--help` text. `cmd`/`sub` come straight from argv,
/// so an unrecognized pair just falls back to the global usage screen.
fn subcommand_help(cmd: &str, sub: Option<&str>) -> ! {
    let text: Option<&str> = match (cmd, sub) {
        ("new", _) => Some(
            "Usage: cforge new <name> [--lang <c|cpp>] [--std <value>] [--template <name>] [--git]\n       cforge new <name> --compiler zig[@<version>] [--scope shared|isolated]\n\n\
             Creates <name>/ with a cforge.toml, a cforge.lock and the source folders.\n\
             No git repository is created unless you pass --git.\n\n\
             From an interactive terminal, leaving out --lang or --template shows a menu.\n\
             A script, CI, or any non-interactive shell gets the defaults instead: cpp, no template.\n\n\
             Options:\n\
             \x20\x20--lang <lang>      c or cpp (default: cpp)\n\
             \x20\x20--compiler zig[@v] pin the project to the managed compiler (see toolchain install)\n\
             \x20\x20--scope <scope>    shared (default) or isolated, with --compiler\n\
             \x20\x20--lib-type <t>    static (default) or shared, with --template library\n\
             \x20\x20--std <value>      Language standard, e.g. c17 or c++20 (default: c17 / c++17)\n\
             \x20\x20--git            Also run 'git init' and write a .gitignore (skipped inside a repo)\n\
             \x20\x20--template <name>  A real starter program. One of:\n\
             \x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20    console-app          a command-line app\n\
             \x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20    library              a static library\n\
             \x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20    header-only-library  a header-only library + example\n\
             \x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20    tested-app           an app plus a test program in tests/\n\
             \x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20    network-service      a minimal cross-platform TCP echo server",
        ),
        ("init", _) => Some(
            "Usage: cforge init [--lang <c|cpp>] [--std <value>] [--git]\n\n\
             Starts a project in the current folder: writes cforge.toml and cforge.lock\n\
             and makes src/ and include/. The language is taken from the sources already\n\
             in src/ when they are all one language.",
        ),
        ("info", _) => Some("Usage: cforge info\n\nShows the project's language, standard, compiler, folders and libraries."),
        ("build", _) => Some(
            "Usage: cforge build [target...]\n\n\
             Compiles what changed, in parallel, and links. Programs, libraries and the\n\
             programs under tests/ are all built; naming targets checks that they exist.\n\
             Output goes to build/<mode>/ (debug by default; --release for optimized).\n\n\
             --target <triple> builds for another system with the managed zig (fetched if needed), e.g.\n\
             x86_64-linux-gnu, aarch64-linux-gnu, x86_64-windows-gnu, aarch64-macos. Output goes to\n\
             build/<triple>/<mode>/. Such programs cannot run here, so run/test/install refuse --target.",
        ),
        ("run", _) => Some(
            "Usage: cforge run <target> [-- <args>...]\n\n\
             Builds, then runs a program. Arguments after -- are forwarded to it; its\n\
             exit code becomes cforge's exit code. A test program is run by its folder name.",
        ),
        ("watch", _) => Some(
            "Usage: cforge watch [build|check|test|bench|lint]\n\n\
             Runs the command (default: build) once, then again each time a file in src/, include/, tests/ or\n\
             benches/ or cforge.toml changes. Global flags such as --release are passed on. Ctrl+C stops it.",
        ),
        ("check", _) => Some(
            "Usage: cforge check\n\n\
             Compiles every source file (programs, libraries, tests and benchmarks) without archiving or\n\
             linking, so errors show up sooner than with 'build'. Nothing is run.",
        ),
        ("bench", _) => Some(
            "Usage: cforge bench [filter]\n\n\
             Builds (release unless --profile says otherwise) and runs every program in benches/<name>/\n\
             (one program per folder) from the project root. filter keeps benchmarks whose name contains it.\n\
             A benchmark fails if it exits non-zero. 'build' and 'test' never build benchmarks.",
        ),
        ("test", _) => Some(
            "Usage: cforge test [filter]\n\n\
             Builds and runs every program in tests/<name>/ (one program per folder).\n\
             A program passes when it exits 0. filter keeps tests whose name contains it.",
        ),
        ("clean", _) => Some(
            "Usage: cforge clean [--all]\n\n\
             Removes build/<mode>/ for the selected mode. --all removes the whole build\n\
             folder, every mode included.",
        ),
        ("std", _) => Some(
            "Usage: cforge std <value> | cforge std list\n\n\
             Sets the project's language standard in cforge.toml. C: c89 c99 c11 c17 c23.\n\
             C++: c++11 c++14 c++17 c++20 c++23. 'std list' shows which your compiler supports.\n\
             For one run only: cforge build --std <value>.",
        ),
        ("doctor", _) => Some("Usage: cforge doctor\n\nChecks the compiler and that it supports the project's standard."),
        ("toolchain", Some("install")) => Some(
            "Usage: cforge toolchain install <lang> [--compiler <name>] [--version <v>]\n\n\
             Installs a compiler for <lang> (c|cpp). --compiler: gcc|clang|mingw.\n\n\
             cforge toolchain install zig[@<version>] [--scope shared|isolated] [--sha256 <hex>]\n\n\
             Downloads zig, a complete C and C++ compiler cforge manages itself (checked against a built-in\n\
             SHA-256; no sudo, no package manager). shared: one copy for every project; isolated: a private\n\
             copy for this project. Both live in cforge's cache. A version cforge does not list needs --sha256 (the\n\
             archive's hash from https://ziglang.org/download/index.json).",
        ),
        ("toolchain", Some("use")) => Some(
            "Usage: cforge toolchain use <lang> <compiler>\n\n\
             Pins <lang> to <compiler> for this project, recorded in cforge.toml.\n\n\
             cforge toolchain use zig[@<version>] [--scope shared|isolated|global]\n\n\
             Builds this project with the managed zig (installing it if needed). global, or 'use system',\n\
             goes back to the compiler on this machine.",
        ),
        ("toolchain", Some("remove")) => Some(
            "Usage: cforge toolchain remove <compiler>\n\n\
             Uninstalls <compiler>. Refuses if cforge.toml still pins it.",
        ),
        ("toolchain", Some("list")) => Some("Usage: cforge toolchain list\n\nShows detected compilers and the project's pin."),
        ("toolchain", Some("default")) => Some("Usage: cforge toolchain default\n\nRemoves the project's compiler pin."),
        ("toolchain", _) => Some("Usage: cforge toolchain list|install|use|default|remove ..."),
        ("search", _) => Some(
            "Usage: cforge search [text]\n\n\
             Lists the libraries in the index whose name or description contains the text (all if none), with\n\
             their newest version. An exact name also lists every version. The index is a folder of small files\n\
             in a git repository (CFORGE_INDEX points cforge at another one: an https URL of a .tar.gz, or a folder).",
        ),
        ("add", _) => Some(
            "Usage: cforge add <name>[@<version>] [--dev]\n       \
             cforge add <name> --git <url> (--tag <tag> | --rev <40-hex commit>) [--dev]\n       \
             cforge add <name> --url <https url> --sha256 <hex> [--dev]\n       \
             cforge add <name> --system [--dev]\n\n\
             Fetches and locks the library, then adds it to cforge.toml (nothing changes if that fails).\n\
             By name, cforge picks the newest version from the index and records it as ^<version>; ask for another\n\
             range with fmt@^10, fmt@\"~10.2\" or fmt@\">=9, <11\". The lock pins the exact tag; `cforge update` moves it.\n\
             Git sources are GitHub only and always a tag or commit. --dev: linked only for tests.",
        ),
        ("remove", _) => Some("Usage: cforge remove <name>\n\nRemoves it from cforge.toml and cforge.lock. The shared cache keeps its files."),
        ("lock", _) => Some("Usage: cforge lock\n\nFetches and records what cforge.lock does not cover yet."),
        ("sync", _) => Some("Usage: cforge sync [--release]\n\nFetches and builds every library (tests' included) for the mode."),
        ("vendor", _) => Some("Usage: cforge vendor\n\nLocks and fetches every library, then copies each archive and its index recipe into vendor/. While vendor/ exists, builds use it before the network (the hashes in cforge.lock are still checked). Commit the folder. Run it again to refresh; files the lock no longer lists are removed."),
        ("update", _) => Some("Usage: cforge update [name...]\n\nFetches the libraries again and relocks them; warns if content changed."),
        ("tree", _) => Some("Usage: cforge tree\n\nShows the project and its libraries, transitive ones indented."),
        ("install", _) => Some(
            "Usage: cforge install [--prefix <dir>] [--force]\n       cforge install --git <url> --tag|--rev <v> | --url <url> --sha256 <hex> [--bin <name>] [--prefix <dir>]\n\n\
             With --git or --url, downloads a program, verifies it and builds and installs it (only --bin <name> if given);\n\
             nothing the program ships is run.\n\n\
             Builds (release) and copies programs to <prefix>/bin, the library to <prefix>/lib, headers to\n\
             <prefix>/include, and LICENSE/README to <prefix>/share/doc/<name>. Default prefix: ~/.local\n\
             (Windows: %LOCALAPPDATA%\\Programs\\cforge). A file cforge did not install is never replaced\n\
             unless you pass --force. A receipt in <prefix>/share/cforge/receipts lets 'uninstall' undo it.",
        ),
        ("publish", _) => Some(
            "Usage: cforge publish [--tag <tag>] [--public]\n\n\
             Runs 'package', then uses the GitHub CLI to create release <tag> (default v<version>) with the archive\n\
             and its .sha256 attached and notes generated by GitHub. The release is a draft unless you pass\n\
             --public, so you can look at it on GitHub first. Needs 'gh' installed and logged in; cforge never\n\
             sees a token. --dry-run prints the gh command and uploads nothing.",
        ),
        ("uninstall", _) => Some("Usage: cforge uninstall <name> [--prefix <dir>]\n\nRemoves the files 'install' put there, except ones you changed since."),
        ("package", _) => Some(
            "Usage: cforge package [--format archive|deb|rpm|msi] [--profile <name>]\n\n\
             Builds (release unless told otherwise) and writes build/package/<name>-<version>-<os>-<arch>.tar.gz\n\
             (.zip on Windows) and a .sha256 file: programs in bin/, the library in lib/, public headers in\n\
             include/, plus LICENSE and README. The same inputs give the same bytes.\n\n\
             --format deb|rpm (on Linux) writes build/package/<name>_<version>_<arch>.deb or\n\
             <name>-<version>-1.<arch>.rpm instead, installing under /usr. Set description, maintainer and\n\
             license under [project] in cforge.toml; no dpkg or rpmbuild is needed. --format msi (on Windows)\n\
             writes build/package/<name>-<version>.msi, installing per machine under Program Files\\<name>.",
        ),
        ("generate", _) => Some("Usage: cforge generate <name> [--lang <lang>]\n\nCreates an empty src/<name>.c or src/<name>.cpp."),
        ("fmt", _) => Some("Usage: cforge fmt [--check] [path...]\n\nRuns clang-format -i over the given paths (default: src, include, tests). With --check nothing is changed and the exit code is 1 if any file would change."),
        ("lint", _) => Some("Usage: cforge lint [path...]\n\nRuns clang-tidy over the given paths (default: src, include, tests)."),
        ("doc", _) => Some("Usage: cforge doc\n\nRuns Doxygen over include/ and src/ and writes build/doc/html/index.html. Doxygen must be installed; cforge does not install it."),
        ("compdb", _) => Some("Usage: cforge compdb\n\nWrites compile_commands.json at the project root."),
        _ => None,
    };
    match text {
        Some(t) => {
            println!("{t}");
            std::process::exit(0);
        }
        None => usage(),
    }
}

/// True if `args` requests help for the *subcommand itself*.
fn wants_subcommand_help(args: &[String]) -> bool {
    args.iter().any(|a| a == "-h" || a == "--help")
}

/// Pulls a single-valued flag (e.g. "--lang <lang>") out of `args`,
/// returning (Some(value), remaining_args).
fn split_value_flag(args: &[String], flag: &str) -> (Option<String>, Vec<String>) {
    let mut value = None;
    let mut remaining = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == flag {
            i += 1;
            value = args.get(i).cloned();
        } else {
            remaining.push(args[i].clone());
        }
        i += 1;
    }
    (value, remaining)
}

fn split_on_double_dash(args: &[String]) -> (Vec<String>, Vec<String>) {
    match args.iter().position(|a| a == "--") {
        Some(idx) => (args[..idx].to_vec(), args[idx + 1..].to_vec()),
        None => (args.to_vec(), Vec::new()),
    }
}

/// Rust's std panics if a `println!` write fails with EPIPE (stdout piped
/// into something that closes early). A CLI should exit quietly there.
fn install_broken_pipe_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let msg = info.payload().downcast_ref::<String>().cloned().unwrap_or_default();
        if msg.contains("Broken pipe") {
            std::process::exit(0);
        }
        default_hook(info);
    }));
}

/// A command that existed in an older cforge and is not in this one (yet).
fn unavailable(cmd: &str, why: &str) -> ! {
    die(&format!("'{cmd}' is {why}"))
}

/// `add`, `remove`, `lock`, `sync`, `update` and `tree`.
fn dependency_command(cmd: &str, args: &[String]) {
    use deps::Cache;
    let root = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let f = flags::get();
    let policy = deps::Policy::from_flags();
    let mut cache = Cache::standard().with_vendor(&root);
    cache.offline = policy == deps::Policy::Frozen;
    if policy != deps::Policy::Update && matches!(cmd, "add" | "remove" | "lock" | "update" | "vendor") {
        let flag = if f.frozen { "--frozen" } else { "--locked" };
        die(&format!("'{cmd}' changes cforge.toml or cforge.lock, which {flag} forbids"));
    }
    if f.dry_run && !matches!(cmd, "tree" | "outdated" | "search") {
        platform::status(&format!("+ cforge {cmd} (dry run: nothing is fetched or written)"));
        return;
    }
    let result = match cmd {
        "add" => match depcmd::parse_add(args) {
            Ok((d, dev)) => depcmd::add(&root, &cache, d, dev),
            Err(e) => usage_error(&e),
        },
        "remove" => match args {
            [name] => depcmd::remove(&root, name),
            _ => usage_error("usage: cforge remove <name>"),
        },
        "lock" => depcmd::lock(&root, &cache),
        "update" => depcmd::update(&root, &cache, args),
        "sync" => depcmd::sync(&root, &cache, f.mode(), policy),
        "vendor" => depcmd::vendor(&root, &cache, f.mode(), policy),
        "outdated" if f.frozen => Err("'outdated' needs the network, which --frozen forbids".to_string()),
        "outdated" => depcmd::outdated(&root, &cache).map(|t| println!("{t}")),
        "search" => depcmd::search(&cache, &args.join(" ")).map(|t| println!("{t}")),
        _ => depcmd::tree(&root, &cache).map(|t| println!("{t}")),
    };
    if let Err(e) = result {
        die(&e);
    }
}

fn die(msg: &str) -> ! {
    eprintln!("{} {msg}", color::red_err("error:"));
    std::process::exit(1);
}

/// `cforge new <name> [--lang] [--template] [--lib-type] [--git]`.
fn new_command(args: &[String]) {
    let git = args.iter().any(|a| a == "--git");
    let args: Vec<String> = args.iter().filter(|a| *a != "--git").cloned().collect();
    let (lang, remaining) = split_value_flag(&args, "--lang");
    let (template, remaining) = split_value_flag(&remaining, "--template");
    let (lib_type, remaining) = split_value_flag(&remaining, "--lib-type");
    let (compiler, remaining) = split_value_flag(&remaining, "--compiler");
    let (scope, remaining) = split_value_flag(&remaining, "--scope");
    if scope.is_some() && compiler.is_none() {
        eprintln!("Error: --scope needs --compiler zig (the system compiler has no scope)");
        std::process::exit(2);
    }
    let template = template.map(|t| templates::validate_template(&t).to_string());
    if let Some(t) = &lib_type {
        templates::validate_lib_type(t);
    }
    let name = remaining.first().map(|s| s.as_str()).unwrap_or("");

    let lang = lang.as_deref().map(project::parse_lang);
    // The language is asked for only when it wasn't given; the template
    // whenever --template wasn't. Both prompts return nothing without a
    // terminal (a script, CI, --quiet, --dry-run) or on cancel.
    let lang = lang.or_else(|| templates::prompt_language().map(|l| project::parse_lang(&l))).unwrap_or(Lang::Cpp);
    let template = template.or_else(templates::prompt_template);
    let mut kind = template.as_deref().map_or(Kind::Bin, templates::kind_for);
    match (lib_type.as_deref(), kind) {
        (Some("shared"), Kind::Lib) => kind = Kind::Shared,
        (Some(_), k) if k != Kind::Lib => {
            usage_error("--lib-type only applies to --template library");
        }
        _ => {}
    }
    project::new_project(name, Some(lang), kind, flags::get().std.as_deref());
    if let Some(t) = template {
        templates::scaffold(&t, &project::current_project_name(), lang);
    }
    if let Some(spec) = compiler {
        toolchain::use_managed(&spec, scope.as_deref(), None);
    }
    if git {
        project::start_repository();
    }
}

fn main() {
    install_broken_pipe_hook();
    let raw: Vec<String> = std::env::args().skip(1).collect();
    // Split on a literal "--" FIRST, before flag extraction ever runs, so
    // anything after it (e.g. `cforge run foo -- --dry-run`) is opaque
    // passthrough for the target program, not a cforge flag to strip out.
    let (cli_args, program_args) = split_on_double_dash(&raw);

    // A bare top-level -h/--help (no command word) is the global screen;
    // once a command word is present, -h/--help means that command's help.
    if cli_args.is_empty() || (cli_args.len() == 1 && wants_subcommand_help(&cli_args)) {
        let (parsed_flags, _) = flags::extract(&cli_args);
        flags::init(parsed_flags);
        usage();
    }

    let cmd_is_help_target = !cli_args[0].starts_with('-');
    if cmd_is_help_target && wants_subcommand_help(&cli_args[1..]) {
        let (parsed_flags, rest) = flags::extract(&cli_args);
        flags::init(parsed_flags);
        let sub = rest.get(1).map(|s| s.as_str());
        subcommand_help(&cli_args[0], sub);
    }

    let (parsed_flags, rest) = flags::extract(&cli_args);
    flags::init(parsed_flags.clone());

    if parsed_flags.help {
        usage();
    }
    if parsed_flags.version {
        version::print(parsed_flags.verbose > 0);
    }
    if rest.is_empty() {
        usage();
    }

    let cmd = rest[0].as_str();
    let args = &rest[1..];
    if parsed_flags.target.is_some() && cmd != "build" {
        usage_error("--target works with `cforge build` only: a program built for another system cannot be run, tested or installed here");
    }

    match cmd {
        "new" => new_command(args),
        "init" => {
            let git = args.iter().any(|a| a == "--git");
            let (lang, _) = split_value_flag(args, "--lang");
            project::init(lang.as_deref().map(project::parse_lang), Kind::Bin, flags::get().std.as_deref());
            if git {
                project::start_repository();
            }
        }
        "info" => project::info(),
        "build" => build::build_cmd(args),
        "run" => {
            let target = args.first().map(|s| s.as_str()).unwrap_or_else(|| {
                usage_error("run requires a target name");
            });
            build::run_cmd(target, &program_args);
        }
        "test" => build::test_cmd(args.first().map(|s| s.as_str())),
        "check" => build::check_cmd(),
        "watch" => {
            let typed: Vec<String> = std::env::args().skip(1).collect();
            if let Err(e) = watch::cmd(&typed) {
                die(&e);
            }
        }
        "bench" => build::bench_cmd(args.first().map(|s| s.as_str())),
        "clean" => build::clean_cmd(args.iter().any(|a| a == "--all")),
        "package" => {
            if let Err(e) = package::cmd(args) {
                die(&e);
            }
        }
        "publish" => {
            if let Err(e) = publish::cmd(args) {
                die(&e);
            }
        }
        "install" => {
            if let Err(e) = install::install_project(args) {
                die(&e);
            }
        }
        "uninstall" => {
            if let Err(e) = install::uninstall_cmd(args) {
                die(&e);
            }
        }
        "bindings" => unavailable(cmd, "not available in this version"),
        "list" | "deps" => {
            unavailable(cmd, "gone: `cforge tree` shows a project's libraries and `cforge search` finds one")
        }
        "add" | "remove" | "lock" | "sync" | "vendor" | "update" | "tree" | "outdated" | "search" => {
            dependency_command(cmd, args)
        }
        "toolchain" => match args.first().map(|s| s.as_str()) {
            Some("list") => toolchain::list(),
            Some("install") => toolchain_install(&args[1..]),
            Some("use") if args.get(1).is_some_and(|a| toolchain::is_managed_spec(a) || a == "system") => {
                let (scope, rest) = split_value_flag(&args[2..], "--scope");
                let (sha256, _) = split_value_flag(&rest, "--sha256");
                toolchain::use_managed(&args[1], scope.as_deref(), sha256.as_deref());
            }
            Some("use") => {
                let lang =
                    args.get(1).map(|s| s.as_str()).unwrap_or_else(|| usage_error("toolchain use requires a language"));
                let compiler =
                    args.get(2).map(|s| s.as_str()).unwrap_or_else(|| usage_error("toolchain use requires a compiler"));
                toolchain::use_compiler(lang, compiler);
            }
            Some("default") => toolchain::default_toolchain(),
            Some("remove") if args.get(1).is_some_and(|a| toolchain::is_managed_spec(a)) => {
                let (scope, _) = split_value_flag(&args[2..], "--scope");
                toolchain::remove_managed(&args[1], scope.as_deref());
            }
            Some("remove") => {
                let compiler = args
                    .get(1)
                    .map(|s| s.as_str())
                    .unwrap_or_else(|| usage_error("toolchain remove requires a compiler name"));
                toolchain::remove(compiler);
            }
            _ => usage_error("expected 'toolchain list|install|use|default|remove'"),
        },
        "doctor" => doctor::run(),
        "migrate" => match migrate::migrate(&std::env::current_dir().unwrap_or_default()) {
            Ok(r) => {
                platform::status("Wrote cforge.toml and cforge.lock.");
                for n in &r.notes {
                    println!("note: {n}");
                }
                if !r.deletable.is_empty() {
                    println!("cforge no longer reads these; delete them when you are happy: {}", r.deletable.join(" "));
                }
            }
            Err(e) => die(&e),
        },
        "lang" => unavailable(cmd, "gone: a project has one language, set in cforge.toml"),
        "config" => unavailable(cmd, "gone: edit the [paths] table in cforge.toml instead"),
        "std" => project::std_cmd(args),
        "generate" => {
            let (lang, remaining) = split_value_flag(args, "--lang");
            let (template, remaining) = split_value_flag(&remaining, "--template");
            if template.is_some() {
                usage_error("generate --template is gone: start a project with 'cforge new <name> --template <t>'");
            }
            let name = remaining.first().map(|s| s.as_str()).unwrap_or("");
            project::generate(name, lang.as_deref().map(project::parse_lang));
        }
        "fmt" => codetools::format(args),
        "lint" => codetools::lint(args),
        "compdb" => codetools::compdb(),
        "doc" => {
            if let Err(e) = docs::cmd() {
                die(&e);
            }
        }
        "self-update" => selfmgmt::update_self(args),
        "self-uninstall" => selfmgmt::uninstall_self(),
        other => usage_error(&format!("unknown command '{other}' (see --help)")),
    }
}

fn toolchain_install(args: &[String]) {
    if args.first().is_some_and(|a| toolchain::is_managed_spec(a)) {
        let (scope, rest) = split_value_flag(&args[1..], "--scope");
        let (sha256, _) = split_value_flag(&rest, "--sha256");
        return toolchain::install_managed(&args[0], scope.as_deref(), sha256.as_deref());
    }
    let lang = args.first().map(|s| s.as_str()).unwrap_or_else(|| usage_error("toolchain install requires a language"));
    let mut compiler = None;
    let mut version = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--compiler" => {
                i += 1;
                compiler = args.get(i).map(|s| s.as_str());
            }
            "--version" => {
                i += 1;
                version = args.get(i).map(|s| s.as_str());
            }
            _ => {}
        }
        i += 1;
    }
    toolchain::install(lang, compiler, version);
}
