use std::{fs, io::ErrorKind};

use crate::config::{data, locator};

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error(transparent)]
    Config(#[from] locator::Error),
    #[error(transparent)]
    Data(#[from] data::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

#[derive(Debug, clap::Parser, Clone)]
#[group(skip)]
pub struct Cmd {}

impl Cmd {
    pub fn run(&self) -> Result<(), Error> {
        let project = data::project_dir()?;
        let mut roots = vec![project.data_dir(), project.data_local_dir()];
        roots.dedup();
        // Only the CLI's own entries: the data dir may be a shared directory.
        for root in roots {
            for entry in data::DATA_ENTRIES {
                let path = root.join(entry);
                let result = match fs::symlink_metadata(&path) {
                    Ok(meta) if meta.is_dir() => fs::remove_dir_all(&path),
                    Ok(_) => fs::remove_file(&path),
                    Err(err) => Err(err),
                };
                match result {
                    Err(err) if err.kind() == ErrorKind::NotFound => (),
                    r => r?,
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::with_env_set;
    use serial_test::serial;

    #[test]
    #[serial]
    fn clean_only_removes_cli_entries() {
        let t = assert_fs::TempDir::new().unwrap();
        let other_dir = t.path().join("other-tool");
        let other_file = t.path().join("notes.txt");
        fs::create_dir(&other_dir).unwrap();
        fs::write(&other_file, "").unwrap();
        for entry in data::DATA_ENTRIES {
            let path = t.path().join(entry);
            if path.extension().is_some() {
                fs::write(&path, "").unwrap();
            } else {
                fs::create_dir(&path).unwrap();
                fs::write(path.join("item"), "").unwrap();
            }
        }

        with_env_set("STELLAR_DATA_HOME", t.path(), || Cmd {}.run().unwrap());

        assert!(other_dir.is_dir());
        assert!(other_file.is_file());
        for entry in data::DATA_ENTRIES {
            assert!(!t.path().join(entry).exists(), "{entry} was not removed");
        }
    }
}
