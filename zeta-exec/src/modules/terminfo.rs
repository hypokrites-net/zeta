// The zsh/terminfo view of a terminal: compiled entries as term(5) lays them
// out, and one built-in entry where the host has no terminfo database.
use super::*;

/// Capability names in the order of a compiled entry (term(5), X/Open Curses).
const BOOLEANS: &str = "\
    bw am xsb xhp xenl eo gn hc km hs in da db mir msgr os eslok xt hz ul xon nxon mc5i chts \
    nrrmc npc ndscr ccc bce hls xhpa crxm daisy xvpa sam cpix lpix OTbs OTns OTnc OTMT OTNL \
    OTpt OTxr";

/// The numeric capabilities, in the same way.
const NUMBERS: &str = "\
    cols it lines lm xmc pb vt wsl nlab lh lw ma wnum colors pairs ncv bufsz spinv spinh \
    maddr mjump mcs mls npins orc orl orhi orvi cps widcs btns bitwin bitype OTug OTdC OTdN \
    OTdB OTdT OTkn";

/// The string capabilities, in the same way.
const STRINGS: &str = "\
    cbt bel cr csr tbc clear el ed hpa cmdch cup cud1 home civis cub1 mrcup cnorm cuf1 ll \
    cuu1 cvvis dch1 dl1 dsl hd smacs blink bold smcup smdc dim smir invis prot rev smso smul \
    ech rmacs sgr0 rmcup rmdc rmir rmso rmul flash ff fsl is1 is2 is3 if ich1 il1 ip kbs \
    ktbc kclr kctab kdch1 kdl1 kcud1 krmir kel ked kf0 kf1 kf10 kf2 kf3 kf4 kf5 kf6 kf7 kf8 \
    kf9 khome kich1 kil1 kcub1 kll knp kpp kcuf1 kind kri khts kcuu1 rmkx smkx lf0 lf1 lf10 \
    lf2 lf3 lf4 lf5 lf6 lf7 lf8 lf9 rmm smm nel pad dch dl cud ich indn il cub cuf rin cuu \
    pfkey pfloc pfx mc0 mc4 mc5 rep rs1 rs2 rs3 rf rc vpa sc ind ri sgr hts wind ht tsl uc \
    hu iprog ka1 ka3 kb2 kc1 kc3 mc5p rmp acsc pln kcbt smxon rmxon smam rmam xonc xoffc \
    enacs smln rmln kbeg kcan kclo kcmd kcpy kcrt kend kent kext kfnd khlp kmrk kmsg kmov \
    knxt kopn kopt kprv kprt krdo kref krfr krpl krst kres ksav kspd kund kBEG kCAN kCMD \
    kCPY kCRT kDC kDL kslt kEND kEOL kEXT kFND kHLP kHOM kIC kLFT kMSG kMOV kNXT kOPT kPRV \
    kPRT kRDO kRPL kRIT kRES kSAV kSPD kUND rfi kf11 kf12 kf13 kf14 kf15 kf16 kf17 kf18 kf19 \
    kf20 kf21 kf22 kf23 kf24 kf25 kf26 kf27 kf28 kf29 kf30 kf31 kf32 kf33 kf34 kf35 kf36 \
    kf37 kf38 kf39 kf40 kf41 kf42 kf43 kf44 kf45 kf46 kf47 kf48 kf49 kf50 kf51 kf52 kf53 \
    kf54 kf55 kf56 kf57 kf58 kf59 kf60 kf61 kf62 kf63 el1 mgc smgl smgr fln sclk dclk rmclk \
    cwin wingo hup dial qdial tone pulse hook pause wait u0 u1 u2 u3 u4 u5 u6 u7 u8 u9 op oc \
    initc initp scp setf setb cpi lpi chr cvr defc swidm sdrfq sitm slm smicm snlq snrmq \
    sshm ssubm ssupm sum rwidm ritm rlm rmicm rshm rsubm rsupm rum mhpa mcud1 mcub1 mcuf1 \
    mvpa mcuu1 porder mcud mcub mcuf mcuu scs smgb smgbp smglp smgrp smgt smgtp sbim scsd \
    rbim rcsd subcs supcs docr zerom csnm kmous minfo reqmp getm setaf setab pfxl devt csin \
    s0ds s1ds s2ds s3ds smglr smgtb birep binel bicr colornm defbi endbi setcolor slines \
    dispc smpch rmpch smsc rmsc pctrm scesc scesa ehhlm elhlm elohlm erhlm ethlm evhlm sgr1 \
    slength OTi2 OTrs OTnl OTbc OTko OTma OTG2 OTG3 OTG1 OTG4 OTGR OTGL OTGU OTGD OTGH OTGV \
    OTGC meml memu box1";

