//! Offline operator series from docs/1.0-GAPS.md. Not an automated test.
//! Unit tests below cover ranking and output checks. They start no process.
use super::runner;
use std::{
    env,
    ffi::{OsStr, OsString},
    fs, io,
    io::{BufRead, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub(super) const WARMUPS: usize = 5;
pub(super) const MEASURED: usize = 30;
const CONFIRM: usize = 3;
const PIN: &str = "a37653f18db2cc0cc05378b3d6d21d95bcd6f7de";
const T77_COLD_US: u128 = 720_000;
const T77_WARM_US: u128 = 70_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cache {
    Isolated,
    Cold,
    Warm,
}

struct Workload {
    name: &'static str,
    script: &'static str,
    stdout: &'static [u8],
    stderr: &'static [u8],
    status: i32,
    dump: bool,
    cache: Cache,
    glob: bool,
    fpath: bool,
    baseline_us: Option<u128>,
    baseline_note: &'static str,
    limit: Duration,
}

fn workloads() -> Vec<Workload> {
    vec![
        Workload {
            name: "startup",
            script: ":",
            stdout: b"",
            stderr: b"",
            status: 0,
            dump: false,
            cache: Cache::Isolated,
            glob: false,
            fpath: false,
            baseline_us: None,
            baseline_note: "",
            limit: Duration::from_secs(30),
        },
        Workload {
            name: "arithmetic",
            script: "integer i s=0; for ((i=1;i<=10000;i++)); do ((s+=i)); done; print -r -- $s",
            stdout: b"50005000\n",
            stderr: b"",
            status: 0,
            dump: false,
            cache: Cache::Isolated,
            glob: false,
            fpath: false,
            baseline_us: None,
            baseline_note: "",
            limit: Duration::from_secs(300),
        },
        Workload {
            name: "array",
            script: "a=( {1..1000} ); for i in {1..100}; do b=( ${(On)a} ); done; print -r -- $#b $b[1]",
            stdout: b"1000 1000\n",
            stderr: b"",
            status: 0,
            dump: false,
            cache: Cache::Isolated,
            glob: false,
            fpath: false,
            baseline_us: None,
            baseline_note: "",
            limit: Duration::from_secs(300),
        },
        Workload {
            name: "glob",
            script: "a=(tree/**/*.txt(.N)); print -r -- $#a",
            stdout: b"10000\n",
            stderr: b"",
            status: 0,
            dump: false,
            cache: Cache::Isolated,
            glob: true,
            fpath: false,
            baseline_us: None,
            baseline_note: "",
            limit: Duration::from_secs(300),
        },
        Workload {
            name: "compinit-cold",
            script: "autoload -Uz compinit; compinit -d \"$HOME/.zcompdump\"",
            stdout: b"",
            stderr: b"",
            status: 0,
            dump: true,
            cache: Cache::Cold,
            glob: false,
            fpath: true,
            baseline_us: Some(T77_COLD_US),
            baseline_note: "T77 Windows release single-shot 0.72 s; not a same-host median",
            limit: Duration::from_secs(120),
        },
        Workload {
            name: "compinit-warm",
            script: "autoload -Uz compinit; compinit -d \"$HOME/.zcompdump\"",
            stdout: b"",
            stderr: b"",
            status: 0,
            dump: true,
            cache: Cache::Warm,
            glob: false,
            fpath: true,
            baseline_us: Some(T77_WARM_US),
            baseline_note: "T77 Windows release single-shot 0.07 s; not a same-host median",
            limit: Duration::from_secs(120),
        },
    ]
}

pub fn slower_than_baseline(median_us: u128, baseline_us: u128) -> bool {
    median_us > baseline_us.saturating_add(baseline_us / 4)
}

pub fn median(values: &[u128]) -> Option<u128> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        Some(sorted[mid])
    } else {
        Some(sorted[mid - 1] / 2 + sorted[mid] / 2 + (sorted[mid - 1] % 2 + sorted[mid] % 2) / 2)
    }
}

/// Nearest rank: index ceil(percent/100 * n), 1-based, on the sorted sample.
pub fn percentile(values: &[u128], percent: u32) -> Option<u128> {
    if values.is_empty() || percent == 0 || percent > 100 {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let n = sorted.len() as u128;
    let rank = (n * u128::from(percent)).div_ceil(100);
    Some(sorted[usize::try_from(rank.max(1) - 1).unwrap_or(0)])
}

pub fn parse_meter(line: &str) -> Option<(u128, u64)> {
    let mut parts = line.split_whitespace();
    let ticks: u128 = parts.next()?.parse().ok()?;
    let peak: u64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((ticks / 10, peak))
}

/// A zero working set means the observer did not see the process image.
pub fn observe(cpu_us: u128, peak_bytes: u64) -> (Option<u128>, Option<u64>) {
    if peak_bytes == 0 {
        (None, None)
    } else {
        (Some(cpu_us), Some(peak_bytes))
    }
}

pub fn release_note(manifest: &str) -> &'static str {
    if manifest.contains("[profile.release]") {
        "see [profile.release] in Cargo.toml"
    } else {
        "opt-level=3 lto=off codegen-units=16 (cargo release defaults; no [profile.release])"
    }
}

struct Candidate {
    name: &'static str,
    ratio_millis: u128,
    repeats: Vec<u128>,
    baseline_us: u128,
}

fn confirmed(repeats: &[u128], baseline_us: u128) -> bool {
    repeats.len() >= CONFIRM
        && repeats
            .iter()
            .all(|m| slower_than_baseline(*m, baseline_us))
}

fn rank(items: &[Candidate]) -> Vec<&Candidate> {
    let mut out: Vec<_> = items
        .iter()
        .filter(|c| confirmed(&c.repeats, c.baseline_us))
        .collect();
    out.sort_by(|a, b| {
        b.ratio_millis
            .cmp(&a.ratio_millis)
            .then_with(|| a.name.cmp(b.name))
    });
    out
}

fn escape(bytes: &[u8]) -> String {
    let shown = &bytes[..bytes.len().min(120)];
    let mut out = String::new();
    for ch in String::from_utf8_lossy(shown).chars() {
        match ch {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => out.push('?'),
            c => out.push(c),
        }
    }
    if bytes.len() > 120 {
        out.push_str("...");
    }
    out
}

