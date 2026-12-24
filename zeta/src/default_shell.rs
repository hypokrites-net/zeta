//! Z1-DEFAULT on Linux: `zeta --install-default` registers zeta as the user's
//! login shell and `zeta --revert-default` puts the previous shell back.
//!
//! Every file is read under [`Setup::root`] (`/` for real use, a temporary
//! directory in tests) and `chsh` goes through a [`Runner`], so the steps can be
//! checked without touching the host. Nothing here escalates: when
//! `/etc/shells` is not writable the exact `sudo` line is printed instead.
// Elsewhere only the tests and the "Linux only" answer use this module.
#![cfg_attr(not(target_os = "linux"), allow(dead_code, unused_imports))]

use std::{
    ffi::OsStr,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

/// Changes the login shell of a user. Real use runs `chsh -s SHELL USER`.
pub trait Runner {
    fn chsh(&mut self, user: &str, shell: &Path) -> io::Result<()>;
}

pub struct Setup {
    /// Prefix for `etc/shells` and `etc/passwd`.
    pub root: PathBuf,
    /// Where the previous shell is saved.
    pub state: PathBuf,
    pub user: String,
    /// The user ID of `user`.
    pub uid: u32,
    /// The absolute path of the zeta binary to register, without links.
    pub shell: PathBuf,
    /// The owner and mode of a file or folder. Tests give made-up ones.
    pub owner: fn(&Path) -> io::Result<(u32, u32)>,
    /// Used only when the user has no line in `etc/passwd` (e.g. LDAP).
    pub fallback_shell: Option<String>,
    pub dry_run: bool,
}

type Outcome = Result<i32, (u8, String)>;

const SHELLS: &str = "/etc/shells";

fn fail<T>(message: impl Into<String>) -> Result<T, (u8, String)> {
    Err((1, message.into()))
}

/// Quotes a word for a POSIX shell command line.
fn quote(word: &str) -> String {
    if !word.is_empty()
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-+,:@%=".contains(&b))
    {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

struct State {
    user: String,
    previous: String,
}

impl State {
    fn parse(text: &str) -> Option<Self> {
        let mut user = None;
        let mut previous = None;
        for line in text.lines() {
            match line.split_once('=') {
                Some(("user", v)) => user = Some(v.to_owned()),
                Some(("previous", v)) => previous = Some(v.to_owned()),
                _ => {}
            }
        }
        Some(Self {
            user: user.filter(|u| !u.is_empty())?,
            previous: previous.filter(|p| p.starts_with('/'))?,
        })
    }
    fn render(&self) -> String {
        format!(
            "# zeta --install-default: the login shell before zeta\nuser={}\nprevious={}\n",
            self.user, self.previous
        )
    }
}

impl Setup {
    fn shells_file(&self) -> PathBuf {
        self.root.join("etc").join("shells")
    }

    fn shell_text(&self) -> Result<&str, (u8, String)> {
        let Some(text) = self.shell.to_str() else {
            return fail("zeta: the zeta path is not valid UTF-8");
        };
        // A newline would split the /etc/shells entry and a colon the passwd field.
        if !text.starts_with('/') || text.contains(['\n', ':']) {
            return fail(format!(
                "zeta: {text}: the login shell must be an absolute path without ':' or newlines"
            ));
        }
        Ok(text)
    }

    /// Whoever can replace the binary can act as the user at the next login.
    /// So it and every folder above it belong to root or to that user, and
    /// nobody else can write there.
    fn check_binary(&self) -> Result<(), (u8, String)> {
        // Root's own files are often writable by a group too.
        let others = if self.uid == 0 { 0o022 } else { 0o002 };
        for path in self.shell.ancestors() {
            let (owner, mode) =
                (self.owner)(path).map_err(|e| (1, format!("zeta: {}: {e}", path.display())))?;
            let reason = if owner != 0 && owner != self.uid {
                "belongs to another user"
            } else if mode & others != 0 {
                "can be written by others"
            } else {
                continue;
            };
            return fail(format!(
                "zeta: {} cannot be the login shell of {}: {} {reason}; nothing changed",
                self.shell.display(),
                self.user,
                path.display()
            ));
        }
        Ok(())
    }

    /// The user's current login shell, from the passwd file.
    fn current_shell(&self) -> Result<String, (u8, String)> {
        let passwd = fs::read_to_string(self.root.join("etc").join("passwd")).unwrap_or_default();
        let from_passwd = passwd.lines().find_map(|line| {
            let fields: Vec<_> = line.split(':').collect();
            (fields.len() == 7 && fields[0] == self.user).then(|| fields[6].to_owned())
        });
        match from_passwd.or_else(|| self.fallback_shell.clone()) {
            Some(shell) if !shell.is_empty() => Ok(shell),
            _ => fail(format!(
                "zeta: no login shell found for {} in /etc/passwd",
                self.user
            )),
        }
    }

    fn report(&self, out: &mut impl Write, action: &str) -> Result<(), (u8, String)> {
        let prefix = if self.dry_run { "dry run: would " } else { "" };
        writeln!(out, "{prefix}{action}").map_err(|e| (1, e.to_string()))
    }

    fn note(out: &mut impl Write, text: &str) -> Result<(), (u8, String)> {
        writeln!(out, "{text}").map_err(|e| (1, e.to_string()))
    }

    pub fn install(&self, runner: &mut impl Runner, out: &mut impl Write) -> Outcome {
        let zeta = self.shell_text()?;
        self.check_binary()?;
        let shells_path = self.shells_file();
        let shells = match fs::read_to_string(&shells_path) {
            Ok(text) => text,
            Err(e) => return fail(format!("zeta: {SHELLS}: {e}")),
        };
        let listed = shells
            .lines()
            .any(|line| line.split('#').next().unwrap_or("").trim() == zeta);
        if listed {
            Self::note(out, &format!("{SHELLS}: {zeta} already listed"))?;
        } else {
            // Opening for append changes nothing; it only asks whether a write would be allowed.
            let writable = fs::OpenOptions::new().append(true).open(&shells_path);
            match writable {
                Ok(mut file) => {
                    self.report(out, &format!("add {zeta} to {SHELLS}"))?;
                    if !self.dry_run {
                        let line = if shells.is_empty() || shells.ends_with('\n') {
                            format!("{zeta}\n")
                        } else {
                            format!("\n{zeta}\n")
                        };
                        file.write_all(line.as_bytes())
                            .and_then(|()| file.flush())
                            .map_err(|e| (1, format!("zeta: {SHELLS}: {e}")))?;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                    let sudo = format!("echo {} | sudo tee -a {SHELLS} > /dev/null", quote(zeta));
                    if self.dry_run {
                        self.report(out, &format!("need root to add {zeta} to {SHELLS}: {sudo}"))?;
                    } else {
                        return fail(format!(
                            "zeta: {SHELLS} needs {zeta} and only root may add it. Run this, then run zeta --install-default again:\n  {sudo}"
                        ));
                    }
                }
                Err(e) => return fail(format!("zeta: {SHELLS}: {e}")),
            }
        }

        let current = self.current_shell()?;
        if current == zeta {
            Self::note(
                out,
                &format!("{zeta} is already the login shell of {}", self.user),
            )?;
            return Ok(0);
        }
        let state = State {
            user: self.user.clone(),
            previous: current.clone(),
        };
        self.report(
            out,
            &format!(
                "save the previous shell {current} in {}",
                self.state.display()
            ),
        )?;
        self.report(
            out,
            &format!("run chsh -s {} {}", quote(zeta), quote(&self.user)),
        )?;
        if self.dry_run {
            return Ok(0);
        }
        let earlier = fs::read(&self.state).ok();
        write_atomically(&self.state, state.render().as_bytes())
            .map_err(|e| (1, format!("zeta: {}: {e}", self.state.display())))?;
        if let Err(e) = runner.chsh(&self.user, &self.shell) {
            // Leave the state as it was: there is nothing new to revert to.
            let _ = match earlier {
                Some(bytes) => write_atomically(&self.state, &bytes),
                None => fs::remove_file(&self.state),
            };
            return fail(format!("zeta: chsh: {e}"));
        }
        Self::note(
            out,
            &format!(
                "{zeta} is now the login shell of {}; zeta --revert-default puts {current} back",
                self.user
            ),
        )?;
        Ok(0)
    }

    pub fn revert(&self, runner: &mut impl Runner, out: &mut impl Write) -> Outcome {
        let text = match fs::read_to_string(&self.state) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return fail(format!(
                    "zeta: --revert-default: no saved shell in {}; nothing to revert",
                    self.state.display()
                ));
            }
            Err(e) => return fail(format!("zeta: {}: {e}", self.state.display())),
        };
        let Some(state) = State::parse(&text) else {
            return fail(format!(
                "zeta: {}: not a saved shell state; nothing changed",
                self.state.display()
            ));
        };
        if state.user != self.user {
            return fail(format!(
                "zeta: {} holds the shell of {}, not {}; nothing changed",
                self.state.display(),
                state.user,
                self.user
            ));
        }
        self.report(
            out,
            &format!(
                "run chsh -s {} {}",
                quote(&state.previous),
                quote(&self.user)
            ),
        )?;
        self.report(out, &format!("remove {}", self.state.display()))?;
        if self.dry_run {
            return Ok(0);
        }
        runner
            .chsh(&self.user, Path::new(&state.previous))
            .map_err(|e| (1, format!("zeta: chsh: {e}")))?;
        fs::remove_file(&self.state)
            .map_err(|e| (1, format!("zeta: {}: {e}", self.state.display())))?;
        Self::note(
            out,
            &format!(
                "{} is the login shell of {} again; the {SHELLS} entry stays for other users",
                state.previous, self.user
            ),
        )?;
        Ok(0)
    }
}

fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("tmp");
    fs::write(&temp, bytes)?;
    fs::rename(&temp, path)
}

/// `$XDG_STATE_HOME/zeta/default-shell`, else `~/.local/state/zeta/default-shell`.
pub fn state_path(xdg_state_home: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    let base = xdg_state_home
        .filter(|p| p.is_absolute())
        .or_else(|| home.map(|h| h.join(".local").join("state")))?;
    Some(base.join("zeta").join("default-shell"))
}

#[cfg(target_os = "linux")]
struct Chsh;

#[cfg(target_os = "linux")]
impl Runner for Chsh {
    fn chsh(&mut self, user: &str, shell: &Path) -> io::Result<()> {
        let status = std::process::Command::new("chsh")
            .arg("-s")
            .arg(shell)
            .arg(user)
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!("exited with {status}")))
        }
    }
}

