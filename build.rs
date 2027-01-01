//! Build-time half of the about screen.
//!
//! Records the git commit the executable was built from, the Rust compiler
//! version, and the resolved version of every direct dependency. The results
//! are written to `build_info.rs` in `OUT_DIR`, which `src/ui/about.rs`
//! includes.
//!
//! `PDPW_GIT_HASH` / `PDPW_GIT_DATE` override the git lookup, so builds from a
//! source tarball without `.git` can still stamp a commit.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The manifest directory.
fn manifest_dir() -> String {
    std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR")
}

/// The names of the direct dependencies, read from the `[dependencies]` and
/// target `[target.<cfg>.dependencies]` sections of `Cargo.toml`.
///
/// Cargo does not pass dependency names to the build script. The test
/// `every_dependency_is_listed` in `src/ui/about.rs` checks that this list
/// agrees with `Cargo.toml`, so a new dependency cannot go unlisted.
fn dependency_names() -> Vec<String> {
    let path = Path::new(&manifest_dir()).join("Cargo.toml");
    let text = std::fs::read_to_string(path).expect("read Cargo.toml");
    let mut names = Vec::new();
    let mut in_dependencies = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_dependencies = line == "[dependencies]"
                || (line.starts_with("[target.") && line.ends_with(".dependencies]"));
            continue;
        }
        if in_dependencies && let Some((name, _)) = line.split_once('=') {
            names.push(name.trim().to_owned());
        }
    }
    names.sort();
    names.dedup();
    names
}

/// The resolved version of every direct dependency, read from the root
/// package's dependency list in `Cargo.lock`.
///
/// The lock file lists a dependency as `"name"` when only one version is
/// resolved for it, or as `"name version"` when several are, together with the
/// separate `[[package]]` entries for each version.
fn locked_versions(names: &[String]) -> Vec<(String, String)> {
    let path = Path::new(&manifest_dir()).join("Cargo.lock");
    let text = std::fs::read_to_string(path).expect("read Cargo.lock");
    let mut packages: Vec<(String, String)> = Vec::new();
    let mut name = String::new();
    let mut version = String::new();
    let mut push = |name: &mut String, version: &mut String| {
        if !name.is_empty() {
            packages.push((name.clone(), version.clone()));
        }
        name.clear();
        version.clear();
    };
    for line in text.lines() {
        let line = line.trim();
        if line == "[[package]]" {
            push(&mut name, &mut version);
        } else if let Some(rest) = line.strip_prefix("name = \"") {
            rest.trim_end_matches('"').clone_into(&mut name);
        } else if let Some(rest) = line.strip_prefix("version = \"") {
            rest.trim_end_matches('"').clone_into(&mut version);
        }
    }
    push(&mut name, &mut version);

    let mut resolved = Vec::new();
    for (package, version) in &packages {
        if package != "pdpw" {
            continue;
        }
        for dependency in root_dependencies(&text) {
            let mut parts = dependency.split_whitespace();
            let Some(dep_name) = parts.next() else {
                continue;
            };
            let wanted = parts.next();
            if let Some((_, dep_version)) = packages
                .iter()
                .find(|(n, v)| n == dep_name && wanted.is_none_or(|wanted| v == wanted))
            {
                resolved.push((dep_name.to_owned(), dep_version.clone()));
            }
        }
        let _ = version;
    }
    for name in names {
        if !resolved.iter().any(|(n, _)| n == name) {
            resolved.push((name.clone(), "??".to_owned()));
        }
    }
    resolved.sort();
    resolved.dedup();
    resolved
}

/// The `dependencies = [...]` strings of the root package in `Cargo.lock`.
fn root_dependencies(lock: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut in_root = false;
    let mut in_list = false;
    for line in lock.lines() {
        let trimmed = line.trim();
        if trimmed == "[[package]]" {
            in_root = false;
            in_list = false;
        } else if trimmed == "name = \"pdpw\"" {
            in_root = true;
        } else if in_root && trimmed == "dependencies = [" {
            in_list = true;
        } else if in_list {
            if trimmed == "]" {
                in_list = false;
            } else if let Some(rest) = trimmed.strip_prefix('"') {
                result.push(rest.trim_end_matches(',').trim_end_matches('"').to_owned());
            }
        }
    }
    result
}

/// Run `git <args>` in the manifest directory; `None` when git is missing,
/// the directory is not a work tree, or the command fails.
fn git_output(args: &[&str]) -> Option<Vec<u8>> {
    let output = Command::new("git")
        .args(args)
        .current_dir(manifest_dir())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(output.stdout)
}