fn scrub(text: &str, hide: &[String]) -> String {
    let mut out = text.to_string();
    for item in hide {
        if item.len() >= 4 {
            out = out.replace(item.as_str(), "<path>");
            out = out.replace(&item.replace('\\', "/"), "<path>");
        }
    }
    out
}

fn format_us(us: u128) -> String {
    format!("{}.{:03}", us / 1000, us % 1000)
}

struct Captured {
    wall_us: u128,
    cpu_us: Option<u128>,
    peak_bytes: Option<u64>,
    status: i32,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    dump_ok: bool,
}

fn matches(workload: &Workload, sample: &Captured) -> bool {
    sample.status == workload.status
        && sample.stdout == workload.stdout
        && sample.stderr == workload.stderr
        && (!workload.dump || sample.dump_ok)
}

struct Measure {
    wall: Vec<u128>,
    cpu: Vec<u128>,
    peak: Vec<u64>,
    mismatches: Vec<String>,
    zsh_wall: Vec<u128>,
    zsh_mismatches: Vec<String>,
}

struct Row {
    workload: Workload,
    measure: Measure,
    repeats: Vec<u128>,
}

fn cache_name(cache: Cache) -> &'static str {
    match cache {
        Cache::Isolated => "none",
        Cache::Cold => "cold",
        Cache::Warm => "warm",
    }
}

pub fn run() -> io::Result<bool> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or_else(|| io::Error::other("workspace root"))?;
    let forks = env::var_os("ZSH_FORKS")
        .or_else(|| env::var_os("ZETA_PLUGIN_DIR"))
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../zsh-forks"));
    let mut hide = Vec::new();
    for key in ["USERPROFILE", "HOME", "TEMP", "TMP"] {
        if let Some(value) = env::var_os(key) {
            hide.push(value.to_string_lossy().into_owned());
        }
    }
    hide.push(forks.to_string_lossy().into_owned());
    hide.push(root.to_string_lossy().into_owned());
    let revision = command_text(root, &["rev-parse", "HEAD"]);
    let dirty = command_text(root, &["status", "--porcelain"]);
    let fork_revision = command_text(&forks.join("zsh"), &["rev-parse", "HEAD"]);
    let host = host_notes();
    let rustc = tool_version("rustc");
    let cargo = tool_version("cargo");
    eprintln!("bench: building release zeta");
    let zeta = build_release(root)?;
    let zsh = find_zsh();
    if let Some(path) = &zsh {
        hide.push(path.to_string_lossy().into_owned());
    }
    let mut meter = Meter::start();
    let staged = tempfile::tempdir()?;
    let completion = completion_pin(zsh.as_ref().map(|p| p.as_os_str()));
    let fpath = stage_fpath(&forks, staged.path(), completion)?;
    hide.push(staged.path().to_string_lossy().into_owned());
    let glob_root = env::temp_dir().join("zeta-t384-glob");
    if glob_root.exists() {
        fs::remove_dir_all(&glob_root)?;
    }
    prepare_glob(&glob_root)?;
    hide.push(glob_root.to_string_lossy().into_owned());
    let mut rows = Vec::new();
    for workload in workloads() {
        eprintln!("bench: {}", workload.name);
        let mut measure = measure_set(
            &workload,
            &zeta,
            zsh.as_deref(),
            &fpath,
            &glob_root,
            &mut meter,
            &hide,
        )?;
        let mut repeats = Vec::new();
        if let Some(median_us) = median(&measure.wall) {
            repeats.push(median_us);
            if measure.mismatches.is_empty()
                && measure.wall.len() == MEASURED
                && workload
                    .baseline_us
                    .is_some_and(|base| slower_than_baseline(median_us, base))
            {
                for _ in 1..CONFIRM {
                    eprintln!("bench: repeat {}", workload.name);
                    let again = measure_set(
                        &workload,
                        &zeta,
                        zsh.as_deref(),
                        &fpath,
                        &glob_root,
                        &mut meter,
                        &hide,
                    )?;
                    if let Some(next) = median(&again.wall) {
                        repeats.push(next);
                    }
                    measure.mismatches.extend(again.mismatches);
                }
            }
        }
        rows.push(Row {
            workload,
            measure,
            repeats,
        });
    }
    let _ = fs::remove_dir_all(&glob_root);
    eprintln!("bench: keybench");
    let (key_codes, key_log) = keybench_codes(&zeta, &forks);
    let markdown = render(
        &Report {
            revision: &revision,
            dirty: &dirty,
            fork_revision: &fork_revision,
            completion,
            host: &host,
            rustc: &rustc,
            cargo: &cargo,
            zsh: zsh.as_ref(),
            key_codes: &key_codes,
            key_log: &key_log,
            hide: &hide,
        },
        &rows,
    );
    let out = root.join("target/operator-bench.md");
    if let Some(parent) = out.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::write(&out, &markdown)?;
    println!("{markdown}");
    Ok(true)
}

fn command_text(dir: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir);
    for arg in args {
        cmd.arg(arg);
    }
    match cmd.output() {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).trim().to_string(),
        _ => "unknown".into(),
    }
}

fn tool_version(tool: &str) -> String {
    match Command::new(tool).arg("-vV").output() {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|line| !line.contains("Users") && !line.contains(":\\"))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => "unknown".into(),
    }
}

fn host_notes() -> String {
    #[cfg(windows)]
    {
        let script = r#"$cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1).Name
$os = Get-CimInstance Win32_OperatingSystem | Select-Object -First 1
$scheme = ((powercfg /getactivescheme | Out-String).Trim() -replace '\s+', ' ')
Write-Output ("CPU=" + $cpu)
Write-Output ("OS=" + $os.Caption + " " + $os.Version)
Write-Output ("ARCH=" + $env:PROCESSOR_ARCHITECTURE)
Write-Output ("LOGICAL=" + $env:NUMBER_OF_PROCESSORS)
Write-Output ("POWER=" + $scheme)
"#;
        match powershell_text(script) {
            Some(text) => text,
            None => {
                "CPU=unknown\nOS=unknown\nARCH=unknown\nLOGICAL=unknown\nPOWER=unknown\n".into()
            }
        }
    }
    #[cfg(not(windows))]
    {
        match Command::new("uname").args(["-srm"]).output() {
            Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).to_string(),
            _ => "unknown".into(),
        }
    }
}

