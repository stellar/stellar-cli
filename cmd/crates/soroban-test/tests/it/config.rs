use crate::util::{add_key, add_test_id, SecretKind, GENERATED_SEED_PHRASE};
use predicates::prelude::{predicate, PredicateBooleanExt};
use soroban_cli::commands::network;
use soroban_cli::config::network::passphrase::{
    FUTURENET, LOCAL as LOCAL_NETWORK_PASSPHRASE, MAINNET,
};
use soroban_test::{AssertExt, TestEnv};
use std::fs;

fn ls(sandbox: &TestEnv) -> Vec<String> {
    sandbox
        .new_assert_cmd("network")
        .arg("ls")
        .assert()
        .stdout_as_str()
        .split('\n')
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
}

pub const NETWORKS: &str = r"local
futurenet
mainnet
testnet
";

#[test]
fn set_and_remove_network() {
    TestEnv::with_default(|sandbox| {
        add_network(sandbox, "custom");
        let dir = sandbox.config_dir().join("network");
        let mut read_dir = std::fs::read_dir(dir).unwrap();
        let file = read_dir.next().unwrap().unwrap();
        assert_eq!(file.file_name().to_str().unwrap(), "custom.toml");
        let res = ls(sandbox);
        assert_eq!(res[0], "custom");
        sandbox
            .new_assert_cmd("network")
            .arg("rm")
            .arg("custom")
            .assert()
            .success();

        sandbox
            .new_assert_cmd("network")
            .arg("ls")
            .assert()
            .stdout(NETWORKS);
    });
}

// When `--output json*` is requested, a failing command must render a
// structured `{ "error": { "message": … } }` envelope on stdout and exit
// non-zero, so machine consumers can parse the failure and still detect it via
// the exit code. An unreachable RPC is a representative, network-free failure.
#[test]
fn json_output_renders_structured_errors_and_exits_non_zero() {
    let sandbox = TestEnv::default();

    for format in ["json", "json-formatted"] {
        let stdout = sandbox
            .new_assert_cmd("network")
            .arg("health")
            .args([
                "--rpc-url=http://127.0.0.1:1",
                "--network-passphrase",
                LOCAL_NETWORK_PASSPHRASE,
                &format!("--output={format}"),
            ])
            .assert()
            .failure()
            .stdout_as_str();

        let value: serde_json::Value = serde_json::from_str(&stdout)
            .unwrap_or_else(|e| panic!("invalid JSON ({format}): {e}\n{stdout}"));

        assert!(
            value
                .get("error")
                .and_then(|error| error.get("message"))
                .and_then(serde_json::Value::as_str)
                .is_some(),
            "expected an `error.message` string ({format}), got: {stdout}"
        );
    }
}

// The JSON error envelope is scoped to commands migrated to the `Output`
// system. A command that is *not* migrated (here `ledger latest`) must keep its
// previous failure behavior even when invoked with `--output json`: no envelope
// on stdout, the human `error:` line on stderr, and a non-zero exit. This guards
// against silently changing the failure contract of unmigrated commands.
#[test]
fn non_migrated_command_keeps_human_error_line_in_json_mode() {
    let sandbox = TestEnv::default();

    sandbox
        .new_assert_cmd("ledger")
        .arg("latest")
        .args([
            "--rpc-url=http://127.0.0.1:1",
            "--network-passphrase",
            LOCAL_NETWORK_PASSPHRASE,
            "--output=json",
        ])
        .assert()
        .failure()
        .stdout("")
        .stderr(predicate::str::contains("error:"));
}

// `network settings` defaults its `--output` to json, so a failure with no
// explicit flag must still render the structured JSON envelope on stdout (and
// exit non-zero). This is resolved by reading the parsed command's own output
// value rather than sniffing raw args, which cannot see per-command defaults.
#[test]
fn migrated_command_default_json_renders_structured_error() {
    let sandbox = TestEnv::default();

    let stdout = sandbox
        .new_assert_cmd("network")
        .arg("settings")
        .args([
            "--rpc-url=http://127.0.0.1:1",
            "--network-passphrase",
            LOCAL_NETWORK_PASSPHRASE,
        ])
        .assert()
        .failure()
        .stdout_as_str();

    let value: serde_json::Value =
        serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("invalid JSON: {e}\n{stdout}"));

    assert!(
        value
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(serde_json::Value::as_str)
            .is_some(),
        "expected an `error.message` string, got: {stdout}"
    );
}

fn add_network(sandbox: &TestEnv, name: &str) {
    sandbox
        .new_assert_cmd("network")
        .arg("add")
        .args([
            "--rpc-url=https://127.0.0.1",
            "--network-passphrase",
            LOCAL_NETWORK_PASSPHRASE,
            name,
        ])
        .assert()
        .success()
        .stderr("")
        .stdout("");
}

fn read_config(sandbox: &TestEnv) -> String {
    fs::read_to_string(sandbox.config_dir().join("config.toml")).unwrap_or_default()
}

