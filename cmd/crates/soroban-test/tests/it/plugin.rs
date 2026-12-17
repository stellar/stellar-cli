/*
This function calls the stellar executable via cargo and checks that the output
is correct. The PATH environment variable is set to include the target/bin
directory, so that the stellar executable can be found.
*/

use std::{ffi::OsString, path::PathBuf};

#[test]
fn soroban_hello() {
    // Add the target/bin directory to the iterator of paths
    let paths = get_paths();
    // Call soroban with the PATH variable set to include the target/bin directory
    soroban_test::stellar_bin()
        .arg("hello")
        .env("PATH", &paths)
        .assert()
        .stdout("Hello, world!\n");
}

#[test]
fn stellar_bye() {
    // Add the target/bin directory to the iterator of paths
    let paths = get_paths();
    // Call soroban with the PATH variable set to include the target/bin directory
    soroban_test::stellar_bin()
        .arg("bye")
        .env("PATH", &paths)
        .assert()
        .stdout("Bye, world!\n");
}

#[test]
fn list() {
    // Call `stellar plugin ls` with the PATH variable set to include the target/bin directory
    soroban_test::stellar_bin()
        .arg("plugin")
        .arg("ls")
        .env("PATH", get_paths())
        .assert()
        .stdout(predicates::str::contains("hello"))
        .stdout(predicates::str::contains("bye"));
}

#[test]
#[cfg(not(unix))]
fn has_no_path() {
    // Call soroban with the PATH variable set to include just target/bin directory
    soroban_test::stellar_bin()
        .arg("hello")
        .env("PATH", target_bin())
        .assert()
        .stdout("Hello, world!\n");
}

#[test]
#[cfg(not(windows))]
fn has_no_path_failure() {
    // Call soroban with the PATH variable set to include just target/bin directory
    soroban_test::stellar_bin()
        .arg("hello")
        .assert()
        .stderr(predicates::str::contains("unrecognized subcommand 'hello'"));
}

fn target_bin() -> PathBuf {
    // Get the current working directory
    let current_dir = std::env::current_dir().unwrap();

    // Create a path to the target/bin directory
    current_dir
        .join("../../../target/bin")
        .canonicalize()
        .unwrap()
}

fn get_paths() -> OsString {
    let target_bin_path = target_bin();
    // Get the current PATH environment variable
    let path_key = std::env::var_os("PATH");
    if let Some(path_key) = path_key {
        // Create an iterator of paths from the PATH environment variable
        let current_paths = std::env::split_paths(&path_key);
        std::env::join_paths(current_paths.chain(vec![target_bin_path])).unwrap()
    } else {
        target_bin_path.into()
    }
}

#[cfg(unix)]
mod ts_bindings_plugin {
    use assert_fs::{prelude::*, TempDir};
    use predicates::str::contains;
    use std::os::unix::fs::PermissionsExt;

    fn fake_plugin(script: &str) -> TempDir {
        let dir = TempDir::new().unwrap();
        let bin = dir.child("stellar-contract-bindings-typescript");
        bin.write_str(&format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(bin.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        dir
    }

    fn typescript(path: &std::path::Path, opt_in: &str) -> assert_cmd::Command {
        let mut cmd = soroban_test::stellar_bin();
        cmd.env("PATH", path)
            .env("STELLAR_TS_BINDINGS_PLUGIN", opt_in)
            .args(["-q", "contract", "bindings", "typescript"]);
        cmd
    }

    #[test]
    fn forwards_args() {
        let dir = fake_plugin(r#"echo "args: $*""#);
        typescript(dir.path(), "true")
            .args(["--timeout", "5", "--wasm", "x.wasm"])
            .assert()
            .success()
            .stdout("args: --timeout 5 --wasm x.wasm\n");
    }

    #[test]
    fn forwards_exit_code() {
        let dir = fake_plugin("exit 3");
        typescript(dir.path(), "1").assert().code(3);
    }

    #[test]
    fn exits_with_signal_code() {
        let dir = fake_plugin("kill -INT $$");
        typescript(dir.path(), "true").assert().code(130);
    }

    #[test]
    fn missing_plugin() {
        let dir = TempDir::new().unwrap();
        typescript(dir.path(), "true")
            .assert()
            .failure()
            .stderr(contains(
                "`stellar-contract-bindings-typescript` not found in PATH",
            ));
    }

    #[test]
    fn not_opted_in_runs_native() {
        let dir = fake_plugin(r#"echo "plugin ran""#);
        typescript(dir.path(), "false")
            .assert()
            .failure()
            .stdout("")
            .stderr(contains("--output-dir <OUTPUT_DIR>"));
    }
}
