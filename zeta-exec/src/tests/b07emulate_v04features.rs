use crate::tests::eval_at;

#[test]
fn reloading_preserves_a_global_array_until_unset() {
    let dir = tempfile::tempdir().unwrap();
    let (status, out, err) = eval_at(
        "zmodload -F zsh/datetime
EPOCHSECONDS=(one two)
zmodload -F zsh/datetime b:strftime
zmodload -u zsh/datetime
zmodload zsh/datetime
print $? $EPOCHSECONDS
zmodload -lF zsh/datetime
unset EPOCHSECONDS
zmodload -F zsh/datetime p:EPOCHSECONDS
zmodload -Fe zsh/datetime +p:EPOCHSECONDS
print $?",
        dir.path(),
    );
    assert_eq!(status.last, 0);
    assert_eq!(
        out,
        "2 one two\n+b:strftime\n-p:EPOCHSECONDS\n+p:EPOCHREALTIME\n+p:epochtime\n0\n"
    );
    assert_eq!(
        err,
        "zsh:5: Can't add module parameter `EPOCHSECONDS': parameter already exists\n\
         zsh:zsh/datetime:5: error when adding parameter `EPOCHSECONDS'\n"
    );
}

#[test]
fn selective_and_full_loads_both_reject_a_global_scalar() {
    let dir = tempfile::tempdir().unwrap();
    let (status, out, err) = eval_at(
        "zmodload -F zsh/datetime
EPOCHREALTIME=kept
zmodload -F zsh/datetime p:EPOCHREALTIME
print $? $EPOCHREALTIME
zmodload zsh/datetime
print $? $EPOCHREALTIME
zmodload -lF zsh/datetime",
        dir.path(),
    );
    assert_eq!(status.last, 0);
    assert_eq!(
        out,
        "2 kept\n2 kept\n+b:strftime\n+p:EPOCHSECONDS\n-p:EPOCHREALTIME\n+p:epochtime\n"
    );
    assert_eq!(
        err,
        "zsh:3: Can't add module parameter `EPOCHREALTIME': parameter already exists\n\
         zsh:zsh/datetime:3: error when adding parameter `EPOCHREALTIME'\n\
         zsh:5: Can't add module parameter `EPOCHREALTIME': parameter already exists\n\
         zsh:zsh/datetime:5: error when adding parameter `EPOCHREALTIME'\n"
    );
}