/// Where `max_colors` stands in [`NUMBERS`].
const COLORS: usize = 13;

/// Capabilities under their terminfo names. A flag reads `yes` or `no`.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Entry {
    /// The standard names, which `$terminfo` lists.
    pub values: BTreeMap<Vec<u8>, Vec<u8>>,
    /// Names the entry itself defines, such as `kRIT5`: found, not listed.
    pub extended: BTreeMap<Vec<u8>, Vec<u8>>,
    /// The names among `values` that hold a string.
    strings: std::collections::BTreeSet<Vec<u8>>,
}

impl Entry {
    pub fn get(&self, name: &[u8]) -> Option<&Vec<u8>> {
        self.values.get(name).or_else(|| self.extended.get(name))
    }
    pub fn is_string(&self, name: &[u8]) -> bool {
        match self.values.contains_key(name) {
            true => self.strings.contains(name),
            false => self
                .extended
                .get(name)
                .is_some_and(|v| !matches!(v.as_slice(), b"yes" | b"no") && !is_number(v)),
        }
    }
    /// What echoti writes: a string without its padding, anything else as a line.
    pub fn output(&self, name: &[u8]) -> Option<Vec<u8>> {
        let value = self.get(name)?;
        Some(if self.is_string(name) {
            without_padding(value)
        } else {
            [value.as_slice(), b"\n"].concat()
        })
    }
    /// The string capabilities alone.
    pub fn into_strings(self) -> BTreeMap<Vec<u8>, Vec<u8>> {
        let Self {
            mut values,
            strings,
            ..
        } = self;
        values.retain(|name, _| strings.contains(name));
        values
    }
}

fn is_number(value: &[u8]) -> bool {
    !value.is_empty() && value.iter().all(u8::is_ascii_digit)
}

/// Drop the `$<5/>` delays, which a terminal emulator has no use for.
fn without_padding(mut value: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(value.len());
    while let Some((&c, rest)) = value.split_first() {
        if let Some(delay) = value.strip_prefix(b"$<")
            && let Some(end) = delay.iter().position(|&c| c == b'>')
            && end > 0
            && delay[..end]
                .iter()
                .all(|c| c.is_ascii_digit() || matches!(c, b'.' | b'*' | b'/'))
        {
            value = &delay[end + 1..];
        } else {
            out.push(c);
            value = rest;
        }
    }
    out
}

/// An argument of a parameterized capability.
#[derive(Clone, Debug)]
pub(super) enum Argument {
    Number(i32),
    Text(Vec<u8>),
}

impl Argument {
    fn number(&self) -> i32 {
        match self {
            Self::Number(n) => *n,
            Self::Text(_) => 0,
        }
    }
}

/// echoti's arguments: numbers, but text after the first one of the
/// capabilities that program a key or print.
pub(super) fn parameters(cap: &[u8], args: &[Vec<u8>]) -> Vec<Argument> {
    let text = [&b"pfkey"[..], b"pfloc", b"pfx", b"pln", b"pfxl"].contains(&cap);
    args.iter()
        .enumerate()
        .map(|(i, arg)| {
            if text && i > 0 {
                return Argument::Text(arg.clone());
            }
            // atoi: a leading decimal number, else 0.
            let arg = arg.trim_ascii_start();
            let (sign, digits) = match arg {
                [b'-', rest @ ..] => (-1, rest),
                [b'+', rest @ ..] => (1, rest),
                _ => (1, arg),
            };
            let value = digits
                .iter()
                .take_while(|c| c.is_ascii_digit())
                .fold(0i32, |n, c| {
                    n.saturating_mul(10).saturating_add(i32::from(c - b'0'))
                });
            Argument::Number(sign * value)
        })
        .collect()
}

