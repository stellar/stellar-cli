use predicates::prelude::{predicate, PredicateBooleanExt};
use soroban_test::TestEnv;
use std::path::{Path, PathBuf};

const WARNING: &str = "settings.dotenv_parent_resolution is not set";

fn write_config(dir: &Path, contents: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("config.toml"), contents).unwrap();
}

// Writes `.env` at the sandbox root and returns a nested working directory.
fn nested_cwd_with_parent_env(e: &TestEnv, contents: &str) -> PathBuf {
    std::fs::write(e.dir().join(".env"), contents).unwrap();
    let cwd = e.dir().join("a").join("b");
    std::fs::create_dir_all(&cwd).unwrap();
    cwd
}

#[test]
fn parent_env_is_loaded_when_parent_resolution_is_enabled() {
    let e = TestEnv::default();
    write_config(
        &e.config_dir(),
        "[settings]\ndotenv_parent_resolution = true\n",
    );
    let cwd = nested_cwd_with_parent_env(&e, "STELLAR_NETWORK=dotenvnet\n");

    e.new_assert_cmd("env")
        .current_dir(cwd)
        .assert()
        .success()
        .stdout(predicate::str::contains("STELLAR_NETWORK=dotenvnet"))
        .stderr(predicate::str::contains(WARNING).not());
}

#[test]
fn parent_env_is_ignored_when_parent_resolution_is_disabled() {
    let e = TestEnv::default();
    let cwd = nested_cwd_with_parent_env(&e, "STELLAR_NETWORK=dotenvnet\n");

    e.new_assert_cmd("env")
        .current_dir(cwd)
        .assert()
        .success()
        .stdout(predicate::str::contains("dotenvnet").not())
        .stderr(predicate::str::contains(WARNING).not());
}

#[test]
fn cwd_env_is_loaded_when_parent_resolution_is_disabled() {
    let e = TestEnv::default();
    std::fs::write(e.dir().join(".env"), "STELLAR_NETWORK=dotenvnet\n").unwrap();

    e.new_assert_cmd("env")
        .assert()
        .success()
        .stdout(predicate::str::contains("STELLAR_NETWORK=dotenvnet"));
}

#[test]
fn warns_and_loads_parent_env_when_parent_resolution_is_unset() {
    let e = TestEnv::default();
    write_config(&e.config_dir(), "[defaults]\nnetwork = \"confignet\"\n");
    let cwd = nested_cwd_with_parent_env(&e, "STELLAR_CONTRACT_ID=dotenvid\n");

    e.new_assert_cmd("env")
        .current_dir(cwd)
        .assert()
        .success()
        .stdout(predicate::str::contains("STELLAR_CONTRACT_ID=dotenvid"))
        .stderr(
            predicate::str::contains(WARNING)
                .and(predicate::str::contains(
                    "  +[settings]\n  +dotenv_parent_resolution = false\n",
                ))
                .and(predicate::str::contains("confignet").not()),
        );
}

#[test]
fn warning_adds_settings_table_when_missing() {
    let e = TestEnv::default();
    std::fs::remove_file(e.config_dir().join("config.toml")).unwrap();

    e.new_assert_cmd("env")
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "  +[settings]\n  +dotenv_parent_resolution = false\n",
        ));
}

#[test]
fn quiet_suppresses_warning() {
    let e = TestEnv::default();
    std::fs::remove_file(e.config_dir().join("config.toml")).unwrap();

    e.new_assert_cmd("env")
        .arg("--quiet")
        .assert()
        .success()
        .stderr(predicate::str::contains(WARNING).not());
}

