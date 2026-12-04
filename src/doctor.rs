//! `cforge doctor`: is there a compiler, and does it support the project's standard?
use crate::color::{green, red, yellow};
use crate::manifest::{self, Lang};
use crate::platform::{c_compiler, compiler_version, cxx_compiler, has_compiler, os, probe_std, run_capture, Os};
use std::path::Path;

fn check(name: &str, compiler: &str, pinned: Option<(&str, &str)>) {
    if !has_compiler(compiler) {
        println!("{name}: {} (run: cforge toolchain install {name})", red("missing"));
        return;
    }
    let version = compiler_version(compiler).unwrap_or_default();
    let first = version.lines().next().unwrap_or("");
    match pinned {
        Some((std, lang)) if !probe_std(compiler, &format!("-std={std}"), lang) => println!(
            "{name}: {} ({compiler} is present, but the project's standard {std} isn't supported — run 'cforge std <lower>' or upgrade the compiler)",
            red("version mismatch")
        ),
        _ => println!("{name}: {} ({compiler}: {first})", green("ok")),
    }
}

pub fn run() {
    let project = manifest::load(Path::new(".")).ok().map(|m| (m.project.language, m.project.standard));
    let pin = |lang: Lang, probe_lang: &'static str| match &project {
        Some((l, s)) if *l == lang => Some((s.clone(), probe_lang)),
        _ => None,
    };
    let c_pin = pin(Lang::C, "c");
    let cxx_pin = pin(Lang::Cpp, "c++");
    check("c", &c_compiler(), c_pin.as_ref().map(|(s, l)| (s.as_str(), *l)));
    check("cpp", &cxx_compiler(), cxx_pin.as_ref().map(|(s, l)| (s.as_str(), *l)));
    if os() == Os::Macos {
        if let Some(v) = run_capture("xcrun", &["--sdk", "macosx", "--show-sdk-version"]) {
            println!("sdk: MacOSX{v}.sdk");
        }
    }
    if project.is_none() {
        println!("{}", yellow("no cforge.toml here: run 'cforge init' to start a project"));
    }
}
