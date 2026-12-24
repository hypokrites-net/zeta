use super::*;

// zsh 5.9.3 with the fork's compaudit, modes 0700, 0755, 0777 and 0770,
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
    let completion = xtask::test_dir().parent().unwrap().join("Completion");
    for name in [
        "compaudit",
        "compinit",
        "compdump",
        "compinstall",
        "Base/Core/_main_complete",
    ] {
        fs::copy(
            completion.join(name),
            lib.join(std::path::Path::new(name).file_name().unwrap()),
        )
        .unwrap();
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
