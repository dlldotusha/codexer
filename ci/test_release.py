"""Check the display version, tag and encoded release asset URLs."""
import unittest

from dist import release_base, version_info


class ReleaseTests(unittest.TestCase):
    def test_release_zero_changes_only_the_hash(self):
        for short in ("abcdef0", "0123456", "0000000"):
            sha = short + "0" * 57
            expected = "v0#" + short
            self.assertEqual(version_info("", sha), ("0.0.0", expected))
            self.assertEqual(version_info(expected, sha), ("0.0.0", expected))
            self.assertEqual(release_base(expected),
                             "https://github.com/dlldotusha/codexer/releases/download/v0%23" + short)

    def test_reject_incorrect_tags(self):
        for tag in ("v1#abcdef0", "v0#abcdef1", "v0#abcdef", "v0.0.0"):
            with self.assertRaises(ValueError):
                version_info(tag, "abcdef0" + "0" * 33)
