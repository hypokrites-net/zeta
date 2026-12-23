use super::*;
use crate::{new_runtime, tests::eval_in};
use std::{
    ffi::OsStr,
    time::{Duration, UNIX_EPOCH},
};

fn run(home: &Path, prelude: &str, code: &str) -> (crate::Status, String, String) {
    let mut runtime = new_runtime("zsh", home.into(), &[]);
    for key in ["HOME", "ZDOTDIR", "XDG_CACHE_HOME", "LOCALAPPDATA"] {
        runtime.environment.set(key, home.as_os_str());
    }
    runtime.environment.set("ZETA_NO_CACHE", OsStr::new("0"));
    eval_in(&format!("{prelude}\n{code}"), runtime)
}

#[test]
fn empty_startup_settings_do_not_select_the_working_directory() {
    let work = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    for file in [".zshenv", ".zshrc"] {
        fs::write(work.path().join(file), "project_marker=yes").unwrap();
        fs::write(home.path().join(file), "private_marker=yes").unwrap();
    }
    for (dotdir, fallback, expected) in [
        (Some(Path::new("")), home.path(), true),
        (None, Path::new(""), false),
        (Some(home.path()), Path::new(""), true),
    ] {
        let mut session =
            crate::Interactive::with_io(work.path().into(), crate::Descriptors::new(), false)
                .unwrap();
        let sh = &mut session.shell;
        sh.environment.set("HOME", fallback.as_os_str());
        sh.environment.set("ZETA_NO_CACHE", OsStr::new("1"));
        if let Some(dir) = dotdir {
            sh.environment.set("ZDOTDIR", dir.as_os_str());
        } else {
            sh.environment.remove("ZDOTDIR");
        }
        sh.startup(&mut session.fds).unwrap();
        assert!(sh.get("project_marker").is_none());
        assert_eq!(sh.get("private_marker").is_some(), expected);
    }
}

#[test]
fn expanded_aliases_and_heredocs_cache_only_spans() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    fs::write(home.join("aliased"), "print ARG").unwrap();
    fs::write(
        home.join("document"),
        "read value <<END\nbody-marker\nEND\nprint $value\n",
    )
    .unwrap();
    for hits in [0, 2] {
        HITS.set(0);
        let (status, out, err) = run(
            home,
            "alias -g ARG=expanded-marker",
            "source ./aliased; source ./document",
        );
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, "expanded-marker\nbody-marker\n", "")
        );
        assert_eq!(HITS.get(), hits);
    }
    for shard in root(|_| Some(home.into()))
        .unwrap()
        .read_dir()
        .unwrap()
        .flatten()
    {
        if shard.path().is_dir() {
            for entry in shard.path().read_dir().unwrap().flatten() {
                let bytes = fs::read(entry.path()).unwrap();
                assert!(!bytes.windows(6).any(|s| s == b"marker"));
            }
        }
    }
}

#[test]
fn file_and_autoload_semantics_across_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    fs::write(home.join("library"), "\nwrap() {\n emulate -L zsh\n print -r -- ARG $LINENO $funcfiletrace[1] $functions_source[wrap]\n}\nreturn 17\nprint unreachable\n").unwrap();
    fs::write(
        home.join("hello"),
        "print -r -- ARG $LINENO $funcfiletrace[1]",
    )
    .unwrap();
    fs::write(home.join("reload"), "print autoload-X").unwrap();
    fs::write(home.join("bad"), "\n\nif then").unwrap();
    fs::write(
        home.join("failure"),
        "broken() {\n print ${not_set:?cache-test-error}\n}\nbroken",
    )
    .unwrap();
    for (code, expected) in [
        (
            "alias -g ARG=expanded; source ./library; print status=$?; functions -c wrap saved; wrap() { print new; }; saved; wrap",
            "status=17\nexpanded",
        ),
        ("alias -g ARG=second; . ./library; wrap", "second"),
        (
            "fpath=(.); alias -g ARG=expanded; autoload -Uz hello; autoload +X hello; hello",
            "ARG",
        ),
        ("fpath=(.); reload() { autoload -X; }; reload", "autoload-X"),
        ("emulate sh; source ./library; wrap", "ARG"),
        (
            "print old > edited; print 'print first' > edited; source ./edited; print 'print other' > edited; . ./edited",
            "first\nother",
        ),
        ("source ./bad; print error=$?", "error=1"),
        ("source ./failure", "broken:1: not_set: cache-test-error"),
        ("source ./library; wrap; source ./bad", "ARG"),
    ] {
        let baseline = run(home, "unsetopt ZETA_COMPILE_CACHE", code);
        assert!(
            baseline.1.contains(expected) || baseline.2.contains(expected),
            "{code}: {baseline:?}"
        );
        let root = root(|_| Some(home.into())).unwrap();
        if root.exists() {
            prune(&open_root(&root, false).unwrap(), None).unwrap();
        }
        HITS.set(0);
        assert_eq!(
            run(home, "setopt ZETA_COMPILE_CACHE", code),
            baseline,
            "{code} cold"
        );
        assert_eq!(HITS.get(), 0, "{code}");
        assert_eq!(
            run(home, "setopt ZETA_COMPILE_CACHE", code),
            baseline,
            "{code} warm"
        );
        if !code.starts_with("source ./bad") {
            assert!(HITS.get() > 0, "{code} missed");
        }
        HITS.set(0);
        assert_eq!(
            run(home, "ZETA_NO_CACHE=1", code),
            baseline,
            "{code} disabled"
        );
        assert_eq!(HITS.get(), 0);
    }
}
fn fixture(root: &Path, value: u8) -> Entry {
    let key = blake3::hash(&[value]);
    let hex = key.to_hex();
    Entry {
        root: root.into(),
        dirs: Default::default(),
        path: root.join(&hex[..2]).join(format!("{}.ztc", &hex[2..])),
        key,
    }
}

