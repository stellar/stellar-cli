use clap::CommandFactory;
use std::path::{Path, PathBuf};
use tracing_subscriber::{fmt, EnvFilter};

use crate::commands::contract::arg_parsing::Error::HelpMessage;
use crate::commands::contract::deploy::wasm::Error::ArgParse;
use crate::commands::contract::invoke::Error::ArgParsing;
use crate::commands::contract::Error::{Deploy, Invoke};
use crate::commands::Error::Contract;
use crate::config::{
    locator::{cli_config_file, cli_config_file_from, warn_if_accessible},
    Config,
};
use crate::print::Print;
use crate::upgrade_check::upgrade_check;
use crate::{commands, env_vars, Root};
use std::error::Error;

#[tokio::main]
pub async fn main() {
    load_dotenv();

    // Map SOROBAN_ env vars to STELLAR_ env vars for backwards compatibility
    // with the soroban-cli prior to when the stellar-cli was released. An
    // already set STELLAR_ var takes precedence.
    let vars = env_vars::unprefixed();

    for var in vars {
        let soroban_key = format!("SOROBAN_{var}");
        let stellar_key = format!("STELLAR_{var}");
        if std::env::var_os(&stellar_key).is_some() {
            continue;
        }
        if let Ok(val) = std::env::var(soroban_key) {
            std::env::set_var(stellar_key, val);
        }
    }

    set_env_from_config();

    let mut root = Root::new().unwrap_or_else(|e| match e {
        commands::Error::Clap(e) => {
            let mut cmd = Root::command();
            e.format(&mut cmd).exit();
        }
        e => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    });

    // Now use root to setup the logger
    if let Some(level) = root.global_args.log_level() {
        let mut e_filter = EnvFilter::from_default_env()
            .add_directive("hyper=off".parse().unwrap())
            .add_directive(format!("stellar_cli={level}").parse().unwrap())
            .add_directive("stellar_rpc_client=off".parse().unwrap())
            .add_directive(format!("soroban_cli={level}").parse().unwrap());

        for filter in &root.global_args.filter_logs {
            e_filter = e_filter.add_directive(
                filter
                    .parse()
                    .map_err(|e| {
                        eprintln!("{e}: {filter}");
                        std::process::exit(1);
                    })
                    .unwrap(),
            );
        }

        let builder = fmt::Subscriber::builder()
            .with_env_filter(e_filter)
            .with_ansi(false)
            .with_writer(std::io::stderr);

        let subscriber = builder.finish();
        tracing::subscriber::set_global_default(subscriber)
            .expect("Failed to set the global tracing subscriber");
    }

    // Spawn a thread to check if a new version exists.
    // It depends on logger, so we need to place it after
    // the code block that initializes the logger.
    tokio::spawn(async move {
        upgrade_check(root.global_args.quiet).await;
    });

    let printer = Print::new(root.global_args.quiet);

    // The CLI never changes the permissions of its config and data roots, as
    // they may be shared directories, so only flag them when they're loose.
    if let Ok(dir) = root.global_args.locator.global_config_path() {
        warn_if_accessible(&printer, &dir);
    }
    if let Ok(dir) = crate::config::data::data_local_dir() {
        warn_if_accessible(&printer, &dir);
    }

    if let Err(e) = root.run().await {
        // TODO: source is None (should be HelpMessage)
        let _source = commands::Error::source(&e);
        // TODO use source instead
        if let Contract(Invoke(ArgParsing(HelpMessage(help)))) = e {
            println!("{help}");
            std::process::exit(1);
        }
        if let Contract(Deploy(ArgParse(HelpMessage(help)))) = e {
            println!("{help}");
            std::process::exit(1);
        }
        // When a command migrated to the `Output` system requested JSON, render
        // the error as JSON on stdout so machine consumers get parseable output
        // instead of the human line. The process still exits non-zero: this is a
        // failure, the JSON body is just a parseable representation of it.
        if let Some(format) = json_error_format(&root.cmd) {
            let output = crate::output::Output::new(format, root.global_args.quiet);
            let _ = output.json_value(&crate::output::error_json(&e, error_type(&e)));
            std::process::exit(1);
        }
        printer.errorln(format!("error: {e}"));
        std::process::exit(1);
    }
}