/// Expand a parameterized string: the stack language of terminfo(5).
pub(super) fn parameterize(template: &[u8], params: &[Argument]) -> Vec<u8> {
    let mut params = params.to_vec();
    params.resize(9, Argument::Number(0));
    let mut stack = Vec::new();
    let mut variables = [0i32; 52];
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(&c) = template.get(at) {
        at += 1;
        if c != b'%' {
            out.push(c);
            continue;
        }
        let Some(&op) = template.get(at) else { break };
        at += 1;
        let mut pop = || stack.pop().unwrap_or(Argument::Number(0));
        match op {
            b'%' => out.push(b'%'),
            b'i' => {
                for param in &mut params[..2] {
                    if let Argument::Number(n) = param {
                        *n = n.wrapping_add(1);
                    }
                }
            }
            b'p' => {
                let index = template.get(at).map_or(0, |c| c.wrapping_sub(b'1'));
                at += 1;
                let value = params.get(usize::from(index)).cloned();
                stack.push(value.unwrap_or(Argument::Number(0)));
            }
            b'{' => {
                let digits = &template[at..];
                let end = digits
                    .iter()
                    .position(|&c| c == b'}')
                    .unwrap_or(digits.len());
                let value = std::str::from_utf8(&digits[..end]).ok();
                stack.push(Argument::Number(
                    value.and_then(|v| v.parse().ok()).unwrap_or(0),
                ));
                at += end + 1;
            }
            b'\'' => {
                let value = template.get(at).copied().unwrap_or(0);
                stack.push(Argument::Number(value.into()));
                at += 2;
            }
            b'P' | b'g' => {
                let slot = template.get(at).and_then(|&c| match c {
                    b'a'..=b'z' => Some(usize::from(c - b'a')),
                    b'A'..=b'Z' => Some(usize::from(c - b'A') + 26),
                    _ => None,
                });
                at += 1;
                match (op, slot) {
                    (b'P', Some(slot)) => variables[slot] = pop().number(),
                    (_, slot) => {
                        stack.push(Argument::Number(slot.map_or(0, |slot| variables[slot])));
                    }
                }
            }
            b'l' => {
                let length = match pop() {
                    Argument::Text(text) => text.len() as i32,
                    Argument::Number(_) => 0,
                };
                stack.push(Argument::Number(length));
            }
            b'c' => out.push(pop().number() as u8),
            b'!' | b'~' => {
                let n = pop().number();
                stack.push(Argument::Number(if op == b'!' {
                    i32::from(n == 0)
                } else {
                    !n
                }));
            }
            b'+' | b'-' | b'*' | b'/' | b'm' | b'&' | b'|' | b'^' | b'=' | b'<' | b'>' | b'A'
            | b'O' => {
                let b = pop().number();
                let a = pop().number();
                stack.push(Argument::Number(match op {
                    b'+' => a.wrapping_add(b),
                    b'-' => a.wrapping_sub(b),
                    b'*' => a.wrapping_mul(b),
                    b'/' => a.checked_div(b).unwrap_or(0),
                    b'm' => a.checked_rem(b).unwrap_or(0),
                    b'&' => a & b,
                    b'|' => a | b,
                    b'^' => a ^ b,
                    b'=' => i32::from(a == b),
                    b'<' => i32::from(a < b),
                    b'>' => i32::from(a > b),
                    b'A' => i32::from(a != 0 && b != 0),
                    _ => i32::from(a != 0 || b != 0),
                }));
            }
            b'?' | b';' => {}
            b't' => {
                if pop().number() == 0 {
                    at = branch_end(template, at, true);
                }
            }
            // The end of a branch that was taken.
            b'e' => at = branch_end(template, at, false),
            _ => {
                let spec = &template[at - 1..];
                let Some((len, field)) = Field::parse(spec) else {
                    continue;
                };
                at += len - 1;
                field.write(&pop(), &mut out);
            }
        }
    }
    out
}

/// Where a conditional goes on: past its `%;`, or past the `%e` of the same
/// level when the other branch is wanted.
fn branch_end(template: &[u8], mut at: usize, other: bool) -> usize {
    let mut depth = 0;
    while at + 1 < template.len() {
        if template[at] != b'%' {
            at += 1;
            continue;
        }
        let op = template[at + 1];
        at += 2;
        match op {
            // A character constant can hold any byte.
            b'\'' => at += 2,
            b'?' => depth += 1,
            b';' if depth == 0 => return at,
            b';' => depth -= 1,
            b'e' if other && depth == 0 => return at,
            _ => {}
        }
    }
    template.len()
}

/// `%[[:]flags][width[.precision]][doxXs]`, as printf formats it.
#[derive(Default)]
struct Field {
    left: bool,
    plus: bool,
    space: bool,
    alternate: bool,
    zero: bool,
    width: usize,
    precision: Option<usize>,
    kind: u8,
}

