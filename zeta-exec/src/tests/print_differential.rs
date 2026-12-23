// Byte-for-byte expectations from the fork's noninteractive builtins.
// Each row contains the script, stdout, exit status and stderr.
// Exercise the interpreter in process, including diagnostics and exit status.
use crate::{Descriptors, platform, run, runtime_from_environment};
use std::{
    io::{Read, Seek},
    sync::Arc,
};

fn check(script: &str, expected: &[u8], code: i32, diagnostic: &str) {
    let dir = tempfile::tempdir().unwrap();
    let mut env = platform::Environment::default();
    env.set("ZETA_NO_CACHE", "1".as_ref());
    let mut state = runtime_from_environment("zsh", dir.path().to_owned(), &[], env);
    let fds: Descriptors = (0..3)
        .map(|fd| (fd, Some(Arc::new(crate::tests::tempfile().unwrap()))))
        .collect();
    let parsed = zeta_parse::parse(script).unwrap();
    let status = run(&parsed, script, "zsh", &mut state, fds.clone());
    let read = |fd| {
        let mut file = platform::file(&fds, fd).unwrap();
        file.rewind().unwrap();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        bytes
    };
    assert_eq!(
        (read(1).as_slice(), status.last, read(2).as_slice()),
        (expected, code, diagnostic.as_bytes()),
        "{script}"
    );
}