// Load config.toml defaults as env vars, honoring --config-dir if present in raw args.
fn set_env_from_config() {
    let config_file = config_dir_from_raw_args()
        .map(|dir| dir.join("config.toml"))
        .or_else(|| cli_config_file().ok());

    let config = config_file
        .as_deref()
        .and_then(|p| Config::load(p).ok())
        .unwrap_or_default();

    set_env_value_from_config("STELLAR_ACCOUNT", config.defaults.identity);
    set_env_value_from_config("STELLAR_NETWORK", config.defaults.network);
    set_env_value_from_config("STELLAR_INCLUSION_FEE", config.defaults.inclusion_fee);
    set_env_value_from_config("STELLAR_CONTAINER_ENGINE", config.defaults.container_engine);
}

// Resolve the effective JSON output `Format` for the top-level error handler
// from the *parsed* command. Only commands migrated to the `Output` system
// participate: for those, we read their own `--output` field (honoring the
// per-command default), so a JSON failure renders as a structured envelope on
// stdout. Non-migrated commands return `None` and keep the human error line —
// this avoids silently changing their failure contract (and, for streaming
// commands like `events`, avoids splicing an error object into their stdout).
fn json_error_format(cmd: &commands::Cmd) -> Option<crate::output::Format> {
    use crate::commands::network;
    use crate::output::Format;

    use crate::commands::token;

    let format: Format = match cmd {
        commands::Cmd::Network(network::Cmd::Health(cmd)) => cmd.output.into(),
        commands::Cmd::Network(network::Cmd::Info(cmd)) => cmd.output.into(),
        commands::Cmd::Network(network::Cmd::Settings(cmd)) => cmd.output.into(),
        commands::Cmd::Token(token::Cmd::Transfer(cmd)) => cmd.output.into(),
        commands::Cmd::Token(token::Cmd::TransferFrom(cmd)) => cmd.output.into(),
        commands::Cmd::Token(token::Cmd::Burn(cmd)) => cmd.output.into(),
        commands::Cmd::Token(token::Cmd::BurnFrom(cmd)) => cmd.output.into(),
        commands::Cmd::Token(token::Cmd::Balance(cmd)) => cmd.output.into(),
        commands::Cmd::Token(token::Cmd::Name(cmd)) => cmd.output.into(),
        commands::Cmd::Token(token::Cmd::Symbol(cmd)) => cmd.output.into(),
        commands::Cmd::Token(token::Cmd::Decimals(cmd)) => cmd.output.into(),
        commands::Cmd::Token(token::Cmd::Approve(cmd)) => cmd.output.into(),
        commands::Cmd::Token(token::Cmd::Allowance(cmd)) => cmd.output.into(),
        commands::Cmd::Token(token::Cmd::Mint(cmd)) => cmd.output.into(),
        commands::Cmd::Token(token::Cmd::Clawback(cmd)) => cmd.output.into(),
        commands::Cmd::Token(token::Cmd::SetAdmin(cmd)) => cmd.output.into(),
        commands::Cmd::Token(token::Cmd::SetAuthorized(cmd)) => cmd.output.into(),
        commands::Cmd::Checkout(cmd) => cmd.output.into(),
        _ => return None,
    };

    matches!(format, Format::Json | Format::JsonFormatted).then_some(format)
}

// Machine-readable `type` discriminator for the JSON error envelope. Commands
// that classify their failures provide a specific slug (e.g. `sac_not_deployed`);
// everything else falls back to `unknown`.
fn error_type(err: &commands::Error) -> &'static str {
    match err {
        commands::Error::Token(e) => e.error_type(),
        commands::Error::Checkout(e) => e.error_type(),
        _ => "unknown",
    }
}

