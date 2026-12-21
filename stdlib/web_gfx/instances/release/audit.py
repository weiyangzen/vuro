# SPDX-License-Identifier: Apache-2.0
"""Rebuild the three certified digest groups from local files only."""
from hashlib import file_digest, sha256
from pathlib import Path
import json
import re
import stat

executable = {
    'platform/vuro_cli_web_compiler/dist/install.sh',
    'platform/vuro_cli_web_compiler/dist/npm/bin/vuro.mjs',
    'platform/vuro_web_cli/target/release/vuro-web',
    'verify/gates/M-014.sh', 'verify/gates/M-017.sh',
    *(f'verify/gates/VGL-{i:03}.sh' for i in range(1, 6))
}


def contents(folder, skip_build=False):
    assert stat.S_ISDIR(folder.lstat().st_mode), folder
    for item in folder.iterdir():
        if item.is_dir():
            assert not item.is_symlink(), item
            if skip_build and item.name == 'target':
                continue
            yield from contents(item)
        else:
            yield item


def plain(item):
    info = item.lstat()
    assert stat.S_ISREG(info.st_mode) and info.st_nlink == 1, item


def frozen(item):
    plain(item)
    mode = 0o755 if str(item) in executable else 0o644
    assert stat.S_IMODE(item.stat().st_mode) == mode, item
    with item.open('rb') as stream:
        return file_digest(stream, 'sha256').hexdigest()


def group(names, paths, count, expected):
    for name in names.split():
        paths.extend(contents(Path('platform') / name, True))
    digests = {str(p): frozen(p) for p in map(Path, paths)}
    packed = json.dumps(digests, sort_keys=True, separators=(',', ':')).encode()
    assert len(digests) == count and sha256(packed).hexdigest() == expected, 'freeze drift'


group('vuro_v15_unified linear_contract_checker vuro_v15_codegen verify_ir_tv wgsl_backend vuro_cli_web_compiler',
      ['blueprint_stack.json', 'verify/gates/M-014.sh', 'verify/gates/M-017.sh',
       'docs/open_seams/ring0_ring1_policy_v33.json'], 65,
      '9aeaa92b725527293bb0eec263de32e9b662a1a014273bd88006e602f90c2e77')
group('vuro_web_ir vuro_wasm_simd_opt glsl300_backend vuro_webgl2_rt vuro_web_cli',
      [f'verify/gates/VGL-{i:03}.sh' for i in range(1, 6)], 49,
      '33fad5b0ced00bed9710890fc8958efec1fac3c42f36e4b0aa8d4ddf23c145ee')
wave = Path('platform/vuro_web_cli/target/wave1')
group('', ['platform/vuro_web_cli/target/release/vuro-web', 'platform/vuro_webgl2_rt/vuro_webgl2_executor.mjs',
           wave / 'manifest.json'], 3, '556d8b54c15e3b6abeb6457e69208e0b9096f65078bec0cd08c3b5545dca472d')
expected = {'manifest.json'}
for row in json.loads((wave / 'manifest.json').read_bytes())['artifacts']:
    item = wave / row['path']
    assert item.parent == wave and item.name not in expected
    expected.add(item.name)
    assert frozen(item) == row['sha256'] and item.stat().st_size == row['bytes'], item
assert {p.name for p in contents(wave)} == expected
print('Frozen sources, modes and artifacts PASS (65 + 49 + 3)')

root = Path('platform/web_instances')
parts = ['classify','pack','atlas','release']
assert {p.name for p in root.iterdir()} == set(parts)
for i, (part, cap) in enumerate(zip(parts, (1600, 2000, 2100, 3000)), 1):
    gate = Path(f'verify/gates/VGL5-{i:03}.sh')
    assert stat.S_IMODE(gate.stat().st_mode) == 0o755
    total = 0
    for item in [gate, *contents(root / part)]:
        plain(item)
        body = item.read_text()
        lines = body.splitlines()
        total += len(lines)
        if item.suffix == '.json':
            json.loads(body)
        else:
            prefix = {'.py':'#', '.sh':'#', '.mjs':'//', '.vuro':'//'}[item.suffix]
            assert lines[0] == prefix + ' SPDX-License-Identifier: Apache-2.0', item
        if item.suffix == '.mjs':
            for spec in re.findall(r'''(?:from\s+|import\s*\(\s*)['"]([^'"]+)['"]''', body):
                if spec.startswith('node:'):
                    continue
                path = (item.parent / spec).resolve(strict=True)
                assert spec.startswith('.') and path.is_relative_to(root.resolve()), item
        assert not any(bytes.fromhex(code).decode() in body.lower()
                       for code in ('746172676574732f','2f75736572732f')), item
    assert 0 < total < cap, (part, total)
    print(f'VGL5-{i:03} {part} LOC {total} < {cap}')
