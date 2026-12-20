use phf::phf_map;
use sha2::{Digest, Sha256};
use stellar_strkey::ed25519::PrivateKey;

use crate::{
    print::Print,
    xdr::{
        self, Asset, ContractIdPreimage, Hash, HashIdPreimage, HashIdPreimageContractId, Limits,
        ScMap, ScMapEntry, ScVal, Transaction, TransactionEnvelope, TransactionSignaturePayload,
        TransactionSignaturePayloadTaggedTransaction, WriteXdr,
    },
};

pub use soroban_spec_tools::contract as contract_spec;

use crate::config::network::Network;

/// Depth limit when encoding and decoding XDR.
///
/// 500 matches `soroban-env-host`'s `DEFAULT_XDR_RW_LIMITS`.
pub(crate) const XDR_DEPTH_LIMIT: u32 = 500;

/// A transaction's sequence number must be exactly one greater than the source
/// account's current sequence number, which any account can raise to
/// `i64::MAX` with a single `bump_sequence` operation. Incrementing past that
/// point must surface as an error instead of an integer-overflow panic.
#[derive(thiserror::Error, Debug)]
#[error("account sequence number is at the maximum value ({0}); no further transactions can be submitted from this account")]
pub struct SequenceNumberOverflow(pub i64);

/// Returns the sequence number for the next transaction of an account
/// currently at `current`, erroring if the account is at `i64::MAX`.
///
/// # Errors
///
/// Returns [`SequenceNumberOverflow`] when `current` is `i64::MAX`.
pub(crate) fn next_sequence_number(current: i64) -> Result<i64, SequenceNumberOverflow> {
    current
        .checked_add(1)
        .ok_or(SequenceNumberOverflow(current))
}

/// # Errors
///
/// Might return an error
pub fn contract_hash(contract: &[u8]) -> Result<Hash, xdr::Error> {
    Ok(Hash(Sha256::digest(contract).into()))
}

/// Compute the transaction hash for a given transaction envelope.
///
/// # Errors
///
/// If the transaction envelope contains unsupported types (e.g., TxV0), this function will return an error.
/// If an XDR error is encountered during processing, it will be propagated.
pub fn transaction_env_hash(
    tx_env: &TransactionEnvelope,
    network_passphrase: &str,
) -> Result<[u8; 32], xdr::Error> {
    match tx_env {
        TransactionEnvelope::Tx(ref v1_env) => transaction_hash(&v1_env.tx, network_passphrase),
        TransactionEnvelope::TxFeeBump(ref fee_bump_env) => {
            fee_bump_transaction_hash(&fee_bump_env.tx, network_passphrase)
        }
        TransactionEnvelope::TxV0(_) => Err(xdr::Error::Unsupported),
    }
}

/// # Errors
///
/// Might return an error
pub fn transaction_hash(
    tx: &Transaction,
    network_passphrase: &str,
) -> Result<[u8; 32], xdr::Error> {
    let signature_payload = TransactionSignaturePayload {
        network_id: Hash(Sha256::digest(network_passphrase).into()),
        tagged_transaction: TransactionSignaturePayloadTaggedTransaction::Tx(tx.clone()),
    };
    Ok(Sha256::digest(signature_payload.to_xdr(Limits::depth(XDR_DEPTH_LIMIT))?).into())
}

/// # Errors
///
/// Might return an error
pub fn fee_bump_transaction_hash(
    fee_bump_tx: &xdr::FeeBumpTransaction,
    network_passphrase: &str,
) -> Result<[u8; 32], xdr::Error> {
    let signature_payload = TransactionSignaturePayload {
        network_id: Hash(Sha256::digest(network_passphrase).into()),
        tagged_transaction: TransactionSignaturePayloadTaggedTransaction::TxFeeBump(
            fee_bump_tx.clone(),
        ),
    };
    Ok(Sha256::digest(signature_payload.to_xdr(Limits::depth(XDR_DEPTH_LIMIT))?).into())
}

static EXPLORERS: phf::Map<&'static str, &'static str> = phf_map! {
    "Test SDF Network ; September 2015" => "https://stellar.expert/explorer/testnet",
    "Public Global Stellar Network ; September 2015" => "https://stellar.expert/explorer/public",
};