#[cfg(windows)]
fn powershell_text(script: &str) -> Option<String> {
    let dir = tempfile::tempdir().ok()?;
    let path = dir.path().join("host.ps1");
    fs::write(&path, script).ok()?;
    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-File"])
        .arg(&path)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

pub(super) fn build_release(root: &Path) -> io::Result<PathBuf> {
    let target = root.join("target");
    let status = Command::new(env!("CARGO"))
        .current_dir(root)
        .env("CARGO_NET_OFFLINE", "true")
        .args([
            "build",
            "--locked",
            "--offline",
            "--release",
            "-p",
            "zeta",
            "--target-dir",
        ])
        .arg(&target)
        .status()?;
    if !status.success() {
        return Err(io::Error::other("release build failed"));
    }
    let exe = target
        .join("release")
        .join(format!("zeta{}", env::consts::EXE_SUFFIX));
    if !exe.is_file() {
        return Err(io::Error::other("release zeta binary missing"));
    }
    Ok(exe)
}

fn find_zsh() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let out = Command::new("where.exe").arg("zsh").output().ok()?;
        if !out.status.success() {
            return None;
        }
        for line in out.stdout.split(|b| *b == b'\n') {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if line.is_empty() {
                continue;
            }
            let path = PathBuf::from(String::from_utf8_lossy(line).as_ref());
            let text = path.to_string_lossy().to_ascii_lowercase();
            if text.contains("wsl") || text.contains("system32\\bash") {
                continue;
            }
            if path.is_file() {
                return Some(path);
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        // Return an absolute path: the series later spawns zsh under a
        // reduced PATH, where a bare "zsh" may not resolve (T506).
        let zsh = search_path(&env::var_os("PATH")?, "zsh")?;
        Command::new(&zsh)
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .ok()
            .filter(|s| s.success())
            .map(|_| zsh)
    }
}

/// First absolute PATH entry holding an executable file `name`.
#[cfg_attr(windows, allow(dead_code))]
fn search_path(path: &std::ffi::OsStr, name: &str) -> Option<PathBuf> {
    env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|candidate| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::metadata(candidate)
                    .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            }
            #[cfg(not(unix))]
            {
                candidate.is_file()
            }
        })
}

#[test]
fn search_path_returns_an_absolute_zsh() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let zsh = second.path().join("zsh");
    fs::write(&zsh, "").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&zsh, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = env::join_paths(["relative-bin".as_ref(), first.path(), second.path()]).unwrap();
    let found = search_path(&path, "zsh").unwrap();
    assert!(found.is_absolute());
    assert_eq!(found, zsh);
    assert_eq!(
        search_path(&env::join_paths([first.path()]).unwrap(), "zsh"),
        None
    );
}

// The fork's newer compinit and compdump use substitutions that zsh 5.9
// rejects. Use the same compatible completion scripts in both shells.
pub(super) const ZSH_59: &str = "73d317384c9225e46d66444f93b46f0fbe7084ef";

pub(super) fn completion_pin(zsh: Option<&OsStr>) -> &'static str {
    if let Some(shell) = zsh
        && let Ok(out) = Command::new(shell).arg("--version").output()
        && out.status.success()
    {
        return pin_for_version(&String::from_utf8_lossy(&out.stdout));
    }
    PIN
}

fn pin_for_version(version: &str) -> &'static str {
    let mut words = version.split_whitespace();
    match (words.next(), words.next()) {
        (Some("zsh"), Some("5.9")) => ZSH_59,
        _ => PIN,
    }
}

fn function_pin(line: &str, completion: &'static str) -> &'static str {
    match line {
        "Completion/compinit" | "Completion/compdump" | "Completion/compaudit" => completion,
        _ => PIN,
    }
}

pub(super) fn stage_functions(
    forks: &Path,
    root: &Path,
    completion: &'static str,
) -> io::Result<PathBuf> {
    let functions = write_functions(forks, root, completion)?;
    restrict(&root.join("private"))?;
    restrict(&functions)?;
    Ok(functions)
}

pub(super) fn write_functions(
    forks: &Path,
    root: &Path,
    completion: &'static str,
) -> io::Result<PathBuf> {
    let private = root.join("private");
    let functions = private.join("functions");
    fs::create_dir_all(&functions)?;
    let list_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tools/zsh-functions.list");
    let list = fs::read_to_string(&list_path)?;
    let zsh = forks.join("zsh");
    let mut count = 0;
    for line in list.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let name = Path::new(line)
            .file_name()
            .ok_or_else(|| io::Error::other(format!("bad function path {line}")))?;
        let spec = format!("{}:{line}", function_pin(line, completion));
        let out = Command::new("git")
            .env("GIT_NO_LAZY_FETCH", "1")
            .arg("-C")
            .arg(&zsh)
            .args(["show", &spec])
            .output()?;
        if !out.status.success() {
            return Err(io::Error::other(format!(
                "missing reviewed function {line}"
            )));
        }
        fs::write(functions.join(name), &out.stdout)?;
        count += 1;
    }
    if count == 0 {
        return Err(io::Error::other("reviewed function list was empty"));
    }
    Ok(functions)
}

fn stage_fpath(forks: &Path, root: &Path, completion: &'static str) -> io::Result<OsString> {
    let functions = stage_functions(forks, root, completion)?;
    let completions = root.join("private/completions");
    let source = forks.join("zsh-completions/src");
    if !source.is_dir() {
        return Err(io::Error::other("zsh-completions/src is missing"));
    }
    copy_tree(&source, &completions)?;
    // compaudit rejects a group- or world-writable fpath. Keep the copy private.
    restrict(&completions)?;
    env::join_paths([&functions, &completions]).map_err(|e| io::Error::other(e.to_string()))
}

fn copy_tree(src: &Path, dest: &Path) -> io::Result<()> {
    fs::create_dir_all(dest)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let to = dest.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &to)?;
        } else {
            fs::copy(entry.path(), &to)?;
        }
    }
    Ok(())
}