// Load the nearest `.env` file. Whether parent directories are searched is
// controlled by `settings.dotenv_parent_resolution` in config.toml. A
// `STELLAR_CONFIG_HOME` or `XDG_CONFIG_HOME` set in the `.env` of the current
// directory is honored when locating that config, but one set in a parent
// `.env` is not, so a parent `.env` can't decide whether it gets loaded.
fn load_dotenv() {
    let Ok(cwd) = std::env::current_dir() else {
        return;
    };
    let env_file = nearest_env_file(&cwd);

    let config_file = config_dir_from_raw_args()
        .map(|dir| dir.join("config.toml"))
        .or_else(|| {
            let cwd_env_file = env_file.as_deref().filter(|p| p.parent() == Some(&cwd));
            let (stellar_config_home, xdg_config_home) = config_home_vars(cwd_env_file);
            cli_config_file_from(stellar_config_home, xdg_config_home).ok()
        });

    let config = config_file
        .as_deref()
        .and_then(|p| Config::load(p).ok())
        .unwrap_or_default();

    let parent_resolution = config.settings.dotenv_parent_resolution;
    let env_file =
        env_file.filter(|p| parent_resolution != Some(false) || p.parent() == Some(&cwd));

    if let Some(path) = env_file {
        let _ = dotenvy::from_path(path);
    }

    if parent_resolution.is_none() && !quiet_from_raw_args() {
        warn_dotenv_parent_resolution_unset(config_file.as_deref());
    }
}

fn nearest_env_file(cwd: &Path) -> Option<PathBuf> {
    cwd.ancestors()
        .map(|dir| dir.join(".env"))
        .find(|path| path.is_file())
}

// Config directory env vars, preferring the process environment over the
// values set in the given `.env` file. Nothing is set in the environment.
fn config_home_vars(env_file: Option<&Path>) -> (Option<String>, Option<String>) {
    let mut stellar_config_home = std::env::var("STELLAR_CONFIG_HOME").ok();
    let mut xdg_config_home = std::env::var("XDG_CONFIG_HOME").ok();

    if let Some(iter) = env_file.and_then(|p| dotenvy::from_path_iter(p).ok()) {
        for (key, value) in iter.flatten() {
            match key.as_str() {
                "STELLAR_CONFIG_HOME" if stellar_config_home.is_none() => {
                    stellar_config_home = Some(value);
                }
                "XDG_CONFIG_HOME" if xdg_config_home.is_none() => xdg_config_home = Some(value),
                _ => {}
            }
        }
    }

    (stellar_config_home, xdg_config_home)
}

fn warn_dotenv_parent_resolution_unset(config_file: Option<&Path>) {
    let path = config_file.map_or_else(
        || "config.toml".to_string(),
        |p| crate::utils::escape_control_characters(&p.display().to_string()),
    );
    let has_settings = config_file
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|data| data.parse::<toml::Table>().ok())
        .is_some_and(|table| table.contains_key("settings"));

    let settings_line = if has_settings {
        "   [settings]"
    } else {
        "  +[settings]"
    };
    let diff = format!("{settings_line}\n  +dotenv_parent_resolution = false");

    Print::new(false).warnln(format!(
        "settings.dotenv_parent_resolution is not set, so .env files are loaded from parent directories. Unless explicitly set, it will default to false in the next major release. Add it to {path}:\n\n{diff}\n"
    ));
}

fn quiet_from_raw_args() -> bool {
    std::env::args_os()
        .skip(1)
        .take_while(|arg| arg != "--")
        .any(|arg| arg == "--quiet" || arg == "-q")
}

fn config_dir_from_raw_args() -> Option<PathBuf> {
    use std::ffi::OsStr;
    let mut iter = std::env::args_os().peekable();
    while let Some(arg) = iter.next() {
        if arg == OsStr::new("--") {
            break;
        }
        if arg == OsStr::new("--config-dir") {
            return iter.next().map(PathBuf::from);
        }
        if let Some(val) = arg.to_str().and_then(|s| s.strip_prefix("--config-dir=")) {
            return Some(PathBuf::from(val));
        }
    }
    None
}

// Set an env var from a config file if the env var is not already set.
// Additionally, a `$NAME_SOURCE` variant will be set, which allows
// `stellar env` to properly identity the source.
fn set_env_value_from_config<T: std::fmt::Display>(name: &str, value: Option<T>) {
    let Some(value) = value else {
        return;
    };

    std::env::remove_var(format!("{name}_SOURCE"));

    if std::env::var(name).is_err() {
        std::env::set_var(name, value.to_string());
        std::env::set_var(format!("{name}_SOURCE"), "use");
    }
}
