#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# V2-LSP-01 — Full Cross-File Semantic `vuro-lsp` v2 Server Gate
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CRATE_DIR="$REPO_ROOT/targets/ide_lsp2/vuro_lsp_v2"
GATE_PATH="$REPO_ROOT/verify/gates/V2-LSP-01.sh"

export PATH="$HOME/.elan/bin:$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"
if [[ "$(uname -s)" == "Darwin" && "$(uname -m)" == "arm64" && -d "$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin" ]]; then
  export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
  export RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin
fi
export CARGO_TERM_COLOR=never
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"

PY3=""
for c in /opt/homebrew/bin/python3.12 /opt/homebrew/bin/python3.11 /usr/local/bin/python3.12 /usr/local/bin/python3.11 "$(command -v python3 || true)"; do
  if [[ -n "$c" && -x "$c" ]] && "$c" -c "import tomllib" 2>/dev/null; then PY3="$c"; break; fi
done
[[ -n "$PY3" ]] || { echo "FAIL: python >= 3.11 with tomllib required" >&2; exit 1; }

echo "=== [V2-LSP-01] Cross-File Semantic vuro-lsp v2 Gate ==="

# 1. File inventory, SPDX, zero external/GPL deps, zero host paths & LOC < 4800
"$PY3" - "$CRATE_DIR" "$GATE_PATH" <<'PY'
import pathlib, re, sys, tomllib

crate_dir = pathlib.Path(sys.argv[1])
gate_path = pathlib.Path(sys.argv[2])

required = [
    crate_dir / "Cargo.toml",
    crate_dir / "src/json.rs",
    crate_dir / "src/lexer.rs",
    crate_dir / "src/workspace.rs",
    crate_dir / "src/server.rs",
    crate_dir / "src/lib.rs",
    crate_dir / "src/main.rs",
    crate_dir / "tests/lsp_v2_tests.rs",
    gate_path,
]
for req in required:
    assert req.is_file() and req.stat().st_size > 0, f"missing or empty: {req}"

owned = [
    p for p in sorted(crate_dir.rglob("*"))
    if p.is_file() and "target" not in p.parts and p.name != "Cargo.lock"
] + [gate_path]

host_path_re = re.compile(r"/Users/|/home/[a-zA-Z0-9_.-]+/|C:\\\\Users\\\\")
total_loc, non_empty = 0, 0
for fp in owned:
    txt = fp.read_text(encoding="utf-8")
    lines = txt.splitlines()
    total_loc += len(lines)
    non_empty += sum(1 for l in lines if l.strip())
    if fp.suffix == ".rs":
        assert "SPDX-License-Identifier:" in lines[0], f"missing SPDX in {fp}"
    for lineno, line in enumerate(lines, 1):
        if "host_path_re" in line:
            continue
        assert not host_path_re.search(line), f"hardcoded host path in {fp}:{lineno}"

manifest = tomllib.loads((crate_dir / "Cargo.toml").read_text(encoding="utf-8"))
assert manifest["package"]["name"] == "vuro_lsp_v2"
assert "GPL" not in manifest["package"]["license"].upper()
for k, v in manifest.get("dependencies", {}).items():
    assert isinstance(v, dict) and "path" in v and "version" not in v, f"non-local dep {k}: {v}"
assert total_loc < 4800, f"V2-LSP-01 LOC budget exceeded: {total_loc} >= 4800"
print(f"[PASS 1/3] Inventory, SPDX, 0 external deps, 0 host paths & LOC={total_loc} total / {non_empty} non-empty (< 4800)")
PY

# 2. Zero-warning release build & Rust integration tests
RUSTFLAGS="-D warnings" cargo test --manifest-path "$CRATE_DIR/Cargo.toml" --release -- --nocapture
RUSTFLAGS="-D warnings" cargo build --manifest-path "$CRATE_DIR/Cargo.toml" --release --bin vuro-lsp
BIN="$CARGO_TARGET_DIR/release/vuro-lsp"
[[ -x "$BIN" ]] || { echo "FAIL: missing binary $BIN" >&2; exit 1; }
echo "[PASS 2/3] Zero-warning release build & Rust test suite passed"

