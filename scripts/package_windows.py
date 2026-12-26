#!/usr/bin/env python3
"""Build a CPRS Windows plugin package without relying on cpr-plugin's platform map."""
from __future__ import annotations

import argparse
import hashlib
import io
import json
import tarfile
import tempfile
from pathlib import Path

PROTOCOL_VERSION = 7
TARGET = {"os": "windows", "architecture": "x86_64"}


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def normalize_contributes(plugin_id: str, contributes: dict) -> dict:
    stages = {
        "middleware": ["attempt"],
        "management": ["management"],
        "maintenance": ["maintenance"],
    }
    normalized = {}
    for capability, value in contributes.items():
        item = dict(value)
        item["id"] = f"{plugin_id}.{capability}"
        item.setdefault("version", 1)
        item["stages"] = list(item.get("stages") or stages.get(capability, []))
        item.setdefault("inputFormats", [])
        item.setdefault("outputFormats", [])
        normalized[capability] = item
    return normalized


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--output-dir", type=Path, default=Path(__file__).resolve().parents[1] / "dist")
    args = parser.parse_args()

    root = Path(__file__).resolve().parents[1]
    plugin_json_path = root / "plugin.json"
    manifest = json.loads(plugin_json_path.read_text(encoding="utf-8"))
    if "package" in manifest:
        raise SystemExit("author plugin.json must omit package")
    plugin_id = f"{manifest['publisher']}.{manifest['name']}"
    manifest["contributes"] = normalize_contributes(plugin_id, manifest["contributes"])

    files: dict[str, bytes] = {}
    binary = args.binary.read_bytes()
    files[manifest["main"]] = binary
    for relative in manifest.get("resources", {}):
        files[relative] = (root / relative).read_bytes()

    manifest["package"] = {
        "protocolVersion": PROTOCOL_VERSION,
        "target": TARGET,
        "files": {path: sha256(data) for path, data in sorted(files.items())},
    }
    manifest_bytes = (json.dumps(manifest, ensure_ascii=False, indent=2) + "\n").encode("utf-8")
    if len(manifest_bytes) > 64 * 1024:
        raise SystemExit("packaged manifest exceeds 64 KiB")

    args.output_dir.mkdir(parents=True, exist_ok=True)
    archive_path = args.output_dir / f"{plugin_id}-{manifest['version']}-windows-x86_64.tar.gz"
    with tempfile.TemporaryDirectory() as temp:
        staging = Path(temp)
        (staging / "plugin.json").write_bytes(manifest_bytes)
        for path, data in files.items():
            target = staging / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
        with tarfile.open(archive_path, "w:gz", format=tarfile.GNU_FORMAT, compresslevel=9) as tf:
            for path in ["plugin.json", *sorted(files)]:
                tf.add(staging / path, arcname=path, recursive=False)

    digest = sha256(archive_path.read_bytes())
    checksum_path = archive_path.with_name(archive_path.name + ".sha256")
    checksum_path.write_text(f"{digest}  {archive_path.name}\n", encoding="ascii")
    print(archive_path)
    print(checksum_path)
    print(f"sha256={digest}")
    print(f"archive_bytes={archive_path.stat().st_size}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
