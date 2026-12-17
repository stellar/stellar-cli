//! `stellar checkout <url>` — the x402 payment client.
//!
//! Fetches an x402-protected resource: on a `402 Payment Required` challenge it
//! builds and authorization-signs a SEP-41 token transfer through the
//! `contract invoke` pipeline (so the payment is previewable via simulation),
//! replays the signed proof to fetch the paid resource, and returns both the
//! settlement receipt and the service response. The client signs only the
//! authorization entry; the facilitator re-sources the transaction, signs the
//! envelope, pays the fees, and submits.

pub mod cap;
pub mod challenge;
pub mod http;
pub mod payment;

use std::io::IsTerminal;

use clap::Parser;
use serde_json::Value;

use crate::{
    commands::{global, token::args::OutputFormat},
    config::{self, locator, network, sign_with, UnresolvedMuxedAccount},
    output::Output,
};

use cap::MaxAmount;
use challenge::{Challenge, Settlement};

/// HTTP status returned by an x402 server to demand payment.
const PAYMENT_REQUIRED_STATUS: u16 = 402;

#[derive(Debug, Parser, Clone)]
#[group(skip)]
pub struct Cmd {
    /// The x402-protected resource to fetch and pay for.
    pub url: String,

    /// Account that pays for the resource. Signs and authorizes the on-chain
    /// payment, so it must be an identity or key you control.
    #[arg(
        long = "source-account",
        visible_alias = "source",
        env = "STELLAR_ACCOUNT",
        hide_env_values = true
    )]
    pub source_account: UnresolvedMuxedAccount,

    /// Maximum amount to pay, in the asset's base units (stroops for a Stellar
    /// Asset Contract), the same units `stellar token` takes. Aborts before
    /// signing if the challenge asks for more. Set to `none` to disable the cap.
    /// Without this or `--max-decimal-amount`, the cap is 1 whole unit of the
    /// requested asset, whatever it's worth.
    #[arg(long, env = "STELLAR_CHECKOUT_MAX_AMOUNT", value_parser = parse_max_amount)]
    pub max_amount: Option<MaxAmount>,

    /// Maximum amount to pay, in the asset's decimal units (e.g. `1` = 1.0 USDC,
    /// which is `10000000` base units at 7 decimals). Aborts before signing if
    /// the challenge asks for more.
    #[arg(long, value_parser = cap::parse_decimal_amount)]
    pub max_decimal_amount: Option<String>,

    /// Build and authorization-sign the payment and print the proof, without
    /// fetching the paid resource.
    #[arg(long)]
    pub build_only: bool,

    /// Format of the output.
    #[arg(long, default_value = "text")]
    pub output: OutputFormat,

    #[command(flatten)]
    pub network: network::Args,

    #[command(flatten)]
    pub locator: locator::Args,

    #[command(flatten)]
    pub sign_with: sign_with::Args,
}