fn git(args: &[&str]) -> Option<String> {
    let output = git_output(args)?;
    let text = std::str::from_utf8(&output).ok()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// Register Git metadata and tracked worktree files as build-script inputs.
/// Git resolves paths here so linked worktrees and separate git dirs work too.
fn watch_git_inputs() {
    let manifest = PathBuf::from(manifest_dir());
    let Some(root) = git(&["rev-parse", "--show-toplevel"]) else {
        // A source archive, or git is unavailable. Do not watch a missing
        // .git path: Cargo treats missing inputs as perpetually changed.
        return;
    };
    let root = PathBuf::from(root);
    let watch_git_path = |name: &str| {
        if let Some(path) = git(&["rev-parse", "--git-path", name]) {
            let path = manifest.join(path);
            if path.exists() {
                println!("cargo::rerun-if-changed={}", path.display());
            }
        }
    };
    watch_git_path("HEAD");
    watch_git_path("index");
    watch_git_path("packed-refs");
    if let Some(reference) = git(&["symbolic-ref", "-q", "HEAD"])
        && let Some(path) = git(&["rev-parse", "--git-path", &reference])
    {
        let path = manifest.join(path);
        if path.exists() {
            println!("cargo::rerun-if-changed={}", path.display());
        } else {
            // A packed or unborn ref can later be created as a loose ref.
            // Watch its nearest existing parent rather than a missing path.
            if let Some(parent) = path.ancestors().skip(1).find(|p| p.is_dir()) {
                println!("cargo::rerun-if-changed={}", parent.display());
            }
        }
    }

    // Cargo does not otherwise rerun a build script for source edits once
    // explicit rerun directives are emitted. Git's status ignores untracked
    // files, so watch the index's tracked paths rather than the whole tree.
    if let Some(paths) = git_output(&["ls-files", "--cached", "--full-name", "-z", "--", ":/"]) {
        for path in paths
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
        {
            if let Ok(path) = std::str::from_utf8(path) {
                // Cargo's line-based protocol cannot express newlines in paths.
                if !path.contains(['\n', '\r']) {
                    println!("cargo::rerun-if-changed={}", root.join(path).display());
                }
            }
        }
    }
}

/// An environment override for a build stamp, if set and non-empty.
fn env_override(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// `(hash, commit, date)`: the short hash (with a `-dirty` suffix when the
/// work tree has uncommitted tracked changes), the full hash, and the commit
/// date.
fn git_info() -> (String, String, String) {
    let full = env_override("PDPW_GIT_HASH").or_else(|| git(&["rev-parse", "HEAD"]));
    let date =
        env_override("PDPW_GIT_DATE").or_else(|| git(&["show", "-s", "--format=%cs", "HEAD"]));
    let dirty = env_override("PDPW_GIT_HASH").is_none()
        && git(&["status", "--porcelain", "--untracked-files=no"])
            .is_some_and(|status| !status.is_empty());
    let unknown = || "unknown".to_owned();
    match full {
        None => (unknown(), unknown(), date.unwrap_or_else(unknown)),
        Some(full) => {
            let hash = if dirty {
                format!("{}-dirty", full.chars().take(12).collect::<String>())
            } else {
                full.clone()
            };
            (hash, full, date.unwrap_or_else(unknown))
        }
    }
}

/// The `rustc --version` line of the compiler running this build.
fn rustc_version() -> String {
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_owned());
    Command::new(rustc)
        .arg("--version")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| "unknown".to_owned())
}

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=Cargo.toml");
    println!("cargo::rerun-if-changed=Cargo.lock");
    println!("cargo::rerun-if-env-changed=PDPW_GIT_HASH");
    println!("cargo::rerun-if-env-changed=PDPW_GIT_DATE");
    watch_git_inputs();

    let (hash, commit, date) = git_info();
    let rustc = rustc_version();
    let dependencies = locked_versions(&dependency_names());

    let mut out = String::from("// Generated by build.rs; do not edit.\n");
    let _ = writeln!(out, "pub const GIT_HASH: &str = {hash:?};");
    let _ = writeln!(out, "pub const GIT_COMMIT: &str = {commit:?};");
    let _ = writeln!(out, "pub const GIT_DATE: &str = {date:?};");
    let _ = writeln!(out, "pub const RUSTC_VERSION: &str = {rustc:?};");
    let _ = writeln!(out, "pub const DEPENDENCIES: &[(&str, &str)] = &[");
    for (name, version) in &dependencies {
        let _ = writeln!(out, "    ({name:?}, {version:?}),");
    }
    let _ = writeln!(out, "];");

    let out_dir = std::env::var("OUT_DIR").expect("cargo sets OUT_DIR");
    std::fs::write(Path::new(&out_dir).join("build_info.rs"), out).expect("write build info");
}