static LAB_CONTRACT_URLS: phf::Map<&'static str, &'static str> = phf_map! {
    "Test SDF Network ; September 2015" => "https://lab.stellar.org/r/testnet/contract/{contract_id}",
    "Public Global Stellar Network ; September 2015" => "https://lab.stellar.org/r/mainnet/contract/{contract_id}",
};

pub fn explorer_url_for_transaction(network: &Network, tx_hash: &str) -> Option<String> {
    EXPLORERS
        .get(&network.network_passphrase)
        .map(|base_url| format!("{base_url}/tx/{tx_hash}"))
}

pub fn explorer_url_for_account(network: &Network, account: &str) -> Option<String> {
    EXPLORERS
        .get(&network.network_passphrase)
        .map(|base_url| format!("{base_url}/account/{account}"))
}

pub fn lab_url_for_contract(
    network: &Network,
    contract_id: &stellar_strkey::Contract,
) -> Option<String> {
    LAB_CONTRACT_URLS
        .get(&network.network_passphrase)
        .map(|base_url| base_url.replace("{contract_id}", &contract_id.to_string()))
}

/// # Errors
///
/// Might return an error
pub fn contract_id_from_str(
    contract_id: &str,
) -> Result<stellar_strkey::Contract, stellar_strkey::DecodeError> {
    soroban_spec_tools::utils::contract_id_from_str(contract_id).map(stellar_strkey::Contract)
}

/// # Errors
/// May not find a config dir
pub fn find_config_dir(mut pwd: std::path::PathBuf) -> std::io::Result<std::path::PathBuf> {
    loop {
        let stellar_dir = pwd.join(".stellar");
        let stellar_exists = stellar_dir.exists();

        let soroban_dir = pwd.join(".soroban");
        let soroban_exists = soroban_dir.exists();

        if stellar_exists && soroban_exists {
            tracing::warn!("the .stellar and .soroban config directories exist at path {pwd:?}, using the .stellar");
        }

        if stellar_exists {
            return Ok(stellar_dir);
        }

        if soroban_exists {
            return Ok(soroban_dir);
        }

        if !pwd.pop() {
            break;
        }
    }

    Err(std::io::Error::other("stellar directory not found"))
}

pub(crate) fn into_signing_key(key: &PrivateKey) -> ed25519_dalek::SigningKey {
    let secret: ed25519_dalek::SecretKey = key.0;
    ed25519_dalek::SigningKey::from_bytes(&secret)
}

pub fn deprecate_message(print: Print, arg: &str, hint: &str) {
    print.warnln(
        format!("`{arg}` is deprecated and will be removed in future versions of the CLI. {hint}")
            .trim(),
    );
}

/// Used in tests
#[cfg(test)]
pub(crate) fn parse_secret_key(
    s: &str,
) -> Result<ed25519_dalek::SigningKey, stellar_strkey::DecodeError> {
    Ok(into_signing_key(&PrivateKey::from_string(s)?))
}

pub fn is_hex_string(s: &str) -> bool {
    s.chars().all(|s| s.is_ascii_hexdigit())
}

pub fn escape_control_characters(s: &str) -> String {
    escape_control_characters_where(s, char::is_control)
}

/// Like [`escape_control_characters`], but keeps `\n` and `\t` so multi-line
/// messages stay readable.
pub fn escape_control_characters_keep_whitespace(s: &str) -> String {
    escape_control_characters_where(s, |c| c.is_control() && c != '\n' && c != '\t')
}

fn escape_control_characters_where(s: &str, escape: impl Fn(char) -> bool) -> String {
    use std::fmt::Write as _;
    let mut result = String::with_capacity(s.len());
    for c in s.chars() {
        if escape(c) {
            let mut buf = [0u8; 4];
            for &byte in c.encode_utf8(&mut buf).as_bytes() {
                write!(result, "\\x{byte:02x}").unwrap();
            }
        } else {
            result.push(c);
        }
    }
    result
}

pub fn contract_id_hash_from_asset(
    asset: &Asset,
    network_passphrase: &str,
) -> stellar_strkey::Contract {
    let network_id = Hash(Sha256::digest(network_passphrase.as_bytes()).into());
    let preimage = HashIdPreimage::ContractId(HashIdPreimageContractId {
        network_id,
        contract_id_preimage: ContractIdPreimage::Asset(asset.clone()),
    });
    let preimage_xdr = preimage
        .to_xdr(Limits::depth(XDR_DEPTH_LIMIT))
        .expect("HashIdPreimage should not fail encoding to xdr");
    stellar_strkey::Contract(Sha256::digest(preimage_xdr).into())
}