impl Field {
    /// The field and its length after the percent sign.
    fn parse(spec: &[u8]) -> Option<(usize, Self)> {
        // Wider than any screen. A damaged entry cannot ask for more.
        const LIMIT: usize = 1000;
        let mut field = Self::default();
        let mut at = usize::from(spec.first() == Some(&b':'));
        loop {
            match spec.get(at)? {
                b'-' => field.left = true,
                b'+' => field.plus = true,
                b' ' => field.space = true,
                b'#' => field.alternate = true,
                b'0' => field.zero = true,
                _ => break,
            }
            at += 1;
        }
        let number = |at: &mut usize| {
            let mut n = 0usize;
            while let Some(c) = spec.get(*at).filter(|c| c.is_ascii_digit()) {
                n = (n * 10 + usize::from(c - b'0')).min(LIMIT);
                *at += 1;
            }
            n
        };
        field.width = number(&mut at);
        if spec.get(at) == Some(&b'.') {
            at += 1;
            field.precision = Some(number(&mut at));
        }
        field.kind = *spec.get(at)?;
        matches!(field.kind, b'd' | b'o' | b'x' | b'X' | b's').then_some((at + 1, field))
    }
    fn write(&self, value: &Argument, out: &mut Vec<u8>) {
        let (sign, mut body) = match value {
            Argument::Text(text) => ("", text.clone()),
            Argument::Number(n) => {
                let (sign, digits) = match self.kind {
                    b'o' => (if self.alternate { "0" } else { "" }, format!("{n:o}")),
                    b'x' => (if self.alternate { "0x" } else { "" }, format!("{n:x}")),
                    b'X' => (if self.alternate { "0X" } else { "" }, format!("{n:X}")),
                    _ => {
                        let sign = match (*n < 0, self.plus, self.space) {
                            (true, ..) => "-",
                            (_, true, _) => "+",
                            (_, _, true) => " ",
                            _ => "",
                        };
                        (sign, n.unsigned_abs().to_string())
                    }
                };
                let digits = match self.precision {
                    Some(least) => format!("{digits:0>least$}"),
                    None if self.zero && !self.left => {
                        let least = self.width.saturating_sub(sign.len());
                        format!("{digits:0>least$}")
                    }
                    None => digits,
                };
                (sign, digits.into_bytes())
            }
        };
        if let (Argument::Text(_), Some(most)) = (value, self.precision) {
            body.truncate(most);
        }
        let fill = vec![b' '; self.width.saturating_sub(sign.len() + body.len())];
        if !self.left {
            out.extend(&fill);
        }
        out.extend(sign.as_bytes());
        out.extend(body);
        if self.left {
            out.extend(fill);
        }
    }
}

/// One block of a compiled entry: the standard capabilities, or the extended
/// ones that can follow them.
struct Block<'a> {
    flags: &'a [u8],
    numbers: &'a [u8],
    offsets: &'a [u8],
    table: &'a [u8],
    width: usize,
}

fn short(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        data.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

impl<'a> Block<'a> {
    /// The standard block and what follows it.
    fn standard(data: &'a [u8]) -> Option<(Self, &'a [u8])> {
        // Six little-endian 16-bit fields. The second magic number marks
        // 32-bit numeric capabilities.
        let width = match short(data, 0)? {
            0x11a => 2,
            0x21e => 4,
            _ => return None,
        };
        let size = |field: usize| short(data, 2 * field).map(usize::from);
        let flags = 12 + size(1)?;
        let numbers = (flags + size(2)?).next_multiple_of(2);
        let offsets = numbers + size(3)? * width;
        let table = offsets + 2 * size(4)?;
        let end = table + size(5)?;
        let block = Self {
            flags: data.get(flags..flags + size(2)?)?,
            numbers: data.get(numbers..offsets)?,
            offsets: data.get(offsets..table)?,
            table: data.get(table..end)?,
            width,
        };
        Some((block, data.get(end.next_multiple_of(2)..).unwrap_or(&[])))
    }
    /// The extended block and the offsets of its names. They count from the
    /// end of the last value in the shared string table.
    fn extended(data: &'a [u8], width: usize) -> Option<(Self, &'a [u8])> {
        let size = |field: usize| short(data, 2 * field).map(usize::from);
        let (flags, numbers, strings) = (size(0)?, size(1)?, size(2)?);
        let numbers_at = (10 + flags).next_multiple_of(2);
        let offsets = numbers_at + numbers * width;
        let names = offsets + 2 * strings;
        let table = names + 2 * (flags + numbers + strings);
        let block = Self {
            flags: data.get(10..10 + flags)?,
            numbers: data.get(numbers_at..offsets)?,
            offsets: data.get(offsets..names)?,
            table: data.get(table..table + size(4)?)?,
            width,
        };
        Some((block, data.get(names..table)?))
    }
    fn flag(&self, i: usize) -> bool {
        self.flags.get(i) == Some(&1)
    }
    fn number(&self, i: usize) -> Option<i32> {
        let at = i * self.width;
        let bytes = self.numbers.get(at..at + self.width)?;
        let value = match bytes.try_into() {
            Ok(wide) => i32::from_le_bytes(wide),
            Err(_) => i32::from(i16::from_le_bytes(bytes.try_into().ok()?)),
        };
        // -1 is absent and -2 cancelled.
        (value >= 0).then_some(value)
    }
    fn string(&self, i: usize) -> Option<&'a [u8]> {
        let offset = short(self.offsets, 2 * i)?;
        (offset < 0xfffe)
            .then(|| text_at(self.table, offset.into()))
            .flatten()
    }
}

fn text_at(table: &[u8], at: usize) -> Option<&[u8]> {
    let bytes = table.get(at..)?;
    Some(&bytes[..bytes.iter().position(|c| *c == 0)?])
}

