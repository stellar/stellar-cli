use soroban_spec_tools::event::DecodedEvent;
use soroban_spec_tools::{sanitize, terminal_json, Spec};
use tracing::debug;

use crate::utils::XDR_DEPTH_LIMIT;
use crate::{print::Print, xdr};
use xdr::{
    ContractEvent, ContractEventBody, ContractEventType, ContractEventV0, DiagnosticEvent, WriteXdr,
};

fn format_decoded_event(decoded: &DecodedEvent, status: &str) -> String {
    let params_str = decoded
        .params
        .iter()
        .map(|(k, v)| format!("{}: {}", sanitize(k), terminal_json::value_to_string(v)))
        .collect::<Vec<_>>()
        .join(", ");

    let prefix_str = if decoded.prefix_topics.is_empty() {
        String::new()
    } else {
        let prefix = decoded
            .prefix_topics
            .iter()
            .map(|t| sanitize(t))
            .collect::<Vec<_>>()
            .join(", ");
        format!(" ({prefix})")
    };

    format!(
        "{} - {status} - Event: {}{prefix_str}, {params_str}",
        decoded.contract_id,
        sanitize(&decoded.event_name),
    )
    .trim_end_matches([',', ' '])
    .to_string()
}

pub fn all(events: &[DiagnosticEvent]) {
    for (index, event) in events.iter().enumerate() {
        let json = soroban_spec_tools::terminal_json::to_string(event).unwrap();
        let xdr = event
            .to_xdr_base64(xdr::Limits::depth(XDR_DEPTH_LIMIT))
            .unwrap();
        print_event(&xdr, &json, index);
    }
}

pub fn contract(events: &[DiagnosticEvent], print: &Print) {
    contract_with_spec(events, print, None);
}

/// Render a contract event, decoding it with `spec` only if the invoked contract emitted it.
///
/// The spec comes from the invoked contract, so it is only trusted to describe that
/// contract's own events. Events emitted by any other contract (e.g. a token transfer
/// made during the call) are always rendered raw; otherwise the invoked contract could
/// relabel or hide what other contracts did.
fn format_contract_event(
    contract_id: &xdr::ContractId,
    status: &str,
    topics: &[xdr::ScVal],
    data: &xdr::ScVal,
    spec: Option<(&stellar_strkey::Contract, &Spec)>,
) -> String {
    if let Some((invoked, spec)) = spec {
        if contract_id.0 .0 == invoked.0 {
            let contract_id_str = contract_id.to_string();
            match spec.decode_event(&contract_id_str, topics, data) {
                Ok(decoded) => return format_decoded_event(&decoded, status),
                Err(e) => {
                    debug!("Event from {contract_id} not decoded: {e}.");
                }
            }
        }
    }

    // Raw format
    let topics_json = soroban_spec_tools::terminal_json::to_string(&topics).unwrap();
    let data_json = soroban_spec_tools::terminal_json::to_string(&data).unwrap();
    format!("{contract_id} - {status} - Event: {topics_json} = {data_json}")
}

/// Display contract events, using the self-describing format for the invoked contract's own events
///
/// When `spec` (the invoked contract's id and spec) is provided, events emitted by that
/// contract are decoded into human-readable output with named parameters. Everything
/// else is printed in raw format:
/// - No spec is provided
/// - The event was emitted by a different contract
/// - Event doesn't match any spec
/// - Decode fails
pub fn contract_with_spec(
    events: &[DiagnosticEvent],
    print: &Print,
    spec: Option<(&stellar_strkey::Contract, &Spec)>,
) {
    for event in events.iter().cloned() {
        match event {
            DiagnosticEvent {
                event:
                    ContractEvent {
                        contract_id: Some(contract_id),
                        body: ContractEventBody::V0(ContractEventV0 { topics, data, .. }),
                        type_: ContractEventType::Contract,
                        ..
                    },
                in_successful_contract_call,
                ..
            } => {
                let status = if in_successful_contract_call {
                    "Success"
                } else {
                    "Failure"
                };

                print.eventln(format_contract_event(
                    &contract_id,
                    status,
                    &topics,
                    &data,
                    spec,
                ));
            }

            DiagnosticEvent {
                event:
                    ContractEvent {
                        contract_id: Some(contract_id),
                        body: ContractEventBody::V0(ContractEventV0 { topics, data, .. }),
                        type_: ContractEventType::Diagnostic,
                        ..
                    },
                in_successful_contract_call,
                ..
            } if topics.first() == Some(&xdr::ScVal::Symbol(str_to_sc_symbol("log"))) => {
                let status = if in_successful_contract_call {
                    "Success"
                } else {
                    "Failure"
                };

                let data = soroban_spec_tools::terminal_json::to_string(&data).unwrap();
                print.logln(format!("{contract_id} - {status} - Log: {data}"));
            }

            _ => {}
        }
    }
}

