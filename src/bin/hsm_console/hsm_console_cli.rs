use clap::{ArgGroup, Parser};

#[derive(Parser, Debug)]
#[command(name = "hsm-console")]
#[command(group(
    ArgGroup::new("exit_mode")
        .args([
            "migrate_only",
            "config_check",
            "dump_composition",
            "dump_profile",
            "profile_diff",
        ])
        .multiple(false)
))]
pub(crate) struct Args {
    /// HTTP listen port (`-p` / `--port`).
    #[arg(short = 'p', long = "port", default_value = "3847")]
    pub(crate) listen_port: u16,
    #[arg(long = "host", default_value = "127.0.0.1")]
    pub(crate) bind_host: String,
    /// HSM-II home directory override. Takes precedence over `HSMII_HOME` and `--profile`.
    #[arg(short = 'c', long = "config", value_name = "HSMII_HOME")]
    pub(crate) config: Option<std::path::PathBuf>,
    /// HSMII profile (`~/.hsmii/profiles/<name>/`).
    #[arg(short = 'R', long = "profile", visible_alias = "hsm-profile")]
    pub(crate) hsm_profile: Option<String>,
    /// Apply Company OS migrations and exit without starting HTTP or background workers.
    #[arg(long = "migrate-only")]
    pub(crate) migrate_only: bool,
    /// Print the resolved configuration contract (which env files are read, and
    /// which declared variables they supply) and exit. Values are never printed.
    #[arg(long = "config-check")]
    pub(crate) config_check: bool,
    /// Print the exact redacted runtime composition and its content digest,
    /// then exit without starting the Company OS server.
    #[arg(long = "dump-composition")]
    pub(crate) dump_composition: bool,
    /// Print the layered redacted profile and optional composition diff, then exit.
    #[arg(long = "dump-profile")]
    pub(crate) dump_profile: bool,
    /// Diff a redacted composition JSON file against the current composition.
    /// The file is validated as a diagnostic document; it cannot activate a profile.
    #[arg(long = "profile-diff", value_name = "JSON_PATH")]
    pub(crate) profile_diff: Option<std::path::PathBuf>,
}

#[cfg(test)]
mod tests {
    use super::Args;
    use clap::{error::ErrorKind, CommandFactory, Parser};

    #[test]
    fn config_help_describes_the_hsmii_home_override() {
        let help = Args::command().render_long_help().to_string();

        assert!(
            help.contains("HSM-II home directory override"),
            "unexpected help output:\n{help}"
        );
    }

    #[test]
    fn exit_modes_are_pairwise_mutually_exclusive() {
        let exit_modes = [
            vec!["--migrate-only"],
            vec!["--config-check"],
            vec!["--dump-composition"],
            vec!["--dump-profile"],
            vec!["--profile-diff", "baseline.json"],
        ];

        for (left_index, left) in exit_modes.iter().enumerate() {
            for right in exit_modes.iter().skip(left_index + 1) {
                let argv = std::iter::once("hsm-console")
                    .chain(left.iter().copied())
                    .chain(right.iter().copied());
                let error = Args::try_parse_from(argv).expect_err("exit modes should conflict");

                assert_eq!(error.kind(), ErrorKind::ArgumentConflict);
            }
        }
    }

    #[test]
    fn profile_long_names_are_compatible() {
        let canonical = Args::try_parse_from(["hsm-console", "--profile", "staging"])
            .expect("--profile should be accepted");
        let legacy = Args::try_parse_from(["hsm-console", "--hsm-profile", "staging"])
            .expect("--hsm-profile should remain accepted");
        let help = Args::command().render_long_help().to_string();

        assert_eq!(canonical.hsm_profile, legacy.hsm_profile);
        assert_eq!(canonical.hsm_profile.as_deref(), Some("staging"));
        assert!(help.contains("-R, --profile <HSM_PROFILE>"));
        assert!(help.contains("[aliases: --hsm-profile]"));
    }
}
