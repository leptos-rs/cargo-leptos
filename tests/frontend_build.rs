// Like the other full builds, this needs the wasm32-unknown-unknown target.
#![cfg(all(unix, feature = "full_tests"))]

use std::{env, fs, os::unix::fs::PermissionsExt, process::Command};
use temp_dir::TempDir;

#[test]
fn frontend_only_reports_sass_failure() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(
        root.join("Cargo.toml"),
        r#"[package]
name = "probe"
version = "0.1.0"
edition = "2021"

[lib]
crate-type = ["cdylib"]

[package.metadata.leptos]
style-file = "main.scss"
"#,
    )
    .unwrap();
    fs::write(root.join(".env"), "").unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
    fs::write(root.join("src/lib.rs"), "").unwrap();
    fs::write(root.join("main.scss"), "body { color: red }").unwrap();

    // Keep the tools local to the child process and avoid any downloads.
    let tool = |name: &str, script: &str| {
        let path = root.join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    };
    tool(
        "wasm-bindgen",
        "touch target/site/pkg/probe_bg.wasm target/site/pkg/probe.js",
    );
    let paths = env::var_os("PATH").unwrap();
    let mut build = Command::new(env!("CARGO_BIN_EXE_cargo-leptos"));
    // Do not inherit site paths or tool overrides from a developer's project.
    build.env_clear();
    for key in ["HOME", "CARGO_HOME", "RUSTUP_HOME", "RUSTUP_TOOLCHAIN"] {
        if let Some(value) = env::var_os(key) {
            build.env(key, value);
        }
    }
    build
        .current_dir(root)
        .env(
            "PATH",
            env::join_paths(std::iter::once(root.to_owned()).chain(env::split_paths(&paths)))
                .unwrap(),
        )
        .args(["build", "--frontend-only", "--cargo-offline"]);

    tool("sass", "echo 'example Sass error' >&2; exit 37");
    let failed = build.output().unwrap();
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(!failed.status.success());
    assert!(stderr.contains("probe: style failed"), "{stderr}");
    assert!(
        stderr.contains("Dart Sass failed (exit status: 37)"),
        "{stderr}"
    );
    assert!(stderr.contains("example Sass error"), "{stderr}");

    tool("sass", "cat \"$1\"");
    let success = build.output().unwrap();
    assert!(
        success.status.success(),
        "{}",
        String::from_utf8_lossy(&success.stderr)
    );
    assert!(root.join("target/site/pkg/probe.css").is_file());
}
