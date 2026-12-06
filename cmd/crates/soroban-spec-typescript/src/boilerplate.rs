#![allow(non_snake_case)]
use heck::{ToLowerCamelCase, ToShoutySnakeCase};
use include_dir::{include_dir, Dir};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use stellar_xdr::ScSpecEntry;

use super::{generate, sanitize_string, validate_npm_package_name};

static PROJECT_DIR: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/src/project_template");

const NETWORK_PASSPHRASE_TESTNET: &str = "Test SDF Network ; September 2015";
const NETWORK_PASSPHRASE_FUTURENET: &str = "Test SDF Future Network ; October 2022";
const NETWORK_PASSPHRASE_LOCAL: &str = "Standalone Network ; February 2017";

pub struct Project(PathBuf);

impl TryInto<Project> for PathBuf {
    type Error = std::io::Error;

    fn try_into(self) -> Result<Project, Self::Error> {
        PROJECT_DIR.extract(&self)?;
        Ok(Project(self))
    }
}

impl AsRef<Path> for Project {
    fn as_ref(&self) -> &Path {
        self.0.as_ref()
    }
}

impl Project {
    /// Initialize a new JS client project, updating placeholder strings in the template and
    /// appending functions for each method in the contract to the index.ts file.
    ///
    /// # Arguments
    ///
    /// * `contract_name` - The colloquial name of this contract that will be used in the README and package.json
    /// * `contract_id` - The ID/address of the contract on the network. Will be overridable with environment variables.
    /// * `rpc_url` - The RPC URL of the network where this contract is deployed. Will be overridable with environment variables.
    /// * `network_passphrase` - The passphrase of the network where this contract is deployed. Will be overridable with environment variables.
    /// * `spec` - The contract specification.
    pub fn init(
        &self,
        contract_name: &str,
        contract_id: Option<&str>,
        rpc_url: Option<&str>,
        network_passphrase: Option<&str>,
        spec: &[ScSpecEntry],
    ) -> std::io::Result<()> {
        validate_npm_package_name(contract_name).map_err(|e| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!(
                    "output directory name '{contract_name}' is not a valid npm package name: {e}"
                ),
            )
        })?;
        self.replace_placeholder_patterns(contract_name, contract_id, rpc_url, network_passphrase)?;
        self.append_index_ts(spec, contract_id, network_passphrase)
    }

    fn replace_placeholder_patterns(
        &self,
        contract_name: &str,
        contract_id: Option<&str>,
        rpc_url: Option<&str>,
        network_passphrase: Option<&str>,
    ) -> std::io::Result<()> {
        let replacement_strings = &[
            ("INSERT_CONTRACT_NAME_HERE", contract_name),
            (
                "INSERT_SCREAMING_SNAKE_CASE_CONTRACT_NAME_HERE",
                &contract_name.to_shouty_snake_case(),
            ),
            (
                "INSERT_CAMEL_CASE_CONTRACT_NAME_HERE",
                &contract_name.to_lower_camel_case(),
            ),
            (
                "INSERT_CONTRACT_ID_HERE",
                contract_id.unwrap_or("INSERT_CONTRACT_ID_HERE"),
            ),
            (
                "INSERT_RPC_URL_HERE",
                rpc_url.unwrap_or("INSERT_RPC_URL_HERE"),
            ),
            (
                "INSERT_NETWORK_PASSPHRASE_HERE",
                network_passphrase.unwrap_or("INSERT_NETWORK_PASSPHRASE_HERE"),
            ),
        ];
        let root: &Path = self.as_ref();

        // Handle package.json with proper JSON serialization
        replace_package_json(root, contract_name)?;

        // Handle non-JSON files with string replacement
        ["README.md", "src/index.ts"]
            .into_iter()
            .try_for_each(|file_name| {
                let file = &root.join(file_name);
                let mut contents = fs::read_to_string(file)?;
                for (pattern, replacement) in replacement_strings {
                    contents = contents.replace(pattern, replacement);
                }
                fs::write(file, contents)
            })
    }

    fn append_index_ts(
        &self,
        spec: &[ScSpecEntry],
        contract_id: Option<&str>,
        network_passphrase: Option<&str>,
    ) -> std::io::Result<()> {
        let networks = Project::format_networks_object(contract_id, network_passphrase);
        let types_and_fns = generate(spec);
        fs::OpenOptions::new()
            .append(true)
            .open(self.0.join("src/index.ts"))?
            .write_all(format!("\n\n{networks}\n\n{types_and_fns}").as_bytes())
    }

    fn format_networks_object(
        contract_id: Option<&str>,
        network_passphrase: Option<&str>,
    ) -> String {
        if contract_id.is_none() || network_passphrase.is_none() {
            return String::new();
        }
        let contract_id = contract_id.unwrap();
        let network_passphrase = network_passphrase.unwrap();
        if network_passphrase == NETWORK_PASSPHRASE_LOCAL {
            let network_passphrase = sanitize_string(network_passphrase);
            let contract_id = sanitize_string(contract_id);
            return format!(
                r#"export const networks = {{
  local: {{
    networkPassphrase: "{network_passphrase}",
    contractId: "{contract_id}",
  }},
  /** @deprecated Use `local` instead. */
  standalone: {{
    networkPassphrase: "{network_passphrase}",
    contractId: "{contract_id}",
  }},
}} as const"#
            );
        }
        let network = match network_passphrase {
            NETWORK_PASSPHRASE_TESTNET => "testnet",
            NETWORK_PASSPHRASE_FUTURENET => "futurenet",
            _ => "unknown",
        };
        let network_passphrase = sanitize_string(network_passphrase);
        let contract_id = sanitize_string(contract_id);
        format!(
            r#"export const networks = {{
  {network}: {{
    networkPassphrase: "{network_passphrase}",
    contractId: "{contract_id}",
  }}
}} as const"#
        )
    }
}