fn parse_max_amount(value: &str) -> Result<MaxAmount, cap::Error> {
    value.parse()
}

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error(transparent)]
    Config(#[from] config::Error),

    #[error(transparent)]
    Network(#[from] network::Error),

    #[error(transparent)]
    Http(#[from] http::Error),

    #[error(transparent)]
    Challenge(#[from] challenge::Error),

    #[error(transparent)]
    Cap(#[from] cap::Error),

    #[error(transparent)]
    Payment(#[from] payment::Error),

    #[error(transparent)]
    Serde(#[from] serde_json::Error),

    #[error("failed to write the resource to stdout: {0}")]
    Io(#[from] std::io::Error),

    #[error("the server returned status {status} for `{url}`:\n{body}")]
    UnexpectedStatus {
        status: u16,
        url: String,
        body: String,
    },

    #[error(
        "the server didn't confirm the payment (status {status}): {reason}; \
         the payment may have settled, so check {check} before retrying"
    )]
    PaymentUnconfirmed {
        status: u16,
        reason: String,
        /// The transaction the facilitator reported, else the payer's account,
        /// as an explorer link when the network has one.
        check: String,
    },

    #[error(
        "`--max-decimal-amount` can't be used with `--max-amount` or `STELLAR_CHECKOUT_MAX_AMOUNT`"
    )]
    ConflictingMaxAmounts,

    #[error("{source}; the payment may have settled, so check {account} before retrying")]
    PaymentOutcomeUnknown {
        source: http::Error,
        /// The payer's explorer page when the network has one, else its address.
        account: String,
    },
}

impl Error {
    /// Machine-readable discriminator for the JSON error envelope's `type` field.
    #[must_use]
    pub fn error_type(&self) -> &'static str {
        match self {
            Error::Config(_) => "config",
            Error::Network(_) => "network",
            Error::Http(e) => e.error_type(),
            Error::Challenge(e) => e.error_type(),
            Error::Cap(e) => e.error_type(),
            Error::Payment(e) => e.error_type(),
            Error::Serde(_) => "internal",
            Error::Io(_) => "io",
            Error::UnexpectedStatus { .. } => "unexpected_status",
            Error::PaymentOutcomeUnknown { .. } | Error::PaymentUnconfirmed { .. } => {
                "payment_outcome_unknown"
            }
            Error::ConflictingMaxAmounts => "conflicting_max_amounts",
        }
    }
}

/// The machine-readable receipt of a checkout.
#[derive(Debug, serde::Serialize)]
struct Receipt {
    /// Hash of the settled transaction, as reported by the facilitator. `None`
    /// when the facilitator didn't report one.
    tx_hash: Option<String>,
    /// Block-explorer link for `tx_hash`, when the network is a known public one.
    #[serde(skip_serializing_if = "Option::is_none")]
    explorer_url: Option<String>,
    /// The CAIP-2 network the payment settled on (e.g. `stellar:testnet`).
    network: String,
    /// The paid resource that was fetched after settlement.
    resource: ResourceResponse,
}

/// The service's response to the paid (replayed) request.
#[derive(Debug, serde::Serialize)]
struct ResourceResponse {
    status: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    content_type: Option<String>,
    /// The body, parsed as JSON when possible, otherwise the raw text.
    body: Value,
}

/// The proof emitted by `--build-only`: the encoded header plus the decoded
/// payload it carries.
#[derive(Debug, serde::Serialize)]
struct Proof {
    payment_signature: String,
    payload: Value,
}

impl Cmd {
    fn config(&self) -> config::Args {
        config::Args {
            network: self.network.clone(),
            source_account: self.source_account.clone(),
            locator: self.locator.clone(),
            sign_with: self.sign_with.clone(),
            fee: None,
            inclusion_fee: None,
        }
    }

    pub async fn run(&self, global_args: &global::Args) -> Result<(), Error> {
        let output = Output::new(self.output.into(), global_args.quiet);
        // Checked here rather than with clap's `conflicts_with`, whose error
        // names only `--max-amount` even when the cap came from the env var.
        if self.max_amount.is_some() && self.max_decimal_amount.is_some() {
            return Err(Error::ConflictingMaxAmounts);
        }
        // In JSON mode the underlying invoke pipeline's human-readable status
        // logging (stderr) would still fire; run it quietly so machine consumers
        // get clean output without needing `--quiet`.
        let quiet = global_args.quiet || output.is_json();
        let no_cache = global_args.no_cache;
        let config = self.config();
        let network = config.get_network()?;

        // 1. Initial request. A non-402 success means the resource is free.
        let initial = http::get(&self.url, None).await?;
        if initial.status != PAYMENT_REQUIRED_STATUS {
            return self.handle_unpaid(&output, initial);
        }

        output.readable(|print| print.infoln("Received 402 Payment Required; building payment…"));

        // 2. Parse the challenge and select the option for our network.
        let challenge = Challenge::parse(
            initial
                .header(challenge::PAYMENT_REQUIRED_HEADER)
                .as_deref(),
            &initial.body,
        )?;
        let (accepted, req) = challenge.select_stellar(&network.network_passphrase)?;
        let asset = payment::parse_asset(&req.asset)?;
        let pay_to = payment::parse_pay_to(&req.pay_to)?;
        let payer = payment::resolve_payer(&config)?;
        let amount = req.amount_raw()?;

        // 3. Enforce the spend cap before signing.
        match self.max_amount {
            Some(MaxAmount::Unlimited) => {}
            Some(MaxAmount::Limit(cap)) => cap::enforce(amount, cap)?,
            None => {
                let decimal_amount = self
                    .max_decimal_amount
                    .as_deref()
                    .unwrap_or(cap::DEFAULT_DECIMAL_AMOUNT);
                let decimals = payment::read_decimals(&config, asset, quiet, no_cache).await?;
                cap::enforce(amount, cap::decimal_to_raw(decimal_amount, decimals)?)?;
            }
        }

        // 4. Build + simulate + authorization-sign the transfer into a proof.
        let transaction = payment::build_transfer(
            &config,
            &payer,
            asset,
            &pay_to,
            amount,
            req.max_timeout_seconds,
            quiet,
            no_cache,
        )
        .await?;
        let payload = challenge.payment_payload(&accepted, &transaction);
        let payment_signature = challenge::encode_payment_signature(&payload)?;

        // 5. `--build-only`: emit the proof and stop before paying.
        if self.build_only {
            return emit_proof(&output, payment_signature, payload);
        }

        // 6. Replay the request with the proof to settle and fetch the resource,
        //    sending it to the URL that asked for payment, after any redirects.
        output.readable(|print| print.globeln("Submitting payment…"));
        let payer = payer.to_string();
        let paid = match http::get(&initial.url, Some(&payment_signature)).await {
            Ok(paid) => paid,
            Err(source) => {
                let account = account_ref(&network, &payer);
                return Err(Error::PaymentOutcomeUnknown { source, account });
            }
        };

        // 7. Decode the settlement and build the receipt.
        let settlement = paid_settlement(&output, &network, &payer, &paid)?;
        let tx_hash = settlement.and_then(|s| s.transaction);
        let explorer_url = tx_hash
            .as_deref()
            .and_then(|hash| crate::utils::explorer_url_for_transaction(&network, hash));

        let receipt = Receipt {
            tx_hash,
            explorer_url,
            network: req.network,
            resource: resource_response(&paid),
        };

        output.readable(|print| {
            if let Some(hash) = &receipt.tx_hash {
                print.checkln(format!("Payment settled: {hash}"));
            }
            if let Some(url) = &receipt.explorer_url {
                print.linkln(url);
            }
        });

        // Human-readable output writes the fetched resource body to stdout so it
        // stays pipeable; JSON mode writes the full receipt.
        if !output.is_json() {
            write_body(
                &mut std::io::stdout().lock(),
                &paid.body,
                std::io::stdout().is_terminal(),
            )?;
        }
        output.json_value(&receipt)?;

        Ok(())
    }

    /// Handle a response that didn't demand payment: a success is the free
    /// resource; anything else is an error.
    fn handle_unpaid(&self, output: &Output, response: http::Response) -> Result<(), Error> {
        if !(200..300).contains(&response.status) {
            return Err(Error::UnexpectedStatus {
                status: response.status,
                url: self.url.clone(),
                body: response.body_string(),
            });
        }
        output.readable(|print| print.infoln("No payment required."));
        if !output.is_json() {
            write_body(
                &mut std::io::stdout().lock(),
                &response.body,
                std::io::stdout().is_terminal(),
            )?;
        }
        output.json_value(&resource_response(&response))?;
        Ok(())
    }
}

/// Decode the reply to the paid request. Once the proof is sent, a failure
/// never means the payment didn't happen: the facilitator may have settled
/// before the server replied, or the server may submit the signed payment
/// later, while it's still valid. So every failure is reported as unconfirmed.
/// A malformed settlement on a success only warns: the payment may still have
/// gone through, so the paid resource is still returned.
fn paid_settlement(
    output: &Output,
    network: &network::Network,
    payer: &str,
    paid: &http::Response,
) -> Result<Option<Settlement>, Error> {
    let header = paid.header(challenge::PAYMENT_RESPONSE_HEADER);
    let succeeded = (200..300).contains(&paid.status);

    let settlement = match header.as_deref().map(Settlement::parse) {
        None => None,
        Some(Ok(settlement)) => Some(settlement),
        Some(Err(e)) => {
            if succeeded {
                output.print().warnln(format!(
                    "{e}; the payment may have settled, but there's no receipt"
                ));
            }
            None
        }
    };
    let failure = settlement.as_ref().and_then(Settlement::failure);
    if succeeded && failure.is_none() {
        return Ok(settlement);
    }

    let reason = failure
        .or_else(|| {
            settlement
                .as_ref()
                .and_then(|s| s.error_message.clone().or_else(|| s.error_reason.clone()))
        })
        .or_else(|| verification_failure(paid))
        .or_else(|| Some(paid.body_string()).filter(|body| !body.trim().is_empty()))
        .unwrap_or_else(|| "the server returned no details".to_string());
    let check = settlement.and_then(|s| s.transaction).map_or_else(
        || account_ref(network, payer),
        |hash| transaction_ref(network, &hash),
    );
    Err(Error::PaymentUnconfirmed {
        status: paid.status,
        reason,
        check,
    })
}

/// The verification failure a `402` reports in a fresh `PAYMENT-REQUIRED`
/// challenge.
fn verification_failure(paid: &http::Response) -> Option<String> {
    if paid.status != PAYMENT_REQUIRED_STATUS {
        return None;
    }
    paid.header(challenge::PAYMENT_REQUIRED_HEADER)
        .and_then(|header| Challenge::parse(Some(&header), b"").ok())
        .and_then(|challenge| challenge.error)
}

/// An account's explorer page when the network has one, else its address.
fn account_ref(network: &network::Network, account: &str) -> String {
    crate::utils::explorer_url_for_account(network, account).unwrap_or_else(|| account.to_string())
}

/// A transaction's explorer page when the network has one, else its hash.
fn transaction_ref(network: &network::Network, hash: &str) -> String {
    crate::utils::explorer_url_for_transaction(network, hash).unwrap_or_else(|| hash.to_string())
}

/// Emit the `--build-only` proof: the header value on stdout (text mode) or the
/// full proof object (JSON mode).
fn emit_proof(output: &Output, payment_signature: String, payload: Value) -> Result<(), Error> {
    output.readable(|print| {
        print.infoln("Built payment proof (not submitted):");
    });
    if !output.is_json() {
        println!("{payment_signature}");
    }
    output.json_value(&Proof {
        payment_signature,
        payload,
    })?;
    Ok(())
}

/// Write a fetched resource body to `out`: escaped on a terminal, so the server
/// can't send it control sequences, else byte-for-byte, so binary resources
/// survive redirection to a file.
fn write_body(
    out: &mut impl std::io::Write,
    body: &[u8],
    is_terminal: bool,
) -> std::io::Result<()> {
    if is_terminal {
        let text = String::from_utf8_lossy(body).replace("\r\n", "\n");
        let escaped = crate::utils::escape_control_characters_keep_whitespace(&text);
        out.write_all(escaped.as_bytes())?;
    } else {
        out.write_all(body)?;
    }
    out.flush()
}

/// Decode an HTTP response body into the receipt's resource field, preferring a
/// parsed JSON value and falling back to the raw text.
fn resource_response(response: &http::Response) -> ResourceResponse {
    let body = serde_json::from_slice::<Value>(&response.body)
        .unwrap_or_else(|_| Value::String(response.body_string()));
    ResourceResponse {
        status: response.status,
        content_type: response.content_type(),
        body,
    }
}

#[cfg(test)]
#[allow(clippy::disallowed_methods)] // not printed to a terminal
mod tests {
    use super::*;
    use serde_json::json;

    const TESTNET_PASSPHRASE: &str = "Test SDF Network ; September 2015";
    const PUBNET_PASSPHRASE: &str = "Public Global Stellar Network ; September 2015";

    fn cmd(url: String, network_passphrase: &str, max_amount: MaxAmount) -> Cmd {
        Cmd {
            url,
            source_account: UnresolvedMuxedAccount::default(),
            max_amount: Some(max_amount),
            max_decimal_amount: None,
            build_only: false,
            output: OutputFormat::Text,
            network: network::Args {
                // A reachable RPC URL isn't needed: these tests exercise the
                // HTTP challenge loop only, which errors before the on-chain leg.
                rpc_url: Some("http://127.0.0.1:1".to_string()),
                rpc_headers: Vec::new(),
                network_passphrase: Some(network_passphrase.to_string()),
                network: None,
            },
            locator: locator::Args::default(),
            sign_with: sign_with::Args::default(),
        }
    }

    fn global() -> global::Args {
        global::Args {
            locator: locator::Args::default(),
            filter_logs: Vec::new(),
            quiet: true,
            verbose: false,
            very_verbose: false,
            no_cache: true,
        }
    }

    fn testnet_challenge() -> Value {
        json!({
            "x402Version": 2,
            "accepts": [{
                "scheme": "exact",
                "network": "stellar:testnet",
                "asset": "CBIELTK6YBZJU5UP2WWQEUCYKLPU6AUNZ2BQ4WWFEIE3USCIHMXQDAMA",
                "payTo": "GAREAZZQWHOCBJS236KIE3AWYBVFLSBK7E5UW3ICI3TCRWQKT5LNLCEZ",
                "amount": "10000000",
                "maxTimeoutSeconds": 60,
                "extra": { "areFeesSponsored": true }
            }]
        })
    }

    fn testnet() -> network::Network {
        network::Network {
            rpc_url: "http://127.0.0.1:1".to_string(),
            rpc_headers: Vec::new(),
            network_passphrase: TESTNET_PASSPHRASE.to_string(),
        }
    }

    fn encoded(settlement: &Value) -> String {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(settlement.to_string())
    }

    const PAYER: &str = "GAREAZZQWHOCBJS236KIE3AWYBVFLSBK7E5UW3ICI3TCRWQKT5LNLCEZ";
    const CHECK_PAYER: &str = "; the payment may have settled, so check \
         https://stellar.expert/explorer/testnet/account/\
         GAREAZZQWHOCBJS236KIE3AWYBVFLSBK7E5UW3ICI3TCRWQKT5LNLCEZ before retrying";

    fn paid(status: u16, headers: &[(&str, String)], body: &str) -> http::Response {
        http::Response::new(status, headers, body.as_bytes())
    }

    fn settle(
        status: u16,
        headers: &[(&str, String)],
        body: &str,
    ) -> Result<Option<Settlement>, Error> {
        let output = Output::new(OutputFormat::Text.into(), true);
        paid_settlement(&output, &testnet(), PAYER, &paid(status, headers, body))
    }

    #[test]
    fn malformed_settlement_still_returns_the_resource() {
        let headers = [(
            challenge::PAYMENT_RESPONSE_HEADER,
            "not base64 json".to_string(),
        )];

        assert!(settle(200, &headers, "paid").unwrap().is_none());
    }

    #[test]
    fn settlement_is_decoded() {
        let headers = [(
            challenge::PAYMENT_RESPONSE_HEADER,
            encoded(&json!({"success": true, "transaction": "abc"})),
        )];

        let settlement = settle(200, &headers, "paid").unwrap();

        assert_eq!(
            settlement.and_then(|s| s.transaction).as_deref(),
            Some("abc")
        );
    }

    #[test]
    fn new_challenge_after_payment_may_have_settled() {
        let mut challenge = testnet_challenge();
        challenge["error"] = json!("invalid_exact_stellar_payload_malformed");
        let headers = [(challenge::PAYMENT_REQUIRED_HEADER, encoded(&challenge))];

        let err = settle(402, &headers, "{}").unwrap_err();

        assert_eq!(err.error_type(), "payment_outcome_unknown");
        assert_eq!(
            err.to_string(),
            format!(
                "the server didn't confirm the payment (status 402): \
                 invalid_exact_stellar_payload_malformed{CHECK_PAYER}"
            )
        );
    }

    #[test]
    fn failed_settlement_on_a_402_may_have_settled() {
        let headers = [(
            challenge::PAYMENT_RESPONSE_HEADER,
            encoded(&json!({
                "success": false,
                "errorReason": "Facilitator settle failed (502)",
                "transaction": ""
            })),
        )];

        let err = settle(402, &headers, "{}").unwrap_err();

        assert_eq!(err.error_type(), "payment_outcome_unknown");
        assert_eq!(
            err.to_string(),
            format!(
                "the server didn't confirm the payment (status 402): \
                 Facilitator settle failed (502){CHECK_PAYER}"
            )
        );
    }

    #[test]
    fn failed_settlement_on_a_success_may_have_settled() {
        let headers = [(
            challenge::PAYMENT_RESPONSE_HEADER,
            encoded(&json!({"success": false, "errorReason": "insufficient_funds"})),
        )];

        let err = settle(200, &headers, "paid").unwrap_err();

        assert_eq!(err.error_type(), "payment_outcome_unknown");
        assert_eq!(
            err.to_string(),
            format!("the server didn't confirm the payment (status 200): insufficient_funds{CHECK_PAYER}")
        );
    }

    #[test]
    fn failed_settlement_names_its_transaction() {
        let headers = [(
            challenge::PAYMENT_RESPONSE_HEADER,
            encoded(&json!({
                "success": false,
                "errorReason": "settlement_pending",
                "transaction": "abc"
            })),
        )];

        let err = settle(200, &headers, "paid").unwrap_err();

        assert_eq!(
            err.to_string(),
            "the server didn't confirm the payment (status 200): settlement_pending; \
             the payment may have settled, so check \
             https://stellar.expert/explorer/testnet/tx/abc before retrying"
        );
    }

    #[test]
    fn server_error_reports_the_settlement_reason_without_a_success_flag() {
        let headers = [(
            challenge::PAYMENT_RESPONSE_HEADER,
            encoded(&json!({"errorReason": "transaction_failed"})),
        )];

        let err = settle(500, &headers, "{}").unwrap_err();

        assert_eq!(
            err.to_string(),
            format!(
                "the server didn't confirm the payment (status 500): \
                 transaction_failed{CHECK_PAYER}"
            )
        );
    }

    #[test]
    fn empty_server_error_says_there_are_no_details() {
        let err = settle(502, &[], " \n").unwrap_err();

        assert_eq!(
            err.to_string(),
            format!(
                "the server didn't confirm the payment (status 502): \
                 the server returned no details{CHECK_PAYER}"
            )
        );
    }

    #[test]
    fn server_error_may_have_settled() {
        let err = settle(
            502,
            &[],
            r#"{"error":"Facilitator settle request timed out"}"#,
        )
        .unwrap_err();

        assert_eq!(err.error_type(), "payment_outcome_unknown");
        assert_eq!(
            err.to_string(),
            format!(
                "the server didn't confirm the payment (status 502): \
                 {{\"error\":\"Facilitator settle request timed out\"}}{CHECK_PAYER}"
            )
        );
    }

    #[test]
    fn payment_required_without_a_challenge_may_have_settled() {
        let err = settle(402, &[], "{}").unwrap_err();

        assert_eq!(err.error_type(), "payment_outcome_unknown");
    }

    #[test]
    fn client_error_may_have_settled() {
        let err = settle(404, &[], "not found").unwrap_err();

        assert_eq!(err.error_type(), "payment_outcome_unknown");
    }

    #[test]
    fn challenge_alongside_a_settlement_may_have_settled() {
        let headers = [
            (
                challenge::PAYMENT_REQUIRED_HEADER,
                encoded(&testnet_challenge()),
            ),
            (
                challenge::PAYMENT_RESPONSE_HEADER,
                encoded(&json!({"success": false, "errorReason": "transaction_failed"})),
            ),
        ];

        let err = settle(402, &headers, "{}").unwrap_err();

        assert_eq!(err.error_type(), "payment_outcome_unknown");
    }

    #[tokio::test]
    async fn unreachable_paid_request_warns_the_payment_may_have_settled() {
        let source = http::get("http://127.0.0.1:1", None).await.err().unwrap();
        let err = Error::PaymentOutcomeUnknown {
            source,
            account: "https://stellar.expert/explorer/testnet/account/GABC".to_string(),
        };

        assert_eq!(err.error_type(), "payment_outcome_unknown");
        assert!(err.to_string().ends_with(
            "; the payment may have settled, so check \
             https://stellar.expert/explorer/testnet/account/GABC before retrying"
        ));
    }

    #[test]
    fn body_is_written_byte_for_byte() {
        let body = [0x89, b'P', b'N', b'G', 0xff, 0x00, b'\n', 0xfe];
        let mut out = Vec::new();
        write_body(&mut out, &body, false).unwrap();
        assert_eq!(out, body);
    }

    #[test]
    fn body_is_escaped_on_a_terminal() {
        let body = b"<p>\x1b[2Jok\xc2\x9b1A</p>\r\n\tnext\n";
        let mut out = Vec::new();

        write_body(&mut out, body, true).unwrap();

        let out = String::from_utf8(out).unwrap();
        soroban_spec_tools::test_utils::assert_no_control_chars(&out);
        assert_eq!(out, "<p>\\x1b[2Jok\\xc2\\x9b1A</p>\n\tnext\n");
    }

    #[tokio::test]
    async fn both_max_amounts_are_rejected() {
        let mut cmd = cmd(
            "http://127.0.0.1:1".to_string(),
            TESTNET_PASSPHRASE,
            MaxAmount::Unlimited,
        );
        cmd.max_decimal_amount = Some("1".to_string());

        let err = cmd.run(&global()).await.unwrap_err();

        assert_eq!(err.error_type(), "conflicting_max_amounts");
    }

    #[tokio::test]
    async fn free_resource_is_returned_without_payment() {
        let mut server = mockito::Server::new_async().await;
        let mock = server
            .mock("GET", "/free")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(r#"{"weather":"sunny"}"#)
            .create_async()
            .await;

        let cmd = cmd(
            format!("{}/free", server.url()),
            TESTNET_PASSPHRASE,
            MaxAmount::Unlimited,
        );
        assert!(cmd.run(&global()).await.is_ok());
        mock.assert_async().await;
    }

    #[tokio::test]
    async fn non_payment_error_status_surfaces_unexpected_status() {
        let mut server = mockito::Server::new_async().await;
        let _mock = server
            .mock("GET", "/boom")
            .with_status(500)
            .with_body("internal error")
            .create_async()
            .await;

        let cmd = cmd(
            format!("{}/boom", server.url()),
            TESTNET_PASSPHRASE,
            MaxAmount::Unlimited,
        );
        let err = cmd.run(&global()).await.unwrap_err();
        assert_eq!(err.error_type(), "unexpected_status");
    }

    #[tokio::test]
    async fn challenge_for_a_different_network_is_rejected() {
        let mut server = mockito::Server::new_async().await;
        let _mock = server
            .mock("GET", "/pay")
            .with_status(402)
            .with_body(serde_json::to_string(&testnet_challenge()).unwrap())
            .create_async()
            .await;

        // The challenge only offers testnet, but we're configured for pubnet.
        let cmd = cmd(
            format!("{}/pay", server.url()),
            PUBNET_PASSPHRASE,
            MaxAmount::Unlimited,
        );
        let err = cmd.run(&global()).await.unwrap_err();
        assert_eq!(err.error_type(), "no_matching_requirement");
    }

    #[tokio::test]
    async fn rpc_on_a_different_network_is_rejected_before_signing() {
        let mut server = mockito::Server::new_async().await;
        let _challenge = server
            .mock("GET", "/pay")
            .with_status(402)
            .with_body(serde_json::to_string(&testnet_challenge()).unwrap())
            .create_async()
            .await;
        let _latest_ledger = server
            .mock("POST", "/rpc")
            .match_body(mockito::Matcher::Regex("getLatestLedger".into()))
            .with_body(
                r#"{"jsonrpc":"2.0","id":0,"result":{"id":"x","protocolVersion":23,"sequence":10}}"#,
            )
            .create_async()
            .await;
        let _network = server
            .mock("POST", "/rpc")
            .match_body(mockito::Matcher::Regex("getNetwork".into()))
            .with_body(format!(
                r#"{{"jsonrpc":"2.0","id":0,"result":{{"passphrase":"{PUBNET_PASSPHRASE}","protocolVersion":23}}}}"#
            ))
            .create_async()
            .await;

        let mut cmd = cmd(
            format!("{}/pay", server.url()),
            TESTNET_PASSPHRASE,
            MaxAmount::Unlimited,
        );
        cmd.network.rpc_url = Some(format!("{}/rpc", server.url()));
        cmd.source_account = "GAREAZZQWHOCBJS236KIE3AWYBVFLSBK7E5UW3ICI3TCRWQKT5LNLCEZ"
            .parse()
            .unwrap();
        let err = cmd.run(&global()).await.unwrap_err();
        assert!(
            err.to_string().contains(PUBNET_PASSPHRASE),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn max_amounts_are_parsed_in_their_units() {
        let base = ["checkout", "http://localhost/pay", "--source", "alice"];
        let parse = |args: &[&str]| Cmd::try_parse_from(base.iter().chain(args));

        let raw = parse(&["--max-amount", "10000000"]).unwrap();
        assert_eq!(raw.max_amount, Some(MaxAmount::Limit(10_000_000)));
        assert_eq!(raw.max_decimal_amount, None);

        let decimal = parse(&["--max-decimal-amount", "1.5"]).unwrap();
        assert_eq!(decimal.max_amount, None);
        assert_eq!(decimal.max_decimal_amount.as_deref(), Some("1.5"));

        assert!(parse(&["--max-amount", "1.5"]).is_err());
        assert!(parse(&["--max-amount", "-1"]).is_err());
    }

    #[tokio::test]
    async fn malformed_challenge_is_rejected() {
        let mut server = mockito::Server::new_async().await;
        let _mock = server
            .mock("GET", "/pay")
            .with_status(402)
            .with_body("this is not json")
            .create_async()
            .await;

        let cmd = cmd(
            format!("{}/pay", server.url()),
            TESTNET_PASSPHRASE,
            MaxAmount::Unlimited,
        );
        let err = cmd.run(&global()).await.unwrap_err();
        assert_eq!(err.error_type(), "missing_challenge");
    }
}
