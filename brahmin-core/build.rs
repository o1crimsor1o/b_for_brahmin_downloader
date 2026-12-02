use std::{env, process::Command};

fn output(command: &mut Command) -> Option<String> {
    let result = command.output().ok()?;
    if !result.status.success() {
        return None;
    }
    let value = String::from_utf8(result.stdout).ok()?;
    let value = value.trim();
    (!value.is_empty() && !value.chars().any(char::is_control)).then(|| value.to_owned())
}

fn watch_git(path: &str) {
    if let Some(path) = output(Command::new("git").args(["rev-parse", "--git-path", path]))
        && std::path::Path::new(&path).exists()
    {
        println!("cargo:rerun-if-changed={path}");
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=RUSTC");
    println!(
        "cargo:rustc-env=BRAHMIN_BUILD_TARGET={}",
        env::var("TARGET").unwrap()
    );
    println!(
        "cargo:rustc-env=BRAHMIN_BUILD_PROFILE={}",
        env::var("PROFILE").unwrap()
    );

    if let Some(compiler) =
        env::var_os("RUSTC").and_then(|rustc| output(Command::new(rustc).arg("--version")))
    {
        println!("cargo:rustc-env=BRAHMIN_BUILD_COMPILER={compiler}");
    }

    watch_git("HEAD");
    watch_git("packed-refs");
    if let Some(reference) = output(Command::new("git").args(["symbolic-ref", "-q", "HEAD"])) {
        watch_git(&reference);
    }
    if let Some(revision) = output(Command::new("git").args(["rev-parse", "--short=12", "HEAD"])) {
        println!("cargo:rustc-env=BRAHMIN_BUILD_REVISION={revision}");
    }
    if let Some(date) = output(Command::new("git").args(["show", "-s", "--format=%cs", "HEAD"])) {
        println!("cargo:rustc-env=BRAHMIN_BUILD_REVISION_DATE={date}");
    }
}
