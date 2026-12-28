#!/usr/bin/env python3
"""Copy upstream license texts for the locked Apple Silicon dependency graph."""
import json
import pathlib
import shutil
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
metadata = json.loads(subprocess.check_output([
    "cargo", "metadata", "--locked", "--offline",
    "--filter-platform", "aarch64-apple-darwin", "--format-version", "1"
], cwd=ROOT))
resolved = {node["id"] for node in metadata["resolve"]["nodes"]}
packages = sorted(
    (p for p in metadata["packages"] if p["id"] in resolved and p["name"] != "bam"),
    key=lambda p: (p["name"], p["version"]),
)
output = pathlib.Path(sys.argv[1])
output.parent.mkdir(parents=True, exist_ok=True)

def license_texts(directory):
    prefixes = ("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "OFL", "UNLICENSE", "THIRD_PARTY_NOTICE")
    return sorted(
        p for p in directory.iterdir()
        if p.is_file() and p.name.upper().startswith(prefixes)
    )

with tempfile.TemporaryDirectory(dir=output.parent) as work:
    destination = pathlib.Path(work) / "ThirdParty"
    destination.mkdir()
    index = ["# BAM release dependency license texts", "", "| Dependency | License | Text directory |", "|---|---|---|"]
    rune_root = None
    for p in packages:
        folder = pathlib.Path(p["manifest_path"]).parent
        name = f'{p["name"]}-{p["version"]}'
        target = destination / name
        target.mkdir()
        texts = license_texts(folder)
        if p.get("license_file"):
            specified = folder / p["license_file"]
            if specified.is_file() and specified not in texts:
                texts.append(specified)
        if (p.get("source") or "").startswith("git+https://github.com/anomalyco/rune"):
            root = next((a for a in folder.parents if (a / ".git").exists() and (a / "LICENSE").is_file()), None)
            if root is None:
                raise SystemExit(f"Missing Rune workspace license for {name}")
            rune_root = root
            # Shared upstream workspace license, also for crates without one.
            shutil.copyfile(root / "LICENSE", target / "WORKSPACE-LICENSE")
            if (folder / "assets").is_dir():
                texts += license_texts(folder / "assets")
                texts += sorted(f for f in (folder / "assets").iterdir() if f.is_file() and "-LICENSE." in f.name.upper())
        if not texts and not (target / "WORKSPACE-LICENSE").exists():
            raise SystemExit(f"Missing upstream license text for {name}")
        for f in dict.fromkeys(texts):
            shutil.copyfile(f, target / f.name)
        index.append(f'| {name} | {p["license"] or "see license text"} | {name}/ |')
    if rune_root and (rune_root / "THIRD_PARTY_NOTICES.md").is_file():
        shutil.copyfile(rune_root / "THIRD_PARTY_NOTICES.md", destination / "RUNE-THIRD-PARTY-NOTICES.md")
    (destination / "INDEX.md").write_text("\n".join(index)+"\n")
    if output.exists():
        if output.is_symlink() or not output.is_dir():
            raise SystemExit("Unexpected license output path")
        shutil.rmtree(output)
    shutil.move(str(destination), output)
print(f"Collected license texts for {len(packages)} locked dependencies")
