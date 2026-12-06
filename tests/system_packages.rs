//! `.deb` and `.rpm` through the compiled `cforge` binary. The real checks run on
//! Linux and use dpkg-deb and rpm when the machine has them (CI installs rpm):
//! `cargo test --test system_packages -- --ignored --nocapture`.
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn scratch(label: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cforge_syspkg_{label}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn run(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cforge"))
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .expect("failed to launch")
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

fn have(tool: &str) -> bool {
    Command::new(tool).arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok()
}

fn out(cmd: &mut Command) -> String {
    let o = cmd.output().expect("tool failed to start");
    assert!(o.status.success(), "{cmd:?}:\n{}", text(&o));
    text(&o)
}

#[test]
fn bad_formats_and_other_systems_are_refused_before_any_build() {
    let base = scratch("refuse");
    let bad = run(&base, &["package", "--format", "zip2"]);
    assert!(!bad.status.success() && text(&bad).contains("unknown --format"), "{}", text(&bad));
    if !cfg!(target_os = "linux") {
        let new = run(&base, &["new", "p", "--lang", "c", "--template", "console-app"]);
        assert!(new.status.success(), "{}", text(&new));
        let deb = run(&base.join("p"), &["package", "--format", "deb"]);
        assert!(!deb.status.success() && text(&deb).contains("run `cforge package` on Linux"), "{}", text(&deb));
    }
    if !cfg!(windows) {
        let new = run(&base, &["new", "q", "--lang", "c", "--template", "console-app"]);
        assert!(new.status.success(), "{}", text(&new));
        let msi = run(&base.join("q"), &["package", "--format", "msi"]);
        assert!(!msi.status.success() && text(&msi).contains("on Windows"), "{}", text(&msi));
    }
}

#[test]
#[ignore = "builds with the system compiler; checks with dpkg-deb and rpm where present"]
fn a_real_project_becomes_an_installable_deb_and_rpm() {
    if !cfg!(target_os = "linux") {
        return;
    }
    let base = scratch("real");
    assert!(run(&base, &["new", "hello", "--lang", "c", "--template", "console-app"]).status.success());
    let p = base.join("hello");
    let toml = std::fs::read_to_string(p.join("cforge.toml")).unwrap().replace(
        "[project]",
        "[project]\ndescription = \"Says hello\"\nmaintainer = \"Dev <dev@example.org>\"\nlicense = \"MIT\"",
    );
    std::fs::write(p.join("cforge.toml"), toml).unwrap();
    std::fs::write(p.join("LICENSE"), "MIT\n").unwrap();

    let deb = run(&p, &["package", "--format", "deb"]);
    assert!(deb.status.success(), "{}", text(&deb));
    let deb_file = std::fs::read_dir(p.join("build/package"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|f| f.extension().is_some_and(|x| x == "deb"))
        .expect("a .deb");
    let rpm = run(&p, &["package", "--format", "rpm"]);
    assert!(rpm.status.success(), "{}", text(&rpm));
    let rpm_file = std::fs::read_dir(p.join("build/package"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|f| f.extension().is_some_and(|x| x == "rpm"))
        .expect("an .rpm");
    // The same inputs give the same bytes.
    let first = std::fs::read(&deb_file).unwrap();
    assert!(run(&p, &["package", "--format", "deb"]).status.success());
    assert_eq!(first, std::fs::read(&deb_file).unwrap(), "a .deb must be reproducible");

    if have("dpkg-deb") {
        let info = out(Command::new("dpkg-deb").arg("--info").arg(&deb_file));
        assert!(info.contains("Package: hello") && info.contains("Maintainer: Dev <dev@example.org>"), "{info}");
        let contents = out(Command::new("dpkg-deb").arg("--contents").arg(&deb_file));
        assert!(contents.contains("./usr/bin/hello") || contents.contains("usr/bin/hello"), "{contents}");
        let root = base.join("deb-root");
        out(Command::new("dpkg-deb").arg("-x").arg(&deb_file).arg(&root));
        // It must start (exit code unimportant: the template may want arguments).
        let ran = Command::new(root.join("usr/bin/hello")).output().expect("the program from the package must start");
        println!("hello from the .deb exited with {:?}", ran.status.code());
        assert!(ran.status.code().is_some(), "killed by a signal: {}", text(&ran));
    } else {
        println!("dpkg-deb not found: .deb not checked by dpkg");
    }
    if have("rpm") {
        let info = out(Command::new("rpm").args(["-qip"]).arg(&rpm_file));
        assert!(info.contains("Name        : hello") && info.contains("Version     : 0.1.0"), "{info}");
        let list = out(Command::new("rpm").args(["-qlp"]).arg(&rpm_file));
        assert!(list.contains("/usr/bin/hello"), "{list}");
        let verbose = Command::new("rpm").args(["-Kv", "--nosignature"]).arg(&rpm_file).output().unwrap();
        println!("rpm -Kv:\n{}", text(&verbose));
        let check = out(Command::new("rpm").args(["-K", "--nosignature"]).arg(&rpm_file));
        println!("rpm -K: {check}");
        assert!(!check.to_lowercase().contains("not ok"), "{check}\n{}", text(&verbose));
    } else {
        println!("rpm not found: .rpm not checked by rpm");
    }
}

#[test]
#[ignore = "builds with the system compiler; installs with msiexec (Windows, needs administrator)"]
fn a_real_project_becomes_an_msi_that_installs_runs_and_uninstalls() {
    if !cfg!(windows) {
        return;
    }
    let base = scratch("msi");
    assert!(run(&base, &["new", "hello", "--lang", "c", "--template", "console-app"]).status.success());
    let p = base.join("hello");
    let toml = std::fs::read_to_string(p.join("cforge.toml"))
        .unwrap()
        .replace("[project]", "[project]\ndescription = \"Says hello\"\nmaintainer = \"Dev\"\nlicense = \"MIT\"");
    std::fs::write(p.join("cforge.toml"), toml).unwrap();
    std::fs::write(p.join("LICENSE"), "MIT\n").unwrap();
    let pkg = run(&p, &["package", "--format", "msi"]);
    assert!(pkg.status.success(), "{}", text(&pkg));
    let msi = p.join("build/package/hello-0.1.0.msi");
    assert!(msi.is_file(), "{msi:?}");
    let first = std::fs::read(&msi).unwrap();
    assert!(run(&p, &["package", "--format", "msi"]).status.success());
    assert_eq!(first, std::fs::read(&msi).unwrap(), "an .msi must be reproducible");

    // msiexec rejects a path that mixes / and \ (error 1619): spell it with backslashes only.
    let win = |p: &Path| PathBuf::from(p.to_string_lossy().replace('/', "\\"));
    let msiexec_of = |msi: &Path, flag: &str, log: &str| {
        let log = win(&base.join(log));
        let status =
            Command::new("msiexec").arg(flag).arg(win(msi)).args(["/qn", "/l*v"]).arg(&log).status().expect("msiexec");
        let text = std::fs::read(&log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        (status.code(), text)
    };
    let msiexec = |flag: &str, log: &str| msiexec_of(&msi, flag, log);
    let powershell = |script: &str| {
        let o = Command::new("powershell").args(["-NoProfile", "-Command", script]).output().expect("powershell");
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    let machine_path = || powershell("[Environment]::GetEnvironmentVariable('Path','Machine')");
    let installed = || {
        powershell(
            "(Get-ItemProperty 'HKLM:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\*' \
             | Where-Object { $_.DisplayName -eq 'hello' } | ForEach-Object { $_.DisplayVersion }) -join ','",
        )
    };
    let program = std::path::Path::new(&std::env::var("ProgramFiles").unwrap_or("C:\\Program Files".into()))
        .join("hello")
        .join("bin")
        .join("hello.exe");
    let (code, log) = msiexec("/i", "install.log");
    if !matches!(code, Some(0) | Some(3010)) {
        // Ask Windows Installer itself why it will not open the package.
        let script = format!(
            "$ErrorActionPreference='Stop'; try {{ $i = New-Object -ComObject WindowsInstaller.Installer; \
             $db = $i.GetType().InvokeMember('OpenDatabase','InvokeMethod',$null,$i,@('{}',0)); \
             foreach ($t in 'Property','Directory','Component','Feature','File','Media') {{ \
               try {{ $v = $db.OpenView('SELECT * FROM ' + $t); $v.Execute(); $n=0; while ($v.Fetch() -ne $null) {{ $n++ }}; \"$t rows: $n\" }} \
               catch {{ \"$t failed: $($_.Exception.Message)\" }} }} }} catch {{ \"open failed: $($_.Exception.Message)\" }}",
            msi.display()
        );
        let why = Command::new("powershell")
            .args(["-NoProfile", "-Command", &script])
            .output()
            .map(|o| text(&o))
            .unwrap_or_default();
        panic!("install failed with {code:?}:\n{log}\nWindows Installer says:\n{why}");
    }
    assert!(program.is_file(), "{program:?} was not installed:\n{log}");
    let ran = Command::new(&program).output().expect("the installed program must start");
    println!("installed hello.exe exited with {:?}", ran.status.code());
    let bin = program.parent().unwrap().to_string_lossy().to_string();
    let lower = |s: String| s.to_lowercase();
    assert!(lower(machine_path()).contains(&lower(bin.clone())), "{bin} is not on the machine PATH:\n{log}");
    assert_eq!(installed(), "0.1.0");

    // A newer package replaces the installed one; an older one is refused.
    let toml =
        std::fs::read_to_string(p.join("cforge.toml")).unwrap().replace("version = \"0.1.0\"", "version = \"0.2.0\"");
    std::fs::write(p.join("cforge.toml"), toml).unwrap();
    assert!(run(&p, &["package", "--format", "msi"]).status.success());
    let newer = p.join("build/package/hello-0.2.0.msi");
    let (code, log) = msiexec_of(&newer, "/i", "upgrade.log");
    assert!(matches!(code, Some(0) | Some(3010)), "upgrade failed with {code:?}:\n{log}");
    assert_eq!(installed(), "0.2.0", "the old version must be gone:\n{log}");
    let (code, _) = msiexec("/i", "downgrade.log");
    assert!(!matches!(code, Some(0) | Some(3010)), "installing an older version over a newer one must fail");
    assert_eq!(installed(), "0.2.0");

    let (code, log) = msiexec_of(&newer, "/x", "uninstall.log");
    assert!(matches!(code, Some(0) | Some(3010)), "uninstall failed with {code:?}:\n{log}");
    assert!(!program.exists(), "{program:?} is still there after uninstall");
    assert!(!lower(machine_path()).contains(&lower(bin)), "the PATH entry is still there after uninstall");
    assert_eq!(installed(), "");
}
