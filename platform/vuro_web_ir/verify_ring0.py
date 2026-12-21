# SPDX-License-Identifier: Apache-2.0
"""Shared audit for a Wave 1 crate and its gate. Requires Python 3.11+."""
import pathlib
import sys
import tomllib

root = pathlib.Path(__file__).resolve().parents[2]
name, gate, budget = sys.argv[1:]
crate = root / "platform" / name
manifest = tomllib.loads((crate / "Cargo.toml").read_text())
assert manifest["package"]["name"] == name
assert manifest["package"]["license"] == "Apache-2.0"
for scope in [manifest, *manifest.get("target", {}).values()]:
    for section in ("dependencies", "dev-dependencies", "build-dependencies"):
        for key, dep in scope.get(section, {}).items():
            assert isinstance(dep, dict) and set(dep) == {"path"}, (key, dep)
            assert (crate / dep["path"]).resolve() == root / "platform" / key
lock = tomllib.loads((crate / "Cargo.lock").read_text())
for pkg in lock["package"]:
    assert "source" not in pkg, pkg
paths = [root / "verify" / "gates" / gate]
paths.extend(p for p in sorted(crate.rglob("*")) if p.is_file()
             and "target" not in p.parts and p.name != "Cargo.lock")
loc = nonempty = 0
for path in paths:
    text = path.read_text()
    lines = text.splitlines()
    if path.suffix == ".rs":
        assert lines[0] == "// SPDX-License-Identifier: Apache-2.0", path
    for boundary in ("746172676574732f", "7a656e72616365"):
        assert bytes.fromhex(boundary).decode() not in text.lower(), path
    loc += len(lines)
    nonempty += sum(bool(line.strip()) for line in lines)
assert 0 < loc < int(budget), (name, loc, budget)
print(f"{name} Ring-0 PASS, 0 external, LOC {loc} ({nonempty} nonempty) < {budget}")
