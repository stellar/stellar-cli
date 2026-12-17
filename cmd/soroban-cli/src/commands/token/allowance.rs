use clap::Parser;

use crate::{
    commands::{
        contract::invoke,
        global,
        token::args::{self, OutputFormat},
    },
    config::{
        self, locator, network, sign_with,
        token::{ResolvedToken, UnresolvedToken},
        UnresolvedScAddress,
    },
    output::Output,
};

#[derive(Debug, Parser, Clone)]
#[group(skip)]
pub struct Cmd {
    /// The token to query: a contract id or alias, `native`, or a classic asset
    /// as `CODE:ISSUER`.
    #[arg(long = "id")]
    pub id: UnresolvedToken,

    /// Account or contract that granted the allowance (the owner of the funds).
    #[arg(long)]
    pub from: UnresolvedScAddress,

    /// Account or contract allowed to spend on `--from`'s behalf.
    #[arg(long)]
    pub spender: UnresolvedScAddress,

    /// Format the allowance as a decimal using the token's `decimals`, instead
    /// of the raw smallest unit (stroops for a Stellar Asset Contract).
    #[arg(long)]
    pub decimal: bool,

    /// Format of the output.
    #[arg(long, default_value = "text")]
    pub output: OutputFormat,

    #[command(flatten)]
    pub network: network::Args,

    #[command(flatten)]
    pub locator: locator::Args,
}

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error(transparent)]
    Config(#[from] config::Error),
    #[error(transparent)]
    Network(#[from] network::Error),
    #[error(transparent)]
    Args(#[from] args::Error),
    #[error(transparent)]
    Token(#[from] config::token::Error),
    #[error(transparent)]
    ScAddress(#[from] config::sc_address::Error),
    #[error(transparent)]
    Invoke(#[from] invoke::Error),
    #[error(transparent)]
    Serde(#[from] serde_json::Error),

    #[error("could not parse {what} from the contract: {value:?}")]
    ParseResult { what: &'static str, value: String },

    #[error("muxed (M…) accounts are not yet supported")]
    MuxedNotSupported,
}

impl Error {
    /// Machine-readable discriminator for the JSON error envelope's `type` field.
    #[must_use]
    pub fn error_type(&self) -> &'static str {
        match self {
            Error::Config(_) => "config",
            Error::Network(_) => "network",
            Error::Args(e) => e.error_type(),
            Error::Token(e) => e.error_type(),
            Error::ScAddress(_) => "invalid_address",
            Error::Invoke(_) => "invoke",
            Error::Serde(_) | Error::ParseResult { .. } => "internal",
            Error::MuxedNotSupported => "unsupported",
        }
    }
}

/// The machine-readable result of an allowance query.
#[derive(Debug, serde::Serialize)]
struct AllowanceResult {
    /// The allowance, in the requested representation: raw smallest units by
    /// default, or a decimal string when `--decimal` is set.
    allowance: String,
    /// The token's `decimals`, present only when `--decimal` was requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    decimals: Option<u32>,
}

impl Cmd {
    /// A read-only config: allowance is resolved by simulation, so no source
    /// account, signing options, or fees are needed.
    fn config(&self) -> config::Args {
        config::Args {
            network: self.network.clone(),
            source_account: config::UnresolvedMuxedAccount::default(),
            locator: self.locator.clone(),
            sign_with: sign_with::Args::default(),
            fee: None,
            inclusion_fee: None,
        }
    }

    pub async fn run(&self, global_args: &global::Args) -> Result<(), Error> {
        let output = Output::new(self.output.into(), global_args.quiet);
        // Read-only calls still log through the invoke pipeline's Print; keep it
        // quiet in JSON mode so stdout stays pure JSON.
        let quiet = global_args.quiet || output.is_json();
        let config = self.config();
        let network = config.get_network()?;

        let token = self
            .id
            .resolve(&config.locator, &network.network_passphrase)?;
        // The host rejects a muxed address mid-simulation with an opaque error.
        if self
            .from
            .is_muxed(&config.locator, &network.network_passphrase)
            || self
                .spender
                .is_muxed(&config.locator, &network.network_passphrase)
        {
            return Err(Error::MuxedNotSupported);
        }
        let from = self
            .from
            .clone()
            .resolve(
                &config.locator,
                &network.network_passphrase,
                None,
                &crate::print::Print::new(quiet),
            )?
            .to_string();
        let spender = self
            .spender
            .clone()
            .resolve(
                &config.locator,
                &network.network_passphrase,
                None,
                &crate::print::Print::new(quiet),
            )?
            .to_string();

        // SEP-41 `allowance(from, spender) -> i128`.
        let raw: i128 = self
            .read_parsed(
                &config,
                quiet,
                global_args.no_cache,
                &token,
                "allowance",
                vec![from, spender],
            )
            .await?;

        let (allowance, decimals) = if self.decimal {
            // Deliberately a second, separate simulation: `decimals` isn't
            // returned by `allowance`, so `--decimal` costs one extra read-only
            // RPC round-trip on top of the allowance query.
            let decimals: u32 = self
                .read_parsed(
                    &config,
                    quiet,
                    global_args.no_cache,
                    &token,
                    "decimals",
                    vec![],
                )
                .await?;
            (args::format_decimal(raw, decimals)?, Some(decimals))
        } else {
            (raw.to_string(), None)
        };

        output.readable(|_| println!("{allowance}"));
        output.json_value(&AllowanceResult {
            allowance,
            decimals,
        })?;

        Ok(())
    }

    /// Invoke a read-only token function by SEP-41 position and return its
    /// decoded output string.
    async fn read(
        &self,
        config: &config::Args,
        quiet: bool,
        no_cache: bool,
        token: &ResolvedToken,
        function: &str,
        args: Vec<String>,
    ) -> Result<String, Error> {
        let receipt = args::invoke_by_position(
            config,
            quiet,
            no_cache,
            token,
            function,
            args,
            invoke::Send::No,
        )
        .await
        .map_err(|e| args::not_deployed_error(token, &e).map_or(Error::Invoke(e), Error::Args))?
        .into_result();

        Ok(receipt.map(|r| r.output).unwrap_or_default())
    }

    /// Invoke a read-only token function, then parse its decoded output as `T`.
    /// `function` also labels the value in a `ParseResult` error if parsing fails.
    async fn read_parsed<T: std::str::FromStr>(
        &self,
        config: &config::Args,
        quiet: bool,
        no_cache: bool,
        token: &ResolvedToken,
        function: &'static str,
        args: Vec<String>,
    ) -> Result<T, Error> {
        let out = self
            .read(config, quiet, no_cache, token, function, args)
            .await?;
        // A 128-bit allowance comes back JSON-encoded as a quoted string (it
        // can't fit a JSON number), while `decimals` (u32) comes back bare;
        // strip any surrounding quotes so both parse straight into `T`.
        out.trim()
            .trim_matches('"')
            .parse()
            .map_err(|_| Error::ParseResult {
                what: function,
                value: out,
            })
    }
}
