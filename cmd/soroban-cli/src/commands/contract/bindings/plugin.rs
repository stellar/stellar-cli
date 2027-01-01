//! Hands `stellar contract bindings <language>` to an installed plugin for the
//! languages whose generator is not built into the CLI.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

/// Binding languages that are placeholders in the CLI and are served by a plugin.
const PLUGIN_LANGUAGES: [&str; 6] = ["python", "java", "flutter", "swift", "php", "kmp"];

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error("running plugin `{}`: {source}", .bin.display())]
    PluginExec {
        bin: PathBuf,
        source: std::io::Error,
    },
}

/// If the command line invokes `contract bindings <language>` for a placeholder
/// language and a plugin for it is installed, runs the plugin with the remaining
/// arguments and exits with its status. Otherwise returns, so the built-in
/// placeholder reports that the language needs an external plugin.
///
/// This runs before clap parses, because the placeholder subcommands would
/// otherwise reject the plugin's own arguments.
pub fn run_plugin(root: clap::Command) -> Result<(), Error> {
    let args: Vec<OsString> = std::env::args_os().collect();
    let Some((language, plugin_args)) = plugin_args(root, &args) else {
        return Ok(());
    };
    let Some((bin, args)) = find_plugin(&language, plugin_args) else {
        return Ok(());
    };
    exec(&bin, args).map_err(|source| Error::PluginExec { bin, source })
}

/// Returns the language and the arguments after it when `args` invoke
/// `contract bindings <language>` for a placeholder language.
fn plugin_args(root: clap::Command, args: &[OsString]) -> Option<(String, Vec<OsString>)> {
    // `--help` stops clap before it reaches the subcommand, so drop it while
    // detecting the command. The plugin prints its own help.
    let help = [OsStr::new("--help"), OsStr::new("-h")];
    let detect = args.iter().filter(|a| !help.contains(&a.as_os_str()));
    let matches = root.ignore_errors(true).try_get_matches_from(detect).ok()?;
    let mut path = Vec::new();
    let mut current = &matches;
    while let Some((name, sub)) = current.subcommand() {
        path.push(name.to_string());
        current = sub;
    }
    let [contract, bindings, language] = path.as_slice() else {
        return None;
    };
    if contract != "contract"
        || bindings != "bindings"
        || !PLUGIN_LANGUAGES.contains(&language.as_str())
    {
        return None;
    }
    let mut rest = args.iter().skip(1);
    for name in ["contract", "bindings", language.as_str()] {
        rest.find(|a| a.as_os_str() == name)?;
    }
    Some((language.clone(), rest.cloned().collect()))
}

/// Finds the plugin for `language`, preferring `stellar-contract-bindings-<language>`
/// over the generic `stellar-contract-bindings`, which also receives the language.
/// This is the same lookup the CLI uses for languages without a built-in subcommand.
fn find_plugin(language: &str, plugin_args: Vec<OsString>) -> Option<(PathBuf, Vec<OsString>)> {
    if let Some(bin) = find_bin(&format!("contract-bindings-{language}")) {
        return Some((bin, plugin_args));
    }
    let bin = find_bin("contract-bindings")?;
    let mut args = vec![OsString::from(language)];
    args.extend(plugin_args);
    Some((bin, args))
}

fn find_bin(name: &str) -> Option<PathBuf> {
    which::which(format!("stellar-{name}"))
        .or_else(|_| which::which(format!("soroban-{name}")))
        .ok()
}

fn exec(bin: &PathBuf, args: Vec<OsString>) -> Result<(), std::io::Error> {
    let status = std::process::Command::new(bin).args(args).spawn()?.wait()?;
    std::process::exit(exit_code(status));
}

fn exit_code(status: std::process::ExitStatus) -> i32 {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return 128 + signal;
    }
    status.code().unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Root;
    use clap::CommandFactory;

    fn detect(args: &[&str]) -> Option<(String, Vec<String>)> {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        plugin_args(Root::command(), &args).map(|(lang, rest)| {
            (
                lang,
                rest.iter()
                    .map(|s| s.to_string_lossy().into_owned())
                    .collect(),
            )
        })
    }

    #[test]
    fn detects_placeholder_language_and_keeps_plugin_args() {
        assert_eq!(
            detect(&[
                "stellar",
                "contract",
                "bindings",
                "python",
                "--contract-id",
                "C123",
                "--output-dir",
                "out"
            ]),
            Some((
                "python".into(),
                vec![
                    "--contract-id".into(),
                    "C123".into(),
                    "--output-dir".into(),
                    "out".into()
                ]
            ))
        );
    }

    #[test]
    fn allows_global_flags_before_the_subcommand() {
        assert_eq!(
            detect(&["stellar", "-q", "contract", "bindings", "swift", "--wasm", "x.wasm"]),
            Some(("swift".into(), vec!["--wasm".into(), "x.wasm".into()]))
        );
    }

    #[test]
    fn forwards_help_to_the_plugin() {
        assert_eq!(
            detect(&["stellar", "contract", "bindings", "java", "--help"]),
            Some(("java".into(), vec!["--help".into()]))
        );
    }

    #[test]
    fn ignores_built_in_generators_and_other_commands() {
        assert_eq!(
            detect(&["stellar", "contract", "bindings", "rust", "--wasm", "x"]),
            None
        );
        assert_eq!(
            detect(&["stellar", "contract", "bindings", "typescript"]),
            None
        );
        assert_eq!(detect(&["stellar", "contract", "bindings"]), None);
        assert_eq!(detect(&["stellar", "contract", "build"]), None);
    }
}
