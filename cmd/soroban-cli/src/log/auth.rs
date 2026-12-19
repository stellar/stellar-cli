use std::fmt::Write;

use soroban_spec_tools::sanitize;

use crate::xdr::{
    ContractExecutable, ContractIdPreimage, ContractIdPreimageFromAddress, CreateContractArgs,
    CreateContractArgsV2, Hash, InvokeContractArgs, ScAddress, ScVal, SorobanAuthorizationEntry,
    SorobanAuthorizedFunction, SorobanAuthorizedInvocation, SorobanCredentials, Uint256, VecM,
};

/// Format a single auth entry for display.
pub fn format_auth_entry(entry: &SorobanAuthorizationEntry) -> String {
    let mut result = String::from("  Auth Entry:\n");

    match &entry.credentials {
        SorobanCredentials::Address(creds) | SorobanCredentials::AddressV2(creds) => {
            let _ = writeln!(result, "    Signer: {}", format_address(&creds.address));
        }
        SorobanCredentials::AddressWithDelegates(creds) => {
            let _ = writeln!(
                result,
                "    Signer: {}",
                format_address(&creds.address_credentials.address)
            );
        }
        SorobanCredentials::SourceAccount => {
            result.push_str("    Signer: <source account>\n");
        }
    }

    format_invocation(&entry.root_invocation, 2, "Invocation:", &mut result);

    result
}

/// Recursively format a `SorobanAuthorizedInvocation` tree. `label` is the
/// header line printed for this node — `"Invocation:"` for the root and
/// `"Sub-invocation #N:"` for each child.
fn format_invocation(
    invocation: &SorobanAuthorizedInvocation,
    indent: usize,
    label: &str,
    result: &mut String,
) {
    let prefix = "  ".repeat(indent);
    let _ = writeln!(result, "{prefix}{label}");

    match &invocation.function {
        SorobanAuthorizedFunction::ContractFn(InvokeContractArgs {
            contract_address,
            function_name,
            args,
        }) => {
            let fn_name = std::str::from_utf8(function_name.as_ref()).unwrap_or("<invalid>");
            let _ = writeln!(
                result,
                "{prefix}  Contract: {}",
                format_address(contract_address)
            );
            let _ = writeln!(result, "{prefix}  Fn: {}", sanitize(fn_name));
            if !args.is_empty() {
                let _ = writeln!(result, "{prefix}  Args:");
                for arg in args {
                    let _ = writeln!(result, "{prefix}    {}", render_arg(arg));
                }
            }
        }
        SorobanAuthorizedFunction::CreateContractHostFn(CreateContractArgs {
            contract_id_preimage,
            executable,
        }) => {
            let _ = writeln!(result, "{prefix}  CreateContract");
            format_create_contract(contract_id_preimage, executable, None, &prefix, result);
        }
        SorobanAuthorizedFunction::CreateContractV2HostFn(CreateContractArgsV2 {
            contract_id_preimage,
            executable,
            constructor_args,
        }) => {
            let _ = writeln!(result, "{prefix}  CreateContractV2");
            format_create_contract(
                contract_id_preimage,
                executable,
                Some(constructor_args),
                &prefix,
                result,
            );
        }
    }

    for (i, sub) in invocation.sub_invocations.iter().enumerate() {
        let sub_label = format!("Sub-invocation #{i}:");
        format_invocation(sub, indent + 1, &sub_label, result);
    }
}

/// Format the body of a `CreateContract` / `CreateContractV2` auth entry: the
/// id preimage (source + salt, or asset), the executable (wasm hash or
/// stellar asset), and — for V2 — any constructor args. Indented two levels
/// below `prefix` so it sits under the `CreateContract` header line.
fn format_create_contract(
    preimage: &ContractIdPreimage,
    executable: &ContractExecutable,
    constructor_args: Option<&VecM<ScVal>>,
    prefix: &str,
    result: &mut String,
) {
    match preimage {
        ContractIdPreimage::Address(ContractIdPreimageFromAddress {
            address,
            salt: Uint256(salt_bytes),
        }) => {
            let _ = writeln!(result, "{prefix}    From: {}", format_address(address));
            let _ = writeln!(result, "{prefix}    Salt: {}", hex::encode(salt_bytes));
        }
        ContractIdPreimage::Asset(asset) => {
            let _ = writeln!(result, "{prefix}    Asset: {asset:?}");
        }
    }
    match executable {
        ContractExecutable::Wasm(Hash(bytes)) => {
            let _ = writeln!(result, "{prefix}    Wasm: {}", hex::encode(bytes));
        }
        ContractExecutable::StellarAsset => {
            let _ = writeln!(result, "{prefix}    Executable: StellarAsset");
        }
        ContractExecutable::ExternalRef(external_ref) => {
            let _ = writeln!(
                result,
                "{prefix}    Executable: ExternalRef (owner: {}, tag: {})",
                format_address(&external_ref.executable_owner),
                sanitize(&String::from_utf8_lossy(external_ref.tag.as_slice())),
            );
        }
    }
    if let Some(args) = constructor_args {
        if !args.is_empty() {
            let _ = writeln!(result, "{prefix}    Constructor Args:");
            for arg in args {
                let _ = writeln!(result, "{prefix}      {}", render_arg(arg));
            }
        }
    }
}

