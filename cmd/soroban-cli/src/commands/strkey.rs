use std::str::FromStr;

use clap::Subcommand;
use stellar_strkey::{
    cli::{decode, encode, version, zero, Error, RunOpts},
    ed25519, Decoded, Strkey, Unredacted,
};

use crate::commands::global;

// Wraps the embedded strkey CLI (`stellar_strkey::cli::Root`), which only reads
// the input for `decode` and `encode` from stdin, so that the input can also be
// passed as an argument, as it could before stellar-strkey v0.0.18, avoiding a
// breaking change.
//
// TODO: Remove at the next major version (v29/30), and embed
// `stellar_strkey::cli::Root` directly again.
#[derive(Subcommand, Debug)]
#[command(infer_subcommands = true)]
pub enum Cmd {
    /// Decode strkey
    Decode {
        /// Strkey to decode, or stdin if empty
        strkey: Option<String>,
    },
    /// Encode strkey
    Encode {
        /// JSON for Strkey to encode, or stdin if empty
        json: Option<String>,
    },
    /// Generate the zero strkey
    Zero(zero::Cmd),
    /// Print version information
    Version,
}

impl Cmd {
    pub fn run(&self, global_args: &global::Args) -> Result<(), Error> {
        let opts = RunOpts {
            quiet: global_args.quiet,
        };
        match self {
            Cmd::Decode { strkey: Some(s) } => decode_arg(s, &opts)?,
            Cmd::Decode { strkey: None } => decode::Cmd {}.run(&opts)?,
            Cmd::Encode { json: Some(j) } => encode_arg(j, &opts)?,
            Cmd::Encode { json: None } => encode::Cmd {}.run(&opts)?,
            Cmd::Zero(cmd) => cmd.run(),
            Cmd::Version => version::Cmd::run(),
        }
        Ok(())
    }
}

// Same as `decode::Cmd::run`, but for input passed as an argument.
fn decode_arg(input: &str, opts: &RunOpts) -> Result<(), decode::Error> {
    let input = input.trim();
    // `S…` strkeys are decoded via `ed25519::PrivateKey` directly; the
    // Strkey enum intentionally excludes that variant.
    let json = if let Ok(k) = Strkey::from_str(input) {
        soroban_spec_tools::terminal_json::to_string_pretty(&Decoded(&k)).unwrap()
    } else {
        let pk = ed25519::PrivateKey::from_str(input).map_err(decode::Error::Decode)?;
        if !opts.quiet {
            warn_private_key();
        }
        soroban_spec_tools::terminal_json::to_string_pretty(&serde_json::json!({
            "private_key_ed25519": Decoded(Unredacted(&pk)),
        }))
        .unwrap()
    };
    println!("{json}");
    Ok(())
}

// Same as `encode::Cmd::run`, but for input passed as an argument.
fn encode_arg(input: &str, opts: &RunOpts) -> Result<(), encode::Error> {
    // Peek at the variant key: `private_key_ed25519` is handled outside
    // the Strkey enum and routed through `ed25519::PrivateKey`.
    let value: serde_json::Value = serde_json::from_str(input).map_err(encode::Error::Json)?;
    let pk_value = value
        .as_object()
        .filter(|m| m.len() == 1)
        .and_then(|m| m.get("private_key_ed25519"))
        .cloned();
    if let Some(pk_value) = pk_value {
        let Decoded(Unredacted(pk)): Decoded<Unredacted<ed25519::PrivateKey>> =
            serde_json::from_value(pk_value).map_err(encode::Error::Json)?;
        if !opts.quiet {
            warn_private_key();
        }
        println!("{}", Unredacted(&pk));
    } else {
        let Decoded(strkey): Decoded<Strkey> =
            serde_json::from_value(value).map_err(encode::Error::Json)?;
        println!("{strkey}");
    }
    Ok(())
}

// Same warning as the embedded CLI prints, which it doesn't expose.
fn warn_private_key() {
    eprintln!("⚠️  Warning: output contains a private key with secret material. Handle with care.");
}
