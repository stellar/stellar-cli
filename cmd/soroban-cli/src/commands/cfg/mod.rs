mod dir;
mod migrate;

use clap::Parser;

use crate::{print::Print, utils::deprecate_message};

/// Migrate config from previous versions.
#[derive(Debug, Parser)]
pub enum Cmd {
    /// ⚠️ Deprecated. Migrate the local configuration to the global directory.
    Migrate(migrate::Cmd),

    /// Show the global configuration directory.
    ///
    /// The location will depend on how your system is configured.
    ///
    /// - It looks up for `XDG_CONFIG_HOME` environment variable. If it's set,
    ///   `$XDG_CONFIG_HOME/stellar` will be used.
    /// - If not set, it defaults to `$HOME/.config`.
    /// - Can be overridden by `--config-dir` flag.
    Dir(dir::Cmd),
}

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error(transparent)]
    Migrate(#[from] migrate::Error),

    #[error(transparent)]
    Dir(#[from] dir::Error),
}

impl Cmd {
    pub fn run(&self) -> Result<(), Error> {
        match self {
            Cmd::Migrate(cmd) => {
                deprecate_message(
                    Print::new(false),
                    "stellar config migrate",
                    "Local config directories are no longer read.",
                );
                cmd.run()?;
            }
            Cmd::Dir(cmd) => cmd.run()?,
        }
        Ok(())
    }
}
