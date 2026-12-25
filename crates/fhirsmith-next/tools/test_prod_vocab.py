#!/usr/bin/env python3
"""Unit tests for tools/prod_vocab.py hot-SSD / cold-HDD CAS lifecycle commands."""
from __future__ import annotations

import contextlib
import hashlib
import io
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path

TOOLS = Path(__file__).resolve().parent
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))

import prod_vocab as pv  # noqa: E402


def _put_cold_blob(cold_cas: Path, data: bytes) -> str:
    sha = hashlib.sha256(data).hexdigest()
    blob = pv.cas_blob_path(cold_cas, sha)
    blob.parent.mkdir(parents=True, exist_ok=True)
    blob.write_bytes(data)
    os.chmod(blob, 0o444)
    return sha


def _run_cli(argv: list[str]) -> tuple[int, str, str]:
    ap = pv.build_parser()
    args = ap.parse_args(argv)
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        rc = args.func(args)
    return rc, out.getvalue(), err.getvalue()


class ProdVocabCasLifecycleTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)
        self.vocab = self.root / "vocab"
        self.cold = self.root / "cold-cas"
        self.ssd = self.root / "ssd-cas"
        (self.vocab / "manifests").mkdir(parents=True)
        (self.cold / "sha256").mkdir(parents=True)
        (self.ssd / "sha256").mkdir(parents=True)

        self.sha_shared = _put_cold_blob(self.cold, b"shared-edition-bytes-" * 50)
        self.sha_gate_only = _put_cold_blob(self.cold, b"gate-only-edition-bytes-" * 80)
        self.sha_other_only = _put_cold_blob(self.cold, b"other-only-edition-bytes-" * 60)

        self.gate_manifest = self.vocab / "manifests" / "gate-t269.json"
        self.gate_manifest.write_text(
            json.dumps(
                {
                    "schema": "tx-cas-editions/1",
                    "name": "gate-t269",
                    "editions": [
                        {
                            "name": "shared.db",
                            "sha256": self.sha_shared,
                            "size": len(b"shared-edition-bytes-" * 50),
                        },
                        {
                            "name": "gate-only.db",
                            "sha256": self.sha_gate_only,
                            "size": len(b"gate-only-edition-bytes-" * 80),
                        },
                    ],
                    "fixtures": {"gate-alias.db": "gate-only.db"},
                },
                indent=2,
            )
            + "\n"
        )

        self.other_manifest = self.vocab / "manifests" / "other-view.json"
        self.other_manifest.write_text(
            json.dumps(
                {
                    "schema": "tx-cas-editions/1",
                    "name": "other-view",
                    "editions": [
                        {
                            "name": "shared.db",
                            "sha256": self.sha_shared,
                            "size": len(b"shared-edition-bytes-" * 50),
                        },
                        {
                            "name": "other-only.db",
                            "sha256": self.sha_other_only,
                            "size": len(b"other-only-edition-bytes-" * 60),
                        },
                    ],
                    "fixtures": {},
                },
                indent=2,
            )
            + "\n"
        )

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def test_resolve_manifest_shortcuts(self) -> None:
        cur_target = self.vocab / "manifests" / "tx-fhir-org-2026-12-14.json"
        cur_target.write_text("{}\n")
        pv.atomic_symlink(self.vocab / "manifests" / "current.json", cur_target.name)

        self.assertEqual(pv.resolve_manifest_arg(None, self.vocab), cur_target.resolve())
        self.assertEqual(pv.resolve_manifest_arg("prod", self.vocab), cur_target.resolve())
        self.assertEqual(pv.resolve_manifest_arg("current", self.vocab), cur_target.resolve())
        self.assertEqual(pv.resolve_manifest_arg("gate", self.vocab), self.gate_manifest.resolve())
        self.assertEqual(pv.resolve_manifest_arg("gate-t269", self.vocab), self.gate_manifest.resolve())
        self.assertEqual(
            pv.resolve_manifest_arg(self.other_manifest, self.vocab),
            self.other_manifest.resolve(),
        )

    def test_hydrate_status_evict_shared_and_rehydrate_roundtrip(self) -> None:
        common = ["--ssd-cas", str(self.ssd), "--cold-cas", str(self.cold), "--vocab-root", str(self.vocab)]

        # Hydrate both views from cold CAS
        rc, out, _ = _run_cli(["hydrate", "gate", *common])
        self.assertEqual(rc, 0)
        self.assertIn("2 editions, 1 fixtures", out)
        self.assertTrue((self.ssd / "gate-editions" / "gate-only.db").is_file())
        self.assertTrue((self.ssd / "gate-editions" / "fixtures" / "gate-alias.db").is_symlink())

        rc, _, _ = _run_cli(["hydrate", "other-view", "--no-warm-js", *common])
        self.assertEqual(rc, 0)
        # Re-point gate symlinks back to gate-t269 so both views coexist cleanly
        pv.atomic_symlink(self.ssd / "gate-editions", "views/gate-t269/editions")
        pv.atomic_symlink(self.ssd / "gate-manifest.json", "views/gate-t269/manifest.json")

        # Status shows both views and 3 SSD blobs
        rc, out, _ = _run_cli(["status", *common])
        self.assertEqual(rc, 0)
        self.assertIn("gate-t269 [gate-editions, gate-manifest.json]", out)
        self.assertIn("other-view", out)
        self.assertIn("3 blobs", out)

        # Dry-run evict gate deletes nothing
        rc, out, _ = _run_cli(["evict", "gate", "--dry-run", "--ssd-cas", str(self.ssd), "--cold-cas", str(self.cold)])
        self.assertEqual(rc, 0)
        self.assertIn("[dry-run] Would evict view(s): gate-t269", out)
        self.assertIn("1 CAS blob(s)", out)
        self.assertTrue((self.ssd / "views" / "gate-t269").is_dir())
        self.assertTrue(pv.cas_blob_path(self.ssd, self.sha_gate_only).is_file())

        # Real evict of gate removes gate-t269 + gate-only blob + gate symlinks, keeps shared blob for other-view
        rc, out, _ = _run_cli(["evict", "gate", "--ssd-cas", str(self.ssd), "--cold-cas", str(self.cold)])
        self.assertEqual(rc, 0)
        self.assertFalse((self.ssd / "views" / "gate-t269").exists())
        self.assertFalse((self.ssd / "gate-editions").exists())
        self.assertFalse((self.ssd / "gate-manifest.json").exists())
        self.assertFalse(pv.cas_blob_path(self.ssd, self.sha_gate_only).exists())
        self.assertTrue(pv.cas_blob_path(self.ssd, self.sha_shared).is_file())
        self.assertTrue((self.ssd / "views" / "other-view" / "editions" / "shared.db").is_file())

        # Re-hydrating gate restores gate-t269 bit-for-bit from cold CAS (1 cached, 1 copied)
        rc, out, _ = _run_cli(["hydrate", "gate", *common])
        self.assertEqual(rc, 0)
        self.assertIn("cached=1, copied=1", out)
        self.assertEqual(
            (self.ssd / "gate-editions" / "gate-only.db").read_bytes(),
            b"gate-only-edition-bytes-" * 80,
        )

    def test_evict_refuses_when_missing_from_cold_cas_unless_archived(self) -> None:
        common = ["--ssd-cas", str(self.ssd), "--cold-cas", str(self.cold), "--vocab-root", str(self.vocab)]
        rc, _, _ = _run_cli(["hydrate", "gate", *common])
        self.assertEqual(rc, 0)

        # Delete cold copy of gate-only blob to simulate unarchived data
        cold_blob = pv.cas_blob_path(self.cold, self.sha_gate_only)
        os.chmod(cold_blob, 0o644)
        cold_blob.unlink()

        # Default evict MUST refuse and leave SSD view untouched
        rc, _, err = _run_cli(["evict", "gate", "--ssd-cas", str(self.ssd), "--cold-cas", str(self.cold)])
        self.assertEqual(rc, 1)
        self.assertIn("Refusing to evict gate-t269", err)
        self.assertTrue((self.ssd / "views" / "gate-t269").is_dir())
        self.assertTrue(pv.cas_blob_path(self.ssd, self.sha_gate_only).is_file())

        # With --archive-missing, it archives the blob back to cold CAS and then evicts cleanly
        rc, out, _ = _run_cli(
            ["evict", "gate", "--archive-missing", "--ssd-cas", str(self.ssd), "--cold-cas", str(self.cold)]
        )
        self.assertEqual(rc, 0)
        self.assertIn("Archiving 1 unarchived blob(s)", out)
        self.assertTrue(cold_blob.is_file())
        self.assertFalse((self.ssd / "views" / "gate-t269").exists())
        self.assertFalse(pv.cas_blob_path(self.ssd, self.sha_gate_only).exists())

    def test_gc_prunes_verified_orphans_and_preserves_unarchived(self) -> None:
        # Put one archived orphan and one unarchived orphan on SSD
        archived_data = b"archived-orphan-" * 20
        sha_archived = _put_cold_blob(self.cold, archived_data)
        pv.cas_ingest([pv.cas_blob_path(self.cold, sha_archived)], sha_archived, self.ssd)

        unarchived_data = b"unarchived-orphan-" * 20
        sha_unarchived = hashlib.sha256(unarchived_data).hexdigest()
        un_blob = pv.cas_blob_path(self.ssd, sha_unarchived)
        un_blob.parent.mkdir(parents=True, exist_ok=True)
        un_blob.write_bytes(unarchived_data)
        os.chmod(un_blob, 0o444)

        rc, out, err = _run_cli(["gc", "--verify-cold-hash", "--ssd-cas", str(self.ssd), "--cold-cas", str(self.cold)])
        self.assertEqual(rc, 1)  # non-zero because 1 orphan was skipped
        self.assertIn("Removed 1 unreferenced blob(s)", out)
        self.assertIn("Skipped 1 unarchived blob(s)", err)
        self.assertFalse(pv.cas_blob_path(self.ssd, sha_archived).exists())
        self.assertTrue(un_blob.is_file())


if __name__ == "__main__":
    unittest.main()