pub fn get_name_from_stellar_asset_contract_storage(storage: &ScMap) -> Option<String> {
    if let Some(ScMapEntry {
        val: ScVal::Map(Some(map)),
        ..
    }) = storage
        .iter()
        .find(|ScMapEntry { key, .. }| key == &ScVal::Symbol("METADATA".try_into().unwrap()))
    {
        if let Some(ScMapEntry {
            val: ScVal::String(name),
            ..
        }) = map
            .iter()
            .find(|ScMapEntry { key, .. }| key == &ScVal::Symbol("name".try_into().unwrap()))
        {
            Some(name.to_string())
        } else {
            None
        }
    } else {
        None
    }
}

pub mod http {
    use std::time::Duration;

    use crate::commands::version;
    fn user_agent() -> String {
        format!("{}/{}", env!("CARGO_PKG_NAME"), version::pkg())
    }

    const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

    /// Creates and returns a configured `reqwest::Client`.
    ///
    /// # Panics
    ///
    /// Panics if the Client initialization fails.
    pub fn client() -> reqwest::Client {
        // Why we panic here:
        // 1. Client initialization failures are rare and usually indicate serious issues.
        // 2. The application cannot function properly without a working HTTP client.
        // 3. This simplifies error handling for callers, as they can assume a valid client.
        reqwest::Client::builder()
            .user_agent(user_agent())
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .expect("Failed to build reqwest client")
    }
}

pub mod url {
    use url::Url;

    /// Query parameter names containing any of these (case-insensitive) have
    /// their values redacted.
    const SENSITIVE_QUERY_PARAMS: &[&str] = &["token", "key", "secret", "auth"];

    fn is_sensitive_query_param(name: &str) -> bool {
        let name = name.to_lowercase();
        SENSITIVE_QUERY_PARAMS.iter().any(|s| name.contains(s))
    }

    /// Returns the given URL with the password component and the values of
    /// credential-like query parameters replaced by the literal `redacted`. If
    /// the URL is not parseable, it is returned unchanged.
    pub fn redact_url(url: &str) -> String {
        let Ok(mut url) = Url::parse(url) else {
            return url.to_string();
        };
        if url.password().is_some() {
            let _ = url.set_password(Some("redacted"));
        }
        let pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
        if pairs.iter().any(|(k, _)| is_sensitive_query_param(k)) {
            url.query_pairs_mut()
                .clear()
                .extend_pairs(pairs.iter().map(|(k, v)| {
                    let v = if is_sensitive_query_param(k) {
                        "redacted"
                    } else {
                        v.as_str()
                    };
                    (k.as_str(), v)
                }));
        }
        url.to_string()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn leaves_url_without_password_unchanged() {
            let plain = "https://rpc.example.com/soroban";
            assert_eq!(redact_url(plain), plain);

            let user_only = "https://alice@rpc.example.com/soroban";
            assert_eq!(redact_url(user_only), user_only);
        }

        #[test]
        fn replaces_password_with_placeholder() {
            let with_password = "https://alice:supersecret@rpc.example.com/soroban";
            let redacted = redact_url(with_password);
            assert!(
                !redacted.contains("supersecret"),
                "password leaked: {redacted}"
            );
            assert!(
                redacted.contains("alice:redacted"),
                "expected `alice:redacted`: {redacted}"
            );
            assert!(
                redacted.contains("rpc.example.com/soroban"),
                "expected host and path preserved: {redacted}"
            );
        }

        #[test]
        fn replaces_sensitive_query_values_with_placeholder() {
            let marker = "query_marker_9f3a";
            for name in [
                "api_key",
                "apiKey",
                "X-Api-Key",
                "access_token",
                "Token",
                "client_secret",
                "auth",
                "authorization",
            ] {
                let url = format!("https://rpc.example.com/soroban?{name}={marker}");
                let redacted = redact_url(&url);
                assert!(!redacted.contains(marker), "{name} leaked: {redacted}");
                assert_eq!(
                    redacted,
                    format!("https://rpc.example.com/soroban?{name}=redacted")
                );
            }
        }

        #[test]
        fn keeps_non_sensitive_query_params_in_order() {
            let url = "https://rpc.example.com/soroban?network=testnet&api_key=secret1&page=2";
            assert_eq!(
                redact_url(url),
                "https://rpc.example.com/soroban?network=testnet&api_key=redacted&page=2"
            );
        }

        #[test]
        fn leaves_query_without_sensitive_params_unchanged() {
            let url = "https://rpc.example.com/soroban?network=test%20net&page=2";
            assert_eq!(redact_url(url), url);
        }

        #[test]
        fn redacts_password_and_query_token_together() {
            let url = "https://alice:supersecret@rpc.example.com/soroban?token=tok123";
            let redacted = redact_url(url);
            assert!(
                !redacted.contains("supersecret"),
                "password leaked: {redacted}"
            );
            assert!(!redacted.contains("tok123"), "token leaked: {redacted}");
            assert_eq!(
                redacted,
                "https://alice:redacted@rpc.example.com/soroban?token=redacted"
            );
        }

        #[test]
        fn returns_input_when_unparseable() {
            let bad = "not a url";
            assert_eq!(redact_url(bad), bad);
        }
    }
}