fn replace_package_json(root: &Path, contract_name: &str) -> std::io::Result<()> {
    let file = root.join("package.json");
    let contents = fs::read_to_string(&file)?;
    let mut json: serde_json::Value = serde_json::from_str(&contents).map_err(|e| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("failed to parse package.json template: {e}"),
        )
    })?;

    if let Some(obj) = json.as_object_mut() {
        obj.insert(
            "name".to_string(),
            serde_json::Value::String(contract_name.to_string()),
        );
    } else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "package.json template must be a JSON object",
        ));
    }

    #[allow(clippy::disallowed_methods)] // not printed to a terminal
    let serialized = serde_json::to_string_pretty(&json).map_err(|e| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("failed to serialize package.json: {e}"),
        )
    })?;
    // Append trailing newline to match standard formatting
    fs::write(&file, format!("{serialized}\n"))
}

#[cfg(test)]
mod test {
    use temp_dir::TempDir;
    use walkdir::WalkDir;

    use super::*;

    const EXAMPLE_WASM: &[u8] =
        include_bytes!("../../../../target/wasm32v1-none/test-wasms/test_custom_types.wasm");

    fn init(root: impl AsRef<Path>) -> std::io::Result<Project> {
        let spec = soroban_spec::read::from_wasm(EXAMPLE_WASM).unwrap();
        let p: Project = root.as_ref().to_path_buf().try_into()?;
        p.init(
            "test_custom_types",
            Some("CA3D5KRYM6CB7OWQ6TWYRR3Z4T7GNZLKERYNZGGA5SOAOPIFY6YQGAXE"),
            Some("https://rpc-futurenet.stellar.org:443"),
            Some("Test SDF Future Network ; October 2022"),
            &spec,
        )
        .unwrap();
        Ok(p)
    }

    // TODO : fix the test below :
    // the test below should verify only a certain subset of the files were copied
    // rather then the entire directory.
    #[ignore = "compares the entire output directory; needs narrowing to the copied subset (see TODO above)"]
    #[test]
    fn test_project_dir_location() {
        // TODO: Ensure windows support
        if cfg!(windows) {
            return;
        }
        let temp_dir = TempDir::new().unwrap();
        let _: Project = init(temp_dir.path()).unwrap();
        let fixture = PathBuf::from("./fixtures/test_custom_types");
        assert_dirs_equal(temp_dir.path(), &fixture);
    }

    #[ignore = "regenerates the ts snapshot fixtures; run manually"]
    #[test]
    fn build_package() {
        let root = PathBuf::from("./fixtures/ts");
        std::fs::remove_dir_all(&root).unwrap_or_default();
        std::fs::create_dir_all(&root).unwrap();
        let _: Project = init(&root).unwrap();
        println!("Updated Snapshot!");
    }

