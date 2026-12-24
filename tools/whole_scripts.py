"""Run the whole-script corpus, recording or comparing a reference on either host."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import tempfile

import compare_shells


def snapshot(root):
    tree = {}
    for item in sorted(root.rglob('*')):
        name = item.relative_to(root).as_posix()
        if item.is_symlink():
            tree[name] = ['link', os.readlink(item)]
        elif item.is_dir():
            tree[name] = ['directory']
        elif item.is_file():
            tree[name] = ['file', hashlib.sha256(item.read_bytes()).hexdigest()]
        else:
            tree[name] = ['special']
        # Native Windows permissions do not map to POSIX mode bits.
        mode = stat.S_IMODE(item.lstat().st_mode) if os.name == 'posix' else None
        tree[name].append(mode)
    return tree


def run(shell, source, options):
    with tempfile.TemporaryDirectory(prefix='whole-') as folder:
        # Keep shell-private state (including Windows IPC) out of the work tree.
        root = Path(folder) / 'work'
        root.mkdir()
        env = compare_shells.environment(folder, options.path)
        env.update(TZ='UTC', COLUMNS='80', LINES='24', ZETA_NO_CACHE='1')
        if options.fpath:
            env['FPATH'] = options.fpath
        if os.name == 'nt':
            env.update(SystemRoot=os.environ['SystemRoot'], TEMP=folder, TMP=folder,
                       USERPROFILE=folder, LOCALAPPDATA=folder)
        (root / 'run.zsh').write_bytes(source)
        done = subprocess.run(
            [shell, '-f', 'run.zsh'], cwd=root, env=env, timeout=15,
            stdin=subprocess.DEVNULL, capture_output=True, start_new_session=True,
        )
        return dict(source=hashlib.sha256(source).hexdigest(), status=done.returncode,
                    stdout=done.stdout.hex(), stderr=done.stderr.hex(), files=snapshot(root))


def differences(left, right):
    if left['source'] != right['source']:
        raise ValueError('Script changed since recording')
    for key in ('status', 'stdout', 'stderr'):
        a, b = left[key], right[key]
        if a != b:
            if key != 'status':
                a, b = bytes.fromhex(a), bytes.fromhex(b)
            yield f'{key} {a!r} -> {b!r}'
    for name in sorted(left['files'].keys() | right['files'].keys()):
        a, b = left['files'].get(name), right['files'].get(name)
        if a and b and (a[-1] is None or b[-1] is None):
            a, b = a[:-1], b[:-1]
        if a != b:
            yield f'{name} {a!r} -> {b!r}'


def main(args):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('shell', help='shell under test, or the reference with --record')
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument('--record', type=Path, help='write reference answers to JSON')
    mode.add_argument('--against', type=Path, help='compare with recorded answers')
    mode.add_argument('--reference', help='run this shell as the reference')
    parser.add_argument('--only', action='append', help='script name without extension')
    parser.add_argument('--path', default=os.defpath, help='search path for external tools')
    parser.add_argument('--fpath', help='installed zsh function directory')
    options = parser.parse_args(args)
    scripts = sorted(Path(__file__).with_name('whole').glob('*.zsh'))
    if options.only:
        scripts = [p for p in scripts if p.stem in options.only]
        if len(scripts) != len(set(options.only)):
            parser.error('unknown script name')
    if not scripts:
        parser.error('empty corpus')
    answers = json.loads(options.against.read_text(encoding='utf8')) if options.against else {}
    if options.against:
        missing = {p.stem for p in scripts} - answers.keys()
        if missing:
            parser.error(f'missing answers for {sorted(missing)}')
    shell = shutil.which(options.shell)
    reference = shutil.which(options.reference) if options.reference else None
    if not shell or (options.reference and not reference):
        parser.error('shell not found')
    failed = 0
    for script in scripts:
        source = script.read_text(encoding='utf8').encode()
        if not 40 <= len(source.splitlines()) <= 150:
            parser.error(f'{script.name} outside 40..150 lines')
        try:
            if reference:
                answers[script.stem] = run(str(Path(reference).resolve()), source, options)
            actual = run(str(Path(shell).resolve()), source, options)
        except subprocess.TimeoutExpired as exc:
            print(script.stem, 'timeout', exc.cmd[0])
            failed += 1
            continue
        if options.record:
            answers[script.stem] = actual
        else:
            try:
                diff = list(differences(answers[script.stem], actual))
            except ValueError as exc:
                parser.error(f'{script.name}: {exc}')
            if diff:
                print(script.stem, *diff, sep='\n  ')
                failed += 1
    if options.record:
        if not failed:
            options.record.write_text(json.dumps(answers), encoding='utf8')
        print(f'{len(answers)} recorded, {failed} failed')
    else:
        print(f'{failed} of {len(scripts)} differ')
    return int(bool(failed))