fn flag_text(set: bool) -> Vec<u8> {
    if set { b"yes".into() } else { b"no".into() }
}

pub(super) fn parse(data: &[u8]) -> Option<Entry> {
    let (block, rest) = Block::standard(data)?;
    let mut entry = Entry::default();
    // A flag the entry leaves out is off. A number or string is unknown.
    for (i, name) in BOOLEANS.split_ascii_whitespace().enumerate() {
        entry.values.insert(name.into(), flag_text(block.flag(i)));
    }
    for (i, name) in NUMBERS.split_ascii_whitespace().enumerate() {
        if let Some(value) = block.number(i) {
            entry.values.insert(name.into(), value.to_string().into());
        }
    }
    for (i, name) in STRINGS.split_ascii_whitespace().enumerate() {
        if let Some(value) = block.string(i) {
            entry.values.insert(name.into(), value.into());
            entry.strings.insert(name.into());
        }
    }
    entry.extended = extended(rest, block.width).unwrap_or_default();
    Some(entry)
}

fn extended(data: &[u8], width: usize) -> Option<BTreeMap<Vec<u8>, Vec<u8>>> {
    let (block, names) = Block::extended(data, width)?;
    let (flags, numbers) = (block.flags.len(), block.numbers.len() / width);
    let strings = block.offsets.len() / 2;
    let values_end = (0..strings)
        .filter_map(|i| block.string(i))
        .map(|value| value.len() + 1)
        .sum::<usize>();
    let mut caps = BTreeMap::new();
    for i in 0..flags + numbers + strings {
        let name = text_at(block.table, values_end + usize::from(short(names, 2 * i)?))?;
        let value = if i < flags {
            Some(flag_text(block.flag(i)))
        } else if i < flags + numbers {
            block.number(i - flags).map(|n| n.to_string().into())
        } else {
            block.string(i - flags - numbers).map(Vec::from)
        };
        if let Some(value) = value {
            caps.insert(name.into(), value);
        }
    }
    Some(caps)
}

pub(super) fn colors(data: &[u8]) -> Option<u32> {
    let (block, _) = Block::standard(data)?;
    block.number(COLORS)?.try_into().ok()
}