fn restrict(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        let user = env::var("USERNAME").map_err(|_| io::Error::other("USERNAME is unset"))?;
        let status = Command::new("icacls")
            .arg(path)
            .arg("/inheritance:r")
            .arg("/grant:r")
            .arg(format!("{user}:(OI)(CI)F"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        if !status.success() {
            return Err(io::Error::other(
                "could not restrict a completion directory",
            ));
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path)?.permissions();
        perms.set_mode(0o700);
        fs::set_permissions(path, perms)?;
    }
    Ok(())
}

fn prepare_glob(root: &Path) -> io::Result<()> {
    for d in 0..100 {
        let dir = root.join("tree").join(format!("d{d:02}"));
        fs::create_dir_all(&dir)?;
        for f in 0..100 {
            fs::File::create(dir.join(format!("t{f:02}.txt")))?;
            fs::File::create(dir.join(format!("b{f:02}.bin")))?;
        }
    }
    Ok(())
}

struct Meter {
    _keep: Option<tempfile::TempDir>,
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: io::BufReader<std::process::ChildStdout>,
}

impl Meter {
    fn start() -> Option<Self> {
        #[cfg(not(windows))]
        {
            None
        }
        #[cfg(windows)]
        {
            let script = r#"$ErrorActionPreference = 'Continue'
$reader = New-Object System.IO.StreamReader([Console]::OpenStandardInput())
$writer = New-Object System.IO.StreamWriter([Console]::OpenStandardOutput())
$writer.AutoFlush = $true
$writer.WriteLine('ready')
while ($null -ne ($line = $reader.ReadLine())) {
    if ($line -eq 'quit') { break }
    $id = 0
    if (-not [int]::TryParse($line, [ref]$id)) {
        $writer.WriteLine('miss')
        continue
    }
    $peak = [int64]0
    $ticks = [int64]-1
    $seen = $false
    for ($i = 0; $i -lt 300000; $i++) {
        $p = Get-Process -Id $id -ErrorAction SilentlyContinue
        if ($null -eq $p) { break }
        $seen = $true
        try { $w = [int64]$p.PeakWorkingSet64; if ($w -gt $peak) { $peak = $w } } catch {}
        try { $ticks = [int64]$p.TotalProcessorTime.Ticks } catch {}
        try { if ($p.HasExited) { break } } catch { break }
        Start-Sleep -Milliseconds 1
    }
    if ($seen -and $ticks -ge 0) {
        $writer.WriteLine("$ticks $peak")
    } else {
        $writer.WriteLine('miss')
    }
}
"#;
            let dir = tempfile::tempdir().ok()?;
            let path = dir.path().join("meter.ps1");
            fs::write(&path, script).ok()?;
            let mut child = Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-File"])
                .arg(&path)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .ok()?;
            let mut stdout = io::BufReader::new(child.stdout.take()?);
            let mut ready = String::new();
            stdout.read_line(&mut ready).ok()?;
            if ready.trim() != "ready" {
                return None;
            }
            Some(Self {
                _keep: Some(dir),
                stdin: child.stdin.take()?,
                stdout,
                child,
            })
        }
    }

    fn begin(&mut self, pid: u32) -> bool {
        writeln!(self.stdin, "{pid}").is_ok() && self.stdin.flush().is_ok()
    }

    fn end(&mut self) -> Option<(u128, u64)> {
        let mut line = String::new();
        self.stdout.read_line(&mut line).ok()?;
        parse_meter(&line)
    }
}

impl Drop for Meter {
    fn drop(&mut self) {
        let _ = writeln!(self.stdin, "quit");
        let _ = self.stdin.flush();
        let _ = self.child.wait();
    }
}

fn fixed_path() -> OsString {
    #[cfg(windows)]
    {
        let mut system =
            PathBuf::from(env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()));
        system.push("System32");
        let mut paths = vec![system];
        // compaudit calls grep. Git's usr\bin is a fixed machine directory.
        let git = PathBuf::from(r"C:\Program Files\Git\usr\bin");
        if git.join("grep.exe").is_file() {
            paths.push(git);
        }
        env::join_paths(&paths).unwrap_or_else(|_| paths[0].clone().into_os_string())
    }
    #[cfg(not(windows))]
    {
        OsString::from("/usr/bin:/bin")
    }
}

struct Launch<'a> {
    exe: &'a Path,
    workload: &'a Workload,
    home: &'a Path,
    cwd: &'a Path,
    fpath: Option<&'a OsString>,
}

fn one_sample(launch: Launch<'_>, meter: &mut Option<Meter>) -> io::Result<Captured> {
    let mut cmd = Command::new(launch.exe);
    runner::isolate(&mut cmd, launch.home);
    cmd.current_dir(launch.cwd);
    cmd.env("LC_ALL", "C");
    cmd.env("TZ", "UTC");
    cmd.env("PATH", fixed_path());
    if let Some(fpath) = launch.fpath {
        cmd.env("FPATH", fpath);
    }
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    cmd.args(["-f", "-c", launch.workload.script]);
    let start = Instant::now();
    let mut child = cmd.spawn()?;
    let pid = child.id();
    let watching = meter.as_mut().is_some_and(|meter| meter.begin(pid));
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("stdout pipe"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("stderr pipe"))?;
    let out_task = thread::spawn(move || read_pipe(stdout));
    let err_task = thread::spawn(move || read_pipe(stderr));
    let deadline = start + launch.workload.limit;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            let _ = out_task.join();
            let _ = err_task.join();
            if watching {
                let _ = meter.as_mut().and_then(|meter| meter.end());
            }
            return Ok(Captured {
                wall_us: start.elapsed().as_micros(),
                cpu_us: None,
                peak_bytes: None,
                status: 124,
                stdout: Vec::new(),
                stderr: b"timeout".to_vec(),
                dump_ok: false,
            });
        }
        thread::sleep(Duration::from_millis(2));
    };
    let wall_us = start.elapsed().as_micros();
    let resources = if watching {
        meter.as_mut().and_then(|meter| meter.end())
    } else {
        None
    };
    let stdout = out_task.join().unwrap_or_default();
    let stderr = err_task.join().unwrap_or_default();
    let dump = launch.home.join(".zcompdump");
    let dump_ok = fs::metadata(&dump).is_ok_and(|meta| meta.is_file() && meta.len() > 0);
    Ok(Captured {
        wall_us,
        cpu_us: resources.and_then(|(cpu, peak)| observe(cpu, peak).0),
        peak_bytes: resources.and_then(|(cpu, peak)| observe(cpu, peak).1),
        status: status.code().unwrap_or(1),
        stdout,
        stderr,
        dump_ok,
    })
}