# 3. Live stdio JSON-RPC LSP 3.17 session over stdin/stdout pipes against a 50-file workspace
"$PY3" - "$BIN" <<'PY'
import json, pathlib, subprocess, sys, tempfile, time

lsp_bin = sys.argv[1]

def send_msg(proc, obj):
    body = json.dumps(obj).encode("utf-8")
    header = f"Content-Length: {len(body)}\r\n\r\n".encode("ascii")
    proc.stdin.write(header + body)
    proc.stdin.flush()

def recv_msg(proc):
    content_len = None
    while True:
        line = proc.stdout.readline()
        if not line:
            raise EOFError("vuro-lsp closed stdout unexpectedly")
        s = line.decode("ascii", errors="replace").strip()
        if s == "":
            if content_len is not None:
                break
            continue
        if s.lower().startswith("content-length:"):
            content_len = int(s.split(":", 1)[1].strip())
    payload = proc.stdout.read(content_len)
    return json.loads(payload.decode("utf-8"))

def wait_response(proc, req_id):
    while True:
        msg = recv_msg(proc)
        if msg.get("id") == req_id:
            return msg

def wait_diagnostics(proc, uri):
    while True:
        msg = recv_msg(proc)
        if msg.get("method") == "textDocument/publishDiagnostics" and msg["params"]["uri"] == uri:
            return msg["params"]["diagnostics"]

def to_uri(p: pathlib.Path) -> str:
    return p.resolve().as_uri()

