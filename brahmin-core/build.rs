//! Captures build identity for the About screens.
//!
//! Sets the `BRAHMIN_BUILD_*` compile-time variables (target, profile, compiler, Git revision, and
//! revision date). Git values are left unset when the source tree has no Git metadata, as in a
//! release tarball, so readers must use `option_env!` for them.

use std::{env, process::Command};

/// Runs a command and returns its trimmed standard output.
///
/// Returns `None` when the command cannot run, fails, or prints nothing. Output with control
/// characters is rejected because a newline could inject another `cargo:` directive.
fn output(command: &mut Command) -> Option<String> {
    let result = command.output().ok()?;
    if !result.status.success() {
        return None;
    }
    let value = String::from_utf8(result.stdout).ok()?;
    let value = value.trim();
    (!value.is_empty() && !value.chars().any(char::is_control)).then(|| value.to_owned())
}

/// Reruns this script when the given path inside the Git directory changes, if it exists.
///
/// Resolving through `git rev-parse` keeps this correct in linked worktrees, where `.git` is a
/// file.
fn watch_git(path: &str) {
    if let Some(path) = output(Command::new("git").args(["rev-parse", "--git-path", path]))
        && std::path::Path::new(&path).exists()
    {
        println!("cargo:rerun-if-changed={path}");
    }
}

/// Emits the rerun rules and the `BRAHMIN_BUILD_*` variables. Panics if Cargo does not set `TARGET`
/// or `PROFILE`.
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

    // A commit changes the branch ref rather than HEAD, so watch both, plus packed-refs for packed
    // branches.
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
