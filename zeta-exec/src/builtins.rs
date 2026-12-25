// Core builtins follow zsh Src/builtin.c. Paul Falstad's notice applies.
// See THIRD-PARTY-NOTICES.md.
use super::*;
use open_file::descriptor_number;
#[cfg(unix)]
use open_file::standard_descriptor;
use params::Numeric;
#[cfg(unix)]
use std::path::Path;
use std::{
    fs::{File, Metadata},
    io::Read,
};

enum ConditionFile<'a> {
    Path(PathBuf),
    Descriptor(&'a File),
    Missing,
}

impl ConditionFile<'_> {
    fn metadata(&self) -> Option<Metadata> {
        match self {
            Self::Path(path) => path.metadata().ok(),
            Self::Descriptor(file) => file.metadata().ok(),
            Self::Missing => None,
        }
    }

    #[cfg(unix)]
    fn access_path(&self) -> Option<std::borrow::Cow<'_, Path>> {
        use std::{borrow::Cow, os::fd::AsRawFd};
        match self {
            Self::Path(path) => Some(Cow::Borrowed(path)),
            Self::Descriptor(file) => {
                // The kernel checks permissions on the open file, even after unlink.
                Some(Cow::Owned(PathBuf::from(format!(
                    "/proc/self/fd/{}",
                    file.as_raw_fd()
                ))))
            }
            Self::Missing => None,
        }
    }

    fn exists(&self) -> bool {
        match self {
            Self::Path(path) => path.exists(),
            Self::Descriptor(_) => true,
            Self::Missing => false,
        }
    }

    fn is_symlink(&self) -> bool {
        #[cfg(unix)]
        {
            self.access_path().is_some_and(|path| path.is_symlink())
        }
        #[cfg(windows)]
        {
            matches!(self, Self::Path(path) if path.is_symlink())
        }
    }

    fn can_access(&self, write: bool) -> bool {
        #[cfg(unix)]
        {
            self.access_path()
                .is_some_and(|path| platform::check_access(&path, write).is_ok())
        }
        #[cfg(windows)]
        {
            match self {
                Self::Path(path) => platform::check_access(path, write).is_ok(),
                Self::Descriptor(file) => platform::check_handle_access(file, write).is_ok(),
                Self::Missing => false,
            }
        }
    }

    fn is_executable(&self, environment: &platform::Environment) -> bool {
        #[cfg(unix)]
        {
            self.access_path()
                .is_some_and(|path| platform::executable(&path, environment))
        }
        #[cfg(windows)]
        {
            match self {
                Self::Path(path) => platform::executable(path, environment),
                Self::Descriptor(file) => platform::open_file_path(file)
                    .is_ok_and(|path| platform::executable(&path, environment)),
                Self::Missing => false,
            }
        }
    }

    #[cfg(windows)]
    fn with_handle<T>(&self, query: impl FnOnce(&File) -> io::Result<T>) -> io::Result<T> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;
        match self {
            Self::Descriptor(file) => query(file),
            Self::Path(path) => {
                // Query identity without read access, including for directories.
                let file = File::options()
                    .access_mode(0)
                    .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                    .open(path)?;
                query(&file)
            }
            Self::Missing => Err(io::ErrorKind::NotFound.into()),
        }
    }
}

pub(super) const DECLARATIONS: &[&str] = &[
    "typeset", "declare", "local", "integer", "float", "export", "readonly",
];
pub(super) const BUILTINS: &[&str] = &[
    "-",
    "builtin",
    "command",
    "exec",
    "noglob",
    ":",
    "true",
    "false",
    "echo",
    "print",
    "printf",
    "pushln",
    "read",
    "getln",
    "set",
    "setopt",
    "unsetopt",
    "shift",
    "test",
    "[",
    "let",
    "eval",
    "source",
    ".",
    "type",
    "which",
    "where",
    "whence",
    "pwd",
    "dirs",
    "popd",
    "pushd",
    "fc",
    "zmodload",
    "zcompile",
    "history",
    "r",
    "cd",
    "chdir",
    "exit",
    "bye",
    "logout",
    "return",
    "unset",
    "break",
    "continue",
    "getopts",
    "trap",
    "times",
    "jobs",
    "wait",
    "fg",
    "bg",
    "disown",
    "kill",
    "suspend",
    "enable",
    "disable",
    "unfunction",
    "autoload",
    "functions",
    "emulate",
    "alias",
    "unalias",
    #[cfg(any(windows, target_os = "linux"))]
    "umask",
    "hash",
    "rehash",
    "unhash",
    "ttyctl",
];