/// The account to change: the one that runs zeta, whatever USER says. sudo
/// makes that root, which is hardly what was meant, so it is refused.
fn account(
    uid: u32,
    euid: u32,
    name: Option<String>,
    sudo_user: Option<&OsStr>,
) -> Result<String, (u8, String)> {
    if euid == 0 && sudo_user.is_some_and(|user| !user.is_empty()) {
        return fail(
            "zeta: under sudo this would change the login shell of root; \
             run it again without sudo, nothing changed",
        );
    }
    name.filter(|name| !name.is_empty())
        .ok_or_else(|| (1, format!("zeta: no account has the user ID {uid}")))
}

/// Runs `--install-default` or `--revert-default` for the invoking user.
#[cfg(target_os = "linux")]
pub fn cli(install: bool, dry_run: bool, out: &mut impl Write) -> Outcome {
    use std::{env, os::unix::fs::MetadataExt};
    let (uid, euid, name) = zeta_exec::account();
    let user = account(uid, euid, name, env::var_os("SUDO_USER").as_deref())?;
    let state = state_path(
        env::var_os("XDG_STATE_HOME").map(PathBuf::from),
        env::var_os("HOME").map(PathBuf::from),
    )
    .ok_or_else(|| (1, "zeta: HOME is not set".to_owned()))?;
    let shell = env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|e| (1, format!("zeta: cannot find the zeta binary: {e}")))?;
    let setup = Setup {
        root: PathBuf::from("/"),
        state,
        user,
        uid,
        shell,
        owner: |path| fs::symlink_metadata(path).map(|data| (data.uid(), data.mode())),
        fallback_shell: env::var("SHELL").ok(),
        dry_run,
    };
    if install {
        setup.install(&mut Chsh, out)
    } else {
        setup.revert(&mut Chsh, out)
    }
}