/// The entry for a terminal of the xterm family without a database: the
/// control sequences zeta itself writes and reads, which xterm and the
/// Windows console document.
pub(super) fn builtin(term: &str) -> Option<Entry> {
    let family = [
        "xterm",
        "screen",
        "tmux",
        "linux",
        "vt",
        "ansi",
        "alacritty",
        "cygwin",
        "foot",
        "ghostty",
        "kitty",
        "konsole",
        "mintty",
        "msys",
        "putty",
        "rxvt",
        "wezterm",
    ];
    // Terminals that have 256 colours without saying so in the name.
    let rich = [
        "xterm-kitty",
        "xterm-ghostty",
        "alacritty",
        "foot",
        "ghostty",
        "kitty",
        "mintty",
        "wezterm",
    ];
    if !family.iter().any(|name| term.starts_with(name)) {
        return None;
    }
    let colors: Option<u32> =
        if term.contains("256color") || rich.iter().any(|name| term.starts_with(name)) {
            Some(256)
        } else if term.contains("88color") || term == "rxvt-unicode" {
            Some(88)
        } else if term.ends_with("-direct") {
            Some(0x100_0000)
        } else if term.starts_with("vt") {
            None
        } else {
            Some(8)
        };
    let mut entry = Entry::default();
    for name in BOOLEANS.split_ascii_whitespace() {
        let set = matches!(name, "OTbs" | "am" | "km" | "mir" | "msgr" | "npc" | "xenl")
            || name == "bce" && colors.is_some();
        entry.values.insert(name.into(), flag_text(set));
    }
    let pairs = colors.map(|n| n.saturating_mul(n).min(0x1_0000));
    for (name, value) in [
        ("cols", Some(80)),
        ("lines", Some(24)),
        ("it", Some(8)),
        ("colors", colors),
        ("pairs", pairs),
    ] {
        if let Some(value) = value {
            entry.values.insert(name.into(), value.to_string().into());
        }
    }
    let (setaf, setab) = match colors {
        None => ("", ""),
        Some(8) => ("\x1b[3%p1%dm", "\x1b[4%p1%dm"),
        // The short codes for the first 16, as zeta's own prompts write them.
        Some(_) => (
            "\x1b[%?%p1%{8}%<%t3%p1%d%e%p1%{16}%<%t9%p1%{8}%-%d%e38;5;%p1%d%;m",
            "\x1b[%?%p1%{8}%<%t4%p1%d%e%p1%{16}%<%t10%p1%{8}%-%d%e48;5;%p1%d%;m",
        ),
    };
    for (name, value) in [
        ("bel", "\x07"),
        ("cr", "\r"),
        ("ht", "\t"),
        ("ind", "\n"),
        ("ri", "\x1bM"),
        ("home", "\x1b[H"),
        ("cup", "\x1b[%i%p1%d;%p2%dH"),
        ("hpa", "\x1b[%i%p1%dG"),
        ("vpa", "\x1b[%i%p1%dd"),
        ("csr", "\x1b[%i%p1%d;%p2%dr"),
        ("sc", "\x1b7"),
        ("rc", "\x1b8"),
        ("blink", "\x1b[5m"),
        ("rev", "\x1b[7m"),
        ("smul", "\x1b[4m"),
        ("rmul", "\x1b[24m"),
        ("smso", "\x1b[7m"),
        ("rmso", "\x1b[27m"),
        ("bold", "\x1b[1m"),
        ("sgr0", "\x1b[0m"),
        ("op", if colors.is_some() { "\x1b[39;49m" } else { "" }),
        ("setaf", setaf),
        ("setab", setab),
        ("civis", "\x1b[?25l"),
        ("cnorm", "\x1b[?25h"),
        ("smcup", "\x1b[?1049h"),
        ("rmcup", "\x1b[?1049l"),
        ("smkx", "\x1b[?1h\x1b="),
        ("rmkx", "\x1b[?1l\x1b>"),
        ("clear", "\x1b[H\x1b[2J"),
        ("el", "\x1b[K"),
        ("el1", "\x1b[1K"),
        ("ed", "\x1b[J"),
        ("ech", "\x1b[%p1%dX"),
        ("ich", "\x1b[%p1%d@"),
        ("dch1", "\x1b[P"),
        ("dch", "\x1b[%p1%dP"),
        ("il1", "\x1b[L"),
        ("il", "\x1b[%p1%dL"),
        ("dl1", "\x1b[M"),
        ("dl", "\x1b[%p1%dM"),
        ("cuu1", "\x1b[A"),
        ("cud1", "\n"),
        ("cub1", "\x08"),
        ("cuf1", "\x1b[C"),
        ("cuu", "\x1b[%p1%dA"),
        ("cud", "\x1b[%p1%dB"),
        ("cuf", "\x1b[%p1%dC"),
        ("cub", "\x1b[%p1%dD"),
        ("cbt", "\x1b[Z"),
        ("kcbt", "\x1b[Z"),
        ("kbs", "\x7f"),
        ("kmous", "\x1b[<"),
        ("kcuu1", "\x1bOA"),
        ("kcud1", "\x1bOB"),
        ("kcuf1", "\x1bOC"),
        ("kcub1", "\x1bOD"),
        ("khome", "\x1bOH"),
        ("kend", "\x1bOF"),
        ("kich1", "\x1b[2~"),
        ("kdch1", "\x1b[3~"),
        ("kpp", "\x1b[5~"),
        ("knp", "\x1b[6~"),
        ("kf1", "\x1bOP"),
        ("kf2", "\x1bOQ"),
        ("kf3", "\x1bOR"),
        ("kf4", "\x1bOS"),
        ("kf5", "\x1b[15~"),
        ("kf6", "\x1b[17~"),
        ("kf7", "\x1b[18~"),
        ("kf8", "\x1b[19~"),
        ("kf9", "\x1b[20~"),
        ("kf10", "\x1b[21~"),
        ("kf11", "\x1b[23~"),
        ("kf12", "\x1b[24~"),
    ] {
        if !value.is_empty() {
            entry.values.insert(name.into(), value.into());
            entry.strings.insert(name.into());
        }
    }
    for (name, value) in [
        ("kUP5", "\x1b[1;5A"),
        ("kDN5", "\x1b[1;5B"),
        ("kRIT5", "\x1b[1;5C"),
        ("kLFT5", "\x1b[1;5D"),
    ] {
        entry.extended.insert(name.into(), value.into());
    }
    Some(entry)
}

