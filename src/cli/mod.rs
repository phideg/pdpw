//! Command-line parsing.
//!
//! The CLI only resolves the store path; open behaviour (read-only, edit
//! mode, passphrase prompt) lives in the app.

use std::path::PathBuf;

use clap::Parser;

use crate::storage::{self, PathError, StorePath};

/// pdpw: a password store editor over an encrypted `.pdpw` file.
#[derive(Debug, Parser, PartialEq, Eq)]
#[command(name = "pdpw", version, about)]
pub struct Cli {
    /// The `.pdpw` file to open.
    ///
    /// Without it pdpw uses the first existing of `~/.pdpw/default.pdpw` and
    /// `./default.pdpw`, and creates `~/.pdpw/default.pdpw` if neither
    /// exists.
    #[arg(value_name = "FILE")]
    pub file: Option<PathBuf>,

    /// Do not clear the OS clipboard on exit.
    #[arg(long)]
    pub skip_clipboard_cleanup: bool,
}

impl Cli {
    /// Parse the process arguments; exits with a usage error on malformed
    /// input.
    #[must_use]
    pub fn parse_args() -> Self {
        Self::parse()
    }

    /// Resolve the CLI into a validated store path.
    ///
    /// An explicit file is used as-is. Without one, the first location of
    /// [`storage::default_store_candidates`] that exists wins; if none exists
    /// the preferred default (`~/.pdpw/default.pdpw`) is returned and gets
    /// created on unlock.
    pub fn store_path(&self) -> Result<StorePath, PathError> {
        if self.file.is_some() {
            return storage::resolve_store_path(self.file.as_deref());
        }
        let home = storage::user_home();
        let cwd = std::env::current_dir().unwrap_or_default();
        Ok(storage::pick_default_store(home.as_deref(), &cwd))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn parses_file_argument() {
        let cli = Cli::parse_from(["pdpw", "secrets.pdpw"]);
        assert_eq!(cli.file, Some(PathBuf::from("secrets.pdpw")));
        assert_eq!(
            cli.store_path().expect("valid").as_path(),
            Path::new("secrets.pdpw")
        );
    }

    #[test]
    fn defaults_to_home_store_when_nothing_exists() {
        let cli = Cli::parse_from(["pdpw"]);
        assert_eq!(cli.file, None);
        // The test process has no `~/.pdpw/default.pdpw` (or if it does, it is
        // the expected answer anyway); in either case the path is one of the
        // candidates.
        let resolved = cli.store_path().expect("valid");
        assert!(
            storage::default_store_candidates().contains(&resolved),
            "unexpected store path {}",
            resolved.as_path().display()
        );
    }

    #[test]
    fn parses_skip_clipboard_cleanup_flag() {
        let cli = Cli::parse_from(["pdpw", "--skip-clipboard-cleanup", "secrets.pdpw"]);
        assert!(cli.skip_clipboard_cleanup);
        assert_eq!(cli.file, Some(PathBuf::from("secrets.pdpw")));
        let cli = Cli::parse_from(["pdpw"]);
        assert!(!cli.skip_clipboard_cleanup);
    }

    #[test]
    fn rejects_non_pdpw_path() {
        let cli = Cli::parse_from(["pdpw", "notes.txt"]);
        assert!(cli.store_path().is_err());
    }
}