/// Render an `error` diagnostic event as a readable line.
///
/// `topics` carries the error type/code (an `ScError`) and `data` carries the
/// message payload. Both are serialized as JSON, which escapes any control
/// bytes present in the payload.
fn format_error_event(topics: &[xdr::ScVal], data: &xdr::ScVal) -> String {
    let topics_json = soroban_spec_tools::terminal_json::to_string(topics).unwrap();
    let data_json = soroban_spec_tools::terminal_json::to_string(data).unwrap();
    format!("Error event: {topics_json} = {data_json}")
}

/// Display diagnostic events for a failed transaction.
///
/// Reuses [`contract_with_spec`] to render contract events and `log` diagnostic
/// events, and additionally surfaces the `error` diagnostic event (the host or
/// contract error), which the success-path renderer intentionally drops. This is
/// the most actionable information when a submitted transaction fails.
pub fn failure(events: &[DiagnosticEvent], print: &Print) {
    contract_with_spec(events, print, None);

    for event in events.iter().cloned() {
        if let DiagnosticEvent {
            event:
                ContractEvent {
                    body: ContractEventBody::V0(ContractEventV0 { topics, data, .. }),
                    type_: ContractEventType::Diagnostic,
                    ..
                },
            ..
        } = event
        {
            if topics.first() == Some(&xdr::ScVal::Symbol(str_to_sc_symbol("error"))) {
                print.errorln(format_error_event(topics.as_slice(), &data));
            }
        }
    }
}

/// Describe each `error` diagnostic event on one line, such as
/// `Error(Storage, ExistingValue): contract already exists`.
pub fn error_messages(events: &[DiagnosticEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match &event.event {
            ContractEvent {
                body: ContractEventBody::V0(ContractEventV0 { topics, data, .. }),
                type_: ContractEventType::Diagnostic,
                ..
            } if topics.first() == Some(&xdr::ScVal::Symbol(str_to_sc_symbol("error"))) => {
                let errors = topics[1..]
                    .iter()
                    .map(describe_value)
                    .collect::<Vec<_>>()
                    .join(", ");
                Some(format!("{errors}: {}", describe_value(data)))
            }
            _ => None,
        })
        .collect()
}