#[test]
fn plugin_hit_and_miss_on_same_length_edit_or_version_change() {
    let home = tempfile::tempdir().unwrap();
    let mut session =
        crate::Interactive::with_io(home.path().into(), crate::Descriptors::new(), false).unwrap();
    let sh = &mut session.shell;
    for key in ["XDG_CACHE_HOME", "LOCALAPPDATA"] {
        sh.environment.set(key, home.path().as_os_str());
    }
    sh.environment.set("ZETA_NO_CACHE", OsStr::new("0"));
    let plugin = home.path().join("plugin");
    for (text, hits) in [
        ("print first", 0),
        ("print first", 1),
        ("print other", 0),
        ("print other", 1),
    ] {
        fs::write(&plugin, text).unwrap();
        HITS.set(0);
        let (status, out, err) = run(home.path(), "", ". ./plugin");
        assert_eq!((status.last, out.trim(), err.as_str()), (0, &text[6..], ""));
        assert_eq!(HITS.get(), hits);
    }
    let raw = fs::read(plugin).unwrap();
    let current = Entry::for_file(sh, &raw, true).unwrap();
    assert!(current.load().is_some());
    let other = Entry::for_build(sh, &raw, true, "another-version").unwrap();
    assert!(other.load().is_none());
}

#[test]
fn an_alias_changes_what_runs_and_not_the_cached_input() {
    let home = tempfile::tempdir().unwrap();
    let mut session =
        crate::Interactive::with_io(home.path().into(), crate::Descriptors::new(), false).unwrap();
    let sh = &mut session.shell;
    for key in ["XDG_CACHE_HOME", "LOCALAPPDATA"] {
        sh.environment.set(key, home.path().as_os_str());
    }
    sh.environment.set("ZETA_NO_CACHE", OsStr::new("0"));
    for (alias, hits) in [(None, 0), (Some("one"), 1), (Some("two"), 1), (None, 1)] {
        sh.global_aliases.clear();
        if let Some(value) = alias {
            sh.global_aliases
                .insert(b"ARG".to_vec(), value.as_bytes().to_vec());
        }
        HITS.set(0);
        sh.evaluate_file(
            crate::ScriptText::new(b"set -- ARG; seen=$1".to_vec()),
            "plugin",
            b"plugin",
            &session.fds,
        )
        .unwrap();
        let value = alias.unwrap_or("ARG");
        assert_eq!(sh.get("seen").unwrap().scalar(), value.as_bytes());
        assert_eq!(HITS.get(), hits);
    }
}