#[cfg(not(target_os = "linux"))]
pub fn cli(install: bool, _dry_run: bool, _out: &mut impl Write) -> Outcome {
    let flag = if install {
        "--install-default"
    } else {
        "--revert-default"
    };
    fail(format!(
        "zeta: {flag}: only Linux and Windows are supported so far"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[derive(Default)]
    struct FakeRunner {
        calls: Vec<(String, PathBuf)>,
        fail: bool,
    }

    impl Runner for FakeRunner {
        fn chsh(&mut self, user: &str, shell: &Path) -> io::Result<()> {
            self.calls.push((user.to_owned(), shell.to_owned()));
            if self.fail {
                Err(io::Error::other("refused"))
            } else {
                Ok(())
            }
        }
    }

    const ZETA: &str = "/opt/zeta/bin/zeta";

    struct Host {
        dir: TempDir,
    }

    impl Host {
        fn new(shells: &str) -> Self {
            let dir = tempfile::tempdir().unwrap();
            fs::create_dir_all(dir.path().join("etc")).unwrap();
            fs::write(dir.path().join("etc/shells"), shells).unwrap();
            fs::write(
                dir.path().join("etc/passwd"),
                "root:x:0:0:root:/root:/bin/bash\nana:x:1000:1000::/home/ana:/usr/bin/fish\n",
            )
            .unwrap();
            Self { dir }
        }
        fn setup(&self, dry_run: bool) -> Setup {
            Setup {
                root: self.dir.path().to_owned(),
                state: self
                    .dir
                    .path()
                    .join("home/ana/.local/state/zeta/default-shell"),
                user: "ana".into(),
                uid: 1000,
                shell: ZETA.into(),
                owner: |_| Ok((0, 0o755)),
                fallback_shell: None,
                dry_run,
            }
        }
        fn shells(&self) -> String {
            fs::read_to_string(self.dir.path().join("etc/shells")).unwrap()
        }
        /// Plays chsh's part: the passwd file now names this shell for ana.
        fn set_shell(&self, shell: &str) {
            let path = self.dir.path().join("etc/passwd");
            let text = fs::read_to_string(&path).unwrap();
            let line = text.lines().find(|l| l.starts_with("ana:")).unwrap();
            let (head, _) = line.rsplit_once(':').unwrap();
            fs::write(&path, text.replace(line, &format!("{head}:{shell}"))).unwrap();
        }
    }

    fn run(
        setup: &Setup,
        install: bool,
        runner: &mut FakeRunner,
    ) -> (Result<i32, (u8, String)>, String) {
        let mut out = vec![];
        let result = if install {
            setup.install(runner, &mut out)
        } else {
            setup.revert(runner, &mut out)
        };
        (result, String::from_utf8(out).unwrap())
    }

    #[test]
    fn install_lists_zeta_saves_the_previous_shell_and_runs_chsh() {
        let host = Host::new("# /etc/shells\n/bin/sh\n/usr/bin/fish");
        let mut runner = FakeRunner::default();
        let (result, out) = run(&host.setup(false), true, &mut runner);
        assert_eq!(result, Ok(0), "{out}");
        assert_eq!(
            host.shells(),
            format!("# /etc/shells\n/bin/sh\n/usr/bin/fish\n{ZETA}\n")
        );
        assert_eq!(runner.calls, [("ana".to_owned(), PathBuf::from(ZETA))]);
        let state = fs::read_to_string(host.setup(false).state).unwrap();
        assert!(
            state.contains("\nuser=ana\nprevious=/usr/bin/fish\n"),
            "{state}"
        );
        assert!(out.contains(&format!("add {ZETA} to /etc/shells")), "{out}");
        assert!(
            out.contains("save the previous shell /usr/bin/fish"),
            "{out}"
        );
        assert!(out.contains(&format!("run chsh -s {ZETA} ana")), "{out}");
    }

    #[test]
    fn reinstall_is_idempotent() {
        let host = Host::new("/bin/sh\n");
        let setup = host.setup(false);
        let mut runner = FakeRunner::default();
        assert_eq!(run(&setup, true, &mut runner).0, Ok(0));
        host.set_shell(ZETA);
        let state = fs::read_to_string(&setup.state).unwrap();

        let (result, out) = run(&setup, true, &mut runner);
        assert_eq!(result, Ok(0), "{out}");
        assert_eq!(host.shells(), format!("/bin/sh\n{ZETA}\n"));
        assert_eq!(runner.calls.len(), 1, "no second chsh");
        // The saved shell is still the one before zeta, not zeta itself.
        assert_eq!(fs::read_to_string(&setup.state).unwrap(), state);
        assert!(out.contains("already listed"), "{out}");
        assert!(out.contains("already the login shell of ana"), "{out}");
    }

    #[test]
    fn revert_restores_the_saved_shell_in_one_step() {
        let host = Host::new("/bin/sh\n");
        let setup = host.setup(false);
        let mut runner = FakeRunner::default();
        assert_eq!(run(&setup, true, &mut runner).0, Ok(0));
        host.set_shell(ZETA);

        let (result, out) = run(&setup, false, &mut runner);
        assert_eq!(result, Ok(0), "{out}");
        assert_eq!(
            runner.calls,
            [
                ("ana".to_owned(), PathBuf::from(ZETA)),
                ("ana".to_owned(), PathBuf::from("/usr/bin/fish")),
            ]
        );
        assert!(!setup.state.exists(), "the state is used up");
        assert!(
            out.contains("/usr/bin/fish is the login shell of ana again"),
            "{out}"
        );
        // A second revert has nothing left to restore.
        assert!(run(&setup, false, &mut runner).0.is_err());
        assert_eq!(runner.calls.len(), 2);
    }

    #[test]
    fn revert_without_state_refuses_cleanly() {
        let host = Host::new("/bin/sh\n");
        let setup = host.setup(false);
        let mut runner = FakeRunner::default();
        let (result, out) = run(&setup, false, &mut runner);
        let (code, message) = result.unwrap_err();
        assert_eq!(code, 1);
        assert!(message.contains("no saved shell in"), "{message}");
        assert!(message.ends_with("nothing to revert"), "{message}");
        assert!(out.is_empty(), "{out}");
        assert!(runner.calls.is_empty());

        // A state for someone else is refused too.
        fs::create_dir_all(setup.state.parent().unwrap()).unwrap();
        fs::write(&setup.state, "user=root\nprevious=/bin/bash\n").unwrap();
        let (code, message) = run(&setup, false, &mut runner).0.unwrap_err();
        assert_eq!(code, 1);
        assert!(message.contains("holds the shell of root"), "{message}");
        assert!(runner.calls.is_empty());
        assert!(setup.state.exists());
    }

    #[test]
    fn dry_run_lists_every_change_and_makes_none() {
        let host = Host::new("/bin/sh\n");
        let setup = host.setup(true);
        let mut runner = FakeRunner::default();
        let (result, out) = run(&setup, true, &mut runner);
        assert_eq!(result, Ok(0));
        assert_eq!(
            out,
            format!(
                "dry run: would add {ZETA} to /etc/shells\n\
                 dry run: would save the previous shell /usr/bin/fish in {}\n\
                 dry run: would run chsh -s {ZETA} ana\n",
                setup.state.display()
            )
        );
        assert_eq!(host.shells(), "/bin/sh\n");
        assert!(!setup.state.exists());
        assert!(runner.calls.is_empty());

        // Revert's dry run, once a real install saved a state.
        let real = host.setup(false);
        assert_eq!(run(&real, true, &mut runner).0, Ok(0));
        let (result, out) = run(&setup, false, &mut runner);
        assert_eq!(result, Ok(0));
        assert_eq!(
            out,
            format!(
                "dry run: would run chsh -s /usr/bin/fish ana\n\
                 dry run: would remove {}\n",
                setup.state.display()
            )
        );
        assert!(setup.state.exists());
        assert_eq!(runner.calls.len(), 1);
    }

    #[test]
    fn unwritable_shells_prints_the_sudo_line_and_changes_nothing() {
        let host = Host::new("/bin/sh\n");
        let path = host.dir.path().join("etc/shells");
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions).unwrap();
        if fs::OpenOptions::new().append(true).open(&path).is_ok() {
            // Running as root: a read-only file is still writable, so this case cannot arise.
            return;
        }
        let mut setup = host.setup(false);
        setup.shell = "/home/ana/my zeta/zeta".into();
        let mut runner = FakeRunner::default();
        let (result, out) = run(&setup, true, &mut runner);
        let (code, message) = result.unwrap_err();
        assert_eq!(code, 1);
        assert!(
            message.ends_with(
                "\n  echo '/home/ana/my zeta/zeta' | sudo tee -a /etc/shells > /dev/null"
            ),
            "{message}"
        );
        assert!(out.is_empty(), "{out}");
        assert!(runner.calls.is_empty());
        assert!(!setup.state.exists());
        assert_eq!(host.shells(), "/bin/sh\n");

        setup.dry_run = true;
        let (result, out) = run(&setup, true, &mut runner);
        assert_eq!(result, Ok(0));
        assert!(out.starts_with("dry run: would need root to add"), "{out}");
        assert!(out.contains("| sudo tee -a /etc/shells"), "{out}");
        assert!(runner.calls.is_empty());
    }

    #[test]
    fn failed_chsh_leaves_no_state() {
        let host = Host::new("/bin/sh\n");
        let setup = host.setup(false);
        let mut runner = FakeRunner {
            fail: true,
            ..FakeRunner::default()
        };
        let (code, message) = run(&setup, true, &mut runner).0.unwrap_err();
        assert_eq!(code, 1);
        assert_eq!(message, "zeta: chsh: refused");
        assert!(!setup.state.exists());
    }

    #[test]
    fn relative_or_odd_paths_are_refused() {
        let host = Host::new("/bin/sh\n");
        for shell in ["zeta", "/opt/ze:ta", "/opt/ze\nta"] {
            let mut setup = host.setup(false);
            setup.shell = shell.into();
            let mut runner = FakeRunner::default();
            assert!(run(&setup, true, &mut runner).0.is_err(), "{shell:?}");
            assert_eq!(host.shells(), "/bin/sh\n");
        }
    }

    #[test]
    fn the_account_is_the_one_that_runs_zeta_and_never_root_through_sudo() {
        let ana = || Some("ana".to_owned());
        assert_eq!(account(1000, 1000, ana(), None), Ok("ana".into()));
        // sudo -u ana leaves the name of the caller, and is not root.
        let caller = Some(OsStr::new("bob"));
        assert_eq!(account(1000, 1000, ana(), caller), Ok("ana".into()));
        let root = || Some("root".to_owned());
        assert_eq!(account(0, 0, root(), None), Ok("root".into()));
        let (code, message) = account(0, 0, root(), caller).unwrap_err();
        assert_eq!(code, 1);
        assert!(message.contains("without sudo"), "{message}");
        let (code, message) = account(1234, 1234, None, None).unwrap_err();
        assert_eq!(code, 1);
        assert!(message.contains("1234"), "{message}");
    }

    #[test]
    fn a_binary_that_others_can_replace_is_refused() {
        type Owner = fn(&Path) -> io::Result<(u32, u32)>;
        let of_ana: Owner = |path| {
            let home = path.starts_with("/opt/zeta");
            Ok((if home { 1000 } else { 0 }, 0o775))
        };
        let of_root: Owner = |_| Ok((0, 0o755));
        let open_folder: Owner = |path| Ok((0, if path.ends_with("opt") { 0o757 } else { 0o755 }));
        let group_folder: Owner = |path| Ok((0, if path.ends_with("opt") { 0o775 } else { 0o755 }));
        let gone: Owner = |_| Err(io::ErrorKind::NotFound.into());
        for (user, uid, owner, reason) in [
            ("ana", 1000, of_ana, None),
            ("ana", 1000, of_root, None),
            ("ana", 1000, group_folder, None),
            (
                "ana",
                1000,
                open_folder,
                Some("/opt can be written by others"),
            ),
            (
                "bob",
                1001,
                of_ana,
                Some("/opt/zeta/bin/zeta belongs to another user"),
            ),
            (
                "root",
                0,
                of_ana,
                Some("/opt/zeta/bin/zeta belongs to another user"),
            ),
            ("root", 0, of_root, None),
            (
                "root",
                0,
                group_folder,
                Some("/opt can be written by others"),
            ),
            ("ana", 1000, gone, Some("/opt/zeta/bin/zeta: ")),
        ] {
            let host = Host::new("/bin/sh\n");
            let mut setup = host.setup(false);
            setup.user = user.into();
            setup.uid = uid;
            setup.owner = owner;
            setup.fallback_shell = Some("/bin/sh".into());
            let mut runner = FakeRunner::default();
            let (result, out) = run(&setup, true, &mut runner);
            if let Some(reason) = reason {
                let (code, message) = result.unwrap_err();
                assert_eq!(code, 1);
                assert!(message.contains(reason), "{message}");
                assert_eq!(host.shells(), "/bin/sh\n");
                assert!(runner.calls.is_empty());
                assert!(!setup.state.exists());
            } else {
                assert_eq!(result, Ok(0), "{user}: {out}");
                assert_eq!(runner.calls.len(), 1);
            }
        }
    }

    #[test]
    fn state_lives_under_xdg_state_home_or_home() {
        let absolute = std::env::temp_dir();
        assert_eq!(
            state_path(Some(absolute.clone()), Some("/home/ana".into())),
            Some(absolute.join("zeta").join("default-shell"))
        );
        assert_eq!(
            state_path(Some("relative".into()), Some("/home/ana".into())),
            Some(PathBuf::from("/home/ana/.local/state/zeta/default-shell"))
        );
        assert_eq!(state_path(None, None), None);
    }
}
