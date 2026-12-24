// SPDX-License-Identifier: BSD-3-Clause
use super::{Context, Shell};

impl Context {
    pub(super) fn command_position(&self, source: Option<char>) -> bool {
        (source == Some('c') || source.is_none() && self.current == 0)
            && self.redirect.is_none()
            && self.array.is_none()
            && !self.prefix.contains(['/', '\\'])
    }

    fn matches_command(&self, name: &str) -> bool {
        if cfg!(windows) {
            name.get(..self.prefix.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(&self.prefix))
                && name
                    .get(name.len().saturating_sub(self.suffix.len())..)
                    .is_some_and(|tail| tail.eq_ignore_ascii_case(&self.suffix))
        } else {
            name.starts_with(&self.prefix) && name.ends_with(&self.suffix)
        }
    }
}

impl Shell<'_> {
    pub(super) fn external_commands(
        &self,
        ctx: &Context,
        mut keep: impl FnMut(String) -> Option<()>,
    ) -> Option<()> {
        // PATH indexing applies HASH_EXECUTABLES_ONLY. Explicit hashes need
        // neither a runnable extension nor a file that exists yet.
        let paths = self.command_paths();
        for key in paths.keys() {
            let Ok(name) = std::str::from_utf8(key) else {
                continue;
            };
            if !ctx.matches_command(name) {
                continue;
            }
            // Windows indexes runnable files under their stems too. Prefer
            // that spelling until the user starts typing the extension.
            #[cfg(windows)]
            if let Some((stem, _)) = name.rsplit_once('.')
                && ctx.matches_command(stem)
                && paths.get(stem.as_bytes()) == paths.get(key)
            {
                continue;
            }
            keep(name.to_owned())?;
        }
        Some(())
    }
}