// Resolve module feature indices at compile time against the platform catalog.
macro_rules! builtin_ids {
    (core { $($(#[$attr:meta])* $id:ident => $name:literal,)* }
     modules { $($(#[$cfg:meta])* $mid:ident => $mname:literal,)* }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(super) enum BuiltinId {
            $($(#[$attr])* $id,)*
            $($(#[$cfg])* $mid,)*
        }
        impl BuiltinId {
            pub(super) fn lookup(name: &str) -> Option<Self> {
                match name {
                    $($(#[$attr])* $name => Some(Self::$id),)*
                    $($(#[$cfg])* $mname => Some(Self::$mid),)*
                    _ => None,
                }
            }
            pub(super) fn module_feature(self) -> Option<(usize, usize)> {
                match self {
                    $($(#[$cfg])* Self::$mid => Some(const {
                        modules::builtin_feature(concat!("b:", $mname))
                    }),)*
                    _ => None,
                }
            }
            pub(super) fn name(self) -> &'static str {
                match self {
                    $($(#[$attr])* Self::$id => $name,)*
                    $($(#[$cfg])* Self::$mid => $mname,)*
                }
            }
        }
        pub(super) fn is_core_builtin(name: &str) -> bool {
            match name {
                $($(#[$attr])* $name => true,)*
                _ => false,
            }
        }
    }
}
builtin_ids! {
    core {
        Dash => "-",
        Builtin => "builtin",
        Command => "command",
        Exec => "exec",
        Noglob => "noglob",
        Colon => ":",
        True => "true",
        False => "false",
        Echo => "echo",
        Print => "print",
        Printf => "printf",
        Pushln => "pushln",
        Read => "read",
        Getln => "getln",
        Set => "set",
        Setopt => "setopt",
        Unsetopt => "unsetopt",
        Shift => "shift",
        Test => "test",
        Bracket => "[",
        Let => "let",
        Eval => "eval",
        Source => "source",
        Dot => ".",
        Type => "type",
        Which => "which",
        Where => "where",
        Whence => "whence",
        Pwd => "pwd",
        Dirs => "dirs",
        Popd => "popd",
        Pushd => "pushd",
        Fc => "fc",
        Zmodload => "zmodload",
        Zcompile => "zcompile",
        History => "history",
        R => "r",
        Cd => "cd",
        Chdir => "chdir",
        Exit => "exit",
        Bye => "bye",
        Logout => "logout",
        Return => "return",
        Unset => "unset",
        Break => "break",
        Continue => "continue",
        Getopts => "getopts",
        Trap => "trap",
        Times => "times",
        Jobs => "jobs",
        Wait => "wait",
        Fg => "fg",
        Bg => "bg",
        Disown => "disown",
        Kill => "kill",
        Suspend => "suspend",
        Enable => "enable",
        Disable => "disable",
        Unfunction => "unfunction",
        Autoload => "autoload",
        Functions => "functions",
        Emulate => "emulate",
        Alias => "alias",
        Unalias => "unalias",
        #[cfg(any(windows, target_os = "linux"))]
        Umask => "umask",
        Hash => "hash",
        Rehash => "rehash",
        Unhash => "unhash",
        Ttyctl => "ttyctl",
    }
    modules {
        Bindkey => "bindkey",
        #[cfg(any(windows, target_os = "linux"))]
        Cap => "cap",
        Chgrp => "chgrp",
        Chmod => "chmod",
        Chown => "chown",
        Clone => "clone",
        Compadd => "compadd",
        Comparguments => "comparguments",
        Compcall => "compcall",
        Compctl => "compctl",
        Compdescribe => "compdescribe",
        Compfiles => "compfiles",
        Compgroups => "compgroups",
        Compquote => "compquote",
        Compset => "compset",
        Comptags => "comptags",
        Comptry => "comptry",
        Compvalues => "compvalues",
        Echotc => "echotc",
        Echoti => "echoti",
        Example => "example",
        #[cfg(any(windows, target_os = "linux"))]
        Getcap => "getcap",
        Hashinfo => "hashinfo",
        #[cfg(any(windows, target_os = "linux"))]
        Limit => "limit",
        Ln => "ln",
        Log => "log",
        Mem => "mem",
        Mkdir => "mkdir",
        Mv => "mv",
        Patdebug => "patdebug",
        PcreCompile => "pcre_compile",
        PcreMatch => "pcre_match",
        PcreStudy => "pcre_study",
        Private => "private",
        Rm => "rm",
        Rmdir => "rmdir",
        Sched => "sched",
        #[cfg(any(windows, target_os = "linux"))]
        Setcap => "setcap",
        Sleep => "sleep",
        Stat => "stat",
        Strftime => "strftime",
        Sync => "sync",
        Syserror => "syserror",
        Sysopen => "sysopen",
        Sysread => "sysread",
        Sysseek => "sysseek",
        Syswrite => "syswrite",
        #[cfg(any(windows, target_os = "linux"))]
        Ulimit => "ulimit",
        #[cfg(any(windows, target_os = "linux"))]
        Unlimit => "unlimit",
        Vared => "vared",
        Zcurses => "zcurses",
        Zdelattr => "zdelattr",
        ZfChgrp => "zf_chgrp",
        ZfChmod => "zf_chmod",
        ZfChown => "zf_chown",
        ZfLn => "zf_ln",
        ZfMkdir => "zf_mkdir",
        ZfMv => "zf_mv",
        ZfRm => "zf_rm",
        ZfRmdir => "zf_rmdir",
        ZfSync => "zf_sync",
        Zformat => "zformat",
        Zftp => "zftp",
        Zgdbmpath => "zgdbmpath",
        Zgetattr => "zgetattr",
        Zle => "zle",
        Zlistattr => "zlistattr",
        Zparseopts => "zparseopts",
        Zprof => "zprof",
        Zpty => "zpty",
        Zregexparse => "zregexparse",
        Zselect => "zselect",
        Zsetattr => "zsetattr",
        Zsocket => "zsocket",
        Zstat => "zstat",
        Zstyle => "zstyle",
        Zsystem => "zsystem",
        Ztcp => "ztcp",
        Ztie => "ztie",
        Zuntie => "zuntie",
    }
}

/// The aliases every zsh starts with.
pub(super) const DEFAULT_ALIASES: [(&str, &str); 2] =
    [("run-help", "man"), ("which-command", "whence")];

// Most builtins use the same leading-option syntax. A colon marks a
// required value and % an optional number. A leading + permits both signs.
// Commands with their own grammars (print -R, set, stat, ...) check in their
// handlers. Keep extension flags used by the development suites, e.g. -n.
fn option_spec(name: &str) -> Option<&'static str> {
    Some(match name {
        "typeset" | "declare" => "+AE%F%HL%R%TUZ%afghi%klmnp%rtuxz",
        "local" => "+AE%F%HL%R%TUZ%ahi%lnp%rtux",
        "private" => "+AE%F%HL%PR%TUZ%ahi%lmnprtux",
        "export" => "+E%F%HL%R%TUZ%afhi%lp%rtu",
        "readonly" => "+AE%F%HL%R%TUZ%afghi%lptux",
        "integer" => "+HL%R%Z%ghi%lp%rtux",
        "float" => "+E%F%HL%R%Z%ghlp%rtux",
        "alias" => "+Lgmrs",
        "autoload" => "+dmktrRTUwWXz",
        "functions" => "+ckmMstTuUWx:z",
        "dirs" => "clpv",
        "disable" | "enable" => "afmprs",
        "disown" => "a",
        "emulate" => "lLR",
        "fc" => "aAdDe:EfiIlLmnpPrRst:W",
        "getln" => "ecnAlE",
        "getopts" => "p",
        "hash" => "Ldfmrv",
        "history" => "adDEfiLmnpPrt:",
        "jobs" => "dlpZrs",
        "pwd" => "rLP",
        "r" => "IlLnr",
        "read" => "cd:ek%lnpqrst%zu:AE",
        "rehash" => "df",
        "shift" => "p",
        "suspend" => "f",
        "ttyctl" => "fu",
        "type" => "ampfsSw",
        "umask" => "S",
        "unalias" => "ams",
        "unfunction" => "m",
        "unhash" => "adfms",
        "unset" => "fmvn",
        "whence" => "acmpvfsSwx:",
        "where" => "pmsSwx:",
        "which" => "ampsSwx:",
        "zcompile" => "tUMRcmzka",
        "zmodload" => "AFRILP:abcfdilmpsue",

        "bindkey" => "evaM:ldDANmrsLRp",
        "chgrp" | "zf_chgrp" | "chown" | "zf_chown" => "hRs",
        "chmod" | "zf_chmod" => "Rs",
        "compcall" => "TD",
        "compquote" | "patdebug" => "p",
        "example" => "flags",
        "limit" | "unlimit" => "hs",
        "ln" | "zf_ln" => "dfhins",
        "mem" => "v",
        "mkdir" | "zf_mkdir" => "pm:",
        "mv" | "zf_mv" => "fi",
        "pcre_compile" => "aimxs",
        "pcre_match" => "A:a:v:n:bd",
        "rm" | "zf_rm" => "dfiRrs",
        "sleep" | "zcurses" | "zgdbmpath" => "",
        "strftime" => "nqrs:",
        "syserror" => "e:p:",
        "sysread" => "c:i:o:s:t:",
        "syswrite" => "c:o:",
        "sysopen" => "rwau:o:m:",
        "sysseek" => "u:w:",
        "vared" => "aAcef:ghi:M:m:p:r:t:",
        "zdelattr" | "zgetattr" | "zlistattr" | "zsetattr" => "h",
        "zle" => "aAcCDfFgGIKlLmMNrRTUw",
        "zprof" | "zregexparse" => "c",
        "zpty" => "ebdmrwLnt",
        "zsocket" => "ad:lstv",
        "ztcp" => "ab:cd:fi:lLrstv",
        "ztie" => "d:f:r",
        "zuntie" => "u",
        _ => return None,
    })
}

// The operands zsh's builtin tables allow, counted after the options. A
// builtin not listed takes any number, or checks for itself.
fn operand_limits(name: &str) -> Option<(usize, usize)> {
    const ANY: usize = usize::MAX;
    Some(match name {
        "compcall" | "hashinfo" | "log" | "mem" | "pcre_study" | "pwd" | "rehash" | "suspend"
        | "sync" | "times" | "ttyctl" | "zf_sync" | "zprof" => (0, 0),
        "cap" | "syserror" | "sysread" | "umask" => (0, 1),
        "zsocket" | "ztcp" => (0, 3),
        "clone" | "pcre_compile" | "pcre_match" | "sysopen" | "sysseek" | "syswrite" | "vared" => {
            (1, 1)
        }
        "zlistattr" => (1, 2),
        "compset" | "strftime" => (1, 3),
        "comparguments" | "compfiles" | "compgroups" | "compquote" | "comptags" | "compvalues"
        | "echotc" | "echoti" | "getcap" | "ln" | "mkdir" | "patdebug" | "rm" | "rmdir"
        | "sleep" | "unfunction" | "unhash" | "unset" | "zcurses" | "zf_ln" | "zf_mkdir"
        | "zf_rm" | "zf_rmdir" | "zftp" | "zgdbmpath" | "zsystem" | "ztie" | "zuntie" => (1, ANY),
        "zgetattr" => (2, 3),
        "chgrp" | "chmod" | "chown" | "getopts" | "mv" | "setcap" | "zdelattr" | "zf_chgrp"
        | "zf_chmod" | "zf_chown" | "zf_mv" | "zformat" => (2, ANY),
        "zsetattr" => (3, 3),
        "compdescribe" | "zregexparse" => (3, ANY),
        _ => return None,
    })
}

pub(super) fn check_operands(name: &'static str, count: usize) -> Result<()> {
    let message = match operand_limits(name) {
        Some((least, _)) if count < least => "not enough arguments",
        Some((_, most)) if count > most => "too many arguments",
        _ => return Ok(()),
    };
    Err(Fault {
        builtin: Some(name),
        ..Fault::error(message)
    })
}

/// Check the leading options and count the operands after them.
pub(super) fn check_options<'a>(
    name: &'static str,
    words: impl Iterator<Item = &'a [u8]>,
) -> Result<usize> {
    let Some(spec) = option_spec(name) else {
        // A builtin without options of its own still takes one `--`.
        let mut words = words.peekable();
        words.next_if(|word| *word == b"--");
        return Ok(words.count());
    };
    let error = |message| Fault {
        builtin: Some(name),
        ..Fault::error(message)
    };
    let mut args = words.peekable();
    while let Some(word) = args.next() {
        let Some((&sign, tail)) = word.split_first() else {
            return Ok(1 + args.count());
        };
        if !(sign == b'-' || sign == b'+' && spec.starts_with('+'))
            || tail.first().is_some_and(u8::is_ascii_digit)
        {
            return Ok(1 + args.count());
        }
        let mut flags = tail.strip_prefix(b"-").unwrap_or(tail);
        if flags.is_empty() {
            break;
        }
        while let Some((&flag, rest)) = flags.split_first() {
            let Some(i) = spec
                .find(flag as char)
                .filter(|_| flag.is_ascii_alphabetic())
            else {
                let bad = String::from_utf8_lossy(flags).chars().next().unwrap();
                return Err(error(format!("bad option: {}{bad}", sign as char)));
            };
            match spec.as_bytes().get(i + 1) {
                Some(b':') => {
                    if rest.is_empty() && args.next().is_none() {
                        return Err(error(format!("argument expected: -{}", flag as char)));
                    }
                    break;
                }
                Some(b'%') if rest.first().is_some_and(u8::is_ascii_digit) => break,
                Some(b'%')
                    if args
                        .next_if(|a| a.first().is_some_and(u8::is_ascii_digit))
                        .is_some() =>
                {
                    break;
                }
                _ => flags = rest,
            }
        }
    }
    Ok(args.count())
}

const _: () = assert!(OPTION_NAMES.len() <= u16::MAX as usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OptionId(u16);

impl OptionId {
    pub(crate) const fn from_name(name: &str) -> Self {
        let want = name.as_bytes();
        let mut i = 0;
        while i < OPTION_NAMES.len() {
            let candidate = OPTION_NAMES[i].as_bytes();
            if candidate.len() == want.len() {
                let mut j = 0;
                let mut eq = true;
                while j < want.len() {
                    if candidate[j] != want[j] {
                        eq = false;
                        break;
                    }
                    j += 1;
                }
                if eq {
                    return Self(i as u16);
                }
            }
            i += 1;
        }
        panic!("unknown shell option")
    }

    pub(crate) const fn from_index(index: usize) -> Self {
        assert!(index < OPTION_NAMES.len());
        Self(index as u16)
    }

    pub(crate) const fn index(self) -> usize {
        self.0 as usize
    }
}

enum Initializer {
    Globbed(Data),
    Value(Data),
    Indexed(Vec<ArrayItem>),
}
struct ArrayItem<T = Vec<u8>> {
    key: Option<(Vec<u8>, bool)>,
    value: T,
}
struct Assignment {
    name: String,
    data: Initializer,
    append: bool,
}
enum Operand<T = Vec<u8>> {
    Word(T),
    Assign(Assignment),
}

fn listing_name(name: &str) -> std::borrow::Cow<'_, str> {
    if matches!(name, "#" | "$" | "*" | "?") {
        format!("'{name}'").into()
    } else {
        name.into()
    }
}

fn listed_assignment(p: &Parameter, name: &str) -> Vec<u8> {
    p.assignment_text(name, false, true)
}

#[derive(Default)]
pub(super) struct ExecOptions {
    pub argv0: Option<Vec<u8>>,
    pub clear_env: bool,
    pub default_path: bool,
    pub replace: bool,
    pub login: bool,
}

impl ExecOptions {
    fn parse(
        words: &mut std::iter::Peekable<impl Iterator<Item = expansion::Field>>,
    ) -> Result<Self> {
        let mut options = Self {
            replace: true,
            ..Default::default()
        };
        while words
            .peek()
            .is_some_and(|w| w.bytes.starts_with(b"-") && w.bytes.len() > 1)
        {
            let option = words.next().unwrap().bytes;
            if words.peek().is_none() {
                return Err(Fault::error("exec requires a command to execute"));
            }
            if option == b"--" {
                break;
            }
            for (i, flag) in option[1..].iter().enumerate() {
                match flag {
                    b'l' => options.login = true,
                    b'c' => options.clear_env = true,
                    b'a' => {
                        options.argv0 = Some(if option.len() > i + 2 {
                            option[i + 2..].to_vec()
                        } else {
                            let zero = words.next().unwrap().bytes;
                            if words.peek().is_none() {
                                return Err(Fault::error("exec flag -a requires a parameter"));
                            }
                            zero
                        });
                        break;
                    }
                    _ => {
                        return Err(Fault::error(format!(
                            "unknown exec flag -{}",
                            *flag as char
                        )));
                    }
                }
            }
        }
        Ok(options)
    }
}

pub(super) struct Prepared {
    pub(super) exec: Option<ExecOptions>,
    pub(super) words: Vec<Vec<u8>>,
    declaration: Vec<Operand>,
    reserved_declaration: bool,
    pub(super) nullcmd: bool,
    pub(super) nullcmd_arg: Option<Vec<u8>>,
    login: bool,
    pub(super) precommand: Option<&'static str>,
    /// Prefix assignments as xtrace shows them before the command's own line.
    assign_trace: Vec<u8>,
    /// Whether its words, and with GLOB_ASSIGN its assignments, name files.
    generate: bool,
    declaring: bool,
}
/// The assignments before a command: name, value and whether it is `+=`.
pub(super) type Prefix<'p, 'w> = Vec<(&'p str, &'p Value<'w>, bool)>;

enum DirectoryOutput {
    None,
    Stack,
    AbbreviatedPath,
}

impl Prepared {
    // Only exec replaces the shell. A leading dash changes the child name
    // without triggering exec's exit or persistent redirection semantics.
    fn spawn_options(&mut self, env: &platform::Environment) -> Option<ExecOptions> {
        let default_path =
            self.precommand == Some("command") && self.words.first().is_some_and(|w| w == b"-p");
        if self.exec.is_none() && !self.login && !default_path {
            return None;
        }
        let mut opts = self.exec.take().unwrap_or_default();
        // simple() supplies command's default path only when there is no
        // explicit spawn request. Leave query flags to its option parser.
        let mut args = &self.words[usize::from(default_path)..];
        if self.precommand == Some("command") {
            if let [end, rest @ ..] = args
                && end == b"--"
            {
                args = rest;
            } else if args.first().is_some_and(|w| w.starts_with(b"-")) {
                return Some(opts);
            }
        }
        opts.default_path = default_path;
        opts.login = self.login;
        if opts.login
            && opts.argv0.is_none()
            && env.get("ARGV0").is_none()
            && let Some(name) = args.first()
        {
            let mut zero = vec![b'-'];
            zero.extend_from_slice(name);
            opts.argv0 = Some(zero);
        }
        // Keep "--" when the command name itself might look like a flag.
        if !args.first().is_some_and(|w| w.starts_with(b"-")) {
            self.words.drain(..self.words.len() - args.len());
        }
        Some(opts)
    }
}

// Each invocation saves the option set for LOCAL_OPTIONS. The option names
// are fixed, so copying three words suffices even for deeply nested widgets.
#[derive(Clone, Copy, Default)]
pub(super) struct ShellOptions([u64; OPTION_NAMES.len().div_ceil(64)]);
impl ShellOptions {
    fn index(name: &str) -> Option<OptionId> {
        static INDEX: std::sync::LazyLock<HashMap<&str, OptionId>> =
            std::sync::LazyLock::new(|| {
                OPTION_NAMES
                    .iter()
                    .enumerate()
                    .map(|(i, &s)| (s, OptionId::from_index(i)))
                    .collect()
            });
        INDEX.get(name).copied()
    }
    #[inline]
    pub(crate) fn contains_id(&self, id: OptionId) -> bool {
        let i = id.index();
        self.0[i / 64] & (1 << (i % 64)) != 0
    }
    #[inline]
    pub(crate) fn insert_id(&mut self, id: OptionId) -> bool {
        let i = id.index();
        let bit = 1 << (i % 64);
        let old = self.0[i / 64];
        self.0[i / 64] |= bit;
        old & bit == 0
    }
    #[inline]
    pub(crate) fn remove_id(&mut self, id: OptionId) -> bool {
        let i = id.index();
        let bit = 1 << (i % 64);
        let old = self.0[i / 64];
        self.0[i / 64] &= !bit;
        old & bit != 0
    }
    pub fn contains(&self, name: &str) -> bool {
        Self::index(name).is_some_and(|id| self.contains_id(id))
    }
    pub fn insert(&mut self, name: &str) -> bool {
        let Some(id) = Self::index(name) else {
            return false;
        };
        self.insert_id(id)
    }
    pub fn remove(&mut self, name: &str) -> bool {
        let Some(id) = Self::index(name) else {
            return false;
        };
        self.remove_id(id)
    }
    pub(super) fn apply(&mut self, mask: Self, values: Self) {
        for ((word, mask), value) in self.0.iter_mut().zip(mask.0).zip(values.0) {
            *word = (*word & !mask) | value;
        }
    }
    pub fn iter(&self) -> impl Iterator<Item = &'static str> + '_ {
        OPTION_NAMES
            .iter()
            .enumerate()
            .filter(|(i, _)| self.0[i / 64] & (1 << (i % 64)) != 0)
            .map(|(_, &s)| s)
    }
}
impl<T: AsRef<str>> FromIterator<T> for ShellOptions {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        let mut opts = Self::default();
        for name in iter {
            opts.insert(name.as_ref());
        }
        opts
    }
}

pub(super) const OPTION_NAMES: &[&str] = &[
    "aliases",
    "aliasfuncdef",
    "allexport",
    "alwayslastprompt",
    "alwaystoend",
    "appendcreate",
    "appendhistory",
    "autocd",
    "autocontinue",
    "autolist",
    "automenu",
    "autonamedirs",
    "autoparamkeys",
    "autoparamslash",
    "autopushd",
    "autoremoveslash",
    "autoresume",
    "badpattern",
    "banghist",
    "bareglobqual",
    "bashautolist",
    "bashrematch",
    "beep",
    "bgnice",
    "braceccl",
    "bsdecho",
    "caseglob",
    "casematch",
    "casepaths",
    "cbases",
    "cdablevars",
    "cdsilent",
    "chasedots",
    "chaselinks",
    "checkjobs",
    "checkrunningjobs",
    "clobber",
    "clobberempty",
    "combiningchars",
    "completealiases",
    "completeinword",
    "continueonerror",
    "correct",
    "correctall",
    "cprecedences",
    "cshjunkiehistory",
    "cshjunkieloops",
    "cshjunkiequotes",
    "cshnullcmd",
    "cshnullglob",
    "debugbeforecmd",
    "dvorak",
    "emacs",
    "equals",
    "errexit",
    "errreturn",
    "evallineno",
    "exec",
    "extendedglob",
    "extendedhistory",
    "flowcontrol",
    "forcefloat",
    "functionargzero",
    "glob",
    "globalexport",
    "globalrcs",
    "globassign",
    "globcomplete",
    "globdots",
    "globstarshort",
    "globsubst",
    "hashcmds",
    "hashdirs",
    "hashexecutablesonly",
    "hashlistall",
    "histallowclobber",
    "histbeep",
    "histexpiredupsfirst",
    "histfcntllock",
    "histfindnodups",
    "histignorealldups",
    "histignoredups",
    "histignorespace",
    "histlexwords",
    "histnofunctions",
    "histnostore",
    "histreduceblanks",
    "histsavebycopy",
    "histsavenodups",
    "histsubstpattern",
    "histverify",
    "hup",
    "ignorebraces",
    "ignoreclosebraces",
    "ignoreeof",
    "incappendhistory",
    "incappendhistorytime",
    "interactive",
    "interactivecomments",
    "ksharrays",
    "kshautoload",
    "kshglob",
    "kshoptionprint",
    "kshtypeset",
    "kshzerosubscript",
    "listambiguous",
    "listbeep",
    "listpacked",
    "listrowsfirst",
    "listtypes",
    "localloops",
    "localoptions",
    "localpatterns",
    "localtraps",
    "login",
    "longlistjobs",
    "magicequalsubst",
    "mailwarning",
    "markdirs",
    "menucomplete",
    "monitor",
    "multibyte",
    "multifuncdef",
    "multios",
    "nomatch",
    "notify",
    "nullglob",
    "numericglobsort",
    "octalzeroes",
    "overstrike",
    "pathdirs",
    "pathscript",
    "pipefail",
    "posixaliases",
    "posixargzero",
    "posixbuiltins",
    "posixcd",
    "posixidentifiers",
    "posixjobs",
    "posixstrings",
    "posixtraps",
    "printeightbit",
    "printexitvalue",
    "privileged",
    "promptbang",
    "promptcr",
    "promptpercent",
    "promptsp",
    "promptsubst",
    "pushdignoredups",
    "pushdminus",
    "pushdsilent",
    "pushdtohome",
    "rcexpandparam",
    "rcquotes",
    "norcs",
    "recexact",
    "rematchpcre",
    "rmstarsilent",
    "rmstarwait",
    "sharehistory",
    "shfileexpansion",
    "shglob",
    "shinstdin",
    "shnullcmd",
    "shoptionletters",
    "shortloops",
    "shortrepeat",
    "shwordsplit",
    "singlecommand",
    "singlelinezle",
    "sourcetrace",
    "sunkeyboardhack",
    "transientrprompt",
    "trapsasync",
    "typesetsilent",
    "typesettounset",
    "nounset",
    "verbose",
    "vi",
    "warncreateglobal",
    "warnnestedvar",
    "xtrace",
    "zetacompilecache",
    "zle",
];

pub(super) fn option_default(name: &str, mode: &str) -> bool {
    match name {
        "aliases" | "alwayslastprompt" | "appendhistory" | "autolist" | "automenu"
        | "autoparamkeys" | "autoparamslash" | "autoremoveslash" | "beep" | "caseglob"
        | "casematch" | "clobber" | "debugbeforecmd" | "exec" | "flowcontrol" | "glob"
        | "globalrcs" | "hashcmds" | "hashdirs" | "hashlistall" | "histbeep" | "histsavebycopy"
        | "listambiguous" | "listbeep" | "listtypes" | "multibyte" | "promptcr" | "promptsp"
        | "rcs" | "zetacompilecache" => true,
        "aliasfuncdef"
        | "appendcreate"
        | "interactivecomments"
        | "ksharrays"
        | "kshautoload"
        | "pathscript"
        | "posixaliases"
        | "posixbuiltins"
        | "posixcd"
        | "posixidentifiers"
        | "posixjobs"
        | "posixstrings"
        | "posixtraps"
        | "promptsubst"
        | "rmstarsilent"
        | "shfileexpansion"
        | "shglob"
        | "shnullcmd"
        | "shoptionletters"
        | "shwordsplit"
        | "typesetsilent"
        | "typesettounset" => matches!(mode, "sh" | "ksh"),
        "badpattern" | "banghist" | "bgnice" | "functionargzero" | "nomatch" | "promptpercent"
        | "shortloops" => matches!(mode, "zsh" | "csh"),
        "bareglobqual" | "checkjobs" | "checkrunningjobs" | "equals" | "evallineno"
        | "globalexport" | "hup" | "multifuncdef" | "multios" | "notify" => mode == "zsh",
        "bsdecho" | "ignorebraces" | "octalzeroes" => mode == "sh",
        "cprecedences" | "globsubst" => mode != "zsh",
        "cshjunkiehistory" | "cshjunkieloops" | "cshjunkiequotes" | "cshnullcmd"
        | "cshnullglob" | "extendedhistory" | "globassign" => mode == "csh",
        "kshglob" | "kshoptionprint" | "localoptions" | "localtraps" | "promptbang"
        | "sharehistory" | "singlelinezle" => mode == "ksh",
        "unset" => mode != "csh",
        _ => false,
    }
}

// The runtime stores two options in negative form. Expose the positive
// spelling consistently in setopt and the options association.
pub(super) fn option_name(key: &str) -> (&str, bool) {
    match key {
        "norcs" => ("rcs", true),
        "nounset" => ("unset", true),
        _ => (key, false),
    }
}

/// Options by their single letters, for `set`, the command line and `$-`
/// (Src/options.c, zshletters and kshletters). `no` marks a letter that is
/// on while its option is off.
const LETTERS: &[(char, &str)] = &[
    ('0', "correct"),
    ('1', "printexitvalue"),
    ('2', "nobadpattern"),
    ('3', "nonomatch"),
    ('4', "globdots"),
    ('5', "notify"),
    ('6', "bgnice"),
    ('7', "ignoreeof"),
    ('8', "markdirs"),
    ('9', "autolist"),
    ('B', "nobeep"),
    ('C', "noclobber"),
    ('D', "pushdtohome"),
    ('E', "pushdsilent"),
    ('F', "noglob"),
    ('G', "nullglob"),
    ('H', "rmstarsilent"),
    ('I', "ignorebraces"),
    ('J', "autocd"),
    ('K', "nobanghist"),
    ('L', "sunkeyboardhack"),
    ('M', "singlelinezle"),
    ('N', "autopushd"),
    ('O', "correctall"),
    ('P', "rcexpandparam"),
    ('Q', "pathdirs"),
    ('R', "longlistjobs"),
    ('S', "recexact"),
    ('T', "cdablevars"),
    ('U', "mailwarning"),
    ('V', "nopromptcr"),
    ('W', "autoresume"),
    ('X', "listtypes"),
    ('Y', "menucomplete"),
    ('Z', "zle"),
    ('a', "allexport"),
    ('d', "noglobalrcs"),
    ('e', "errexit"),
    ('f', "norcs"),
    ('g', "histignorespace"),
    ('h', "histignoredups"),
    ('i', "interactive"),
    ('k', "interactivecomments"),
    ('l', "login"),
    ('m', "monitor"),
    ('n', "noexec"),
    ('p', "privileged"),
    ('r', "restricted"),
    ('s', "shinstdin"),
    ('t', "singlecommand"),
    ('u', "nounset"),
    ('v', "verbose"),
    ('w', "chaselinks"),
    ('x', "xtrace"),
    ('y', "shwordsplit"),
];
/// The letters under SH_OPTION_LETTERS.
const SH_LETTERS: &[(char, &str)] = &[
    ('C', "noclobber"),
    ('T', "trapsasync"),
    ('X', "markdirs"),
    ('a', "allexport"),
    ('b', "notify"),
    ('e', "errexit"),
    ('f', "noglob"),
    ('i', "interactive"),
    ('l', "login"),
    ('m', "monitor"),
    ('n', "noexec"),
    ('p', "privileged"),
    ('r', "restricted"),
    ('s', "shinstdin"),
    ('t', "singlecommand"),
    ('u', "nounset"),
    ('v', "verbose"),
    ('x', "xtrace"),
];

pub(super) fn option_letters(sh: bool) -> &'static [(char, &'static str)] {
    if sh { SH_LETTERS } else { LETTERS }
}

/// The option a letter names, spelled with `no` when the letter negates it.
pub(super) fn option_letter(letter: char, sh: bool) -> Option<&'static str> {
    option_letters(sh)
        .iter()
        .find(|(c, _)| *c == letter)
        .map(|(_, name)| *name)
}

/// The second names of options, in order. `option_key` maps them.
pub(super) const OPTION_ALIASES: &[&str] = &[
    "braceexpand",
    "dotglob",
    "hashall",
    "histappend",
    "histexpand",
    "log",
    "mailwarn",
    "onecmd",
    "physical",
    "promptvars",
    "stdin",
    "trackall",
];

pub(super) fn option_key(name: &str) -> (&str, bool) {
    let (name, negative) = match name {
        "nomatch" | "notify" => (name, false),
        name => name.strip_prefix("no").map_or((name, false), |s| (s, true)),
    };
    let (key, inverse) = match name {
        "rcs" => ("norcs", true),
        "unset" => ("nounset", true),
        "braceexpand" => ("ignorebraces", true),
        "dotglob" => ("globdots", false),
        "hashall" | "trackall" => ("hashcmds", false),
        "histappend" => ("appendhistory", false),
        "histexpand" => ("banghist", false),
        "log" => ("histnofunctions", true),
        "mailwarn" => ("mailwarning", false),
        "onecmd" => ("singlecommand", false),
        "physical" => ("chaselinks", false),
        "promptvars" => ("promptsubst", false),
        "stdin" => ("shinstdin", false),
        other => (other, false),
    };
    (key, inverse ^ negative)
}

impl Shell<'_> {
    fn assignment_value(
        &mut self,
        name: &str,
        value: &Value<'_>,
        append: bool,
        fds: &Descriptors,
    ) -> Result<Assignment> {
        let data = match value {
            Value::Scalar(s) => Initializer::Value(Data::Scalar(self.scalar(s, fds)?)),
            Value::Array(a) => {
                let mut fields = vec![];
                let mut indexed = false;
                let mut group = glob::Group::default();
                for &raw in a {
                    if raw.starts_with('[')
                        && let Ok(end) = expansion::balanced(raw, '[', ']')
                        && let Some((append, rhs)) = raw[end..]
                            .strip_prefix("+=")
                            .map(|s| (true, s))
                            .or_else(|| raw[end..].strip_prefix('=').map(|s| (false, s)))
                    {
                        indexed = true;
                        fields.push(ArrayItem {
                            key: Some((self.scalar(&raw[1..end - 1], fds)?, append)),
                            value: expansion::Field::literal(self.scalar(rhs, fds)?),
                        });
                    } else {
                        fields.extend(
                            self.fields(raw, fds, expansion::Mode::Argument)?
                                .into_iter()
                                .map(|value| ArrayItem { key: None, value }),
                        );
                    }
                }
                let mut items = vec![];
                for item in fields {
                    if item.key.is_some() {
                        items.push(ArrayItem {
                            key: item.key,
                            value: item.value.bytes,
                        });
                    } else {
                        let mut values = vec![];
                        item.value.filenames(
                            self,
                            fds,
                            self.options.contains_id(opt!("glob")),
                            &mut group,
                            &mut values,
                        )?;
                        items.extend(
                            values
                                .into_iter()
                                .map(|value| ArrayItem { key: None, value }),
                        );
                    }
                }
                group.finish()?;
                if indexed {
                    Initializer::Indexed(items)
                } else {
                    Initializer::Value(Data::Array(items.into_iter().map(|i| i.value).collect()))
                }
            }
        };
        Ok(Assignment {
            name: name.into(),
            data,
            append,
        })
    }
    fn glob_assignment(&mut self, raw: &str, fds: &Descriptors) -> Result<Initializer> {
        let fields = self.fields(raw, fds, expansion::Mode::GlobAssignment)?;
        if !fields
            .first()
            .is_some_and(|f| f.assignment_pattern(self.options.contains_id(opt!("extendedglob"))))
        {
            let value = fields
                .into_iter()
                .map(|f| f.bytes)
                .collect::<Vec<_>>()
                .join(&b' ');
            return Ok(Initializer::Value(Data::Scalar(value)));
        }
        let mut matches = vec![];
        let mut group = glob::Group::default();
        for field in fields {
            field.filenames(self, fds, true, &mut group, &mut matches)?;
        }
        group.finish()?;
        Ok(Initializer::Globbed(if matches.len() <= 1 {
            Data::Scalar(matches.pop().unwrap_or_default())
        } else {
            Data::Array(matches)
        }))
    }

    /// Whether the word `private` runs zsh/param/private's builtin. A function
    /// of that name comes first, as it does for any other builtin.
    fn declares_private(&self, precommand: Option<&str>) -> bool {
        (match precommand {
            Some("command") => false,
            Some("builtin") => true,
            _ => {
                !self.functions.contains_key(b"private".as_slice())
                    && !self.disabled.builtins.contains(b"private".as_slice())
            }
        }) && self.modules.available('b', "private")
    }

    /// `unset -m`: the error of one that may not go ends the script, and leaves
    /// the status alone. `indirect`: a matching reference stands for its target.
    fn unset_matching(
        &mut self,
        patterns: &[Vec<u8>],
        indirect: bool,
        fds: &Descriptors,
    ) -> Result<i32> {
        let mut found = false;
        let mut status = 0;
        for source in patterns {
            let Ok(pattern) = self.compile_pattern(source) else {
                let text = String::from_utf8_lossy(source);
                self.warn_builtin("unset", format!("bad pattern : {text}"), fds);
                status = 1;
                continue;
            };
            let mut names = self
                .parameter_names()
                .into_iter()
                .filter(|name| pattern.matches(name.as_bytes()))
                .map(String::from)
                .collect::<Vec<_>>();
            // `$#`, `$?` and the like come last: the first that is read-only is named.
            names.sort_by_key(|name| !params::identifier(name));
            found |= !names.is_empty();
            for name in names {
                // ARGC aliases the positional count, which has no binding to unset.
                if name == "ARGC" && !self.variables.contains_key(&name) {
                    continue;
                }
                if indirect {
                    self.with_reference(&name, |s, n| s.unset_parameter(n, None, fds))
                } else {
                    self.unset_parameter(&name, None, fds)
                }
                .map_err(|error| Fault {
                    code: 0,
                    ends_list: true,
                    ..error
                })?;
            }
        }
        Ok(if found { status } else { 1 })
    }

    fn unset_parameter(
        &mut self,
        name: &str,
        index: Option<&str>,
        fds: &Descriptors,
    ) -> Result<()> {
        if index.is_none()
            && !self.variables.contains_key(name)
            && let Some(editor) = &mut self.editor
            && editor.restore(name, None)
        {
            return Ok(());
        }
        if index.is_none()
            && !self.variables.contains_key(name)
            && !self.scopes.iter().any(|scope| scope.contains_key(name))
        {
            let hidden = self
                .modules
                .unset_parameter(name)
                .inspect_err(|_| self.abort_expansion())?;
            if hidden {
                if name == "dirstack" {
                    self.dir_stack = Shared::default();
                }
                return Ok(());
            }
        }
        if let Some(index) = index
            && let Some(table) = self.table_parameter(name)
            && !(table.array && !table.readonly)
        {
            self.modules.resolve('p', name);
            let key = self.scalar(index, fds)?;
            if self.current(name).readonly {
                self.abort_expansion();
                return Err(Fault::error(format!(
                    "read-only variable: {}",
                    if table.array {
                        name.into()
                    } else {
                        String::from_utf8_lossy(&key)
                    }
                )));
            }
            return self.unset_table_entry(name, &key, fds);
        }
        if matches!(name, ".zle.sgr" | ".zle.esc")
            && !self.variables.contains_key(name)
            && self.modules.resolve('p', name)
        {
            return Err(Fault::read_only(name));
        }
        if name == "mapfile"
            && !self.variables.contains_key(name)
            && self.modules.resolve('p', name)
        {
            if let Some(index) = index {
                let key = self.association_key(index.strip_prefix("(e)").unwrap_or(index), fds)?;
                return self.mapfile_unset(&key);
            }
            return Ok(());
        }
        if name == ".zle.hlgroups"
            && !self.variables.contains_key(name)
            && self.modules.resolve('p', name)
        {
            if let Some(index) = index {
                let key = self.association_key(index.strip_prefix("(e)").unwrap_or(index), fds)?;
                self.hlgroups.remove(&key);
            } else {
                self.hlgroups.clear();
            }
            return Ok(());
        }
        // An entry of an ordinary association goes in place: a copy of the
        // table for each would make emptying it quadratic.
        let encoding = self.encoding;
        if let Some(index) = index
            && self.plain_association(name)
            && let Some(Parameter {
                data: Data::Association(map),
                live: false,
                ..
            }) = self.variables.get_mut(name)
            && map.is_hashed()
        {
            Arc::make_mut(map).remove(&word::bytes(index, encoding));
            return Ok(());
        }
        let mut p = self.for_update(name)?;
        if p.readonly {
            // Only unset of the whole parameter ends the list.
            return Err(Fault {
                ends_list: index.is_none(),
                ..Fault::read_only(name)
            });
        }
        if let Some(index) = index {
            if !matches!(p.number, params::Numeric::None) {
                self.abort_expansion();
                return Err(Fault {
                    builtin: Some("unset"),
                    ..Fault::error(format!("{name}: invalid element for unset"))
                });
            }
            match &mut p.data {
                Data::Association(map) => {
                    // The key is taken as it stands.
                    let key = word::bytes(index, self.encoding);
                    if p.completion_state && params::completion_element(&key)? {
                        // compunsetfn clears a scalar's storage without
                        // setting PM_UNSET. list has a getter, list_max is
                        // an integer, and neither loses its value.
                        if !matches!(key.as_slice(), b"list" | b"list_max")
                            && let Some(value) = Arc::make_mut(map).get_mut(&key)
                        {
                            value.clear();
                        }
                    } else {
                        Arc::make_mut(map).remove(&key);
                    }
                }
                data => {
                    if self.get(name).is_none() {
                        return Ok(());
                    }
                    let reach = self.reach(data, index, Default::default(), fds)?;
                    // An element leaves its place empty. One after the end of
                    // an array adds nothing.
                    if matches!(data, Data::Scalar(_)) || reach.begins_within(data.length()) {
                        let ksh = self.options.contains_id(opt!("ksharrays"));
                        reach.write(name, data, Data::default(), false, ksh)?;
                    }
                }
            }
            self.store_param(name, p, fds)?;
        } else {
            if name == "0" && !p.hide_special {
                return Ok(());
            }
            if (matches!(
                name,
                "SHLVL" | "HISTSIZE" | "SAVEHIST" | "SECONDS" | "RANDOM" | "_" | "pipestatus"
            ) || params::terminal_dimension(name)
                || !self.scalar_aliases(name).is_empty()
                || self.credentials.is_some() && privileges::is_identity(name))
                && !p.hide_special
            {
                if !p.unset {
                    p.unset = true;
                    p.declared = false;
                    p.data = Data::default();
                    p.numeric_value = None;
                    self.store_single(name, p)?;
                }
                return Ok(());
            }
            if name == "OLDPWD" {
                self.old_cwd = None;
            }
            if name == "argv" && !p.hide_special {
                self.positional = Arc::default();
            }
            if p.named_directory && !self.scopes.iter().any(|scope| scope.contains_key(name)) {
                self.named_dirs.remove(name.as_bytes());
            }
            self.unset_tied_peer(name, &p);
            self.mark_colon_tie_absent(name);
            // A hidden local `path` stands apart from PATH.
            let storage = params::path_scalar(name)
                .filter(|_| !p.hide_special)
                .unwrap_or(name);
            if params::has_default(name)
                || (modules::table_parameter(name).is_some()
                    || p.hide_special
                    || name == "argv"
                    || params::path_scalar(name).is_some())
                    && self.scopes.iter().any(|scope| scope.contains_key(name))
            {
                self.variables.insert(
                    name.into(),
                    Parameter {
                        unset: true,
                        hide_special: p.hide_special,
                        ..Default::default()
                    },
                );
            } else {
                self.variables.remove(storage);
            }
            self.leave_environment(storage);
        }
        Ok(())
    }

    fn initialize(
        &mut self,
        name: &str,
        data: Initializer,
        append: bool,
        fds: &Descriptors,
        temporary: bool,
    ) -> Result<()> {
        let items = match data {
            // Restored prefixes neither modify an enclosing binding permanently
            // nor belong in the pipeline's write-back records.
            Initializer::Value(data) if temporary => {
                return self.assign_as(name, data, append, fds, None);
            }
            Initializer::Value(data) if !append => return self.pipeline_assign(name, data, fds),
            Initializer::Value(data) => return self.assign(name, data, append, fds),
            Initializer::Globbed(data) => {
                return self.with_reference(name, |shell, target| {
                    if !target.contains('[') {
                        shell.unset_parameter(target, None, fds)?;
                    }
                    if temporary {
                        shell.assign_as(target, data, append, fds, None)
                    } else {
                        shell.assign(target, data, append, fds)
                    }
                });
            }
            Initializer::Indexed(items) => items,
        };
        self.with_reference(name, |s, n| s.initialize_indexed(n, items, append, fds))
            .map_err(Fault::of_assignment)
    }

    fn initialize_indexed(
        &mut self,
        name: &str,
        items: Vec<ArrayItem>,
        append: bool,
        fds: &Descriptors,
    ) -> Result<()> {
        if matches!(name, ".zle.sgr" | ".zle.esc")
            && !self.variables.contains_key(name)
            && self.modules.resolve('p', name)
        {
            return Err(Fault::read_only(name));
        }
        if matches!(name, "mapfile" | ".zle.hlgroups")
            && !self.variables.contains_key(name)
            && self.modules.resolve('p', name)
        {
            if name == ".zle.hlgroups" && !append {
                self.hlgroups.clear();
            }
            for item in items {
                let (key, add) = item
                    .key
                    .ok_or_else(|| Fault::error("bad [key]=value syntax for associative array"))?;
                if name == "mapfile" {
                    self.mapfile_write(&key, &item.value, add, fds)?;
                } else {
                    let entry = self.hlgroups.entry(key).or_default();
                    if !add {
                        entry.clear();
                    }
                    entry.extend(item.value);
                }
            }
            return Ok(());
        }
        if !self.variables.contains_key(name) {
            self.modules.revive_parameter(name);
        }
        self.check_private_write(name)?;
        let mut p = self.for_update(name)?;
        if !self.declaring
            && matches!(p.data, Data::Scalar(_))
            && self
                .scopes
                .last()
                .is_some_and(|s| s.get(name).is_some_and(|e| e.private))
        {
            self.abort_expansion();
            return Err(Fault::error("invalid use of [key]=value assignment syntax"));
        }
        if p.readonly {
            return Err(Fault::read_only(name));
        }
        if let Data::Association(map) = &mut p.data {
            let map = Arc::make_mut(map);
            if !append {
                map.clear();
            } else if p.live && params::set_by_entry(name) {
                // An alias in the update can refer to an option under another
                // key. Reapplying untouched entries would undo that change.
                let keys: HashSet<_> = items
                    .iter()
                    .filter_map(|item| item.key.as_ref().map(|(key, _)| key))
                    .collect();
                map.retain(|key, _| keys.contains(key));
            }
            for item in items {
                let (key, add) = item
                    .key
                    .ok_or_else(|| Fault::error("bad [key]=value syntax for associative array"))?;
                map.set_or_append(key, &item.value, add);
            }
        } else {
            let mut values = if append && matches!(p.data, Data::Array(_)) {
                p.data.fields()
            } else {
                vec![]
            };
            let mut next = values.len();
            for item in items {
                let mut add = false;
                if let Some((key, cat)) = item.key {
                    let key = String::from_utf8_lossy(&key);
                    let n = self.math(&key)?.integer();
                    next = if self.options.contains_id(opt!("ksharrays")) && n >= 0 {
                        n as usize
                    } else if n > 0 {
                        (n - 1) as usize
                    } else if n < 0 {
                        (values.len() as i64 + n) as usize
                    } else {
                        usize::MAX
                    };
                    add = cat;
                    if !bounds::room_for_elements(values.len(), next) {
                        return Err(Fault::error(format!(
                            "bad subscript for direct array assignment: {key}"
                        )));
                    }
                }
                if next >= values.len() {
                    values.resize_with(next + 1, Vec::new);
                }
                if !add {
                    values[next].clear();
                }
                values[next].extend(item.value);
                next += 1;
            }
            p.data = Data::Array(values);
        }
        self.store_param(name, p, fds)
    }

    pub(super) fn prepare(
        &mut self,
        parts: &[Part<'_>],
        has_redirects: bool,
        fds: &Descriptors,
        saved: &mut HashMap<String, Saved>,
        saved_hash: &mut Option<commands::CommandTable>,
    ) -> Result<Prepared> {
        let (mut prepared, prefix) = self.prepare_words(parts, fds)?;
        self.assign_prefix(&mut prepared, prefix, has_redirects, fds, saved, saved_hash)?;
        Ok(prepared)
    }

    /// The words of a command, and the assignments before it, which are made
    /// after its redirections.
    pub(super) fn prepare_words<'p, 'w>(
        &mut self,
        parts: &'p [Part<'w>],
        fds: &Descriptors,
    ) -> Result<(Prepared, Prefix<'p, 'w>)> {
        self.substitution_status = None;
        let mut prefix = vec![];
        let mut words = vec![];
        let mut operands = vec![];
        let mut declaring = false;
        let mut reserved_declaration = false;
        let mut split_declarations = false;
        let mut precommand = None;
        let mut pending = Vec::new();
        let mut group = glob::Group::default();
        let mut generate = self.options.contains_id(opt!("glob"));
        for part in parts {
            match part {
                // A function of the same name hides the precommand, as a lookup
                // does, unless this command is already inside builtin or command.
                Part::Precommand(name @ ("builtin" | "command" | "exec" | "noglob" | "-"))
                    if self.functions.contains_key(name.as_bytes())
                        || self.disabled.builtins.contains(name.as_bytes()) =>
                {
                    pending.push(expansion::Field::literal(name.as_bytes().to_vec()));
                }
                Part::Precommand("noglob") => generate = false,
                Part::Precommand("exec") => precommand = Some("exec"),
                Part::Precommand("builtin") => precommand = Some("builtin"),
                Part::Precommand("command") => precommand = Some("command"),
                Part::Precommand("-") => precommand = Some("-"),
                // nocorrect applies to spelling while reading this command.
                // Its operands must still see (and may change) the CORRECT option.
                Part::Precommand("nocorrect") => continue,
                Part::Precommand(w) if w.replace("\\\n", "") == "nocorrect" => continue,
                Part::Precommand(p) => return Err(Fault::unsupported(format!("precommand {p}"))),
                Part::Word(w) => {
                    let fields = self.fields(w, fds, expansion::Mode::Argument)?;
                    if declaring {
                        operands.extend(fields.into_iter().map(Operand::Word));
                    } else {
                        if pending.is_empty() && !self.command_external_only(precommand) {
                            reserved_declaration = precommand.is_none()
                                && DECLARATIONS.contains(w)
                                && zeta_lex::keyword_bit(w) & !self.disabled.words != 0;
                            declaring = reserved_declaration
                                || fields
                                    .first()
                                    .and_then(|f| std::str::from_utf8(&f.bytes).ok())
                                    .is_some_and(|n| {
                                        !self.disabled.builtins.contains(n.as_bytes())
                                            && DECLARATIONS.contains(&n)
                                            || n == "private" && self.declares_private(precommand)
                                    });
                        }
                        if declaring && !self.options.contains_id(opt!("kshtypeset")) {
                            split_declarations = fields
                                .first()
                                .and_then(|f| std::str::from_utf8(&f.bytes).ok())
                                .is_some_and(|name| {
                                    self.disabled.words & zeta_lex::keyword_bit(name) != 0
                                });
                        }
                        pending.extend(fields);
                    }
                }
                Part::Assignment {
                    name,
                    value,
                    append,
                } if declaring => {
                    if split_declarations && let Value::Scalar(raw) = value {
                        // With the reserved word disabled, expand the RHS as ordinary arguments.
                        let mut fields = self
                            .fields(raw, fds, expansion::Mode::Argument)?
                            .into_iter();
                        let first = fields.next().map(|f| f.bytes).unwrap_or_default();
                        operands.push(Operand::Assign(Assignment {
                            name: name.to_string(),
                            append: *append,
                            data: Initializer::Value(Data::Scalar(first)),
                        }));
                        operands.extend(fields.map(Operand::Word));
                        continue;
                    }
                    let mut assign = self.assignment_value(name, value, *append, fds)?;
                    if name.contains(['\'', '"', '\\']) {
                        // A declaration takes the name as an ordinary word.
                        let name = self.scalar(name, fds)?;
                        assign.name = String::from_utf8_lossy(&name).into_owned();
                    }
                    operands.push(Operand::Assign(assign));
                }
                Part::Assignment {
                    name,
                    value,
                    append,
                } if !pending.is_empty() => {
                    // `private` is parsed as a declaration word so array initializers work
                    // in scripts that load zsh/param/private later. When the module is not
                    // loaded, pass any `name=value` operand through as an ordinary word.
                    let assign = self.assignment_value(name, value, *append, fds)?;
                    let mut bytes = assign.name.into_bytes();
                    if assign.append {
                        bytes.push(b'+');
                    }
                    bytes.push(b'=');
                    match assign.data {
                        Initializer::Value(v) | Initializer::Globbed(v) => {
                            bytes.extend(v.scalar());
                        }
                        Initializer::Indexed(items) => {
                            bytes.push(b'(');
                            for (i, item) in items.into_iter().enumerate() {
                                if i > 0 {
                                    bytes.push(b' ');
                                }
                                bytes.extend(item.value);
                            }
                            bytes.push(b')');
                        }
                    }
                    pending.push(expansion::Field::literal(bytes));
                }
                Part::Assignment {
                    name,
                    value,
                    append,
                } => prefix.push((*name, value, *append)),
            }
        }
        let mut pending = pending.into_iter().peekable();
        // Modifiers after the first, and quoted or expanded command names,
        // arrive as ordinary fields. Consume them before filename generation.
        let mut exec = None;
        let mut login = false;
        loop {
            match precommand {
                Some("exec") => {
                    let opts = ExecOptions::parse(&mut pending)?;
                    login |= opts.login;
                    exec = Some(opts);
                    precommand = None;
                }
                Some("-") => {
                    login = true;
                    precommand = None;
                }
                Some("command") => break,
                _ => {}
            }
            let Some(field) = pending.peek() else { break };
            let modifier = match field.bytes.as_slice() {
                b"builtin" => "builtin",
                b"command" => "command",
                b"exec" => "exec",
                b"-" => "-",
                b"noglob" => "noglob",
                _ => break,
            };
            if self.disabled.builtins.contains(&field.bytes)
                || (precommand != Some("builtin") && self.functions.contains_key(&field.bytes))
            {
                break;
            }
            if modifier == "noglob" {
                generate = false;
            } else {
                precommand = Some(modifier);
            }
            pending.next();
        }
        if exec.is_some() {
            precommand = precommand.or(Some("exec"));
        } else if login {
            precommand = precommand.or(Some("-"));
        }
        // zsh makes the file names of an external command in the child: an error
        // there fails this command alone. That of its own name ends the list.
        let in_child = |shell: &mut Self, words: &[Vec<u8>], error: Fault| {
            let child = exec.is_none() && !words.is_empty() && shell.runs_child(words, precommand);
            Fault {
                keep_command_list: error.keep_command_list || child,
                ends_list: error.ends_list && !child,
                ..error
            }
        };
        while let Some(field) = pending.next() {
            // Check the expanded word while quoted and active stars are still distinct.
            if generate
                && words.first().is_some_and(|name: &Vec<u8>| name == b"rm")
                && self.options.contains_id(opt!("interactive"))
                && self.options.contains_id(opt!("shinstdin"))
                && !self.options.contains_id(opt!("rmstarsilent"))
                && let Some(dir) = field.rm_star_directory()
                && !self.confirm_rm_star(dir, fds)?
            {
                return Err(Fault::error(""));
            }
            let jobspec = field.bytes.starts_with(b"%")
                && words.first().is_none_or(|first: &Vec<u8>| {
                    first.starts_with(b"%")
                        || matches!(
                            first.as_slice(),
                            b"jobs" | b"wait" | b"fg" | b"bg" | b"disown" | b"kill"
                        )
                });
            let unmade = (!field.syntax.is_empty()).then(|| field.bytes.clone());
            if let Err(error) =
                field.filenames(self, fds, generate && !jobspec, &mut group, &mut words)
            {
                let error = in_child(self, &words, error);
                if error.keep_command_list
                    && let Some(last) = pending.last().map(|field| field.bytes).or(unmade)
                {
                    self.previous_arg = last;
                }
                return Err(error);
            }
        }
        let mut declaration = vec![];
        for operand in operands {
            match operand {
                Operand::Word(field) => {
                    let mut values = vec![];
                    field.filenames(self, fds, generate, &mut group, &mut values)?;
                    declaration.extend(values.into_iter().map(Operand::Word));
                }
                Operand::Assign(a) => declaration.push(Operand::Assign(a)),
            }
        }
        group
            .finish()
            .map_err(|error| in_child(self, &words, error))?;
        let prepared = Prepared {
            assign_trace: Vec::new(),
            exec,
            words,
            declaration,
            reserved_declaration,
            nullcmd: parts.is_empty(),
            nullcmd_arg: None,
            precommand,
            login,
            generate,
            declaring,
        };
        Ok((prepared, prefix))
    }

    /// Prefix assignment RHSs expand in order after command arguments.
    /// A redirect-only exec keeps its descriptors but normally restores
    /// prefix assignments. A bare exec has assignment-only semantics.
    pub(super) fn assign_prefix(
        &mut self,
        prepared: &mut Prepared,
        prefix: Prefix<'_, '_>,
        has_redirects: bool,
        fds: &Descriptors,
        saved: &mut HashMap<String, Saved>,
        saved_hash: &mut Option<commands::CommandTable>,
    ) -> Result<()> {
        let Prepared {
            assign_trace,
            exec,
            words,
            precommand,
            generate,
            declaring,
            ..
        } = prepared;
        let (precommand, generate, declaring) = (*precommand, *generate, *declaring);
        // POSIX_BUILTINS keeps an assignment before a special builtin or a function;
        // before a function it is exported too.
        let posix_prefix = !prefix.is_empty() && self.options.contains_id(opt!("posixbuiltins"));
        let special = posix_prefix && self.special_builtin(words, precommand, exec.is_some());
        let function = posix_prefix
            && !special
            && !matches!(precommand, Some("command" | "builtin" | "exec"))
            && words
                .first()
                .is_some_and(|name| self.functions.contains_key(name));
        let persistent = special || function;
        let temporary = !persistent && (!words.is_empty() || exec.is_some() && has_redirects);
        // An external command's assignments are made in the child: an error
        // there fails this command alone.
        let in_child =
            temporary && !declaring && exec.is_none() && self.runs_child(words, precommand);
        if in_child
            && self.moves_command(
                prefix
                    .iter()
                    .map(|(name, ..)| name.split('[').next().unwrap()),
            )
        {
            self.move_command()?;
        }
        let scalar = prefix
            .last()
            .is_some_and(|(_, value, _)| matches!(value, Value::Scalar(_)));
        for (name, value, append) in prefix {
            let data = match value {
                Value::Scalar(raw) if generate && self.options.contains_id(opt!("globassign")) => {
                    self.glob_assignment(raw, fds)?
                }
                _ => {
                    self.assignment_value(name, value, append, fds)
                        .map_err(|error| Fault {
                            keep_command_list: error.keep_command_list || in_child,
                            ends_list: error.ends_list && !in_child,
                            ..error
                        })?
                        .data
                }
            };
            let base = name.split('[').next().unwrap();
            if temporary {
                self.revive_colon_tie(base);
                let storage = if self.variables.get(base).is_some_and(|p| p.hide_special) {
                    base
                } else {
                    params::path_scalar(base).unwrap_or(base)
                };
                if matches!(storage, "PATH" | "PATHEXT") && saved_hash.is_none() {
                    *saved_hash = Some(std::mem::take(&mut self.command_cache));
                }
                saved.entry(storage.to_owned()).or_insert_with(|| {
                    self.snapshot_binding(storage, params::BindingScope::Prefix)
                });
                if let Some(peer) = self
                    .variables
                    .get(base)
                    .and_then(|p| p.tied_to.as_ref())
                    .map(|(peer, _)| peer.clone())
                {
                    saved
                        .entry(peer.clone())
                        .or_insert_with(|| self.snapshot(&peer));
                }
                // exec.c's ADDVAR_EXPORT unsets the old parameter under KSH_ARRAYS
                // after expanding the RHS, so a whole array can be shadowed by a scalar.
                if !declaring
                    && base == name
                    && self.options.contains_id(opt!("ksharrays"))
                    && matches!(data, Initializer::Value(Data::Scalar(_)))
                    && let Some(old) = self.variables.get(base)
                    && matches!(old.data, Data::Array(_) | Data::Association(_))
                    && old.tied_to.is_none()
                    && !old.live
                    && !old.readonly
                {
                    self.variables.remove(base);
                }
            }
            if self.options.contains_id(opt!("xtrace")) {
                // Trace the expanded RHS only. Reading the parameter after a
                // subscript assignment would expose unrelated elements.
                // exec.c's addvars ends every assignment with a space.
                let line = &mut *assign_trace;
                line.extend_from_slice(name.as_bytes());
                line.extend_from_slice(if append { b"+=" } else { b"=" });
                match &data {
                    Initializer::Value(Data::Array(items))
                    | Initializer::Globbed(Data::Array(items)) => {
                        line.extend_from_slice(b"( ");
                        for item in items {
                            line.extend(params::declaration_word(item));
                            line.push(b' ');
                        }
                        line.push(b')');
                    }
                    Initializer::Indexed(items) => {
                        line.extend_from_slice(b"( ");
                        for item in items {
                            if let Some((key, add)) = &item.key {
                                line.push(b'[');
                                line.extend(params::declaration_word(key));
                                line.extend_from_slice(if *add { b"]+=" } else { b"]=" });
                            }
                            line.extend(params::declaration_word(&item.value));
                            line.push(b' ');
                        }
                        line.push(b')');
                    }
                    Initializer::Value(value) | Initializer::Globbed(value) => {
                        line.extend(params::declaration_word(&value.clone().scalar()))
                    }
                }
                line.push(b' ');
            }
            self.initialize(name, data, append, fds, temporary)
                .map_err(|mut error| {
                    error.keep_command_list &= !words.is_empty();
                    error.keep_command_list |= in_child;
                    error.ends_list &= !in_child;
                    if exec.is_some() && !words.is_empty() {
                        self.exit_without_traps();
                    }
                    if special && !self.options.contains_id(opt!("interactive")) {
                        self.exit_without_traps();
                    }
                    error
                })?;
            if !declaring && !words.is_empty() && (temporary || function || exec.is_some())
                || self.options.contains_id(opt!("allexport"))
                    && !self
                        .scopes
                        .last()
                        .is_some_and(|s| s.get(base).is_some_and(|e| e.private))
            {
                // An array that is there has nothing for a command to see.
                let array = |p: &Parameter| matches!(p.data, Data::Array(_));
                if self.variables.own(base).is_some_and(array) {
                    continue;
                }
                let mut p = self.current(base);
                if base == "RANDOM" && !p.hide_special && p.exported {
                    continue;
                }
                p.exported = true;
                self.store_param(base, p, fds)?;
            }
        }
        // Assignments alone make one trace line; before a command they share
        // a prompt and the command's line repeats it.
        if words.is_empty() && !assign_trace.is_empty() {
            self.trace_line(&std::mem::take(assign_trace), fds)?;
        }
        if words.is_empty() && scalar {
            self.previous_arg.clear();
        }
        Ok(())
    }
    /// Whether the command name stands for an external command.
    pub(super) fn runs_child(&self, words: &[Vec<u8>], precommand: Option<&str>) -> bool {
        let Some(name) = words
            .first()
            .and_then(|name| std::str::from_utf8(name).ok())
        else {
            return true;
        };
        match precommand {
            Some("builtin") => false,
            Some("command") if !self.options.contains_id(opt!("posixbuiltins")) => {
                // `-p` only sets the path, `-v` and `-V` describe.
                words
                    .iter()
                    .find(|word| *word != b"-p")
                    .is_some_and(|word| !word.starts_with(b"-"))
            }
            _ => {
                !self.functions.contains_key(name.as_bytes())
                    && !DECLARATIONS.contains(&name)
                    && (self.disabled.builtins.contains(name.as_bytes())
                        || !is_core_builtin(name) && !self.modules.available('b', name))
            }
        }
    }
    pub(super) fn trace_simple(&mut self, cmd: &Prepared, fds: &Descriptors) -> Result<()> {
        if cmd.words.is_empty() && cmd.declaration.is_empty() {
            return Ok(());
        }
        let mut words = cmd
            .words
            .iter()
            .map(|w| params::declaration_word(w))
            .collect::<Vec<_>>();
        for operand in &cmd.declaration {
            match operand {
                Operand::Word(w) => words.push(params::declaration_word(w)),
                Operand::Assign(a) => {
                    let mut text = a.name.as_bytes().to_vec();
                    text.extend_from_slice(if a.append { b"+=" } else { b"=" });
                    if let Initializer::Value(v) = &a.data {
                        text.extend(params::declaration_word(&v.clone().scalar()));
                    }
                    words.push(text);
                }
            }
        }
        let mut line = words.join(&b' ');
        if !cmd.assign_trace.is_empty() {
            if self.runs_child(&cmd.words, cmd.precommand) {
                // The child that makes these has written the prompt.
                line.splice(..0, cmd.assign_trace.iter().copied());
            } else {
                self.trace_write(&cmd.assign_trace, false, fds)?;
            }
        }
        self.trace_line(&line, fds)
    }
    pub(super) fn trace_line(&mut self, line: &[u8], fds: &Descriptors) -> Result<()> {
        self.trace_write(line, true, fds)
    }
    fn trace_write(&mut self, line: &[u8], newline: bool, fds: &Descriptors) -> Result<()> {
        let prompt = self.current("PS4").data.scalar();
        // Expanding PS4 can itself evaluate commands.
        let xtrace = self.options.remove_id(opt!("xtrace"));
        let prefix = self.expand_prompt(String::from_utf8_lossy(&prompt).into_owned(), fds);
        if xtrace {
            self.options.insert_id(opt!("xtrace"));
        }
        let Some(mut out) = self
            .source_trace_fd
            .as_deref()
            .or_else(|| platform::file(fds, 2).ok())
        else {
            return Ok(());
        };
        // In one piece, for the commands of a pipeline write at the same time.
        let mut text = prefix.into_bytes();
        text.extend(line);
        if newline {
            text.push(b'\n');
        }
        out.write_all(&text)?;
        Ok(())
    }
    pub(super) fn execute_simple(
        &mut self,
        mut cmd: Prepared,
        fds: &Descriptors,
        external: &mut bool,
        context: Option<&Command<'_>>,
    ) -> Result<Stage> {
        // `$_` is the last argument from now on, also in a function or a file
        // that this runs. The operands behind an assignment are no arguments.
        let last = cmd
            .declaration
            .iter()
            .map_while(|operand| match operand {
                Operand::Word(word) => Some(word),
                Operand::Assign(_) => None,
            })
            .last()
            .or_else(|| cmd.words.last())
            .or(cmd.nullcmd_arg.as_ref());
        if let Some(last) = last {
            self.previous_arg.clone_from(last);
        }
        if cmd.words.is_empty() && !cmd.nullcmd {
            return Ok(Stage::Finished(self.substitution_status.unwrap_or(0)));
        }
        // A command with a name supplies its own status. Only a bare
        // assignment inherits the status of a substitution in its operands.
        self.substitution_status = None;
        if let Some(name) = cmd.words.first().and_then(|n| std::str::from_utf8(n).ok())
            && !self.command_external_only(cmd.precommand)
            && (cmd.reserved_declaration || !self.disabled.builtins.contains(name.as_bytes()))
            && let Some(name) = DECLARATIONS
                .iter()
                .copied()
                .find(|&n| n == name)
                .or_else(|| {
                    (name == "private"
                        && self.declares_private(cmd.precommand)
                        && self.modules.resolve('b', "private"))
                    .then_some("private")
                })
        {
            return self
                .declarations(name, cmd.declaration, fds)
                .map(Stage::Finished);
        }
        if let [name] = cmd.words.as_slice()
            && cmd.precommand.is_none()
            && cmd.exec.is_none()
            && !cmd.login
            && self.command_redirections.is_empty()
            && self.options.contains_id(opt!("autocd"))
            && self.auto_cd_input()
            && let Some(result) = self.try_auto_cd(name, fds)
        {
            result.map(Stage::Finished)
        } else {
            // In POSIX mode simple() treats explicit exec options as a
            // request to bypass builtins. Keep its normal - and -p dispatch.
            let opts = if cmd.exec.is_none() && self.options.contains("posixbuiltins") {
                None
            } else {
                cmd.spawn_options(&self.environment)
            };
            self.simple(
                &cmd.words,
                fds,
                cmd.precommand,
                opts.as_ref(),
                external,
                context,
            )
        }
    }
    fn omits_printed_special(&self, name: &str) -> bool {
        // A localized read-only special has its own declaration to print.
        params::readonly_special(name)
            && !self.variables.get(name).is_some_and(|p| p.hide_special)
            && !self.scopes.iter().any(|scope| scope.contains_key(name))
    }

    /// Render the printed declaration for a selected binding.
    fn write_printed_declaration(
        &self,
        out: &mut impl Write,
        name: &str,
        mut p: Parameter,
        one_per_line: bool,
        named: bool,
    ) -> Result<()> {
        let show_base = !p.hide_special
            && params::special_type(name).is_some_and(params::SpecialType::numeric)
            && !(named && name == "SHLVL");
        if let Some(table) = self.table_parameter(name) {
            if table.readonly {
                return Ok(());
            }
            p.unset = true;
        } else if p.hide_special
            && !params::readonly_special(name)
            && modules::table_parameter(name).is_none()
            && !self
                .scopes
                .iter()
                .rev()
                .find_map(|scope| scope.get(name))
                .is_some_and(|entry| entry.private)
        {
            p.hide_special = false;
        }
        // zsh makes the zle parameters at the widget's own level.
        let local = self
            .scopes
            .last()
            .is_some_and(|scope| scope.contains_key(name))
            || self
                .editor
                .as_ref()
                .is_some_and(|editor| editor.parameter(name).is_some());
        let command = if p.exported && local {
            "local"
        } else if p.exported && matches!(p.data, Data::Scalar(_)) {
            "export"
        } else if !local && !self.scopes.is_empty() {
            "typeset -g"
        } else {
            "typeset"
        };
        let peer = self.listed_tied_peer(name, &p);
        out.write_all(&p.listed_declaration(
            name,
            one_per_line,
            command,
            peer.as_deref(),
            show_base,
        ))?;
        writeln!(out)?;
        Ok(())
    }

    fn declarations(
        &mut self,
        mut kind: &'static str,
        args: Vec<Operand>,
        fds: &Descriptors,
    ) -> Result<i32> {
        // zsh/param/private swaps local's handler for private's: once it is
        // loaded, `local -P` declares private parameters (param_private.c).
        let invoked = kind;
        if kind == "local" && self.modules.loaded.contains_key("zsh/param/private") {
            for arg in &args {
                match arg {
                    Operand::Word(v) if v == b"--" => break,
                    Operand::Word(v) if v.first() == Some(&b'-') && v.len() > 1 => {
                        if v[1..].contains(&b'P') {
                            kind = "private";
                            break;
                        }
                    }
                    Operand::Word(v) if v.first() == Some(&b'+') && v.len() > 1 => {}
                    _ => break,
                }
            }
        }
        check_options(
            kind,
            args.iter().map_while(|arg| match arg {
                Operand::Word(v) => Some(v.as_slice()),
                Operand::Assign(_) => None,
            }),
        )
        .map_err(|e| Fault {
            builtin: Some(invoked),
            ..e
        })?;
        let mut options = true;
        let mut flags = String::new();
        let mut remove = String::new();
        let mut precision = None;
        let mut width = 0;
        let mut keys = vec![];
        let mut names_only = false;
        let mut tie_separator = None;
        let mut args = args.into_iter().peekable();
        while let Some(arg) = args.next() {
            match arg {
                Operand::Word(v)
                    if options
                        && keys.is_empty()
                        && (v.starts_with(b"-") || v.starts_with(b"+")) =>
                {
                    let s = String::from_utf8_lossy(&v);
                    if matches!(&*s, "--" | "-" | "+") {
                        names_only |= s == "+";
                        options = false;
                        continue;
                    }
                    let mut end = s.find(|c: char| c.is_ascii_digit()).unwrap_or(s.len());
                    if end == s.len()
                        && let Some(Operand::Word(next)) = args.peek()
                        && next.first().is_some_and(u8::is_ascii_digit)
                        && let Some(at) = s.find(['E', 'F', 'L', 'R', 'Z', 'i'])
                    {
                        // The first letter that takes a number takes the next
                        // word, and the letters after it are lost.
                        end = at + 1;
                    } else if end < s.len() {
                        let amount = s[end..]
                            .parse::<usize>()
                            .map_err(|_| Fault::error("invalid precision"))?
                            .min(1000);
                        if s[..end].ends_with(['L', 'R', 'Z']) {
                            width = amount;
                        } else {
                            precision = Some(amount);
                        }
                    }
                    let target = if s.starts_with('-') {
                        &mut flags
                    } else {
                        &mut remove
                    };
                    // A separate -P selects private, it isn't a lone dash
                    // terminating the following declaration flags.
                    target.extend(s[1..end].chars().filter(|&c| c != 'P' && c != '-'));
                }
                Operand::Word(v) => {
                    if flags.contains('T') && keys.len() == 2 && tie_separator.is_none() {
                        tie_separator = Some(v.first().copied().unwrap_or(0));
                        continue;
                    }
                    let s = String::from_utf8_lossy(&v);
                    if keys.is_empty()
                        && flags.ends_with(['i', 'F', 'E', 'L', 'R', 'Z'])
                        && !v.is_empty()
                        && v.iter().all(u8::is_ascii_digit)
                    {
                        let amount = s
                            .parse::<usize>()
                            .map_err(|_| Fault::error("invalid numeric argument"))?
                            .min(1000);
                        if flags.ends_with(['L', 'R', 'Z']) {
                            width = amount;
                        } else {
                            precision = Some(amount);
                        }
                        continue;
                    }
                    if let Some((n, v)) = s.split_once('=') {
                        keys.push((
                            n.to_owned(),
                            Some((Initializer::Value(Data::Scalar(v.as_bytes().into())), false)),
                        ));
                    } else {
                        keys.push((s.into_owned(), None));
                    }
                }
                Operand::Assign(a) => keys.push((a.name, Some((a.data, a.append)))),
            }
        }
        if flags.contains('f') && flags.contains('u') && !keys.is_empty() && !flags.contains('m') {
            let mut args = vec![format!("-{}", flags.replace('f', "")).into_bytes()];
            args.extend(keys.into_iter().map(|(name, _)| name.into_bytes()));
            return self.function_builtin("autoload", &args, fds);
        }
        if remove.contains('f') || flags.contains('f') {
            let mut selected = std::collections::BTreeSet::new();
            let mut missing = false;
            let changing_trace = !keys.is_empty()
                && (flags.contains(['T', 't', 'W']) || remove.contains(['T', 't', 'W']));
            if keys.is_empty() {
                selected.extend(self.functions.keys().cloned());
            }
            for (spec, _) in keys {
                let pattern = self.compile_pattern(spec.as_bytes())?;
                missing |= !changing_trace
                    && !flags.contains('m')
                    && !remove.contains('m')
                    && !self.functions.contains_key(spec.as_bytes());
                selected.extend(
                    self.functions
                        .keys()
                        .filter(|k| {
                            if flags.contains('m') || remove.contains('m') {
                                pattern.matches(k)
                            } else {
                                k.as_slice() == spec.as_bytes()
                            }
                        })
                        .cloned(),
                );
            }
            let ascii = self.ascii_locale();
            let mut out = io::BufWriter::new(platform::file(fds, 1)?);
            for name in selected {
                if changing_trace {
                    let f = self.functions.get_mut(&name).unwrap();
                    f.trace.set(&flags, true);
                    f.trace.set(&remove, false);
                    continue;
                }
                if remove.contains('f') {
                    out.write_all(&name)?;
                } else {
                    self.functions[&name].print_definition(&name, "\t", ascii, &mut out)?;
                }
                out.write_all(b"\n")?;
            }
            out.flush()?;
            return Ok(missing.into());
        }
        // Both signs of -p request declarations, including with attribute filters.
        if remove.contains('p') {
            flags.push('p');
            remove.retain(|c| c != 'p');
        }
        let posix = self.options.contains_id(opt!("posixbuiltins"));
        let posix_listing = posix && matches!(kind, "export" | "readonly");
        if posix_listing && !keys.is_empty() {
            // With operands, POSIX export and readonly ignore -p.
            flags.retain(|c| c != 'p');
        }
        if keys.is_empty() {
            let implicit = match kind {
                "integer" => "i",
                "float" => "E",
                "readonly" => "r",
                "export" => "x",
                _ => "",
            };
            let mut attributes = implicit.to_owned();
            attributes.extend(
                flags
                    .chars()
                    .chain(remove.chars())
                    .filter(|c| "aiEFALRZlurtxUhTHn".contains(*c)),
            );
            let declarations = flags.contains('p');
            let names_only = names_only || !remove.is_empty();
            let mut out = io::BufWriter::new(platform::file(fds, 1)?);
            let names: Vec<_> = self
                .parameter_names()
                .into_iter()
                .map(str::to_owned)
                .collect();
            for name in &names {
                let name = name.as_str();
                if posix && !params::identifier(name) {
                    continue;
                }
                if kind == "private"
                    && !self
                        .scopes
                        .last()
                        .is_some_and(|scope| scope.get(name).is_some_and(|entry| entry.private))
                {
                    continue;
                }
                let quoted = listing_name(name);
                if self.parameter_autoload(name) {
                    if attributes.is_empty() && !declarations {
                        writeln!(out, "undefined {quoted}")?;
                    }
                    continue;
                }
                if declarations && self.omits_printed_special(name) {
                    continue;
                }
                let mut p = self.listed_parameter(name, attributes.is_empty() && !names_only);
                if p.unset && (p.is_unset_special(name) || p.hide_special && !p.declared) {
                    continue;
                }
                if !attributes.is_empty() {
                    // The type of some parameters is known only with their value.
                    self.populate_listing_value(name, &mut p);
                    if !attributes.chars().any(|flag| p.has_attribute(flag)) {
                        continue;
                    }
                }
                if declarations {
                    if posix_listing {
                        if match p.data {
                            Data::Array(_) => !attributes.contains('a'),
                            Data::Association(_) => !attributes.contains('A'),
                            Data::Scalar(_) => false,
                        } {
                            continue;
                        }
                        write!(out, "{kind} ")?;
                        out.write_all(&p.assignment_text(name, precision == Some(1), false))?;
                        writeln!(out)?;
                    } else {
                        self.write_printed_declaration(
                            &mut out,
                            name,
                            p,
                            precision == Some(1),
                            false,
                        )?;
                    }
                } else if !attributes.is_empty() {
                    if p.unset && p.reference_depth.is_none() {
                        continue;
                    }
                    if names_only {
                        writeln!(out, "{quoted}")?;
                    } else {
                        out.write_all(&p.assignment_text(&quoted, false, false))?;
                        writeln!(out)?;
                    }
                } else if matches!(kind, "typeset" | "local" | "private") {
                    let local = self.scopes.iter().any(|scope| scope.contains_key(name));
                    let description = p.type_description(name, local);
                    out.write_all(description.strip_suffix(name).unwrap_or("").as_bytes())?;
                    if names_only || p.unset || p.hide_value {
                        writeln!(out, "{quoted}")?;
                    } else {
                        out.write_all(&listed_assignment(&p, &quoted))?;
                        writeln!(out)?;
                    }
                }
            }
            out.flush()?;
            return Ok(0);
        }
        if (flags == "m" && remove.is_empty() || remove == "m" && flags.is_empty())
            && !keys.is_empty()
            && keys.iter().all(|(_, value)| value.is_none())
        {
            let mut out = platform::file(fds, 1)?;
            for (spec, _) in keys {
                let pattern = self.compile_pattern(spec.as_bytes())?;
                let names: Vec<_> = self
                    .parameter_names()
                    .into_iter()
                    .filter(|name| pattern.matches(name.as_bytes()))
                    .map(str::to_owned)
                    .collect();
                for name in &names {
                    let quoted = listing_name(name);
                    if self.parameter_autoload(name) {
                        if remove == "m" {
                            writeln!(out, "undefined {quoted}")?;
                        } else {
                            writeln!(out, "{quoted}")?;
                        }
                        continue;
                    }
                    let p = self.listed_parameter(name, remove != "m");
                    if p.unset && !(remove == "m" && p.declared) {
                        continue;
                    }
                    if remove == "m" {
                        let local = self.scopes.iter().any(|s| s.contains_key(name));
                        let description = p.type_description(name, local);
                        let attributes = description.strip_suffix(name).unwrap_or("");
                        writeln!(out, "{attributes}{quoted}")?;
                    } else {
                        out.write_all(&listed_assignment(&p, &quoted))?;
                        out.write_all(b"\n")?;
                    }
                }
            }
            return Ok(0);
        }
        let pattern_declaration = flags.contains('m') || remove.contains('m');
        if pattern_declaration {
            let mut matched = std::collections::BTreeSet::new();
            for (spec, value) in keys {
                if value.is_some() {
                    return Err(Fault::error("assignment with pattern declaration"));
                }
                let pattern = self.compile_pattern(spec.as_bytes())?;
                matched.extend(
                    self.parameter_names()
                        .into_iter()
                        .filter(|n| {
                            pattern.matches(n.as_bytes())
                                // `-h` makes local ones of `$#`, `$?` and so on too.
                                && (flags.contains(['p', 'h']) || params::identifier(n))
                        })
                        .map(str::to_owned),
                );
            }
            // A hidden local stands apart from the tied scalar, so -h takes path too.
            let hide = flags.contains('h');
            keys = matched
                .into_iter()
                .filter(|n| {
                    flags.contains('p')
                        || hide
                        || params::path_scalar(n)
                            .is_none_or(|upper| !self.environment.names().any(|v| v == upper))
                })
                .map(|n| (n, None))
                .collect();
            // Pattern printing walks zsh's parameter hash buckets (initial size 151).
            if flags.contains('p') {
                keys.sort_by_key(|(name, _)| {
                    name.bytes().fold(0u32, |hash, byte| {
                        hash.wrapping_mul(33).wrapping_add(u32::from(byte))
                    }) % 151
                });
            }
            flags.retain(|c| c != 'm');
            remove.retain(|c| c != 'm');
        }
        let builtin = DECLARATIONS
            .iter()
            .copied()
            .find(|&cmd| cmd == kind)
            .or_else(|| (kind == "private").then_some("private"));
        // What names no parameter: a digit in front, or anything else.
        let invalid_name = |name: &str| Fault {
            builtin,
            ..Fault::ends_list(if name.starts_with(|c: char| c.is_ascii_digit()) {
                format!("not an identifier: {name}")
            } else {
                format!("not valid in this context: {name}")
            })
        };
        let tie = if flags.contains('T') {
            if keys.len() == 2 && !flags.contains('p') {
                let array = |i: usize| {
                    let value = keys[i].1.as_ref()?;
                    Some(!matches!(value.0, Initializer::Value(Data::Scalar(_))))
                };
                let (scalar, name) = (&keys[0].0, &keys[1].0);
                let failure = if keys[0].1.as_ref().is_some_and(|(_, append)| *append) {
                    return Err(invalid_name(&format!("{scalar}+")));
                } else if array(0) == Some(true) {
                    Fault::error(format!("first argument of tie must be scalar: {scalar}"))
                } else if array(1) == Some(false) {
                    Fault::error(format!("second argument of tie must be array: {name}"))
                } else if scalar == name {
                    Fault::ends_list(format!("can't tie a variable to itself: {scalar}"))
                } else if scalar.contains('[') || name.contains('[') {
                    Fault::ends_list(format!("can't tie array elements: {scalar}"))
                } else if array(0).is_some() && array(1).is_some() {
                    Fault::ends_list(format!("only one tied parameter can have value: {scalar}"))
                } else {
                    Fault::error("")
                };
                if !failure.message.is_empty() {
                    return Err(Fault { builtin, ..failure });
                }
            }
            if keys.len() != 2 {
                return Err(Fault {
                    builtin: DECLARATIONS
                        .iter()
                        .copied()
                        .find(|&cmd| cmd == kind)
                        .or_else(|| (kind == "private").then_some("private")),
                    ..Fault::error(if keys.len() < 2 {
                        "-T requires names of scalar and array"
                    } else {
                        "too many arguments for -T"
                    })
                });
            }
            let sep = tie_separator.unwrap_or(b':');
            let (scalar, array) = (&keys[0].0, &keys[1].0);
            // A special tied pair ties only to its own partner, and a name a
            // local hides with -h is no longer special.
            let special = |name: &str| {
                params::special_tie_partner(name)
                    .filter(|_| !self.variables.get(name).is_some_and(|p| p.hide_special))
            };
            for (name, other) in [(scalar, array), (array, scalar)] {
                if let Some(partner) = special(name)
                    && (other != partner || special(other).is_none())
                {
                    return Err(Fault {
                        builtin: DECLARATIONS
                            .iter()
                            .copied()
                            .find(|&cmd| cmd == kind)
                            .or_else(|| (kind == "private").then_some("private")),
                        ..Fault::error(format!(
                            "{name} special parameter can only be tied to special parameter {partner}"
                        ))
                    });
                }
            }
            if special(scalar).is_some() && sep != b':' {
                return Err(Fault {
                    builtin: DECLARATIONS.iter().copied().find(|&cmd| cmd == kind),
                    ..Fault::error("cannot change the join character of special tied parameters")
                });
            }
            Some((scalar.clone(), array.clone(), sep))
        } else {
            None
        };
        let mut status = 0;
        for (target, value) in keys {
            let name = target.split('[').next().unwrap();
            if flags.contains('p') && self.omits_printed_special(name) {
                continue;
            }
            if !params::identifier(name)
                && name != "0"
                && !params::readonly_special(name)
                && !((flags.contains('p') || pattern_declaration)
                    && self.has_listed_parameter(name))
                || !flags.contains('p') && !params::nameable(name)
            {
                return Err(invalid_name(name));
            }
            if value.as_ref().is_some_and(|(_, append)| *append) {
                // A declaration knows no `+=`: the plus belongs to the name.
                return Err(invalid_name(&format!("{target}+")));
            }
            // A module's clock special lives outside `variables`; its hide flag
            // is all `typeset [+-]h` may change.
            let module_special = !self.variables.contains_key(name)
                && matches!(name, "EPOCHSECONDS" | "EPOCHREALTIME" | "epochtime")
                && self.modules.available('p', name);
            if module_special
                && value.is_none()
                && kind == "typeset"
                && matches!(
                    (flags.replace('g', "").as_str(), remove.as_str()),
                    ("h", "") | ("", "h")
                )
            {
                if remove == "h" {
                    self.unhidden_specials.insert(name.to_owned());
                } else {
                    self.unhidden_specials.remove(name);
                }
                continue;
            }
            if self.parameter_autoload(name) {
                if pattern_declaration
                    && !flags.contains('p')
                    && (flags.contains(['a', 'A', 'i', 'E', 'F', 'T', 'n'])
                        || remove.contains(['a', 'A', 'i', 'E', 'F', 'T', 'n']))
                {
                    return Err(Fault {
                        builtin: Some(invoked),
                        ends_list: true,
                        ..Fault::error(format!("{name}: can't change type of autoloaded parameter"))
                    });
                }
                if pattern_declaration || flags.contains('p') {
                    continue;
                }
                if value.is_none()
                    && flags.is_empty()
                    && remove.is_empty()
                    && matches!(kind, "typeset" | "local")
                    && self
                        .scopes
                        .last()
                        .is_none_or(|scope| scope.contains_key(name))
                {
                    if !self.options.contains_id(opt!("typesetsilent")) {
                        writeln!(platform::file(fds, 1)?, "{name}")?;
                    }
                    continue;
                }
            }
            if flags.contains('p') {
                if self
                    .variables
                    .get(name)
                    .is_some_and(|p| p.is_unset_special(name))
                {
                    continue;
                }
                if !self.variables.contains_key(name)
                    && !self.has_listed_parameter(name)
                    && self.get(name).is_none()
                {
                    if self.scopes.iter().any(|scope| scope.contains_key(name))
                        || params::special_type(name).is_some()
                    {
                        continue;
                    }
                    status = self.report_at(
                        Fault {
                            builtin: Some(invoked),
                            ..Fault::error(format!("no such variable: {name}"))
                        },
                        fds,
                        self.line,
                    );
                    continue;
                }
                let p = self.listed_parameter(name, true);
                self.write_printed_declaration(
                    &mut platform::file(fds, 1)?,
                    name,
                    p,
                    precision == Some(1),
                    !pattern_declaration,
                )?;
                continue;
            }
            self.ensure_colon_tie(name);
            let mut p = self.current_for_declaration(name);
            let table = self.table_parameter(name);
            let global = flags.contains('g')
                || kind == "export"
                || kind == "readonly" && posix
                || !matches!(kind, "local" | "private")
                    && (flags.contains('x') || remove.contains('x'))
                    && !remove.contains('g')
                    && self.options.contains_id(opt!("globalexport"));
            let new_local = !global && self.scopes.last().is_some_and(|s| !s.contains_key(name));
            // `local -A +h commands` keeps showing the shell's own table.
            if new_local
                && remove.contains('h')
                && value.is_none()
                && !flags.contains(|c| !matches!(c, 'a' | 'A'))
                && table.is_some_and(|table| {
                    flags.is_empty() || flags.contains(if table.array { 'a' } else { 'A' })
                })
            {
                continue;
            }
            let created = new_local || p.unset || !self.variables.contains_key(name);
            if let Some(scope) = self.scopes.last() {
                // private creates a new binding. An ordinary local at this
                // level cannot be promoted, and specials require explicit -h.
                if kind == "private"
                    && (scope.get(name).is_some_and(|s| !s.private)
                        || new_local && !flags.contains('h') && self.private_needs_hide(name, &p))
                {
                    self.abort_expansion();
                    return Err(Fault {
                        builtin: Some("private"),
                        ..Fault::error(format!("can't change scope of existing param: {name}"))
                    });
                }
                if matches!(kind, "local" | "typeset")
                    && scope.get(name).is_some_and(|s| s.private)
                    && !matches!(p.data, Data::Scalar(_))
                    && matches!(value, Some((Initializer::Value(Data::Scalar(_)), _)))
                {
                    self.abort_expansion();
                    return Err(Fault {
                        builtin: Some(if kind == "local" { "local" } else { "typeset" }),
                        ..Fault::error(format!("{name}: inconsistent type for assignment"))
                    });
                }
            }
            if let Some((initializer, false)) = &value
                && tie.is_none()
                && target == name
                && table.is_none()
                && !params::readonly_special(name)
                && !flags.contains(['n', 'm'])
            {
                let array = !matches!(initializer, Initializer::Value(Data::Scalar(_)));
                let numeric =
                    flags.contains(['i', 'F', 'E']) || matches!(kind, "integer" | "float");
                let was_array = !new_local
                    && !numeric
                    && (matches!(p.data, Data::Array(_)) && !remove.contains('a')
                        || matches!(p.data, Data::Association(_)) && !remove.contains('A'));
                let reason = if array && numeric {
                    Some(if new_local || p.unset || self.get(name).is_none() {
                        "inconsistent type for assignment"
                    } else {
                        "can't assign array value to non-array"
                    })
                } else if !array && (flags.contains(['a', 'A']) || was_array) {
                    Some("inconsistent type for assignment")
                } else {
                    None
                };
                if let Some(reason) = reason {
                    return Err(Fault {
                        ends_list: true,
                        builtin: DECLARATIONS.iter().copied().find(|&cmd| cmd == kind),
                        ..Fault::error(format!("{name}: {reason}"))
                    });
                }
            }
            let hide_local = new_local && (flags.contains('h') || kind == "private");
            let unhidden = !p.hide_special && !hide_local;
            let special = unhidden && params::readonly_special(name);
            let special_type = unhidden.then(|| params::special_type(name)).flatten();
            let integer_declaration = flags.contains('i') || kind == "integer";
            let float_declaration = flags.contains(['F', 'E']) || kind == "float";
            let numeric_declaration = integer_declaration || float_declaration;
            if special || special_type.is_some() {
                let integer = matches!(p.number, Numeric::Integer(_));
                let array = special_type.is_none() && matches!(p.data, Data::Array(_));
                let seconds = special_type == Some(params::SpecialType::Seconds);
                let removes_number = match p.number {
                    Numeric::Integer(_) => remove.contains('i'),
                    Numeric::Fixed(_) => remove.contains('F'),
                    Numeric::Scientific(_) => remove.contains('E'),
                    Numeric::None => false,
                };
                let posix = self.options.contains_id(opt!("posixbuiltins"));
                let redeclared = posix && kind != "readonly" && !flags.contains('r');
                let array_value = value.as_ref().is_some_and(|(v, _)| {
                    matches!(
                        v,
                        Initializer::Indexed(_) | Initializer::Value(Data::Array(_))
                    )
                });
                let reason = if array_value && !array {
                    Some(if integer_declaration {
                        "can't assign array value to non-array"
                    } else {
                        "can't assign array value to non-array special"
                    })
                } else if flags.contains('h') {
                    Some("can't change parameter attribute")
                } else if special && remove.contains('r')
                    || removes_number && !(seconds && numeric_declaration)
                    || array && remove.contains('a')
                    || integer_declaration && float_declaration
                    || !seconds && (!integer && integer_declaration || float_declaration)
                    || !array && flags.contains('a')
                    || flags.contains(['A', 'n'])
                    || flags.contains('T')
                        && (special || special_type.is_some_and(params::SpecialType::numeric))
                {
                    Some("can't change type of a special parameter")
                } else if array && value.is_some() && !array_value && !redeclared && !new_local {
                    Some("inconsistent type for assignment")
                } else {
                    None
                };
                if let Some(reason) = reason {
                    self.abort_expansion();
                    return Err(Fault {
                        builtin: DECLARATIONS.iter().copied().find(|&cmd| cmd == kind),
                        ..Fault::error(format!("{name}: {reason}"))
                    });
                }
                if value.is_some() && !params::identifier(name) && name != "0" {
                    return Err(Fault::ends_list(format!("not an identifier: {name}")));
                }
                if special && (value.is_some() || redeclared) {
                    self.abort_expansion();
                    // Native typeset succeeds in creating the local binding
                    // even though its initializer aborts the command list.
                    return Err(Fault {
                        code: i32::from(!new_local || posix),
                        ..Fault::read_only(name)
                    });
                }
            }
            if value.is_none()
                && flags.is_empty()
                && remove.is_empty()
                && (matches!(kind, "typeset" | "local")
                    && self
                        .scopes
                        .last()
                        .is_none_or(|scope| scope.contains_key(name))
                    || kind == "private"
                        && self
                            .scopes
                            .last()
                            .is_none_or(|scope| scope.get(name).is_some_and(|s| s.private)))
                && if name == "RANDOM" && unhidden {
                    !p.unset
                } else {
                    self.get(name).is_some()
                }
            {
                if !self.options.contains_id(opt!("typesetsilent")) {
                    let mut out = platform::file(fds, 1)?;
                    if name == "RANDOM" && unhidden {
                        self.populate_listing_value(name, &mut p);
                    }
                    out.write_all(&listed_assignment(&p, name))?;
                    writeln!(out)?;
                }
                continue;
            }
            let mut declare_unset = value.is_none()
                && (kind == "readonly" && posix
                    || self.options.contains_id(opt!("typesettounset")))
                && self.get(name).is_none();
            // Unset can leave an empty local slot to keep the outer binding
            // hidden. A new ordinary declaration starts with fresh attributes.
            if p.unset
                && p.hide_special
                && !p.declared
                && table.is_none()
                && !self.private_needs_hide(name, &Parameter::default())
            {
                p = Parameter::default();
            }
            if flags.contains('n') && target != name {
                return Err(Fault::error(format!(
                    "{target}: reference variable cannot be an array"
                )));
            }
            let readonly = kind == "readonly" || flags.contains('r');
            if !self.scopes.is_empty() && !global {
                // An unhidden special stays special, and readonly, when made local.
                if module_special
                    && value.is_some()
                    && self.unhidden_specials.contains(name)
                    && !flags.contains('h')
                {
                    self.abort_expansion();
                    return Err(Fault::read_only(name));
                }
                if target != name && !self.scopes.last().unwrap().contains_key(name) {
                    return Err(Fault {
                        ends_list: true,
                        builtin: DECLARATIONS
                            .iter()
                            .copied()
                            .find(|&cmd| cmd == kind)
                            .or_else(|| (kind == "private").then_some("private")),
                        ..Fault::error(format!(
                            "{target}: can't create {} array elements",
                            if readonly { "readonly" } else { "local" }
                        ))
                    });
                }
                if new_local {
                    self.ensure_colon_tie(name);
                    p = self.current_for_declaration(name);
                    let binding_scope = if hide_local {
                        params::BindingScope::Hidden
                    } else {
                        params::BindingScope::Local
                    };
                    let mut saved = self.snapshot_binding(name, binding_scope);
                    saved.private = kind == "private";
                    self.scopes
                        .last_mut()
                        .unwrap()
                        .insert(name.to_owned(), saved);
                    // A local of one half of a colon-tied special locals both.
                    if !hide_local
                        && params::colon_tied_pair(name).is_some()
                        && let Some((peer, sep)) = p.tied_to.clone()
                    {
                        let peer_saved = (!self.scopes.last().unwrap().contains_key(&peer))
                            .then(|| self.snapshot(&peer));
                        if let Some(peer_saved) = peer_saved {
                            self.scopes
                                .last_mut()
                                .unwrap()
                                .insert(peer.clone(), peer_saved);
                            let mut other = self.current(&peer);
                            other.tied_to = Some((name.to_owned(), sep));
                            self.variables.insert(peer, other);
                        }
                    }
                    // A local ID is the process's own, also after `unset`.
                    if p.is_unset_special(name)
                        && self.credentials.is_some()
                        && name != "USERNAME"
                        && privileges::is_identity(name)
                    {
                        let id = self.identity(name);
                        p.data = Data::Scalar(id.to_string().into_bytes());
                        p.numeric_value = Some(arithmetic::Number::Int(id.into()));
                    }
                    p = if !special && special_type.is_some_and(params::SpecialType::numeric) {
                        let reset = !p.readonly
                            && !privileges::is_identity(name)
                            && !matches!(name, "HISTSIZE" | "SAVEHIST");
                        Parameter {
                            data: if reset {
                                Data::Scalar(b"0".to_vec())
                            } else {
                                p.data
                            },
                            number: p.number,
                            numeric_value: if reset {
                                Some(arithmetic::Number::Int(0))
                            } else {
                                p.numeric_value
                            },
                            readonly: p.readonly,
                            ..Default::default()
                        }
                    } else if special
                        || unhidden
                            && params::special_tie_partner(name).is_some_and(|peer| {
                                (params::path_scalar(name).is_some()
                                    || params::path_scalar(peer).is_some())
                                    && self.scopes.last().unwrap().contains_key(peer)
                                    && !self.current(peer).hide_special
                            })
                    {
                        p
                    } else {
                        Parameter::default()
                    };
                    declare_unset =
                        value.is_none() && self.options.contains_id(opt!("typesettounset"));
                }
            }
            if target != name && (readonly || numeric_declaration) && p.reference_depth.is_none() {
                return Err(Fault {
                    ends_list: true,
                    builtin: DECLARATIONS.iter().copied().find(|&cmd| cmd == kind),
                    ..Fault::error(format!(
                        "{target}: {}",
                        if readonly {
                            "can't create readonly array elements"
                        } else {
                            "inconsistent array element or slice assignment"
                        }
                    ))
                });
            }
            // An element makes its array, as an assignment does, and takes none of
            // the attributes.
            if target != name
                && !flags.contains(['a', 'A', 'n', 'T'])
                && p.reference_depth.is_none()
                && matches!(value, Some((Initializer::Value(Data::Scalar(_)), _)))
                && self.get(name).is_none()
                && let Some((data, append)) = value
            {
                self.initialize(&target, data, append, fds, false)?;
                continue;
            }
            if p.readonly
                && !special
                && (value.is_some()
                    || remove.contains(['r', 'i', 'F', 'E'])
                    || numeric_declaration
                    || flags.contains(['a', 'A', 'n']))
            {
                return Err(Fault::read_only(name));
            }
            if remove.contains('T') && p.tied_to.is_some() {
                return Err(Fault {
                    builtin: Some("typeset"),
                    ..Fault::error("use unset to remove tied variables")
                });
            }
            if p.reference_depth.is_some() && (flags == "t" || remove == "t") && value.is_none() {
                if p.data.clone().scalar().is_empty() {
                    status = self.report_at(
                        Fault::error(format!("{name}: can't change type of a named reference")),
                        fds,
                        self.line,
                    );
                } else {
                    self.with_reference(name, |sh, dest| {
                        if !sh.variables.contains_key(dest) && sh.environment.get(dest).is_none() {
                            let saved = sh.snapshot(dest);
                            if let Some(scope) = sh.scopes.last_mut() {
                                scope.entry(dest.to_owned()).or_insert(saved);
                            }
                        }
                        let mut target = sh.current(dest);
                        target.unset |= sh.options.contains_id(opt!("typesettounset"))
                            && sh.get(dest).is_none();
                        target.tagged = flags == "t";
                        sh.store_single(dest, target)
                    })?;
                }
                continue;
            }
            let changes_type = flags.contains('n')
                || flags.contains('a') && !matches!(p.data, Data::Array(_))
                || flags.contains('A') && !matches!(p.data, Data::Association(_))
                || match p.number {
                    Numeric::Integer(_) => remove.contains('i') || float_declaration,
                    Numeric::Fixed(_) => remove.contains('F') || integer_declaration,
                    Numeric::Scientific(_) => remove.contains('E') || integer_declaration,
                    Numeric::None => numeric_declaration,
                };
            // Another type starts afresh.
            if changes_type && numeric_declaration && special_type.is_none() {
                p.case = None;
                p.justification = None;
                p.tagged = false;
            }
            if changes_type && value.is_none() && special_type.is_none() && p.tied_to.is_none() {
                if numeric_declaration && !matches!(p.data, Data::Scalar(_)) {
                    p.data = Data::Scalar(b"0".into());
                } else if flags.contains('a') && matches!(p.data, Data::Association(_)) {
                    p.data = Data::Array(Vec::new());
                }
            }
            p.hide_attribute =
                (flags.contains('h') || p.hide_attribute && !changes_type) && !remove.contains('h');
            if flags.contains('n') {
                if flags.chars().any(|c| !"nghHru".contains(c)) {
                    return Err(Fault::error("invalid named reference"));
                }
                let depth = self.scopes.len();
                p.reference_upscope = flags.contains('u');
                p.reference_depth = Some(depth.saturating_sub(usize::from(p.reference_upscope)));
                p.readonly |= flags.contains('r');
                let uninitialized = value.is_none();
                let data = match value {
                    None => p.data.clone(),
                    Some((Initializer::Value(v), false)) => v,
                    _ => return Err(Fault::error("invalid named reference")),
                };
                if uninitialized
                    && matches!(&data, Data::Scalar(v) if v.is_empty())
                    && (declare_unset || p.unset || self.get(name).is_none())
                {
                    p.unset = true;
                    self.store_single(name, p)?;
                } else {
                    self.set_reference(name, data, p, fds)?;
                }
                continue;
            }
            if p.reference_depth.is_some()
                && !global
                && value.is_some()
                && flags.is_empty()
                && remove.is_empty()
            {
                let (dest, hidden) = self.reference_binding(name)?;
                if dest != name && hidden.is_none() && self.get(&dest).is_none() {
                    let saved = self.snapshot(&dest);
                    if let Some(scope) = self.scopes.last_mut() {
                        scope.entry(dest).or_insert(saved);
                    }
                    // The declaration creates the referent in this frame.
                    p.reference_depth = Some(self.scopes.len());
                }
            }
            if remove.contains('n') && p.reference_depth.take().is_some() {
                // The reference stores its target's name even when the target is unset.
                declare_unset = false;
            }
            if let Some((scalar, array, sep)) = &tie {
                let peer = if name == array { scalar } else { array };
                if name == scalar && p.readonly && p.tied_to.is_none() {
                    return Err(Fault {
                        code: 0,
                        ..Fault::read_only(name)
                    });
                }
                if let Some((previous, separator)) = &p.tied_to {
                    if name == scalar && !matches!(p.data, Data::Scalar(_)) {
                        return Err(Fault {
                            builtin: DECLARATIONS.iter().copied().find(|&cmd| cmd == kind),
                            ..Fault::error(format!("already tied as non-scalar: {name}"))
                        });
                    }
                    if previous != peer {
                        let role = if name == scalar { "scalar" } else { "array" };
                        return Err(Fault {
                            builtin: DECLARATIONS.iter().copied().find(|&cmd| cmd == kind),
                            ..Fault::error(format!("can't tie already tied {role}: {name}"))
                        });
                    }
                    if p.readonly && separator != sep {
                        return Err(Fault::read_only(name));
                    }
                }
                if name == array {
                    if readonly && value.is_some() {
                        self.abort_expansion();
                        return Err(Fault::read_only(name));
                    }
                    // A multi-element array keeps its fields when the join character
                    // changes. A scalar with no old separator can be split anew.
                    let keep_fields = matches!((&p.data, &p.tied_to),
                        (Data::Array(fields), Some((_, old_sep))) if fields.len() != 1 || old_sep == sep);
                    if !keep_fields {
                        let val = self.current(scalar).data.scalar();
                        p.data = Data::Array(if val.is_empty() {
                            Vec::new()
                        } else {
                            val.split(|c| c == sep).map(<[u8]>::to_vec).collect()
                        });
                    }
                }
                p.tied_to = Some((peer.clone(), *sep));
            }
            // +h clears the attribute without reconnecting a detached local.
            p.hide_special |= flags.contains('h') || kind == "private";
            p.hide_value = (p.hide_value || flags.contains('H')) && !remove.contains('H');
            p.tagged = (p.tagged || flags.contains('t')) && !remove.contains('t');
            p.unique = (p.unique || flags.contains('U')) && !remove.contains('U');
            if flags.contains('A') {
                if !matches!(p.data, Data::Association(_)) {
                    p.data = Data::user_association(params::Association::new_hashed());
                }
            } else if flags.contains('a') && !matches!(p.data, Data::Array(_)) {
                p.data = Data::Array(vec![]);
            }
            if matches!(p.number, Numeric::Integer(_)) && remove.contains('i')
                || matches!(p.number, Numeric::Fixed(_)) && remove.contains('F')
                || matches!(p.number, Numeric::Scientific(_)) && remove.contains('E')
            {
                p.number = Numeric::None;
                p.numeric_value = None;
                p.fixed_base = false;
            }
            if integer_declaration {
                p.fixed_base |= precision.is_some();
                let base = precision.unwrap_or(match p.number {
                    Numeric::Integer(base) => base as usize,
                    _ => 10,
                });
                if !(2..=36).contains(&base) {
                    return Err(Fault::error("integer base must be between 2 and 36"));
                }
                p.number = Numeric::Integer(base as u32);
            }
            // Omission preserves a float's precision. An explicit zero resets it.
            let precision = match (precision, p.number) {
                (None, Numeric::Scientific(p) | Numeric::Fixed(p)) => p,
                (None | Some(0), _) => params::DEFAULT_FLOAT_PRECISION,
                (Some(p), _) => p,
            };
            if flags.contains('F') {
                p.number = Numeric::Fixed(precision);
            }
            if flags.contains('E') || kind == "float" && !flags.contains('F') {
                p.number = Numeric::Scientific(precision);
            }
            if p.case == Some(true) && remove.contains('u')
                || p.case == Some(false) && remove.contains('l')
            {
                p.case = None;
            }
            if flags.contains('u') {
                p.case = Some(true);
            }
            if flags.contains(['L', 'R', 'Z']) {
                // -R ends the other two, which may be together.
                let old = p.justification.as_ref().filter(|_| !flags.contains('R'));
                p.justification = Some(params::Justification {
                    left: flags.contains('L') || old.is_some_and(|old| old.left),
                    zero: flags.contains('Z') || old.is_some_and(|old| old.zero),
                    width,
                });
            } else if remove.contains(['L', 'R', 'Z']) {
                p.justification = None;
            }
            if flags.contains('l') {
                p.case = Some(false);
            }
            if flags.contains('x') || kind == "export" {
                p.exported = !matches!((&p.data, &p.tied_to), (Data::Array(_), Some(_)));
            }
            if remove.contains('x') {
                p.exported = false;
            }
            if declare_unset || p.unset && value.is_none() {
                p.readonly |= readonly;
                p.unset = true;
                p.declared = true;
                self.store_single(name, p)?;
                continue;
            }
            let default = if new_local
                && value.is_none()
                && unhidden
                && !p.readonly
                && matches!(name, "RANDOM" | "SECONDS" | "COLUMNS" | "LINES")
            {
                Some(Data::Scalar(b"0".to_vec()))
            } else {
                (numeric_declaration
                    && value.is_none()
                    && !special
                    && special_type != Some(params::SpecialType::Seconds))
                .then(|| {
                    p.numeric_value.map_or_else(
                        || p.data.clone(),
                        |n| Data::Scalar(n.exact_text().into_bytes()),
                    )
                })
            };
            let table = table.filter(|_| {
                self.scopes
                    .last()
                    .is_none_or(|scope| !scope.contains_key(name))
            });
            if let Some(table) = table {
                if table.array != matches!(p.data, Data::Array(_)) || p.number != Numeric::None {
                    self.abort_expansion();
                    return Err(Fault {
                        builtin: Some("typeset"),
                        ..Fault::error(format!("{name}: can't change type of a special parameter"))
                    });
                }
                let (frozen, _) = self.modules.table_marks(name);
                self.modules.mark_table(name, frozen, p.unique);
                self.modules.set_table_value_hidden(name, p.hide_value);
            } else if tie.as_ref().is_some_and(|(scalar, _, _)| name == scalar) {
                // The array definition supplies the new fields for the pair.
                self.store_single(name, p)?;
            } else if value.is_none()
                || p.hide_special
                || !crate::zle::Editor::has_parameter(name)
                || self.editor.is_none()
            {
                // An empty line first would lose the editor's cursor.
                self.store_param(name, p, fds)?;
            }
            // zsh makes the local copy of a special parameter read-only first.
            if new_local
                && readonly
                && value.is_some()
                && (special_type.is_some() || unhidden && params::path_scalar(name).is_some())
            {
                return Err(Fault {
                    code: 0,
                    ..Fault::read_only(name)
                });
            }
            let declaring = std::mem::replace(&mut self.declaring, true);
            // The subscripts of an array are read before anything is assigned.
            let array = value
                .as_ref()
                .is_some_and(|(v, _)| matches!(v, Initializer::Indexed(_)));
            let set = if let Some((v, append)) = value {
                self.initialize(&target, v, append, fds, false)
            } else if let Some(default) = default {
                self.assign(name, default, false, fds)
            } else {
                Ok(())
            };
            self.declaring = declaring;
            // zsh does not look at the result of the first assignment.
            set.map_err(|error| Fault {
                code: if error.ends_list
                    && !array
                    && created
                    && (new_local || special_type.is_none())
                    && target == name
                {
                    0
                } else {
                    error.code
                },
                ..error
            })?;
            if readonly && table.is_some() {
                let (_, unique) = self.modules.table_marks(name);
                self.modules.mark_table(name, true, unique);
            } else if readonly {
                let storage = if self.variables.contains_key(name) {
                    name
                } else {
                    params::path_scalar(name).unwrap_or(name)
                };
                self.variables.get_mut(storage).unwrap().readonly = true;
            }
        }
        Ok(status)
    }

    fn auto_cd_input(&self) -> bool {
        // The CLI records the input on its runtime for command strings and
        // script files. A stdin session has neither parameter.
        self.options.contains_id(opt!("shinstdin"))
            || (self.host.is_some() || self.options.contains_id(opt!("interactive")))
                && !self.variables.contains_key("ZSH_EXECUTION_STRING")
                && !self.variables.contains_key("ZSH_SCRIPT")
    }

    fn try_auto_cd(&mut self, name: &[u8], fds: &Descriptors) -> Option<Result<i32>> {
        if name.is_empty()
            || name.starts_with(b"%")
            || self.disabled.builtins.contains(b"cd".as_slice())
            || self.functions.contains_key(name)
            || (!self.disabled.builtins.contains(name)
                && std::str::from_utf8(name)
                    .is_ok_and(|name| is_core_builtin(name) || self.modules.available('b', name)))
        {
            return None;
        }
        let native = word::native(name).ok()?;
        if self.find_command(native, false).is_some() {
            return None;
        }
        let physical = self.options.contains_id(opt!("chaselinks"));
        let (path, searched) = self
            .resolve_directory_operand(PathBuf::from(native), physical, false)
            .ok()?;
        let mut stack = self.dir_stack.to_vec();
        if self.options.contains_id(opt!("autopushd")) {
            stack.insert(0, word::directory_bytes(&self.cwd));
        }
        let output = if searched && !self.options.contains_id(opt!("cdsilent")) {
            DirectoryOutput::AbbreviatedPath
        } else {
            DirectoryOutput::None
        };
        Some(self.enter_directory(path, stack, output, false, fds))
    }

    fn resolve_directory_operand(
        &mut self,
        dest: PathBuf,
        physical: bool,
        no_symlinks: bool,
    ) -> Result<(PathBuf, bool)> {
        let physical = physical
            || self.options.contains_id(opt!("chasedots"))
                && dest
                    .components()
                    .any(|part| part == std::path::Component::ParentDir);
        self.resolve_directory(dest, physical, no_symlinks)
    }

    // Index the displayed list, including PWD, without interpreting ordinary
    // paths such as "-1foo" as stack references.
    fn directory_index(&self, arg: &[u8], last: usize) -> Result<Option<usize>> {
        let [sign @ (b'+' | b'-'), digits @ ..] = arg else {
            return Ok(None);
        };
        if self.options.contains_id(opt!("posixcd"))
            || digits.is_empty()
            || !digits.iter().all(u8::is_ascii_digit)
        {
            return Ok(None);
        }
        let n = std::str::from_utf8(digits)
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|&n| n <= last)
            .ok_or_else(|| Fault::error("no such entry in dir stack"))?;
        Ok(Some(
            if (*sign == b'-') ^ self.options.contains_id(opt!("pushdminus")) {
                last - n
            } else {
                n
            },
        ))
    }

    pub(super) fn change_directory(
        &mut self,
        name: &str,
        args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        let (physical, quiet, no_symlinks, args) = if name == "popd" {
            let rest = args
                .iter()
                .take_while(|arg| arg.as_slice() == b"-q")
                .count();
            let tail = &args[rest..];
            let tail = match tail {
                [end, tail @ ..] if end == b"--" => tail,
                _ => tail,
            };
            (
                self.options.contains_id(opt!("chaselinks")),
                rest != 0,
                false,
                tail,
            )
        } else {
            self.directory_flags(args, true)
        };
        // `cd old new` goes to $PWD with the first `old` replaced by `new`.
        let replaced = match args {
            [old, new] if name != "popd" => {
                let pwd = word::directory_bytes(&self.cwd);
                let at = (0..=pwd.len())
                    .find(|&i| pwd[i..].starts_with(old))
                    .ok_or_else(|| {
                        let old = String::from_utf8_lossy(old);
                        Fault::error(format!("string not in pwd: {old}"))
                    })?;
                Some([[&pwd[..at], new, &pwd[at + old.len()..]].concat()])
            }
            [_, _, ..] => return Err(Fault::error("too many arguments")),
            _ => None,
        };
        let args = replaced.as_ref().map_or(args, |dest| dest);
        let mut stack = self.dir_stack.to_vec();
        let index = match args {
            _ if replaced.is_some() => None,
            [arg] => self.directory_index(arg, stack.len())?,
            _ => None,
        };
        let current = word::directory_bytes(&self.cwd);
        let mut searched = false;
        let path = if name == "popd" {
            let n = match (args, index) {
                ([], _) => Some(0),
                (_, index) => index,
            };
            if stack.is_empty() && n.is_some() {
                return Err(Fault::error("directory stack empty"));
            }
            if n == Some(0) {
                let dest = PathBuf::from(word::native(&stack.remove(0))?);
                match self.resolve_directory_operand(dest, physical, no_symlinks) {
                    Ok((path, _)) => path,
                    Err(error) => {
                        // zsh discards an inaccessible entry when popping it.
                        self.dir_stack = Shared::new(stack);
                        return Err(error);
                    }
                }
            } else {
                // zsh pushes an operand that is no index and pops it again.
                if let Some(n) = n {
                    stack.remove(n - 1);
                }
                self.cwd.clone()
            }
        } else {
            let push = name == "pushd";
            let retain = push || self.options.contains_id(opt!("autopushd"));
            let dest = if let Some(n) = index {
                stack.insert(0, current);
                if push {
                    stack.rotate_left(n);
                }
                let entry = stack.remove(if push { 0 } else { n });
                if !retain && !stack.is_empty() {
                    stack.remove(0);
                }
                PathBuf::from(word::native(&entry)?)
            } else {
                let dest = match args {
                    [] if push
                        && !stack.is_empty()
                        && !self.options.contains_id(opt!("pushdtohome")) =>
                    {
                        PathBuf::from(word::native(&stack.remove(0))?)
                    }
                    [] if self.started_homeless && self.get("HOME").is_none() => {
                        return Err(Fault {
                            builtin: Some(if push { "pushd" } else { "cd" }),
                            ..Fault::error("HOME not set")
                        });
                    }
                    // After `unset HOME` the directory stays, as for `cd ''`.
                    [] => PathBuf::from(word::native(
                        &self.get("HOME").unwrap_or_default().scalar(),
                    )?),
                    [s] if s == b"-" => self
                        .old_cwd
                        .clone()
                        .ok_or_else(|| Fault::error("OLDPWD not set"))?,
                    [s] => PathBuf::from(word::native(s)?),
                    _ => unreachable!(),
                };
                if retain {
                    stack.insert(0, current);
                }
                dest
            };
            let result = self.resolve_directory_operand(dest, physical, no_symlinks)?;
            searched = result.1;
            result.0
        };
        let interactive = self.options.contains_id(opt!("interactive"));
        // A script sees neither the stack nor the directory unless it asked
        // for POSIX_CD. -q silences the stack and the hooks, not `cd -`.
        let output = if name != "cd" {
            if interactive && !quiet && !self.options.contains_id(opt!("pushdsilent")) {
                DirectoryOutput::Stack
            } else {
                DirectoryOutput::None
            }
        } else if (interactive || self.options.contains_id(opt!("posixcd")))
            && !self.options.contains_id(opt!("cdsilent"))
            && (searched
                || replaced.is_some()
                || index.is_some()
                || args.first().is_some_and(|s| s == b"-"))
        {
            DirectoryOutput::AbbreviatedPath
        } else {
            DirectoryOutput::None
        };
        self.enter_directory(path, stack, output, quiet, fds)
    }

    fn enter_directory(
        &mut self,
        path: PathBuf,
        mut stack: Vec<Vec<u8>>,
        output: DirectoryOutput,
        quiet: bool,
        fds: &Descriptors,
    ) -> Result<i32> {
        let pwd = word::directory_bytes(&path);
        if self.options.contains_id(opt!("pushdignoredups"))
            && let Some(i) = stack.iter().position(|dir| dir == &pwd)
        {
            stack.remove(i);
        }
        self.dir_stack = Shared::new(stack);
        self.environment.set("PWD", path.as_os_str());
        let anchor = platform::DirectoryAnchor::open(&path).map(Arc::new);
        // `cd .` stays in a directory that is gone.
        if anchor.is_some() || path != self.cwd {
            self.cwd_anchor = anchor;
        }
        let old = std::mem::replace(&mut self.cwd, path);
        self.environment.set("OLDPWD", old.as_os_str());

        self.old_cwd = Some(old);
        match output {
            DirectoryOutput::None => {}
            DirectoryOutput::Stack => {
                self.dirs(&[], fds)?;
            }

            DirectoryOutput::AbbreviatedPath => {
                let mut entries = [pwd];
                self.abbreviate_home(&mut entries);
                let mut out = platform::file(fds, 1)?;
                out.write_all(&entries[0])?;
                out.write_all(b"\n")?;
            }
        }
        if !quiet {
            self.run_hook("chpwd", &[], fds);
        }
        // zsh counts PWD and always allows one saved directory. Hooks
        // see the untrimmed stack and can change the limit or the entries.
        if let Some(size) = self
            .get("DIRSTACKSIZE")
            .map(|v| params::imported_integer(&v.scalar()))
            && size > 0
            && self.dir_stack.len() >= size.max(2) as usize
        {
            self.dir_stack.truncate((size.max(2) - 1) as usize);
        }
        Ok(0)
    }

    /// The result of a builtin whose module could not be autoloaded or did
    /// not define it. None when no autoload was tried.
    fn builtin_autoload_failure(&mut self, fds: &Descriptors) -> Option<Result<i32>> {
        self.autoload_notices(fds, self.line);
        Some(match self.modules.take_failure()? {
            modules::Failure::Status => Ok(1),
            modules::Failure::Abort(message) => {
                if self.jump.is_none() {
                    self.abort_expansion();
                }
                Err(Fault::error(message))
            }
        })
    }

    pub fn builtin(
        &mut self,
        name: &[u8],
        args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Option<Result<i32>> {
        let name = std::str::from_utf8(name).ok()?;
        use BuiltinId as Id;
        let Some(id) = Id::lookup(name) else {
            if self.modules.has_extra_autoloads() && self.modules.resolve('b', name) {
                return Some(Err(Fault::error(format!("{name}: unsupported operation"))));
            }
            return self.builtin_autoload_failure(fds);
        };
        // `private` runs as a declaration, before this lookup.
        if id == Id::Private {
            return None;
        }
        if let Some(feature) = id.module_feature() {
            if !self.modules.resolve_feature('b', name, Some(feature)) {
                return self.builtin_autoload_failure(fds);
            }
            self.autoload_notices(fds, self.line);
        }
        if matches!(
            id,
            Id::Colon
                | Id::True
                | Id::False
                | Id::Exit
                | Id::Return
                | Id::Cd
                | Id::Chdir
                | Id::Echo
        ) {
            return None;
        }
        let operands = match args.first() {
            Some(first) if matches!(first.first(), Some(b'-' | b'+')) => {
                check_options(id.name(), args.iter().map(Vec::as_slice))
            }
            _ => Ok(args.len()),
        };
        if let Err(error) = operands.and_then(|count| check_operands(id.name(), count)) {
            return Some(Err(error));
        }
        let name = id.name();
        let result = (|| match id {
            Id::Dirs => self.dirs(args, fds),
            Id::Pushd | Id::Popd => self
                .change_directory(name, args, fds)
                .map_err(|error| Fault {
                    builtin: Some(id.name()),
                    ..error
                }),

            #[cfg(any(windows, target_os = "linux"))]
            Id::Umask => self.umask(args, fds).map_err(|e| Fault {
                builtin: Some("umask"),
                ..e
            }),
            Id::Zmodload => self.zmodload(args, fds).map_err(|e| Fault {
                builtin: Some("zmodload"),
                ..e
            }),
            Id::Zcompile => self.zcompile(args, fds).map_err(|e| Fault {
                builtin: Some("zcompile"),
                ..e
            }),
            Id::Bindkey => {
                self.init_cursor_keys();
                let mut warnings = Vec::new();
                let out = platform::file(fds, 1)?;
                let result = self.keymaps.command(args, out, &mut warnings);
                // bindkey -d may have replaced the maps under an active editor.
                self.init_cursor_keys();
                for message in warnings {
                    self.warn_builtin("bindkey", message, fds);
                }
                result.map_err(|e| Fault {
                    builtin: Some("bindkey"),
                    ..e
                })
            }
            Id::Zle => self.run_zle_command(args, fds).map_err(|e| Fault {
                builtin: Some("zle"),
                ..e
            }),
            Id::Vared => self.run_vared(args, fds).map_err(|e| Fault {
                builtin: Some("vared"),
                ..e
            }),
            Id::Fc | Id::History | Id::R => self.fc(name, args, fds).map_err(|mut error| {
                error.location = Some(self.builtin_location(error.builtin.or(Some(name))));
                error
            }),
            Id::Functions | Id::Autoload => self.function_builtin(name, args, fds),
            Id::Emulate => self.emulate(args, fds),
            Id::Jobs | Id::Wait | Id::Fg | Id::Bg | Id::Disown | Id::Kill | Id::Suspend => {
                self.job_builtin(name, args, fds)
            }
            #[cfg(any(windows, target_os = "linux"))]
            Id::Cap | Id::Getcap | Id::Setcap => self.capability_builtin(name, args, fds),
            #[cfg(any(windows, target_os = "linux"))]
            Id::Ulimit | Id::Limit | Id::Unlimit => {
                self.resource_builtin(name, args, fds).map_err(|e| Fault {
                    builtin: Some(name),
                    ..e
                })
            }
            Id::Times if args.is_empty() || matches!(args, [a] if a == b"--") => {
                let times = platform::cpu_times()?;
                let clock = |seconds: f64| {
                    let cs = (seconds * 100.0) as u64;
                    format!("{}m{}.{:02}s", cs / 6000, cs / 100 % 60, cs % 100)
                };
                let mut out = platform::file(fds, 1)?;
                for pair in times.as_chunks::<2>().0 {
                    writeln!(out, "{} {}", clock(pair[0]), clock(pair[1]))?;
                }
                Ok(0)
            }
            Id::Times | Id::Hashinfo if !args.is_empty() => Err(Fault {
                builtin: Some(name),
                ..Fault::error("too many arguments")
            }),
            Id::Trap => self.trap_builtin(args, fds),
            Id::Enable | Id::Disable => self.toggle(id == Id::Enable, args, fds),
            Id::Alias => self.alias_command(args, fds),
            Id::Unalias | Id::Unhash | Id::Unfunction => self.unhash(id, args, fds),
            Id::Hash | Id::Rehash => self.hash_command(id, args, fds).map_err(|e| Fault {
                builtin: Some("hash"),
                ..e
            }),
            Id::Getopts => self.getopts(args, fds),
            Id::Continue | Id::Break => {
                let n = match args {
                    [] => 1,
                    [n] => self.math_operand(n)?,
                    _ => return Err(Fault::error("too many arguments")),
                };
                if n <= 0 || self.loops == 0 {
                    let message = if n <= 0 {
                        format!("argument is not positive: {n}")
                    } else if self.ancestor_loops {
                        "not in same subshell as first enclosing loop".into()
                    } else {
                        "not in for, while, until, select, or repeat loop".into()
                    };
                    self.abort_expansion();
                    return Err(Fault {
                        builtin: Some(name),
                        ..Fault::error(message)
                    });
                }
                let n = usize::try_from(n).unwrap_or(usize::MAX).min(self.loops);
                self.jump = Some(if id == Id::Continue {
                    Jump::Continue(n)
                } else {
                    Jump::Break(n)
                });
                Ok(0)
            }
            Id::Pwd => {
                let (physical, _, _, _) = self.directory_flags(args, false);
                let path = if physical {
                    platform::physical_directory(&self.place())?
                } else {
                    self.cwd.clone()
                };
                let mut out = platform::file(fds, 1)?;
                out.write_all(&word::directory_bytes(&path))?;
                writeln!(out)?;
                Ok(0)
            }
            Id::Bye | Id::Logout => self.leave_shell(name, args, fds),
            Id::Print | Id::Printf => self.print_formatted(name, args, fds),
            Id::Pushln => self.pushln(args, fds),
            Id::Read => self.read_builtin("read", args, fds),
            Id::Getln => self.read_builtin("getln", args, fds),
            Id::Ttyctl => self.ttyctl(args, fds),
            Id::Set | Id::Setopt | Id::Unsetopt => self.set_options(name, args, fds),
            Id::Unset
                if args
                    .iter()
                    .take_while(|a| a.starts_with(b"-") && a.len() > 1 && *a != b"--")
                    .any(|a| a.contains(&b'f')) =>
            {
                self.unhash(id, args, fds)
            }
            Id::Unset => {
                let mut indirect = true;
                let mut patterns = false;
                let mut args = args;
                while let Some((flag, rest)) = args.split_first() {
                    match flag.as_slice() {
                        b"--" => {
                            args = rest;
                            break;
                        }
                        [b'-', letters @ ..] if !letters.is_empty() => {
                            indirect &= !letters.contains(&b'n');
                            patterns |= letters.contains(&b'm');
                        }
                        _ => break,
                    }
                    args = rest;
                }
                if patterns {
                    return self.unset_matching(args, indirect, fds);
                }
                for arg in args {
                    let n = String::from_utf8_lossy(arg);
                    let (name, index) = n
                        .split_once('[')
                        .map_or((&*n, None), |(n, i)| (n, i.strip_suffix(']')));
                    let open = index.is_none() && name.len() != n.len();
                    if open || !params::nameable(name) || !zeta_lex::base_identifier(name) {
                        self.abort_expansion();
                        return Err(Fault {
                            builtin: Some("unset"),
                            ..Fault::error(format!("{n}: invalid parameter name"))
                        });
                    }
                    if indirect {
                        self.with_reference(name, |s, n| s.unset_parameter(n, index, fds))?;
                    } else {
                        self.unset_parameter(name, index, fds)?;
                    }
                }
                Ok(0)
            }
            Id::Shift => self.shift(args, fds),
            Id::Let if args.is_empty() => Err(Fault {
                builtin: Some("let"),
                ..Fault::error("not enough arguments")
            }),
            Id::Let => {
                let args = args.strip_prefix(&[b"--".to_vec()]).unwrap_or(args);
                if args.is_empty() {
                    return Err(Fault {
                        builtin: Some(name),
                        ..Fault::error("not enough arguments")
                    });
                }
                let mut truth = false;
                for arg in args {
                    truth = self
                        .math(&String::from_utf8_lossy(arg))
                        .map_err(|e| Fault {
                            code: if e.ends_list { 1 } else { 2 },
                            ends_list: false,
                            ..e
                        })?
                        .truth();
                }
                Ok(i32::from(!truth))
            }
            Id::Test | Id::Bracket => {
                let builtin = Some(if name == "[" { "[" } else { "test" });
                let args = if name == "[" {
                    args.strip_suffix(&[b"]".to_vec()]).ok_or_else(|| Fault {
                        code: 2,
                        builtin,
                        ..Fault::error("']' expected")
                    })?
                } else {
                    args
                };
                Ok(i32::from(!self.test(args, builtin, fds)?))
            }
            Id::Eval => {
                self.check_nested_input()?;
                let outer = std::mem::replace(&mut self.in_eval, true);
                self.eval_context.push("eval".into());
                let saved_line = self.eval_line;
                self.eval_line =
                    (!self.options.contains_id(opt!("evallineno"))).then_some(self.line);
                let name = if self.eval_line.is_some() {
                    self.name
                } else {
                    "(eval)"
                };
                // funcstack names this frame `(eval)` even when evallineno
                // keeps the outer script name for error lines.
                let (mut file, line) = self.file_location(self.line);
                let zero = self.argzero.clone();
                if self.callstack.is_empty() {
                    file = String::from_utf8_lossy(&zero).as_ref().into();
                }
                self.push_frame(
                    b"(eval)",
                    (file, line.saturating_sub(1)),
                    false,
                    Some(&zero),
                );
                let result = self.evaluate(&args.join(&b' '), name, fds);
                self.callstack.pop();
                self.eval_line = saved_line;
                self.eval_context.pop();
                self.in_eval = outer;
                if self.jump == Some(Jump::TrapReturn) {
                    self.jump = Some(Jump::EvalTrapReturn);
                    return result.map(|status| status.max(1));
                }
                if self.jump == Some(Jump::EndEval) {
                    self.jump = None;
                    // The error counts even when its command returned 0.
                    return result.map(|status| status.max(1));
                }
                result
            }
            _ => self.source_or_lookup(name, args, fds),
        })();
        Some(result.map_err(|error| {
            if !error.ends_list {
                return error;
            }
            // Most builtins do not look at the result of an assignment: the
            // error ends the list although the builtin returns 0.
            let checked = match id {
                Id::Read => !args
                    .iter()
                    .any(|arg| arg.starts_with(b"-") && arg.contains(&b'A')),
                Id::Let | Id::Shift => true,
                Id::Unset => error.code != 0,
                // A special builtin fails with the assignment.
                Id::Set => self.options.contains_id(opt!("posixbuiltins")),
                _ => matches!(name, "zstat" | "stat"),
            };
            Fault {
                code: i32::from(checked),
                builtin: None,
                ..error
            }
        }))
    }

    fn source_or_lookup(
        &mut self,
        name: &'static str,
        args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        match name {
            "." | "source" => {
                self.check_nested_input()?;
                let args = args.strip_prefix(&[b"--".to_vec()]).unwrap_or(args);
                let Some((file, argv)) = args.split_first() else {
                    return Err(Fault {
                        builtin: Some(name),
                        ..Fault::error("not enough arguments")
                    });
                };
                let native = word::native(file)?;
                let direct = word::file_path(&self.place(), native);
                let operand = std::path::Path::new(native);
                let explicit = operand.file_name() != Some(native)
                    && !["", ".", ".."].iter().any(|name| native == *name);
                let search = self.options.contains_id(opt!("pathdirs"))
                    && matches!(
                        operand.components().next(),
                        Some(std::path::Component::Normal(_) | std::path::Component::CurDir)
                    );
                let nested = operand.components().count() > 1;
                // The name in messages is the operand, behind the element of
                // $path that has the file.
                let label = |element: Option<&std::path::Path>| match element {
                    Some(element) if !nested && element != std::path::Path::new(".") => {
                        format!("{}/{}", element.display(), native.to_string_lossy())
                    }
                    _ => native.to_string_lossy().into_owned(),
                };
                let mut element = None;
                // A name with a slash finds the compiled form alone too.
                let mut compiled = None;
                if explicit || name == "source" && direct.is_file() {
                    compiled = self.sourced(&direct, &label(None), fds)?;
                }
                let path = if compiled.is_some()
                    || explicit && (!search || direct.is_file())
                    || name == "source" && direct.is_file()
                {
                    direct
                } else {
                    let (folder, found) = self
                        .environment
                        .search_path()
                        .map(|p| {
                            let file = self.locate(&p).join(native);
                            (p, file)
                        })
                        .find(|(_, file)| file.is_file())
                        .ok_or_else(|| {
                            Fault::path(&native.to_string_lossy(), io::ErrorKind::NotFound.into())
                        })?;
                    compiled = self.sourced(&found, &label(Some(&folder)), fds)?;
                    element = Some(folder);
                    found
                };
                // zsh reads a directory as an empty file.
                if compiled.is_none() && self.is_directory(native, &path, fds) {
                    return Ok(0);
                }
                let label = label(element.as_deref());
                let code = if compiled.is_some() {
                    ScriptText::new(Vec::new())
                } else {
                    self.open_to_read(native, &path, fds)
                        .and_then(ScriptText::open)
                        .map_err(|e| Fault::path(&path.to_string_lossy(), e))?
                };
                let old = if argv.is_empty() {
                    None
                } else {
                    Some(std::mem::replace(
                        &mut self.positional,
                        Arc::new(argv.to_vec()),
                    ))
                };
                let result = match &compiled {
                    Some(tree) => self.evaluate_compiled(tree, &label, file, fds),
                    None => self.evaluate_file(code, &label, file, fds),
                };
                if let Some(old) = old {
                    self.positional = old;
                }
                match self.jump {
                    Some(Jump::Return) => self.jump = None,
                    Some(Jump::ErrReturn { trapped }) => {
                        // The failure of the file is one of its caller too,
                        // unless a ZERR trap has handled it.
                        self.error_handled = trapped;
                        self.jump = None;
                    }
                    _ => {}
                }
                result
            }
            "type" | "which" | "where" | "whence" => self.whence(name, args, fds, false, false),
            _ => self.module_builtin(name, args, fds),
        }
    }
    pub(super) fn describe_commands(
        &mut self,
        name: &str,
        args: &[Vec<u8>],
        fds: &Descriptors,
        default_path: bool,
    ) -> Result<i32> {
        // command -v/-V has consumed its own options, including any "--".
        self.whence(name, args, fds, default_path, true)
    }
    fn whence(
        &mut self,
        name: &str,
        args: &[Vec<u8>],
        fds: &Descriptors,
        default_path: bool,
        command: bool,
    ) -> Result<i32> {
        let builtin = BuiltinId::lookup(name).map(BuiltinId::name);
        let fail = |message: &str| Fault {
            builtin,
            ..Fault::error(message)
        };
        let mut verbose = name == "type";
        let mut csh = matches!(name, "which" | "where");
        let mut all = name == "where";
        let mut options = !command;
        let mut kind = false;
        let mut definition = false;
        let mut external = false;
        let mut symlinks = None;
        let mut status = 0;
        let mut found = false;
        let mut patterned = false;
        let mut operands = Vec::new();
        let mut indent = "\t".to_string();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let n = String::from_utf8_lossy(arg);
            if options && arg == b"--" {
                options = false;
                continue;
            }
            if options && let Some(mut width) = arg.strip_prefix(b"-x") {
                if width.is_empty() {
                    width = args.next().ok_or_else(|| fail("argument expected: -x"))?;
                }
                indent = functions::function_indent(width)
                    .map_err(|_| fail("number expected after -x"))?;
                continue;
            }
            if options && n.starts_with('-') && n != "-" {
                if n.contains('c') || n.contains('v') {
                    csh = n.contains('c');
                    verbose = !csh;
                }
                all |= n.contains('a');
                kind |= n.contains('w');
                definition |= n.contains('f');
                external |= n.contains('p');
                patterned |= n.contains('m');
                if n.contains('S') {
                    symlinks = Some(true);
                } else if n.contains('s') {
                    symlinks = Some(false);
                }
                continue;
            }
            options = false;
            operands.push(arg.clone());
        }
        let style = Whence {
            definition,
            verbose,
            csh,
            kind,
            command,
            symlinks,
            indent,
        };
        if patterned {
            let builtin = builtin.unwrap_or("whence");
            let (patterns, failed) = self.operand_patterns(builtin, &operands, fds);
            status = failed;
            operands.clear();
            for pattern in patterns {
                for (name, category, detail) in self.whence_matches(&pattern, external) {
                    found = true;
                    if all && category == "command" {
                        operands.push(name);
                    } else {
                        self.whence_line(&name, category, detail, &style, fds)?;
                    }
                }
            }
            if !all || operands.is_empty() {
                return Ok(status | i32::from(!found));
            }
        }
        for arg in &operands {
            let n = String::from_utf8_lossy(arg);
            let external = external || patterned;
            let mut matches = Vec::new();
            if !external
                && (self.aliases.contains_key(arg) || self.global_aliases.contains_key(arg))
            {
                matches.push(("alias", None));
            }
            if !external
                && (all || matches.is_empty())
                && let Some(dot) = arg.iter().rposition(|&b| b == b'.')
                && dot != 0
                && dot + 1 < arg.len()
                && self.suffix_aliases.contains_key(&arg[dot + 1..])
            {
                matches.push(("suffix alias", Some(arg[dot + 1..].to_vec())));
            }
            if (all || matches.is_empty())
                && !external
                && (command || !DECLARATIONS.contains(&n.as_ref()))
                && zeta_lex::reserved_word(&n)
                && self.disabled.words & zeta_lex::keyword_bit(&n) == 0
            {
                matches.push(("reserved", None));
            }
            if (all || matches.is_empty()) && !external && self.functions.contains_key(arg) {
                matches.push(("function", None));
            }
            if (all || matches.is_empty())
                && !external
                && !self.disabled.builtins.contains(arg)
                && (is_core_builtin(&n)
                    || DECLARATIONS.contains(&&*n)
                    || self.modules.available('b', &n))
            {
                matches.push(("builtin", None));
            }
            if !all
                && matches.is_empty()
                && !external
                && !default_path
                && let Some(value) = self.explicit_hash(arg)
            {
                matches.push(("hashed", Some(value)));
            }
            let mut environment = self.environment.clone();
            environment.path_dirs = self.options.contains_id(opt!("pathdirs"));
            if all {
                for path in platform::paths(word::native(arg)?, &self.place(), &environment) {
                    if path.is_file() && platform::executable(&path, &environment) {
                        matches.push(("command", Some(word::directory_bytes(&path))));
                    }
                }
            } else if matches.is_empty()
                && let Some(p) = if external && !default_path {
                    platform::find_executable(word::native(arg)?, &self.place(), &environment)
                } else {
                    self.find_command(word::native(arg)?, default_path)
                }
            {
                matches.push(("command", Some(word::directory_bytes(&p))));
            }
            if matches.is_empty() {
                status = 1;
                matches.push(("none", None));
            }
            for (category, detail) in matches {
                found = true;
                status |= self.whence_line(arg, category, detail, &style, fds)?;
            }
        }
        // Nothing asked for is nothing found.
        Ok(if found { status } else { 1 })
    }

    /// What `whence -m` finds: aliases, reserved words, functions, builtins
    /// and commands, each kind by name.
    fn whence_matches(&self, pattern: &pattern::Pattern, external: bool) -> Vec<Meaning> {
        let mut found = Vec::new();
        let mut add = |category, mut names: Vec<Vec<u8>>| {
            names.retain(|name| pattern.matches(name));
            names.sort();
            names.dedup();
            found.extend(names.into_iter().map(|name| (name, category, None)));
        };
        if !external {
            let names = self.aliases.keys().chain(self.global_aliases.keys());
            add("alias", names.cloned().collect());
            let words = zeta_lex::KEYWORDS.iter().filter(|word| {
                !DECLARATIONS.contains(word)
                    && zeta_lex::reserved_word(word)
                    && self.disabled.words & zeta_lex::keyword_bit(word) == 0
            });
            add("reserved", words.map(|w| w.as_bytes().to_vec()).collect());
            add("function", self.functions.keys().cloned().collect());
            let builtins = BUILTINS
                .iter()
                .chain(DECLARATIONS)
                .copied()
                .chain(self.modules.builtin_names())
                .map(|name| name.as_bytes().to_vec())
                .filter(|name| !self.disabled.builtins.contains(name));
            add("builtin", builtins.collect());
        }
        let commands = self
            .command_paths()
            .into_iter()
            .filter(|(name, _)| pattern.matches(name))
            .collect::<BTreeMap<_, _>>();
        found.extend(commands.into_iter().map(|(name, path)| {
            let category = if self.explicit_hash(&name).is_some() {
                "hashed"
            } else {
                "command"
            };
            (name, category, Some(path))
        }));
        found
    }

    /// Describe one thing that a name stands for. Gives a status.
    fn whence_line(
        &mut self,
        arg: &[u8],
        category: &'static str,
        detail: Option<Vec<u8>>,
        style: &Whence,
        fds: &Descriptors,
    ) -> Result<i32> {
        let &Whence {
            definition,
            verbose,
            csh,
            kind,
            command,
            symlinks,
            ref indent,
        } = style;
        let n = String::from_utf8_lossy(arg);
        let ascii = self.ascii_locale();
        let mut out = platform::file(fds, 1)?;
        let mut status = 0;
        if category == "function" && (definition || csh && !kind && !verbose) {
            self.functions[arg].print_definition(arg, indent, ascii, &mut out)?;
            writeln!(out)?;
        } else if category == "suffix alias"
            && let Some(suffix) = &detail
        {
            if kind || verbose || csh {
                out.write_all(suffix)?;
            }
            if kind {
                writeln!(out, ": suffix alias")?;
                return Ok(0);
            }
            if csh {
                out.write_all(b": suffix aliased to ")?;
            } else if verbose {
                out.write_all(b" is a suffix alias for ")?;
            }
            out.write_all(&self.suffix_aliases[suffix])?;
            writeln!(out)?;
        } else if kind && category == "alias" && self.global_aliases.contains_key(arg) {
            writeln!(out, "{n}: global alias")?;
        } else if kind {
            writeln!(out, "{n}: {category}")?;
        } else if category == "none" {
            if verbose || csh {
                writeln!(out, "{n} not found")?;
            }
        } else if let Some(p) = detail {
            if verbose && category == "hashed" {
                let shown = zeta_lex::nice_line(n.as_bytes());
                out.write_all(&shown)?;
                write!(out, " is hashed to ")?;
            } else if verbose {
                write!(out, "{n} is ")?;
            }
            out.write_all(&p)?;
            if let Some(all) = symlinks {
                let mut current = self.cwd.join(word::native(&p)?);
                let mut seen = HashSet::new();
                loop {
                    let next = if all {
                        link_target(&current)
                    } else {
                        platform::physical_path(&current).ok()
                    };
                    let Some(next) = next.filter(|next| *next != current) else {
                        break;
                    };
                    if seen.len() >= 64 || !seen.insert(current) {
                        status = 1;
                        break;
                    }
                    out.write_all(b" -> ")?;
                    out.write_all(&word::directory_bytes(&next))?;
                    current = next;
                    if !all {
                        break;
                    }
                }
            }
            writeln!(out)?;
        } else if category == "alias" {
            let global = self.global_aliases.contains_key(arg);
            let value = self
                .aliases
                .get(arg)
                .unwrap_or_else(|| &self.global_aliases[arg]);
            if command && !verbose {
                let prefix = if global { "alias -g " } else { "alias " };
                Self::write_alias(self.options, &mut out, prefix, arg, value)?;
                return Ok(0);
            } else if csh {
                let kind = if global { "globally " } else { "" };
                write!(out, "{n}: {kind}aliased to ")?;
            } else if verbose && global {
                write!(out, "{n} is a global alias for ")?;
            } else if verbose {
                write!(out, "{n} is an alias for ")?;
            }
            out.write_all(value)?;
            writeln!(out)?;
        } else if verbose && category == "reserved" {
            writeln!(out, "{n} is a reserved word")?;
        } else if verbose && category == "function" {
            use functions::FunctionKind;
            match &self.functions[arg].kind {
                FunctionKind::Pending { path, .. } => {
                    write!(out, "{n} is an autoload shell function")?;
                    if let Some(path) = path {
                        out.write_all(b" from ")?;
                        out.write_all(&expansion::display_quoted(
                            &word::directory_bytes(path),
                            self.options.contains("extendedglob"),
                            self.options.contains("rcquotes"),
                        ))?;
                    }
                    writeln!(out)?;
                }
                FunctionKind::Defined(Definition { location, .. })
                | FunctionKind::Body { location, .. } => {
                    write!(out, "{n} is a shell function")?;
                    if !location.0.is_empty() {
                        out.write_all(b" from ")?;
                        out.write_all(&expansion::display_quoted(
                            location.0.as_bytes(),
                            self.options.contains("extendedglob"),
                            self.options.contains("rcquotes"),
                        ))?;
                    }
                    writeln!(out)?;
                }
            }
        } else if verbose {
            writeln!(out, "{n} is a shell {category}")?;
        } else if csh && category == "builtin" {
            writeln!(out, "{n}: shell built-in command")?;
        } else if csh && category == "reserved" {
            writeln!(out, "{n}: shell reserved word")?;
        } else {
            writeln!(out, "{n}")?;
        }
        Ok(status)
    }
    pub(super) fn default_aliases() -> SharedMap<Vec<u8>, Vec<u8>> {
        static TABLE: std::sync::LazyLock<SharedMap<Vec<u8>, Vec<u8>>> =
            std::sync::LazyLock::new(|| {
                let pairs = DEFAULT_ALIASES.map(|(name, value)| (name.into(), value.into()));
                Shared::new(BTreeMap::from(pairs))
            });
        TABLE.clone()
    }

    /// Whether this text can hold an alias. A shell whose only aliases are
    /// the two it started with need not scan text that names neither.
    pub(super) fn has_aliases(&self, source: &str) -> bool {
        if self.no_alias || !self.options.contains_id(opt!("aliases")) {
            return false;
        }
        if !self.global_aliases.is_empty() || !self.suffix_aliases.is_empty() {
            return true;
        }
        let known = |name: &[u8]| DEFAULT_ALIASES.iter().any(|(n, _)| n.as_bytes() == name);
        if self.aliases.len() <= DEFAULT_ALIASES.len() && self.aliases.keys().all(|n| known(n)) {
            return self
                .aliases
                .keys()
                .any(|name| std::str::from_utf8(name).is_ok_and(|name| source.contains(name)));
        }
        true
    }

    pub(super) fn alias_input<'s>(&self, source: &'s [u8]) -> Result<std::borrow::Cow<'s, [u8]>> {
        self.alias_input_at(source, self.name, 1)
    }

    pub(super) fn alias_input_at<'s>(
        &self,
        source: &'s [u8],
        name: &str,
        start: usize,
    ) -> Result<std::borrow::Cow<'s, [u8]>> {
        let decoded = zeta_parse::decode_source(source);
        if self.has_aliases(&decoded)
            && let Some(text) =
                crate::alias_scan::expand(self, &decoded, decoded.encoding(), (name, start))?
        {
            return Ok(word::bytes(&text, decoded.encoding()).into());
        }
        Ok(source.into())
    }

    fn write_alias(
        options: ShellOptions,
        out: &mut impl Write,
        prefix: &str,
        name: &[u8],
        value: &[u8],
    ) -> Result<()> {
        out.write_all(prefix.as_bytes())?;
        if !prefix.is_empty() && matches!(name.first(), Some(b'-' | b'+')) {
            out.write_all(b"-- ")?;
        }
        let quote = |word| {
            expansion::display_quoted_bits(
                word,
                options.contains("extendedglob"),
                options.contains("rcquotes"),
                options.contains("printeightbit"),
            )
        };
        out.write_all(&quote(name))?;
        out.write_all(b"=")?;
        out.write_all(&quote(value))?;
        writeln!(out)?;
        Ok(())
    }
    pub(super) fn builtin_location(&self, builtin: Option<&str>) -> SourceLocation {
        let stdin = self.reads_stdin();
        let mut name = self.name.to_owned();
        if let Some(builtin) = builtin {
            if stdin {
                name = builtin.into();
            } else {
                name.push(':');
                name.push_str(builtin);
            }
        } else if stdin {
            name = "zsh".into();
        }
        let line = if stdin { 0 } else { self.line };
        (name.into(), line)
    }

    pub(super) fn abort_builtin(
        &mut self,
        builtin: Option<&str>,
        message: impl Into<String>,
    ) -> Fault {
        self.abort_expansion();
        Fault {
            location: Some(self.builtin_location(builtin)),
            ..Fault::error(message)
        }
    }

    pub(super) fn warn_builtin(
        &mut self,
        builtin: &'static str,
        message: String,
        fds: &Descriptors,
    ) {
        let fault = Fault {
            builtin: Some(builtin),
            ..Fault::error(message)
        };
        self.report_at(fault, fds, self.line);
    }

    /// Compile each operand of a builtin's -m. A bad one is reported and
    /// skipped, and makes the status 1.
    pub(super) fn operand_patterns(
        &mut self,
        builtin: &'static str,
        args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> (Vec<pattern::Pattern>, i32) {
        let mut patterns = Vec::new();
        let mut status = 0;
        for arg in args {
            if let Ok(pattern) = self.compile_pattern(arg) {
                patterns.push(pattern);
            } else {
                let arg = String::from_utf8_lossy(arg);
                self.warn_builtin(builtin, format!("bad pattern : {arg}"), fds);
                status = 1;
            }
        }
        (patterns, status)
    }

    fn alias_command(&mut self, mut args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let mut flags = String::new();
        let mut plus_flags = String::new();
        while let Some((flag, tail)) = args.split_first() {
            if !flag.starts_with(b"-") && !flag.starts_with(b"+") {
                break;
            }
            args = tail;
            if flag == b"--" {
                break;
            }
            if flag == b"+" {
                plus_flags.push('+');
            }
            for &option in &flag[1..] {
                let option = char::from(option);
                flags.push(option);
                if flag[0] == b'+' {
                    plus_flags.push(option);
                } else {
                    plus_flags.retain(|c| c != option);
                }
            }
        }
        let listing = flags.contains('L');
        let names_only = !listing && plus_flags.contains(['+', 'g', 'r', 's', 'm']);
        let suffix = flags.contains('s');
        let global = flags.contains('g');
        let regular = flags.contains('r');
        if [suffix, global, regular].into_iter().filter(|v| *v).count() > 1 {
            return Err(Fault {
                builtin: Some("alias"),
                ..Fault::error("illegal combination of options")
            });
        }
        let mut status = 0;
        let mut names = vec![];
        if args.is_empty() || flags.contains('m') {
            let (patterns, bad) = self.operand_patterns("alias", args, fds);
            status = bad;
            let tables: &[_] = if suffix {
                &[&self.suffix_aliases]
            } else if global {
                &[&self.global_aliases]
            } else if regular {
                &[&self.aliases]
            } else {
                &[&self.aliases, &self.global_aliases]
            };
            let mut select = |pattern: Option<&pattern::Pattern>| {
                let first = names.len();
                for table in tables {
                    let keys = table.keys();
                    names.extend(
                        keys.filter(|k| pattern.is_none_or(|p| p.matches(k)))
                            .cloned(),
                    );
                }
                names[first..].sort();
            };
            if args.is_empty() {
                select(None);
            }
            for pattern in &patterns {
                select(Some(pattern));
            }
        } else {
            for a in args {
                if !listing && let Some(i) = a.iter().position(|&b| b == b'=') {
                    let table = if suffix {
                        "saliases"
                    } else if global {
                        "galiases"
                    } else {
                        "aliases"
                    };
                    self.define_alias(table, &a[..i], &a[i + 1..]);
                } else {
                    // With -L a definition is only looked up by its name.
                    let end = a.iter().position(|&b| b == b'=').unwrap_or(a.len());
                    names.push(a[..end].to_vec());
                }
            }
        }
        let options = self.options;
        for n in names {
            let (table, prefix, asked) = if suffix {
                (&self.suffix_aliases, "alias -s ", true)
            } else if self.global_aliases.contains_key(&n) {
                (&self.global_aliases, "alias -g ", !regular)
            } else {
                (&self.aliases, "alias ", !global)
            };
            let Some(v) = table.get(&n) else {
                status = 1;
                continue;
            };
            // Regular and global aliases share a table in zsh, so asking for
            // one as the other is no error.
            if !asked {
                continue;
            }
            if listing && n.contains(&b'=') {
                self.report_at(
                    Fault::error(format!(
                        "invalid alias '{}' encountered while printing aliases",
                        String::from_utf8_lossy(&n)
                    )),
                    fds,
                    self.line,
                );
                continue;
            }
            let mut out = platform::file(fds, 1)?;
            if names_only {
                out.write_all(&n)?;
                out.write_all(b"\n")?;
            } else {
                let prefix = if listing { prefix } else { "" };
                Self::write_alias(options, &mut out, prefix, &n, v)?;
            }
        }
        Ok(status)
    }

    /// Leading flags of a builtin whose options are single letters.
    fn split_flags(mut args: &[Vec<u8>]) -> (Vec<u8>, &[Vec<u8>]) {
        let mut flags = Vec::new();
        while let Some((flag, rest)) = args.split_first() {
            let Some(option) = flag.strip_prefix(b"-") else {
                break;
            };
            args = rest;
            if matches!(option, b"" | b"-") {
                break;
            }
            flags.extend_from_slice(option);
        }
        (flags, args)
    }

    /// unhash, unalias and unfunction: zsh's bin_unhash on one of six tables.
    fn unhash(&mut self, id: BuiltinId, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        #[derive(Clone, Copy, PartialEq)]
        enum Table {
            Aliases,
            Suffix,
            Directories,
            Functions,
            Commands,
        }
        let builtin = id.name();
        let (flags, args) = Self::split_flags(args);
        let flag = |c| flags.contains(&c);
        let table = match id {
            BuiltinId::Unalias if flag(b's') => Table::Suffix,
            BuiltinId::Unalias => Table::Aliases,
            BuiltinId::Unfunction | BuiltinId::Unset => Table::Functions,
            _ if flag(b'd') => Table::Directories,
            _ if flag(b'f') => Table::Functions,
            _ if flag(b's') => Table::Suffix,
            _ if flag(b'a') => Table::Aliases,
            _ => Table::Commands,
        };
        let fail = |message| {
            Err(Fault {
                builtin: Some(builtin),
                ..Fault::error(message)
            })
        };
        if id == BuiltinId::Unalias {
            if flag(b'a') {
                if !args.is_empty() {
                    return fail("-a: too many arguments");
                }
                if table == Table::Suffix {
                    self.suffix_aliases.clear();
                } else {
                    self.aliases.clear();
                    self.global_aliases.clear();
                }
                return Ok(0);
            }
            if args.is_empty() {
                return fail("not enough arguments");
            }
        }
        if table == Table::Commands {
            return self.unhash_commands(flag(b'm'), args, fds);
        }
        let mut status = 0;
        let mut names = args.to_vec();
        if flag(b'm') {
            let (patterns, bad) = self.operand_patterns(builtin, args, fds);
            let keys: Vec<_> = match table {
                Table::Aliases => self
                    .aliases
                    .keys()
                    .chain(self.global_aliases.keys())
                    .cloned()
                    .collect(),
                Table::Suffix => self.suffix_aliases.keys().cloned().collect(),
                Table::Directories => self.named_dirs.keys().cloned().collect(),
                _ => self.functions.keys().map(|k| k.to_vec()).collect(),
            };
            names = keys
                .into_iter()
                .filter(|k| patterns.iter().any(|p| p.matches(k)))
                .collect();
            status = i32::from(bad != 0 || names.is_empty());
        }
        for name in names {
            let known = match table {
                Table::Aliases => {
                    self.aliases.remove(&name).is_some()
                        || self.global_aliases.remove(&name).is_some()
                }
                Table::Suffix => self.suffix_aliases.remove(&name).is_some(),
                Table::Directories => self.named_dirs.remove(&name).is_some(),
                _ => {
                    let known = self.functions.remove(&name).is_some();
                    if let Some(sig) = name
                        .strip_prefix(b"TRAP")
                        .and_then(|s| std::str::from_utf8(s).ok())
                    {
                        self.sync_trap(sig)?;
                    }
                    known
                }
            };
            if !known {
                let name = String::from_utf8_lossy(&name);
                let message = format!("no such hash table element: {name}");
                self.warn_builtin(builtin, message, fds);
                status = 1;
            }
        }
        Ok(status)
    }

    /// hash and rehash.
    fn hash_command(&mut self, id: BuiltinId, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let (flags, args) = Self::split_flags(args);
        let empty = flags.contains(&b'r') || id == BuiltinId::Rehash;
        if (empty || flags.contains(&b'f')) && !args.is_empty() {
            return Err(Fault::error("too many arguments"));
        }
        if !flags.contains(&b'd') {
            if empty {
                self.command_cache = Default::default();
                return Ok(0);
            }
            return self.hash_commands(&flags, args, fds);
        }
        if empty {
            self.named_dirs.clear();
            return Ok(0);
        }
        let listing = flags.contains(&b'L');
        let show = |name: &[u8], value: &[u8]| -> Result<()> {
            let mut out = platform::file(fds, 1)?;
            if listing {
                out.write_all(b"hash -d ")?;
            }
            out.write_all(&params::declaration_word(name))?;
            out.write_all(b"=")?;
            out.write_all(&params::declaration_word(value))?;
            writeln!(out)?;
            Ok(())
        };
        if args.is_empty() {
            // -f fills the table and prints nothing.
            if !flags.contains(&b'f') {
                for (name, value) in self.named_dirs.iter() {
                    show(name, value)?;
                }
            }
            return Ok(0);
        }
        if flags.contains(&b'm') {
            let (patterns, status) = self.operand_patterns("hash", args, fds);
            for pattern in patterns {
                for (name, value) in self.named_dirs.iter() {
                    if pattern.matches(name) {
                        show(name, value)?;
                    }
                }
            }
            return Ok(status);
        }
        let mut status = 0;
        for arg in args {
            let name = if let Some(at) = arg.iter().position(|&b| b == b'=') {
                let name = &arg[..at];
                if name.is_empty()
                    || !name
                        .iter()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(b) || *b >= 128)
                {
                    let name = String::from_utf8_lossy(name);
                    let message = format!("invalid character in directory name: {name}");
                    self.warn_builtin("hash", message, fds);
                    status = 1;
                    continue;
                }
                self.named_dirs.insert(name.into(), arg[at + 1..].into());
                name
            } else {
                arg.as_slice()
            };
            let Some(value) = self.named_directory(name) else {
                let name = String::from_utf8_lossy(name);
                self.warn_builtin("hash", format!("no such directory name: {name}"), fds);
                status = 1;
                continue;
            };
            if flags.contains(&b'v') {
                show(name, &value)?;
            }
            self.named_dirs.entry(name.into()).or_insert(value);
        }
        Ok(status)
    }
    pub(super) fn named_directory(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        self.named_dirs.get(name).cloned().or_else(|| {
            let key = String::from_utf8_lossy(name);
            if self
                .scopes
                .iter()
                .any(|scope| scope.contains_key(key.as_ref()))
            {
                return platform::user_home(name);
            }
            match self.get(&key) {
                Some(Data::Scalar(path))
                    if path.starts_with(b"/")
                        || word::native(&path)
                            .is_ok_and(|p| std::path::Path::new(p).is_absolute()) =>
                {
                    Some(path)
                }
                _ => platform::user_home(name),
            }
        })
    }
    /// getopts sets the shell's own OPTIND and OPTARG, read-only or not.
    fn assign_unchecked(&mut self, name: &str, value: Vec<u8>, fds: &Descriptors) -> Result<()> {
        let frozen = self
            .variables
            .get_mut(name)
            .is_some_and(|param| std::mem::take(&mut param.readonly));
        let result = self.assign(name, Data::Scalar(value), false, fds);
        if frozen && let Some(param) = self.variables.get_mut(name) {
            param.readonly = true;
        }
        result
    }
    fn getopts(&mut self, mut args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let mut posix = self.options.contains_id(opt!("posixbuiltins"));
        while let Some((option, rest)) = args.split_first() {
            let Some(flags) = option.strip_prefix(b"-") else {
                break;
            };
            args = rest;
            if flags.is_empty() || flags == b"-" {
                break;
            }
            for &flag in flags {
                if flag != b'p' {
                    return Err(Fault {
                        builtin: Some("getopts"),
                        ..Fault::error(format!("bad option: -{}", char::from(flag)))
                    });
                }
                posix = true;
            }
        }
        let [spec, target, explicit @ ..] = args else {
            return Err(Fault {
                builtin: Some("getopts"),
                ..Fault::error("not enough arguments")
            });
        };
        let current = self.current("OPTIND").data.scalar();
        let mut index = String::from_utf8_lossy(&current)
            .parse::<usize>()
            .unwrap_or(0);
        if index == 0 {
            index = 1;
            self.assign_unchecked("OPTIND", b"1".into(), fds)?;
            self.optchar = 0;
        }
        let argv = if explicit.is_empty() {
            self.positional.as_slice()
        } else {
            explicit
        };
        let mut cursor = self.optchar;
        let mut word = argv.get(index - 1).map(Vec::as_slice).unwrap_or_default();
        if !word.is_empty() && cursor >= word.len() {
            index += 1;
            cursor = 0;
            word = argv.get(index - 1).map(Vec::as_slice).unwrap_or_default();
        }
        let mut parsed = None;
        let mut warning = None;
        if word == b"--" && cursor == 0 {
            index += 1;
        } else if word.len() >= 2 && (word[0] == b'-' || !posix && word[0] == b'+') {
            let at = cursor.max(1);
            let flag = word[at];
            cursor = at + 1;
            let mut option = if word[0] == b'+' {
                vec![b'+', flag]
            } else {
                vec![flag]
            };
            let mut argument = vec![];
            let quiet = spec.starts_with(b":");
            let requires = spec
                .iter()
                .position(|&c| c == flag && c != b':')
                .map(|n| spec.get(n + 1) == Some(&b':'));
            let error = match requires {
                None => Some(b'?'),
                Some(true) if cursor == word.len() && index == argv.len() => Some(b':'),
                Some(true) => {
                    if cursor == word.len() {
                        argument = argv[index].clone();
                        index += 1;
                    } else {
                        argument.extend_from_slice(&word[cursor..]);
                    }
                    index += 1;
                    cursor = 0;
                    None
                }
                Some(false) => None,
            };
            if let Some(error) = error {
                if quiet {
                    argument = std::mem::replace(&mut option, vec![error]);
                } else {
                    let signed = format!("{}{}", char::from(word[0]), char::from(flag));
                    warning = Some(if error == b':' {
                        format!("argument expected after {signed} option")
                    } else {
                        format!("bad option: {signed}")
                    });
                    option = vec![b'?'];
                }
                if posix {
                    index += 1;
                    cursor = 0;
                }
            }
            parsed = Some((option, argument));
        }
        self.assign_unchecked("OPTIND", index.to_string().into_bytes(), fds)?;
        self.optchar = cursor;
        let Some((option, argument)) = parsed else {
            return Ok(1);
        };
        self.assign(
            &String::from_utf8_lossy(target),
            Data::Scalar(option),
            false,
            fds,
        )?;
        if let Some(warning) = warning {
            self.report_at(Fault::error(warning), fds, self.line);
        }
        self.assign_unchecked("OPTARG", argument, fds)?;
        Ok(0)
    }
    /// The number that a builtin takes. An error in it ends the script.
    pub(super) fn math_operand(&mut self, word: &[u8]) -> Result<i64> {
        match self.math(&String::from_utf8_lossy(word)) {
            Ok(number) => Ok(number.integer()),
            Err(error) => Err(Fault {
                code: 0,
                ends_list: true,
                ..error
            }),
        }
    }
    fn shift(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let from_end = args.first().is_some_and(|s| s == b"-p");
        let mut args = &args[usize::from(from_end)..];
        if args.first().is_some_and(|s| s == b"--") {
            args = &args[1..];
        }
        let mut count = 1;
        if let Some((first, tail)) = args.split_first() {
            let first = String::from_utf8_lossy(first);
            let value = self.get_value(&first);
            if !matches!(
                value.as_ref().map(params::Value::data),
                Some(Data::Array(_))
            ) {
                count = self.math_operand(first.as_bytes())?;
                args = tail;
            }
        }
        let count = usize::try_from(count).map_err(|_| Fault {
            builtin: Some("shift"),
            ..Fault::error("argument to shift must be non-negative")
        })?;
        let mut status = 0;
        let positional = [b"argv".to_vec()];
        for arg in if args.is_empty() { &positional } else { args } {
            let name = String::from_utf8_lossy(arg);
            if self.shift_own(&name, count, from_end) {
                continue;
            }
            let Some(Data::Array(mut values)) = self.get(&name) else {
                continue;
            };
            let Some(left) = values.len().checked_sub(count) else {
                let size = if args.is_empty() {
                    "$#".to_owned()
                } else {
                    format!("${{#{name}}}")
                };
                self.report_at(
                    Fault {
                        builtin: Some("shift"),
                        ..Fault::error(format!("shift count must be <= {size}"))
                    },
                    fds,
                    self.line,
                );
                status = 1;
                continue;
            };
            if from_end {
                values.truncate(left);
            } else {
                values.drain(..count);
            }
            self.assign(&name, Data::Array(values), false, fds)?;
        }
        Ok(status)
    }
    // set, setopt and unsetopt share shell option letters. The sign of the
    // option in the table is independent of the sign on the command line.
    fn option_letter(&self, flag: char) -> Option<&'static str> {
        option_letter(flag, self.options.contains_id(opt!("shoptionletters")))
    }
    fn set_options(
        &mut self,
        cmd: &'static str,
        args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        let mut args = args;
        let mut status = 0;
        // zsh bin_set: a trailing -o or +o prints every option's state,
        // printoptionstates' table or its +o form of set commands.
        let states = cmd == "set" && matches!(args, [o] if o == b"-o" || o == b"+o");
        if args.is_empty() || states {
            if cmd == "set" && !states {
                return self.set_parameter_listing(false, false, fds);
            }
            if platform::file(fds, 1).is_err() {
                return Ok(0);
            }
            let mut names: Vec<_> = OPTION_NAMES
                .iter()
                .copied()
                .map(|key| option_name(key).0)
                .collect();
            names.sort_unstable();
            let set = cmd == "setopt";
            let ksh = self.options.contains_id(opt!("kshoptionprint"));
            let mut out = platform::file(fds, 1)?;
            for name in names {
                let (key, invert) = option_key(name);
                let enabled = self.options.contains(key) != invert;
                let default = option_default(name, self.emulation);
                if states && args[0][0] == b'+' {
                    let sign = if enabled != default { '-' } else { '+' };
                    let no = if default { "no" } else { "" };
                    writeln!(out, "set {sign}o {no}{name}")?;
                } else if ksh || states {
                    let label = if default {
                        format!("no{name}")
                    } else {
                        name.to_owned()
                    };
                    let value = if enabled != default { "on" } else { "off" };
                    writeln!(out, "{label:<21} {value}")?;
                } else if set == (enabled != default) {
                    let prefix = if set != enabled { "no" } else { "" };
                    writeln!(out, "{prefix}{name}")?;
                }
            }
            return Ok(0);
        }
        let mut options = true;
        let mut patterns = false;
        let mut sort = None;
        let mut array = None;
        while let Some((arg, tail)) = args.split_first() {
            args = tail;
            let s = String::from_utf8_lossy(arg);
            if cmd == "set" {
                if s == "-" && self.emulation != "zsh" {
                    self.options.remove_id(opt!("verbose"));
                    self.options.remove_id(opt!("xtrace"));
                    if args.is_empty() {
                        return Ok(0);
                    }
                }
                if s == "+" && args.is_empty() {
                    self.set_parameter_listing(false, true, fds)?;
                    self.replace_positionals(Vec::new(), sort);
                    return Ok(0);
                }
                if matches!(s.as_ref(), "--" | "-" | "+") {
                    return self.set_operands(args.to_vec(), sort, array, fds);
                }
                if !(s.starts_with('-') || s.starts_with('+')) {
                    return self.set_operands(
                        [&[arg.clone()][..], args].concat(),
                        sort,
                        array,
                        fds,
                    );
                }
            }
            if options && s.starts_with(['-', '+']) {
                let enable = s.starts_with('-') != (cmd == "unsetopt");
                let mut flags = s[1..].chars();
                if flags.as_str().is_empty() {
                    options = false;
                }
                while let Some(f) = flags.next() {
                    if f == '-' {
                        options = false;
                        break;
                    }
                    if cmd == "set" {
                        match f {
                            's' => {
                                sort = Some(enable);
                                continue;
                            }
                            'A' => {
                                let (name, values) = if !flags.as_str().is_empty() {
                                    (flags.as_str().as_bytes(), args)
                                } else if let Some((name, values)) = args.split_first() {
                                    (name.as_slice(), values)
                                } else {
                                    return self.set_parameter_listing(true, !enable, fds);
                                };
                                array = Some((String::from_utf8_lossy(name).into_owned(), enable));
                                if !self.options.contains_id(opt!("ksharrays")) {
                                    return self.set_operands(values.to_vec(), sort, array, fds);
                                }
                                args = values;
                                break;
                            }
                            _ => {}
                        }
                    } else if f == 'm' {
                        patterns = true;
                        continue;
                    }
                    if f == 'o' {
                        let name = if flags.as_str().is_empty() {
                            let Some(next) = args.split_off_first() else {
                                if cmd == "set" {
                                    let listing = if enable { b"-o" } else { b"+o" };
                                    return self.set_options(cmd, &[listing.to_vec()], fds);
                                }
                                return Err(Fault {
                                    builtin: Some(cmd),
                                    ..Fault::error("string expected after -o")
                                });
                            };
                            String::from_utf8_lossy(next)
                        } else {
                            std::borrow::Cow::Borrowed(flags.as_str())
                        };
                        if let Err(error) = self.option(&name, enable, fds) {
                            status = self.option_error(cmd, error, fds)?;
                        }
                        break;
                    }
                    let error = match self.option_letter(f) {
                        Some(name) => match self.option(name, enable, fds) {
                            Ok(()) => continue,
                            // No restricted mode: the shell ends and says why.
                            Err(error) if self.jump.is_some() => error.message,
                            Err(_) => format!("can't change option: -{f}"),
                        },
                        None if f == 'r' => format!("can't change option: -{f}"),
                        None => format!("bad option: -{f}"),
                    };
                    status = self.option_error(cmd, Fault::error(error), fds)?;
                }
            } else {
                options = false;
                if patterns {
                    let normalized = s.to_ascii_lowercase().replace('_', "");
                    let Ok(pattern) = self.compile_pattern(normalized.as_bytes()) else {
                        status =
                            self.option_error(cmd, Fault::error(format!("bad pattern: {s}")), fds)?;
                        break;
                    };
                    for key in OPTION_NAMES {
                        let (name, _) = option_name(key);
                        if pattern.matches(name.as_bytes()) {
                            let _ = self.option(name, cmd == "setopt", fds);
                        }
                    }
                } else if let Err(error) = self.option(&s, cmd == "setopt", fds) {
                    status = self.option_error(cmd, error, fds)?;
                }
            }
        }
        if array.is_some() {
            return self.set_operands(Vec::new(), sort, array, fds);
        }
        Ok(status)
    }
    fn set_parameter_listing(
        &mut self,
        arrays_only: bool,
        names_only: bool,
        fds: &Descriptors,
    ) -> Result<i32> {
        let Ok(out) = platform::file(fds, 1) else {
            return Ok(0);
        };
        let mut out = io::BufWriter::new(out);
        let names: Vec<_> = self
            .parameter_names()
            .into_iter()
            .map(str::to_owned)
            .collect();
        for name in &names {
            let quoted = listing_name(name);
            let parameter = self.listed_parameter(name, !names_only);
            if arrays_only && !matches!(parameter.data, Data::Array(_)) {
                continue;
            }
            if names_only || parameter.hide_value || parameter.unset {
                out.write_all(quoted.as_bytes())?;
            } else {
                out.write_all(&parameter.assignment_text(&quoted, false, true))?;
            }
            out.write_all(b"\n")?;
        }
        out.flush()?;
        Ok(0)
    }

    fn replace_positionals(&mut self, mut args: Vec<Vec<u8>>, sort: Option<bool>) {
        sort_set_operands(&mut args, sort);
        self.positional = Arc::new(args);
    }
    fn set_operands(
        &mut self,
        mut values: Vec<Vec<u8>>,
        sort: Option<bool>,
        array: Option<(String, bool)>,
        fds: &Descriptors,
    ) -> Result<i32> {
        if let Some((name, replace)) = array {
            sort_set_operands(&mut values, sort);
            if !replace && let Some(Data::Array(current)) = self.get(&name) {
                values.extend(current.into_iter().skip(values.len()));
            }
            self.assign(&name, Data::Array(values), false, fds)?;
        } else {
            self.replace_positionals(values, sort);
        }
        Ok(0)
    }
    fn option_error(
        &mut self,
        cmd: &'static str,
        mut error: Fault,
        fds: &Descriptors,
    ) -> Result<i32> {
        error.builtin = Some(cmd);
        if cmd == "set" {
            self.abort_expansion();
            return Err(error);
        }
        Ok(self.report_at(error, fds, self.line))
    }
    pub(super) fn command_external_only(&self, precommand: Option<&str>) -> bool {
        precommand == Some("command") && !self.options.contains_id(opt!("posixbuiltins"))
    }

    pub(super) fn is_special_builtin(&self, cmd: &Prepared) -> bool {
        self.special_builtin(&cmd.words, cmd.precommand, cmd.exec.is_some())
    }
    fn special_builtin(
        &self,
        words: &[Vec<u8>],
        precommand: Option<&str>,
        replacing: bool,
    ) -> bool {
        if replacing {
            return true;
        }
        let Some(name) = words.first() else {
            return false;
        };
        if precommand == Some("command")
            || self.disabled.builtins.contains(name)
            || (precommand != Some("builtin") && self.functions.contains_key(name))
        {
            return false;
        }
        matches!(
            name.as_slice(),
            b":" | b"."
                | b"source"
                | b"break"
                | b"continue"
                | b"eval"
                | b"exit"
                | b"return"
                | b"set"
                | b"shift"
                | b"times"
                | b"trap"
                | b"unset"
        ) || std::str::from_utf8(name).is_ok_and(|n| DECLARATIONS.contains(&n))
    }

    pub(super) fn option(&mut self, name: &str, enable: bool, fds: &Descriptors) -> Result<()> {
        self.option_with_tty(name, enable, fds, || {
            platform::current_terminal_modes().is_some()
        })
    }

    pub(super) fn option_with_tty(
        &mut self,
        name: &str,
        mut enable: bool,
        fds: &Descriptors,
        has_tty: impl FnOnce() -> bool,
    ) -> Result<()> {
        let normalized = name.to_ascii_lowercase().replace('_', "");
        let (key, invert) = option_key(&normalized);
        enable ^= invert;
        // Interactive job control needs a controlling terminal. A script can
        // change MONITOR even when it has no terminal to hand to foreground jobs.
        if key == "monitor"
            && enable
            && self.options.contains_id(opt!("interactive"))
            && !self.options.contains_id(opt!("monitor"))
            && !has_tty()
        {
            return Err(Fault::error(format!("can't change option: {name}")));
        }
        if matches!(key, "interactive" | "shinstdin" | "singlecommand") {
            return if enable == self.options.contains(key) {
                Ok(())
            } else {
                Err(Fault::error(format!("can't change option: {name}")))
            };
        }
        if key == "restricted" && enable {
            // A shell that was to be confined ends: it cannot be, and must not
            // go on without limits. The words are those of zsh's successor.
            self.last = 1;
            self.jump = Some(Jump::Exit);
            return Err(Fault::error("no support for restricted mode"));
        }
        if !OPTION_NAMES.contains(&key) {
            return Err(Fault::error(format!("no such option: {name}")));
        }
        #[cfg(windows)]
        if key == "hup" {
            self.update_job_hup(enable);
        }
        if matches!(key, "emacs" | "vi") && enable {
            // A function with sticky emulation cannot change the keymap.
            if self.sticky.is_some() {
                return Err(Fault::error(format!("can't change option: {name}")));
            }
            self.set_line_mode(key == "vi");
            return Ok(());
        }
        if key == "privileged" && !enable && !self.drop_privileges(fds, self.line) {
            return Err(Fault::error(format!("can't change option: {name}")));
        }
        if enable {
            self.options.insert(key);
        } else {
            self.options.remove(key);
        }
        Ok(())
    }
    /// EMACS or VI: link `main` to that keymap. The other option turns off
    /// (Src/options.c, dosetopt).
    pub(super) fn set_line_mode(&mut self, vi: bool) {
        self.keymaps.select(vi);
        self.options.remove_id(opt!("emacs"));
        self.options.remove_id(opt!("vi"));
        self.options
            .insert_id(if vi { opt!("vi") } else { opt!("emacs") });
    }
    pub(super) fn condition(&mut self, cond: &Condition<'_>, fds: &Descriptors) -> Result<bool> {
        match cond {
            Condition::Not(v) => {
                self.cond_note(&[b" !"]);
                self.condition(v, fds)
                    .map(|value| !value)
                    .map_err(|mut fault| {
                        fault.condition_value = fault.condition_value.map(|value| !value);
                        fault
                    })
            }
            Condition::And(list) => {
                for (i, v) in list.iter().enumerate() {
                    if i > 0 {
                        self.cond_note(&[b" &&"]);
                    }
                    if !self.condition(v, fds)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Condition::Or(list) => {
                for (i, v) in list.iter().enumerate() {
                    if i > 0 {
                        self.cond_note(&[b" ||"]);
                    }
                    match self.condition(v, fds) {
                        Ok(true) => return Ok(true),
                        Ok(false) => {}
                        // A status-3 left side warns and falls through to the right.
                        Err(fault) if fault.code == 3 && i + 1 < list.len() => {
                            self.report_at(fault, fds, self.line);
                        }
                        Err(fault) => return Err(fault),
                    }
                }
                Ok(false)
            }
            Condition::Word(w) => {
                self.cond_line(w);
                let operator = if w.contains("\\\n") {
                    std::borrow::Cow::Owned(w.replace("\\\n", ""))
                } else {
                    std::borrow::Cow::Borrowed(*w)
                };
                if matches!(operator.as_bytes(), [b'-', _]) {
                    return Err(Fault {
                        code: 2,
                        ..Fault::error(format!("unknown condition: {operator}"))
                    });
                }
                let value = self.condition_operand(w, fds)?;
                self.cond_note(&[b" -n ", &params::declaration_word(&value)]);
                Ok(!value.is_empty())
            }
            Condition::Prefix {
                operator,
                arguments,
            } => {
                if let Some(name) = operator.strip_prefix('-')
                    && self.resolve_condition('c', name, arguments.first().copied(), fds)
                {
                    if name == "len" {
                        if let Some(first) = arguments.first() {
                            self.cond_line(first);
                        }
                        let mut values = Vec::new();
                        for w in arguments {
                            values.push(self.scalar(w, fds)?);
                        }
                        if self.cond_trace.is_some() {
                            let mut text = vec![b' '];
                            text.extend_from_slice(operator.as_bytes());
                            for value in &values {
                                text.push(b' ');
                                text.extend(params::declaration_word(value));
                            }
                            self.cond_note(&[&text]);
                        }
                        let [word, rest @ ..] = values.as_slice() else {
                            return Err(Fault::error("argument required"));
                        };
                        let len = word.len() as i64;
                        return match rest {
                            [] => Ok(len == 0),
                            [n] => Ok(len == self.math(&String::from_utf8_lossy(n))?.integer()),
                            _ => Err(Fault::error("too many arguments")),
                        };
                    }
                    return self.completion_condition(name, arguments, fds);
                }
                if let Some(first) = arguments.first() {
                    self.cond_line(first);
                }
                let mut args = vec![operator.as_bytes().into()];
                for w in arguments {
                    args.push(self.condition_operand(w, fds)?);
                }
                if self.cond_trace.is_some() {
                    let mut text = vec![b' '];
                    text.extend_from_slice(operator.as_bytes());
                    for arg in &args[1..] {
                        text.push(b' ');
                        text.extend(params::declaration_word(arg));
                    }
                    self.cond_note(&[&text]);
                }
                self.test(&args, None, fds)
            }
            Condition::Binary {
                left,
                operator,
                right,
            } => {
                if self.options.contains_id(opt!("xtrace"))
                    && let Some(line) = self.source_line(left)
                {
                    self.line = line;
                }
                let left = self.condition_operand(left, fds)?;
                if let Some(name) = operator.strip_prefix('-')
                    && (name == "ex" || self.modules.has_extra_autoloads())
                    && self.resolve_condition('C', name, Some(right), fds)
                    && name == "ex"
                {
                    let value = self.scalar(right, fds)?;
                    self.cond_binary_note(&left, operator, &params::declaration_word(&value));
                    return Ok(b"example".strip_prefix(left.as_slice()) == Some(value.as_slice()));
                }
                if *operator == "-pcre-match" && self.modules.resolve('C', "pcre-match")
                    || (*operator == "=~"
                        && self.options.contains_id(opt!("rematchpcre"))
                        && self.modules.require('C', "pcre-match"))
                {
                    let pattern = self.scalar(right, fds)?;
                    self.cond_binary_note(
                        &left,
                        "-pcre-match",
                        &params::declaration_word(&pattern),
                    );
                    return self.pcre_condition(&left, &pattern, fds);
                }
                if *operator == "=~" && self.modules.require('C', "regex-match")
                    || *operator == "-regex-match" && self.modules.resolve('C', "regex-match")
                {
                    let pattern = self.scalar(right, fds)?;
                    self.cond_binary_note(
                        &left,
                        "-regex-match",
                        &params::declaration_word(&pattern),
                    );
                    return self.regex_condition(&left, &pattern, fds);
                }
                if matches!(*operator, "=" | "==" | "!=") {
                    let source = if pattern::plain(right.as_bytes()) {
                        std::borrow::Cow::Borrowed(right.as_bytes())
                    } else {
                        // A word without a parameter keeps its pattern from
                        // an earlier pass.
                        if self.cond_trace.is_none()
                            && let Some(hit) = self.kept_match(right, &left)
                        {
                            return Ok(hit != (*operator == "!="));
                        }
                        std::borrow::Cow::Owned(self.pattern_argument(right, fds)?)
                    };
                    if self.cond_trace.is_some() {
                        self.cond_binary_note(&left, operator, &trace_pattern(&source));
                    }
                    if pattern::plain(&source) {
                        return Ok((left.as_slice() == source.as_ref()) != (*operator == "!="));
                    }
                    let pattern = self.compile_pattern(&source).map_err(|mut error| {
                        self.abort_expansion();
                        error.code = 2;
                        error
                    })?;
                    self.keep_word(right, &source, &pattern);
                    let hit = self.match_pattern(&pattern, &left, fds)?;
                    Ok(hit != (*operator == "!="))
                } else {
                    if operator.starts_with('-')
                        && !matches!(
                            *operator,
                            "-nt" | "-ot" | "-ef" | "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge"
                        )
                    {
                        return Err(Fault {
                            code: 2,
                            ..Fault::error(format!("unknown condition: {operator}"))
                        });
                    }
                    let value = self.condition_operand(right, fds)?;
                    self.cond_binary_note(&left, operator, &params::declaration_word(&value));
                    self.test(&[left, operator.as_bytes().into(), value], None, fds)
                }
            }
        }
    }
    /// Whether a module defines this condition, loading it for an autoload.
    fn resolve_condition(
        &mut self,
        kind: char,
        name: &str,
        operand: Option<&str>,
        fds: &Descriptors,
    ) -> bool {
        let found = self.modules.resolve(kind, name);
        if self.modules.is_pending() {
            let line = operand.and_then(|w| self.source_line(w));
            self.autoload_notices(fds, line.unwrap_or(self.line));
        }
        found
    }
    /// A traced condition reports the line of the part it evaluates.
    fn cond_line(&mut self, word: &str) {
        if self.cond_trace.is_some()
            && let Some(line) = self.source_line(word)
        {
            self.line = line;
        }
    }
    fn cond_note(&mut self, parts: &[&[u8]]) {
        if let Some(trace) = &mut self.cond_trace {
            parts.iter().for_each(|p| trace.extend_from_slice(p));
        }
    }
    fn cond_binary_note(&mut self, left: &[u8], operator: &str, right: &[u8]) {
        let left = params::declaration_word(left);
        self.cond_note(&[b" ", &left, b" ", operator.as_bytes(), b" ", right]);
    }
    pub(super) fn publish_captures(
        &mut self,
        text: &[u8],
        spans: &[platform::pcre::Span],
        pcre: bool,
        fds: &Descriptors,
    ) -> Result<()> {
        let mut groups = vec![];
        let mut starts = vec![];
        let mut ends = vec![];
        let origin = i64::from(!self.options.contains_id(opt!("ksharrays")));
        let bash = self.options.contains_id(opt!("bashrematch"));
        let multibyte = self.options.contains_id(opt!("multibyte")) && !self.ascii_locale();
        let offset = |i| {
            (if multibyte {
                String::from_utf8_lossy(&text[..i]).chars().count()
            } else {
                i
            }) as i64
                + origin
        };
        // PCRE counts an unset group like an empty match at the
        // beginning of the subject. POSIX uses -1 for both indices.
        let missing = if pcre { (origin, origin - 1) } else { (-1, -1) };
        for (i, span) in spans.iter().enumerate() {
            let (value, begin, end) = span
                .map_or((vec![], missing.0, missing.1), |(start, end)| {
                    (text[start..end].to_vec(), offset(start), offset(end) - 1)
                });
            if bash {
                groups.push(value);
            } else if i == 0 {
                self.assign("MATCH", Data::Scalar(value), false, fds)?;
                for (name, position) in [("MBEGIN", begin), ("MEND", end)] {
                    self.assign(name, Data::Scalar(position.to_string().into()), false, fds)?;
                    if let Some(param) = self.variables.get_mut(name) {
                        param.number = Numeric::Integer(10);
                        param.numeric_value = Some(arithmetic::Number::Int(position));
                    }
                }
            } else {
                groups.push(value);
                starts.push(begin.to_string().into());
                ends.push(end.to_string().into());
            }
        }
        if bash {
            self.assign("BASH_REMATCH", Data::Array(groups), false, fds)?;
        } else if !groups.is_empty() {
            self.assign("match", Data::Array(groups), false, fds)?;
            self.assign("mbegin", Data::Array(starts), false, fds)?;
            self.assign("mend", Data::Array(ends), false, fds)?;
        }
        Ok(())
    }
    // The file/eval frames are popped by their callers even on an error. Check
    // their combined depth before joining eval arguments or opening a file.
    fn check_nested_input(&self) -> Result<()> {
        if self
            .eval_context
            .iter()
            .filter(|c| matches!(c.as_ref(), "eval" | "file"))
            .count()
            >= bounds::NESTING
        {
            return Err(Fault::error("maximum nested evaluation level reached"));
        }
        Ok(())
    }

    /// `test` and `[` with a builtin's name, one part of `[[ ]]` without.
    fn test(
        &mut self,
        mut args: &[Vec<u8>],
        builtin: Option<&'static str>,
        fds: &Descriptors,
    ) -> Result<bool> {
        let Some(name) = builtin else {
            return self.test_atom(args, builtin, fds);
        };
        if args.is_empty() {
            return Ok(false);
        }
        // Src/builtin.c bin_test: parentheses around one or two words, and
        // "!" before three.
        let count = args.len();
        let mut inverted = false;
        if (count == 3 && !test_words::is_binary(&args[1]) || count == 4)
            && args[0] == b"("
            && args[count - 1] == b")"
        {
            args = &args[1..count - 1];
        }
        if count == 4 && args[0] == b"!" {
            inverted = true;
            args = &args[1..];
        }
        // The usual form needs no more reading.
        if args.len() == 3 && test_words::is_binary(&args[1]) {
            return Ok(self.test_atom(args, builtin, fds)? != inverted);
        }
        let posix = self.options.contains_id(opt!("posixbuiltins"));
        let test = test_words::parse(args, posix, name)?;
        Ok(self.test_words(&test, name, fds)? != inverted)
    }

    fn test_words(
        &mut self,
        test: &test_words::Test<'_>,
        builtin: &'static str,
        fds: &Descriptors,
    ) -> Result<bool> {
        use test_words::Test;
        match test {
            Test::Any(tests) => {
                let mut last = Ok(false);
                for (i, test) in tests.iter().enumerate() {
                    last = self.test_words(test, builtin, fds);
                    match &last {
                        Ok(false) => {}
                        // An option that does not exist is as good as false.
                        Err(error) if error.code == 3 && i + 1 < tests.len() => {
                            let text = String::from_utf8_lossy(error.message.as_bytes());
                            self.warn_builtin(builtin, text.into_owned(), fds);
                        }
                        _ => break,
                    }
                }
                last
            }
            Test::All(tests) => {
                for test in tests {
                    if !self.test_words(test, builtin, fds)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Test::Not(test) => Ok(!self.test_words(test, builtin, fds)?),
            Test::Atom(words) => {
                if let [left, b"=~", right] = words.as_slice() {
                    let pcre = self.options.contains_id(opt!("rematchpcre"));
                    return if pcre && self.modules.require('C', "pcre-match") {
                        self.pcre_condition(left, right, fds)
                    } else {
                        self.modules.require('C', "regex-match");
                        self.regex_condition(left, right, fds)
                    };
                }
                let words = words.iter().map(|word| word.to_vec()).collect::<Vec<_>>();
                self.test_atom(&words, Some(builtin), fds)
            }
        }
    }

    fn condition_file<'a>(
        &'a self,
        value: &[u8],
        fds: &'a Descriptors,
    ) -> Result<ConditionFile<'a>> {
        if let Some(fd) = descriptor_number(value) {
            let file = self.descriptor(fd, fds);
            return Ok(file.map_or(ConditionFile::Missing, ConditionFile::Descriptor));
        }
        if value.is_empty() {
            return Ok(ConditionFile::Missing);
        }
        Ok(ConditionFile::Path(self.locate(word::native(value)?)))
    }

    fn test_atom(
        &mut self,
        args: &[Vec<u8>],
        builtin: Option<&'static str>,
        fds: &Descriptors,
    ) -> Result<bool> {
        let text = |v: &[u8]| String::from_utf8_lossy(v).into_owned();
        match args {
            [] => Ok(false),
            [v] => Ok(!v.is_empty()),
            [op, v] if matches!(op.as_slice(), b"!" | b"-z") => Ok(v.is_empty()),
            [op, v] if op == b"-n" => Ok(!v.is_empty()),
            [op, v] if op == b"-t" => Ok(i32::try_from(self.math(&text(v))?.integer())
                .ok()
                .and_then(|fd| platform::file(fds, fd).ok())
                .is_some_and(std::io::IsTerminal::is_terminal)),
            [op, v] if op == b"-v" => {
                let name = text(v);
                let Some((base, rest)) = name.split_once('[') else {
                    return Ok(self.get(&name).is_some());
                };
                // issetvar(): text after the one subscript means unset.
                let mut depth = 1;
                let Some(close) = rest.bytes().position(|c| {
                    depth += i32::from(c == b'[') - i32::from(c == b']');
                    depth == 0
                }) else {
                    return Ok(false);
                };
                if close + 1 != rest.len() {
                    return Ok(false);
                }
                let sub = &rest[..close];
                if sub.is_empty() {
                    return Err(Fault {
                        code: 0,
                        ..Fault::ends_list("invalid subscript")
                    });
                }
                let Some(data) = self.get(base) else {
                    return Ok(false);
                };
                match (data, sub) {
                    (_, "*") => Ok(true),
                    (Data::Association(map), key) if subscript::searches(key) => {
                        self.finds_entry(map, key, fds)
                    }
                    (data @ Data::Association(_), key) => {
                        Ok(self.subscript(data, key, fds)?.is_some())
                    }
                    (Data::Array(_), index) if params::overlong_subscript(index) => Ok(false),
                    (data @ Data::Array(_), index) if subscript::searches(index) => {
                        // A search yields an element number; it must name one.
                        let reach = self.reach(&data, index, Default::default(), fds)?;
                        Ok(reach.element(data.length()).is_some())
                    }
                    (Data::Array(values), index) if index != "@" => {
                        let len = values.len() as i64;
                        let (start, end) = self.indices(index, values.len())?;
                        Ok(start < len && end >= 0 && len > 0)
                    }
                    _ => Ok(false),
                }
            }
            [op, v] => {
                let file = self.condition_file(v, fds)?;
                Ok(match op.as_slice() {
                    b"-e" | b"-a" => file.exists(),
                    b"-f" => file.metadata().is_some_and(|m| m.is_file()),
                    #[cfg(unix)]
                    b"-b" | b"-c" | b"-p" | b"-S" => {
                        use std::os::unix::fs::FileTypeExt;
                        file.metadata().is_some_and(|m| match op.as_slice() {
                            b"-b" => m.file_type().is_block_device(),
                            b"-c" => m.file_type().is_char_device(),
                            b"-p" => m.file_type().is_fifo(),
                            _ => m.file_type().is_socket(),
                        })
                    }
                    // Windows has no POSIX device types or
                    // setuid/setgid/sticky bits, so -b -c -p -S -g -k -u stay false
                    // ("not applicable on Windows"). -O / -G map to the owner and
                    // group SIDs.
                    #[cfg(windows)]
                    b"-b" | b"-c" | b"-p" | b"-S" | b"-g" | b"-k" | b"-u" => false,
                    #[cfg(windows)]
                    b"-O" | b"-G" => match file {
                        ConditionFile::Path(path) => platform::owned(&path, op == b"-G"),
                        ConditionFile::Descriptor(file) => {
                            platform::handle_owned(file, op == b"-G")
                        }
                        ConditionFile::Missing => Ok(false),
                    }
                    .unwrap_or(false),
                    #[cfg(unix)]
                    b"-g" | b"-k" | b"-u" | b"-G" | b"-O" => {
                        use std::os::unix::fs::MetadataExt;
                        file.metadata().is_some_and(|m| match op.as_slice() {
                            b"-g" => m.mode() & 0o2000 != 0,
                            b"-k" => m.mode() & 0o1000 != 0,
                            b"-u" => m.mode() & 0o4000 != 0,
                            b"-O" => m.uid() == platform::identity("EUID"),
                            _ => m.gid() == platform::identity("EGID"),
                        })
                    }
                    b"-N" => file.metadata().is_some_and(
                        |m| matches!((m.modified(), m.accessed()), (Ok(w), Ok(r)) if w >= r),
                    ),
                    b"-d" => file.metadata().is_some_and(|m| m.is_dir()),
                    b"-s" => file.metadata().is_some_and(|m| m.len() > 0),
                    // lstat on a standard-stream alias tests the link itself.
                    #[cfg(unix)]
                    b"-L" | b"-h" if standard_descriptor(v).is_some() => {
                        Path::new(word::native(v)?).is_symlink()
                    }
                    b"-L" | b"-h" => file.is_symlink(),
                    b"-r" | b"-w" => file.can_access(op == b"-w"),
                    #[cfg(windows)]
                    b"-x" if platform::posix_program(word::native(v)?).is_some() => {
                        self.find_command(word::native(v)?, false).is_some()
                    }
                    b"-x" => file.is_executable(&self.environment),
                    b"-o" => {
                        let key = text(v).to_ascii_lowercase().replace('_', "");
                        let (name, invert) = option_key(&key);
                        if !OPTION_NAMES.contains(&name) {
                            // cond.c: status 3 unless POSIX_BUILTINS.
                            if self.options.contains_id(opt!("posixbuiltins")) {
                                return Ok(false);
                            }
                            return Err(Fault {
                                code: 3,
                                ..Fault::error(format!("no such option: {}", text(v)))
                            });
                        }
                        self.options.contains(name) != invert
                    }

                    _ => {
                        return Err(Fault {
                            code: 2,
                            builtin,
                            ..Fault::error(format!("unknown condition: {}", text(op)))
                        });
                    }
                })
            }
            [a, op, b]
                if matches!(op.as_slice(), b"-nt" | b"-ot" | b"-ef")
                    && (a.is_empty() || b.is_empty()) =>
            {
                Ok(false)
            }
            [a, op, b] if matches!(op.as_slice(), b"-nt" | b"-ot") => {
                let modified = |value| -> Result<_> {
                    Ok(self
                        .condition_file(value, fds)?
                        .metadata()
                        .and_then(|m| m.modified().ok()))
                };
                Ok(
                    matches!((modified(a)?, modified(b)?), (Some(l), Some(r)) if if op == b"-nt" { l > r } else { l < r }),
                )
            }
            #[cfg(windows)]
            [a, op, b] if op == b"-ef" => {
                let left = self.condition_file(a, fds)?;
                let right = self.condition_file(b, fds)?;
                Ok(left
                    .with_handle(|l| right.with_handle(|r| platform::same_history_file(l, r)))
                    .unwrap_or(false))
            }
            #[cfg(unix)]
            [a, op, b] if op == b"-ef" => {
                use std::os::unix::fs::MetadataExt;
                let identity = |value| -> Result<_> {
                    Ok(self
                        .condition_file(value, fds)?
                        .metadata()
                        .map(|m| (m.dev(), m.ino())))
                };
                Ok(matches!((identity(a)?, identity(b)?), (Some(l), Some(r)) if l == r))
            }
            [a, op, b] if matches!(op.as_slice(), b"=" | b"==" | b"!=" | b"<" | b">") => {
                Ok(match op.as_slice() {
                    b"!=" => a != b,
                    b"<" => a < b,
                    b">" => a > b,
                    _ => a == b,
                })
            }
            [a, op, b]
                if matches!(
                    op.as_slice(),
                    b"-eq" | b"-ne" | b"-lt" | b"-le" | b"-gt" | b"-ge"
                ) =>
            {
                let relation = match op.as_slice() {
                    b"-eq" => "==",
                    b"-ne" => "!=",
                    b"-lt" => "<",
                    b"-le" => "<=",
                    b"-gt" => ">",
                    _ => ">=",
                };
                // Only [[ ... ]] evaluates arithmetic expressions.
                if builtin.is_none() {
                    return self.compare_math(&text(a), relation, &text(b));
                }
                let operand = |raw: &[u8]| {
                    let value = text(raw);
                    let digits = value.trim_ascii_start();
                    if digits.is_empty() {
                        return Ok(arithmetic::Number::Int(0));
                    }
                    digits
                        .parse::<i64>()
                        .map(arithmetic::Number::Int)
                        .map_err(|_| Fault {
                            code: 2,
                            builtin,
                            ..Fault::error(format!("integer expression expected: {value}"))
                        })
                };
                let l = operand(a)?;
                let r = operand(b)?;
                Ok(l.binary(relation, r)?.truth())
            }
            [first, rest @ ..] => {
                let name = match rest {
                    [op, _] if op.starts_with(b"-") => op,
                    _ => first,
                };
                Err(Fault {
                    code: 2,
                    builtin,
                    ..Fault::error(format!("unknown condition: {}", text(name)))
                })
            }
        }
    }

    // When monitored, a read stage shares the pipeline's process group. The
    // foreground shell adopts assignments only if the job never stopped.
    fn pipeline_assign(&mut self, name: &str, value: Data, fds: &Descriptors) -> Result<()> {
        let Some(file) = self.pipeline_result.clone() else {
            return self.assign(name, value, false, fds);
        };
        #[cfg(unix)]
        {
            let mut active = [0];
            std::os::unix::fs::FileExt::read_exact_at(file.as_ref(), &mut active, 0)?;
            if active == [0] {
                self.pipeline_result = None;
                return self.assign(name, value, false, fds);
            }
        }
        self.assign(name, value.clone(), false, fds)?;
        let mut file = file.as_ref();
        let mut record = Vec::new();
        let field = |record: &mut Vec<u8>, bytes: &[u8]| -> io::Result<()> {
            let n = u32::try_from(bytes.len()).map_err(io::Error::other)?;
            record.extend(n.to_le_bytes());
            record.extend(bytes);
            Ok(())
        };
        field(&mut record, name.as_bytes())?;
        let count = match &value {
            Data::Array(v) => u32::try_from(v.len()).map_err(io::Error::other)?,
            Data::Scalar(_) => u32::MAX,
            Data::Association(_) => {
                return Err(Fault::error("unexpected associative pipeline assignment"));
            }
        };
        record.extend(count.to_le_bytes());
        for bytes in value.fields() {
            field(&mut record, &bytes)?;
        }
        let length = u32::try_from(record.len()).map_err(io::Error::other)?;
        file.write_all(&length.to_le_bytes())?;
        file.write_all(&record)?;
        Ok(())
    }

    fn pushln(&mut self, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let mut argv = Vec::with_capacity(args.len() + 2);
        argv.push(b"-nz".to_vec());
        argv.push(b"--".to_vec());
        argv.extend_from_slice(args);
        self.print_formatted("print", &argv, fds)
    }

    fn ttyctl(&mut self, mut args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let mut freeze = false;
        let mut unfreeze = false;
        while let Some((arg, tail)) = args.split_first() {
            let Some(flags) = arg.strip_prefix(b"-") else {
                break;
            };
            args = tail;
            if flags.is_empty() || flags == b"-" {
                break;
            }
            for &flag in flags {
                match flag {
                    b'f' => freeze = true,
                    b'u' => unfreeze = true,
                    _ => {
                        return Err(Fault {
                            builtin: Some("ttyctl"),
                            ..Fault::error(format!("bad option: -{}", flag as char))
                        });
                    }
                }
            }
        }
        if !args.is_empty() {
            return Err(Fault {
                builtin: Some("ttyctl"),
                ..Fault::error("too many arguments")
            });
        }
        if !freeze && !unfreeze {
            let mut out = platform::file(fds, 1)?;
            writeln!(
                out,
                "tty is {}frozen",
                if self.tty_frozen { "" } else { "not " }
            )?;
            return Ok(0);
        }
        if freeze {
            platform::user_terminal_modes();
            self.tty_frozen = true;
            self.saved_tty = platform::current_terminal_modes();
        }
        if unfreeze {
            self.tty_frozen = false;
            self.saved_tty = None;
        }
        Ok(0)
    }

    fn read_assign(&mut self, name: &str, value: Data, fds: &Descriptors) -> Result<()> {
        self.pipeline_assign(name, value, fds).map_err(|mut error| {
            if error.message.starts_with("not an identifier: ") {
                self.abort_expansion();
                error.location = Some(self.builtin_location(None));
            }
            error
        })
    }

    fn read_builtin(
        &mut self,
        cmd: &'static str,
        mut args: &[Vec<u8>],
        fds: &Descriptors,
    ) -> Result<i32> {
        key_span!(BuiltinRead);
        platform::user_terminal_modes();
        let getln = cmd == "getln";
        let mut timeout = None;
        let mut from_stack = getln;
        let (mut fd, mut delim, mut count) = (0, &b"\n"[..], None);
        let multibyte = self.options.contains_id(opt!("multibyte"));
        let (mut raw, mut array, mut echo, mut assign, mut query) =
            (getln, false, false, true, false);
        let (mut comp_words, mut comp_line, mut comp_pos) = (false, false, false);
        let (mut silent, mut named, mut wait) = (false, false, None);
        while let Some((arg, tail)) = args.split_first() {
            let Some(mut flags) = arg.strip_prefix(b"-") else {
                break;
            };
            args = tail;
            if flags.is_empty() || flags == b"-" {
                break;
            }
            while let Some((&f, rest)) = flags.split_first() {
                flags = rest;
                if getln && !b"AclneE".contains(&f) {
                    return Err(Fault {
                        builtin: Some("getln"),
                        ..Fault::error(format!("bad option: -{}", f as char))
                    });
                }
                match f {
                    b'r' => raw = true,
                    b'z' => from_stack = true,
                    b'A' => array = true,
                    b'c' => comp_words = true,
                    b'l' => comp_line = true,
                    b'n' => comp_pos = true,
                    b'p' => {
                        fd = -1;
                        named = true;
                    }
                    b'E' => echo = true,
                    b'e' => {
                        echo = true;
                        assign = false;
                    }
                    b's' => silent = true,
                    b'q' => {
                        query = true;
                        count = Some(1);
                    }
                    // A number may follow in the word or as the next one.
                    b't' | b'k' => {
                        let digit = |v: &[u8]| v.first().is_some_and(u8::is_ascii_digit);
                        let value = if digit(rest) {
                            flags = b"";
                            Some(rest)
                        } else if let Some((v, tail)) = args.split_first()
                            && digit(v)
                        {
                            args = tail;
                            flags = b"";
                            Some(v.as_slice())
                        } else {
                            None
                        };
                        if f == b't' {
                            wait = Some(value);
                            continue;
                        }
                        count = Some(match value.map(String::from_utf8_lossy) {
                            None => 1,
                            // It reads one at least.
                            Some(text) => {
                                text.parse::<usize>().map(|n| n.max(1)).map_err(|_| {
                                    let text = format!("number expected after -k: {text}");
                                    Fault {
                                        builtin: Some(cmd),
                                        ..Fault::error(text)
                                    }
                                })?
                            }
                        });
                    }
                    b'd' | b'u' => {
                        let val: &[u8] = if !rest.is_empty() {
                            rest
                        } else {
                            let (v, t) = args.split_first().ok_or_else(|| Fault {
                                builtin: Some(cmd),
                                ..Fault::error(format!("argument expected: -{}", f as char))
                            })?;
                            args = t;
                            v
                        };
                        match f {
                            b'd' => {
                                let first = val
                                    .utf8_chunks()
                                    .next()
                                    .and_then(|chunk| chunk.valid().chars().next());
                                let size = if multibyte {
                                    first.map_or(1, char::len_utf8)
                                } else {
                                    1
                                };
                                delim = val.get(..size).unwrap_or(b"\0");
                            }
                            b'u' => {
                                named = true;
                                let text = String::from_utf8_lossy(val);
                                fd = if text == "p" {
                                    -1
                                } else {
                                    text.parse().map_err(|_| Fault {
                                        builtin: Some(cmd),
                                        ..Fault::error(format!("number expected after -u: {text}"))
                                    })?
                                }
                            }
                            _ => unreachable!(),
                        }
                        break;
                    }
                    _ => {
                        return Err(Fault {
                            builtin: Some(cmd),
                            ..Fault::error(format!("bad option: -{}", f as char))
                        });
                    }
                }
            }
        }
        // A first word `?text` is a prompt and no name.
        let mut prompt = None;
        if let Some((first, tail)) = args.split_first()
            && let Some(at) = first.iter().position(|&b| b == b'?')
        {
            prompt = Some(&first[at + 1..]);
            if at == 0 {
                args = tail;
            }
        }
        let default = if array { "reply" } else { "REPLY" };
        let mut names: Vec<String> = args
            .iter()
            .map(|a| String::from_utf8_lossy(a).into_owned())
            .collect();
        match names.first_mut() {
            None => names.push(default.into()),
            Some(name) if prompt.is_some() && args[0].contains(&b'?') => {
                name.truncate(name.find('?').unwrap_or(name.len()));
            }
            Some(_) => {}
        }
        if array && names.len() > 1 {
            return Err(Fault {
                builtin: Some(cmd),
                ..Fault::error("only one array argument allowed")
            });
        }
        if comp_words || comp_line || comp_pos {
            if !self.editor.as_ref().is_some_and(|e| e.in_completion()) {
                return Err(Fault {
                    builtin: Some(cmd),
                    ..Fault::error("option valid only in functions called from completion")
                });
            }
            if comp_pos {
                let ksh = self.options.contains_id(opt!("ksharrays"));
                let value = if comp_words {
                    let current = self
                        .get("CURRENT")
                        .and_then(|d| String::from_utf8(d.scalar()).ok()?.parse::<usize>().ok())
                        .unwrap_or(1);
                    if ksh {
                        current.saturating_sub(1)
                    } else {
                        current
                    }
                } else {
                    self.editor.as_ref().unwrap().cursor() + usize::from(!ksh)
                };
                let text = value.to_string().into_bytes();
                if echo {
                    let mut out = platform::file(fds, 1)?;
                    out.write_all(&text)?;
                    writeln!(out)?;
                }
                if assign {
                    if array {
                        self.read_assign(&names[0], Data::Array(vec![text]), fds)?;
                    } else {
                        for (i, name) in names.iter().enumerate() {
                            let val = if i == 0 { text.clone() } else { Vec::new() };
                            self.read_assign(name, Data::Scalar(val), fds)?;
                        }
                    }
                }
                return Ok(0);
            }
            if comp_words {
                let words = self.get("words").map(Data::fields).unwrap_or_default();
                if array {
                    if echo {
                        for v in &words {
                            let mut out = platform::file(fds, 1)?;
                            out.write_all(v)?;
                            writeln!(out)?;
                        }
                    }
                    if assign {
                        self.read_assign(&names[0], Data::Array(words), fds)?;
                    }
                } else {
                    for (i, name) in names.iter().enumerate() {
                        let v = if i + 1 == names.len() {
                            words
                                .get(i..)
                                .map_or_else(Vec::new, |tail| tail.join(&b' '))
                        } else {
                            words.get(i).cloned().unwrap_or_default()
                        };
                        if echo {
                            let mut out = platform::file(fds, 1)?;
                            out.write_all(&v)?;
                            writeln!(out)?;
                        }
                        if assign {
                            self.read_assign(name, Data::Scalar(v), fds)?;
                        }
                    }
                }
                return Ok(0);
            }
            let line: Vec<u8> = self.editor.as_ref().unwrap().text().into_bytes();
            if echo {
                let mut out = platform::file(fds, 1)?;
                out.write_all(&line)?;
                writeln!(out)?;
            }
            if assign {
                if array {
                    self.read_assign(&names[0], Data::Array(vec![line]), fds)?;
                } else {
                    for (i, name) in names.iter().enumerate() {
                        let val = if i == 0 { line.clone() } else { Vec::new() };
                        self.read_assign(name, Data::Scalar(val), fds)?;
                    }
                }
            }
            return Ok(0);
        }
        // Keys come from the terminal, whatever descriptor 0 is, and in the line
        // editor from there.
        let edits = self.edits_line();
        let typed = count.is_some() && !named && !from_stack && self.reads_keys();
        let terminal = if count.is_some() && !named && !typed {
            let own = fds.get(&0).and_then(Option::as_deref);
            if own.is_some_and(std::io::IsTerminal::is_terminal) {
                own.map(std::fs::File::try_clone).transpose()?
            } else if let Some(terminal) = platform::terminal_input() {
                Some(terminal)
            } else {
                platform::file(fds, 2)?.write_all(b"not interactive and can't open terminal\n")?;
                return Ok(1);
            }
        } else {
            None
        };
        let interactive = self.options.contains_id(opt!("interactive"));
        let own = fds.get(&0).and_then(Option::as_deref);
        let at_terminal = own.is_some_and(std::io::IsTerminal::is_terminal);
        if let Some(prompt) = prompt
            && (count.is_some() || interactive || at_terminal)
        {
            // zsh asks on the terminal that the answer comes from (its
            // `shout`), so an error stream that leads elsewhere, as in
            // `compinit 2>/dev/null`, does not hide the question. A subshell
            // has that stream for keys only (entersubsh).
            let shell = interactive && at_terminal && !edits && self.subshell_level == 0;
            let asked = terminal.as_ref().or_else(|| own.filter(|_| shell));
            if !asked.is_some_and(|input| platform::ask_on_terminal(input, prompt)) {
                platform::file(fds, 2)?.write_all(prompt)?;
            }
        }
        if let Some(value) = wait {
            let seconds = match value {
                None => 0.0,
                Some(text) => match self.math(&String::from_utf8_lossy(text))? {
                    arithmetic::Number::Int(seconds) => seconds as f64,
                    arithmetic::Number::Float(seconds) => seconds,
                },
            };
            timeout = Some(
                std::time::Duration::try_from_secs_f64(seconds.max(0.0))
                    .unwrap_or(std::time::Duration::MAX),
            );
        }
        let coprocess;
        let mut complete = true;
        let popped = if let Some(count) = count.filter(|_| typed) {
            let (keys, all) = self.typed_keys(count, timeout.take(), fds)?;
            complete = all;
            Some(keys)
        } else if from_stack {
            self.line_stack().pop().map(|(s, _)| s)
        } else {
            None
        };
        if from_stack && popped.is_none() {
            if assign {
                if array {
                    self.read_assign(&names[0], Data::Array(vec![]), fds)?;
                } else {
                    for name in &names {
                        self.read_assign(name, Data::Scalar(vec![]), fds)?;
                    }
                }
            }
            return Ok(1);
        }
        let mut stack_input = popped.as_deref().unwrap_or_default();
        let input = if from_stack || typed {
            None
        } else if fd == -1 {
            coprocess = self.coprocess_fd(false)?;
            Some(coprocess.as_ref())
        } else if terminal.is_some() {
            terminal.as_ref()
        } else {
            fds.get(&fd).and_then(Option::as_deref)
        };
        // `-s` hides what is typed; keys and another delimiter need no Enter.
        let keys = match input {
            Some(input) if !edits && (silent || count.is_some() || delim != b"\n") => {
                platform::KeyInput::start(input, silent, count.is_some() || delim != b"\n")
            }
            _ => None,
        };
        let started = std::time::Instant::now();
        let mut protected = vec![];
        let mut bytes = vec![];
        let mut ended = !from_stack && input.is_none() && !(typed && complete);
        let mut escaped = false;
        let mut chars = 0;
        let mut char_start = 0;
        #[cfg(windows)]
        let gives_keys = input.is_some_and(std::io::IsTerminal::is_terminal);
        #[cfg(windows)]
        let mode = input.and_then(platform::cooked_input);
        #[cfg(windows)]
        let cooked = mode.is_some();
        #[cfg(not(windows))]
        let cooked = false;
        #[cfg(windows)]
        let mut silent_line = mode.and_then(|mode| {
            (self.zpty_worker && count.is_none() && delim == b"\n")
                .then(|| zpty::SilentLine::for_mode(mode))
                .flatten()
        });
        let mut buffered_line = false;
        let mut ahead = input.and_then(platform::ReadAhead::new);
        while count.is_none_or(|n| chars < n) {
            let mut b = [0];
            if ahead.is_some() {
                // A file is always ready. A trap may read from it too.
                if self.interruptible() && self.signal_ready() {
                    drop(ahead.take());
                    self.pending_signals(fds);
                    if self.jump.is_some() {
                        return Ok(self.last);
                    }
                    ahead = input.and_then(platform::ReadAhead::new);
                }
            } else if let Some(input) = input
                && !buffered_line
                && (self.interruptible() || timeout.is_some())
            {
                if self.signal_ready() {
                    self.pending_signals(fds);
                }
                self.check_idle(fds);
                if self.jump.is_some() {
                    return Ok(self.last);
                }
                // zsh's -t checks availability before consuming the first byte.
                let remaining = timeout.map(|d| d.saturating_sub(started.elapsed()));
                let quantum = std::time::Duration::from_millis(25);
                match platform::ready(input, remaining.map_or(quantum, |d| d.min(quantum))) {
                    Ok(true) => {}
                    Ok(false) if timeout.is_some_and(|d| started.elapsed() >= d) => {
                        return Ok(1 + i32::from(query));
                    }
                    Ok(false) => continue,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e.into()),
                }
            }
            let result = if let Some(ahead) = &mut ahead {
                ahead.byte().map(|byte| {
                    b[0] = byte.unwrap_or_default();
                    usize::from(byte.is_some())
                })
            } else if let Some(mut file) = input {
                #[cfg(windows)]
                if let Some(line) = &mut silent_line {
                    match line.read_byte(file) {
                        Ok(Some(byte)) => {
                            b[0] = byte;
                            Ok(1)
                        }
                        Ok(None) => {
                            buffered_line = true;
                            timeout = None;
                            if self.signal_ready() {
                                self.pending_signals(fds);
                                if self.jump.is_some() {
                                    return Ok(self.last);
                                }
                            }
                            continue;
                        }
                        Err(error) => Err(error),
                    }
                } else {
                    file.read(&mut b)
                }
                #[cfg(not(windows))]
                file.read(&mut b)
            } else {
                stack_input.read(&mut b)
            };
            match result {
                Ok(0) => {
                    ended |= !from_stack;
                    break;
                }
                Ok(_) => {
                    timeout = None;
                    if let Some(e) = &mut self.editor {
                        e.key_arrived();
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            }
            // A console that gives keys at once sends Enter as a carriage return.
            #[cfg(windows)]
            if b[0] == b'\r' && gives_keys && !cooked {
                b[0] = b'\n';
            }
            let c = b[0];
            // A cooked Windows console consumes the whole line of key events
            // on the first one-byte read. PeekConsoleInput cannot see the
            // remaining bytes held by conhost, including the final LF.
            buffered_line = cooked && c != b'\n';
            let prefix = &delim[..delim.len() - 1];
            if !from_stack
                && count.is_none()
                && !escaped
                && delim.last() == Some(&c)
                && bytes.ends_with(prefix)
                && !protected[protected.len() - prefix.len()..].contains(&true)
            {
                bytes.truncate(bytes.len() - prefix.len());
                protected.truncate(bytes.len());
                #[cfg(windows)]
                if delim == b"\n" && bytes.last() == Some(&b'\r') {
                    bytes.pop();
                    protected.pop();
                }
                break;
            }
            if !raw && count.is_none() && !escaped && c == b'\\' {
                escaped = true;
                continue;
            }
            if !escaped || c != b'\n' {
                bytes.push(c);
                protected.push(escaped);
                if count.is_some() {
                    if !multibyte {
                        chars += 1;
                    } else {
                        match std::str::from_utf8(&bytes[char_start..]) {
                            Err(e) if e.error_len().is_none() => {}
                            _ => {
                                chars += 1;
                                char_start = bytes.len();
                            }
                        }
                    }
                }
            }
            escaped = false;
        }
        drop(ahead);
        drop(keys);
        let mut yes = false;
        if query {
            yes = matches!(&*bytes, b"y" | b"Y");
            bytes = if yes { b"y".into() } else { b"n".into() };
        }
        if count.is_some() {
            if echo {
                platform::file(fds, 1)?.write_all(&bytes)?;
            }
            if assign {
                self.read_assign(&names[0], Data::Scalar(bytes), fds)?;
            }
            return Ok(match (query, ended) {
                (true, true) => 2,
                (true, false) => i32::from(!yes),
                (false, ended) => i32::from(ended),
            });
        }
        let ifs = self.ifs();
        let fields = (!array).then_some(names.len());
        let parts = read_fields(&bytes, &ifs, &protected, multibyte, fields);
        if echo {
            let mut out = platform::file(fds, 1)?;
            for part in &parts {
                out.write_all(&bytes[part.clone()])?;
                writeln!(out)?;
            }
        }
        if assign && array {
            let values = parts.into_iter().map(|r| bytes[r].to_vec()).collect();
            self.read_assign(&names[0], Data::Array(values), fds)?;
        } else if assign {
            for (name, part) in names.iter().zip(parts) {
                self.read_assign(name, Data::Scalar(bytes[part].to_vec()), fds)?;
            }
        }
        Ok(i32::from(ended))
    }
}

/// Where the characters of a text are. A byte that is part of none is one.
fn characters(text: &[u8], multibyte: bool) -> impl Iterator<Item = std::ops::Range<usize>> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let start = at;
        let width = if !multibyte || text.get(at)?.is_ascii() {
            1
        } else {
            let chunk = text[at..].utf8_chunks().next()?;
            chunk.valid().chars().next().map_or(1, char::len_utf8)
        };
        at += width;
        (start < text.len()).then_some(start..at)
    })
}

/// How `read` cuts a line (bin_read in Src/builtin.c). A separator that is no
/// white space ends a field even at the end of the line, so the array has an
/// empty one behind it. With `count` names the last one takes the rest.
fn read_fields(
    line: &[u8],
    ifs: &[u8],
    protected: &[bool],
    multibyte: bool,
    count: Option<usize>,
) -> Vec<std::ops::Range<usize>> {
    let units = |text| characters(text, multibyte);
    let blank = |b: u8| matches!(b, b' ' | b'\t' | b'\n');
    // White space that IFS lists twice in a row separates like a colon.
    let mut white = Vec::new();
    let mut other = Vec::new();
    let mut separators = units(ifs).peekable();
    while let Some(range) = separators.next() {
        let c = &ifs[range];
        if !blank(c[0]) || separators.next_if(|next| ifs[next.clone()] == *c).is_some() {
            other.push(c);
        } else {
            white.push(c);
        }
    }
    let mut fields = Vec::new();
    // Whether a separator now stands for an empty field.
    let mut first = true;
    let mut rest = units(line).peekable();
    let mut ended = false;
    while !ended && count.is_none_or(|n| fields.len() + 1 < n) {
        let mut field: Option<std::ops::Range<usize>> = None;
        let mut close = None;
        ended = true;
        for range in rest.by_ref() {
            let c = &line[range.clone()];
            if !protected[range.start] {
                let is_white = white.contains(&c);
                if is_white || other.contains(&c) {
                    let ends = field.is_some() || !is_white && first;
                    first |= !is_white;
                    if ends {
                        close = Some(range.start);
                        ended = false;
                        break;
                    }
                    continue;
                }
            }
            first = false;
            field = Some(field.map_or(range.start, |f| f.start)..range.end);
        }
        let end = close.unwrap_or(line.len());
        fields.push(field.unwrap_or(end..end));
    }
    let Some(count) = count else {
        return fields;
    };
    fields.resize(count - 1, line.len()..line.len());
    // The last name: no separators before it, no white space behind it.
    let mut start = line.len();
    while let Some(range) = rest.next_if(|range| {
        let c = &line[range.clone()];
        if protected[range.start] {
            return false;
        }
        if white.contains(&c) {
            return true;
        }
        !std::mem::replace(&mut first, true) && other.contains(&c)
    }) {
        start = range.end;
    }
    if let Some(range) = rest.peek() {
        start = range.start;
    }
    let mut end = line.len();
    while end > start && white.contains(&&line[end - 1..end]) {
        end -= 1;
    }
    fields.push(start..end);
    fields
}

#[derive(Clone, Default)]
pub(super) struct Disabled {
    pub words: u64,
    pub patterns: u16,
    pub builtins: std::collections::BTreeSet<Vec<u8>>,
    pub aliases: SharedMap<Vec<u8>, Vec<u8>>,
    pub global: SharedMap<Vec<u8>, Vec<u8>>,
    pub suffix: SharedMap<Vec<u8>, Vec<u8>>,
    pub functions: functions::Functions,
}

/// A name, the kind of thing that it stands for, and where that is.
type Meaning = (Vec<u8>, &'static str, Option<Vec<u8>>);

/// How `whence` and its other names describe what they find.
struct Whence {
    /// Print a function, with `-f` and in the csh form.
    definition: bool,
    verbose: bool,
    csh: bool,
    kind: bool,
    command: bool,
    /// Show where symbolic links lead: at once, or every step.
    symlinks: Option<bool>,
    indent: String,
}

/// The path with its last component followed by one link, in a real folder.
fn link_target(path: &std::path::Path) -> Option<std::path::PathBuf> {
    let real = |path: &std::path::Path| {
        let folder = platform::physical_path(path.parent()?).ok()?;
        Some(folder.join(path.file_name()?))
    };
    let path = real(path)?;
    match std::fs::read_link(&path) {
        Ok(target) => real(&path.parent()?.join(target)),
        Err(_) => Some(path),
    }
}

impl Runtime {
    /// An alias table by the zsh/parameter name that shows it.
    pub(super) fn alias_table(&mut self, name: &str) -> Option<&mut SharedMap<Vec<u8>, Vec<u8>>> {
        Some(match name {
            "aliases" => &mut self.aliases,
            "galiases" => &mut self.global_aliases,
            "saliases" => &mut self.suffix_aliases,
            "dis_aliases" => &mut self.disabled.aliases,
            "dis_galiases" => &mut self.disabled.global,
            "dis_saliases" => &mut self.disabled.suffix,
            _ => return None,
        })
    }

    /// Regular and global aliases, enabled or not, share one set of names.
    /// Suffix aliases have their own. A new alias replaces its namesake.
    pub(super) fn define_alias(&mut self, name: &str, key: &[u8], value: &[u8]) {
        let family: &[&str] = if name.ends_with("saliases") {
            &["saliases", "dis_saliases"]
        } else {
            &["aliases", "galiases", "dis_aliases", "dis_galiases"]
        };
        for &member in family {
            let Some(table) = self.alias_table(member) else {
                continue;
            };
            if member == name {
                table.insert(key.into(), value.into());
            } else if table.contains_key(key) {
                table.remove(key);
            }
        }
    }
}

impl Shell<'_> {
    fn toggle(&mut self, enable: bool, args: &[Vec<u8>], fds: &Descriptors) -> Result<i32> {
        let mut names = args;
        let mut flags = Vec::new();
        while let Some((flag, rest)) = names.split_first() {
            let Some(options) = flag.strip_prefix(b"-") else {
                break;
            };
            names = rest;
            if options == b"-" || options.is_empty() {
                break;
            }
            if options.iter().any(|c| !b"afmprs".contains(c)) {
                return Err(Fault::error("invalid enable/disable option"));
            }
            flags.extend_from_slice(options);
        }
        let kind = b"pfrsa"
            .iter()
            .copied()
            .find(|c| flags.contains(c))
            .unwrap_or(b'b');
        // zsh handles pattern operators separately, always as literal tokens.
        if kind == b'p' && names.is_empty() {
            let d = &self.disabled;
            let mut out = platform::file(fds, 1)?;
            let mut separator = "";
            for (i, op) in pattern::OPERATORS.iter().enumerate() {
                if (d.patterns & (1 << i) == 0) == enable {
                    write!(out, "{separator}'{op}'")?;
                    separator = " ";
                }
            }
            if !separator.is_empty() {
                writeln!(out)?;
            }
            return Ok(0);
        }

        let command = if enable { "enable" } else { "disable" };
        let (patterns, mut status) = if flags.contains(&b'm') && kind != b'p' {
            self.operand_patterns(command, names, fds)
        } else {
            (vec![], 0)
        };
        let ascii = self.ascii_locale();
        let elements = |enable: bool| {
            let mut list = std::collections::BTreeSet::<&[u8]>::new();
            let d = &self.disabled;
            match kind {
                b'a' => {
                    let (regular, global) = if enable {
                        (&self.aliases, &self.global_aliases)
                    } else {
                        (&d.aliases, &d.global)
                    };
                    list.extend(regular.keys().chain(global.keys()).map(Vec::as_slice));
                }
                b'f' => list.extend(
                    if enable {
                        &self.functions
                    } else {
                        &d.functions
                    }
                    .keys()
                    .map(Vec::as_slice),
                ),
                b'r' => list.extend(
                    zeta_lex::KEYWORDS
                        .iter()
                        .filter(|s| {
                            zeta_lex::reserved_word(s)
                                && (d.words & zeta_lex::keyword_bit(s) == 0) == enable
                        })
                        .map(|s| s.as_bytes()),
                ),
                b's' => list.extend(
                    if enable {
                        &self.suffix_aliases
                    } else {
                        &d.suffix
                    }
                    .keys()
                    .map(Vec::as_slice),
                ),
                _ => list.extend(
                    BUILTINS
                        .iter()
                        .chain(DECLARATIONS)
                        .copied()
                        .chain(self.modules.builtin_names())
                        .map(|s| s.as_bytes())
                        .filter(|s| d.builtins.contains(*s) != enable),
                ),
            }
            list
        };
        if names.is_empty() {
            let d = &self.disabled;
            let mut out = platform::file(fds, 1)?;
            for n in elements(enable) {
                match kind {
                    b'a' | b's' => {
                        let value = match (kind, enable) {
                            (b's', true) => &self.suffix_aliases[n],
                            (b's', false) => &d.suffix[n],
                            (_, true) => self
                                .aliases
                                .get(n)
                                .unwrap_or_else(|| &self.global_aliases[n]),
                            (_, false) => d.aliases.get(n).unwrap_or_else(|| &d.global[n]),
                        };
                        out.write_all(&expansion::quote_bytes(n))?;
                        out.write_all(b"=")?;
                        out.write_all(&expansion::display_quoted(
                            value,
                            self.options.contains_id(opt!("extendedglob")),
                            self.options.contains_id(opt!("rcquotes")),
                        ))?;
                    }
                    b'f' => {
                        let functions = if enable {
                            &self.functions
                        } else {
                            &d.functions
                        };
                        functions[n].print_definition(n, "\t", ascii, &mut out)?;
                    }
                    _ => out.write_all(n)?,
                }
                writeln!(out)?;
            }
            return Ok(0);
        }
        let selected;
        if flags.contains(&b'm') && kind != b'p' {
            // Both states count toward success, even for an idempotent toggle.
            let matches = |name: &&[u8]| patterns.iter().any(|p| p.matches(name));
            selected = elements(!enable)
                .into_iter()
                .filter(matches)
                .map(<[u8]>::to_vec)
                .collect::<Vec<_>>();
            if selected.is_empty() && !elements(enable).iter().any(matches) {
                return Ok(1);
            }
            names = &selected;
        }
        let mut invalid_pattern = None;
        for key in names {
            let name = String::from_utf8_lossy(key);
            let sh: &mut Runtime = &mut self.state;
            let d = &mut sh.disabled;
            let found = match kind {
                b's' => {
                    let (from, to) = if enable {
                        (&mut d.suffix, &mut sh.suffix_aliases)
                    } else {
                        (&mut sh.suffix_aliases, &mut d.suffix)
                    };
                    if let Some(value) = from.remove(key) {
                        to.insert(key.clone(), value);
                        true
                    } else {
                        to.contains_key(key)
                    }
                }
                b'a' => {
                    let mut moved = false;
                    for (active, inactive) in [
                        (&mut sh.aliases, &mut d.aliases),
                        (&mut sh.global_aliases, &mut d.global),
                    ] {
                        let (from, to) = if enable {
                            (inactive, active)
                        } else {
                            (active, inactive)
                        };
                        if let Some(v) = from.remove(key) {
                            to.insert(key.clone(), v);
                            moved = true;
                        }
                    }
                    moved
                }
                b'f' => {
                    let (from, to) = if enable {
                        (&mut d.functions, &mut sh.functions)
                    } else {
                        (&mut sh.functions, &mut d.functions)
                    };
                    if let Some(f) = from.remove(key) {
                        to.insert(key.clone(), f);
                        true
                    } else {
                        false
                    }
                }
                b'r' if zeta_lex::reserved_word(&name) => {
                    let bit = zeta_lex::keyword_bit(&name);
                    if enable {
                        d.words &= !bit
                    } else {
                        d.words |= bit
                    }
                    true
                }
                b'p' => {
                    if let Some(i) = pattern::OPERATORS.iter().position(|&s| s == name) {
                        if enable {
                            d.patterns &= !(1 << i)
                        } else {
                            d.patterns |= 1 << i
                        }
                        true
                    } else {
                        false
                    }
                }
                b'b' if is_core_builtin(name.as_ref())
                    || DECLARATIONS.contains(&name.as_ref())
                    || sh.modules.available('b', &name) =>
                {
                    if enable {
                        d.builtins.remove(key);
                    } else {
                        d.builtins.insert(key.clone());
                    }
                    true
                }
                _ => false,
            };
            if !found {
                status = 1;
                if kind == b'p' {
                    invalid_pattern.get_or_insert_with(|| format!("invalid pattern: {name}"));
                } else {
                    self.warn_builtin(command, format!("no such hash table element: {name}"), fds);
                }
            }
        }
        if let Some(message) = invalid_pattern {
            return Err(self.abort_builtin(Some(command), message));
        }
        Ok(status)
    }
}

fn sort_set_operands(values: &mut [Vec<u8>], ascending: Option<bool>) {
    match ascending {
        Some(true) => values.sort(),
        Some(false) => values.sort_by(|a, b| b.cmp(a)),
        None => {}
    }
}

/// A pattern as cond.c traces it (QT_BACKSLASH_PATTERN): characters the
/// pattern already escapes stay escaped and quoted shell syntax gets a
/// backslash, so the traced line reads back as the same pattern.
fn trace_pattern(source: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(source.len());
    let mut bytes = source.iter();
    while let Some(&b) = bytes.next() {
        if b == b'\\' {
            out.push(b);
            out.extend(bytes.next());
            continue;
        }
        if matches!(
            b,
            b' ' | b'\t' | b'\n' | b'\'' | b'"' | b'$' | b'`' | b';' | b'&'
        ) {
            out.push(b'\\');
        }
        out.push(b);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::eval_at;

    fn prepare_command(source: &str) -> (Vec<Vec<u8>>, ExecOptions) {
        let dir = tempfile::tempdir().unwrap();
        let mut session =
            Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
        session.shell.environment.remove("ARGV0");
        let script = zeta_parse::parse(source).unwrap();
        let command = &script.list[0].first.commands[0];
        let Form::Simple(parts) = &command.form else {
            panic!("expected a simple command");
        };
        let mut cmd = session
            .shell
            .prepare(
                parts,
                !command.redirections.is_empty(),
                &Descriptors::new(),
                &mut HashMap::new(),
                &mut None,
            )
            .unwrap();
        let opts = cmd.spawn_options(&session.shell.environment).unwrap();
        (cmd.words, opts)
    }

    #[test]
    fn cd_dot_follows_a_directory_renamed_under_the_shell() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("bar")).unwrap();
        let bar = platform::physical_path(&dir.path().join("bar")).unwrap();
        for (case, chase) in [None, Some(opt!("chaselinks")), Some(opt!("chasedots"))]
            .into_iter()
            .enumerate()
        {
            let mut session =
                Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
            let shell = &mut session.shell;
            if let Some(option) = chase {
                shell.options.insert_id(option);
            }
            let fds = Descriptors::new();
            // The logical PWD is gone; the real directory now lives at bar.
            let gone = dir.path().join("foo");
            shell.cwd = gone.clone();
            shell.cwd_anchor = None;
            let error = shell.change_directory("cd", &[b".".to_vec()], &fds);
            assert!(error.is_err(), "{case}: nothing to follow");
            shell.cwd_anchor = Some(Arc::new(platform::DirectoryAnchor::Moved(bar.clone())));
            assert_eq!(
                shell
                    .change_directory("cd", &[b".".to_vec()], &fds)
                    .unwrap(),
                0
            );
            assert_eq!(shell.cwd, bar, "{case}");
            assert_eq!(shell.old_cwd.as_deref(), Some(gone.as_path()), "{case}");
            assert_eq!(shell.environment.get("PWD").unwrap(), bar.as_os_str());
            // An operand that exists logically still wins over the anchor.
            shell.cwd = gone.clone();
            shell.cwd_anchor = Some(Arc::new(platform::DirectoryAnchor::Moved(bar.clone())));
            shell
                .change_directory("cd", &[b"..".to_vec()], &fds)
                .unwrap();
            assert_eq!(
                platform::physical_path(&shell.cwd).unwrap(),
                platform::physical_path(dir.path()).unwrap(),
                "{case}"
            );
            // Absolute operands are never retried from the anchor.
            shell.cwd = gone.clone();
            shell.cwd_anchor = Some(Arc::new(platform::DirectoryAnchor::Moved(bar.clone())));
            assert!(
                shell
                    .change_directory("cd", &[word::directory_bytes(&gone)], &fds)
                    .is_err()
            );
        }
    }

    #[test]
    fn command_exec_builds_child_arguments_before_spawn() {
        for (source, zero, clear) in [
            ("exec -a 'new name' tool arg", "new name", false),
            ("exec -claexplicit tool arg", "explicit", true),
            ("exec -l tool arg", "-tool", false),
            ("exec -c - tool arg", "-tool", true),
            ("- exec -c tool arg", "-tool", true),
            ("- tool arg", "-tool", false),
        ] {
            let (words, opts) = prepare_command(source);
            assert_eq!(words, [b"tool".to_vec(), b"arg".to_vec()], "{source}");
            assert_eq!(opts.argv0.as_deref(), Some(zero.as_bytes()), "{source}");
            assert_eq!(opts.clear_env, clear, "{source}");
        }
    }

    #[test]
    fn command_default_path_composes_with_exec() {
        let (words, opts) = prepare_command("command -p tool arg");
        assert_eq!(words, [b"tool".to_vec(), b"arg".to_vec()]);
        assert!(opts.default_path && !opts.clear_env);

        let (words, opts) = prepare_command("exec -c command -p -- tool arg");
        assert_eq!(words, [b"tool".to_vec(), b"arg".to_vec()]);
        assert!(opts.default_path && opts.clear_env);

        let (words, opts) = prepare_command("- command -p tool arg");
        assert_eq!(words, [b"tool".to_vec(), b"arg".to_vec()]);
        assert!(opts.default_path);
        assert_eq!(opts.argv0.as_deref(), Some(b"-tool".as_slice()));
    }

    #[test]
    fn command_lookup_reports_suffix_alias_and_autoload_without_loading() {
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) = eval_at(
            "path=(); alias -s txt='print open'; autoload later
             command -v sample.txt later
             command -V sample.txt later typeset",
            dir.path(),
        );
        assert_eq!(
            out,
            concat!(
                "print open\nlater\ntxt is a suffix alias for print open\n",
                "later is an autoload shell function\ntypeset is a reserved word\n",
            ),
            "{err}"
        );
        assert_eq!(status.last, 0);
    }

    #[test]
    fn command_lookup_distinguishes_aliases_functions_builtins_and_keywords() {
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) = eval_at(
            "path=(); f() { : }; alias say='print hello'; alias -g G=world
             command -v print f say 'G' if exec -
             command -V print f say 'G' if nocorrect command builtin noglob",
            dir.path(),
        );
        assert_eq!(
            out,
            concat!(
                "print\nf\nalias say='print hello'\nalias -g G=world\nif\nexec\n-\n",
                "print is a shell builtin\nf is a shell function from zsh\nsay is an alias for print hello\n",
                "G is a global alias for world\nif is a reserved word\nnocorrect is a reserved word\n",
                "command is a shell builtin\nbuiltin is a shell builtin\nnoglob is a shell builtin\n",
            ),
            "{err}"
        );
        assert_eq!(status.last, 0);
    }

    #[test]
    fn command_verbose_reports_function_origin_in_script() {
        // zsh 5.9 -f probe.zsh reports the script that defined f.
        let dir = tempfile::tempdir().unwrap();
        let source = "f() { :; }\ncommand -V f >result";
        let script = zeta_parse::parse(source).unwrap();
        let mut state = new_runtime("probe.zsh", dir.path().into(), &[]);
        let status = run(&script, source, "probe.zsh", &mut state, Descriptors::new());
        assert_eq!(status.last, 0);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("result")).unwrap(),
            "f is a shell function from probe.zsh\n"
        );
    }

    #[test]
    fn command_verbose_does_not_use_command_argzero_as_origin() {
        let dir = tempfile::tempdir().unwrap();
        let source = "f() { :; }";
        let script = zeta_parse::parse(source).unwrap();
        let mut state = new_runtime("label", dir.path().into(), &[]);
        state.eval_context = vec!["cmdarg".into()];
        let status = run(&script, source, "label", &mut state, Descriptors::new());
        assert_eq!(status.last, 0);
        let (status, out, err) = crate::tests::eval_in("command -V f", state);
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(out, "f is a shell function from zsh\n", "{err}");
    }

    #[test]
    fn command_lookup_reports_the_defining_file_after_source_returns() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("two words"), "h() { :; }").unwrap();
        let (status, out, err) = eval_at(
            "source './two words'; command -v h; command -V h",
            dir.path(),
        );
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(
            out, "h\nh is a shell function from './two words'\n",
            "{err}"
        );
    }

    #[test]
    fn command_builtin_refuses_functions_even_after_expansion() {
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) = eval_at(
            "path=(); f() { print wrong }; builtin f; b=builtin; $b f",
            dir.path(),
        );
        assert!(out.is_empty());
        assert_eq!(status.last, 1, "{err}");
        assert_eq!(err.matches("no such builtin: f").count(), 2, "{err}");
    }

    fn marker_directory() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let tool = dir.path().join("marker.EXE");
        std::fs::write(&tool, []).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        dir
    }

    #[test]
    fn command_v_does_not_hash_with_correct_and_no_hashcmds() {
        // zsh 5.9 finds the executable, but unhash still returns 1.
        let dir = marker_directory();
        let (status, _, err) = eval_at(
            "PATHEXT=.EXE; path=($PWD); unsetopt hashcmds hashlistall; setopt correct
             command -v marker.EXE >/dev/null || exit 9
             unhash marker.EXE 2>/dev/null",
            dir.path(),
        );
        assert_eq!(status.last, 1, "{err}");
    }

    #[test]
    fn command_nocorrect_lookups_respect_no_hashcmds() {
        let dir = marker_directory();
        for interactive in [false, true] {
            let mut state = new_runtime("zsh", dir.path().into(), &[]);
            if interactive {
                state.options.insert("interactive");
            }
            let (status, out, err) = crate::tests::eval_in(
                "PATHEXT=.EXE; path=($PWD); unsetopt hashcmds hashlistall; setopt correct
                 nocorrect command -v marker.EXE >/dev/null || exit 9; unhash marker.EXE 2>/dev/null; print $?
                 no\\\ncorrect command -v marker.EXE >/dev/null || exit 9; unhash marker.EXE 2>/dev/null; print $?
                 command -v marker.EXE >/dev/null || exit 9; unhash marker.EXE 2>/dev/null; print $?",
                state,
            );
            assert_eq!(status.last, 0, "{err}");
            assert_eq!(out, "1\n1\n1\n", "interactive={interactive}: {err}");
        }
    }

    #[test]
    fn command_nocorrect_preserves_option_visibility_and_changes() {
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) = eval_at(
            "setopt correct; show() { print $options[correct] }
             nocorrect show; nocorrect unsetopt correct; print $options[correct]",
            dir.path(),
        );
        assert_eq!(status.last, 0, "{err}");
        assert_eq!(out, "on\noff\n", "{err}");
    }

    #[test]
    fn command_lookup_honors_end_of_options_and_default_path() {
        let dir = tempfile::tempdir().unwrap();
        let (status, out, err) = eval_at(
            "path=(); hash -- -v=literal zeta_task_local_only=shadow
             command -v -- -v
             command -pv zeta_task_local_only; print $?
             command -v zeta_task_local_only",
            dir.path(),
        );
        assert_eq!(out, "literal\n1\nshadow\n", "{err}");
        assert_eq!(status.last, 0);
    }

    #[test]
    fn whence_function_definitions_take_precedence_over_output_modes() {
        let (status, out, err) = crate::tests::eval(
            "path=(); hash tool=target; f(){ print a }; \
             whence -f f; whence -fv f; whence -cf f; whence -fw f; \
             whence -f print tool; whence f",
        );
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_eq!(
            out,
            concat!(
                "f () {\n\tprint a\n}\n",
                "f () {\n\tprint a\n}\n",
                "f () {\n\tprint a\n}\n",
                "f () {\n\tprint a\n}\n",
                "print\ntarget\nf\n",
            )
        );
    }

    #[test]
    fn attribute_listings_select_specials_and_user_parameters() {
        for (script, expected) in [
            (
                "typeset +r",
                "!\n'#'\n'$'\n'*'\n-\n'?'\n@\nARGC\nHISTCMD\nLINENO\nPPID\nTTYIDLE\nZSH_EVAL_CONTEXT\nZSH_SUBSHELL\nstatus\nzsh_eval_context\n",
            ),
            (
                "typeset +T",
                "CDPATH\nFIGNORE\nFPATH\nMAILPATH\nMANPATH\nMODULE_PATH\nPATH\nPSVAR\nZSH_EVAL_CONTEXT\ncdpath\nfignore\nfpath\nmailpath\nmanpath\nmodule_path\npath\npsvar\nzsh_eval_context\n",
            ),
            ("float; typeset -U; typeset -l; typeset -A", ""),
            (
                "typeset -aU z=(a a); typeset -l y=YES; local -Ul; typeset +U",
                "y=YES\nz=( a )\nz\n",
            ),
            (
                "typeset -A m=(a b); typeset -A; local +A",
                "m=( [a]=b )\nm\n",
            ),
            ("float f=1; float; typeset +E", "f=1.000000000e+00\nf\n"),
            ("typeset -F f=1; float; typeset +F", "f\n"),
            (
                "typeset -H v=1; typeset v; typeset +H; typeset -H",
                "v=1\nv\nv\n",
            ),
        ] {
            let (status, out, err) = crate::tests::eval(script);
            assert_eq!((status.last, err.as_str()), (0, ""), "{script}");
            assert_eq!(out, expected, "{script}");
        }
        for script in ["integer", "typeset -i", "local -i"] {
            let (_, out, err) = crate::tests::eval(script);
            assert!(
                err.is_empty() && out.starts_with("!=0\n'#'=0\n'$'="),
                "{script}"
            );
            assert!(out.contains("\n'?'=0\nARGC=0\nCOLUMNS="));
            assert!(out.contains("\nEGID="));
        }
        let (_, out, _) = crate::tests::eval("typeset -a");
        assert!(out.starts_with("'*'=(  )\n@=(  )\nargv=(  )\ncdpath=(  )\n"));
        let (_, out, _) = crate::tests::eval("readonly");
        assert!(out.starts_with("!=0\n'#'=0\n'$'="));
        for script in ["export", "typeset -x"] {
            let dir = tempfile::tempdir().unwrap();
            let mut state = new_runtime("zsh", dir.path().into(), &[]);
            state.environment.set("INHERITED_VALUE", "ok".as_ref());
            let (_, out, _) =
                crate::tests::eval_in(&format!("export myvar='a b'; {script}"), state);
            assert!(out.lines().any(|line| line == "INHERITED_VALUE=ok"));
            for name in ["HOME", "LOGNAME", "OLDPWD", "PATH", "PWD", "SHLVL"] {
                assert!(
                    out.lines()
                        .any(|line| line.starts_with(&format!("{name}="))),
                    "{script} {name}"
                );
            }
            assert!(out.lines().any(|line| line == "myvar='a b'"));
            assert!(!out.contains("integer SHLVL="));
        }
    }

    #[test]
    fn fresh_parameter_listings_share_specials_and_autoloads() {
        let (status, out, err) = fresh_listing("typeset +");
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert!(out.starts_with("integer 10 readonly !\ninteger 10 readonly '#'\ninteger 10 readonly '$'\narray readonly '*'\nreadonly -\n0\ninteger 10 readonly '?'\narray readonly @\ninteger 10 readonly ARGC\ntied cdpath CDPATH\ninteger 10 COLUMNS\nCPUTYPE\ninteger 10 EGID\n"), "{out}");
        for line in [
            "integer KEYTIMEOUT",
            "integer 10 readonly LINENO",
            "array tied CDPATH cdpath",
            "array readonly tied ZSH_EVAL_CONTEXT zsh_eval_context",
        ] {
            assert!(out.lines().any(|row| row == line), "{line}");
        }

        let (status, out, err) = fresh_listing(
            "typeset -m 'a*'; typeset +m 'c*'; typeset -m 'c*'; typeset -pm 'c*';
             typeset -T; zmodload -e zsh/parameter; print $?",
        );
        assert_eq!((status.last, err.as_str()), (0, ""));
        for line in [
            "aliases",
            "undefined commands",
            "commands",
            "array tied CDPATH cdpath",
            "cdpath=(  )",
            "typeset -aT CDPATH cdpath=(  )",
            "ZSH_EVAL_CONTEXT=cmdarg",
            "zsh_eval_context=( cmdarg )",
        ] {
            assert!(out.lines().any(|row| row == line), "{line}: {out}");
        }
        assert!(out.ends_with("1\n"));
        let (status, out, err) = fresh_listing("typeset -i -m 'a*'");
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (
                1,
                "",
                "zsh:typeset:1: aliases: can't change type of autoloaded parameter\n"
            )
        );
    }

    #[test]
    fn loaded_module_and_unset_special_parameter_listings() {
        let (status, out, err) = fresh_listing(
            "zmodload zsh/parameter; typeset +m 'al*'; typeset -p aliases; \
             print -- $parameters[aliases] ${(t)aliases}",
        );
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (
                0,
                "association aliases\ntypeset -A aliases\n\
                 association-hide-hideval-special association-hide-hideval-special\n",
                ""
            )
        );

        let (status, out, err) = fresh_listing(
            "zmodload zsh/parameter; typeset -A foo=(a b) bar=(c d); typeset -H bar; \
             typeset -A | while read -r line; do [[ $line = (foo|bar|options|dirstack)* ]] && print -r -- $line; done; \
             typeset -m 'ba?'; typeset -pA | while read -r _ _ name _; do print -rn -- \"$name \"; done",
        );
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (
                0,
                "bar\nfoo=( [a]=b )\noptions\nbar=( [c]=d )\n\
                 aliases bar commands dis_aliases dis_functions dis_galiases dis_saliases \
                 foo=( functions galiases nameddirs options saliases ",
                ""
            )
        );

        let (status, out, err) = fresh_listing(
            "zmodload zsh/langinfo; typeset +A | while read -r n; do print -rn -- $n; done",
        );
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, "langinfo", "")
        );

        let (status, out, err) =
            fresh_listing("typeset aliases; print $?; zmodload -e zsh/parameter; print $?");
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, "aliases\n0\n1\n", "")
        );

        let (status, out, err) =
            fresh_listing("typeset -p ERRNO; print $? ${+ERRNO}; ERRNO=3; typeset -p ERRNO");
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, "0 0\ntypeset -i10 ERRNO=3\n", "")
        );
    }

    #[test]
    fn declarations_and_set_list_computed_parameters() {
        let (status, out, err) = fresh_listing("typeset -p; f() { typeset -p EUID; }; f");
        assert_eq!((status.last, err.as_str()), (0, ""));
        for line in [
            "typeset -T CDPATH cdpath=(  )",
            "typeset -aT CDPATH cdpath=(  )",
            "typeset -i LISTMAX=100",
            "typeset -i MAILCHECK=60",
        ] {
            assert!(out.lines().any(|row| row == line), "{line}");
        }
        assert!(out.lines().any(|row| row.starts_with("export -i10 SHLVL=")));
        assert!(
            out.lines()
                .any(|row| row.starts_with("export -T PATH path="))
        );
        assert!(
            out.lines()
                .any(|row| row.starts_with("typeset -aT PATH path="))
        );
        assert!(out.ends_with(&format!(
            "typeset -g -i10 EUID={}\n",
            platform::identity("EUID")
        )));
        assert!(!out.contains(" aliases"));
        assert!(!out.contains(" LINENO="));

        let (_, out, err) = fresh_listing("set; print end-of-list; print -l -- ${(k)parameters}");
        assert!(err.is_empty(), "{err}");
        let (set, keys) = out.split_once("end-of-list\n").unwrap();
        for line in [
            "CDPATH=''",
            "cdpath=(  )",
            "ZSH_EVAL_CONTEXT=cmdarg",
            "0=zsh",
            "aliases=''",
            "terminfo=''",
            "termcap=''",
            "keymaps=''",
            "zsh_scheduled_events=''",
            "watch=''",
        ] {
            assert!(set.lines().any(|row| row == line), "{line}");
        }
        let names: Vec<_> = set
            .lines()
            .map(|row| row.split_once('=').unwrap().0.trim_matches('\''))
            .collect();
        assert!(names.windows(2).all(|pair| pair[0] < pair[1]));
        let mut keys: Vec<_> = keys.lines().collect();
        keys.sort_unstable();
        assert_eq!(names, keys);
    }

    #[test]
    fn global_euid_keeps_its_declaration_when_type_changes_are_refused() {
        let id = platform::identity("EUID");
        for flag in ["-ga", "-a"] {
            let script = format!("f() {{ typeset -p EUID; typeset {flag} EUID; }}; f");
            let (status, out, err) = fresh_listing(&script);
            assert_eq!(status.last, 1);
            assert_eq!(out, format!("typeset -g -i10 EUID={id}\n"));
            assert_eq!(
                err,
                "f:typeset: EUID: can't change type of a special parameter\n"
            );
        }
    }

    #[test]
    fn printed_declarations_include_localized_readonly_specials() {
        let (status, out, err) =
            fresh_listing("typeset -p status; f() { local status; typeset -p status; }; f");
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, "typeset -i10 -r status=0\n", "")
        );
    }

    #[test]
    fn single_listings_follow_levels_and_end_the_list_on_autoloads() {
        for (script, want) in [
            (
                "f() { typeset -p PATH HISTSIZE; }; f",
                "export -T PATH path=( bin )\ntypeset -g -i10 HISTSIZE=30\n",
            ),
            (
                "g() { typeset -p x; }; f() { local x=1; g; typeset -p x; }; f",
                "typeset -g x=1\ntypeset x=1\n",
            ),
            (
                "typeset HISTSIZE; f() { local HISTSIZE; print $HISTSIZE; }; f",
                "HISTSIZE=30\n30\n",
            ),
            ("print ${+ERRNO} ${(t)ERRNO}; typeset +m 'ERR*'", "0\n"),
        ] {
            let (status, out, err) = fresh_listing(script);
            assert_eq!(
                (status.last, out.as_str(), err.as_str()),
                (0, want, ""),
                "{script}"
            );
        }
        let (status, out, _) = fresh_listing("typeset -i -m 'a*'; print still here");
        assert_eq!((status.last, out.as_str()), (1, ""));
    }

    fn fresh_listing(script: &str) -> (Status, String, String) {
        let dir = tempfile::tempdir().unwrap();
        let mut environment = platform::Environment::default();
        environment.set("PATH", "bin".as_ref());
        let mut state = runtime_from_environment("zsh", dir.path().into(), &[], environment);
        state.eval_context = vec!["cmdarg".into()];
        crate::tests::eval_in(script, state)
    }

    #[test]
    fn exec_with_only_redirections_clears_the_previous_argument() {
        let (status, out, err) = fresh_listing("print a b; exec 3>&1; print \"$_\"");
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, "a b\n\n", "")
        );
    }

    #[test]
    fn failed_arithmetic_comparison_keeps_the_computed_status() {
        for (test, expected) in [("1 -eq 1+", 1), ("0 -eq 1+", 0), ("! 1 -eq 1+", 0)] {
            let (status, out, err) = fresh_listing(&format!("[[ {test} ]]; print $?"));
            assert_eq!((status.last, out.as_str()), (expected, ""), "{test}");
            assert!(
                err.contains("bad math expression: operand expected at end of string"),
                "{err}"
            );
        }
    }

    #[test]
    fn whole_array_assignment_clears_a_scalars_export_attribute() {
        let (status, out, err) = fresh_listing("export x=1; x=(1 2); typeset -p x");
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, "typeset -a x=( 1 2 )\n", "")
        );
        let (_, out, _) = fresh_listing("setopt allexport; x=1; x=(1 2); typeset -p x");
        assert_eq!(out, "typeset -ax x=( 1 2 )\n");
    }

    #[test]
    fn typeset_can_reveal_and_hide_the_value_of_a_module_table() {
        let (status, out, err) = fresh_listing(
            "zmodload zsh/parameter; typeset +H aliases; print ${(t)aliases} $parameters[aliases]
             typeset -H aliases; print ${(t)aliases}; typeset +H aliases
             zmodload -u zsh/parameter; zmodload zsh/parameter; print ${(t)aliases}",
        );
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_eq!(
            out,
            "association-hide-special association-hide-special\nassociation-hide-hideval-special\nassociation-hide-hideval-special\n"
        );
    }

    #[test]
    fn either_sign_of_typeset_p_prints_filtered_declarations() {
        let (status, out, err) = fresh_listing("typeset -A q=(a b); typeset +pA; typeset -pA");
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_eq!(out, "typeset -A q=( [a]=b )\ntypeset -A q=( [a]=b )\n");
        let (_, out, _) = fresh_listing(
            "typeset +p | while read -r line; do [[ $line = *' PWD='?* ]] && print found; done",
        );
        assert_eq!(out, "found\n");
        let (_, out, _) = fresh_listing(
            "zmodload zsh/parameter; typeset +H aliases
             typeset -A | while read -r line; do [[ $line = aliases=?* ]] && print shown; done",
        );
        assert_eq!(out, "shown\n");
    }

    #[test]
    fn declaration_print_groups_flags_and_omits_hidden_values() {
        let (status, out, err) = crate::tests::eval(
            "typeset -A -Z4 P=(1 2); typeset -Z4 -i v=1; typeset -R5 -u var1=foo
             typeset -aU A; typeset -H h=1; typeset -Ha q=(a b); typeset -p P v var1 A h q
             typeset -rxi8 e=9; typeset -Z5 -L j=003; typeset -A m=(); typeset -p e j m; typeset A m
             typeset -TH B b=(1); typeset -p B b",
        );
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_eq!(
            out,
            "typeset -AZ4 P=( [1]=2 )\ntypeset -iZ4 v=1\ntypeset -R5 -u var1=foo\ntypeset -aU A=(  )\ntypeset h\ntypeset -a q\nexport -i8 -r e=9\ntypeset -L5 -Z5 j=003\ntypeset -A m=( )\nA=(  )\nm=( )\ntypeset -T B b\ntypeset -aT B b\n"
        );
    }

    #[test]
    fn type_words_come_in_the_order_of_zsh() {
        let (_, out, _) = crate::tests::eval(
            "typeset -H v=1; typeset -uH w=1; typeset -Haht a=(1); typeset -xUhT B b
             print ${(t)v} ${(t)w} ${(t)a} ${(t)B} ${(t)b}",
        );
        assert_eq!(
            out,
            "scalar-hideval scalar-upper-hideval array-tag-hide-hideval scalar-tied-export-unique-hide array-tied-unique-hide\n"
        );
    }

    #[test]
    fn declaration_errors_name_the_builtin_and_stop_bad_assignments() {
        for cmd in ["float", "readonly -h"] {
            let (status, _, err) = crate::tests::eval(&format!("{cmd} -p w"));
            assert_eq!(status.last, 1);
            assert_eq!(
                err,
                format!(
                    "zsh:{}:1: no such variable: w\n",
                    cmd.split_whitespace().next().unwrap()
                )
            );
        }
        for (script, message) in [
            (
                "typeset w=( [k]=v ); print no",
                "bad subscript for direct array assignment: k",
            ),
            (
                "f() { local w=( [k]=v ); print no }; f",
                "bad subscript for direct array assignment: k",
            ),
            ("typeset w=( [1+]=v ); print no", "bad math expression:"),
        ] {
            let (status, out, err) = crate::tests::eval(script);
            assert_eq!((status.last, out.as_str()), (1, ""), "{script}");
            assert!(err.contains(message), "{err}");
        }
        for script in ["typeset -i8 w='a b'; print no", "typeset -i w=1+; print no"] {
            let (status, out, err) = crate::tests::eval(script);
            assert_eq!((status.last, out.as_str()), (0, ""), "{script}");
            assert!(err.contains("bad math expression:"), "{err}");
        }
    }

    #[test]
    fn local_lists_attributes_and_quotes_values() {
        let (status, out, err) = crate::tests::eval(
            r"integer zi=3; float zg=1.5; za=(1 2); typeset -A zh=(a 1)
              readonly zr=1; export ze=2; zq=$'a\tb'; local
              f() { integer zb=2; local -a zc=(1 2); local -r zd=5; local -x zE=1; local }; f",
        );
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert!(
            out.lines()
                .any(|line| line.starts_with("integer 10 COLUMNS="))
        );
        let lines: Vec<_> = out
            .lines()
            .filter(|line| {
                let binding = line.split_once('=').map_or(*line, |(left, _)| left);
                [
                    "za", "ze", "zg", "zh", "zi", "zq", "zr", "zE", "zb", "zc", "zd",
                ]
                .contains(&binding.split_whitespace().last().unwrap_or(""))
            })
            .collect();
        let globals = [
            "array za=( 1 2 )",
            "ze=2",
            "float zg=1.500000000e+00",
            "association zh=( [a]=1 )",
            "integer zi=3",
            "zq=$'a\\tb'",
            "readonly zr=1",
        ];
        assert_eq!(
            lines,
            [
                globals.as_slice(),
                &[
                    "local exported zE=1",
                    globals[0],
                    "integer local zb=2",
                    "array local zc=( 1 2 )",
                    "local readonly zd=5",
                ],
                &globals[1..],
            ]
            .concat()
        );
    }

    #[test]
    fn declaration_listings_space_empty_tied_arrays() {
        let (status, out, err) = crate::tests::eval(
            "typeset -T TT tt=(); plain=(); typeset tt plain; typeset -m tt; typeset -p tt; local",
        );
        assert_eq!((status.last, err.as_str()), (0, ""));
        assert_eq!(
            out.lines()
                .filter(|line| line.contains("tt=") || line.contains("plain="))
                .collect::<Vec<_>>(),
            [
                "tt=(  )",
                "plain=(  )",
                "tt=(  )",
                "typeset -aT TT tt=(  )",
                "array plain=(  )",
                "array tied TT tt=(  )",
            ]
        );
    }

    #[test]
    fn print_skips_the_second_dash_in_options_only() {
        for (script, expected) in [
            ("print --l one two", (0, "one\ntwo\n", "")),
            ("print --long=5", (1, "", "zsh:print:1: bad option: -g\n")),
            (
                "print -r --x",
                (1, "", "zsh:print:1: argument expected: -x\n"),
            ),
            ("print -- --l", (0, "--l\n", "")),
            ("print - --y", (0, "--y\n", "")),
            ("print -R --l", (0, "--l\n", "")),
            ("print -f --x", (0, "--x", "")),
            ("print --f%s -- --x", (0, "--x", "")),
            ("print -R -f%s --l", (0, "-f%s --l\n", "")),
            ("print --1 x", (1, "", "zsh:print:1: bad option: -1\n")),
            ("print -1 x", (0, "-1 x\n", "")),
            ("print one --l", (0, "one --l\n", "")),
            ("echo --x", (0, "--x\n", "")),
        ] {
            let (status, out, err) = crate::tests::eval(script);
            assert_eq!(
                (status.last, out.as_str(), err.as_str()),
                expected,
                "{script}"
            );
        }
    }

    #[test]
    fn test_integer_operands_are_decimal_only() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(
            "test 10 = 010; print $?; setopt octalzeroes; [ 010 -eq 10 ]; print $?; test abc -eq 0; print $?; [ 1 -eq 1+2 ]; print $?",
            dir.path(),
        );
        assert_eq!(out, "1\n0\n2\n2\n", "{err}");
        assert!(
            err.contains("integer expression expected: abc")
                && err.contains("integer expression expected: 1+2"),
            "{err}"
        );
    }

    #[test]
    fn test_parameter_elements() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(
            "a=(x ''); typeset -A m; m[k]=''; s=ab; for n in a 'a[0]' 'a[1]' 'a[2]' 'a[3]' 'a[-1]' 'a[1+1]' 'a[*]' 'a[@]' 'm[k]' 'm[z]' 's[1]'; do test -v $n; print $?; done",
            dir.path(),
        );
        assert_eq!(out, "0\n1\n0\n0\n1\n0\n0\n0\n1\n0\n1\n1\n", "{err}");
        assert!(err.is_empty(), "{err}");
    }

    #[test]
    fn empty_file_operands_do_not_name_the_working_directory() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::File::create(dir.path().join("old"))
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000))
            .unwrap();
        for expr in [
            "-a ''",
            "-d ''",
            "-e ''",
            "-r ''",
            "-x ''",
            "'' -ef .",
            ". -ef ''",
            "'' -nt old",
            "old -ot ''",
        ] {
            let (_, out, err) = eval_at(&format!("[[ {expr} ]]; print $?"), dir.path());
            assert_eq!(out, "1\n", "{expr}: {err}");
            assert!(err.is_empty(), "{expr}: {err}");
        }
    }

    #[test]
    fn terminal_condition_evaluates_descriptor_arithmetic() {
        let dir = tempfile::tempdir().unwrap();
        let (_, out, err) = eval_at(
            "n=1; [[ -t 'n+=2' ]]; print $? $n; test -t 'n*=2'; print $? $n",
            dir.path(),
        );
        assert_eq!(out, "1 3\n1 6\n", "{err}");
        assert!(err.is_empty(), "{err}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn terminal_condition_uses_the_shell_descriptor_table() {
        use std::{fs::File, os::fd::FromRawFd, ptr};
        let dir = tempfile::tempdir().unwrap();
        let mut session =
            Interactive::with_io(dir.path().into(), Descriptors::new(), false).unwrap();
        let (mut master, mut slave) = (-1, -1);
        // SAFETY: openpty initializes both descriptors on success. Each is owned once.
        #[allow(unsafe_code)]
        let (_master, slave) = unsafe {
            assert_eq!(
                libc::openpty(
                    &mut master,
                    &mut slave,
                    ptr::null_mut(),
                    ptr::null(),
                    ptr::null()
                ),
                0
            );
            (File::from_raw_fd(master), File::from_raw_fd(slave))
        };
        let mut fds = Descriptors::new();
        fds.insert(7, Some(std::sync::Arc::new(slave)));
        let args = [b"-t".to_vec(), b"3+4".to_vec()];
        assert!(session.shell.test_atom(&args, None, &fds).unwrap());
        fds.remove(&7);
        assert!(!session.shell.test_atom(&args, None, &fds).unwrap());
    }

    #[test]
    fn c02_file_conditions() {
        use std::fs;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        fs::write(path.join("empty"), []).unwrap();
        fs::write(path.join("cmd.exe"), b"MZ").unwrap();
        fs::create_dir(path.join("special")).unwrap();
        let check = |expr: &str| {
            let (_, out, err) = eval_at(&format!("[[ {expr} ]]; print $?"), path);
            assert_eq!(out, "0\n", "{expr}: {err}");
            assert!(err.is_empty(), "{expr}: {err}");
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt, symlink};
            use std::os::unix::net::UnixListener;
            for (name, mode) in [("special", 0o7710), ("cmd.exe", 0o700), ("empty", 0o600)] {
                fs::set_permissions(path.join(name), fs::Permissions::from_mode(mode)).unwrap();
            }
            check("-g special && -k special && -u special");
            check("-c /dev/null && ! -f /dev/null");
            if let Some(device) = fs::read_dir("/dev").unwrap().flatten().find(|entry| {
                use std::os::unix::fs::FileTypeExt;
                entry.file_type().is_ok_and(|kind| kind.is_block_device())
            }) {
                symlink(device.path(), path.join("block")).unwrap();
                check("-b block && ! -c block && ! -f block");
            }
            if platform::identity("EUID") != 0 {
                fs::write(path.join("denied"), []).unwrap();
                fs::set_permissions(path.join("denied"), fs::Permissions::from_mode(0o0)).unwrap();
                check("! -r denied && ! -w denied");
            }
            symlink("empty", path.join("sym")).unwrap();
            check("-h sym && -L sym && sym -ef empty && ! (sym -ef cmd.exe)");
            let _socket = UnixListener::bind(path.join("socket")).unwrap();
            check("-S socket && ! -p socket");
            let fifo =
                std::ffi::CString::new(path.join("pipe").as_os_str().as_encoded_bytes()).unwrap();
            // SAFETY: fifo is a live, NUL-terminated pathname inside the temporary directory.
            #[allow(unsafe_code)]
            let result = unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) };
            assert_eq!(result, 0);
            check("-p pipe && ! -S pipe");
        }
        #[cfg(windows)]
        {
            check("! -g special && ! -k special && ! -u special");
            if std::os::windows::fs::symlink_file("empty", path.join("sym")).is_ok() {
                check("-h sym && -L sym && sym -ef empty && ! (sym -ef cmd.exe)");
            }
        }
        check("-a empty && ! -a missing && -e empty && ! -e missing");
        check("-d special && ! -d empty && -f empty && ! -f special && ! -f missing");
        check("! -b empty && ! -c empty && ! -p empty && ! -S empty");
        check("! -h empty && ! -L empty && ! -g empty && ! -k empty && ! -u empty");
        check("-r empty && -w empty && ! -r missing && ! -w missing");
        check("-s cmd.exe && ! -s empty && -x cmd.exe && ! -x empty");
        check("-O empty && -G empty && ! -O missing && ! -G missing");
        check("! -t 1 && ! -t 9");
    }

    #[test]
    fn test_file_predicates() {
        use std::fs::{File, FileTimes};
        use std::time::{Duration, UNIX_EPOCH};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let early = UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        let late = early + Duration::from_secs(60);
        for (name, modified, accessed) in [("old", early, late), ("new", late, early)] {
            File::create(path.join(name))
                .unwrap()
                .set_times(
                    FileTimes::new()
                        .set_modified(modified)
                        .set_accessed(accessed),
                )
                .unwrap();
        }
        std::fs::hard_link(path.join("new"), path.join("link")).unwrap();
        for (expr, expected) in [
            ("-t 1", 1),
            ("-t 9", 1),
            ("-t abc", 1),
            ("-N missing", 1),
            (". -ef .", 0),
            #[cfg(windows)]
            ("-S new", 1),
            ("-N new", 0),
            ("-N old", 1),
            ("new -ef link", 0),
            ("new -ef old", 1),
            ("new -nt old", 0),
            ("old -ot new", 0),
            ("new -ot old", 1),
            ("old -nt new", 1),
            ("new -nt link", 1),
            ("link -ot new", 1),
            ("new -nt missing", 1),
            ("missing -ot new", 1),
            ("missing -ef missing", 1),
            ("-O new", 0),
            ("-G new", 0),
        ] {
            let (_, out, err) = eval_at(
                &format!("[ {expr} ]; print $?; [[ {expr} ]]; print $?"),
                path,
            );
            assert_eq!(out, format!("{expected}\n{expected}\n"), "{expr}: {err}");
            assert!(err.is_empty(), "{expr}: {err}");
        }
    }
}

#[cfg(test)]
#[path = "tests/a02alias.rs"]
mod a02alias;

#[cfg(test)]
#[path = "tests/dev_fd.rs"]
mod dev_fd;

#[cfg(test)]
#[path = "tests/function_listings.rs"]
mod function_listings;

#[cfg(test)]
#[path = "tests/dot_status.rs"]
mod dot_status;

#[cfg(test)]
#[path = "tests/e01_directories.rs"]
mod e01_directories;