#[test]
fn no_cache_precedes_startup_and_survives_setopt() {
    let home = tempfile::tempdir().unwrap();
    let mut session =
        crate::Interactive::with_io(home.path().into(), crate::Descriptors::new(), false).unwrap();
    let sh = &mut session.shell;
    for key in ["HOME", "ZDOTDIR", "XDG_CACHE_HOME", "LOCALAPPDATA"] {
        sh.environment.set(key, home.path().as_os_str());
    }
    sh.environment.set("ZETA_NO_CACHE", OsStr::new("0"));
    fs::write(
        home.path().join(".zshenv"),
        "setopt ZETA_COMPILE_CACHE; source ./plugin",
    )
    .unwrap();
    fs::write(home.path().join("plugin"), "seen=yes").unwrap();
    let mut startup = crate::StartupOptions::default().session(false, true, false);
    startup.no_cache = true;
    startup.apply(sh, &session.fds).unwrap();
    sh.startup(&mut session.fds).unwrap();
    assert_eq!(sh.get("seen").unwrap().scalar(), b"yes");
    assert!(!root(|_| Some(home.path().into())).unwrap().exists());
    assert!(Entry::for_file(sh, b"seen=yes", false).is_none());
}

#[test]
fn parse_state_and_raw_source_select_distinct_entries() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    // The entry holds the text as it is read, so aliases do not count.
    fs::write(home.join("src"), "print plain\n").unwrap();
    for (setup, expected_hits) in [
        ("alias -g ARG=one", 0),
        ("alias -g ARG=one", 1),
        ("alias -g ARG=two", 1),
        ("alias -s ARG=two", 1),
        ("alias ARG=two", 1),
        ("alias -g ARG=two; setopt KSH_ARRAYS", 0),
        ("alias -g ARG=two; setopt SH_GLOB", 0),
        ("alias -g ARG=two; setopt RC_QUOTES", 0),
        ("emulate ksh; alias -g ARG=two", 0),
    ] {
        HITS.set(0);
        let (status, out, err) = run(home, setup, "source ./src");
        assert_eq!(
            (status.last, out.trim(), err.as_str()),
            (0, "plain", ""),
            "{setup}"
        );
        assert_eq!(HITS.get(), expected_hits, "{setup}");
    }
    fs::write(home.join("src"), "print plain\r\n").unwrap();
    HITS.set(0);
    run(home, "alias -g ARG=one", "source ./src");
    assert_eq!(HITS.get(), 0);
}

#[test]
fn startup_files_use_the_cache_before_commands_run() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join(".zshenv"), "alias -g ARG=env").unwrap();
    fs::write(
        tmp.path().join(".zshrc"),
        "seen=before; source ./plugin.zsh; seen=after",
    )
    .unwrap();
    fs::write(tmp.path().join("plugin.zsh"), "f() { print ARG; }").unwrap();
    for (disable, expected_hits, parses) in [(true, 0, 5), (false, 0, 5), (false, 3, 2)] {
        let mut session =
            crate::Interactive::with_io(tmp.path().into(), crate::Descriptors::new(), false)
                .unwrap();
        for key in ["HOME", "ZDOTDIR", "XDG_CACHE_HOME", "LOCALAPPDATA"] {
            session.shell.environment.set(key, tmp.path().as_os_str());
        }
        session
            .shell
            .environment
            .set("ZETA_NO_CACHE", if disable { "1" } else { "0" }.as_ref());
        HITS.set(0);
        let before = file_parse_count();
        session.shell.startup(&mut session.fds).unwrap();
        assert_eq!(file_parse_count() - before, parses);
        assert_eq!(HITS.get(), expected_hits);
        let (status, out, err) = eval_in("print $seen; f", (*session.shell.state).clone());
        assert_eq!(
            (status.last, out.as_str(), err.as_str()),
            (0, "after\nenv\n", "")
        );
    }
}

#[cfg(windows)]
#[test]
fn writable_windows_shard_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let e = fixture(&tmp.path().join("cache"), 1);
    e.store(b"ok").unwrap();
    let shard = e.path.parent().unwrap();
    fs::remove_file(&e.path).unwrap();
    fs::remove_dir(shard).unwrap();
    platform::fixture_directory(shard, "FW");
    assert!(e.load().is_none());
    assert!(e.store(b"unsafe").is_err());
    assert!(!e.path.exists());
}

#[test]
fn same_session_recovers_after_shard_or_root_removal() {
    let tmp = tempfile::tempdir().unwrap();
    let e = fixture(&tmp.path().join("cache"), 1);
    e.store(b"first").unwrap();
    for dir in [e.path.parent().unwrap(), &e.root] {
        fs::remove_dir_all(dir).unwrap();
        assert!(e.load().is_none());
        e.store(b"restored").unwrap();
        assert_eq!(e.load().unwrap().payload(), b"restored");
    }
}