#[test]
fn removing_the_default_network_clears_the_default() {
    let sandbox = TestEnv::default();
    add_network(&sandbox, "custom");
    add_network(&sandbox, "other");

    sandbox
        .new_assert_cmd("network")
        .args(["use", "custom"])
        .assert()
        .success();
    assert!(read_config(&sandbox).contains(r#"network = "custom""#));

    // Removing a network that is not the default leaves the default alone.
    sandbox
        .new_assert_cmd("network")
        .args(["rm", "other"])
        .assert()
        .success();
    assert!(read_config(&sandbox).contains(r#"network = "custom""#));

    // Removing the default network clears it.
    sandbox
        .new_assert_cmd("network")
        .args(["rm", "custom"])
        .assert()
        .success();
    assert!(!read_config(&sandbox).contains("network ="));

    // Commands that rely on the default network work again.
    sandbox
        .new_assert_cmd("contract")
        .args(["id", "asset", "--asset", "native"])
        .assert()
        .success();
}

#[test]
fn removing_the_default_identity_clears_the_default() {
    let sandbox = TestEnv::default();
    for name in ["alice", "bob"] {
        sandbox
            .new_assert_cmd("keys")
            .args(["generate", name])
            .assert()
            .success();
    }

    sandbox
        .new_assert_cmd("keys")
        .args(["use", "alice"])
        .assert()
        .success();
    assert!(read_config(&sandbox).contains(r#"identity = "alice""#));

    // Removing an identity that is not the default leaves the default alone.
    sandbox
        .new_assert_cmd("keys")
        .args(["rm", "bob", "--force"])
        .assert()
        .success();
    assert!(read_config(&sandbox).contains(r#"identity = "alice""#));

    // Removing the default identity clears it.
    sandbox
        .new_assert_cmd("keys")
        .args(["rm", "alice", "--force"])
        .assert()
        .success();
    assert!(!read_config(&sandbox).contains("identity ="));
}

#[test]
fn multiple_networks() {
    let sandbox = TestEnv::default();
    let ls = || -> Vec<String> { ls(&sandbox) };

    println!("{:#?}", ls());
    add_network(&sandbox, "custom");
    println!("{:#?}", ls());
    add_network(&sandbox, "local2");

    assert_eq!(
        ls().as_slice(),
        [
            "custom".to_owned(),
            "local2".to_owned(),
            "local".to_owned(),
            "futurenet".to_owned(),
            "mainnet".to_owned(),
            "testnet".to_owned()
        ]
    );

    sandbox.cmd::<network::rm::Cmd>("custom").run().unwrap();

    assert_eq!(
        ls().as_slice(),
        [
            "local2".to_owned(),
            "local".to_owned(),
            "futurenet".to_owned(),
            "mainnet".to_owned(),
            "testnet".to_owned()
        ]
    );
}

#[test]
fn read_key() {
    let sandbox = TestEnv::default();
    let config_dir = sandbox.config_dir();
    add_test_id(&config_dir);
    let ident_dir = config_dir.join("identity");
    assert!(ident_dir.exists());
    sandbox
        .new_assert_cmd("keys")
        .arg("ls")
        .assert()
        .stdout(predicates::str::contains("test_id\n"));
}

#[test]
fn generate_key() {
    let sandbox = TestEnv::default();
    sandbox
        .new_assert_cmd("keys")
        .arg("generate")
        .arg("--seed")
        .arg("0000000000000000")
        .arg("test_2")
        .assert()
        .stdout("")
        .success();

    sandbox
        .new_assert_cmd("keys")
        .arg("ls")
        .assert()
        .stdout(predicates::str::contains("test_2\n"));
    let file_contents =
        fs::read_to_string(sandbox.config_dir().join("identity/test_2.toml")).unwrap();
    assert_eq!(
        file_contents,
        format!("seed_phrase = \"{GENERATED_SEED_PHRASE}\"\n")
    );
}

#[test]
fn generate_key_on_testnet() {
    if std::env::var("CI_TEST").is_err() {
        return;
    }
    let sandbox = TestEnv::default();
    sandbox
        .new_assert_cmd("keys")
        .arg("generate")
        .arg("--rpc-url=https://soroban-testnet.stellar.org:443")
        .arg("--network-passphrase=Test SDF Network ; September 2015")
        .arg("test_2")
        .assert()
        .stdout("")
        .stderr("")
        .success();

    sandbox
        .new_assert_cmd("keys")
        .arg("ls")
        .assert()
        .stdout(predicates::str::contains("test_2\n"));
    println!(
        "aa {}",
        sandbox
            .new_assert_cmd("keys")
            .arg("address")
            .arg("test_2")
            .assert()
            .success()
            .stdout_as_str()
    );
}

#[test]
fn seed_phrase() {
    let sandbox = TestEnv::default();
    let config_dir = sandbox.config_dir();
    add_key(
        &config_dir,
        "test_seed",
        SecretKind::Seed,
        "one two three four five six seven eight nine ten eleven twelve",
    );

    sandbox
        .new_assert_cmd("keys")
        .arg("ls")
        .assert()
        .stdout(predicates::str::contains("test_seed\n"));
}

#[test]
fn secure_store_rejects_env_secret_key() {
    let sandbox = TestEnv::default();

    // --secure-store with STELLAR_SECRET_KEY set should be rejected rather than
    // silently writing the raw secret to a plaintext identity file.
    sandbox
        .new_assert_cmd("keys")
        .env(
            "STELLAR_SECRET_KEY",
            "SDIY6AQQ75WMD4W46EYB7O6UYMHOCGQHLAQGQTKHDX4J2DYQCHVCQYFD",
        )
        .arg("add")
        .arg("alice")
        .arg("--secure-store")
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "--secure-store only supports seed phrases",
        ));

    // The identity file must not exist — no plaintext fallback.
    assert!(
        !sandbox.config_dir().join("identity/alice.toml").exists(),
        "identity file should not be created when --secure-store is rejected"
    );
}

#[test]
fn use_env() {
    let sandbox = TestEnv::default();

    sandbox
        .new_assert_cmd("keys")
        .env(
            "STELLAR_SECRET_KEY",
            "SDIY6AQQ75WMD4W46EYB7O6UYMHOCGQHLAQGQTKHDX4J2DYQCHVCQYFD",
        )
        .arg("add")
        .arg("bob")
        .assert()
        .stdout("")
        .success();

    sandbox
        .new_assert_cmd("keys")
        .arg("secret")
        .arg("bob")
        .assert()
        .success()
        .stdout("SDIY6AQQ75WMD4W46EYB7O6UYMHOCGQHLAQGQTKHDX4J2DYQCHVCQYFD\n");
}

#[test]
fn env_secret_key_arbitrary_string_is_rejected() {
    let sandbox = TestEnv::default();

    sandbox
        .new_assert_cmd("keys")
        .env("STELLAR_SECRET_KEY", "hunter2-not-a-stellar-key")
        .arg("add")
        .arg("alice")
        .assert()
        .failure();

    assert!(
        !sandbox.config_dir().join("identity/alice.toml").exists(),
        "identity file should not be created for invalid secret key"
    );
}

#[test]
fn env_secret_key_mnemonic_stored_as_seed_phrase() {
    let sandbox = TestEnv::default();
    let mnemonic = GENERATED_SEED_PHRASE;
    let expected_secret_key = "SC36BWNUOCZAO7DMEJNNKFV6BOTPJP7IG5PSHLUOLT6DZFRU3D3XGIXW";

    sandbox
        .new_assert_cmd("keys")
        .env("STELLAR_SECRET_KEY", mnemonic)
        .arg("add")
        .arg("alice")
        .assert()
        .success();

    sandbox
        .new_assert_cmd("keys")
        .arg("secret")
        .arg("alice")
        .assert()
        .success()
        .stdout(format!("{expected_secret_key}\n"));
}

#[test]
fn add_key_from_stdin() {
    let sandbox = TestEnv::default();
    let secret_key = "SDIY6AQQ75WMD4W46EYB7O6UYMHOCGQHLAQGQTKHDX4J2DYQCHVCQYFD";

    sandbox
        .new_assert_cmd("keys")
        .env_remove("STELLAR_SECRET_KEY")
        .write_stdin(format!("{secret_key}\n"))
        .arg("add")
        .arg("stdin-test")
        .assert()
        .success();

    sandbox
        .new_assert_cmd("keys")
        .arg("secret")
        .arg("stdin-test")
        .assert()
        .success()
        .stdout(format!("{secret_key}\n"));
}

#[test]
fn add_12_word_seed_phrase_from_stdin() {
    let sandbox = TestEnv::default();
    let secret_key = "SC36BWNUOCZAO7DMEJNNKFV6BOTPJP7IG5PSHLUOLT6DZFRU3D3XGIXW";
    let seed_phrase = GENERATED_SEED_PHRASE;

    sandbox
        .new_assert_cmd("keys")
        .env_remove("STELLAR_SECRET_KEY")
        .write_stdin(format!("{seed_phrase}\n"))
        .arg("add")
        .arg("stdin-test")
        .assert()
        .success();

    sandbox
        .new_assert_cmd("keys")
        .arg("secret")
        .arg("stdin-test")
        .assert()
        .success()
        .stdout(format!("{secret_key}\n"));
}

#[test]
fn add_24_word_seed_phrase_from_stdin() {
    let sandbox = TestEnv::default();
    let secret_key = "SBEQMTXGCLDFQG3OXMRSMGLKJCPROAHB5GZCCGVZERDI645LCCCRLFGY";
    let seed_phrase = "aisle reflect depart add safe fury dress artist bronze abuse warrior clap inquiry ask mandate deputy view trade debate flip priority boy depart recipe";

    sandbox
        .new_assert_cmd("keys")
        .env_remove("STELLAR_SECRET_KEY")
        .write_stdin(format!("{seed_phrase}\n"))
        .arg("add")
        .arg("stdin-test")
        .assert()
        .success();

    sandbox
        .new_assert_cmd("keys")
        .arg("secret")
        .arg("stdin-test")
        .assert()
        .success()
        .stdout(format!("{secret_key}\n"));
}

#[test]
fn set_default_identity() {
    let sandbox = TestEnv::default();

    sandbox
        .new_assert_cmd("keys")
        .env(
            "STELLAR_SECRET_KEY",
            "SC4ZPYELVR7S7EE7KZDZN3ETFTNQHHLTUL34NUAAWZG5OK2RGJ4V2U3Z",
        )
        .arg("add")
        .arg("alice")
        .assert()
        .success();

    sandbox
        .new_assert_cmd("keys")
        .arg("use")
        .arg("alice")
        .assert()
        .stderr(predicate::str::contains(
            "The default source account is set to `alice`",
        ))
        .success();

    sandbox
        .new_assert_cmd("env")
        .arg("--reveal")
        .env_remove("STELLAR_ACCOUNT")
        .assert()
        .stdout(predicate::str::contains("STELLAR_ACCOUNT=alice"))
        .success();
}

#[test]
fn warns_if_default_identity_will_be_ignored() {
    let sandbox = TestEnv::default();

    sandbox
        .new_assert_cmd("keys")
        .env(
            "SOROBAN_SECRET_KEY",
            "SC4ZPYELVR7S7EE7KZDZN3ETFTNQHHLTUL34NUAAWZG5OK2RGJ4V2U3Z",
        )
        .arg("add")
        .arg("alice")
        .assert()
        .success();

    sandbox
        .new_assert_cmd("keys")
        .env(
            "SOROBAN_SECRET_KEY",
            "SDIY6AQQ75WMD4W46EYB7O6UYMHOCGQHLAQGQTKHDX4J2DYQCHVCQYFD",
        )
        .arg("add")
        .arg("bob")
        .assert()
        .success();

    sandbox
        .new_assert_cmd("keys")
        .env("STELLAR_ACCOUNT", "bob")
        .arg("use")
        .arg("alice")
        .assert()
        .stderr(predicate::str::contains(
            "Environment variable STELLAR_ACCOUNT is set, which will override this default source account.",
        ))
        .success();

    let config_contents = fs::read_to_string(sandbox.config_dir().join("config.toml")).unwrap();
    assert!(config_contents.contains("identity = \"alice\""));
}

#[test]
fn set_default_network() {
    let sandbox = TestEnv::default();

    sandbox
        .new_assert_cmd("network")
        .arg("use")
        .arg("testnet")
        .assert()
        .stderr(predicate::str::contains(
            "The default network is set to `testnet`",
        ))
        .success();

    sandbox
        .new_assert_cmd("env")
        .assert()
        .stdout(predicate::str::contains("STELLAR_NETWORK=testnet"))
        .success();
}

#[test]
fn warns_if_default_network_will_be_ignored() {
    let sandbox = TestEnv::default();

    sandbox
        .new_assert_cmd("network")
        .env("STELLAR_NETWORK", "custom_network")
        .arg("use")
        .arg("testnet")
        .assert()
        .stderr(predicate::str::contains(
            "Environment variable STELLAR_NETWORK is set, which will override this default network.",
        ))
        .success();

    let config_contents = fs::read_to_string(sandbox.config_dir().join("config.toml")).unwrap();
    assert!(config_contents.contains("network = \"testnet\""));
}

#[test]
fn set_default_inclusion_fee() {
    let sandbox = TestEnv::default();

    sandbox
        .new_assert_cmd("fees")
        .arg("use")
        .args(["--amount", "150"])
        .assert()
        .stderr(predicate::str::contains(
            "The default inclusion fee is set to `150`",
        ))
        .success();

    let config_contents = fs::read_to_string(sandbox.config_dir().join("config.toml")).unwrap();
    assert!(config_contents.contains("inclusion_fee = 150"));
}

#[test]
fn startup_defaults_respect_config_dir() {
    let global = TestEnv::default();

    // Set a default network in the "global" config (the test env's XDG_CONFIG_HOME)
    global
        .new_assert_cmd("network")
        .arg("use")
        .arg("testnet")
        .assert()
        .success();

    // Confirm the global config now has network = "testnet"
    let global_config = fs::read_to_string(global.config_dir().join("config.toml")).unwrap();
    assert!(global_config.contains("network = \"testnet\""));

    // An empty sandbox — no config.toml present
    let sandbox_dir = global.temp_dir.join("sandbox");
    std::fs::create_dir_all(&sandbox_dir).unwrap();

    // Running stellar env with --config-dir pointing at the empty sandbox should
    // not inherit the "testnet" default from the global config.
    global
        .new_assert_cmd("env")
        .env_remove("STELLAR_NETWORK")
        .arg("--config-dir")
        .arg(&sandbox_dir)
        .assert()
        .stdout(predicate::str::contains("STELLAR_NETWORK=testnet").not())
        .success();
}

#[test]
fn default_writes_respect_config_dir() {
    let global = TestEnv::default();
    let sandbox_dir = global.temp_dir.join("sandbox");
    std::fs::create_dir_all(&sandbox_dir).unwrap();

    // fees use with --config-dir should write to sandbox, not global
    global
        .new_assert_cmd("fees")
        .arg("use")
        .args(["--amount", "1234", "--config-dir"])
        .arg(&sandbox_dir)
        .assert()
        .success();

    assert!(
        sandbox_dir.join("config.toml").exists(),
        "config.toml should be written under --config-dir"
    );
    let sandbox_contents = fs::read_to_string(sandbox_dir.join("config.toml")).unwrap();
    assert!(
        sandbox_contents.contains("inclusion_fee = 1234"),
        "sandbox config.toml should contain the fee"
    );
    let global_contents = fs::read_to_string(global.config_dir().join("config.toml")).unwrap();
    assert!(
        !global_contents.contains("inclusion_fee"),
        "global config.toml should not contain the fee"
    );
}

#[test]
fn warns_if_default_inclusion_fee_will_be_ignored() {
    let sandbox = TestEnv::default();

    sandbox
        .new_assert_cmd("fees")
        .env("STELLAR_INCLUSION_FEE", "200")
        .arg("use")
        .args(["--amount", "150"])
        .assert()
        .stderr(predicate::str::contains(
            "Environment variable STELLAR_INCLUSION_FEE is set, which will override this default inclusion fee.",
        ))
        .success();

    let config_contents = fs::read_to_string(sandbox.config_dir().join("config.toml")).unwrap();
    assert!(config_contents.contains("inclusion_fee = 150"));
}

#[test]
fn cannot_set_default_inclusion_fee_below_100() {
    let sandbox = TestEnv::default();

    sandbox
        .new_assert_cmd("fees")
        .arg("use")
        .args(["--amount", "99"])
        .assert()
        .stderr(predicate::str::contains(
            "Fee amount must be at least 100 stroops, but got 99",
        ))
        .failure();
    let config_contents = fs::read_to_string(sandbox.config_dir().join("config.toml")).unwrap();
    assert!(!config_contents.contains("inclusion_fee"));
}

#[test]
fn cannot_create_contract_with_test_name() {
    let sandbox = TestEnv::default();
    sandbox
        .new_assert_cmd("keys")
        .arg("generate")
        .arg("d")
        .assert()
        .success();
    sandbox
        .new_assert_cmd("contract")
        .arg("alias")
        .arg("add")
        .arg("d")
        .arg("--id=CA3D5KRYM6CB7OWQ6TWYRR3Z4T7GNZLKERYNZGGA5SOAOPIFY6YQGAXE")
        .assert()
        .stderr(predicate::str::contains("cannot overlap with key"))
        .failure();
}

#[test]
fn root_account_default_network() {
    // test env default network is standalone
    let sandbox = TestEnv::default();
    sandbox
        .new_assert_cmd("network")
        .arg("root-account")
        .arg("secret")
        .assert()
        .success()
        .stdout("SC5O7VZUXDJ6JBDSZ74DSERXL7W3Y5LTOAMRF7RQRL3TAGAPS7LUVG3L\n");
}

#[test]
fn root_account_public_key() {
    let sandbox = TestEnv::default();
    sandbox
        .bin()
        .arg("network")
        .arg("root-account")
        .arg("public-key")
        .arg("--network")
        .arg("testnet")
        .assert()
        .success()
        .stdout("GBRPYHIL2CI3FNQ4BXLFMNDLFJUNPU2HY3ZMFSHONUCEOASW7QC7OX2H\n");
}

#[test]
fn root_account_address_alias() {
    let sandbox = TestEnv::default();
    sandbox
        .bin()
        .arg("network")
        .arg("root-account")
        .arg("address")
        .arg("--network")
        .arg("testnet")
        .assert()
        .success()
        .stdout("GBRPYHIL2CI3FNQ4BXLFMNDLFJUNPU2HY3ZMFSHONUCEOASW7QC7OX2H\n");
}

#[test]
fn root_account_secret_key() {
    let sandbox = TestEnv::default();
    sandbox
        .bin()
        .arg("network")
        .arg("root-account")
        .arg("secret")
        .arg("--network")
        .arg("testnet")
        .assert()
        .success()
        .stdout("SDHOAMBNLGCE2MV5ZKIVZAQD3VCLGP53P3OBSBI6UN5L5XZI5TKHFQL4\n");
}

#[test]
fn root_account_with_explicit_passphrase() {
    let sandbox = TestEnv::default();
    sandbox
        .bin()
        .arg("network")
        .arg("root-account")
        .arg("secret")
        .arg("--network-passphrase")
        .arg(FUTURENET)
        .assert()
        .success()
        .stdout("SCR2DRVHQKDHCPRJXYHJPBLHB6UDRUJZC7GY5LVUUNLZ74O6XR75KK5K\n");
}

#[test]
fn root_account_with_explicit_passphrase_overrides_network() {
    let sandbox = TestEnv::default();
    sandbox
        .bin()
        .arg("network")
        .arg("root-account")
        .arg("public-key")
        .arg("--network")
        .arg("testnet")
        .arg("--network-passphrase")
        .arg(MAINNET)
        .assert()
        .success()
        .stdout("GAAZI4TCR3TY5OJHCTJC2A4QSY6CJWJH5IAJTGKIN2ER7LBNVKOCCWN7\n");
}

#[test]
fn cannot_create_key_with_alias() {
    let sandbox = TestEnv::default();
    sandbox
        .new_assert_cmd("contract")
        .arg("alias")
        .arg("add")
        .arg("t")
        .arg("--id=CA3D5KRYM6CB7OWQ6TWYRR3Z4T7GNZLKERYNZGGA5SOAOPIFY6YQGAXE")
        .assert()
        .success();
    sandbox
        .new_assert_cmd("keys")
        .arg("generate")
        .arg("t")
        .assert()
        .stderr(predicate::str::contains(
            "cannot overlap with contract alias",
        ))
        .failure();
}

#[test]
fn malformed_rpc_header_error_does_not_expose_secret() {
    let sandbox = TestEnv::default();
    let secret = "Authorization Bearer secret_poc_token_12345";
    sandbox
        .new_assert_cmd("network")
        .args([
            "add",
            "--rpc-url",
            "https://example.invalid",
            "--network-passphrase",
            "Test SDF Network ; September 2015",
            "testcorp",
        ])
        .env("STELLAR_RPC_HEADERS", secret)
        .assert()
        .stderr(predicate::str::contains("secret_poc_token_12345").not())
        .stderr(predicate::str::contains(
            "invalid HTTP header: must be in the form 'key:value'",
        ))
        .failure();
}

#[test]
fn env_does_not_display_rpc_headers() {
    let sandbox = TestEnv::default();
    sandbox
        .new_assert_cmd("env")
        .env("STELLAR_RPC_HEADERS", "a:1")
        .assert()
        .stdout(predicate::str::contains(
            "# STELLAR_RPC_HEADERS=<concealed>",
        ))
        .stdout(predicate::str::contains("a:1").not())
        .success();
}

#[test]
fn env_does_not_display_secret_key() {
    let sandbox = TestEnv::default();
    sandbox
        .new_assert_cmd("env")
        .env(
            "STELLAR_SECRET_KEY",
            "SDIY6AQQ75WMD4W46EYB7O6UYMHOCGQHLAQGQTKHDX4J2DYQCHVCQYFD",
        )
        .assert()
        .stdout(predicate::str::contains("# STELLAR_SECRET_KEY=<concealed>"))
        .stdout(
            predicate::str::contains("SDIY6AQQ75WMD4W46EYB7O6UYMHOCGQHLAQGQTKHDX4J2DYQCHVCQYFD")
                .not(),
        )
        .success();
}

#[test]
fn env_does_display_secret_key_when_reveal_is_provided() {
    let sandbox = TestEnv::default();
    sandbox
        .new_assert_cmd("env")
        .arg("--reveal")
        .env(
            "STELLAR_SECRET_KEY",
            "SDIY6AQQ75WMD4W46EYB7O6UYMHOCGQHLAQGQTKHDX4J2DYQCHVCQYFD",
        )
        .assert()
        .stdout(predicate::str::contains(
            "STELLAR_SECRET_KEY=SDIY6AQQ75WMD4W46EYB7O6UYMHOCGQHLAQGQTKHDX4J2DYQCHVCQYFD",
        ))
        .success();
}

#[test]
fn env_single_concealed_key_returns_empty() {
    let sandbox = TestEnv::default();
    sandbox
        .new_assert_cmd("env")
        .args(["STELLAR_SECRET_KEY"])
        .env(
            "STELLAR_SECRET_KEY",
            "SDIY6AQQ75WMD4W46EYB7O6UYMHOCGQHLAQGQTKHDX4J2DYQCHVCQYFD",
        )
        .assert()
        .stdout("")
        .success();
}

#[test]
fn env_single_is_returned_when_using_reveal() {
    let sandbox = TestEnv::default();
    sandbox
        .new_assert_cmd("env")
        .args(["STELLAR_SECRET_KEY", "--reveal"])
        .env(
            "STELLAR_SECRET_KEY",
            "SDIY6AQQ75WMD4W46EYB7O6UYMHOCGQHLAQGQTKHDX4J2DYQCHVCQYFD",
        )
        .assert()
        .stdout("SDIY6AQQ75WMD4W46EYB7O6UYMHOCGQHLAQGQTKHDX4J2DYQCHVCQYFD\n")
        .success();
}

#[test]
fn env_does_not_display_sign_with_key() {
    let sandbox = TestEnv::default();
    sandbox
        .new_assert_cmd("env")
        .env(
            "STELLAR_SIGN_WITH_KEY",
            "SDIY6AQQ75WMD4W46EYB7O6UYMHOCGQHLAQGQTKHDX4J2DYQCHVCQYFD",
        )
        .assert()
        .stdout(predicate::str::contains(
            "# STELLAR_SIGN_WITH_KEY=<concealed>",
        ))
        .stdout(
            predicate::str::contains("SDIY6AQQ75WMD4W46EYB7O6UYMHOCGQHLAQGQTKHDX4J2DYQCHVCQYFD")
                .not(),
        )
        .success();
}

#[test]
fn network_add_rejects_path_traversal() {
    TestEnv::with_default(|sandbox| {
        sandbox
            .new_assert_cmd("network")
            .arg("add")
            .args([
                "--rpc-url=https://127.0.0.1",
                "--network-passphrase",
                LOCAL_NETWORK_PASSPHRASE,
                "../evil",
            ])
            .assert()
            .failure()
            .stderr(predicate::str::contains("Invalid name"));
    });
}

#[test]
fn network_rm_rejects_path_traversal() {
    TestEnv::with_default(|sandbox| {
        sandbox
            .new_assert_cmd("network")
            .arg("rm")
            .arg("../../etc/passwd")
            .assert()
            .failure()
            .stderr(predicate::str::contains("Invalid name"));
    });
}

#[test]
fn contract_init_rejects_path_traversal() {
    TestEnv::with_default(|sandbox| {
        sandbox
            .new_assert_cmd("contract")
            .arg("init")
            .arg("my-project")
            .args(["--name", "../evil"])
            .assert()
            .failure()
            .stderr(predicate::str::contains("Invalid name"));
    });
}

#[test]
fn contract_alias_add_rejects_path_traversal() {
    TestEnv::with_default(|sandbox| {
        sandbox
            .new_assert_cmd("contract")
            .arg("alias")
            .arg("add")
            .arg("../evil")
            .arg("--id=CA3D5KRYM6CB7OWQ6TWYRR3Z4T7GNZLKERYNZGGA5SOAOPIFY6YQGAXE")
            .assert()
            .failure()
            .stderr(predicate::str::contains("Invalid name"));
    });
}

#[test]
fn native_alias_resolves_to_native_asset_contract() {
    TestEnv::with_default(|sandbox| {
        let native_sac = sandbox
            .new_assert_cmd("contract")
            .args(["id", "asset", "--asset", "native"])
            .assert()
            .success()
            .stdout_as_str();

        let resolved = sandbox
            .new_assert_cmd("contract")
            .args(["alias", "show", "native"])
            .assert()
            .success()
            .stdout_as_str();

        assert_eq!(native_sac, resolved);
    });
}

#[test]
fn cannot_add_reserved_native_alias() {
    TestEnv::with_default(|sandbox| {
        sandbox
            .new_assert_cmd("contract")
            .arg("alias")
            .arg("add")
            .arg("native")
            .arg("--id=CA3D5KRYM6CB7OWQ6TWYRR3Z4T7GNZLKERYNZGGA5SOAOPIFY6YQGAXE")
            .assert()
            .failure()
            .stderr(predicate::str::contains("reserved"));
    });
}

#[test]
fn can_remove_shadowed_native_alias() {
    TestEnv::with_default(|sandbox| {
        // A `native` alias created before it became reserved can still be
        // removed to clean up the shadowed file.
        let contract_ids = sandbox.config_dir().join("contract-ids");
        fs::create_dir_all(&contract_ids).unwrap();
        fs::write(
            contract_ids.join("native.json"),
            r#"{"ids":{"Standalone Network ; February 2017":"CA3D5KRYM6CB7OWQ6TWYRR3Z4T7GNZLKERYNZGGA5SOAOPIFY6YQGAXE"}}"#,
        )
        .unwrap();

        sandbox
            .new_assert_cmd("contract")
            .args(["alias", "remove", "native"])
            .assert()
            .success();

        // The shadowed entry is gone; only the built-in remains.
        sandbox
            .new_assert_cmd("contract")
            .args(["alias", "ls"])
            .assert()
            .success()
            .stdout(
                predicate::str::contains("(built-in)")
                    .and(predicate::str::contains("(disabled)").not()),
            );
    });
}

#[test]
fn alias_rm_is_canonical_with_remove_alias() {
    TestEnv::with_default(|sandbox| {
        sandbox
            .new_assert_cmd("contract")
            .args([
                "alias",
                "add",
                "my-token",
                "--id=CA3D5KRYM6CB7OWQ6TWYRR3Z4T7GNZLKERYNZGGA5SOAOPIFY6YQGAXE",
            ])
            .assert()
            .success();

        // `rm` is the canonical subcommand name.
        sandbox
            .new_assert_cmd("contract")
            .args(["alias", "rm", "my-token"])
            .assert()
            .success();

        // `remove` still works as an alias.
        sandbox
            .new_assert_cmd("contract")
            .args(["alias", "remove", "my-token"])
            .assert()
            .failure()
            .stderr(predicate::str::contains("no contract found"));
    });
}

#[test]
fn alias_ls_always_shows_builtin_native() {
    TestEnv::with_default(|sandbox| {
        // A user alias makes a network group appear in the listing.
        sandbox
            .new_assert_cmd("contract")
            .args([
                "alias",
                "add",
                "my-token",
                "--id=CA3D5KRYM6CB7OWQ6TWYRR3Z4T7GNZLKERYNZGGA5SOAOPIFY6YQGAXE",
            ])
            .assert()
            .success();

        sandbox
            .new_assert_cmd("contract")
            .args(["alias", "ls"])
            .assert()
            .success()
            .stdout(
                predicate::str::contains("native:").and(predicate::str::contains("(built-in)")),
            );
    });
}

#[test]
fn alias_ls_marks_preexisting_native_alias_disabled() {
    TestEnv::with_default(|sandbox| {
        // Simulate a `native` alias created before it became a reserved
        // built-in. It is now shadowed and should be listed as disabled.
        let contract_ids = sandbox.config_dir().join("contract-ids");
        fs::create_dir_all(&contract_ids).unwrap();
        fs::write(
            contract_ids.join("native.json"),
            r#"{"ids":{"Standalone Network ; February 2017":"CA3D5KRYM6CB7OWQ6TWYRR3Z4T7GNZLKERYNZGGA5SOAOPIFY6YQGAXE"}}"#,
        )
        .unwrap();

        sandbox
            .new_assert_cmd("contract")
            .args(["alias", "ls"])
            .assert()
            .success()
            .stdout(
                predicate::str::contains("(disabled)").and(predicate::str::contains("(built-in)")),
            );
    });
}

#[test]
fn remove_native_without_stored_file_reports_reserved() {
    TestEnv::with_default(|sandbox| {
        // No stored `native.json` exists (the normal case, since `alias add
        // native` is blocked). Removal must say the alias is reserved, matching
        // what `ls` and `show` report, not "no contract found".
        sandbox
            .new_assert_cmd("contract")
            .args(["alias", "remove", "native"])
            .assert()
            .failure()
            .stderr(
                predicate::str::contains("reserved")
                    .and(predicate::str::contains("no contract found").not()),
            );
    });
}

#[test]
fn cannot_generate_reserved_native_key() {
    TestEnv::with_default(|sandbox| {
        sandbox
            .new_assert_cmd("keys")
            .arg("generate")
            .arg("--seed")
            .arg("0000000000000000")
            .arg("native")
            .assert()
            .failure()
            .stderr(predicate::str::contains("reserved"));
    });
}

#[test]
fn cannot_add_reserved_native_key() {
    TestEnv::with_default(|sandbox| {
        sandbox
            .new_assert_cmd("keys")
            .arg("add")
            .arg("native")
            .env(
                "STELLAR_SECRET_KEY",
                "SBEQMTXGCLDFQG3OXMRSMGLKJCPROAHB5GZCCGVZERDI645LCCCRLFGY",
            )
            .assert()
            .failure()
            .stderr(predicate::str::contains("reserved"));
    });
}

#[test]
fn shadowed_native_alias_errors_on_show() {
    TestEnv::with_default(|sandbox| {
        // A `native` alias stored before the name became reserved points at a
        // different contract; resolving it must error rather than silently
        // returning the native asset contract.
        let contract_ids = sandbox.config_dir().join("contract-ids");
        fs::create_dir_all(&contract_ids).unwrap();
        fs::write(
            contract_ids.join("native.json"),
            r#"{"ids":{"Standalone Network ; February 2017":"CA3D5KRYM6CB7OWQ6TWYRR3Z4T7GNZLKERYNZGGA5SOAOPIFY6YQGAXE"}}"#,
        )
        .unwrap();

        sandbox
            .new_assert_cmd("contract")
            .args(["alias", "show", "native"])
            .assert()
            .failure()
            .stderr(predicate::str::contains("reserved"));
    });
}

#[test]
fn cannot_deploy_with_reserved_native_alias() {
    // The reserved alias must be rejected before building, simulating, or
    // deploying, so this fails fast without needing a network.
    TestEnv::with_default(|sandbox| {
        sandbox
            .new_assert_cmd("contract")
            .arg("deploy")
            .arg("--alias=native")
            .arg("--wasm=/does/not/matter.wasm")
            .assert()
            .failure()
            .stderr(predicate::str::contains("reserved"));
    });
}

// A seed phrase or secret pasted where an alias/address is expected must never
// reach stdout or stderr. `keys address` shares its resolve path
// (`resolve_muxed_account`) with `--source-account` and `STELLAR_ACCOUNT`.
const SEED_PHRASE: &str =
    "illness spike retreat truth genius clock brain pass fit cave bargain toe";
// A valid strkey charset with a bad checksum: fails to parse yet clears the
// identity-name check, so it reaches the config lookup.
const MISTYPED_SECRET: &str = "SBF5HLRREHMS36XZNTUSKZ6FTXDZGNXOHF4EXKUL5UCWZLPBX3NGJ4BX";
// A valid secret key, used as a legitimate `--from` so a command reaches the
// resolution of the argument actually under test (`--to`/`--spender`).
const VALID_SECRET: &str = "SBF5HLRREHMS36XZNTUSKZ6FTXDZGNXOHF4EXKUL5UCWZLPBX3NGJ4BH";

#[test]
fn keys_address_resolves_seed_phrase_without_leaking_it() {
    let sandbox = TestEnv::default();
    sandbox
        .new_assert_cmd("keys")
        .arg("address")
        .arg(SEED_PHRASE)
        .assert()
        .success()
        .stdout(predicate::str::starts_with("G"))
        .stdout(predicate::str::contains(SEED_PHRASE).not())
        .stderr(predicate::str::contains(SEED_PHRASE).not());
}

#[test]
fn keys_address_error_does_not_leak_secret_bearing_input() {
    let sandbox = TestEnv::default();
    sandbox
        .new_assert_cmd("keys")
        .arg("address")
        .arg(MISTYPED_SECRET)
        .assert()
        .failure()
        .stderr(predicate::str::contains(MISTYPED_SECRET).not());
}

#[test]
fn keys_fund_error_does_not_leak_secret_bearing_input() {
    // A malformed secret fails during address resolution, before any network
    // call, so the funding error must not echo it.
    let sandbox = TestEnv::default();
    sandbox
        .new_assert_cmd("keys")
        .arg("fund")
        .arg(MISTYPED_SECRET)
        .assert()
        .failure()
        .stderr(predicate::str::contains(MISTYPED_SECRET).not());
}

#[test]
fn token_address_param_error_does_not_leak_secret_bearing_input() {
    // `--account`/`--to`/`--spender` share `UnresolvedScAddress`; a mistyped
    // secret pasted there resolves before any network call, so the "not found"
    // error must not echo it — in text or JSON output. `token balance --account`
    // stands in for the shared resolve path.
    let sandbox = TestEnv::default();
    for output in ["text", "json"] {
        sandbox
            .new_assert_cmd("token")
            .args([
                "balance",
                "--id",
                "native",
                "--account",
                MISTYPED_SECRET,
                "--output",
                output,
                "--rpc-url",
                "http://localhost:1",
                "--network-passphrase",
                "Test SDF Network ; September 2015",
            ])
            .assert()
            .failure()
            .stdout(predicate::str::contains(MISTYPED_SECRET).not())
            .stderr(predicate::str::contains(MISTYPED_SECRET).not());
    }
}

#[test]
fn contract_id_param_error_does_not_leak_secret_bearing_input() {
    // `--id`/`--contract-id`/`STELLAR_CONTRACT_ID` share `UnresolvedContract`; a
    // mistyped secret pasted there fails to resolve before any network call, so
    // the "contract not found" error must not echo it. `contract fetch --id`
    // stands in for the shared resolve path.
    let sandbox = TestEnv::default();
    // A seed phrase additionally fails alias-name validation (spaces) before the
    // lookup, so cover both the mistyped strkey and the seed-phrase paths.
    for input in [MISTYPED_SECRET, SEED_PHRASE] {
        sandbox
            .new_assert_cmd("contract")
            .args(["fetch", "--id", input, "--network", "testnet"])
            .assert()
            .failure()
            .stdout(predicate::str::contains(input).not())
            .stderr(predicate::str::contains(input).not());
    }
}

#[test]
fn contract_id_param_error_names_plain_alias() {
    // A genuine alias typo is not secret-bearing, so the error still names it —
    // otherwise a multi-argument command gives no clue which value was wrong.
    let sandbox = TestEnv::default();
    sandbox
        .new_assert_cmd("contract")
        .args(["fetch", "--id", "nosuchalias", "--network", "testnet"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("nosuchalias"));
}

#[test]
fn address_param_error_names_plain_alias() {
    // Same contract for the address params: a mistyped alias (not secret-bearing)
    // is still echoed so the user can see which value failed.
    let sandbox = TestEnv::default();
    sandbox
        .new_assert_cmd("token")
        .args([
            "balance",
            "--id",
            "native",
            "--account",
            "nosuchalias",
            "--rpc-url",
            "http://localhost:1",
            "--network-passphrase",
            "Test SDF Network ; September 2015",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("nosuchalias"));
}

#[test]
fn token_from_param_error_does_not_leak_secret_bearing_input() {
    // `--from` is the signing account (`UnresolvedMuxedAccount`); a mistyped
    // secret pasted there must surface the concealing "invalid signing key"
    // error, resolved before any network call.
    let sandbox = TestEnv::default();
    for output in ["text", "json"] {
        sandbox
            .new_assert_cmd("token")
            .args([
                "transfer",
                "--id",
                "native",
                "--from",
                MISTYPED_SECRET,
                "--to",
                "GAREAZZQWHOCBJS236KIE3AWYBVFLSBK7E5UW3ICI3TCRWQKT5LNLCEZ",
                "--amount",
                "1",
                "--output",
                output,
                "--rpc-url",
                "http://localhost:1",
                "--network-passphrase",
                "Test SDF Network ; September 2015",
            ])
            .assert()
            .failure()
            .stdout(predicate::str::contains(MISTYPED_SECRET).not())
            .stderr(predicate::str::contains(MISTYPED_SECRET).not());
    }
}

#[test]
fn token_to_param_error_does_not_leak_secret_bearing_input() {
    // A valid `--from` lets resolution reach `--to` (`UnresolvedScAddress`); a
    // mistyped secret there must not be echoed, in text or JSON.
    let sandbox = TestEnv::default();
    for output in ["text", "json"] {
        sandbox
            .new_assert_cmd("token")
            .args([
                "transfer",
                "--id",
                "native",
                "--from",
                VALID_SECRET,
                "--to",
                MISTYPED_SECRET,
                "--amount",
                "1",
                "--output",
                output,
                "--rpc-url",
                "http://localhost:1",
                "--network-passphrase",
                "Test SDF Network ; September 2015",
            ])
            .assert()
            .failure()
            .stdout(predicate::str::contains(MISTYPED_SECRET).not())
            .stderr(predicate::str::contains(MISTYPED_SECRET).not());
    }
}

#[test]
fn token_spender_param_error_does_not_leak_secret_bearing_input() {
    // `--spender` also shares `UnresolvedScAddress`; a valid `--from` lets
    // resolution reach it, and a mistyped secret there must not be echoed.
    let sandbox = TestEnv::default();
    sandbox
        .new_assert_cmd("token")
        .args([
            "approve",
            "--id",
            "native",
            "--from",
            VALID_SECRET,
            "--spender",
            MISTYPED_SECRET,
            "--amount",
            "1",
            "--expiration-ledger",
            "1000",
            "--rpc-url",
            "http://localhost:1",
            "--network-passphrase",
            "Test SDF Network ; September 2015",
        ])
        .assert()
        .failure()
        .stdout(predicate::str::contains(MISTYPED_SECRET).not())
        .stderr(predicate::str::contains(MISTYPED_SECRET).not());
}

#[test]
fn help_conceals_sensitive_env_var_values() {
    // Each concealed env var, paired with a subcommand whose `--help` renders it.
    let cases: &[(&str, &[&str])] = &[
        ("STELLAR_RPC_URL", &["contract", "invoke"]),
        ("STELLAR_RPC_HEADERS", &["contract", "invoke"]),
        ("STELLAR_SIGN_WITH_KEY", &["contract", "invoke"]),
        ("STELLAR_ARCHIVE_URL", &["snapshot", "create"]),
        ("DOCKER_HOST", &["container", "logs"]),
    ];
    let sentinel = "s3cr3t-sentinel-value";

    for &(var, args) in cases {
        let sandbox = TestEnv::default();
        let mut cmd = sandbox.new_assert_cmd(args[0]);
        for arg in &args[1..] {
            cmd.arg(arg);
        }
        cmd.arg("--help")
            .env(var, sentinel)
            .assert()
            .success()
            .stdout(predicate::str::contains(sentinel).not());
    }
}

#[test]
fn soroban_prefixed_var_does_not_override_stellar_prefixed_var() {
    let sandbox = TestEnv::default();

    sandbox
        .new_assert_cmd("env")
        .env("STELLAR_NETWORK", "stellarnet")
        .env("SOROBAN_NETWORK", "sorobannet")
        .arg("STELLAR_NETWORK")
        .assert()
        .success()
        .stdout("stellarnet\n");
}

#[test]
fn soroban_prefixed_var_in_dotenv_does_not_override_stellar_prefixed_var() {
    let sandbox = TestEnv::default();
    fs::write(sandbox.dir().join(".env"), "SOROBAN_NETWORK=sorobannet\n").unwrap();

    sandbox
        .new_assert_cmd("env")
        .env("STELLAR_NETWORK", "stellarnet")
        .arg("STELLAR_NETWORK")
        .assert()
        .success()
        .stdout("stellarnet\n");
}

#[test]
fn soroban_prefixed_var_is_used_when_stellar_prefixed_var_is_unset() {
    let sandbox = TestEnv::default();

    sandbox
        .new_assert_cmd("env")
        .env("SOROBAN_NETWORK", "sorobannet")
        .arg("STELLAR_NETWORK")
        .assert()
        .success()
        .stdout("sorobannet\n");
}
