//! Windows has no `ls`, `grep` and the like. An interactive shell uses those of
//! Git for Windows, and says where to get them when there are none.
use crate::{Fault, Shell, platform, word};
use std::{
    fs::File,
    io::IsTerminal,
    sync::{Arc, atomic::Ordering},
};

/// The usual ones of those that Git for Windows has and Windows has not.
const TOOLS: &[&str] = &[
    "awk",
    "base64",
    "basename",
    "bash",
    "cat",
    "chmod",
    "clear",
    "cp",
    "cut",
    "date",
    "dd",
    "df",
    "diff",
    "dirname",
    "du",
    "egrep",
    "env",
    "fgrep",
    "file",
    "gawk",
    "grep",
    "gunzip",
    "gzip",
    "head",
    "id",
    "less",
    "ln",
    "ls",
    "md5sum",
    "mkdir",
    "mktemp",
    "mv",
    "nano",
    "od",
    "paste",
    "patch",
    "perl",
    "ps",
    "readlink",
    "realpath",
    "rm",
    "rmdir",
    "sed",
    "seq",
    "sh",
    "sha256sum",
    "sleep",
    "split",
    "stat",
    "tail",
    "tee",
    "touch",
    "tr",
    "uname",
    "uniq",
    "unzip",
    "vi",
    "vim",
    "wc",
    "xargs",
    "yes",
];

const WHERE: &str = "zeta: Git for Windows (https://gitforwindows.org) has ls, grep and more. \
                     A new window finds them if git is on PATH.";

impl Shell<'_> {
    /// Before the startup files of an interactive shell, which can use the
    /// tools then and take the entry out of the path again.
    pub(super) fn use_unix_tools(&mut self) {
        let off = self.environment.get("ZETA_NO_GIT_TOOLS");
        if off.is_some_and(|value| value == "1") {
            return;
        }
        self.tools_untold = Some(Arc::new(true.into()));
        if let Some(path) = platform::path_with_tools(&self.environment) {
            self.environment.set("PATH", &path);
        }
    }

    /// What to add to the message of `fault`, once in a session and only where
    /// a person can read it: the name of a tool was not found, and there is no
    /// Git for Windows to take it from.
    pub(super) fn where_tools_are(&self, fault: &Fault, output: &File) -> Option<&'static str> {
        let untold = self.tools_untold.as_ref()?;
        let name = fault.message.strip_prefix(word::NOT_FOUND)?;
        (TOOLS.contains(&name)
            && output.is_terminal()
            && platform::tools_of_git(&self.environment).is_none()
            && untold.swap(false, Ordering::Relaxed))
        .then_some(WHERE)
    }
}
