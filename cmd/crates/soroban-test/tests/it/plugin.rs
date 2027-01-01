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
mod bindings_plugins {
    use assert_fs::{prelude::*, TempDir};
    use predicates::str::contains;
    use std::os::unix::fs::PermissionsExt;

    fn plugin_dir(plugins: &[(&str, &str)]) -> TempDir {
        let dir = TempDir::new().unwrap();
        for (name, script) in plugins {
            let bin = dir.child(name);
            bin.write_str(&format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(bin.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        dir
    }

    fn bindings(path: &std::path::Path, language: &str) -> assert_cmd::Command {
        let mut cmd = soroban_test::stellar_bin();
        cmd.env("PATH", path)
            .args(["contract", "bindings", language]);
        cmd
    }

    #[test]
    fn language_plugin_receives_its_arguments() {
        let dir = plugin_dir(&[("stellar-contract-bindings-python", r#"echo "args: $*""#)]);
        bindings(dir.path(), "python")
            .args(["--contract-id", "C123", "--output-dir", "out"])
            .assert()
            .success()
            .stdout("args: --contract-id C123 --output-dir out\n");
    }

    #[test]
    fn generic_plugin_receives_the_language_and_arguments() {
        let dir = plugin_dir(&[("stellar-contract-bindings", r#"echo "args: $*""#)]);
        bindings(dir.path(), "swift")
            .args(["--wasm", "x.wasm"])
            .assert()
            .success()
            .stdout("args: swift --wasm x.wasm\n");
    }

    #[test]
    fn language_plugin_takes_precedence_over_generic_plugin() {
        let dir = plugin_dir(&[
            ("stellar-contract-bindings-java", r#"echo "java plugin""#),
            ("stellar-contract-bindings", r#"echo "generic plugin""#),
        ]);
        bindings(dir.path(), "java")
            .assert()
            .success()
            .stdout("java plugin\n");
    }

    #[test]
    fn plugin_exit_code_is_returned() {
        let dir = plugin_dir(&[("stellar-contract-bindings-php", "exit 3")]);
        bindings(dir.path(), "php").assert().code(3);
    }

    #[test]
    fn help_is_forwarded_to_the_plugin() {
        let dir = plugin_dir(&[("stellar-contract-bindings-kmp", r#"echo "args: $*""#)]);
        bindings(dir.path(), "kmp")
            .arg("--help")
            .assert()
            .success()
            .stdout("args: --help\n");
    }

    #[test]
    fn without_a_plugin_the_placeholder_still_points_to_the_external_tool() {
        let dir = plugin_dir(&[]);
        bindings(dir.path(), "python")
            .assert()
            .failure()
            .stderr(contains(
                "python binding generation is not implemented in the stellar-cli",
            ));
    }

    #[test]
    fn built_in_rust_generator_is_not_replaced_by_a_plugin() {
        let dir = plugin_dir(&[("stellar-contract-bindings-rust", r#"echo "plugin ran""#)]);
        bindings(dir.path(), "rust")
            .arg("--help")
            .assert()
            .success()
            .stdout(contains("Generate Rust bindings"));
    }
}
