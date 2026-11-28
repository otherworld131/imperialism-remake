import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import campaign_build


class CampaignBuildTest(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        manifest = self.root / "test-manifest.json"
        manifest.write_text("{}\n")
        self.args = SimpleNamespace(
            baseline=self.root / "a",
            candidate=self.root / "b",
            expect_different=True,
            manifest=manifest,
            opening=None,
            decisions=False,
            output=self.root / "run",
        )

    def variant(self, directory, label):
        binary = directory / "target/release/imperialism"
        binary.parent.mkdir(parents=True)
        (directory / "source").mkdir()
        binary.write_text(f"#!/bin/sh\nprintf '%s\\n' '{label}' > \"$4\"\n")
        binary.chmod(0o755)
        (directory / "build.json").write_text(json.dumps({
            "base_sha": "base",
            "patch_sha256": "patch",
            "executable_sha256": campaign_build.sha256(binary),
        }))
        return binary

    def test_run_records_hashes_and_uses_isolated_executables(self):
        base = self.variant(self.args.baseline, "base")
        candidate = self.variant(self.args.candidate, "candidate")
        campaign_build.compare(self.args)
        digests = set()
        for label, binary in [("baseline", base), ("candidate", candidate)]:
            record = json.loads((self.args.output / f"{label}-provenance.json").read_text())
            self.assertEqual(record["executable_sha256"], campaign_build.sha256(binary))
            self.assertEqual(record["manifest_sha256"], campaign_build.sha256(self.args.manifest))
            self.assertTrue((self.args.output / f"{label}.jsonl").is_file())
            digests.add(record["executable_sha256"])
        self.assertEqual(len(digests), 2)

    def test_equal_or_modified_executables_fail_before_replaying(self):
        self.variant(self.args.baseline, "same")
        candidate = self.variant(self.args.candidate, "same")
        with self.assertRaisesRegex(ValueError, "expected to differ"):
            campaign_build.compare(self.args)
        candidate.write_text("modified")
        with self.assertRaisesRegex(ValueError, "executable changed"):
            campaign_build.compare(self.args)
        self.assertFalse(self.args.output.exists())

    def test_build_reconstructs_archived_and_patched_sources_separately(self):
        repository = self.root / "repository"
        repository.mkdir()

        def git(*args):
            return subprocess.check_output(["git", "-C", repository, *args])

        git("init", "-q")
        source = repository / "source.txt"
        source.write_text("base\n")
        git("add", "source.txt")
        git("-c", "user.name=Test", "-c", "user.email=test@example.com", "commit", "-qm", "base")
        source.write_text("candidate\n")
        source_patch = self.root / "source.patch"
        source_patch.write_bytes(git("diff", "--binary"))
        slot = self.root / "test-slot"
        slot.write_text(
            '#!/bin/sh\nset -eu\ntest "$CARGO_BUILD_BUILD_DIR" = "$8"\n'
            'mkdir -p "$8/release"\ncp source.txt "$8/release/imperialism"\n'
        )
        slot.chmod(0o755)

        with patch.object(campaign_build, "ROOT", repository), patch.object(campaign_build, "SLOT", slot):
            campaign_build.build(SimpleNamespace(base="HEAD", patch=None, output=self.args.baseline))
            campaign_build.build(SimpleNamespace(base="HEAD", patch=source_patch, output=self.args.candidate))
        base, base_metadata = campaign_build.verified_build(self.args.baseline)
        candidate, candidate_metadata = campaign_build.verified_build(self.args.candidate)
        self.assertEqual(base.read_text(), "base\n")
        self.assertEqual(candidate.read_text(), "candidate\n")
        self.assertEqual(base_metadata["base_sha"], candidate_metadata["base_sha"])
        self.assertEqual(candidate_metadata["patch_sha256"], campaign_build.sha256(source_patch))
