use std::{ffi::OsString, fmt::Debug, path::PathBuf};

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
    #[error(transparent)]
    Plugin(#[from] crate::commands::plugin::default::Error),
    #[error("typescript binding generation is not implemented in the stellar-cli, but is available via the tool located here: https://github.com/stellar/js-stellar-sdk#cli")]
    NotImplemented,
}

/// Hands `stellar contract bindings typescript ...` to the JS SDK plugin
/// (`stellar-contract-bindings-typescript`) with its arguments unchanged.
/// Called before clap parses, so the arguments follow the plugin's interface.
/// Returns `NotImplemented` if the plugin is not installed, and `Ok` if the
/// command is not this one.
pub fn run_plugin() -> Result<(), Error> {
    // TODO(native-ts-removal): delete this opt-in check so the plugin always runs.
    if !std::env::var("STELLAR_TS_BINDINGS_PLUGIN").is_ok_and(|v| v == "true") {
        return Ok(());
    }
    // Known limitation: this matches argv by position, so a global flag before
    // the subcommand (`stellar -q contract bindings typescript ...`) skips the
    // plugin and runs the native generator. `default::run` also falls back to a
    // shorter plugin name (e.g. `stellar-contract-bindings`) if this one is not
    // installed, and panics on non-UTF-8 arguments. Accepted while this opt-in
    // path is temporary.
    if !std::env::args()
        .skip(1)
        .take(3)
        .eq(["contract", "bindings", "typescript"])
    {
        return Ok(());
    }
    // `run` exits the process if it finds the plugin.
    crate::commands::plugin::default::run()?;
    Err(Error::NotImplemented)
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