impl Shell<'_> {
    /// The compiled entry of `term` and whether the host has a database at all.
    fn compiled_terminal(&self, term: &[u8]) -> (Option<Vec<u8>>, bool) {
        let Some(name) = std::str::from_utf8(term).ok().filter(|name| {
            !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\'])
        }) else {
            return (None, false);
        };
        let mut dirs = Vec::new();
        if let Some(p) = self.environment.get("TERMINFO") {
            dirs.push(PathBuf::from(p));
        }
        if let Some(p) = self.environment.get("HOME") {
            dirs.push(PathBuf::from(p).join(".terminfo"));
        }
        if let Some(p) = self.environment.get("TERMINFO_DIRS") {
            dirs.extend(env::split_paths(p));
        }
        dirs.extend(["/etc/terminfo", "/lib/terminfo", "/usr/share/terminfo"].map(PathBuf::from));
        let mut database = false;
        for dir in dirs {
            let dir = self.cwd.join(dir);
            for sub in [char::from(term[0]).to_string(), format!("{:x}", term[0])] {
                let sub = dir.join(sub);
                if let Ok(data) = std::fs::read(sub.join(name)) {
                    return (Some(data), true);
                }
                database |= sub.is_dir();
            }
        }
        (None, database)
    }
    /// Whether prompts can show styles and colours. zsh writes neither to a
    /// terminal it does not know. Without a TERM, assume a capable one.
    pub(crate) fn terminal_abilities(&self) -> zle::Abilities {
        let term = self.current("TERM").data.scalar();
        if term.is_empty() {
            return zle::Abilities::ALL;
        }
        if let (Some(data), _) = self.compiled_terminal(&term)
            && let Some((block, _)) = Block::standard(&data)
        {
            // enter_bold_mode, enter_underline_mode and enter_standout_mode.
            return zle::Abilities {
                styles: [27, 36, 35].iter().any(|&i| block.string(i).is_some()),
                colours: block.number(COLORS).is_some(),
            };
        }
        let entry = self.described_terminal();
        zle::Abilities {
            styles: !entry.values.is_empty(),
            colours: entry.values.contains_key(b"colors".as_slice()),
        }
    }
    pub(super) fn terminal_colors(&self, term: &[u8]) -> Option<u32> {
        colors(&self.compiled_terminal(term).0?)
    }
    /// The terminal's capabilities, as zsh/terminfo reads them. Empty for an
    /// unknown terminal. The size is the terminal's own, as setupterm has it.
    pub(crate) fn terminal_entry(&self) -> Entry {
        let mut entry = self.described_terminal();
        if entry.values.is_empty() {
            return entry;
        }
        let window = self.window.map(crate::zle::drawing_size);
        for (name, size, usual) in [
            ("cols", window.map(|w| w.0), 80),
            ("lines", window.map(|w| w.1), 24),
        ] {
            if let Some(size) = size {
                entry.values.insert(name.into(), size.to_string().into());
            } else {
                entry
                    .values
                    .entry(name.into())
                    .or_insert_with(|| usual.to_string().into());
            }
        }
        entry
    }
    fn described_terminal(&self) -> Entry {
        let term = self.current("TERM");
        // The Windows console and its terminals set no TERM. All of them
        // follow xterm with 256 colours.
        let set = self.variables.contains_key("TERM") || self.environment.get("TERM").is_some();
        let term = if cfg!(windows) && (term.unset || !set) {
            b"xterm-256color".to_vec()
        } else {
            term.data.scalar()
        };
        let (data, database) = self.compiled_terminal(&term);
        if let Some(entry) = data.as_deref().and_then(parse) {
            return entry;
        }
        if database && !cfg!(windows) {
            return Entry::default();
        }
        std::str::from_utf8(&term)
            .ok()
            .and_then(builtin)
            .unwrap_or_default()
    }
    /// The string capabilities behind echotc and `$termcap`.
    pub(super) fn terminal_caps(&self) -> BTreeMap<Vec<u8>, Vec<u8>> {
        if self.current("TERM").data.scalar() == b"dumb" {
            return BTreeMap::new();
        }
        self.terminal_entry().into_strings()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A compiled entry with the given number width and an extended block.
    fn compiled(width: usize) -> Vec<u8> {
        let magic: u16 = if width == 2 { 0x11a } else { 0x21e };
        let number = |n: i32| n.to_le_bytes()[..width].to_vec();
        let mut data = Vec::new();
        for v in [magic, 3, 2, 14, 7, 9] {
            data.extend(v.to_le_bytes());
        }
        data.extend(b"xt\0");
        // bw off, am on, and a byte that aligns the numbers.
        data.extend([0, 1, 0]);
        for i in 0..14 {
            data.extend(number(match i {
                0 => 80,
                4 => -2,
                13 => 256,
                _ => -1,
            }));
        }
        // clear is string 5, el is 6.
        for offset in [0xffff, 0, 0xffff, 0xffff, 0xfffe, 2, 6u16] {
            data.extend(offset.to_le_bytes());
        }
        data.extend(b"\x07\0\x1b[J\0\x1bK\0");
        if data.len() % 2 == 1 {
            data.push(0);
        }
        // One flag (AX), one number (U8), two strings (kRIT5, kXX absent).
        let table = b"\x1b[C\0AX\0U8\0kRIT5\0kXX\0";
        for v in [1, 1, 2, 5, table.len() as u16] {
            data.extend(v.to_le_bytes());
        }
        data.extend([1, 0]);
        data.extend(number(1));
        for offset in [0, 0xffff, 0, 3, 6, 12u16] {
            data.extend(offset.to_le_bytes());
        }
        data.extend(table);
        data
    }
    fn text(value: Option<&Vec<u8>>) -> Option<&str> {
        value.map(|v| std::str::from_utf8(v).unwrap())
    }

    #[test]
    fn a_compiled_entry_gives_flags_numbers_strings_and_its_own_names() {
        for width in [2, 4] {
            let data = compiled(width);
            assert_eq!(colors(&data), Some(256));
            let entry = parse(&data).unwrap();
            for (name, value) in [
                ("am", Some("yes")),
                ("bw", Some("no")),
                ("hs", Some("no")),
                ("cols", Some("80")),
                ("colors", Some("256")),
                ("it", None),
                ("xmc", None),
                ("bel", Some("\x07")),
                ("clear", Some("\x1b[J")),
                ("cbt", None),
                ("AX", Some("yes")),
                ("U8", Some("1")),
                ("kRIT5", Some("\x1b[C")),
                ("kXX", None),
            ] {
                assert_eq!(text(entry.get(name.as_bytes())), value, "{width} {name}");
            }
            assert!(!entry.values.contains_key(b"kRIT5".as_slice()));
            assert_eq!(entry.output(b"colors").unwrap(), b"256\n");
            assert_eq!(entry.output(b"am").unwrap(), b"yes\n");
            assert_eq!(entry.output(b"kRIT5").unwrap(), b"\x1b[C");
            let strings = entry.into_strings();
            assert_eq!(strings.len(), 3);
        }
    }

    #[test]
    fn a_damaged_entry_never_reads_out_of_bounds() {
        let data = compiled(2);
        for end in 0..data.len() {
            let _ = parse(&data[..end]);
        }
        for i in 0..data.len() {
            let mut data = data.clone();
            data[i] = 0xff;
            let _ = parse(&data);
        }
    }

    #[test]
    fn parameterized_strings_follow_the_stack_language() {
        let run = |template: &str, args: &[&str]| {
            let args: Vec<_> = args.iter().map(|a| a.as_bytes().to_vec()).collect();
            let out = parameterize(template.as_bytes(), &parameters(b"cup", &args));
            String::from_utf8(out).unwrap()
        };
        let setaf = "\x1b[%?%p1%{8}%<%t3%p1%d%e%p1%{16}%<%t9%p1%{8}%-%d%e38;5;%p1%d%;m";
        for (template, args, expected) in [
            ("\x1b[%i%p1%d;%p2%dH", &["3", "4"][..], "\x1b[4;5H"),
            (setaf, &["2"], "\x1b[32m"),
            (setaf, &["12"], "\x1b[94m"),
            (setaf, &["200"], "\x1b[38;5;200m"),
            (
                "%p1%2.2X/%p1%4d/%p1%:-4d/%p1%04d/%p1%:+d",
                &["10"],
                "0A/  10/10  /0010/+10",
            ),
            ("%p1%'a'%+%c%%", &["1"], "b%"),
            ("%p1%Pa%ga%ga%*%d", &["7"], "49"),
            ("%?%p1%t%?%p2%tb%ea%;%ec%;.", &["1", "0"], "a."),
            ("%?%p1%t%?%p2%tb%ea%;%ec%;.", &["0", "1"], "c."),
            ("%p1%{0}%/%d%p1%d", &["-5x"], "0-5"),
            ("%p1%d%", &["x"], "0"),
        ] {
            assert_eq!(run(template, args), expected, "{template:?}");
        }
        let args = [b"1".to_vec(), b"ab".to_vec()];
        let args = parameters(b"pfkey", &args);
        assert_eq!(parameterize(b"%p1%d%p2%l%d%p2%s", &args), b"12ab");
        for template in ["%", "%p", "%{", "%'", "%99999999999d", "%?%t%e", "%P", "%g"] {
            assert!(run(template, &[]).len() <= 1000, "{template}");
        }
    }

    #[test]
    fn padding_is_dropped_and_other_text_kept() {
        assert_eq!(without_padding(b"\x1b[m\x0f$<2>x$<100/>"), b"\x1b[m\x0fx");
        assert_eq!(without_padding(b"$<a>$<>$<1"), b"$<a>$<>$<1");
    }

    #[test]
    fn the_builtin_entry_counts_colours_by_name() {
        for (term, colors) in [
            ("xterm", Some("8")),
            ("xterm-256color", Some("256")),
            ("xterm-88color", Some("88")),
            ("vt100", None),
        ] {
            let entry = builtin(term).unwrap();
            assert_eq!(text(entry.get(b"colors")), colors, "{term}");
            assert_eq!(entry.get(b"setaf").is_some(), colors.is_some(), "{term}");
        }
        assert_eq!(builtin("wyse60"), None);
    }
}
