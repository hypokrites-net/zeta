use super::*;

// zsh 5.9.3 with its compaudit, modes 0700, 0755, 0777 and 0770,
// and no private group named after the user. No external utilities here.
#[test]
fn completion_audit_keeps_private_and_packaged_directories() {
    let mut p = prompt(None);
    assert_eq!(p.eval("path=(); ZDOTDIR=.; LOGNAME=sample"), 0);
    let root = p._dir.path();
    platform::fixture_directory_acl(&root.join("box"), "");
    platform::fixture_directory_acl(&root.join("box/mine"), "");
    platform::fixture_directory(&root.join("box/open"), "FW");
    platform::fixture_directory_acl(&root.join("box/team"), "(A;OICI;FW;;;BU)");
    platform::fixture_directory_acl(
        &root.join("box/share"),
        "(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FRFX;;;WD)",
    );
    let lib = root.join("box/share/zeta/5.9.3/functions");
    fs::create_dir_all(&lib).unwrap();
    let functions = xtask::workspace_root().join("functions");
    for name in [
        "compaudit",
        "compinit",
        "compdump",
        "compinstall",
        "_main_complete",
    ] {
        fs::copy(functions.join(name), lib.join(name)).unwrap();
    }
    p.session.shell.startup_files(&mut p.fds, root).unwrap();
    assert_eq!(
        p.eval(
            r#"
setopt extendedglob
print -r -- box/*(NG)
print -r -- box/*(Ng${EGID})
print -r -- box/*(N-f:g+w:,-f:o+w:,-^u0u${EUID})
fpath=(box/share/zeta/5.9.3/functions box/mine box/open box/team)
autoload -Uz compaudit
compaudit box/mine box/share/zeta/5.9.3/functions
print clean=$?
compaudit box/mine box/share/zeta/5.9.3/functions box/open box/team
print mixed=$?
autoload -Uz compinit
compinit -i -D
print $? $fpath $+functions[compdump] $+functions[_main_complete]
"#
        ),
        0
    );
    assert_eq!(
        p.take_out(),
        "box/mine box/open box/share box/team\n\
         box/mine box/open box/share box/team\n\
         box/open box/team\nclean=0\nbox/open\nbox/team\nmixed=1\n\
         0 box/share/zeta/5.9.3/functions box/mine 1 1\n"
    );
    assert_eq!(p.take_err(), "There are insecure directories:\n");
}

#[test]
fn group_lookup_uses_the_same_ids_as_usergroups() {
    let mut p = prompt(None);
    assert_eq!(p.eval("path=(); ZDOTDIR=."), 0);
    p.session
        .shell
        .startup_files(&mut p.fds, p._dir.path())
        .unwrap();
    assert_eq!(
        p.eval(
            r#"
getent group $EGID | IFS=: read -r n pw gid m
print $((gid == EGID)) $(( ${usergroups[$n]} == EGID ))
getent group "$n" | IFS=: read -r n2 pw2 gid2 m2
[[ $n == $n2 && $gid == $gid2 ]] && print same
getent group | while IFS=: read -r nn pp gg mm; do
    [[ $gg == $EGID ]] && print present
done
getent group nonexistent-000-group
print $?
"#
        ),
        0
    );
    assert_eq!(p.take_out(), "1 1\nsame\npresent\n2\n");
    assert_eq!(p.take_err(), "");
}

#[test]
fn parameter_module_exposes_windows_token_groups() {
    let mut p = prompt(None);
    assert_eq!(p.eval("zmodload -F zsh/parameter p:usergroups"), 0);
    let Some(Data::Association(groups)) = p.session.shell.get("usergroups") else {
        panic!("usergroups is an association");
    };
    assert!(!groups.is_empty());
    for (name, id) in groups.iter() {
        let rid = platform::identity_name(name, true).expect("known token group");
        assert_eq!(id, rid.to_string().as_bytes());
    }
    let gid = platform::identity("GID");
    assert_eq!(
        p.session.shell.get("GID").unwrap().scalar(),
        gid.to_string().as_bytes()
    );
    assert_eq!(
        p.session.shell.get("EGID").unwrap().scalar(),
        gid.to_string().as_bytes()
    );
    let primary = platform::id_name(gid, true).expect("named primary group");
    assert_eq!(
        groups.get(primary.as_bytes()),
        Some(&gid.to_string().into_bytes())
    );
}

#[test]
fn the_hosts_file_of_windows_is_read() {
    let root = tempfile::tempdir().unwrap();
    let hosts = platform::system_directory()
        .unwrap()
        .join(r"drivers\etc\hosts");
    let (_, out, err) = super::eval_at("print -rn -- \"$(</etc/hosts)\"", root.path());
    assert_eq!(err, "");
    let text = String::from_utf8_lossy(&fs::read(hosts).unwrap()).replace("\r\n", "\n");
    assert_eq!(out.replace("\r\n", "\n").trim_end(), text.trim_end());
}

// The usual line of a startup file. `$PATH` has `;` between its folders.
#[test]
fn a_colon_goes_with_the_semicolons_of_path() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("bin")).unwrap();
    fs::write(root.path().join("bin/tool.cmd"), "@echo found\r\n").unwrap();
    let source = r#"
        path=(C:/one 'D:\two')
        export PATH=$PWD/bin:$PATH:/three
        print -r -- $#path $path[2,-1]
        tool
        f() { local PATH=/sbin:$PATH; print $path[1]; tool }
        f
        # A folder that cannot be one is passed over.
        path=('a:b<c' $PWD/bin)
        tool
        path=('a:b<c')
        tool
    "#;
    let (status, out, err) = super::eval_at(source, root.path());
    assert_eq!(status.last, 127);
    assert_eq!(
        out.replace("\r\n", "\n"),
        "4 C:/one D:\\two /three\nfound\n/sbin\nfound\nfound\n"
    );
    assert_eq!(err, "zsh:12: command not found: tool\n");
}
