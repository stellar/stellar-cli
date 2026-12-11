use std::{
    ffi::{OsStr, OsString},
    fmt::Debug,
    path::PathBuf,
};

use clap::Parser;
use soroban_spec_tools::contract as spec_tools;
use soroban_spec_typescript::boilerplate::Project;

use crate::commands::contract::info::shared as contract_spec;
use crate::print::Print;
use soroban_spec_tools::contract::Spec;

#[derive(Parser, Debug, Clone)]
#[group(skip)]
pub struct Cmd {
    #[command(flatten)]
    pub wasm_or_hash_or_contract_id: contract_spec::Args,
    /// Where to place generated project
    #[arg(long)]
    pub output_dir: PathBuf,
    /// Whether to overwrite output directory if it already exists
    #[arg(long)]
    pub overwrite: bool,
}

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error("--output-dir cannot be a file: {0:?}")]
    IsFile(PathBuf),

    #[error("--output-dir already exists and you did not specify --overwrite: {0:?}")]
    OutputDirExists(PathBuf),

    #[error("--output-dir filepath not representable as utf-8: {0:?}")]
    NotUtf8(OsString),

    #[error(transparent)]
    Spec(#[from] spec_tools::Error),
    #[error("Failed to get file name from path: {0:?}")]
    FailedToGetFileName(PathBuf),
    #[error("--output-dir basename '{0}' is not a valid npm package name: {1}. Use only lowercase alphanumeric characters, hyphens, dots, and underscores")]
    InvalidContractName(String, String),
    #[error(transparent)]
    WasmOrContract(#[from] contract_spec::Error),
    #[error(transparent)]
    Xdr(#[from] crate::xdr::Error),
    #[error("`stellar-contract-bindings-typescript` not found in PATH; install it with `npm install -g @stellar/stellar-sdk` or unset STELLAR_TS_BINDINGS_PLUGIN")]
    PluginNotFound,
    #[error("running `{}`: {source}", .bin.display())]
    PluginExec {
        bin: PathBuf,
        source: std::io::Error,
    },
}

const PLUGIN_BIN: &str = "stellar-contract-bindings-typescript";
const SUBCOMMAND: [&str; 3] = ["contract", "bindings", "typescript"];

/// Hands `stellar contract bindings typescript ...` to the JS SDK plugin
/// (`stellar-contract-bindings-typescript`) with its arguments unchanged.
/// Called before clap parses, so the arguments follow the plugin's interface.
/// Returns `Ok` if not opted in or the command is not this one; otherwise it
/// exits with the plugin's status.
pub fn run_plugin(root: clap::Command) -> Result<(), Error> {
    // TODO(native-ts-removal): delete this opt-in check so the plugin always runs.
    if !std::env::var("STELLAR_TS_BINDINGS_PLUGIN").is_ok_and(|v| is_enabled(&v)) {
        return Ok(());
    }
    let args: Vec<OsString> = std::env::args_os().collect();
    let Some(plugin_args) = plugin_args(root, &args) else {
        return Ok(());
    };
    let bin = which::which(PLUGIN_BIN).map_err(|_| Error::PluginNotFound)?;
    crate::commands::plugin::default::exec(&bin, plugin_args)
        .map_err(|source| Error::PluginExec { bin, source })
}

/// Same truthiness as clap's env parsing for bool flags (e.g. STELLAR_NO_CACHE).
fn is_enabled(value: &str) -> bool {
    !matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "" | "0" | "false" | "no" | "n" | "off"
    )
}

/// Returns the arguments after `typescript` if `args` invoke
/// `contract bindings typescript`, allowing global flags anywhere before it.
fn plugin_args(root: clap::Command, args: &[OsString]) -> Option<Vec<OsString>> {
    // `--help` stops clap before it reaches the subcommand; the plugin prints its own.
    let help = [OsStr::new("--help"), OsStr::new("-h")];
    let detect = args.iter().filter(|a| !help.contains(&a.as_os_str()));
    let matches = root.ignore_errors(true).try_get_matches_from(detect).ok()?;
    let mut path = Vec::new();
    let mut current = &matches;
    while let Some((name, sub)) = current.subcommand() {
        path.push(name);
        current = sub;
    }
    if path != SUBCOMMAND {
        return None;
    }
    let mut rest = args.iter().skip(1);
    for name in SUBCOMMAND {
        rest.find(|a| a.as_os_str() == name)?;
    }
    Some(rest.cloned().collect())
}

// TODO(native-ts-removal): replace `Cmd` with an empty placeholder like
// `python.rs` whose `run` returns `Error::NotImplemented`, and delete the
// `soroban-spec-typescript` dependency.
impl Cmd {
    pub async fn run(&self) -> Result<(), Error> {
        self.execute(false).await
    }

    pub async fn execute(&self, quiet: bool) -> Result<(), Error> {
        let print = Print::new(quiet);

        // TODO(native-ts-removal): delete with the native generator.
        print.warnln(
            "`stellar contract bindings typescript` is deprecated. Use the JavaScript Stellar SDK \
             instead: https://github.com/stellar/js-stellar-sdk#cli. To try it through this \
             command, install it with `npm install -g @stellar/stellar-sdk` and set \
             STELLAR_TS_BINDINGS_PLUGIN=true.",
        );

        let contract_spec::Fetched { contract, source } =
            contract_spec::fetch(&self.wasm_or_hash_or_contract_id, &print).await?;

        let spec = match contract {
            contract_spec::Contract::Wasm { wasm_bytes } => Spec::new(&wasm_bytes)?.spec,
            contract_spec::Contract::StellarAssetContract => {
                soroban_spec::read::parse_raw(&stellar_asset_spec::xdr())?
            }
        };

        if self.output_dir.is_file() {
            return Err(Error::IsFile(self.output_dir.clone()));
        }
        if self.output_dir.exists() {
            if self.overwrite {
                std::fs::remove_dir_all(&self.output_dir)?;
            } else {
                return Err(Error::OutputDirExists(self.output_dir.clone()));
            }
        }
        std::fs::create_dir_all(&self.output_dir)?;
        let p: Project = self.output_dir.clone().try_into()?;
        let absolute_path = self.output_dir.canonicalize()?;
        let file_name = absolute_path
            .file_name()
            .ok_or_else(|| Error::FailedToGetFileName(absolute_path.clone()))?;
        let contract_name = &file_name
            .to_str()
            .ok_or_else(|| Error::NotUtf8(file_name.to_os_string()))?;
        soroban_spec_typescript::validate_npm_package_name(contract_name)
            .map_err(|reason| Error::InvalidContractName((*contract_name).to_string(), reason))?;
        let (resolved_address, network) = match source {
            contract_spec::Source::Contract {
                resolved_address,
                network,
            } => {
                print.infoln(format!("Embedding contract address: {resolved_address}"));
                (Some(resolved_address), Some(network))
            }
            contract_spec::Source::Wasm { network, .. } => (None, Some(network)),
            contract_spec::Source::File { .. } => (None, None),
        };
        p.init(
            contract_name,
            resolved_address.as_deref(),
            network.as_ref().map(|n| n.rpc_url.as_ref()),
            network.as_ref().map(|n| n.network_passphrase.as_ref()),
            &spec,
        )?;
        print.checkln("Generated!");
        print.infoln(format!(
            "Run \"npm install && npm run build\" in {:?} to build the JavaScript NPM package.",
            self.output_dir
        ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Root;
    use clap::CommandFactory;

    fn forwarded(args: &[&str]) -> Option<Vec<String>> {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        plugin_args(Root::command(), &args)
            .map(|a| a.iter().map(|s| s.to_string_lossy().into_owned()).collect())
    }

    #[test]
    fn forwards_plugin_only_flags() {
        assert_eq!(
            forwarded(&[
                "stellar",
                "contract",
                "bindings",
                "typescript",
                "--wasm",
                "x.wasm",
                "--timeout",
                "5"
            ]),
            Some(vec![
                "--wasm".into(),
                "x.wasm".into(),
                "--timeout".into(),
                "5".into()
            ])
        );
    }

    #[test]
    fn allows_global_flags_before_subcommand() {
        assert_eq!(
            forwarded(&[
                "stellar",
                "-q",
                "--config-dir",
                "cfg",
                "contract",
                "bindings",
                "typescript",
                "--output-dir",
                "out"
            ]),
            Some(vec!["--output-dir".into(), "out".into()])
        );
    }

    #[test]
    fn forwards_help() {
        assert_eq!(
            forwarded(&["stellar", "contract", "bindings", "typescript", "--help"]),
            Some(vec!["--help".into()])
        );
    }

    #[test]
    fn ignores_other_commands() {
        assert_eq!(
            forwarded(&["stellar", "contract", "bindings", "rust", "--wasm", "x"]),
            None
        );
        assert_eq!(forwarded(&["stellar", "contract", "build"]), None);
        assert_eq!(forwarded(&["stellar", "typescript"]), None);
    }

    #[test]
    fn opt_in_values() {
        for v in ["true", "TRUE", "1", "yes", "on"] {
            assert!(is_enabled(v), "{v}");
        }
        for v in ["", "false", "0", "no", "off"] {
            assert!(!is_enabled(v), "{v}");
        }
    }
}
