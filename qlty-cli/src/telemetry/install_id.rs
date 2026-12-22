use std::fs;
use std::io::{ErrorKind, Write};
use std::path::Path;

use anyhow::{Context, Result};
use tempfile::NamedTempFile;
use uuid::Uuid;

const FILE_NAME: &str = "install_id";

/// A random ID saved in `directory`, so one machine's runs can be counted once. It is made
/// from nothing about the machine or the person.
///
/// A discarded container gets a new ID each time, and containers can share one saved in their
/// image. Whoever counts machines leaves out IDs seen on a single day. Guessing the environment
/// here would silently drop laptops that look like containers or CI.
pub fn install_id(directory: &Path) -> Result<Uuid> {
    match read(directory) {
        Ok(id) => Ok(id),
        Err(error) if is_missing(&error) => create(directory),
        Err(error) => Err(error),
    }
}

fn read(directory: &Path) -> Result<Uuid> {
    let path = directory.join(FILE_NAME);
    let contents = fs::read_to_string(&path)?;
    Uuid::parse_str(contents.trim()).with_context(|| format!("{} isn't a UUID", path.display()))
}

fn is_missing(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<std::io::Error>()
        .is_some_and(|error| error.kind() == ErrorKind::NotFound)
}

fn create(directory: &Path) -> Result<Uuid> {
    fs::create_dir_all(directory)?;
    let mut file = NamedTempFile::new_in(directory)?;
    write!(file, "{}", Uuid::new_v4())?;
    make_readable_by_everyone(&file)?;

    // Another command can create the ID at the same time. The first one wins, so this reads
    // back whichever ID was saved.
    if let Err(error) = file.persist_noclobber(directory.join(FILE_NAME)) {
        if error.error.kind() != ErrorKind::AlreadyExists {
            return Err(error.error.into());
        }
    }

    read(directory)
}

// Temporary files are readable only by their owner, so an ID created under sudo couldn't be
// read by the person's own account.
#[cfg(unix)]
fn make_readable_by_everyone(file: &NamedTempFile) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    Ok(file
        .as_file()
        .set_permissions(fs::Permissions::from_mode(0o644))?)
}

#[cfg(not(unix))]
fn make_readable_by_everyone(_file: &NamedTempFile) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod test {
    use super::*;
    use std::collections::HashSet;
    use tempfile::tempdir;

    #[test]
    fn keeps_the_same_id() {
        let home = tempdir().unwrap();
        let directory = home.path().join(".qlty");

        assert_eq!(
            install_id(&directory).unwrap(),
            install_id(&directory).unwrap()
        );
    }

    #[test]
    fn differs_between_machines() {
        let (first, second) = (tempdir().unwrap(), tempdir().unwrap());

        assert_ne!(
            install_id(first.path()).unwrap(),
            install_id(second.path()).unwrap()
        );
    }

    #[test]
    fn commands_that_start_together_get_one_id() {
        let directory = tempdir().unwrap();

        let ids: HashSet<Uuid> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8)
                .map(|_| scope.spawn(|| install_id(directory.path()).unwrap()))
                .collect();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });

        assert_eq!(ids.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn other_accounts_can_read_the_id() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempdir().unwrap();

        install_id(directory.path()).unwrap();

        let metadata = fs::metadata(directory.path().join(FILE_NAME)).unwrap();
        assert_eq!(metadata.permissions().mode() & 0o777, 0o644);
    }

    #[test]
    fn leaves_a_damaged_file_alone() {
        let directory = tempdir().unwrap();
        fs::write(directory.path().join(FILE_NAME), "damaged").unwrap();

        assert!(install_id(directory.path()).is_err());
    }
}
