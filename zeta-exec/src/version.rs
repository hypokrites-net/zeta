//! The names and numbers zeta gives itself, and those of the zsh it follows.

/// zeta's release: `$ZETA_VERSION`, `zeta --version` and the stamp of the
/// compile cache. Cargo writes the same release as `1.0.0-alpha`.
pub const PUBLIC_BUILD: &str = "1.0.0a";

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
        // `a` behind the number is an alpha release, which Cargo spells out.
        let cargo = match PUBLIC_BUILD.strip_suffix('a') {
            Some(number) => format!("{number}-alpha"),
            None => PUBLIC_BUILD.to_owned(),
        };
        assert_eq!(cargo, env!("CARGO_PKG_VERSION"));
        assert_eq!(PUBLIC_BUILD, "1.0.0a");
        assert_eq!(cache_build_stamp(), PUBLIC_BUILD);
    }
}