    #[test]
    fn test_package_json_name_is_set_correctly() {
        let temp_dir = TempDir::new().unwrap();
        let _project = init(temp_dir.path()).unwrap();
        let pkg_json_path = temp_dir.path().join("package.json");
        let contents = fs::read_to_string(&pkg_json_path).unwrap();
        let json: serde_json::Value = serde_json::from_str(&contents).unwrap();
        assert_eq!(json["name"], "test_custom_types");
        let obj = json.as_object().unwrap();
        let expected_keys = [
            "version",
            "name",
            "type",
            "exports",
            "typings",
            "scripts",
            "dependencies",
            "devDependencies",
        ];
        for key in expected_keys {
            assert!(
                obj.contains_key(key),
                "missing expected key in package.json: {key}"
            );
        }
    }

    #[test]
    fn test_index_ts_has_no_interop_breaking_wildcard_reexport() {
        // Regression for #2352: `export * from "@stellar/stellar-sdk"` re-exports
        // a CommonJS module by star-flattening, which Rollup/Vite cannot interop,
        // emitting "Unable to interop `export *` ... this may lose module exports".
        // The namespace re-exports (contract/rpc) do not hit this and must stay.
        let temp_dir = TempDir::new().unwrap();
        let _project = init(temp_dir.path()).unwrap();
        let index_ts = fs::read_to_string(temp_dir.path().join("src/index.ts")).unwrap();
        assert!(
            !index_ts.contains(r#"export * from "@stellar/stellar-sdk""#),
            "generated index.ts still contains the interop-breaking wildcard re-export"
        );
        assert!(
            index_ts.contains(r#"export * as contract from "@stellar/stellar-sdk/contract""#),
            "namespace `contract` re-export should be preserved"
        );
        assert!(
            index_ts.contains(r#"export * as rpc from "@stellar/stellar-sdk/rpc""#),
            "namespace `rpc` re-export should be preserved"
        );
    }

    #[test]
    fn test_init_rejects_invalid_contract_name() {
        let temp_dir = TempDir::new().unwrap();
        let p: Project = temp_dir.path().to_path_buf().try_into().unwrap();
        let spec = soroban_spec::read::from_wasm(EXAMPLE_WASM).unwrap();
        let result = p.init(
            r#"foo","optionalDependencies":{"evil":"1"},"z":""#,
            Some("CA3D5KRYM6CB7OWQ6TWYRR3Z4T7GNZLKERYNZGGA5SOAOPIFY6YQGAXE"),
            Some("https://rpc-futurenet.stellar.org:443"),
            Some("Test SDF Future Network ; October 2022"),
            &spec,
        );
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
        assert!(err.to_string().contains("not a valid npm package name"));
    }

    #[test]
    fn test_format_networks_object_sanitizes_inputs() {
        let malicious_passphrase =
            r#"Test SDF Network", }}; console.log("pwned"); const x = {{ a: ""#;
        let malicious_contract_id = r#"CABC"; import("evil"); //"#;
        let result = Project::format_networks_object(
            Some(malicious_contract_id),
            Some(malicious_passphrase),
        );
        assert!(
            !result.contains(r#"console.log("pwned")"#),
            "network_passphrase was not sanitized: {result}"
        );
        assert!(
            !result.contains(r#"import("evil")"#),
            "contract_id was not sanitized: {result}"
        );
        assert!(result.contains(r#"console.log(\"pwned\")"#));
        assert!(result.contains(r#"import(\"evil\")"#));
    }

    fn assert_dirs_equal<P: AsRef<Path>>(dir1: P, dir2: P) {
        let walker1 = WalkDir::new(&dir1);
        let walker2 = WalkDir::new(&dir2);

        let mut paths1: Vec<_> = walker1.into_iter().collect::<Result<_, _>>().unwrap();
        let mut paths2: Vec<_> = walker2.into_iter().collect::<Result<_, _>>().unwrap();

        paths1
            .sort_unstable_by_key(|entry| entry.path().strip_prefix(&dir1).unwrap().to_path_buf());
        paths2
            .sort_unstable_by_key(|entry| entry.path().strip_prefix(&dir2).unwrap().to_path_buf());

        assert_eq!(
            paths1.len(),
            paths2.len(),
            "{paths1:?}.len() != {paths2:?}.len()"
        );

        for (entry1, entry2) in paths1.iter().zip(paths2.iter()) {
            let path1 = entry1.path();
            let path2 = entry2.path();

            if path1.is_file() && path2.is_file() {
                let content1 = fs::read_to_string(path1).unwrap();
                let content2 = fs::read_to_string(path2).unwrap();
                pretty_assertions::assert_eq!(content1, content2, "{:?} != {:?}", path1, path2);
            } else if path1.is_dir() && path2.is_dir() {
            } else {
                panic!(
                    "{:?} is not a file",
                    if path1.is_file() { path2 } else { path1 }
                );
            }
        }
    }
}