fn read_pipe(mut pipe: impl Read) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match pipe.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if buf.len() < 65_536 {
                    let room = 65_536 - buf.len();
                    buf.extend_from_slice(&chunk[..n.min(room)]);
                }
            }
            Err(_) => break,
        }
    }
    buf
}

fn measure_set(
    workload: &Workload,
    zeta: &Path,
    zsh: Option<&Path>,
    fpath: &OsString,
    glob_root: &Path,
    meter: &mut Option<Meter>,
    hide: &[String],
) -> io::Result<Measure> {
    let mut measure = Measure {
        wall: Vec::new(),
        cpu: Vec::new(),
        peak: Vec::new(),
        mismatches: Vec::new(),
        zsh_wall: Vec::new(),
        zsh_mismatches: Vec::new(),
    };
    let warm_home;
    let warm_cwd;
    if workload.cache == Cache::Warm {
        warm_home = Some(tempfile::tempdir()?);
        warm_cwd = warm_home.as_ref().unwrap().path().to_path_buf();
        let prep = one_sample(
            Launch {
                exe: zeta,
                workload,
                home: warm_cwd.as_path(),
                cwd: warm_cwd.as_path(),
                fpath: workload.fpath.then_some(fpath),
            },
            meter,
        )?;
        if !matches(workload, &prep) {
            measure.mismatches.push(format!(
                "warm prep {}",
                scrub(
                    &format!(
                        "status {} stdout {} stderr {}",
                        prep.status,
                        escape(&prep.stdout),
                        escape(&prep.stderr)
                    ),
                    hide
                )
            ));
        }
    } else {
        warm_home = None;
        warm_cwd = PathBuf::new();
    }
    let zsh_warm = if let Some(exe) = zsh
        && workload.cache == Cache::Warm
    {
        let dir = tempfile::tempdir()?;
        let prep = one_sample(
            Launch {
                exe,
                workload,
                home: dir.path(),
                cwd: dir.path(),
                fpath: workload.fpath.then_some(fpath),
            },
            meter,
        )?;
        if !matches(workload, &prep) {
            measure.zsh_mismatches.push(format!(
                "warm prep {}",
                scrub(
                    &format!(
                        "status {} stdout {} stderr {}",
                        prep.status,
                        escape(&prep.stdout),
                        escape(&prep.stderr)
                    ),
                    hide
                )
            ));
        }
        Some(dir)
    } else {
        None
    };
    let total = WARMUPS + MEASURED;
    for index in 0..total {
        let keep = index >= WARMUPS;
        let zeta_first = !keep || (index - WARMUPS).is_multiple_of(2);
        let run_shell = |exe, meter: &mut Option<Meter>| {
            let cold = tempfile::tempdir()?;
            let (home, cwd) = if workload.cache == Cache::Warm && exe == zeta {
                (warm_cwd.as_path(), warm_cwd.as_path())
            } else if workload.cache == Cache::Warm {
                let path = zsh_warm.as_ref().unwrap().path();
                (path, path)
            } else if workload.glob {
                (cold.path(), glob_root)
            } else {
                (cold.path(), cold.path())
            };
            let sample = one_sample(
                Launch {
                    exe,
                    workload,
                    home,
                    cwd,
                    fpath: workload.fpath.then_some(fpath),
                },
                meter,
            )?;
            Ok::<_, io::Error>((sample, cold))
        };
        let (sample, zsample) = if zeta_first {
            let sample = run_shell(zeta, meter)?.0;
            let zsample = zsh
                .map(|exe| run_shell(exe, meter))
                .transpose()?
                .map(|pair| pair.0);
            (sample, zsample)
        } else {
            let zsample = zsh
                .map(|exe| run_shell(exe, meter))
                .transpose()?
                .map(|pair| pair.0);
            let sample = run_shell(zeta, meter)?.0;
            (sample, zsample)
        };
        if keep && !matches(workload, &sample) {
            measure.mismatches.push(scrub(
                &format!(
                    "sample {} status {} stdout {} stderr {}",
                    index - WARMUPS + 1,
                    sample.status,
                    escape(&sample.stdout),
                    escape(&sample.stderr)
                ),
                hide,
            ));
        } else if keep {
            measure.wall.push(sample.wall_us);
            if let Some(cpu) = sample.cpu_us {
                measure.cpu.push(cpu);
            }
            if let Some(peak) = sample.peak_bytes {
                measure.peak.push(peak);
            }
        }
        if keep && let Some(zsample) = &zsample {
            if matches(workload, zsample) {
                measure.zsh_wall.push(zsample.wall_us);
            } else {
                measure.zsh_mismatches.push(scrub(
                    &format!(
                        "sample {} status {} stdout {} stderr {}",
                        index - WARMUPS + 1,
                        zsample.status,
                        escape(&zsample.stdout),
                        escape(&zsample.stderr)
                    ),
                    hide,
                ));
            }
        }
        let _ = (&warm_home, &zsh_warm);
        if keep {
            eprintln!(
                "bench {} {}/{} wall_ms={}",
                workload.name,
                index - WARMUPS + 1,
                MEASURED,
                format_us(sample.wall_us)
            );
        }
    }
    Ok(measure)
}

fn keybench_codes(zeta: &Path, forks: &Path) -> (Vec<i32>, String) {
    let mut codes = Vec::new();
    let mut log = String::new();
    for attempt in 1..=CONFIRM {
        match keybench_once(zeta, forks) {
            Ok((code, text)) => {
                eprintln!("bench keybench attempt {attempt} exit {code}");
                log.push_str(&format!("\n--- attempt {attempt} exit {code} ---\n{text}"));
                let failed_gate = code == 1;
                codes.push(code);
                if !failed_gate {
                    break;
                }
            }
            Err(error) => {
                eprintln!("bench keybench attempt {attempt} error {error}");
                log.push_str(&format!("\n--- attempt {attempt} error ---\n{error}"));
                codes.push(2);
                break;
            }
        }
    }
    (codes, log)
}

fn keybench_once(zeta: &Path, forks: &Path) -> io::Result<(i32, String)> {
    let exe = env::current_exe()?;
    let output = Command::new(exe)
        .arg("keybench")
        .env("ZSH_FORKS", forks)
        .env("ZETA_KEYBENCH_BIN", zeta)
        .output()?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    if !output.stderr.is_empty() {
        text.push('\n');
        text.push_str(&String::from_utf8_lossy(&output.stderr));
    }
    Ok((output.status.code().unwrap_or(1), text))
}

