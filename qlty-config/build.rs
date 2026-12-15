// From https://github.com/denoland/deno
// MIT License
//
// Copyright 2018-2023 the Deno authors
//
// Permission is hereby granted, free of charge, to any person obtaining a copy of
// this software and associated documentation files (the "Software"), to deal in
// the Software without restriction, including without limitation the rights to
// use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of
// the Software, and to permit persons to whom the Software is furnished to do so,
// subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS
// FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
// COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
// IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN
// CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

use std::path::PathBuf;

fn git_commit_oid(directory: &str) -> String {
    if let Ok(output) = std::process::Command::new("git")
        .arg("rev-list")
        .arg("-1")
        .arg("HEAD")
        .current_dir(directory)
        .output()
    {
        if output.status.success() {
            std::str::from_utf8(&output.stdout[..7])
                .unwrap()
                .to_string()
        } else {
            // When not in git repository
            "community".to_string()
        }
    } else {
        panic!("Failed to run git command");
    }
}

#[path = "src/version_stamp.rs"]
mod version_stamp;

fn git_describe(directory: &str) -> Option<String> {
    let output = std::process::Command::new("git")
        .args(["describe", "--tags", "--match", "v[0-9]*.[0-9]*.[0-9]*"])
        .current_dir(directory)
        .output()
        .ok()?;

    if output.status.success() {
        String::from_utf8(output.stdout).ok()
    } else {
        None
    }
}

// The release sets QLTY_BUILD_VERSION; any other build takes its version from the nearest release tag.
// Without either, a release build fails, because a qlty at 0.0.0 refuses every qlty.toml that sets cli_version. A debug
// build doesn't check cli_version, so it reports 0.0.0.
fn qlty_version(directory: &str) -> String {
    let source = std::env::var("QLTY_BUILD_VERSION")
        .ok()
        .filter(|version| !version.trim().is_empty())
        .or_else(|| git_describe(directory))
        .unwrap_or_else(|| {
            if std::env::var("PROFILE").as_deref() == Ok("release") {
                panic!("No vX.Y.Z tag is reachable and QLTY_BUILD_VERSION is unset, so this release build has no version. Fetch the tags with `git fetch --tags`, or set QLTY_BUILD_VERSION.");
            }
            println!("cargo:warning=No vX.Y.Z tag is reachable and QLTY_BUILD_VERSION is unset, so this qlty reports version 0.0.0. Fetch the tags with `git fetch --tags`, or set QLTY_BUILD_VERSION.");
            "0.0.0".to_string()
        });

    match version_stamp::version_from_describe(&source) {
        Ok(version) => version.to_string(),
        Err(error) => panic!("Unable to build a version from {source:?}: {error}"),
    }
}

fn git_common_dir(directory: &str) -> Option<PathBuf> {
    let output = std::process::Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .current_dir(directory)
        .output()
        .ok()?;

    if output.status.success() {
        Some(PathBuf::from(String::from_utf8(output.stdout).ok()?.trim()))
    } else {
        None
    }
}

// Rerun when tags change, so fetching a new release tag updates the version. Watching HEAD too would also refresh the
// commit count after the tag, but would rebuild every crate that depends on this one after each commit.
fn watch_release_tags(directory: &str) {
    let Some(common_dir) = git_common_dir(directory) else {
        return;
    };

    for path in [common_dir.join("refs/tags"), common_dir.join("packed-refs")] {
        if path.exists() {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
}

fn main() {
    // Naming any trigger turns off cargo's default of rerunning when a file in the package changes, so name it too
    println!("cargo:rerun-if-changed=.");
    println!("cargo:rerun-if-env-changed=QLTY_BUILD_VERSION");
    watch_release_tags(".");

    println!("cargo:rustc-env=GIT_COMMIT_QLTY={}", git_commit_oid("."));
    println!("cargo:rustc-env=QLTY_VERSION={}", qlty_version("."));

    println!(
        "cargo:rustc-env=BUILD_PROFILE={}",
        std::env::var("PROFILE").unwrap()
    );

    let build_date = chrono::Utc::now().format("%Y-%m-%d").to_string();
    println!("cargo:rustc-env=BUILD_DATE={}", build_date);
}
