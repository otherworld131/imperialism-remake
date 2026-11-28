#!/usr/bin/env python3
"""Build and run campaign variants with isolated Cargo targets and recorded provenance."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile


ROOT = Path(__file__).resolve().parents[1]
SLOT = ROOT / "scripts/cargo-slot.sh"


def sha256(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def git(*args):
    return subprocess.check_output(["git", "-C", ROOT, *args]).decode().strip()


def source_identity(base, patch):
    return {
        "base_sha": git("rev-parse", "--verify", "--end-of-options", f"{base}^{{commit}}"),
        "patch_sha256": hashlib.sha256(patch).hexdigest(),
    }


def build(args):
    patch = args.patch.read_bytes() if args.patch else b""
    metadata = source_identity(args.base, patch)
    output = args.output.resolve()
    output.mkdir()
    source = output / "source"
    source.mkdir()
    target = output / "target"
    with tempfile.TemporaryFile() as archive:
        subprocess.run(["git", "-C", ROOT, "archive", metadata["base_sha"]], stdout=archive, check=True)
        archive.seek(0)
        with tarfile.open(fileobj=archive, mode="r:") as tar:
            tar.extractall(source, filter="data")
    if patch:
        env = dict(os.environ, GIT_CEILING_DIRECTORIES=str(output))
        subprocess.run(["git", "apply", "--no-index", "-"], cwd=source, input=patch, env=env, check=True)
    env = dict(os.environ, CARGO_BUILD_BUILD_DIR=str(target))
    # Python closes inherited descriptors unless they are passed explicitly.
    slot_fd = (9,) if env.get("IMPERIALISM_CARGO_SLOT_HELD") == "1" and Path("/dev/fd/9").exists() else ()
    try:
        subprocess.run(
            [SLOT, "cargo", "build", "--locked", "--release", "--bin", "imperialism", "--target-dir", target],
            cwd=source, env=env, pass_fds=slot_fd, check=True,
        )
    except subprocess.CalledProcessError as error:
        if error.returncode == 75:
            shutil.rmtree(output)
        raise
    binary = target / "release/imperialism"
    metadata["executable_sha256"] = sha256(binary)
    (output / "build.json").write_text(json.dumps(metadata, indent=2) + "\n")


def verified_build(directory):
    directory = directory.resolve()
    metadata = json.loads((directory / "build.json").read_text())
    binary = directory / "target/release/imperialism"
    if sha256(binary) != metadata["executable_sha256"]:
        raise ValueError(f"{binary}: executable changed after its build was recorded")
    return binary, metadata


def compare(args):
    variants = {
        "baseline": (args.baseline, args.baseline_base, args.baseline_patch),
        "candidate": (args.candidate, args.candidate_base, args.candidate_patch),
    }
    checked = {}
    for label, (directory, base, patch) in variants.items():
        expected = source_identity(base, patch.read_bytes() if patch else b"")
        _, metadata = verified_build(directory)
        for key, value in expected.items():
            if metadata[key] != value:
                raise ValueError(f"{label}: {key} differs from the requested build")
        checked[label] = metadata
    if args.expect_different and checked["baseline"]["executable_sha256"] == checked["candidate"]["executable_sha256"]:
        raise ValueError("variants expected to differ have the same executable SHA-256")
    output = args.output.resolve()
    manifest = args.manifest.read_bytes()
    manifest_digest = hashlib.sha256(manifest).hexdigest()
    output.mkdir()
    manifest_path = output / "manifest.json"
    manifest_path.write_bytes(manifest)
    opening_path = output / "opening.save"
    opening_digest = None
    if args.opening:
        shutil.copyfile(args.opening, opening_path)
        opening_digest = sha256(opening_path)
    for label, (directory, _, _) in variants.items():
        binary, metadata = verified_build(directory)
        if metadata != checked[label]:
            raise ValueError(f"{label}: recorded provenance changed before replay")
        if sha256(manifest_path) != manifest_digest:
            raise ValueError(f"{label}: manifest changed before replay")
        trace = output / f"{label}.jsonl"
        command = [str(binary), "--batch-manifest", str(manifest_path), "--batch-trace", str(trace)]
        record = dict(metadata, manifest_sha256=manifest_digest, command=command)
        if opening_digest is not None:
            if sha256(opening_path) != opening_digest:
                raise ValueError(f"{label}: saved opening changed before replay")
            command.extend(["--batch-opening", str(opening_path)])
            record["opening_sha256"] = opening_digest
        if args.decisions:
            command.append("--batch-decisions")
        (output / f"{label}-provenance.json").write_text(json.dumps(record, indent=2) + "\n")
        with (output / f"{label}.json").open("xb") as summary:
            subprocess.run(command, cwd=directory.resolve() / "source", stdout=summary, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    build_parser = commands.add_parser("build")
    build_parser.add_argument("--base", required=True, help="Git ref to archive")
    build_parser.add_argument("--patch", type=Path, help="Optional git diff --binary patch")
    build_parser.add_argument("--output", type=Path, required=True, help="New build directory")
    compare_parser = commands.add_parser("compare")
    compare_parser.add_argument("--baseline", type=Path, required=True)
    compare_parser.add_argument("--baseline-base", required=True, help="Expected baseline Git ref")
    compare_parser.add_argument("--baseline-patch", type=Path, help="Expected baseline patch, if used")
    compare_parser.add_argument("--candidate", type=Path, required=True)
    compare_parser.add_argument("--candidate-base", required=True, help="Expected candidate Git ref")
    compare_parser.add_argument("--candidate-patch", type=Path, help="Expected candidate patch, if used")
    compare_parser.add_argument("--expect-different", action="store_true")
    compare_parser.add_argument("--manifest", type=Path, required=True)
    compare_parser.add_argument("--opening", type=Path, help="Current-format observer save for both builds")
    compare_parser.add_argument("--decisions", action="store_true", help="Capture decisions in both traces")
    compare_parser.add_argument("--output", type=Path, required=True, help="New replay directory")
    args = parser.parse_args()
    try:
        if args.command == "build":
            build(args)
        else:
            compare(args)
    except subprocess.CalledProcessError as error:
        print(f"campaign build: {error}", file=sys.stderr)
        return error.returncode if error.returncode > 0 else 1
    except (OSError, ValueError, KeyError, tarfile.TarError) as error:
        print(f"campaign build: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