fn paired_stats(zeta: Option<u128>, zsh: Option<u128>, matched: bool) -> String {
    let ratio = match (zeta, zsh) {
        (Some(a), Some(b)) if matched && b > 0 => format!("{:.3}", a as f64 / b as f64),
        _ => "n/a".into(),
    };
    format!(
        "{} | {} | {}",
        zeta.map(format_us).unwrap_or_else(|| "n/a".into()),
        zsh.map(format_us).unwrap_or_else(|| "n/a".into()),
        ratio
    )
}

fn opt_stat(values: &[u128]) -> (Option<u128>, Option<u128>) {
    (median(values), percentile(values, 95))
}

fn opt_peak(values: &[u64]) -> (Option<u64>, Option<u64>) {
    let as_u128: Vec<u128> = values.iter().copied().map(u128::from).collect();
    (
        median(&as_u128).map(|n| n as u64),
        percentile(&as_u128, 95).map(|n| n as u64),
    )
}

#[derive(Clone, Copy)]
struct Report<'a> {
    revision: &'a str,
    dirty: &'a str,
    fork_revision: &'a str,
    completion: &'a str,
    host: &'a str,
    rustc: &'a str,
    cargo: &'a str,
    zsh: Option<&'a PathBuf>,
    key_codes: &'a [i32],
    key_log: &'a str,
    hide: &'a [String],
}