fn describe_value(value: &xdr::ScVal) -> String {
    match value {
        xdr::ScVal::Error(xdr::ScError::Contract(code)) => format!("Error(Contract, #{code})"),
        xdr::ScVal::Error(
            error @ (xdr::ScError::WasmVm(code)
            | xdr::ScError::Context(code)
            | xdr::ScError::Storage(code)
            | xdr::ScError::Object(code)
            | xdr::ScError::Crypto(code)
            | xdr::ScError::Events(code)
            | xdr::ScError::Budget(code)
            | xdr::ScError::Value(code)
            | xdr::ScError::Auth(code)),
        ) => format!("Error({}, {})", error.name(), code.name()),
        xdr::ScVal::String(s) => sanitize(&s.0.to_utf8_string_lossy()),
        xdr::ScVal::Symbol(s) => sanitize(&s.0.to_utf8_string_lossy()),
        xdr::ScVal::Address(address) => address.to_string(),
        xdr::ScVal::Bytes(bytes) => hex::encode(bytes),
        xdr::ScVal::Vec(Some(items)) => format!(
            "[{}]",
            items
                .iter()
                .map(describe_value)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        other => soroban_spec_tools::terminal_json::to_string(other).unwrap_or_default(),
    }
}

fn str_to_sc_symbol(s: &str) -> xdr::ScSymbol {
    let inner: xdr::StringM<32> = s.try_into().unwrap();
    xdr::ScSymbol(inner)
}

fn print_event(xdr: &str, json: &str, index: usize) {
    debug!("{index}: {xdr} {json}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use indexmap::IndexMap;
    use serde_json::json;
    use soroban_spec_tools::test_utils::assert_no_control_chars;

    #[test]
    fn format_error_event_renders_code_and_message_without_control_bytes() {
        let topics = vec![
            xdr::ScVal::Symbol(str_to_sc_symbol("error")),
            xdr::ScVal::Error(xdr::ScError::Contract(7)),
        ];
        // A message payload carrying an ANSI control sequence to ensure it is escaped.
        let data = xdr::ScVal::String(xdr::ScString("boom\x1b[31m".try_into().unwrap()));

        let rendered = format_error_event(&topics, &data);

        assert!(rendered.contains("boom"), "message payload should be shown");
        assert!(
            rendered.contains('7') || rendered.to_lowercase().contains("contract"),
            "error code should be shown: {rendered}"
        );
        assert_no_control_chars(&rendered);
    }

    fn symbol(s: &str) -> xdr::ScSymbol {
        str_to_sc_symbol(s)
    }

    fn address(bytes: [u8; 32]) -> xdr::ScVal {
        xdr::ScVal::Address(xdr::ScAddress::Contract(xdr::ContractId(xdr::Hash(bytes))))
    }

    /// A spec declaring `Refund` with a `transfer` prefix topic and two topic params.
    fn refund_spec() -> Spec {
        use xdr::{
            ScSpecEntry, ScSpecEventDataFormat, ScSpecEventParamLocationV0, ScSpecEventParamV0,
            ScSpecEventV0, ScSpecTypeDef,
        };
        let param = |name: &str| ScSpecEventParamV0 {
            doc: xdr::StringM::default(),
            name: name.try_into().unwrap(),
            type_: ScSpecTypeDef::Address,
            location: ScSpecEventParamLocationV0::TopicList,
        };
        Spec::new(&[ScSpecEntry::EventV0(ScSpecEventV0 {
            doc: xdr::StringM::default(),
            lib: xdr::StringM::default(),
            name: "Refund".try_into().unwrap(),
            prefix_topics: vec![symbol("transfer")].try_into().unwrap(),
            params: vec![param("to"), param("from")].try_into().unwrap(),
            data_format: ScSpecEventDataFormat::SingleValue,
        })])
    }

    fn transfer_topics() -> Vec<xdr::ScVal> {
        vec![
            xdr::ScVal::Symbol(symbol("transfer")),
            address([1; 32]),
            address([2; 32]),
        ]
    }

    #[test]
    fn events_from_the_invoked_contract_are_decoded_with_its_spec() {
        let invoked = stellar_strkey::Contract([2; 32]);
        let spec = refund_spec();
        let line = format_contract_event(
            &xdr::ContractId(xdr::Hash(invoked.0)),
            "Success",
            &transfer_topics(),
            &xdr::ScVal::Void,
            Some((&invoked, &spec)),
        );
        assert!(line.contains("Refund (transfer)"), "{line}");
    }

    #[test]
    fn events_from_other_contracts_are_not_decoded_with_the_invoked_spec() {
        let invoked = stellar_strkey::Contract([2; 32]);
        let other = xdr::ContractId(xdr::Hash([3; 32]));
        let spec = refund_spec();
        let data = xdr::ScVal::I128(xdr::Int128Parts {
            hi: 0,
            lo: 5_000_000_000,
        });
        let line = format_contract_event(
            &other,
            "Success",
            &transfer_topics(),
            &data,
            Some((&invoked, &spec)),
        );
        assert!(!line.contains("Refund"), "{line}");
        assert!(line.contains("5000000000"), "amount must be shown: {line}");
    }

    #[test]
    fn events_are_raw_when_no_spec_is_provided() {
        let other = xdr::ContractId(xdr::Hash([3; 32]));
        let line = format_contract_event(
            &other,
            "Success",
            &transfer_topics(),
            &xdr::ScVal::Void,
            None,
        );
        assert!(line.contains("\"symbol\":\"transfer\""), "{line}");
    }

    #[test]
    fn format_decoded_event_strips_attacker_control_bytes() {
        let mut params = IndexMap::new();
        params.insert("amount\x1b[31m".to_string(), json!(1000));
        params.insert("memo".to_string(), json!("\u{9b}1A\u{9d}52;c;QQ==\u{9c}"));
        let decoded = DecodedEvent {
            contract_id: "CACA".to_string(),
            event_name: "\x1b[2J\x1b[Htransfer".to_string(),
            prefix_topics: vec!["\x1b[31mEVIL".into(), "topic2".into()],
            params,
        };

        assert_no_control_chars(&format_decoded_event(&decoded, "Success"));
    }
}
