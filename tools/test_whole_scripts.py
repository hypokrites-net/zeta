"""In-process checks for the whole-script comparison, without invoking shells."""

from pathlib import Path
import tempfile
import unittest

from whole_scripts import differences, snapshot


def answer(**changes):
    values = dict(source='same', status=0, stdout='', stderr='', files={})
    return {**values, **changes}


class ComparisonTests(unittest.TestCase):
    def test_distinct_streams_and_exit_status(self):
        left = answer(stdout=b'2026'.hex(), stderr=b'ERR'.hex())
        right = answer(status=1, stdout=b'2027'.hex(), stderr=b'err'.hex())
        self.assertEqual([line.split()[0] for line in differences(left, right)],
                         ['status', 'stdout', 'stderr'])

    def test_file_only_changes(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root / 'data').write_bytes(b'\x00a')
            (root / 'empty').mkdir()
            before = answer(files=snapshot(root))
            (root / 'data').write_bytes(b'\x00b')
            (root / 'empty').rename(root / 'new')
            after = answer(files=snapshot(root))
            self.assertEqual([line.split()[0] for line in differences(before, after)],
                             ['data', 'empty', 'new'])

    def test_require_both_hosts_to_support_modes(self):
        def file(mode):
            return answer(files={'x': ['file', 'same', mode]})
        self.assertTrue(list(differences(file(0o644), file(0o755))))
        self.assertEqual(list(differences(file(0o644), file(None))), [])

    def test_stale_reference(self):
        with self.assertRaises(ValueError):
            list(differences(answer(), answer(source='changed')))
