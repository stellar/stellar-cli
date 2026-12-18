use crate::xdr;

use crate::xdr::{ContractDataEntry, ContractExecutable, ScContractInstance, ScSpecEntry, ScVal};

use soroban_spec::read::FromWasmError;
pub use soroban_spec_tools::contract as contract_spec;

use crate::commands::global;
use crate::config::{self, data, locator, network};
use crate::rpc;
use crate::utils::rpc::{get_remote_wasm_from_hash, resolve_external_ref_wasm_hash};

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error("parsing contract spec: {0}")]
    CannotParseContractSpec(FromWasmError),
    #[error(transparent)]
    Rpc(#[from] rpc::Error),
    #[error("missing result")]
    MissingResult,
    #[error(transparent)]
    Data(#[from] data::Error),
    #[error(transparent)]
    Xdr(#[from] xdr::Error),
    #[error(transparent)]
    Network(#[from] network::Error),
    #[error(transparent)]
    Config(#[from] config::Error),
    #[error(transparent)]
    ContractSpec(#[from] contract_spec::Error),
}

///
/// # Errors
pub async fn get_remote_contract_spec(
    contract_id: &[u8; 32],
    locator: &locator::Args,
    network: &network::Args,
    global_args: Option<&global::Args>,
    config: Option<&config::Args>,
) -> Result<Vec<ScSpecEntry>, Error> {
    let network = config.map_or_else(
        || network.get(locator).map_err(Error::from),
        |c| c.get_network().map_err(Error::from),
    )?;
    tracing::trace!(?network);
    let client = network.rpc_client()?;
    get_contract_spec(&client, contract_id, global_args).await
}

pub(crate) async fn get_contract_spec(
    client: &rpc::Client,
    contract_id: &[u8; 32],
    global_args: Option<&global::Args>,
) -> Result<Vec<ScSpecEntry>, Error> {
    let r = client.get_contract_data(contract_id).await?;
    tracing::trace!("{r:?}");

    let ContractDataEntry {
        val: ScVal::ContractInstance(ScContractInstance { executable, .. }),
        ..
    } = r
    else {
        return Err(Error::MissingResult);
    };

    // Get the contract spec entries based on the executable type. Both a
    // direct Wasm executable and a CAP-85 externally managed executable
    // resolve to a Wasm hash whose spec is fetched (and cached) the same way.
    Ok(match executable {
        ContractExecutable::StellarAsset => {
            soroban_spec::read::parse_raw(&stellar_asset_spec::xdr())?
        }
        ContractExecutable::Wasm(hash) => {
            get_spec_for_wasm_hash(client, &hash, global_args).await?
        }
        ContractExecutable::ExternalRef(external_ref) => {
            let hash = resolve_external_ref_wasm_hash(client, &external_ref).await?;
            get_spec_for_wasm_hash(client, &hash, global_args).await?
        }
    })
}

async fn get_spec_for_wasm_hash(
    client: &rpc::Client,
    hash: &xdr::Hash,
    global_args: Option<&global::Args>,
) -> Result<Vec<ScSpecEntry>, Error> {
    let hash_str = hash.to_string();
    if let Ok(entries) = data::read_spec(&hash_str) {
        return Ok(entries);
    }
    let raw_wasm = get_remote_wasm_from_hash(client, hash).await?;
    let res = contract_spec::Spec::new(&raw_wasm)?.spec;
    if global_args.is_none_or(|a| !a.no_cache) {
        data::write_spec(&hash_str, &res)?;
    }
    Ok(res)
}