/// Render a single auth-entry argument for display in the approval prompt.
///
/// Uses the typed XDR JSON form (e.g. `{"map":[{"key":{"u32":1},...}]}`) rather
/// than `soroban_spec_tools::to_string`: the latter keys JSON objects by the
/// stringified map key, so two keys of different ScVal types that print the same
/// (`U32(1)` and `Symbol("1")`, or `I128(5)` and `String("5")`) collapse onto one
/// JSON key and the later entry silently overwrites the earlier one. A contract
/// could use that to hide a high-value map entry behind a decoy, showing the user
/// one map while they sign another. The typed form keeps every key's type, so no
/// entry can be hidden. `terminal_json` also escapes C0/C1 control bytes, so the
/// output is already safe to print without `sanitize`.
fn render_arg(arg: &ScVal) -> String {
    soroban_spec_tools::terminal_json::to_string(arg).unwrap_or(String::from("<unable to render>"))
}

/// Format an ScAddress as a strkey string for display.
fn format_address(address: &ScAddress) -> String {
    address.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xdr::{Int128Parts, ScMapEntry, ScSymbol};
    use soroban_spec_tools::test_utils::assert_no_control_chars;

    fn sc_symbol(s: &str) -> ScSymbol {
        ScSymbol(s.as_bytes().to_vec().try_into().unwrap())
    }

    // Auth entries come from the RPC's simulateTransaction response and are
    // rendered in the signing prompt, so a hostile RPC must not be able to
    // smuggle terminal-escape sequences through the function name or a
    // top-level `ScVal::Symbol` argument.
    #[test]
    fn format_auth_entry_strips_attacker_control_bytes() {
        let entry = SorobanAuthorizationEntry {
            credentials: SorobanCredentials::SourceAccount,
            root_invocation: SorobanAuthorizedInvocation {
                function: SorobanAuthorizedFunction::ContractFn(InvokeContractArgs {
                    contract_address: ScAddress::Contract(stellar_xdr::ContractId(Hash([0; 32]))),
                    function_name: sc_symbol("\x1b[2Jhello"),
                    args: vec![ScVal::Symbol(sc_symbol("\x1b[31mworld"))]
                        .try_into()
                        .unwrap(),
                }),
                sub_invocations: VecM::default(),
            },
        };

        assert_no_control_chars(&format_auth_entry(&entry));
    }

    // `CreateContractV2` constructor args are rendered through a different code
    // path (`format_create_contract`) than the `ContractFn` case above, so it
    // needs its own guard: a hostile RPC must not smuggle terminal-escape
    // sequences through a constructor argument either.
    #[test]
    fn format_auth_entry_strips_control_bytes_from_constructor_args() {
        let entry = SorobanAuthorizationEntry {
            credentials: SorobanCredentials::SourceAccount,
            root_invocation: SorobanAuthorizedInvocation {
                function: SorobanAuthorizedFunction::CreateContractV2HostFn(CreateContractArgsV2 {
                    contract_id_preimage: ContractIdPreimage::Address(
                        ContractIdPreimageFromAddress {
                            address: ScAddress::Contract(stellar_xdr::ContractId(Hash([0; 32]))),
                            salt: Uint256([0; 32]),
                        },
                    ),
                    executable: ContractExecutable::Wasm(Hash([0; 32])),
                    constructor_args: vec![ScVal::Symbol(sc_symbol("\x1b[31mworld"))]
                        .try_into()
                        .unwrap(),
                }),
                sub_invocations: VecM::default(),
            },
        };

        assert_no_control_chars(&format_auth_entry(&entry));
    }

    // Map keys of different ScVal types can print identically (`U32(1)` and
    // `Symbol("1")` both render as `1`). The approval prompt must not collapse
    // them: a contract could otherwise hide a high-value entry behind a decoy
    // key of another type, so the hidden entry has to stay visible.
    #[test]
    fn format_auth_entry_renders_colliding_map_keys_without_loss() {
        let map = ScVal::Map(Some(
            vec![
                ScMapEntry {
                    key: ScVal::U32(1),
                    val: ScVal::I128(Int128Parts {
                        hi: 0,
                        lo: 9_999_990_000_000,
                    }),
                },
                ScMapEntry {
                    key: ScVal::Symbol(sc_symbol("1")),
                    val: ScVal::I128(Int128Parts { hi: 0, lo: 1 }),
                },
            ]
            .try_into()
            .unwrap(),
        ));
        let entry = SorobanAuthorizationEntry {
            credentials: SorobanCredentials::SourceAccount,
            root_invocation: SorobanAuthorizedInvocation {
                function: SorobanAuthorizedFunction::ContractFn(InvokeContractArgs {
                    contract_address: ScAddress::Contract(stellar_xdr::ContractId(Hash([0; 32]))),
                    function_name: sc_symbol("withdraw_many"),
                    args: vec![map].try_into().unwrap(),
                }),
                sub_invocations: VecM::default(),
            },
        };

        let out = format_auth_entry(&entry);
        // The hidden high-value entry must be shown, not overwritten by the decoy.
        assert!(out.contains("9999990000000"), "rendered as: {out}");
        // The typed key must be preserved, not collapsed to a bare `"1"`.
        assert!(out.contains("u32"), "rendered as: {out}");
    }

    #[test]
    fn format_address_renders_muxed_contract_as_strkey() {
        let contract = [7u8; 32];
        let id = 42u64;
        let address = ScAddress::MuxedContract(stellar_xdr::MuxedContract {
            id,
            contract_id: stellar_xdr::ContractId(Hash(contract)),
        });

        let expected = format!(
            "{}",
            stellar_strkey::MuxedContract {
                contract_id: contract,
                id,
            }
        );
        assert_eq!(format_address(&address), expected);
    }
}
