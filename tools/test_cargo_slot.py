import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest


SLOT = Path(__file__).resolve().parents[1] / "scripts/cargo-slot.sh"


@unittest.skipUnless(sys.platform.startswith("linux") and shutil.which("flock"), "requires Linux flock")
class CargoSlotTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.lock = Path(directory.name) / "cargo.lock"
        self.env = dict(os.environ, IMPERIALISM_CARGO_SLOT=str(self.lock))
        self.env.pop("IMPERIALISM_CARGO_SLOT_HELD", None)
        self.env.pop("IMPERIALISM_CARGO_MIN_KIB", None)

    def run_slot(self, *command):
        return subprocess.run([SLOT, *command], env=self.env, text=True, capture_output=True)

    def test_contention_exits_75_and_the_slot_can_be_reused_after_release(self):
        import fcntl

        with self.lock.open("wb") as holder:
            fcntl.flock(holder, fcntl.LOCK_EX)
            busy = self.run_slot("true")
            self.assertEqual(busy.returncode, 75)
            self.assertIn("holds", busy.stderr)
        self.assertEqual(self.run_slot("true").returncode, 0)

    def test_nested_calls_keep_the_same_lock_and_propagate_child_status(self):
        result = self.run_slot(SLOT, "sh", "-c", 'printf "%s\n" "$CARGO_BUILD_JOBS"; exit 42')
        self.assertEqual(result.returncode, 42)
        self.assertEqual(result.stdout.strip(), "1")

    def test_invalid_minimum_memory_has_a_clear_error(self):
        self.env["IMPERIALISM_CARGO_MIN_KIB"] = "invalid"
        result = self.run_slot("true")
        self.assertEqual(result.returncode, 2)
        self.assertIn("IMPERIALISM_CARGO_MIN_KIB", result.stderr)
