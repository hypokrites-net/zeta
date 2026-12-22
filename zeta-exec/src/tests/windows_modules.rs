use super::*;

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