fn render(report: &Report<'_>, rows: &[Row]) -> String {
    let Report {
        revision,
        dirty,
        fork_revision,
        completion,
        host,
        rustc,
        cargo,
        zsh,
        key_codes,
        key_log,
        hide,
    } = *report;
    let mut candidates = Vec::new();
    for row in rows {
        if let Some(base) = row.workload.baseline_us
            && row.measure.mismatches.is_empty()
            && let Some(&median_us) = row.repeats.first()
        {
            let ratio = median_us.saturating_mul(1000) / base.max(1);
            candidates.push(Candidate {
                name: row.workload.name,
                ratio_millis: ratio,
                repeats: row.repeats.clone(),
                baseline_us: base,
            });
        }
    }
    let ranked = rank(&candidates);
    let mut text = String::new();
    text.push_str("# Zeta 1.0 offline benchmarks\n\n");
    text.push_str("T384. Operator series from the performance proposal in [1.0-GAPS.md](1.0-GAPS.md). This file records measurements. It does not change shell behavior.\n\n");
    text.push_str("## Revision, host and command\n\n");
    text.push_str(&format!("- Zeta revision: `{revision}`\n"));
    let worktree = if dirty.is_empty() {
        "clean".to_string()
    } else if dirty == "unknown" {
        "unknown".to_string()
    } else {
        format!("dirty\n```\n{}\n```", scrub(dirty, hide))
    };
    text.push_str(&format!("- Worktree: {worktree}\n"));
    text.push_str(&format!(
        "- Fork checkout: `{fork_revision}` (function bodies from `{PIN}`, compinit/compdump/compaudit from `{completion}`)\n"
    ));
    text.push_str("- Optimization: ");
    text.push_str(release_note(include_str!("../../Cargo.toml")));
    text.push_str("\n- Terminal: non-interactive console for the script series. keybench uses a pseudo-terminal.\n");
    text.push_str("- Command: `cargo run --locked --offline --release -p xtask -- bench`\n");
    text.push_str("- Each sample: `zeta -f -c <script>` with `LC_ALL=C`, `TZ=UTC`, empty `HOME` and `ZDOTDIR`, and a fixed search path. Fixtures are prepared before the timed samples. Five warmups are discarded. Thirty samples are kept. OS file cache is not dropped.\n");
    if zsh.is_some() {
        text.push_str("- A local zsh was found. Each measured sample also runs that zsh with the same script. Startup order alternates by sample index.\n");
    } else {
        text.push_str("- No local zsh binary was found. Samples are zeta only.\n");
    }
    text.push_str("\n### Host\n\n```\n");
    text.push_str(&scrub(host, hide));
    if !host.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("```\n\n### Compiler\n\n```\n");
    text.push_str(&scrub(rustc, hide));
    text.push_str("\n```\n\n```\n");
    text.push_str(&scrub(cargo, hide));
    text.push_str("\n```\n\n");
    text.push_str("CPU time is the process total processor time from a side observer, in milliseconds. Peak resident memory is `PeakWorkingSet64` in bytes, the high-water mark on a successful observation. A sample the observer never sees counts as unobserved. Short processes, especially startup, often finish before the first observation.\n\n");
    text.push_str("## Series\n\n");
    text.push_str("| Workload | Cache | Matched | Median wall ms | p95 wall ms | Median CPU ms | p95 CPU ms | CPU observed | Median peak bytes | p95 peak bytes | Peak observed | Comparable |\n");
    text.push_str("|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|\n");
    for row in rows {
        let comparable = row.measure.mismatches.is_empty() && row.measure.wall.len() == MEASURED;
        let (med, p95) = opt_stat(&row.measure.wall);
        let (cmed, cp95) = opt_stat(&row.measure.cpu);
        let (pmed, pp95) = opt_peak(&row.measure.peak);
        text.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            row.workload.name,
            cache_name(row.workload.cache),
            row.measure.wall.len(),
            med.map(format_us).unwrap_or_else(|| "n/a".into()),
            p95.map(format_us).unwrap_or_else(|| "n/a".into()),
            cmed.map(format_us).unwrap_or_else(|| "n/a".into()),
            cp95.map(format_us).unwrap_or_else(|| "n/a".into()),
            row.measure.cpu.len(),
            pmed.map(|n| n.to_string()).unwrap_or_else(|| "n/a".into()),
            pp95.map(|n| n.to_string()).unwrap_or_else(|| "n/a".into()),
            row.measure.peak.len(),
            if comparable { "yes" } else { "no" }
        ));
    }
    text.push_str("\n## Scripts and checks\n\n");
    for row in rows {
        text.push_str(&format!(
            "- `{}` (cache {}): `{}`\n  Check: status {}, stdout `{}`, stderr `{}`{}.\n",
            row.workload.name,
            cache_name(row.workload.cache),
            row.workload.script,
            row.workload.status,
            escape(row.workload.stdout),
            escape(row.workload.stderr),
            if row.workload.dump {
                " Dump file `.zcompdump` must be a non-empty file"
            } else {
                ""
            }
        ));
    }
    text.push_str("\nCompletion uses `FPATH` set to a private copy of the pinned reviewed function files (flat directory, basenames from `tools/zsh-functions.list`) and a private copy of `zsh-completions/src`, in that order. Inheritance on those directories is removed and only the current user is granted access, so compaudit is not judging the machine temp directory. Cold samples use a fresh home, cache and dump. Warm samples reuse one dump created before the warmups.\n\n");
    text.push_str("Glob runs with the working directory set to a tree prepared beforehand: 100 directories, each with 100 `.txt` files and 100 `.bin` files.\n\n");
    text.push_str("## Output mismatches\n\n");
    let mut any_mismatch = false;
    for row in rows {
        if row.measure.mismatches.is_empty() && row.measure.zsh_mismatches.is_empty() {
            continue;
        }
        any_mismatch = true;
        text.push_str(&format!("### {}\n\n", row.workload.name));
        for line in row.measure.mismatches.iter().take(12) {
            text.push_str(&format!("- zeta: {line}\n"));
        }
        if row.measure.mismatches.len() > 12 {
            text.push_str(&format!(
                "- zeta: {} further mismatches omitted\n",
                row.measure.mismatches.len() - 12
            ));
        }
        for line in row.measure.zsh_mismatches.iter().take(12) {
            text.push_str(&format!("- zsh: {line}\n"));
        }
    }
    if !any_mismatch {
        text.push_str("None. Every kept zeta sample matched the check.\n");
    }
    text.push_str("\n## Zeta and zsh\n\n");
    if zsh.is_none() {
        text.push_str("No paired ratio. No local zsh participated.\n");
    } else {
        text.push_str("| Workload | Zeta median ms | Zsh median ms | Median ratio | Zeta p95 ms | Zsh p95 ms | p95 ratio |\n|---|---:|---:|---:|---:|---:|---:|\n");
        for row in rows {
            let m = &row.measure;
            let (z, zp) = opt_stat(&m.wall);
            let (n, np) = opt_stat(&m.zsh_wall);
            let matched = m.mismatches.is_empty()
                && m.zsh_mismatches.is_empty()
                && m.wall.len() == MEASURED
                && m.zsh_wall.len() == MEASURED;
            text.push_str(&format!(
                "| {} | {} | {} |\n",
                row.workload.name,
                paired_stats(z, n, matched),
                paired_stats(zp, np, matched)
            ));
        }
    }
    text.push_str("\n## Reproducible regressions\n\n");
    text.push_str("A regression is a comparable series (30 matched samples, no mismatch) whose median wall time is more than 25% above the named zeta baseline, confirmed by three medians. The 25% band is the same allowance keybench uses against its stored gates. There is no earlier same-host median series in the tree. The only numeric zeta baselines are the T77 single-shot compinit figures.\n\n");
    if ranked.is_empty() {
        text.push_str("None confirmed.\n");
        for row in rows {
            if let Some(base) = row.workload.baseline_us {
                text.push_str(&format!(
                    "- `{}`: repeats [{}] against baseline {} ms ({}).\n",
                    row.workload.name,
                    row.repeats
                        .iter()
                        .map(|n| format_us(*n))
                        .collect::<Vec<_>>()
                        .join(", "),
                    format_us(base),
                    row.workload.baseline_note
                ));
            }
        }
    } else {
        text.push_str("Ranked by first-median / baseline, largest first.\n\n");
        for (index, item) in ranked.iter().enumerate() {
            text.push_str(&format!(
                "{}. `{}` ratio {:.3} (medians {} ms, baseline {} ms)\n",
                index + 1,
                item.name,
                item.ratio_millis as f64 / 1000.0,
                item.repeats
                    .iter()
                    .map(|n| format_us(*n))
                    .collect::<Vec<_>>()
                    .join(", "),
                format_us(item.baseline_us)
            ));
        }
    }
    text.push_str("\n## Interactive key trace\n\n");
    text.push_str("Command: the same binary with argument `keybench`, `ZSH_FORKS` pointed at the local fork checkouts, and `ZETA_KEYBENCH_BIN` pointed at this release zeta. For matched 150 ms trials the first-write rows give startup to settled prompt and PTY input-to-first-write times in ms for each key of `echo history-li`. The gates use the last write.\n\n");
    text.push_str(&format!(
        "Exit codes in order (a gate failure is 1 and is repeated up to three times; any other non-zero stops): `{}`.\n",
        if key_codes.is_empty() {
            "not run".into()
        } else {
            key_codes
                .iter()
                .map(|c| c.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        }
    ));
    let shown = scrub(key_log, hide);
    // Retain first-write rows from all three attempts, including native zsh.
    const LOG_LIMIT: usize = 32_000;
    let shown = if shown.chars().count() > LOG_LIMIT {
        let end = shown
            .char_indices()
            .nth(LOG_LIMIT)
            .map(|(index, _)| index)
            .unwrap_or(shown.len());
        format!("{}...\n", &shown[..end])
    } else {
        shown
    };
    text.push_str("\nHarness output:\n\n```\n");
    text.push_str(&shown);
    if !shown.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("```\n");
    text.push_str("\n## Not measured\n\n");
    text.push_str("- Repaint byte counts, and p50/p95 over 30 identical key traces. keybench does not emit them.\n");
    text.push_str("- CPU time and peak resident memory for samples the observer did not see. Wall time is still recorded.\n");
    text.push_str("- A same-host previous median for startup, arithmetic, array and glob. No regression rank is possible for those until a later series repeats this method.\n");
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn median_and_p95_use_sorted_nearest_rank() {
        assert_eq!(median(&[10, 30, 20]), Some(20));
        assert_eq!(median(&[1, 2, 3, 4]), Some(2));
        assert_eq!(percentile(&[10, 20, 30], 50), Some(20));
        assert_eq!(percentile(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10], 95), Some(10));
        assert_eq!(percentile(&[], 95), None);
        assert_eq!(median(&[]), None);
    }

    #[test]
    fn meter_ticks_are_microseconds() {
        assert_eq!(parse_meter("10000 4096\r\n"), Some((1000, 4096)));
        assert_eq!(parse_meter("miss"), None);
        assert_eq!(parse_meter("1"), None);
        assert_eq!(observe(0, 0), (None, None));
        assert_eq!(observe(15, 4096), (Some(15), Some(4096)));
    }

    #[test]
    fn exactly_25_percent_is_not_a_regression() {
        assert!(!slower_than_baseline(125, 100));
        assert!(slower_than_baseline(126, 100));
        assert!(!slower_than_baseline(100, 100));
        assert!(!slower_than_baseline(T77_WARM_US, T77_WARM_US));
        assert!(slower_than_baseline(
            T77_WARM_US + T77_WARM_US / 4 + 1,
            T77_WARM_US
        ));
    }

    #[test]
    fn a_single_slow_sample_is_not_a_ranked_regression() {
        let once = Candidate {
            name: "compinit-cold",
            ratio_millis: 2000,
            repeats: vec![200],
            baseline_us: 100,
        };
        assert!(rank(&[once]).is_empty());
        let noisy = Candidate {
            name: "compinit-warm",
            ratio_millis: 3000,
            repeats: vec![200, 200, 100],
            baseline_us: 100,
        };
        assert!(rank(&[noisy]).is_empty());
        let cold = Candidate {
            name: "compinit-cold",
            ratio_millis: 5000,
            repeats: vec![500, 480, 470],
            baseline_us: 100,
        };
        let warm = Candidate {
            name: "compinit-warm",
            ratio_millis: 2000,
            repeats: vec![200, 190, 180],
            baseline_us: 100,
        };
        let items = [warm, cold];
        let ranked = rank(&items);
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].name, "compinit-cold");
        assert_eq!(ranked[1].name, "compinit-warm");
    }

    #[test]
    fn workloads_keep_the_gap_scripts_and_sample_counts() {
        assert_eq!(WARMUPS, 5);
        assert_eq!(MEASURED, 30);
        assert_eq!(CONFIRM, 3);
        let specs = workloads();
        assert_eq!(specs[0].script, ":");
        assert_eq!(specs[0].stdout, b"");
        assert_eq!(specs[0].status, 0);
        assert_eq!(
            specs[1].script,
            "integer i s=0; for ((i=1;i<=10000;i++)); do ((s+=i)); done; print -r -- $s"
        );
        assert_eq!(specs[1].stdout, b"50005000\n");
        assert_eq!(
            specs[2].script,
            "a=( {1..1000} ); for i in {1..100}; do b=( ${(On)a} ); done; print -r -- $#b $b[1]"
        );
        assert_eq!(specs[2].stdout, b"1000 1000\n");
        assert_eq!(specs[3].script, "a=(tree/**/*.txt(.N)); print -r -- $#a");
        assert_eq!(specs[3].stdout, b"10000\n");
        assert_eq!(
            specs[4].script,
            "autoload -Uz compinit; compinit -d \"$HOME/.zcompdump\""
        );
        assert!(specs[4].dump);
        assert_eq!(specs[4].cache, Cache::Cold);
        assert_eq!(specs[5].cache, Cache::Warm);
        assert_eq!(specs[4].baseline_us, Some(T77_COLD_US));
        assert_eq!(specs[5].baseline_us, Some(T77_WARM_US));
    }

    #[test]
    fn timing_summary_drops_when_nothing_matched() {
        assert_eq!(median(&[]), None);
        assert_eq!(percentile(&[], 95), None);
    }

    #[test]
    fn escape_keeps_mismatch_lines_on_one_line() {
        assert_eq!(escape(b"50005000\n"), "50005000\\n");
        assert!(escape(b"ab\rcd").contains("\\r"));
    }

    #[test]
    fn dump_check_sentence_ends_once() {
        let mut specs = workloads();
        let cold = specs.swap_remove(4);
        let startup = specs.swap_remove(0);
        assert!(cold.dump);
        assert!(!startup.dump);
        let row = |workload| Row {
            workload,
            measure: Measure {
                wall: Vec::new(),
                cpu: Vec::new(),
                peak: Vec::new(),
                mismatches: Vec::new(),
                zsh_wall: Vec::new(),
                zsh_mismatches: Vec::new(),
            },
            repeats: Vec::new(),
        };
        let text = render(
            &Report {
                revision: "rev",
                dirty: "",
                fork_revision: "fork",
                completion: PIN,
                host: "CPU=x\n",
                rustc: "rustc",
                cargo: "cargo",
                zsh: None,
                key_codes: &[],
                key_log: "",
                hide: &[],
            },
            &[row(startup), row(cold)],
        );
        assert!(text.contains("stderr ``.\n"));
        assert!(text.contains("Dump file `.zcompdump` must be a non-empty file.\n"));
        assert!(!text.contains("file.."));
    }

    #[test]
    fn compatible_completion_is_shared_without_replacing_other_functions() {
        assert_eq!(pin_for_version("zsh 5.9 (x86_64-ubuntu-linux-gnu)"), ZSH_59);
        assert_eq!(pin_for_version("zsh 5.9.1"), PIN);
        for file in [
            "Completion/compinit",
            "Completion/compdump",
            "Completion/compaudit",
        ] {
            assert_eq!(function_pin(file, ZSH_59), ZSH_59);
            assert_eq!(function_pin(file, PIN), PIN);
        }
        assert_eq!(function_pin("Functions/Misc/colors", ZSH_59), PIN);
    }

    #[test]
    fn paired_ratios_require_complete_matches_and_nonzero_reference() {
        assert_eq!(
            paired_stats(Some(1200), Some(2400), true),
            "1.200 | 2.400 | 0.500"
        );
        assert_eq!(
            paired_stats(Some(1200), Some(2400), false),
            "1.200 | 2.400 | n/a"
        );
        assert_eq!(
            paired_stats(Some(1200), Some(0), true),
            "1.200 | 0.000 | n/a"
        );
    }

    #[test]
    fn reviewed_library_lists_compinit_and_release_profile_is_reported() {
        let list = include_str!("../../tools/zsh-functions.list");
        assert!(list.lines().any(|line| line == "Completion/compinit"));
        let manifest = include_str!("../../Cargo.toml");
        assert_eq!(
            release_note(manifest),
            "see [profile.release] in Cargo.toml"
        );
        assert!(release_note("").contains("cargo release defaults"));
        assert_eq!(
            scrub(r"C:\Users\example\tree", &[r"C:\Users\example".into()]),
            r"<path>\tree"
        );
    }
}