#[test]
fn reads_parent_resolution_from_config_dir_flag() {
    let e = TestEnv::default();
    std::fs::remove_file(e.config_dir().join("config.toml")).unwrap();
    let config_dir = e.dir().join("custom-config");
    write_config(
        &config_dir,
        "[settings]\ndotenv_parent_resolution = false\n",
    );
    let cwd = nested_cwd_with_parent_env(&e, "STELLAR_NETWORK=dotenvnet\n");

    e.new_assert_cmd("env")
        .current_dir(cwd)
        .arg("--config-dir")
        .arg(&config_dir)
        .assert()
        .success()
        .stdout(predicate::str::contains("dotenvnet").not())
        .stderr(predicate::str::contains(WARNING).not());
}

#[test]
fn reads_parent_resolution_from_config_home_set_in_cwd_env_file() {
    let e = TestEnv::default();
    std::fs::remove_file(e.config_dir().join("config.toml")).unwrap();
    let config_home = e.dir().join("dotenv-config");
    write_config(
        &config_home,
        "[settings]\ndotenv_parent_resolution = false\n",
    );
    let cwd = nested_cwd_with_parent_env(&e, "STELLAR_CONTRACT_ID=parentid\n");
    std::fs::write(
        cwd.join(".env"),
        format!("STELLAR_CONFIG_HOME='{}'\n", config_home.display()),
    )
    .unwrap();

    e.new_assert_cmd("env")
        .current_dir(cwd)
        .env_remove("STELLAR_CONFIG_HOME")
        .assert()
        .success()
        .stdout(predicate::str::contains("parentid").not())
        .stderr(predicate::str::contains(WARNING).not());
}

#[test]
fn ignores_parent_resolution_from_config_home_set_in_parent_env_file() {
    let e = TestEnv::default();
    let config_home = e.dir().join("dotenv-config");
    write_config(
        &config_home,
        "[settings]\ndotenv_parent_resolution = true\n",
    );
    let cwd = nested_cwd_with_parent_env(
        &e,
        &format!(
            "STELLAR_CONFIG_HOME='{}'\nSTELLAR_NETWORK=dotenvnet\n",
            config_home.display()
        ),
    );

    e.new_assert_cmd("env")
        .current_dir(cwd)
        .env_remove("STELLAR_CONFIG_HOME")
        .assert()
        .success()
        .stdout(predicate::str::contains("dotenvnet").not());
}

#[test]
fn honors_config_home_set_in_parent_env_file_when_parent_resolution_is_unset() {
    let e = TestEnv::default();
    std::fs::remove_file(e.config_dir().join("config.toml")).unwrap();
    let config_home = e.dir().join("dotenv-config");
    write_config(&config_home, "[defaults]\nnetwork = \"dotenvconfignet\"\n");
    let cwd = nested_cwd_with_parent_env(
        &e,
        &format!("STELLAR_CONFIG_HOME='{}'\n", config_home.display()),
    );

    e.new_assert_cmd("env")
        .current_dir(cwd)
        .env_remove("STELLAR_CONFIG_HOME")
        .assert()
        .success()
        .stdout(predicate::str::contains("STELLAR_NETWORK=dotenvconfignet"))
        .stderr(predicate::str::contains(WARNING));
}

#[test]
fn warning_reuses_existing_settings_table() {
    let e = TestEnv::default();
    write_config(&e.config_dir(), "[settings]\n");

    e.new_assert_cmd("env")
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "   [settings]\n  +dotenv_parent_resolution = false\n",
        ));
}

#[test]
fn parent_env_is_not_merged_with_cwd_env_when_parent_resolution_is_disabled() {
    let e = TestEnv::default();
    let cwd = nested_cwd_with_parent_env(
        &e,
        "STELLAR_NETWORK=parentnet\nSTELLAR_CONTRACT_ID=parentid\n",
    );
    std::fs::write(cwd.join(".env"), "STELLAR_NETWORK=cwdnet\n").unwrap();

    e.new_assert_cmd("env")
        .current_dir(cwd)
        .assert()
        .success()
        .stdout(
            predicate::str::contains("STELLAR_NETWORK=cwdnet")
                .and(predicate::str::contains("parentnet").not())
                .and(predicate::str::contains("parentid").not()),
        );
}
