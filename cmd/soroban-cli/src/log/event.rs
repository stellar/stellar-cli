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

/// Display contract events with self-describing format if spec is available
///
/// When a spec is provided, attempts to decode events using the spec to produce
/// human-readable output with named parameters. Falls back to raw format when:
/// - No spec is provided
/// - Event doesn't match any spec
/// - Decode fails
pub fn contract_with_spec(events: &[DiagnosticEvent], print: &Print, spec: Option<&Spec>) {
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

                // Try to decode with spec if available
                if let Some(spec) = spec {
                    let contract_id_str = contract_id.to_string();
                    match spec.decode_event(&contract_id_str, &topics, &data) {
                        Ok(decoded) => {
                            print.eventln(format_decoded_event(&decoded, status));
                            continue;
                        }
                        Err(e) => {
                            // Event doesn't match the provided spec (likely from a different contract)
                            debug!(
                                "Event from {contract_id} not decoded: {e}. \
                                This may be a cross-contract event (e.g., token transfer) \
                                for which we don't have the spec."
                            );
                        }
                    }
                }

                // Fallback to raw format
                let topics_json = soroban_spec_tools::terminal_json::to_string(&topics).unwrap();
                let data_json = soroban_spec_tools::terminal_json::to_string(&data).unwrap();
                print.eventln(format!(
                    "{contract_id} - {status} - Event: {topics_json} = {data_json}"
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