#[test]
fn identical_publication_preserves_file_and_reservation() {
    let tmp = tempfile::tempdir().unwrap();
    let e = fixture(&tmp.path().join("cache"), 1);
    let counter = e.root.join(".compile-lock");
    e.store(b"same").unwrap();
    let reserved = fs::read(&counter).unwrap();
    fs::File::options()
        .write(true)
        .open(&e.path)
        .unwrap()
        .set_modified(UNIX_EPOCH)
        .unwrap();
    e.store(b"same").unwrap();
    assert_eq!(
        fs::metadata(&e.path).unwrap().modified().unwrap(),
        UNIX_EPOCH
    );
    assert_eq!(fs::read(counter).unwrap(), reserved);
}

#[test]
fn clear_waits_for_the_active_writer() {
    let tmp = tempfile::tempdir().unwrap();
    let e = fixture(&tmp.path().join("cache"), 1);
    e.store(b"old").unwrap();
    let lock = lock_file(&e.root).unwrap();
    lock.lock().unwrap();
    assert_eq!(
        e.store(b"busy").unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    std::thread::scope(|scope| {
        let (started, ready) = std::sync::mpsc::channel();
        let (done, result) = std::sync::mpsc::channel();
        let root = &e.root;
        scope.spawn(move || {
            started.send(()).unwrap();
            done.send(clear_directory(root)).unwrap();
        });
        ready.recv().unwrap();
        assert!(matches!(
            result.recv_timeout(Duration::from_millis(50)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        drop(lock);
        result
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
    });
    assert!(!e.path.exists());
}
#[test]
fn truncated_foreign_corrupt_and_concurrent_entries() {
    let tmp = tempfile::tempdir().unwrap();
    let e = fixture(&tmp.path().join("cache"), 1);
    e.store(b"tree").unwrap();
    let original = fs::read(&e.path).unwrap();
    for index in [0, 8, 9, 41, HEADER] {
        let mut invalid = original.clone();
        invalid[index] ^= 1;
        fs::write(&e.path, invalid).unwrap();
        assert!(e.load().is_none());
    }
    fs::write(&e.path, &original[..HEADER - 1]).unwrap();
    assert!(e.load().is_none());
    e.store(b"complete").unwrap();
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                let _ = e.store(b"complete");
                assert_eq!(e.load().unwrap().payload(), b"complete");
            });
        }
    });
}
#[test]
fn pruning_uses_hit_order_and_preserves_unrelated_files() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("cache");
    let (first, second) = (fixture(&root, 1), fixture(&root, 2));
    let now = SystemTime::now();
    for (age, e) in [(120, &first), (60, &second)] {
        e.store(b"x").unwrap();
        fs::File::options()
            .write(true)
            .open(&e.path)
            .unwrap()
            .set_modified(now - Duration::from_secs(age))
            .unwrap();
    }
    fs::write(root.join("unrelated"), b"keep").unwrap();
    first.load().unwrap().touch();
    // Fill the budget with a newer sparse file. Publishing one more entry
    // must evict exactly the least recently used file to leave the headroom.
    let filler = fixture(&root, 3);
    filler.store(b"x").unwrap();
    let size = (HEADER + 1) as u64;
    fs::File::options()
        .write(true)
        .open(&filler.path)
        .unwrap()
        .set_len(CAP - PRUNE_HEADROOM - 2 * size)
        .unwrap();
    // Simulate an interrupted reservation so the writer recounts the shard.
    fs::write(root.join(".compile-lock"), []).unwrap();
    let newest = fixture(&root, 4);
    newest.store(b"x").unwrap();
    assert!(newest.load().is_some());
    assert!(filler.path.exists());
    assert!(first.path.exists());
    assert!(!second.path.exists());
    prune(&open_root(&root, false).unwrap(), None).unwrap();
    assert!(!first.path.exists());
    assert_eq!(fs::read(root.join("unrelated")).unwrap(), b"keep");
}
#[cfg(unix)]
#[test]
fn insecure_modes_and_symlinks_are_misses() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let tmp = tempfile::tempdir().unwrap();
    let e = fixture(&tmp.path().join("cache"), 1);
    e.store(b"x").unwrap();
    assert_eq!(
        fs::metadata(&e.root).unwrap().permissions().mode() & 0o777,
        0o700
    );
    fs::set_permissions(&e.path, fs::Permissions::from_mode(0o662)).unwrap();
    assert!(e.load().is_none());
    e.store(b"safe").unwrap();
    assert_eq!(e.load().unwrap().payload(), b"safe");
    let target = tmp.path().join("outside");
    fs::rename(&e.path, &target).unwrap();
    symlink(&target, &e.path).unwrap();
    assert!(e.load().is_none());
    e.store(b"new").unwrap();
    assert!(fs::read(&target).unwrap().ends_with(b"safe"));
}