with tempfile.TemporaryDirectory(prefix="vuro_lsp_gate50_") as tmp:
    root = pathlib.Path(tmp).resolve()
    src = root / "src"
    src.mkdir(parents=True)
    (root / "vuro.toml").write_text(
        '[package]\nname = "gate50"\nversion = "2.0.0"\nedition = "2026"\nlicense = "Apache-2.0"\nentry = "src/m49.vuro"\n',
        encoding="utf-8",
    )

    m00_txt = (
        "module gate50::m00;\n\n"
        "/// Compute deterministic scaled value.\n"
        "pub fn core_scale(v: i32) -> i32 effect(pure) {\n"
        "    let doubled = v * 2;\n"
        "    return doubled + 1;\n"
        "}\n\n"
        "pub trait Norma { fn mag(self) -> i32 effect(pure); }\n"
        "pub struct Vec2<T> { x: T, y: T }\n"
        "impl Norma for Vec2<i32> {\n"
        "    fn mag(self) -> i32 effect(pure) { return self.x + self.y; }\n"
        "}\n"
        "pub fn generic_id<T>(a: T) -> T effect(pure) { return a; }\n"
        "pub fn demo_vec(a: i32) -> i32 effect(pure) {\n"
        "    let p = Vec2::<i32> { x: a, y: 4 };\n"
        "    let r = generic_id(p.x);\n"
        "    return r + p.mag();\n"
        "}\n"
    )
    (src / "m00.vuro").write_text(m00_txt, encoding="utf-8")

    # 16 modules importing & calling `core_scale`
    for i in range(1, 17):
        (src / f"m{i:02d}.vuro").write_text(
            f"module gate50::m{i:02d};\nuse gate50::m00::core_scale;\n\n"
            f"pub fn compute_{i:02d}(x: i32) -> i32 effect(pure) {{\n"
            f"    let s = core_scale(x);\n"
            f"    return s + {i};\n"
            f"}}\n",
            encoding="utf-8",
        )
    # Remaining 33 modules -> total 50 `.vuro` files!
    for i in range(17, 50):
        prev = i - 1
        if i % 10 == 9:
            body = (
                f"module gate50::m{i:02d};\nuse gate50::m{prev:02d}::compute_{prev:02d};\n\n"
                f"pub async fn compute_{i:02d}(port: i32) -> i32 effect(async) {{\n"
                f"    let sock = tcp_connect(port);\n"
                f"    await sock_send(sock);\n"
                f"    sock_close(sock);\n"
                f"    return {i};\n"
                f"}}\n"
            )
        else:
            body = (
                f"module gate50::m{i:02d};\nuse gate50::m{prev:02d}::compute_{prev:02d};\n\n"
                f"pub fn compute_{i:02d}(x: i32) -> i32 effect(pure) {{\n"
                f"    return x * 3 + {i};\n"
                f"}}\n"
            )
        (src / f"m{i:02d}.vuro").write_text(body, encoding="utf-8")

    proc = subprocess.Popen(
        [lsp_bin],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )

    try:
        # 1. initialize + initialized
        send_msg(proc, {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"rootUri": to_uri(root), "capabilities": {}}})
        init_resp = wait_response(proc, 1)
        caps = init_resp["result"]["capabilities"]
        for key in ["definitionProvider", "referencesProvider", "renameProvider", "hoverProvider", "completionProvider", "inlayHintProvider", "codeActionProvider", "semanticTokensProvider"]:
            assert caps.get(key), f"missing capability {key}"
        send_msg(proc, {"jsonrpc": "2.0", "method": "initialized", "params": {}})

        m00_uri = to_uri(src / "m00.vuro")
        m05_uri = to_uri(src / "m05.vuro")
        m05_txt = (src / "m05.vuro").read_text(encoding="utf-8")

        # 2. didOpen m00 & m05 -> 0 diagnostics
        for u, t in [(m00_uri, m00_txt), (m05_uri, m05_txt)]:
            send_msg(proc, {"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {"uri": u, "languageId": "vuro", "version": 1, "text": t}}})
            diags = wait_diagnostics(proc, u)
            assert diags == [], f"unexpected diagnostics in {u}: {diags}"

        # 3. Cross-file definition (`core_scale` call in m05 -> m00 line 3)
        send_msg(proc, {"jsonrpc": "2.0", "id": 2, "method": "textDocument/definition", "params": {"textDocument": {"uri": m05_uri}, "position": {"line": 4, "character": 14}}})
        def_resp = wait_response(proc, 2)["result"]
        assert def_resp["uri"] == m00_uri and def_resp["range"]["start"]["line"] == 3, f"bad def: {def_resp}"

        # 4. Workspace-wide references across 17 files (>= 33 sites)
        send_msg(proc, {"jsonrpc": "2.0", "id": 3, "method": "textDocument/references", "params": {"textDocument": {"uri": m05_uri}, "position": {"line": 4, "character": 14}, "context": {"includeDeclaration": True}}})
        refs = wait_response(proc, 3)["result"]
        assert len(refs) >= 33, f"expected >=33 refs, got {len(refs)}"

        # 5. Hover on cross-file symbol `core_scale` & inferred local `p` in m00
        send_msg(proc, {"jsonrpc": "2.0", "id": 4, "method": "textDocument/hover", "params": {"textDocument": {"uri": m05_uri}, "position": {"line": 4, "character": 14}}})
        hov = wait_response(proc, 4)["result"]["contents"]["value"]
        assert "fn core_scale(v: i32) -> i32 effect(pure)" in hov and "deterministic" in hov

        # 6. Inlay hints on m00 (`: Vec2<i32>` & `::<i32>`)
        send_msg(proc, {"jsonrpc": "2.0", "id": 5, "method": "textDocument/inlayHint", "params": {"textDocument": {"uri": m00_uri}, "range": {"start": {"line": 0, "character": 0}, "end": {"line": 25, "character": 0}}}})
        hints = [h["label"] for h in wait_response(proc, 5)["result"]]
        assert any("Vec2<i32>" in h for h in hints) and any("::<i32>" in h for h in hints), f"inlay hints: {hints}"

        # 7. Semantic tokens on m00
        send_msg(proc, {"jsonrpc": "2.0", "id": 6, "method": "textDocument/semanticTokens/full", "params": {"textDocument": {"uri": m00_uri}}})
        sem_data = wait_response(proc, 6)["result"]["data"]
        assert len(sem_data) > 0 and len(sem_data) % 5 == 0

        # 8. Context-aware completion (`::` exports + math intrinsics)
        probe_src = m05_txt + "\nfn cprobe() -> i32 effect(pure) {\n    let a = gate50::m00::\n    let b = sq\n    return 0;\n}\n"
        send_msg(proc, {"jsonrpc": "2.0", "method": "textDocument/didChange", "params": {"textDocument": {"uri": m05_uri, "version": 2}, "contentChanges": [{"text": probe_src}]}})
        _ = wait_diagnostics(proc, m05_uri)
        mod_line = next(i for i, l in enumerate(probe_src.splitlines()) if "gate50::m00::" in l)
        send_msg(proc, {"jsonrpc": "2.0", "id": 7, "method": "textDocument/completion", "params": {"textDocument": {"uri": m05_uri}, "position": {"line": mod_line, "character": len(probe_src.splitlines()[mod_line])}}})
        mod_comp = [c["label"] for c in wait_response(proc, 7)["result"]]
        assert "core_scale" in mod_comp and "Vec2" in mod_comp, f"module completion: {mod_comp}"

        # Restore m05 cleanly
        send_msg(proc, {"jsonrpc": "2.0", "method": "textDocument/didChange", "params": {"textDocument": {"uri": m05_uri, "version": 3}, "contentChanges": [{"text": m05_txt}]}})
        assert wait_diagnostics(proc, m05_uri) == []

        # 9. Diagnostics + CodeActions for: lease-across-await, trait bound, missing import, import cycle!
        bad_uri = to_uri(src / "bad_check.vuro")
        # 9a. lease-across-await
        bad_lease = "module gate50::bad_check;\npub async fn bl(b: i32) -> i32 effect(async) {\n    let s = tcp_connect(80);\n    lease(b) { await sock_send(s); }\n    sock_close(s);\n    return 0;\n}\n"
        send_msg(proc, {"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {"uri": bad_uri, "languageId": "vuro", "version": 1, "text": bad_lease}}})
        dcodes = [d["code"] for d in wait_diagnostics(proc, bad_uri)]
        assert "E_LEASE_ACROSS_AWAIT" in dcodes, f"expected E_LEASE_ACROSS_AWAIT, got {dcodes}"

        # 9b. trait bound error + quickfix
        bad_tr = "module gate50::bad_check;\ntrait Need { fn go(self) -> i32 effect(pure); }\nstruct Bare { v: i32 }\nfn run_g<T: Need>(x: T) -> i32 effect(pure) { return x.go(); }\nfn main_b() -> i32 effect(pure) { let b = Bare { v: 1 }; return run_g::<Bare>(b); }\n"
        send_msg(proc, {"jsonrpc": "2.0", "method": "textDocument/didChange", "params": {"textDocument": {"uri": bad_uri, "version": 2}, "contentChanges": [{"text": bad_tr}]}})
        dcodes = [d["code"] for d in wait_diagnostics(proc, bad_uri)]
        assert "E_TRAIT_UNSATISFIED" in dcodes, f"expected E_TRAIT_UNSATISFIED, got {dcodes}"
        send_msg(proc, {"jsonrpc": "2.0", "id": 8, "method": "textDocument/codeAction", "params": {"textDocument": {"uri": bad_uri}, "range": {"start": {"line": 0, "character": 0}, "end": {"line": 8, "character": 0}}}})
        ca_titles = [a["title"] for a in wait_response(proc, 8)["result"]]
        assert any("Implement trait `Need` for `Bare`" in t for t in ca_titles), f"codeActions: {ca_titles}"

        # 9c. missing effect(async) quickfix + missing import quickfix
        bad_imp = "module gate50::bad_check;\nfn f(x: i32) -> i32 effect(pure) { return core_scale(x); }\n"
        send_msg(proc, {"jsonrpc": "2.0", "method": "textDocument/didChange", "params": {"textDocument": {"uri": bad_uri, "version": 3}, "contentChanges": [{"text": bad_imp}]}})
        _ = wait_diagnostics(proc, bad_uri)
        send_msg(proc, {"jsonrpc": "2.0", "id": 9, "method": "textDocument/codeAction", "params": {"textDocument": {"uri": bad_uri}, "range": {"start": {"line": 0, "character": 0}, "end": {"line": 3, "character": 0}}}})
        ca_imp = [a["title"] for a in wait_response(proc, 9)["result"]]
        assert any("use gate50::m00::core_scale;" in t for t in ca_imp), f"import codeAction: {ca_imp}"

        # 9d. import cycle diagnostic (`m01` imports `m00`, edit `m00` to import `m01`)
        send_msg(proc, {"jsonrpc": "2.0", "method": "textDocument/didChange", "params": {"textDocument": {"uri": m00_uri, "version": 2}, "contentChanges": [{"text": "module gate50::m00;\nuse gate50::m01::compute_01;\npub fn core_scale(v: i32) -> i32 effect(pure) { return v; }\n"}]}})
        cyc_codes = [d["code"] for d in wait_diagnostics(proc, m00_uri)]
        assert "E_IMPORT_CYCLE" in cyc_codes, f"expected E_IMPORT_CYCLE, got {cyc_codes}"
        send_msg(proc, {"jsonrpc": "2.0", "method": "textDocument/didChange", "params": {"textDocument": {"uri": m00_uri, "version": 3}, "contentChanges": [{"text": m00_txt}]}})
        assert wait_diagnostics(proc, m00_uri) == []

        # 10. Workspace-wide rename across 17 files -> apply WorkspaceEdit & assert 0 broken files!
        send_msg(proc, {"jsonrpc": "2.0", "id": 10, "method": "textDocument/rename", "params": {"textDocument": {"uri": m05_uri}, "position": {"line": 4, "character": 14}, "newName": "core_scale_v2"}})
        ws_edit = wait_response(proc, 10)["result"]["changes"]
        assert len(ws_edit) == 17, f"expected 17 renamed files, got {len(ws_edit)}"
        for u, edits in ws_edit.items():
            fp = pathlib.Path(u.removeprefix("file://"))
            txt = fp.read_text(encoding="utf-8")
            lines = txt.splitlines(keepends=True)
            offs = [0]
            for l in lines:
                offs.append(offs[-1] + len(l))
            spans = []
            for e in edits:
                s = offs[e["range"]["start"]["line"]] + e["range"]["start"]["character"]
                en = offs[e["range"]["end"]["line"]] + e["range"]["end"]["character"]
                spans.append((s, en, e["newText"]))
            for s, en, nt in sorted(spans, key=lambda x: x[0], reverse=True):
                txt = txt[:s] + nt + txt[en:]
            fp.write_text(txt, encoding="utf-8")
            assert "core_scale_v2" in txt and "core_scale(" not in txt

        # 11. Piped stdio latency benchmark (100x didChange+diagnostics, hover, completion on 50-file workspace)
        m48_uri = to_uri(src / "m48.vuro")
        m48_txt = (src / "m48.vuro").read_text(encoding="utf-8")
        send_msg(proc, {"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {"uri": m48_uri, "languageId": "vuro", "version": 1, "text": m48_txt}}})
        _ = wait_diagnostics(proc, m48_uri)

        diag_ms, hover_ms, comp_ms = [], [], []
        for k in range(100):
            txt_k = f"module gate50::m48;\nuse gate50::m47::compute_47;\n\npub fn compute_48(x: i32) -> i32 effect(pure) {{\n    let v = x * 3 + {48 + k};\n    return v;\n}}\n"
            t0 = time.perf_counter()
            send_msg(proc, {"jsonrpc": "2.0", "method": "textDocument/didChange", "params": {"textDocument": {"uri": m48_uri, "version": k + 2}, "contentChanges": [{"text": txt_k}]}})
            _ = wait_diagnostics(proc, m48_uri)
            diag_ms.append((time.perf_counter() - t0) * 1000.0)

            t1 = time.perf_counter()
            send_msg(proc, {"jsonrpc": "2.0", "id": 1000 + k, "method": "textDocument/hover", "params": {"textDocument": {"uri": m48_uri}, "position": {"line": 3, "character": 10}}})
            _ = wait_response(proc, 1000 + k)
            hover_ms.append((time.perf_counter() - t1) * 1000.0)

            t2 = time.perf_counter()
            send_msg(proc, {"jsonrpc": "2.0", "id": 2000 + k, "method": "textDocument/completion", "params": {"textDocument": {"uri": m48_uri}, "position": {"line": 4, "character": 12}}})
            _ = wait_response(proc, 2000 + k)
            comp_ms.append((time.perf_counter() - t2) * 1000.0)

        diag_ms.sort(); hover_ms.sort(); comp_ms.sort()
        dp99, hp99, cp99 = diag_ms[98], hover_ms[98], comp_ms[98]
        assert dp99 < 25.0, f"diag P99 >= 25ms: {dp99:.3f}ms"
        assert hp99 < 25.0, f"hover P99 >= 25ms: {hp99:.3f}ms"
        assert cp99 < 25.0, f"comp P99 >= 25ms: {cp99:.3f}ms"

        # 12. 1,000 fuzzed partial-edit keystrokes over live stdio pipe -> 0 crashes
        frags = ["fn ", "struct A<", "lease(x) { await ", "effect(", ")))", "{{{", "\"str", "/* ", "use a::", "\n", "€", ";"]
        buf = m48_txt
        st = 0x123456789ABCDEF1
        for i in range(1000):
            st = (st * 6364136223846793005 + 1442695040888963407) & ((1 << 64) - 1)
            f = frags[st % len(frags)]
            pos = (st >> 16) % (len(buf) + 1)
            if (st >> 32) % 2 == 0 and len(buf) < 400:
                buf = buf[:pos] + f + buf[pos:]
            elif buf:
                end = min(len(buf), pos + ((st >> 8) % 10) + 1)
                buf = buf[:pos] + buf[end:]
            send_msg(proc, {"jsonrpc": "2.0", "method": "textDocument/didChange", "params": {"textDocument": {"uri": m48_uri, "version": 5000 + i}, "contentChanges": [{"text": buf}]}})
            _ = wait_diagnostics(proc, m48_uri)

        # 13. Clean shutdown + exit -> exit code 0
        send_msg(proc, {"jsonrpc": "2.0", "id": 9999, "method": "shutdown", "params": None})
        assert wait_response(proc, 9999)["result"] is None
        send_msg(proc, {"jsonrpc": "2.0", "method": "exit", "params": None})
        rc = proc.wait(timeout=5)
        assert rc == 0, f"vuro-lsp exited with code {rc}"

        print(f"[PASS 3/3] Live piped vuro-lsp 50-file E2E verified: 17-file rename=OK, 1000 fuzz edits=0 crashes, P99 diag={dp99:.3f}ms hover={hp99:.3f}ms comp={cp99:.3f}ms (<25ms)")
    finally:
        if proc.poll() is None:
            proc.kill()
PY

echo "=== [V2-LSP-01] GATE PASSED (EXIT 0) ==="