pub mod args {
    #[derive(thiserror::Error, Debug)]
    pub enum DeprecatedError<'a> {
        #[error("This argument has been removed and will be not be recognized by the future versions of CLI: {0}"
        )]
        RemovedArgument(&'a str),
    }

    #[macro_export]
    /// Mark argument as removed with an error to be printed when it's used.
    macro_rules! error_on_use_of_removed_arg {
        ($_type:ident, $message: expr) => {
            |a: &str| {
                Err::<$_type, utils::args::DeprecatedError>(
                    utils::args::DeprecatedError::RemovedArgument($message),
                )
            }
        };
    }

    /// Mark argument as deprecated with warning to be printed when it's used.
    #[macro_export]
    macro_rules! deprecated_arg {
        (bool, $message: expr) => {
            <_ as clap::builder::TypedValueParser>::map(
                clap::builder::BoolValueParser::new(),
                |x| {
                    if (x) {
                        $crate::print::Print::new(false).warnln($message);
                    }
                    x
                },
            )
        };
    }
}

pub mod rpc {
    use super::XDR_DEPTH_LIMIT;
    use crate::xdr;
    use soroban_rpc::{Client, Error};
    use stellar_xdr::{
        ContractDataDurability, ContractExecutableExternalRef, Hash, LedgerEntryData, LedgerKey,
        LedgerKeyContractData, Limits, ReadXdr, ScVal,
    };

    /// Resolve a CAP-85 externally managed executable to the Wasm hash it
    /// currently points at.
    ///
    /// The executable reference entry is a persistent `ContractData` entry
    /// owned by `external_ref.executable_owner`, keyed by
    /// `ScVal::ExecutableTag(tag)`, whose value is the 32-byte Wasm hash.
    pub async fn resolve_external_ref_wasm_hash(
        client: &Client,
        external_ref: &ContractExecutableExternalRef,
    ) -> Result<Hash, Error> {
        let key = LedgerKey::ContractData(LedgerKeyContractData {
            contract: external_ref.executable_owner.clone(),
            key: ScVal::ExecutableTag(external_ref.tag.clone()),
            durability: ContractDataDurability::Persistent,
        });
        let response = client.get_ledger_entries(&[key]).await?;
        let entries = response.entries.unwrap_or_default();
        let Some(entry) = entries.first() else {
            return Err(Error::NotFound(
                "Executable Reference Entry".to_string(),
                format!(
                    "owner {}, tag {}",
                    external_ref.executable_owner,
                    soroban_spec_tools::sanitize(&String::from_utf8_lossy(
                        external_ref.tag.as_slice()
                    )),
                ),
            ));
        };
        match LedgerEntryData::from_xdr_base64(&entry.xdr, Limits::depth(XDR_DEPTH_LIMIT))? {
            LedgerEntryData::ContractData(xdr::ContractDataEntry {
                val: ScVal::Bytes(bytes),
                ..
            }) => {
                let hash: [u8; 32] = bytes.as_slice().try_into().map_err(|_| {
                    Error::NotFound(
                        "Executable Reference Entry".to_string(),
                        "value is not a 32-byte Wasm hash".to_string(),
                    )
                })?;
                Ok(Hash(hash))
            }
            data => Err(Error::UnexpectedContractCodeDataType(data)),
        }
    }

