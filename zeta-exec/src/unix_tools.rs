//! Windows has no `ls`, `grep` and the like. An interactive shell uses those of
//! Git for Windows, and says where to get them when there are none.
use crate::{Fault, Shell, platform, word};
use std::{
    env,
    ffi::OsString,
    fs::File,
    io::IsTerminal,
    sync::{Arc, atomic::Ordering},
    thread,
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
                     If a new window does not find them, add its usr\\bin to PATH.";

/// A search for the tools on the path that the shell got. It goes on beside the
/// rest of the start, which would wait for the disk otherwise.
pub(super) struct Search(Option<thread::JoinHandle<Option<OsString>>>);

impl Search {
    /// None when the user has switched it off.
    pub(super) fn start() -> Option<Self> {
        if env::var_os("ZETA_NO_GIT_TOOLS").is_some_and(|value| value == "1") {
            return None;
        }
        let search = thread::Builder::new()
            .name("zeta-unix-tools".into())
            .spawn(|| {
                let mut environment = platform::Environment::default();
                for name in ["PATH", "PATHEXT"] {
                    if let Some(value) = env::var_os(name) {
                        environment.set(name, &value);
                    }
                }
                platform::path_with_tools(&environment)
            });
        Some(Self(search.ok()))
    }
}

impl Shell<'_> {
    /// Before the startup files of an interactive shell, which can use the
    /// tools then and take the entry out of the path again.
    pub(super) fn use_unix_tools(&mut self, search: Search) {
        self.tools_untold = Some(Arc::new(true.into()));
        let path = search.0.and_then(|search| search.join().ok()?);
        if let Some(path) = path {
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
