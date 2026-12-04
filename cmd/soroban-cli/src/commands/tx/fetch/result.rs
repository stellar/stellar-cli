use super::args;
use crate::utils::XDR_DEPTH_LIMIT;
use crate::{
    commands::global,
    xdr::{self, Limits, WriteXdr},
};
use clap::Parser;

#[derive(Parser, Debug, Clone)]
#[group(skip)]
pub struct Cmd {
    #[command(flatten)]
    args: args::Args,

    /// Format of the output
    #[arg(long, default_value = "json")]
    output: args::OutputFormat,
}

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error(transparent)]
    Serde(#[from] serde_json::Error),
    #[error(transparent)]
    Xdr(#[from] xdr::Error),
    #[error(transparent)]
    Args(#[from] args::Error),
}

impl Cmd {
    pub async fn run(&self, global_args: &global::Args) -> Result<(), Error> {
        let resp = self.args.fetch_transaction(global_args).await?;
        if let Some(ref result) = resp.result {
            match self.output {
                args::OutputFormat::Json => {
                    println!("{}", soroban_spec_tools::terminal_json::to_string(&result)?);
                }
                args::OutputFormat::Xdr => {
                    let result_xdr = result
                        .to_xdr_base64(Limits::depth(XDR_DEPTH_LIMIT))
                        .unwrap();
                    println!("{result_xdr}");
                }
                args::OutputFormat::JsonFormatted => {
                    args::Args::print_tx_summary(&resp);
                    println!(
                        "{}",
                        soroban_spec_tools::terminal_json::to_string_pretty(&result)?
                    );
                }
            }
        }

        Ok(())
    }
}