// One letter per separate option. Group by identical fork output to keep
// all ordered pairs (including cases where -R ends option processing).
#[test]
fn print_flags_and_ordered_pairs() {
    #[rustfmt::skip]
    let groups: &[(&str, &str, i32, &str)] = &[
        ("a D i u x aD ai au ax Da Di Du Dx ia iD iu ix ua uD ui ux xa xD xi xu", "za\t A ba ^a%%\n", 0, ""),
        ("b ab ba bD bi bu bx Db ib ub xb", "za\t A ba \x01%%\n", 0, ""),
        ("c cD ci cl cn cu cx cX Dc ic lc nc uc xc Xc", "za\t    A     ba    ^a%%\n", 0, ""),
        ("C cC Cc CD Ci Cl Cn Cu Cx CX DC iC lC nC uC xC XC", "za\t  ba\nA   ^a%%\n", 0, ""),
        ("l al Dl il la lD li lu lx ul xl", "za\t\nA\nba\n^a%%\n", 0, ""),
        ("m am Dm im ma mD mi mO mu mx Om um xm", "za\t ba ^a%%\n", 0, ""),
        ("n an Dn in na nD ni nu nx un xn", "za\t A ba ^a%%", 0, ""),
        ("N aN DN iN Na ND Ni Nu Nx uN xN", "za\t\x00A\x00ba\x00^a%%\x00", 0, ""),
        ("o ao Do oa oD ou ox uo xo", "A ^a%% ba za\t\n", 0, ""),
        ("O aO DO oO Oa OD Oo Ou Ox uO xO", "za\t ba ^a%% A\n", 0, ""),
        ("p ap bp cp Cp Dp ip lp mp np Np op Op pa pb pc pC pD pi pl pm pn pN po pO pP pr pR pu px pX pf Pp rp up xp Xp fp", "", 1, "zsh:print:1: -p: no coprocess\n"),
        ("P aP DP iP Pa PD Pi Pu Px uP xP", "za\t A ba ^a%\n", 0, ""),
        ("r R ar aR br bR Dr DR ir iR ra rb rD ri rR ru rx rX ur uR xr xR Xr XR", "za\\t A ba ^a%%\n", 0, ""),
        ("s z as az bs bz Ds Dz is iz ls lz ms mz ns nz Ns Nz os oz Os Oz Ps Pz rs rz sa sb sD si sl sm sn sN so sO sP sr sR sx sX sf xs xz Xs Xz za zb zD zi zl zm zn zN zo zO zP zr zR zx zX zf fs fz", "", 0, ""),
        ("S aS bS DS iS lS mS nS NS oS OS PS rS Sa Sb SD Si Sl Sm Sn SN So SO SP Sr SR Sx SX xS XS", "", 1, "zsh:print:1: option -S takes a single argument\n"),
        ("v av Dv iv nv va vD vi vn vx xv", "<za\t A ba ^a%%>\n", 0, ""),
        ("X aX DX iX uX xX Xa XD Xi Xu Xx", "za   A ba ^a%%\n", 0, ""),
        ("f af bf cf Cf Df if lf nf Nf Sf uf xf Xf fa fb fc fC fD fi fl fn fN fR fS fu fx fX", "<za\\t><A><ba><^a%%>", 0, ""),
        ("ac ca", "za\t    A     ba    ^a%%  \n", 0, ""),
        ("aC Ca", "za\t  A\nba  ^a%%\n", 0, ""),
        ("bc cb", "za\t  A   ba  \x01%%\n", 0, ""),
        ("bC Cb", "za\t  ba\nA   \x01%%\n", 0, ""),
        ("bl lb", "za\t\nA\nba\n\x01%%\n", 0, ""),
        ("bm mb", "za\t ba \x01%%\n", 0, ""),
        ("bn nb", "za\t A ba \x01%%", 0, ""),
        ("bN Nb", "za\t\x00A\x00ba\x00\x01%%\x00", 0, ""),
        ("bo ob", "\x01%% A ba za\t\n", 0, ""),
        ("bO Ob", "za\t ba A \x01%%\n", 0, ""),
        ("bP Pb", "za\t A ba \x01%\n", 0, ""),
        ("bv vb", "<za\t A ba \x01%%>\n", 0, ""),
        ("bX Xb", "za   A ba \x01%%\n", 0, ""),
        ("cm mc", "za\t    ba    ^a%%\n", 0, ""),
        ("cN Nc", "za\t    A     ba    ^a%%\x00", 0, ""),
        ("co oc", "A     ^a%%  ba    za\t\n", 0, ""),
        ("cO Oc", "za\t    ba    ^a%%  A\n", 0, ""),
        ("cP Pc", "za\t   A    ba   ^a%\n", 0, ""),
        ("cr cR rc", "za\\t  A     ba    ^a%%\n", 0, ""),
        ("cs cS cz Cs CS Cz sc sC Sc SC zc zC", "", 1, "zsh:print:1: -c or -C not allowed with -s, -S, or -z\n"),
        ("cv vc", "<za\t    A     ba    ^a%%\n>\n", 0, ""),
        ("Cm mC", "za\t  ^a%%\nba\n", 0, ""),
        ("CN NC", "za\t  ba\x00A   ^a%%\x00", 0, ""),
        ("Co oC", "A     ba\n^a%%  za\t\n", 0, ""),
        ("CO OC", "za\t  ^a%%\nba  A\n", 0, ""),
        ("CP PC", "za\t  ba\nA   ^a%\n", 0, ""),
        ("Cr CR rC", "za\\t  ba\nA     ^a%%\n", 0, ""),
        ("Cv vC", "<za\t  ba\nA   ^a%%\n>\n", 0, ""),
        ("io oi", "^a%% A ba za\t\n", 0, ""),
        ("iO Oi", "za\t ba A ^a%%\n", 0, ""),
        ("lm ml", "za\t\nba\n^a%%\n", 0, ""),
        ("ln nl", "za\t\nA\nba\n^a%%", 0, ""),
        ("lN Nl", "za\t\nA\nba\n^a%%\x00", 0, ""),
        ("lo ol", "A\n^a%%\nba\nza\t\n", 0, ""),
        ("lO Ol", "za\t\nba\n^a%%\nA\n", 0, ""),
        ("lP Pl", "za\t\nA\nba\n^a%\n", 0, ""),
        ("lr lR rl", "za\\t\nA\nba\n^a%%\n", 0, ""),
        ("lv vl", "<za\t\nA\nba\n^a%%\n>\n", 0, ""),
        ("lX Xl", "za  \nA\nba\n^a%%\n", 0, ""),
        ("mn nm", "za\t ba ^a%%", 0, ""),
        ("mN Nm", "za\t\x00ba\x00^a%%\x00", 0, ""),
        ("mo om", "^a%% ba za\t\n", 0, ""),
        ("mP Pm", "za\t ba ^a%\n", 0, ""),
        ("mr mR rm", "za\\t ba ^a%%\n", 0, ""),
        ("mv vm", "<za\t ba ^a%%>\n", 0, ""),
        ("mX Xm", "za   ba ^a%%\n", 0, ""),
        ("mf fm", "<za\\t><ba><^a%%>", 0, ""),
        ("nN Nn", "za\t\x00A\x00ba\x00^a%%", 0, ""),
        ("no on", "A ^a%% ba za\t", 0, ""),
        ("nO On", "za\t ba ^a%% A", 0, ""),
        ("nP Pn", "za\t A ba ^a%", 0, ""),
        ("nr nR rn Rn", "za\\t A ba ^a%%", 0, ""),
        ("nX Xn", "za   A ba ^a%%", 0, ""),
        ("No oN", "A\x00^a%%\x00ba\x00za\t\x00", 0, ""),
        ("NO ON", "za\t\x00ba\x00^a%%\x00A\x00", 0, ""),
        ("NP PN", "za\t\x00A\x00ba\x00^a%\x00", 0, ""),
        ("Nr NR rN", "za\\t\x00A\x00ba\x00^a%%\x00", 0, ""),
        ("Nv vN", "<za\t\x00A\x00ba\x00^a%%>\n", 0, ""),
        ("NX XN", "za  \x00A\x00ba\x00^a%%\x00", 0, ""),
        ("oP Po", "A ^a% ba za\t\n", 0, ""),
        ("or oR ro", "A ^a%% ba za\\t\n", 0, ""),
        ("ov vo", "<A ^a%% ba za\t>\n", 0, ""),
        ("oX Xo", "A ^a%% ba za    \n", 0, ""),
        ("of fo", "<A><^a%%><ba><za\\t>", 0, ""),
        ("OP PO", "za\t ba ^a% A\n", 0, ""),
        ("Or OR rO", "za\\t ba ^a%% A\n", 0, ""),
        ("Ov vO", "<za\t ba ^a%% A>\n", 0, ""),
        ("OX XO", "za   ba ^a%% A\n", 0, ""),
        ("Of fO", "<za\\t><ba><^a%%><A>", 0, ""),
        ("ps pS pv pz sp su Sp Su us uS uv uz vp vu zp zu", "", 1, "zsh:print:1: -p or -u not allowed with -s, -S, -v, or -z\n"),
        ("Pr PR rP", "za\\t A ba ^a%\n", 0, ""),
        ("Pv vP", "<za\t A ba ^a%>\n", 0, ""),
        ("PX XP", "za   A ba ^a%\n", 0, ""),
        ("Pf fP", "<za\\t><A><ba><^a%>", 0, ""),
        ("rv vr vR", "<za\\t A ba ^a%%>\n", 0, ""),
        ("rf fr", "<za\\t>", 0, ""),
        ("Ra", "-a za\\t A ba ^a%%\n", 0, ""),
        ("Rb", "-b za\\t A ba ^a%%\n", 0, ""),
        ("Rc", "-c za\\t A ba ^a%%\n", 0, ""),
        ("RC", "-C 2 za\\t A ba ^a%%\n", 0, ""),
        ("RD", "-D za\\t A ba ^a%%\n", 0, ""),
        ("Ri", "-i za\\t A ba ^a%%\n", 0, ""),
        ("Rl", "-l za\\t A ba ^a%%\n", 0, ""),
        ("Rm", "-m *a* za\\t A ba ^a%%\n", 0, ""),
        ("RN", "-N za\\t A ba ^a%%\n", 0, ""),
        ("Ro", "-o za\\t A ba ^a%%\n", 0, ""),
        ("RO", "-O za\\t A ba ^a%%\n", 0, ""),
        ("Rp", "-p za\\t A ba ^a%%\n", 0, ""),
        ("RP", "-P za\\t A ba ^a%%\n", 0, ""),
        ("Rr", "-r za\\t A ba ^a%%\n", 0, ""),
        ("Rs", "-s za\\t A ba ^a%%\n", 0, ""),
        ("RS", "-S za\\t A ba ^a%%\n", 0, ""),
        ("Ru", "-u 1 za\\t A ba ^a%%\n", 0, ""),
        ("Rv", "-v result za\\t A ba ^a%%\n<>\n", 0, ""),
        ("Rx", "-x 4 za\\t A ba ^a%%\n", 0, ""),
        ("RX", "-X 4 za\\t A ba ^a%%\n", 0, ""),
        ("Rz", "-z za\\t A ba ^a%%\n", 0, ""),
        ("Rf", "-f <%s> za\\t A ba ^a%%\n", 0, ""),
        ("sS sv sz Ss Sv Sz vs vS vz zs zS zv", "", 1, "zsh:print:1: only one of -s, -S, -v, or -z allowed\n"),
        ("vX Xv", "<za   A ba ^a%%>\n", 0, ""),
        ("vf fv", "<<za\\t><A><ba><^a%%>>\n", 0, ""),
    ];
    for &(pairs, out, status, err) in groups {
        for flags in pairs.split_ascii_whitespace() {
            let mut cmd = String::from("COLUMNS=80; print");
            for flag in flags.chars() {
                cmd.push_str(" -");
                cmd.push(flag);
                cmd.push_str(match flag {
                    'C' => " 2",
                    'u' => " 1",
                    'v' => " result",
                    'x' | 'X' => " 4",
                    'f' => " '<%s>'",
                    _ => "",
                });
            }
            if flags.contains('m') {
                cmd.push_str(" '*a*'");
            }
            cmd.push_str(r" 'za\t' 'A' 'ba' '^a%%'");
            if flags.contains('v') {
                cmd.push_str(r#" && print -r -- "<$result>""#);
            }
            check(&cmd, out.as_bytes(), status, err);
        }
    }
}

#[test]
fn conversions() {
    #[rustfmt::skip]
    let cases: &[(&str, &[u8], i32, &str)] = &[
        ("printf '<%+08.2d>' 0 7 -3 12.5", b"<     +00><     +07><     -03><     +12>", 0, ""),
        ("printf '<%*.*d>' 7 2 0 7 -3 12.5", b"<     00><     12>", 0, ""),
        ("printf '<%3$*1$.*2$d>' 7 2 0 7 -3 12.5", b"<     00><     12>", 0, ""),
        ("printf '<%3$*1$.*2$i>' 7 2 0 7 -3 12.5", b"<     00><     12>", 0, ""),
        ("printf '<%*.*u>' 7 2 0 7 -3 12.5", b"<     00><     12>", 0, ""),
        ("printf '<%3$*1$.*2$u>' 7 2 0 7 -3 12.5", b"<     00><     12>", 0, ""),
        ("printf '<%#8.0o>' 0 7 -3 12.5", b"<       0><      07><01777777777777777777775><     014>", 0, ""),
        ("printf '<%3$*1$.*2$o>' 7 2 0 7 -3 12.5", b"<     00><     14>", 0, ""),
        ("printf '<% .1x>' 0 7 -3 12.5", b"<0><7><fffffffffffffffd><c>", 0, ""),
        ("printf '<%3$*1$.*2$x>' 7 2 0 7 -3 12.5", b"<     00><      c>", 0, ""),
        ("printf '<%#012X>' 0 7 -3 12.5", b"<000000000000><0X0000000007><0XFFFFFFFFFFFFFFFD><0X000000000C>", 0, ""),
        ("printf '<%3$*1$.*2$X>' 7 2 0 7 -3 12.5", b"<     00><      C>", 0, ""),
        ("printf '<%+08.2f>' 0 7 -3 12.5", b"<+0000.00><+0007.00><-0003.00><+0012.50>", 0, ""),
        ("printf '<%#8.0f>' 0 7 -3 12.5", b"<      0.><      7.><     -3.><     12.>", 0, ""),
        ("printf '<%*.*f>' 7 2 0 7 -3 12.5", b"<   0.00><12.500000>", 0, ""),
        ("printf '<%3$*1$.*2$f>' 7 2 0 7 -3 12.5", b"<   0.00><12.500000>", 0, ""),
        ("printf '<%F>' 0 7 -3 12.5", b"<", 1, "zsh:printf:1: %F: invalid directive\n"),
        ("printf '<%+08.2F>' 0 7 -3 12.5", b"<", 1, "zsh:printf:1: %+08.2F: invalid directive\n"),
        ("printf '<%#8.0F>' 0 7 -3 12.5", b"<", 1, "zsh:printf:1: %#8.0F: invalid directive\n"),
        ("printf '<%-6.3F>' 0 7 -3 12.5", b"<", 1, "zsh:printf:1: %-6.3F: invalid directive\n"),
        ("printf '<% .1F>' 0 7 -3 12.5", b"<", 1, "zsh:printf:1: % .1F: invalid directive\n"),
        ("printf '<%#012F>' 0 7 -3 12.5", b"<", 1, "zsh:printf:1: %#012F: invalid directive\n"),
        ("printf '<%*.*F>' 7 2 0 7 -3 12.5", b"<", 1, "zsh:printf:1: %*.*F: invalid directive\n"),
        ("printf '<%3$*1$.*2$F>' 7 2 0 7 -3 12.5", b"<", 1, "zsh:printf:1: %3$*1$.*2$F: invalid directive\n"),
        ("printf '<%#8.0e>' 0 7 -3 12.5", b"<  0.e+00><  7.e+00>< -3.e+00><  1.e+01>", 0, ""),
        ("printf '<%#012e>' 0 7 -3 12.5", b"<0.000000e+00><7.000000e+00><-3.000000e+00><1.250000e+01>", 0, ""),
        ("printf '<%3$*1$.*2$e>' 7 2 0 7 -3 12.5", b"<0.00e+00><1.250000e+01>", 0, ""),
        ("printf '<%#8.0E>' 0 7 -3 12.5", b"<  0.E+00><  7.E+00>< -3.E+00><  1.E+01>", 0, ""),
        ("printf '<%3$*1$.*2$E>' 7 2 0 7 -3 12.5", b"<0.00E+00><1.250000E+01>", 0, ""),
        ("printf '<%+08.2g>' 0 7 -3 12.5", b"<+0000000><+0000007><-0000003><+0000012>", 0, ""),
        ("printf '<%#8.0g>' 0 7 -3 12.5", b"<      0.><      7.><     -3.><  1.e+01>", 0, ""),
        ("printf '<%3$*1$.*2$g>' 7 2 0 7 -3 12.5", b"<      0><   12.5>", 0, ""),
        ("printf '<%+08.2G>' 0 7 -3 12.5", b"<+0000000><+0000007><-0000003><+0000012>", 0, ""),
        ("printf '<%#8.0G>' 0 7 -3 12.5", b"<      0.><      7.><     -3.><  1.E+01>", 0, ""),
        ("printf '<%3$*1$.*2$G>' 7 2 0 7 -3 12.5", b"<      0><   12.5>", 0, ""),
        ("printf '<%+08.2a>' 0 7 -3 12.5", b"<", 1, "zsh:printf:1: %+08.2a: invalid directive\n"),
        ("printf '<%#8.0a>' 0 7 -3 12.5", b"<", 1, "zsh:printf:1: %#8.0a: invalid directive\n"),
        ("printf '<%-6.3a>' 0 7 -3 12.5", b"<", 1, "zsh:printf:1: %-6.3a: invalid directive\n"),
        ("printf '<% .1a>' 0 7 -3 12.5", b"<", 1, "zsh:printf:1: % .1a: invalid directive\n"),
        ("printf '<%#012a>' 0 7 -3 12.5", b"<", 1, "zsh:printf:1: %#012a: invalid directive\n"),
        ("printf '<%*.*a>' 7 2 0 7 -3 12.5", b"<", 1, "zsh:printf:1: %*.*a: invalid directive\n"),
        ("printf '<%3$*1$.*2$a>' 7 2 0 7 -3 12.5", b"<", 1, "zsh:printf:1: %3$*1$.*2$a: invalid directive\n"),
        ("printf '<%+08.2A>' 0 7 -3 12.5", b"<", 1, "zsh:printf:1: %+08.2A: invalid directive\n"),
        ("printf '<%#8.0A>' 0 7 -3 12.5", b"<", 1, "zsh:printf:1: %#8.0A: invalid directive\n"),
        ("printf '<%-6.3A>' 0 7 -3 12.5", b"<", 1, "zsh:printf:1: %-6.3A: invalid directive\n"),
        ("printf '<% .1A>' 0 7 -3 12.5", b"<", 1, "zsh:printf:1: % .1A: invalid directive\n"),
        ("printf '<%#012A>' 0 7 -3 12.5", b"<", 1, "zsh:printf:1: %#012A: invalid directive\n"),
        ("printf '<%*.*A>' 7 2 0 7 -3 12.5", b"<", 1, "zsh:printf:1: %*.*A: invalid directive\n"),
        ("printf '<%3$*1$.*2$A>' 7 2 0 7 -3 12.5", b"<", 1, "zsh:printf:1: %3$*1$.*2$A: invalid directive\n"),
        ("printf '<%*.*b>' 7 2 'é x'", "<     é >".as_bytes(), 0, ""),
        ("printf '<%3$*1$.*2$b>' 7 2 'é x'", "<     é >".as_bytes(), 0, ""),
        ("printf '<%*.*c>' 7 2 'é x'", b"<      \xc3>", 0, ""),
        ("printf '<%3$*1$.*2$c>' 7 2 'é x'", b"<      \xc3>", 0, ""),
        ("printf '<%3$*1$.*2$s>' 7 2 'é x'", "<     é >".as_bytes(), 0, ""),
        ("printf '<%#012q>' 'é x' '界z'", "<       é\\ x><        界z>".as_bytes(), 0, ""),
        ("printf '<%3$*1$.*2$q>' 7 2 'é x'", "<     é>".as_bytes(), 0, ""),
    ];
    for &(script, out, status, err) in cases {
        check(script, out, status, err);
    }
}

#[test]
fn numbers() {
    #[rustfmt::skip]
    let cases: &[(&str, &[u8], i32, &str)] = &[
        ("printf '<%d>' foo", b"<0>", 0, ""),
        ("printf '<%d>' 12foo", b"<0>", 1, "zsh:1: bad math expression: operator expected at `foo'\n"),
        ("printf '<%u>' 3.5", b"<3>", 0, ""),
        ("printf '<%d>' 1+", b"<0>", 1, "zsh:1: bad math expression: operand expected at end of string\n"),
        ("printf '<%f>' 1/0", b"<0.000000>", 1, "zsh:1: division by zero\n"),
        ("printf '<%d>' 1+2", b"<3>", 0, ""),
        ("printf '<%d>' 010", b"<10>", 0, ""),
        ("printf '<%u>' '2#101'", b"<5>", 0, ""),
        ("printf '<%d>' \"'é\"", b"<233>", 0, ""),
        ("printf '<%u>' \"'é\"", b"<233>", 0, ""),
        ("printf '<%f>' \"'é\"", b"<233.000000>", 0, ""),
        ("printf '<%d>' 9223372036854775808", b"<922337203685477580>", 0, "zsh:1: number truncated after 18 digits: 9223372036854775808\n"),
        ("printf '<%f>' 9223372036854775808", b"<9223372036854775808.000000>", 0, ""),
        ("printf '<%d>' 18446744073709551615", b"<1844674407370955161>", 0, "zsh:1: number truncated after 19 digits: 18446744073709551615\n"),
        ("printf '<%u>' 18446744073709551615", b"<18446744073709551615>", 0, ""),
        ("printf '<%d>' 18446744073709551616", b"<1844674407370955161>", 0, "zsh:1: number truncated after 19 digits: 18446744073709551616\n"),
        ("printf '<%u>' 18446744073709551616", b"<1844674407370955161>", 0, "zsh:1: number truncated after 19 digits: 18446744073709551616\n"),
        ("printf '<%d>' -9223372036854775809", b"<-922337203685477580>", 0, "zsh:1: number truncated after 18 digits: 9223372036854775809\n"),
        ("printf '<%u>' -9223372036854775809", b"<17524406870024074036>", 0, "zsh:1: number truncated after 18 digits: 9223372036854775809\n"),
        ("printf '<%d>' 1e100", b"<-9223372036854775808>", 0, ""),
        ("printf '<%u>' 1e100", b"<9223372036854775808>", 0, ""),
        ("printf '<%u>' -0", b"<0>", 0, ""),
        ("printf '<%d>' nan", b"<-9223372036854775808>", 0, ""),
        ("printf '<%u>' nan", b"<9223372036854775808>", 0, ""),
        ("printf '<%d>' inf", b"<-9223372036854775808>", 0, ""),
        ("printf '<%u>' inf", b"<9223372036854775808>", 0, ""),
        ("printf '<%d>' 0xFFFFFFFFFFFFFFFF", b"<1152921504606846975>", 0, "zsh:1: number truncated after 15 digits: FFFFFFFFFFFFFFFF\n"),
        ("printf '<%u>' 0xFFFFFFFFFFFFFFFF", b"<18446744073709551615>", 0, ""),
        ("printf '<%f>' 0xFFFFFFFFFFFFFFFF", b"<18446744073709551616.000000>", 0, ""),
        ("printf '<%d>' 999999999999999999999999999", b"<-8446744073709551617>", 0, "zsh:1: number truncated after 19 digits: 999999999999999999999999999\n"),
        ("printf '<%u>' 999999999999999999999999999", b"<9999999999999999999>", 0, "zsh:1: number truncated after 19 digits: 999999999999999999999999999\n"),
    ];
    for &(script, out, status, err) in cases {
        check(script, out, status, err);
    }
}

#[test]
fn escapes() {
    #[rustfmt::skip]
    let cases: &[(&str, &[u8], i32, &str)] = &[
        ("print '\\0101\\101\\0x\\777'", b"\x081A\x00x\xff\n", 0, ""),
        ("print -b '\\0101\\101\\0x\\777'", b"\x081A\x00x\xff\n", 0, ""),
        ("printf \"<%b>\" '\\0101\\101\\0x\\777'", b"<A\\101\x00\\777>", 0, ""),
        ("print -b '\\u03b1\\U0001f642'", "α🙂\n".as_bytes(), 0, ""),
        ("print -b '\\q\\E\\e\\z'", b"q\x1b\x1bz\n", 0, ""),
        ("printf '\\q\\E\\e\\z'", b"\\q\\E\x1b\\z", 0, ""),
        ("print -b '\\x41\\x414'", b"AA4\n", 0, ""),
        ("printf \"<%b>\" '\\x41\\x414'", b"<AA4>", 0, ""),
        ("print -b '\\x'", b"\x00\n", 0, ""),
        ("print '\\u'", b"\x00\n", 0, ""),
        ("print -b '\\u'", b"\x00\n", 0, ""),
        ("print -b '\\cnext'", b"cnext\n", 0, ""),
        ("print -b '\\C-a\\M-b^D'", b"\x01\xe2\x04\n", 0, ""),
        ("printf '\\C-a\\M-b^D'", b"\\C-a\\M-b^D", 0, ""),
        ("print -b 'a\\0b'", b"a\x00b\n", 0, ""),
        ("printf \"<%b>\" 'a\\0b'", b"<a\x00b>", 0, ""),
        ("print -b '\\045s'", b"%s\n", 0, ""),
        ("print '\\u12'", b"\x12\n", 0, ""),
        ("print -b '\\u12'", b"\x12\n", 0, ""),
        ("print -b '\\uZZZZ'", b"\x00ZZZZ\n", 0, ""),
    ];
    for &(script, out, status, err) in cases {
        check(script, out, status, err);
    }
}

#[test]
fn format_and_destination_edges() {
    #[rustfmt::skip]
    let cases: &[(&str, &[u8], i32, &str)] = &[
        ("print -R -n -r -- x", b"-r -- x", 0, ""),
        ("print -R -n x", b"x", 0, ""),
        ("print -R -- x", b"-- x\n", 0, ""),
        ("print -rn -R -X 3 x", b"-X 3 x", 0, ""),
        ("print -m 'b*' a", b"\n", 0, ""),
        ("print -m", b"", 1, "zsh:print:1: no pattern specified\n"),
        ("print -m '[' a", b"", 1, "zsh:print:1: bad pattern: [\n"),
        ("print -C0 x", b"", 1, "zsh:print:1: invalid number of columns: 0\n"),
        ("print -Cfoo", b"", 1, "zsh:print:1: number expected after -C: foo\n"),
        ("print -x0 x", b"", 1, "zsh:print:1: positive integer expected after -x: 0\n"),
        ("print -Xbad x", b"", 1, "zsh:print:1: positive integer expected after -x: bad\n"),
        ("print -u 9 x", b"", 1, "zsh:print:1: bad file number: 9\n"),
        ("print -u 3 x 3>&-", b"", 1, "zsh:print:1: bad file number: 3\n"),
        ("print -u1 x >&-", b"", 1, "zsh:print:1: bad file number: 1\n"),
        ("print x >&-", b"", 0, ""),
        ("printf x >&-", b"", 0, ""),
        ("exec >&-; print x", b"", 0, "zsh:1: write error: Bad file descriptor\n"),
        ("exec >&-; printf x", b"", 0, "zsh:1: write error: Bad file descriptor\n"),
        ("print -S 'print x'", b"", 0, ""),
        ("print -S", b"", 0, ""),
        ("print -S a b", b"", 1, "zsh:print:1: option -S takes a single argument\n"),
        ("print -s a b; fc -ln -1", b"a b\n", 0, ""),
        ("print -S 'print a b'; fc -ln -1", b"print a b\n", 0, ""),
        ("print -N", b"\x00", 0, ""),
        ("print -nN 'a\\c' b", b"a", 0, ""),
        ("print -N -v x a b; print -r -- \"<$x>\"", b"<a\x00b>\n", 0, ""),
        ("print -v x -l a b; print -r -- \"<$x>\"", b"<a\nb\n>\n", 0, ""),
        ("print -P -C2 '%%' '%?' '界' 'é'", "%  界\n0  é\n".as_bytes(), 0, ""),
        ("COLUMNS=9; print -c '界' 'abc' é d", "界   é\nabc  d\n".as_bytes(), 0, ""),
        ("print -C2 a longer x", b"a       x\nlonger\n", 0, ""),
        ("print -aC2 a longer x", b"a  longer\nx  \n", 0, ""),
        ("print -f '%s:%s|' a b c", b"a:b|c:|", 0, ""),
        ("print -Rf '%s' a b", b"ab", 0, ""),
        ("print -f '%d' 12foo", b"0", 1, "zsh:1: bad math expression: operator expected at `foo'\n"),
        ("print -f 'bad%Q'", b"bad", 1, "zsh:print:1: %Q: invalid directive\n"),
        ("printf '%s%n:%s%n' 界 x a y; print \" $x $y\"", "界:a 3 5\n".as_bytes(), 0, ""),
        ("printf '%s%n' a x bb y; print \" $x $y\"", b"abb 1 2\n", 0, ""),
        ("printf '%n'", b"", 0, ""),
        ("eval \"printf %n '[0]'\"", b"", 1, "(eval):1: not an identifier: [0]\n"),
        ("eval 'printf %n bad-key'; print $?", b"1\n", 0, "(eval):1: not an identifier: bad-key\n"),
        ("printf '%n' '2x'", b"", 0, "zsh:1: not an identifier: 2x\n"),
        ("printf '%3n' xx; print $xx", b"0\n", 0, ""),
        ("printf '%n' a; typeset -p a", b"typeset -i a=0\n", 0, ""),
        ("printf '<%2$s:%s>' a b c d", b"<b:a><d:c>", 0, ""),
        ("printf '<%2$s:%s:%s>' a b c d", b"<b:a:b><d:c:d>", 0, ""),
        ("printf '<%*2$s>' a 3 b 4", b"<  b><", 1, "zsh:printf:1: 2: argument specifier out of range\n"),
        ("printf '<%2$*s>' 4 a 3 b", b"<   a><  b>", 0, ""),
        ("printf '<%*.*s>' -6 -2 abc", b"<abc   >", 0, ""),
        ("printf '<%*d>' foo 5", b"<5>", 0, ""),
        ("printf '<%*d>' 2x 5", b"<5>", 1, "zsh:1: bad math expression: operator expected at `x'\n"),
        ("printf '<%2$s>' a b c", b"<b><", 1, "zsh:printf:1: 2: argument specifier out of range\n"),
        ("printf '<%0$s>' a", b"<", 1, "zsh:printf:1: %0$: invalid directive\n"),
        ("printf '<%5%>' a", b"<", 1, "zsh:printf:1: %5%: invalid directive\n"),
        ("printf '%#o|%#.0o|%#.3o' 0 0 7", b"0|0|007", 0, ""),
        ("printf '%#.0f %#.0e %#.1g' 2 3 4", b"2. 3.e+00 4.", 0, ""),
        ("printf '%a %A' 1.5 4", b"", 1, "zsh:printf:1: %a: invalid directive\n"),
        ("printf '%q|' 'a b' '' 'é' '界' 'a=b' '#abc'", "a\\ b|''|é|界|a=b|\\#abc|".as_bytes(), 0, ""),
        ("printf '%.2q' 界", b"\xe7\x95", 0, ""),
        ("printf '%bX' 'a\\cb' 'x'", b"a", 0, ""),
        ("printf '%bX' 'a\\0b'", b"a\x00bX", 0, ""),
        ("printf 'a\\cb%s' X", b"a", 0, ""),
        ("printf '%.1s' 'é'", b"e", 0, ""),
        ("printf 'abc%'", b"abc", 1, "zsh:printf:1: %: invalid directive\n"),
        ("printf 'abc%3.'", b"abc", 1, "zsh:printf:1: %3.: invalid directive\n"),
        ("printf 'abc%*' 5", b"abc", 1, "zsh:printf:1: %*: invalid directive\n"),
        ("printf 'abc%Q' foo", b"abc", 1, "zsh:printf:1: %Q: invalid directive\n"),
        ("printf 'abc%ld' 9", b"abc9", 0, ""),
        ("printf 'abc%p' 9", b"abc", 1, "zsh:printf:1: %p: invalid directive\n"),
        ("printf 'abc%Z' foo", b"abc", 1, "zsh:printf:1: %Z: invalid directive\n"),
        ("printf", b"", 1, "zsh:printf:1: not enough arguments\n"),
        ("printf -v", b"", 1, "zsh:printf:1: argument expected: -v\n"),
        ("printf -v x 'abc%Q'; print \"<$x>\"", b"<>\n", 0, "zsh:printf:1: %Q: invalid directive\n"),
        ("printf '%s|%q|%d|%c'", b"||0|\x00", 0, ""),
        ("print -b '^a\\C-b\\c'", b"\x01\x02c\n", 0, ""),
        ("print -b -f '^a%s' x y", b"\x01x\x01y", 0, ""),
        ("print -f '%s' -R a b", b"ab", 0, ""),
        ("print -X4 'a\\tb' '\\tc'", b"a   b   c\n", 0, ""),
        ("print -x4 'a\\tb' '\\tc'", b"a\tb   c\n", 0, ""),
    ];
    for &(script, out, status, err) in cases {
        check(script, out, status, err);
    }
}

#[test]
fn option_and_numeric_boundaries() {
    #[rustfmt::skip]
    let cases: &[(&str, &[u8], i32, &str)] = &[
        ("print -R -e 'a\\n'", b"a\n\n", 0, ""),
        ("print -u", b"", 1, "zsh:print:1: argument expected: -u\n"),
        ("print -u p hi", b"", 1, "zsh:print:1: -p: no coprocess\n"),
        ("print -C", b"", 1, "zsh:print:1: argument expected: -C\n"),
        ("print -x", b"", 1, "zsh:print:1: argument expected: -x\n"),
        ("print -X", b"", 1, "zsh:print:1: argument expected: -X\n"),
        ("print -k foo", b"", 1, "zsh:print:1: bad option: -k\n"),
        ("print -S -f '<%s>' a b", b"<a><b>", 0, ""),
        ("printf '%b|' 'a\\0b' 'a\\0bc' 'a\\00bc' 'a\\000bc' 'a\\0000bc' 'a\\0x' '\\0\\0' '\\x00b'", b"a\x00b|a\x00bc|a\x00bc|a\x00bc|a\x00bc|a\x00|\x00\x00|\x00b|", 0, ""),
        ("printf '%+10E' inf nan -inf", b"infnan-inf", 0, ""),
        ("printf '%d|' -9223372036854775808 9223372036854775807 9999999999999999999 18446744073709551614 99999999999999999999", b"-922337203685477580|9223372036854775807|999999999999999999|1844674407370955161|-8446744073709551617|", 0, "zsh:1: number truncated after 18 digits: 9223372036854775808\nzsh:1: number truncated after 18 digits: 9999999999999999999\nzsh:1: number truncated after 19 digits: 18446744073709551614\nzsh:1: number truncated after 19 digits: 99999999999999999999\n"),
        ("printf '%u|' -9223372036854775808 9223372036854775807 9999999999999999999 18446744073709551614 99999999999999999999", b"17524406870024074036|9223372036854775807|9999999999999999999|18446744073709551614|9999999999999999999|", 0, "zsh:1: number truncated after 18 digits: 9223372036854775808\nzsh:1: number truncated after 19 digits: 99999999999999999999\n"),
        ("printf '%d|' 0xffffffffffffffff 0x8000000000000000 1_000_000_000_000_000_000_000", b"1152921504606846975|576460752303423488|-8446744073709551616|", 0, "zsh:1: number truncated after 15 digits: ffffffffffffffff\nzsh:1: number truncated after 15 digits: 8000000000000000\nzsh:1: number truncated after 27 digits: 1_000_000_000_000_000_000_000\n"),
        ("printf '%d|' 1e400 -1e400 123abc 0xg", b"-9223372036854775808|-9223372036854775808|0|0|", 1, "zsh:1: bad math expression: operator expected at `abc'\nzsh:1: bad math expression: operator expected at `g'\n"),
        ("printf '%s%n' abc a; typeset -p a", b"abctypeset -i a=3\n", 0, ""),
        ("print -b -f '%b' '^c\\c'", b"\x03c", 0, ""),
        ("print -R -ne 'a\\tb'", b"a\tb", 0, ""),
        ("printf '%b' 'á\\0x後'", "á\x00後".as_bytes(), 0, ""),
        ("printf '%#g' 123456", b"123456.", 0, ""),
        ("printf 'abc%02.3Q' foo", b"abc", 1, "zsh:printf:1: %02.3Q: invalid directive\n"),
        ("print -f '%2$s' a", b"", 1, "zsh:print:1: 2: argument specifier out of range\n"),
        ("print -C0 -f '%s' x", b"", 1, "zsh:print:1: invalid number of columns: 0\n"),
        ("printf '%d' 123456789012345678901234567890", b"-1363962815083169260", 0, "zsh:1: number truncated after 22 digits: 123456789012345678901234567890\n"),
        ("print -m'[0-9]' one 2 three 4", b"", 1, "zsh:print:1: bad option: -[\n"),
        ("Infinity=4; printf '%.1f %F %g %E %.1f' Infinity nan NaN -inf -0.0", b"inf ", 1, "zsh:printf:1: %F: invalid directive\n"),
        ("COLUMNS=80; print -c a bb c", b"a   bb  c\n", 0, ""),
        ("print -b '\\q\\c\\z'", b"qcz\n", 0, ""),
        ("print -m -o 'a*' az ab cz", b"ab az\n", 0, ""),
        ("print -m -p", b"", 1, "zsh:print:1: no pattern specified\n"),
        ("print -u BAD -z x", b"", 1, "zsh:print:1: -p or -u not allowed with -s, -S, -v, or -z\n"),
        ("printf '%n' 'bad-key'; print $?", b"", 0, "zsh:1: not an identifier: bad-key\n"),
        ("printf '%n' ''; print $?", b"", 0, "zsh:1: not an identifier: \n"),
        ("printf '%b' '\\0x41'", b"A", 0, ""),
        ("printf '%b' '\\0xG'", b"\x00G", 0, ""),
        ("printf '%*d' 1+ 9", b"9", 1, "zsh:1: bad math expression: operand expected at end of string\n"),
        ("printf '%s%n' é x; typeset -p x", "étypeset -i x=2\n".as_bytes(), 0, ""),
        ("print -b -f '\\045s' a b", b"ab", 0, ""),
        ("print -R -en '\\101\\0101'", b"\\101A", 0, ""),
        ("print -R -r x", b"-r x\n", 0, ""),
        ("print -R -e -- x", b"-- x\n", 0, ""),
        ("print -R -e -x x", b"-x x\n", 0, ""),
        ("printf '%.1f %g %E %.1f' Infinity NaN -inf -0.0", b"inf nan -inf -0.0", 0, ""),
    ];
    for &(script, out, status, err) in cases {
        check(script, out, status, err);
    }
}

#[test]
fn prompts_captures_and_quoting() {
    #[rustfmt::skip]
    let cases: &[(&str, &[u8], i32, &str)] = &[
        ("COLUMNS=9; print -acP '%%' '%?' '界' 'é'", "%   0\n界  é\n".as_bytes(), 0, ""),
        ("COLUMNS=12; print -cP '%%x' '%?' 'é' '界界' 'x'", "%x    界界\n0     x\né\n".as_bytes(), 0, ""),
        ("print -P -C2 '%(?.yes.no)' '%%' '界' 'é'", "yes  界\n%    é\n".as_bytes(), 0, ""),
        ("print -aC2 -P '%(?.界.x)' '%%' '%?' 'é'", "界  %\n0   é\n".as_bytes(), 0, ""),
        ("print -Pf '<%s>' '%%' '%?' '%(?.y.n)'", b"<%><0><y>", 0, ""),
        ("HOME=project; print -D -- \"$HOME\" \"$HOME/foo\"", b"~ ~/foo\n", 0, ""),
        ("print -P -C2 '%2>>abcdef%>>' x y z", b"ab  y\nx   z\n", 0, ""),
        ("print -b '^?' '\\C-?' '^@' '\\M-^a'", b"\x7f \x7f \x00 \x81\n", 0, ""),
        ("print -R -e 'a\\cb'", b"a", 0, ""),
        ("print -Re 'a\\t'", b"", 1, "zsh:print:1: bad option: -e\n"),
        ("print -R -ne 'a\\t' -l b", b"a\t -l b", 0, ""),
        ("print -S 'one two' ; fc -ln -1", b"one two\n", 0, ""),
        ("print -z -l a b; read -zr line; print -r -- \"<$line>\"", b"<a b>\n", 0, ""),
        ("print -f 'x%Q' -z a", b"", 1, "zsh:print:1: %Q: invalid directive\n"),
        ("print -f 'x%Q' -s a", b"", 1, "zsh:print:1: %Q: invalid directive\n"),
        ("print -f 'x%Q' -v a", b"", 1, "zsh:print:1: %Q: invalid directive\n"),
        ("printf 'x%Q' >&-", b"", 1, "zsh:printf:1: %Q: invalid directive\n"),
        ("printf '%d' 2x >&-", b"", 1, "zsh:1: bad math expression: operator expected at `x'\n"),
        ("printf '%nX' 'bad-name'; print end", b"X", 0, "zsh:1: not an identifier: bad-name\n"),
        ("printf '%+8.3b' '界a\\cb'", "      界a".as_bytes(), 0, ""),
        ("printf '%*.*d' 7 2x 4", b"      4", 1, "zsh:1: bad math expression: operator expected at `x'\n"),
        ("printf '%*s' 3x abc", b"abc", 1, "zsh:1: bad math expression: operator expected at `x'\n"),
        ("printf '%3$*2$.*1$s' 2 5 'ééé' 1 4 abc", "   éé   a".as_bytes(), 0, ""),
        ("printf '%2$s:%1$s' a b c d", b"b:ad:c", 0, ""),
        ("printf '%s%n|%n' 'aé' f g; typeset -p f g", "aé|typeset -i f=3\ntypeset -i g=4\n".as_bytes(), 0, ""),
        ("printf '%n' n; printf '%d' $n", b"0", 0, ""),
        ("printf '%d' 16#ffffffffffffffff", b"1152921504606846975", 0, "zsh:1: number truncated after 15 digits: ffffffffffffffff\n"),
        ("printf '%u' 16#ffffffffffffffff", b"1152921504606846975", 0, "zsh:1: number truncated after 15 digits: ffffffffffffffff\n"),
        ("printf '%d' 0x8000000000000001", b"576460752303423488", 0, "zsh:1: number truncated after 15 digits: 8000000000000001\n"),
        ("printf '%d' 18446744073709551617", b"1844674407370955161", 0, "zsh:1: number truncated after 19 digits: 18446744073709551617\n"),
        ("printf '%d' '+9223372036854775808'", b"922337203685477580", 0, "zsh:1: number truncated after 18 digits: 9223372036854775808\n"),
        ("printf '%8.3f' 1.23e400 nan -Inf", b"infnan-inf", 0, ""),
        ("printf '%q' $'a\\nb'", b"a$'\\n'b", 0, ""),
        ("printf '%b' 'a\\U0001F680\\u0301'", "a🚀́".as_bytes(), 0, ""),
        ("printf '%.1c' 界", b"\xe7", 0, ""),
        ("printf '%q' 'a=b' 'abc#def' 'a~b'", b"a=babc\\#defa~b", 0, ""),
        ("printf '%s<%+03.2' hello", b"hello<", 1, "zsh:printf:1: %+03.2: invalid directive\n"),
        ("printf '%hd %ld %Ld' 1 2 3", b"1 2 3", 0, ""),
        ("printf '%2$*1$d' 4 7 6 8", b"   7     8", 0, ""),
        ("printf '%x %u' -12 -1", b"fffffffffffffff4 18446744073709551615", 0, ""),
        ("printf '%*d' 4", b"   0", 0, ""),
        ("printf '%b\\n' 'a\\c' x", b"a", 0, ""),
        ("printf '%s' a b 1>&-", b"", 0, ""),
        ("print -u2 foo 2>&-", b"", 1, ""),
        ("printf -v foo '%n' bar; typeset -p bar foo", b"typeset -i bar=0\ntypeset foo=''\n", 0, ""),
        ("print -m -l '*' 'a\\t' 'b'", b"a\t\nb\n", 0, ""),
        ("printf '<%q>' 'a#b' 'a^b' 'a~b' '=a=b' '^a' 'a!b' 'a&b' 'a`b'", b"<a\\#b><a\\^b><a~b><\\=a=b><\\^a><a!b><a\\&b><a\\`b>", 0, ""),
        ("printf '%q' $'a\\tb\\nc'", b"a$'\\t'b$'\\n'c", 0, ""),
        ("printf '%q' $'a\\0b'", b"a$'\\0'b", 0, ""),
        ("printf '%q' $'a\\x01b'", b"a$'\\001'b", 0, ""),
        ("printf '%q' $'a\\eb'", b"a$'\\033'b", 0, ""),
        ("printf '%q' 'a~b'", b"a~b", 0, ""),
        ("setopt extendedglob; printf '%q' 'a~b'", b"a\\~b", 0, ""),
        ("printf '%q' 'a#b'", b"a\\#b", 0, ""),
        ("printf '%q' 'a^b'", b"a\\^b", 0, ""),
        ("print -R -e -n '\\0101'", b"A", 0, ""),
        ("print -R -en '\\0x41'", b"A", 0, ""),
        ("print -b -R -e '\\c'", b"c\n", 0, ""),
        ("exec >&-; printf 'x%Q'", b"", 1, "zsh:printf:1: %Q: invalid directive\nzsh:1: write error: Bad file descriptor\n"),
        ("printf '%d' 16#ff", b"255", 0, ""),
        ("printf '%d' 2#2", b"0", 1, "zsh:1: bad math expression: operator expected at `2'\n"),
    ];
    for &(script, out, status, err) in cases {
        check(script, out, status, err);
    }
}

#[cfg(windows)]
#[test]
fn abbreviate_native_home_before_decoding_escapes() {
    check(
        r#"HOME='project\Unit'; print -D "$HOME" "$HOME/file" 'a\tb'"#,
        b"~ ~/file a\tb\n",
        0,
        "",
    );
}
