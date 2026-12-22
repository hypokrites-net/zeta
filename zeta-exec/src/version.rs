//! The one public build string (T206, D81, D82).
//!
//! `MAJOR.MINOR.SUB.REVISION`: even SUB is releasable, odd SUB is development.
//! Cargo's package version stays three-field semver. Compatibility parameters
//! name the zsh release zeta follows and do not read this string.

/// Development build while 1.0 is open. SUB is odd.
pub const PUBLIC_BUILD: &str = "0.1.1.0";

/// The zsh release zeta follows, for plugins and scripts. Not the public build.
pub const ZSH_VERSION: &str = "5.9.3";
/// What `git describe --tags --long` gives for the release.
pub const ZSH_PATCHLEVEL: &str = "zsh-5.9.3-0-gb028730";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReleaseClass {
    Releasable,
    Development,
}

/// Parity policy for one `MAJOR.MINOR.SUB.REVISION` string.
pub fn release_class(build: &str) -> Option<ReleaseClass> {
    let mut parts = build.split('.');
    let _major = parts.next()?.parse::<u64>().ok()?;
    let _minor = parts.next()?.parse::<u64>().ok()?;
    let sub = parts.next()?.parse::<u64>().ok()?;
    let _revision = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    if sub % 2 == 0 {
        Some(ReleaseClass::Releasable)
    } else {
        Some(ReleaseClass::Development)
    }
}

/// Parity policy for [`PUBLIC_BUILD`].
pub fn parity_policy() -> ReleaseClass {
    release_class(PUBLIC_BUILD).expect("PUBLIC_BUILD must be MAJOR.MINOR.SUB.REVISION")
}

pub fn parity_label(class: ReleaseClass) -> &'static str {
    match class {
        ReleaseClass::Releasable => "releasable",
        ReleaseClass::Development => "development",
    }
}

/// Compile-cache identity uses the public build, not `CARGO_PKG_VERSION`.
pub(crate) fn cache_build_stamp() -> &'static str {
    PUBLIC_BUILD
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parity_policy_reads_the_public_build() {
        assert_eq!(PUBLIC_BUILD, "0.1.1.0");
        assert_eq!(parity_policy(), ReleaseClass::Development);
        assert_eq!(parity_label(parity_policy()), "development");
        assert_eq!(release_class(PUBLIC_BUILD), Some(parity_policy()));
        assert_eq!(release_class("1.0.0.1"), Some(ReleaseClass::Releasable));
        assert_eq!(release_class("1.0.2.9"), Some(ReleaseClass::Releasable));
        assert_eq!(release_class("1.0.1.0"), Some(ReleaseClass::Development));
        assert_eq!(release_class("1.0.3.4"), Some(ReleaseClass::Development));
        assert_eq!(release_class("0.1.0"), None);
        assert_eq!(release_class("1.0.0.1.2"), None);
        assert_eq!(release_class("1.0.x.0"), None);
        assert_ne!(PUBLIC_BUILD, env!("CARGO_PKG_VERSION"));
        assert_eq!(ZSH_VERSION, "5.9.3");
        assert_eq!(ZSH_PATCHLEVEL, "zsh-5.9.3-0-gb028730");
    }

    #[test]
    fn cache_stamp_is_the_public_build() {
        assert_eq!(cache_build_stamp(), PUBLIC_BUILD);
        assert_ne!(cache_build_stamp(), env!("CARGO_PKG_VERSION"));
    }
}
