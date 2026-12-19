use cargo_metadata::{Metadata, MetadataCommand, Package};
use clap::Parser;
use itertools::Itertools;
use rustc_version::version;
use semver::Version;
use sha2::{Digest, Sha256};
use soroban_spec_tools::sanitize;
use std::{
    collections::HashSet,
    env,
    ffi::OsStr,
    fmt::Debug,
    fs,
    io::{self, Cursor},
    path::{self, Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
};
use stellar_xdr::{Limited, Limits, ScMetaEntry, ScMetaV0, StringM, WriteXdr};

#[cfg(feature = "additional-libs")]
use crate::commands::contract::optimize;
use crate::utils::XDR_DEPTH_LIMIT;
use crate::{
    commands::{
        container::shared::{Args as ContainerArgs, RunArgs as ContainerRunArgs},
        global, version, HEADING_CONTAINER,
    },
    print::Print,
    wasm,
};

pub mod archive;
pub mod container;
pub mod offchain_docs;
pub(crate) mod source_archive;

/// A built WASM artifact with its package name and file path.
#[derive(Debug, Clone)]
pub struct BuiltContract {
    /// The Cargo package name (e.g. "my-contract").
    pub name: String,
    /// The path to the built WASM file.
    pub path: PathBuf,
}

/// Build a contract from source
///
/// Builds all crates that are referenced by the cargo manifest (Cargo.toml)
/// that have cdylib as their crate-type. Crates are built for the wasm32
/// target. Unless configured otherwise, crates are built with their default
/// features and with their release profile.
///
/// In workspaces builds all crates unless a package name is specified, or the
/// command is executed from the sub-directory of a workspace crate.
///
/// To view the commands that will be executed, without executing them, use the
/// --print-commands-only option.
#[derive(Parser, Debug, Clone)]
#[allow(clippy::struct_excessive_bools)]
// Either the build flags or the `archive` subcommand — never both, since the
// subcommand path ignores the parent build flags entirely.
#[command(args_conflicts_with_subcommands = true)]
pub struct Cmd {
    /// Path to Cargo.toml
    #[arg(long)]
    pub manifest_path: Option<std::path::PathBuf>,
    /// Package to build
    ///
    /// If omitted, all packages that build for crate-type cdylib are built.
    #[arg(long)]
    pub package: Option<String>,

    /// Build with the specified profile
    #[arg(long, default_value = "release")]
    pub profile: String,

    /// Build with the list of features activated, space or comma separated
    #[arg(long, help_heading = "Features")]
    pub features: Option<String>,

    /// Build with the all features activated
    #[arg(
        long,
        conflicts_with = "features",
        conflicts_with = "no_default_features",
        help_heading = "Features"
    )]
    pub all_features: bool,

    /// Build with the default feature not activated
    #[arg(long, help_heading = "Features")]
    pub no_default_features: bool,

    /// Directory to copy wasm files to
    ///
    /// If provided, wasm files can be found in the cargo target directory, and
    /// the specified directory.
    ///
    /// If ommitted, wasm files are written only to the cargo target directory.
    #[arg(long)]
    pub out_dir: Option<std::path::PathBuf>,

    /// Assert that `Cargo.lock` will remain unchanged
    #[arg(long)]
    pub locked: bool,

    /// Print commands to build without executing them
    #[arg(long, conflicts_with = "out_dir", help_heading = "Other")]
    pub print_commands_only: bool,

    /// ⚠️ Experimental, may be removed at any time. Move the docs from all entries in the contract spec (the `contractspecv0` custom section) into an HTML file, `<crate>-docs.html`, written to the out dir if set, otherwise to the workspace root
    #[arg(long, help_heading = "Metadata")]
    pub offchain_docs: bool,

    /// Build inside this container image (e.g.
    /// `docker.io/stellar/stellar-cli:latest`). When set, the build runs in the
    /// container against the bind-mounted working tree instead of locally. Any
    /// tag or digest ref is accepted.
    ///
    /// On Linux the container runs as your uid:gid so built wasm isn't
    /// root-owned; this assumes the image keeps CARGO_HOME/RUSTUP_HOME writable
    /// by non-root users, as the official image does.
    #[arg(long, help_heading = HEADING_CONTAINER)]
    pub image: Option<String>,

    /// Pull `--image` before building to refresh a moving tag.
    ///
    /// By default the build uses the image already present locally and doesn't
    /// pull (matching `docker run`), so a locally-built or digest-pinned image is
    /// used as-is. Pass `--pull` to fetch the newest image for the tag first.
    #[arg(long, requires = "image", help_heading = HEADING_CONTAINER)]
    pub pull: bool,

    #[command(flatten)]
    pub build_args: BuildArgs,

    // Declared after `build_args` so their `next_help_heading` groups them under
    // the Container heading without leaking it onto the ungrouped flags above.
    /// Container connection options (`--engine`, `--docker-host`) used when
    /// `--image` is set. `--docker-host` is honored only by the docker engine.
    #[command(flatten, next_help_heading = HEADING_CONTAINER)]
    pub container_args: ContainerArgs,

    /// Container resource limits (`--cpus`, `--memory`) applied to the
    /// `--image` build container.
    #[command(flatten, next_help_heading = HEADING_CONTAINER)]
    pub run_args: ContainerRunArgs,

    #[command(subcommand)]
    pub command: Option<SubCommand>,
}

#[derive(clap::Subcommand, Debug, Clone)]
pub enum SubCommand {
    Archive(archive::Cmd),
}

