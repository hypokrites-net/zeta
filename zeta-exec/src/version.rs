//! The names and numbers zeta gives itself, and those of the zsh it follows.

/// zeta's release: `$ZETA_VERSION`, `zeta --version` and the stamp of the
/// compile cache: MAJOR.MINOR.SUB.REVISION and `a` for an alpha. An odd SUB is
/// development, an even one a release; REVISION counts the builds. Cargo writes
/// the same build as `1.0.1-alpha.5`.
pub const PUBLIC_BUILD: &str = "1.0.1.6a";

/// The zsh release zeta follows, for plugins and scripts. Not zeta's own.
pub const ZSH_VERSION: &str = "5.9.3";
/// What `git describe --tags --long` gives for the release.
pub const ZSH_PATCHLEVEL: &str = "zsh-5.9.3-0-gb028730";

/// Compiled files are kept per release: another release does not read them.
pub(crate) fn cache_build_stamp() -> &'static str {
    PUBLIC_BUILD
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_release_is_the_one_cargo_has() {
        // Cargo knows three numbers: the letter and REVISION stand behind them.
        let cargo = env!("CARGO_PKG_VERSION");
        let shown = match cargo.split_once("-alpha.") {
            Some((number, revision)) => format!("{number}.{revision}a"),
            None => cargo.replace("-alpha", "a"),
        };
        assert_eq!(PUBLIC_BUILD, shown);
        assert_eq!(cache_build_stamp(), PUBLIC_BUILD);
    }
}