#[test]
fn read_only_cache_runs_source_silently() {
    let home = tempfile::tempdir().unwrap();
    let root = root(|_| Some(home.path().into())).unwrap();
    fs::create_dir_all(root.parent().unwrap()).unwrap();
    #[cfg(windows)]
    platform::fixture_directory_acl(&root, "(D;;0x6;;;WD)");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o500)).unwrap();
    }
    fs::write(home.path().join("src"), "print read-only").unwrap();
    let off = run(home.path(), "ZETA_NO_CACHE=1", "source ./src");
    assert_eq!(
        (off.0.last, off.1.as_str(), off.2.as_str()),
        (0, "read-only\n", "")
    );
    assert_eq!(run(home.path(), "", "source ./src"), off);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        if platform::identity("EUID") == 0 {
            return;
        } // root can write 0500
    }
    assert_eq!(root.read_dir().unwrap().count(), 0);
}

#[test]
fn malformed_payloads_are_reparsed_and_repaired() {
    let home = tempfile::tempdir().unwrap();
    let source = "print fallback";
    fs::write(home.path().join("src"), source).unwrap();
    let execute = |prelude| run(home.path(), prelude, "source ./src");
    let off = execute("ZETA_NO_CACHE=1");
    assert_eq!(
        (off.0.last, off.1.as_str(), off.2.as_str()),
        (0, "fallback\n", "")
    );
    assert_eq!(execute(""), off);
    let root = root(|_| Some(home.path().into())).unwrap();
    let entry = root
        .read_dir()
        .unwrap()
        .flatten()
        .find(|e| e.path().is_dir())
        .unwrap()
        .path()
        .read_dir()
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let valid = fs::read(&entry).unwrap();
    let mut tree = zeta_parse::parse(source).unwrap();
    tree.list[0].first.commands.clear();
    for code in [vec![0xff], binary::encode(source, &tree).unwrap()] {
        let mut payload = vec![0];
        payload.extend(code);
        let mut broken = valid[..41].to_vec();
        broken.extend(blake3::keyed_hash(valid[9..41].try_into().unwrap(), &payload).as_bytes());
        broken.extend(payload);
        fs::write(&entry, broken).unwrap();
        HITS.set(0);
        assert_eq!(execute(""), off);
        assert_eq!(HITS.get(), 0);
        assert_eq!(fs::read(&entry).unwrap(), valid);
        assert_eq!(execute(""), off);
        assert_eq!(HITS.get(), 1);
    }
}

#[test]
fn pressure_reclaims_abandoned_publications_and_counts_recent_ones() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("cache");
    let e = fixture(&root, 4);
    e.store(b"first").unwrap();
    let shard = e.path.parent().unwrap();
    let stale = shard.join(format!("{TEMP_PREFIX}a123BC"));
    let fresh = shard.join(format!("{TEMP_PREFIX}b123BC"));
    fs::File::create(&stale)
        .unwrap()
        .set_modified(UNIX_EPOCH)
        .unwrap();
    fs::write(&fresh, b"recent").unwrap();
    e.store(b"second").unwrap();
    assert!(stale.exists(), "a normal write scanned the cache");
    let mut lock = lock_file(&root).unwrap();
    lock.lock().unwrap();
    write_total(&mut lock, CAP).unwrap();
    drop(lock);
    e.store(b"third").unwrap();
    assert!(!stale.exists());
    let guard = open_root(&root, false).unwrap();
    assert_eq!(prune(&guard, Some(CAP)).unwrap(), (HEADER + 5 + 6) as u64);
    assert!(fresh.exists());
}

#[test]
fn a_denied_temporary_name_does_not_lose_the_entry() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("cache");
    let e = fixture(&root, 7);
    e.store(b"other").unwrap();
    let shard = e.path.parent().unwrap();
    let mut n = 0u8;
    crate::temp::tests::check_denials(shard, || {
        n += 1;
        match e.store(&[n]) {
            Ok(()) => String::new(),
            Err(e) => e.to_string(),
        }
    });
}