    pub async fn get_remote_wasm_from_hash(client: &Client, hash: &Hash) -> Result<Vec<u8>, Error> {
        let code_key = LedgerKey::ContractCode(xdr::LedgerKeyContractCode { hash: hash.clone() });
        let contract_data = client.get_ledger_entries(&[code_key]).await?;
        let entries = contract_data.entries.unwrap_or_default();
        if entries.is_empty() {
            return Err(Error::NotFound(
                "Contract Code".to_string(),
                hex::encode(hash),
            ));
        }
        let contract_data_entry = &entries[0];
        let code = match LedgerEntryData::from_xdr_base64(
            &contract_data_entry.xdr,
            Limits::depth(XDR_DEPTH_LIMIT),
        )? {
            LedgerEntryData::ContractCode(xdr::ContractCodeEntry { code, .. }) => Vec::from(code),
            scval => return Err(Error::UnexpectedContractCodeDataType(scval)),
        };
        super::verify_wasm_hash(&code, hash)?;
        Ok(code)
    }
}

// Uses `Error::NotFound` because `soroban_rpc::Error` has no integrity/mismatch
// variant. The message makes the actual failure reason clear.
fn verify_wasm_hash(code: &[u8], expected_hash: &Hash) -> Result<(), soroban_rpc::Error> {
    let computed_hash = Hash(Sha256::digest(code).into());
    if computed_hash != *expected_hash {
        return Err(soroban_rpc::Error::NotFound(
            "WASM hash mismatch".to_string(),
            format!(
                "expected {}, got {}",
                hex::encode(expected_hash.0),
                hex::encode(computed_hash.0),
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_next_sequence_number() {
        assert_eq!(next_sequence_number(0).unwrap(), 1);
        assert_eq!(next_sequence_number(41).unwrap(), 42);
        assert_eq!(next_sequence_number(i64::MAX - 1).unwrap(), i64::MAX);
    }

    #[test]
    fn test_next_sequence_number_at_max_errors_instead_of_overflowing() {
        // Regression test for https://github.com/stellar/stellar-cli/issues/2417
        let err = next_sequence_number(i64::MAX).unwrap_err();
        assert_eq!(err.0, i64::MAX);
    }

    #[test]
    fn test_contract_id_from_str() {
        // strkey
        match contract_id_from_str("CA3D5KRYM6CB7OWQ6TWYRR3Z4T7GNZLKERYNZGGA5SOAOPIFY6YQGAXE") {
            Ok(contract_id) => assert_eq!(
                contract_id.0,
                [
                    0x36, 0x3e, 0xaa, 0x38, 0x67, 0x84, 0x1f, 0xba, 0xd0, 0xf4, 0xed, 0x88, 0xc7,
                    0x79, 0xe4, 0xfe, 0x66, 0xe5, 0x6a, 0x24, 0x70, 0xdc, 0x98, 0xc0, 0xec, 0x9c,
                    0x07, 0x3d, 0x05, 0xc7, 0xb1, 0x03,
                ]
            ),
            Err(err) => panic!("Failed to parse contract id: {err}"),
        }
    }

    #[test]
    fn test_verify_wasm_hash_matching() {
        use sha2::{Digest, Sha256};
        use stellar_xdr::Hash;

        let wasm_bytes = b"\0asm fake wasm content";
        let correct_hash = Hash(Sha256::digest(wasm_bytes).into());
        assert!(verify_wasm_hash(wasm_bytes, &correct_hash).is_ok());
    }

    #[test]
    fn test_verify_wasm_hash_mismatch() {
        use stellar_xdr::Hash;

        let wasm_bytes = b"\0asm fake wasm content";
        let wrong_hash = Hash([0xAB; 32]);
        let err = verify_wasm_hash(wasm_bytes, &wrong_hash).unwrap_err();
        let err_msg = err.to_string();
        assert!(
            err_msg.contains("WASM hash mismatch"),
            "expected 'WASM hash mismatch' in error: {err_msg}"
        );
        assert!(
            err_msg.contains("abababababababababababababababababababababababababababababababab"),
            "expected expected-hash in error: {err_msg}"
        );
        assert!(
            err_msg.contains("501dc4e05f47c4713c4a27e89a5b07ed769bb2cc858bcf46de9bed13ae65af29"),
            "expected computed-hash in error: {err_msg}"
        );
    }
}
