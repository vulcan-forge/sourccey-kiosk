"""Guard the robot's pinned, headless SDK build without fetching packages."""
import tomllib
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SDK = "https://github.com/vulcan-forge/vulcan-sdk.git"


class SdkDependencies(unittest.TestCase):
    def test_one_revision_for_driver_code_and_test_fixtures(self):
        manifest = tomllib.loads((ROOT / "Cargo.toml").read_text())
        deps = [
            spec
            for section in ("dependencies", "dev-dependencies")
            for name, spec in manifest[section].items()
            if name.startswith("vulcan-")
        ]
        self.assertTrue(deps)
        revision = deps[0]["rev"]
        self.assertRegex(revision, r"^[0-9a-f]{40}$")
        for dep in deps:
            self.assertEqual(dep["git"], SDK)
            self.assertEqual(dep["rev"], revision)
        lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
        sources = {
            package["source"] for package in lock["package"]
            if package["name"].startswith("vulcan-")
        }
        self.assertEqual(sources, {f"git+{SDK}?rev={revision}#{revision}"})

    def test_host_stays_headless(self):
        lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
        names = {package["name"] for package in lock["package"]}
        desktop = {"vulcan-client", "vulcan-recording", "vulcan-vr-recording",
                   "vulcan-ai", "vulcan-packages", "arrow", "parquet", "gtk4"}
        self.assertFalse(names & desktop, sorted(names & desktop))
        self.assertTrue({"vulcan-feetech", "vulcan-connector", "vulcan-camera"} <= names)
