"""Operator cache settings used for isolated issues and follow-up runs."""
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from shop import issue_kit


class IssueKitTests(unittest.TestCase):
    def read(self, variables, path=""):
        env = {"AGENT_SHOP_ENV": json.dumps(variables), "AGENT_SHOP_ALSO": path}
        home = Path.home()
        with patch.dict(os.environ, env, clear=True):
            return issue_kit(home)

    def test_shared_cache_and_private_scratch(self):
        with tempfile.TemporaryDirectory() as folder:
            shared = str(Path(folder).resolve())
            values = {"SHARED": shared, "PRIVATE": "$SCRATCH/build"}
            self.assertEqual(self.read(values, shared), (values, [shared]))

    def test_reserved_variables_cannot_supply_grants(self):
        with tempfile.TemporaryDirectory() as folder:
            shared = str(Path(folder).resolve())
            for name in ("PATH", "HOME", "DYLD_LIBRARY_PATH", "AGENT_CONFIG", "OMP_BLOOD_RUN"):
                with self.subTest(name=name):
                    self.assertEqual(self.read({name: shared}), ({}, []))
                    with self.assertRaises(ValueError):
                        self.read({name: shared}, shared)

    def test_reject_unlisted_or_invalid_path(self):
        for path in ("/", str(Path.home()), "relative"):
            with self.subTest(path=path), self.assertRaises(ValueError):
                self.read({"CACHE": path}, path)
        with tempfile.TemporaryDirectory() as folder, self.assertRaises(ValueError):
            self.read({}, str(Path(folder).resolve()))