/// Shared build options for meta and optimization, reused by deploy and upload.
#[derive(Parser, Debug, Clone)]
pub struct BuildArgs {
    /// Add key-value to contract meta (adds the meta to the `contractmetav0` custom section)
    #[arg(long, num_args=1, value_parser=parse_meta_arg, action=clap::ArgAction::Append, help_heading = "Metadata")]
    pub meta: Vec<(String, String)>,

    /// Optimize the generated wasm. Enabled by default; pass `--optimize=false` to disable. Requires the `additional-libs` feature.
    #[arg(
        long,
        default_value_t = true,
        default_missing_value = "true",
        num_args = 0..=1,
        action = clap::ArgAction::Set,
    )]
    pub optimize: bool,
}

// Manual impl so `optimize` defaults to `true`, matching the CLI default.
// `#[derive(Default)]` would set it to `false`.
impl Default for BuildArgs {
    fn default() -> Self {
        Self {
            meta: Vec::new(),
            optimize: true,
        }
    }
}

pub fn parse_meta_arg(s: &str) -> Result<(String, String), Error> {
    let parts = s.splitn(2, '=');

    let (key, value) = parts
        .map(str::trim)
        .next_tuple()
        .ok_or_else(|| Error::MetaArg("must be in the form 'key=value'".to_string()))?;

    Ok((key.to_string(), value.to_string()))
}

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error(transparent)]
    Metadata(#[from] cargo_metadata::Error),

    #[error(transparent)]
    CargoCmd(io::Error),

    #[error("exit status {0}")]
    Exit(ExitStatus),

    #[error("package {package} not found")]
    PackageNotFound { package: String },

    #[error("finding absolute path of Cargo.toml: {0}")]
    AbsolutePath(io::Error),

    #[error("creating out directory: {0}")]
    CreatingOutDir(io::Error),

    #[error("deleting existing artifact: {0}")]
    DeletingArtifact(io::Error),

    #[error("copying wasm file: {0}")]
    CopyingWasmFile(io::Error),

    #[error("getting the current directory: {0}")]
    GettingCurrentDir(io::Error),

    #[error("retrieving CARGO_HOME: {0}")]
    CargoHome(io::Error),

    #[error("reading wasm file: {0}")]
    ReadingWasmFile(io::Error),

    #[error("writing wasm file: {0}")]
    WritingWasmFile(io::Error),

    #[error("generating offchain docs: {0}")]
    GeneratingOffchainDocs(#[from] offchain_docs::Error),

    #[error("writing offchain docs file: {0}")]
    WritingOffchainDocs(io::Error),

    #[error("invalid meta entry: {0}")]
    MetaArg(String),

    #[error(
        "use a rust version other than 1.81, 1.82, 1.83 or 1.91.0 to build contracts (got {0})"
    )]
    RustVersion(String),

    #[error("invalid Cargo.toml configuration: {0}")]
    CargoConfiguration(String),

    #[error(transparent)]
    Xdr(#[from] stellar_xdr::Error),

    #[error("{0}")]
    ReduceSpec(String),

    #[cfg(feature = "additional-libs")]
    #[error(transparent)]
    Optimize(#[from] optimize::Error),

    #[error(transparent)]
    Wasm(#[from] wasm::Error),

    #[error(transparent)]
    SpecTools(#[from] soroban_spec_tools::contract::Error),

    #[error("wasm parsing error: {0}")]
    WasmParsing(String),

    #[error(transparent)]
    Container(#[from] container::Error),

    #[error(transparent)]
    Engine(#[from] crate::commands::container::shared::Error),

    #[error(transparent)]
    Archive(#[from] archive::Error),
}

pub(crate) const WASM_TARGET: &str = "wasm32v1-none";
pub(crate) const WASM_TARGET_OLD: &str = "wasm32-unknown-unknown";
const META_CUSTOM_SECTION_NAME: &str = "contractmetav0";

impl Default for Cmd {
    fn default() -> Self {
        Self {
            manifest_path: None,
            package: None,
            profile: "release".to_string(),
            features: None,
            all_features: false,
            no_default_features: false,
            out_dir: None,
            locked: false,
            print_commands_only: false,
            offchain_docs: false,
            image: None,
            pull: false,
            build_args: BuildArgs::default(),
            container_args: ContainerArgs::default(),
            run_args: ContainerRunArgs::default(),
            command: None,
        }
    }
}

impl Cmd {
    /// Builds the project and returns the built WASM artifacts.
    #[allow(clippy::too_many_lines)]
    pub async fn run(&self, global_args: &global::Args) -> Result<Vec<BuiltContract>, Error> {
        // `contract build archive` generates the source archive instead of
        // building; it produces no wasm artifacts.
        if let Some(SubCommand::Archive(cmd)) = &self.command {
            cmd.run(global_args)?;
            return Ok(Vec::new());
        }

        let print = Print::new(global_args.quiet);

        // When an image is given, build inside that container instead of locally.
        if self.image.is_some() {
            return container::run(self, global_args, &print).await;
        }

        let working_dir = env::current_dir().map_err(Error::GettingCurrentDir)?;
        let metadata = self.metadata()?;
        let packages = self.packages(&metadata)?;
        let target_dir = &metadata.target_directory;

        // Run build configuration checks (only when actually building)
        if !self.print_commands_only {
            run_checks(metadata.workspace_root.as_std_path(), &self.profile)?;
        }

        if let Some(package) = &self.package {
            if packages.is_empty() {
                return Err(Error::PackageNotFound {
                    package: package.clone(),
                });
            }
        }

        let wasm_target = get_wasm_target()?;
        let mut built_contracts = Vec::new();

        for p in packages {
            let mut cmd = Command::new("cargo");
            cmd.stdout(Stdio::piped());
            cmd.arg("rustc");
            if self.locked {
                cmd.arg("--locked");
            }
            let manifest_path = pathdiff::diff_paths(&p.manifest_path, &working_dir)
                .unwrap_or(p.manifest_path.clone().into());
            cmd.arg(format!(
                "--manifest-path={}",
                manifest_path.to_string_lossy()
            ));
            cmd.arg("--crate-type=cdylib");
            cmd.arg(format!("--target={wasm_target}"));
            if self.profile == "release" {
                cmd.arg("--release");
            } else {
                cmd.arg(format!("--profile={}", self.profile));
            }
            if self.all_features {
                cmd.arg("--all-features");
            }
            if self.no_default_features {
                cmd.arg("--no-default-features");
            }
            if let Some(features) = self.features() {
                let requested: HashSet<String> = features.iter().cloned().collect();
                let available = p.features.iter().map(|f| f.0).cloned().collect();
                let activate = requested.intersection(&available).join(",");
                if !activate.is_empty() {
                    cmd.arg(format!("--features={activate}"));
                }
            }

            if let Some(rustflags) = make_rustflags_to_remap_absolute_paths(&print)? {
                cmd.env("CARGO_BUILD_RUSTFLAGS", rustflags);
            }

            // Set env var to inform the SDK that this CLI supports spec
            // optimization. The var says only that this CLI shakes; which
            // rules it shakes a given contract by comes from the model that
            // contract's meta selects. Current and new SDK versions no
            // longer read this var, relying on the CLI version below
            // instead, but it must keep being set for past SDK versions that
            // require it.
            cmd.env("SOROBAN_SDK_BUILD_SYSTEM_SUPPORTS_SPEC_SHAKING_V2", "1");

            // Set env var to inform the SDK of the CLI version. The SDK requires
            // the CLI's major version to be the same or greater than its own.
            cmd.env("STELLAR_CLI_VERSION", env!("CARGO_PKG_VERSION"));

            let cmd_str = serialize_command(&cmd);

            if self.print_commands_only {
                println!("{cmd_str}");
            } else {
                print.infoln(cmd_str);
                let status = cmd.status().map_err(Error::CargoCmd)?;
                if !status.success() {
                    return Err(Error::Exit(status));
                }

                let wasm_name = p.name.replace('-', "_");
                let file = format!("{wasm_name}.wasm");
                let target_file_path = Path::new(target_dir)
                    .join(&wasm_target)
                    .join(&self.profile)
                    .join(&file);

                self.inject_meta(&target_file_path)?;
                let wasm_bytes = fs::read(&target_file_path).map_err(Error::ReadingWasmFile)?;
                let spec = soroban_spec_tools::contract::Spec::new(&wasm_bytes)?;
                // The SDK that built the contract selects the model, which says
                // which entries carry a marker and so what a missing marker
                // means. Shake by its rules rather than the newest known: a
                // soroban-sdk v30 or later contract marks only the events it
                // publishes and the errors it panics with, and every other type
                // is settled by following the references to it, while a
                // contract recording spec shaking version 2 marks every used
                // type, so markers alone say what is used. Any other contract
                // records nothing to shake by, and is not filtered.
                let model = soroban_spec::shaking::model_for_meta(&spec.meta);
                let mut entries = spec.spec;
                if model != soroban_spec::shaking::Model::None {
                    // Filter unused types and events by that model's rules, and
                    // deduplicate any exact duplicate entries.
                    let markers = soroban_spec::shaking::find_all(&wasm_bytes);
                    entries = filter_and_dedup_spec(entries, &markers, model)?;
                    if model == soroban_spec::shaking::Model::References {
                        entries = Self::reduce_spec(&print, &p.name, &self.profile, &entries)?;
                    }
                }
                let offchain_docs = if self.offchain_docs {
                    let sdk_major_version =
                        soroban_spec_rust::sdk_major_version_from_meta(&spec.meta);
                    let html = offchain_docs::generate(&p.name, &entries, sdk_major_version)?;
                    strip_spec_docs(&mut entries);
                    Some(html)
                } else {
                    None
                };
                if model != soroban_spec::shaking::Model::None || self.offchain_docs {
                    Self::write_spec(&target_file_path, &wasm_bytes, entries)?;
                }

                let final_path = if let Some(out_dir) = &self.out_dir {
                    fs::create_dir_all(out_dir).map_err(Error::CreatingOutDir)?;
                    let out_file_path = Path::new(out_dir).join(&file);
                    fs::copy(target_file_path, &out_file_path).map_err(Error::CopyingWasmFile)?;
                    out_file_path
                } else {
                    target_file_path
                };

                let wasm_bytes = fs::read(&final_path).map_err(Error::ReadingWasmFile)?;
                #[cfg_attr(not(feature = "additional-libs"), allow(unused_mut))]
                let mut optimized_wasm_bytes: Vec<u8> = Vec::new();

                #[cfg(feature = "additional-libs")]
                if self.build_args.optimize {
                    let mut path = final_path.clone();
                    path.set_extension("optimized.wasm");
                    optimize::optimize(true, vec![final_path.clone()], Some(path.clone()))?;
                    optimized_wasm_bytes = fs::read(&path).map_err(Error::ReadingWasmFile)?;

                    fs::remove_file(&final_path).map_err(Error::DeletingArtifact)?;
                    fs::rename(&path, &final_path).map_err(Error::CopyingWasmFile)?;
                }

                #[cfg(not(feature = "additional-libs"))]
                if self.build_args.optimize {
                    print.warnln(
                        "Optimization skipped: stellar-cli was installed without the `additional-libs` feature. \
                         Reinstall with `--features additional-libs` to enable."
                    );
                }

                if let Some(html) = offchain_docs {
                    let docs_dir = self
                        .out_dir
                        .as_deref()
                        .unwrap_or(metadata.workspace_root.as_std_path());
                    let docs_path = docs_dir.join(offchain_docs::file_name(&p.name));
                    fs::write(&docs_path, html).map_err(Error::WritingOffchainDocs)?;
                    print.infoln(format!("Offchain docs written to {}", docs_path.display()));
                }

                Self::print_build_summary(
                    &print,
                    &p.name,
                    &final_path,
                    wasm_bytes,
                    optimized_wasm_bytes,
                );

                built_contracts.push(BuiltContract {
                    name: p.name.clone(),
                    path: final_path,
                });
            }
        }

        Ok(built_contracts)
    }

    fn features(&self) -> Option<Vec<String>> {
        self.features
            .as_ref()
            .map(|f| f.split(&[',', ' ']).map(String::from).collect())
    }

    fn packages(&self, metadata: &Metadata) -> Result<Vec<Package>, Error> {
        // Filter by the package name if one is provided, or by the package that
        // matches the manifest path if the manifest path matches a specific
        // package.
        let name = if let Some(name) = self.package.clone() {
            Some(name)
        } else {
            // When matching a package based on the manifest path, match against the
            // absolute path because the paths in the metadata are absolute. Match
            // against a manifest in the current working directory if no manifest is
            // specified.
            let manifest_path = path::absolute(
                self.manifest_path
                    .clone()
                    .unwrap_or(PathBuf::from("Cargo.toml")),
            )
            .map_err(Error::AbsolutePath)?;
            metadata
                .packages
                .iter()
                .find(|p| p.manifest_path == manifest_path)
                .map(|p| p.name.clone())
        };

        let packages = metadata
            .packages
            .iter()
            .filter(|p|
                // Filter by the package name if one is selected based on the above logic.
                if let Some(name) = &name {
                    &p.name == name
                } else {
                    // Otherwise filter crates that are default members of the
                    // workspace and that build to cdylib (wasm).
                    metadata.workspace_default_members.contains(&p.id)
                        && p.targets
                            .iter()
                            .any(|t| t.crate_types.iter().any(|c| c == "cdylib"))
                }
            )
            .cloned()
            .collect();

        Ok(packages)
    }

    fn metadata(&self) -> Result<Metadata, cargo_metadata::Error> {
        let mut cmd = MetadataCommand::new();
        cmd.no_deps();
        // Set the manifest path if one is provided, otherwise rely on the cargo
        // commands default behavior of finding the nearest Cargo.toml in the
        // current directory, or the parent directories above it.
        if let Some(manifest_path) = &self.manifest_path {
            cmd.manifest_path(manifest_path);
        }
        // Do not configure features on the metadata command, because we are
        // only collecting non-dependency metadata, features have no impact on
        // the output.
        cmd.exec()
    }

    fn inject_meta(&self, target_file_path: &PathBuf) -> Result<(), Error> {
        let mut wasm_bytes = fs::read(target_file_path).map_err(Error::ReadingWasmFile)?;
        let xdr = self.encoded_new_meta()?;
        wasm_gen::write_custom_section(&mut wasm_bytes, META_CUSTOM_SECTION_NAME, &xdr);

        // Deleting .wasm file effectively unlinking it from /release/deps/.wasm preventing from overwrite
        // See https://github.com/stellar/stellar-cli/issues/1694#issuecomment-2709342205
        fs::remove_file(target_file_path).map_err(Error::DeletingArtifact)?;
        fs::write(target_file_path, wasm_bytes).map_err(Error::WritingWasmFile)
    }

    /// Reduces user-defined type names in the contract spec entries to their
    /// simple form.
    ///
    /// Contract specs may name user-defined types by their fully qualified path
    /// (e.g. `my_contract::inner::State`). This follows each to its simple name
    /// (e.g. `State`), rewriting every reference, so the on-chain spec and every
    /// downstream tool see the short names. Names that would collide are
    /// disambiguated with a numeric suffix, which is warned about. A name also
    /// counts as colliding when it is the name of an SDK type.
    ///
    /// Runs only for contracts shaken by the references model, the soroban-sdk
    /// v30 or later contracts whose specs name types by their fully qualified
    /// path, and after filtering so only the entries that survive shaking
    /// are reduced.
    fn reduce_spec(
        print: &Print,
        name: &str,
        profile: &str,
        entries: &[stellar_xdr::ScSpecEntry],
    ) -> Result<Vec<stellar_xdr::ScSpecEntry>, Error> {
        // The error names entries of the spec, so sanitize it before it is
        // printed, as the spec is untrusted input.
        let reduced = soroban_spec::reduce::reduce(entries).map_err(|e| {
            let mut msg = sanitize(&e.to_string());
            // An entry the spec refers to but does not define is commonly
            // caused by building without link-time optimization.
            if matches!(e, soroban_spec::reduce::Error::UndefinedName(_)) {
                msg = format!(
                    "{msg}. Check that [profile.{profile}] in the Cargo.toml does not have \
                    `lto` disabled, it should be set to `true`, \"thin\", or \"fat\"."
                );
            }
            Error::ReduceSpec(msg)
        })?;

        let collisions: Vec<_> = reduced.renames().filter(|r| r.collision()).collect();
        if !collisions.is_empty() {
            use std::fmt::Write as _;
            let mut msg = format!(
                "{name}: reduced type and event names collided with each other or with SDK type names and were disambiguated with a numeric suffix:"
            );
            for rename in collisions {
                let _ = write!(
                    msg,
                    "\n    {} -> {}",
                    sanitize(&String::from_utf8_lossy(&rename.from)),
                    sanitize(&String::from_utf8_lossy(&rename.to)),
                );
            }
            print.warnln(msg);
        }

        Ok(reduced.into_entries().collect())
    }

    /// Encodes the spec entries, replaces the `contractspecv0` section of the
    /// wasm with them, and writes the wasm.
    fn write_spec(
        target_file_path: &PathBuf,
        wasm_bytes: &[u8],
        entries: Vec<stellar_xdr::ScSpecEntry>,
    ) -> Result<(), Error> {
        use soroban_spec_tools::wasm::replace_custom_section;

        let mut spec_xdr = Vec::new();
        let mut writer = Limited::new(Cursor::new(&mut spec_xdr), Limits::depth(XDR_DEPTH_LIMIT));
        for entry in entries {
            entry.write_xdr(&mut writer)?;
        }

        let new_wasm = replace_custom_section(wasm_bytes, "contractspecv0", &spec_xdr)
            .map_err(|e| Error::WasmParsing(e.to_string()))?;

        fs::remove_file(target_file_path).map_err(Error::DeletingArtifact)?;
        fs::write(target_file_path, new_wasm).map_err(Error::WritingWasmFile)
    }

    fn encoded_new_meta(&self) -> Result<Vec<u8>, Error> {
        let mut new_meta: Vec<ScMetaEntry> = Vec::new();

        // Always inject CLI version
        let cli_meta_entry = ScMetaEntry::ScMetaV0(ScMetaV0 {
            key: "cliver".to_string().try_into().unwrap(),
            val: version::one_line().clone().try_into().unwrap(),
        });
        new_meta.push(cli_meta_entry);

        // Add args provided meta
        for (k, v) in self.build_args.meta.clone() {
            let key: StringM = k
                .clone()
                .try_into()
                .map_err(|e| Error::MetaArg(format!("{k} is an invalid metadata key: {e}")))?;

            let val: StringM = v
                .clone()
                .try_into()
                .map_err(|e| Error::MetaArg(format!("{v} is an invalid metadata value: {e}")))?;
            let meta_entry = ScMetaEntry::ScMetaV0(ScMetaV0 { key, val });
            new_meta.push(meta_entry);
        }

        let mut buffer = Vec::new();
        let mut writer = Limited::new(Cursor::new(&mut buffer), Limits::depth(XDR_DEPTH_LIMIT));
        for entry in new_meta {
            entry.write_xdr(&mut writer)?;
        }
        Ok(buffer)
    }

    fn print_build_summary(
        print: &Print,
        name: &str,
        path: &Path,
        wasm_bytes: Vec<u8>,
        optimized_wasm_bytes: Vec<u8>,
    ) {
        print.infoln("Build Summary:");

        let rel_path = path
            .strip_prefix(env::current_dir().unwrap())
            .unwrap_or(path);

        let size = wasm_bytes.len();
        let optimized_size = optimized_wasm_bytes.len();

        let size_description = if optimized_size > 0 {
            format!("{optimized_size} bytes optimized (original size was {size} bytes)")
        } else {
            format!("{size} bytes")
        };

        let bytes = if optimized_size > 0 {
            &optimized_wasm_bytes
        } else {
            &wasm_bytes
        };

        print.blankln(format!(
            "Wasm File: {path} ({size_description})",
            path = rel_path.display()
        ));

        print.blankln(format!("Wasm Hash: {}", hex::encode(Sha256::digest(bytes))));
        print.blankln(format!("Wasm Size: {size_description}"));

        let parser = wasmparser::Parser::new(0);
        let export_names: Vec<&str> = parser
            .parse_all(&wasm_bytes)
            .filter_map(Result::ok)
            .filter_map(|payload| {
                if let wasmparser::Payload::ExportSection(exports) = payload {
                    Some(exports)
                } else {
                    None
                }
            })
            .flatten()
            .filter_map(Result::ok)
            .filter(|export| matches!(export.kind, wasmparser::ExternalKind::Func))
            .map(|export| export.name)
            .sorted()
            .collect();

        if export_names.is_empty() {
            print.blankln("Exported Functions: None found");
        } else {
            print.blankln(format!("Exported Functions: {} found", export_names.len()));
            for name in export_names {
                print.blankln(format!("  • {}", sanitize(name)));
            }
        }

        if let Ok(spec) = soroban_spec_tools::Spec::from_wasm(bytes) {
            for w in spec.verify() {
                print.warnln(format!("{name}: {w}"));
            }
        }

        print.checkln("Build Complete\n");
    }
}

fn serialize_command(cmd: &Command) -> String {
    let mut parts = Vec::<String>::new();
    parts.extend(cmd.get_envs().map(|(key, val)| {
        format!(
            "{}={}",
            key.to_string_lossy(),
            shell_escape::escape(val.unwrap_or_default().to_string_lossy())
        )
    }));
    parts.push(cmd.get_program().to_string_lossy().into_owned());
    parts.extend(
        cmd.get_args()
            .map(OsStr::to_string_lossy)
            .map(|a| shell_escape::escape(a).into_owned()),
    );
    parts.join(" ")
}

/// Configure cargo/rustc to replace absolute paths in panic messages / debuginfo
/// with relative paths.
///
/// This is required for reproducible builds.
///
/// This works for paths to crates in the registry. The compiler already does
/// something similar for standard library paths and local paths. It may not
/// work for crates that come from other sources, including the standard library
/// compiled from source, though it may be possible to accomodate such cases in
/// the future.
///
/// This in theory breaks the ability of debuggers to find source code, but
/// since we are only targetting wasm, which is not typically run in a debugger,
/// and stellar-cli only compiles contracts in release mode, the impact is on
/// debugging is expected to be minimal.
///
/// This works by setting the `CARGO_BUILD_RUSTFLAGS` environment variable,
/// with appropriate `--remap-path-prefix` option. It preserves the values of an
/// existing `CARGO_BUILD_RUSTFLAGS` environment variable.
///
/// This must be done some via some variation of `RUSTFLAGS` and not as
/// arguments to `cargo rustc` because the latter only applies to the crate
/// directly being compiled, while `RUSTFLAGS` applies to all crates, including
/// dependencies.
///
/// `CARGO_BUILD_RUSTFLAGS` is an alias for the `build.rustflags` configuration
/// variable. Cargo automatically merges the contents of the environment variable
/// and the variables from config files; and `build.rustflags` has the lowest
/// priority of all the variations of rustflags that Cargo accepts. And because
/// we merge our values with an existing `CARGO_BUILD_RUSTFLAGS`,
/// our setting of this environment variable should not interfere with the
/// user's ability to set rustflags in any way they want, but it does mean
/// that if the user sets a higher-priority rustflags that our path remapping
/// will be ignored.
///
/// The major downside of using `CARGO_BUILD_RUSTFLAGS` is that it is whitespace
/// separated, which means we cannot support paths with spaces. If we encounter
/// such paths we will emit a warning. Spaces could be accomodated by using
/// `CARGO_ENCODED_RUSTFLAGS`, but that has high precedence over other rustflags,
/// so we could be interfering with the user's own use of rustflags. There is
/// no "encoded" variant of `CARGO_BUILD_RUSTFLAGS` at time of writing.
///
/// This assumes that paths are Unicode and that any existing `CARGO_BUILD_RUSTFLAGS`
/// variables are Unicode. Non-Unicode paths will fail to correctly perform the
/// the absolute path replacement. Non-Unicode `CARGO_BUILD_RUSTFLAGS` will result in the
/// existing rustflags being ignored, which is also the behavior of
/// Cargo itself.
fn make_rustflags_to_remap_absolute_paths(print: &Print) -> Result<Option<String>, Error> {
    let cargo_home = home::cargo_home().map_err(Error::CargoHome)?;

    if format!("{}", cargo_home.display())
        .find(|c: char| c.is_whitespace())
        .is_some()
    {
        print.warnln("Cargo home directory contains whitespace. Dependency paths will not be remapped; builds may not be reproducible.");
        return Ok(None);
    }

    if env::var("RUSTFLAGS").is_ok() {
        print.warnln("`RUSTFLAGS` set. Dependency paths will not be remapped; builds may not be reproducible. Use CARGO_BUILD_RUSTFLAGS instead, which the CLI will merge with remapping.");
        return Ok(None);
    }

    if env::var("CARGO_ENCODED_RUSTFLAGS").is_ok() {
        print.warnln("`CARGO_ENCODED_RUSTFLAGS` set. Dependency paths will not be remapped; builds may not be reproducible.");
        return Ok(None);
    }

    let target = get_wasm_target()?;
    let env_var_name = format!("TARGET_{target}_RUSTFLAGS");

    if env::var(env_var_name.clone()).is_ok() {
        print.warnln(format!("`{env_var_name}` set. Dependency paths will not be remapped; builds may not be reproducible."));
        return Ok(None);
    }

    let registry_prefix = cargo_home.join("registry").join("src");
    let registry_prefix_str = registry_prefix.display().to_string();
    #[cfg(windows)]
    let registry_prefix_str = registry_prefix_str.replace('\\', "/");
    let new_rustflag = format!("--remap-path-prefix={registry_prefix_str}=");

    let mut rustflags = get_rustflags().unwrap_or_default();
    rustflags.push(new_rustflag);

    let rustflags = rustflags.join(" ");

    Ok(Some(rustflags))
}

/// Get any existing `CARGO_BUILD_RUSTFLAGS`, split on whitespace.
///
/// This conveniently ignores non-Unicode values, as does Cargo.
fn get_rustflags() -> Option<Vec<String>> {
    if let Ok(a) = env::var("CARGO_BUILD_RUSTFLAGS") {
        let args = a
            .split_whitespace()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        return Some(args.collect());
    }

    None
}

pub(crate) fn get_wasm_target() -> Result<String, Error> {
    let Ok(current_version) = version() else {
        return Ok(WASM_TARGET.into());
    };

    let v184 = Version::parse("1.84.0").unwrap();
    let v182 = Version::parse("1.82.0").unwrap();
    let v191 = Version::parse("1.91.0").unwrap();

    if current_version == v191 {
        return Err(Error::RustVersion(current_version.to_string()));
    }

    if current_version >= v182 && current_version < v184 {
        return Err(Error::RustVersion(current_version.to_string()));
    }

    if current_version < v184 {
        Ok(WASM_TARGET_OLD.into())
    } else {
        Ok(WASM_TARGET.into())
    }
}

/// Run build configuration checks and return an error if configuration is invalid.
fn run_checks(workspace_root: &Path, profile: &str) -> Result<(), Error> {
    let cargo_toml_path = workspace_root.join("Cargo.toml");

    let cargo_toml_str = match fs::read_to_string(&cargo_toml_path) {
        Ok(s) => s,
        Err(e) => {
            return Err(Error::CargoConfiguration(format!(
                "Could not read Cargo.toml: {e}"
            )));
        }
    };

    let doc: toml_edit::DocumentMut = match cargo_toml_str.parse() {
        Ok(d) => d,
        Err(e) => {
            return Err(Error::CargoConfiguration(format!(
                "Could not parse Cargo.toml to run checks: {e}"
            )));
        }
    };

    check_overflow_checks(&doc, profile)?;
    // Future checks can be added here
    Ok(())
}

/// Check if overflow-checks is enabled for the specified profile.
/// Returns an error if not enabled.
fn check_overflow_checks(doc: &toml_edit::DocumentMut, profile: &str) -> Result<(), Error> {
    // Helper to check a profile and follow inheritance chain
    // Returns Some(bool) if overflow-checks is found, None if not found
    fn get_overflow_checks(
        doc: &toml_edit::DocumentMut,
        profile: &str,
        visited: &mut Vec<String>,
    ) -> Option<bool> {
        if visited.contains(&profile.to_string()) {
            return None; // Prevent infinite loops
        }
        visited.push(profile.to_string());

        let profile_section = doc.get("profile")?.get(profile)?;

        // Check if overflow-checks is explicitly set
        if let Some(val) = profile_section
            .get("overflow-checks")
            .and_then(toml_edit::Item::as_bool)
        {
            return Some(val);
        }

        // Check inherited profile
        if let Some(inherits) = profile_section.get("inherits").and_then(|v| v.as_str()) {
            return get_overflow_checks(doc, inherits, visited);
        }

        None
    }

    let mut visited = Vec::new();
    if get_overflow_checks(doc, profile, &mut visited) == Some(true) {
        Ok(())
    } else {
        Err(Error::CargoConfiguration(format!(
            "`overflow-checks` is not enabled for profile `{profile}`. \
            To prevent silent integer overflow, add `overflow-checks = true` to \
            [profile.{profile}] in your Cargo.toml."
        )))
    }
}

/// Filters spec entries down to those the contract needs, by the rules of the
/// model its spec is shaken by, and deduplicates exact duplicates.
///
/// Which entries survive is decided by `soroban_spec::shaking::filter` for the
/// given model. Exact duplicate entries (identical XDR) are then collapsed
/// to a single occurrence.
#[allow(clippy::implicit_hasher)]
pub fn filter_and_dedup_spec(
    entries: Vec<stellar_xdr::ScSpecEntry>,
    markers: &HashSet<soroban_spec::shaking::Marker>,
    model: soroban_spec::shaking::Model,
) -> Result<Vec<stellar_xdr::ScSpecEntry>, Error> {
    let mut seen = HashSet::new();
    let mut filtered = Vec::new();
    for entry in soroban_spec::shaking::filter(entries, markers, model) {
        let entry_xdr = entry.to_xdr(Limits::depth(XDR_DEPTH_LIMIT))?;
        if seen.insert(entry_xdr) {
            filtered.push(entry);
        }
    }
    Ok(filtered)
}

/// Clears the doc of every spec entry, and of the inputs, fields, cases, and
/// params within them.
fn strip_spec_docs(entries: &mut [stellar_xdr::ScSpecEntry]) {
    use stellar_xdr::{ScSpecEntry, ScSpecUdtUnionCaseV0};
    for entry in entries {
        match entry {
            ScSpecEntry::FunctionV0(f) => {
                f.doc = StringM::default();
                for i in &mut f.inputs {
                    i.doc = StringM::default();
                }
            }
            ScSpecEntry::UdtStructV0(s) => {
                s.doc = StringM::default();
                for f in &mut s.fields {
                    f.doc = StringM::default();
                }
            }
            ScSpecEntry::UdtUnionV0(u) => {
                u.doc = StringM::default();
                for c in &mut u.cases {
                    match c {
                        ScSpecUdtUnionCaseV0::VoidV0(c) => c.doc = StringM::default(),
                        ScSpecUdtUnionCaseV0::TupleV0(c) => c.doc = StringM::default(),
                    }
                }
            }
            ScSpecEntry::UdtEnumV0(e) => {
                e.doc = StringM::default();
                for c in &mut e.cases {
                    c.doc = StringM::default();
                }
            }
            ScSpecEntry::UdtErrorEnumV0(e) => {
                e.doc = StringM::default();
                for c in &mut e.cases {
                    c.doc = StringM::default();
                }
            }
            ScSpecEntry::EventV0(e) => {
                e.doc = StringM::default();
                for p in &mut e.params {
                    p.doc = StringM::default();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_flag_parses_with_tag_and_container_options() {
        let cmd = Cmd::try_parse_from([
            "build",
            "--image",
            "docker.io/stellar/stellar-cli:latest",
            "--meta",
            "field=value",
            "--engine",
            "docker",
            "--cpus",
            "2",
        ])
        .expect("--image with a tag ref and container options must parse");
        assert_eq!(
            cmd.image.as_deref(),
            Some("docker.io/stellar/stellar-cli:latest")
        );
        assert_eq!(
            cmd.build_args.meta,
            vec![("field".to_string(), "value".to_string())]
        );
        assert_eq!(cmd.run_args.cpus, Some(2));
    }

    #[test]
    fn image_defaults_to_none() {
        let cmd = Cmd::try_parse_from(["build"]).unwrap();
        assert!(cmd.image.is_none());
    }

    #[test]
    fn pull_requires_image() {
        let cmd = Cmd::try_parse_from([
            "build",
            "--image",
            "docker.io/stellar/stellar-cli:latest",
            "--pull",
        ])
        .expect("--pull with --image must parse");
        assert!(cmd.pull);

        // Without --image the flag is rejected rather than silently ignored.
        assert!(Cmd::try_parse_from(["build", "--pull"]).is_err());
    }

    #[test]
    fn reduce_spec_shortens_qualified_names() {
        use stellar_xdr::{ScSpecEntry, ScSpecUdtStructV0, VecM};

        // A spec with a single struct whose name is fully qualified.
        let entry = ScSpecEntry::UdtStructV0(ScSpecUdtStructV0 {
            doc: StringM::default(),
            lib: StringM::default(),
            name: "mycrate::mymod::MyType".to_string().try_into().unwrap(),
            fields: VecM::default(),
        });

        let entries = Cmd::reduce_spec(&Print::new(true), "pkg", "release", &[entry]).unwrap();

        assert_eq!(entries.len(), 1);
        let ScSpecEntry::UdtStructV0(s) = &entries[0] else {
            panic!("expected a struct entry, got {:?}", entries[0]);
        };
        assert_eq!(s.name.to_vec(), b"MyType".to_vec());
    }

    #[test]
    fn reduce_spec_undefined_name_suggests_lto() {
        use stellar_xdr::{
            ScSpecEntry, ScSpecTypeDef, ScSpecTypeUdt, ScSpecUdtStructFieldV0, ScSpecUdtStructV0,
        };

        // A struct with a field referring to a qualified type the spec does
        // not define.
        let entry = ScSpecEntry::UdtStructV0(ScSpecUdtStructV0 {
            doc: StringM::default(),
            lib: StringM::default(),
            name: "mycrate::MyType".to_string().try_into().unwrap(),
            fields: vec![ScSpecUdtStructFieldV0 {
                doc: StringM::default(),
                name: "f".to_string().try_into().unwrap(),
                type_: ScSpecTypeDef::Udt(ScSpecTypeUdt {
                    name: "mycrate::Missing".to_string().try_into().unwrap(),
                }),
            }]
            .try_into()
            .unwrap(),
        });

        let err = Cmd::reduce_spec(&Print::new(true), "pkg", "release", &[entry]).unwrap_err();

        let msg = err.to_string();
        assert!(msg.contains("mycrate::Missing"), "{msg}");
        assert!(msg.contains("[profile.release]"), "{msg}");
        assert!(msg.contains("lto"), "{msg}");
    }

    #[test]
    fn strip_spec_docs_clears_all_docs() {
        use stellar_xdr::{
            ScSpecEntry, ScSpecFunctionInputV0, ScSpecFunctionV0, ScSpecTypeDef,
            ScSpecUdtUnionCaseV0, ScSpecUdtUnionCaseVoidV0, ScSpecUdtUnionV0, VecM,
        };

        let doc: StringM<1024> = "doc".to_string().try_into().unwrap();
        let mut entries = vec![
            ScSpecEntry::FunctionV0(ScSpecFunctionV0 {
                doc: doc.clone(),
                name: "f".try_into().unwrap(),
                inputs: vec![ScSpecFunctionInputV0 {
                    doc: doc.clone(),
                    name: "a".try_into().unwrap(),
                    type_: ScSpecTypeDef::U32,
                }]
                .try_into()
                .unwrap(),
                outputs: VecM::default(),
            }),
            ScSpecEntry::UdtUnionV0(ScSpecUdtUnionV0 {
                doc: doc.clone(),
                lib: StringM::default(),
                name: "U".try_into().unwrap(),
                cases: vec![ScSpecUdtUnionCaseV0::VoidV0(ScSpecUdtUnionCaseVoidV0 {
                    doc: doc.clone(),
                    name: "A".try_into().unwrap(),
                })]
                .try_into()
                .unwrap(),
            }),
        ];

        strip_spec_docs(&mut entries);

        let ScSpecEntry::FunctionV0(f) = &entries[0] else {
            panic!()
        };
        assert!(f.doc.is_empty());
        assert!(f.inputs[0].doc.is_empty());
        let ScSpecEntry::UdtUnionV0(u) = &entries[1] else {
            panic!()
        };
        assert!(u.doc.is_empty());
        let ScSpecUdtUnionCaseV0::VoidV0(c) = &u.cases[0] else {
            panic!()
        };
        assert!(c.doc.is_empty());
    }

    #[test]
    fn serialize_command_shell_escapes_args_with_metacharacters() {
        let raw_arg = "--manifest-path=/path/to/contract;touch PWNED;#/Cargo.toml";
        let escaped_arg = shell_escape::escape(raw_arg.into()).into_owned();

        let mut cmd = Command::new("cargo");
        cmd.arg("rustc");
        cmd.arg(raw_arg);

        let output = serialize_command(&cmd);

        // The full escaped form of the argument must appear verbatim.
        assert!(
            output.contains(&escaped_arg),
            "expected escaped arg {escaped_arg:?} in output: {output}"
        );

        // Round-trip through shlex: the metacharacter-laden arg must parse back
        // as a single token equal to the original.
        let tokens = shlex::split(&output).expect("serialize_command output must be valid shell");
        assert!(
            tokens.iter().any(|t| t == raw_arg),
            "shlex round-trip failed: {raw_arg:?} not found as a single token in {tokens:?}"
        );
    }
}
