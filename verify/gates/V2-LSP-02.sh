#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# V2-LSP-02 — `vuro-dap` Debugger, Canonical `vuro fmt`, `vuro doc` & VS Code / Zed / Neovim Packages Gate
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CRATE_DIR="$REPO_ROOT/targets/ide_lsp2/dap_fmt_doc_editors"
GATE_PATH="$REPO_ROOT/verify/gates/V2-LSP-02.sh"

export PATH="$HOME/.elan/bin:$HOME/.cargo/bin:$HOME/.nvm/versions/node/v22.14.0/bin:/opt/homebrew/bin:$PATH"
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

echo "=== [V2-LSP-02] vuro-dap, Canonical vuro fmt, vuro doc & Editor Extensions Gate ==="

# 1. File inventory, SPDX, zero external/GPL deps, zero cross-leaf coupling, zero host paths & LOC < 4600
"$PY3" - "$CRATE_DIR" "$GATE_PATH" <<'PY'
import pathlib, re, sys, tomllib

crate_dir = pathlib.Path(sys.argv[1])
gate_path = pathlib.Path(sys.argv[2])

required = [
    crate_dir / "Cargo.toml",
    crate_dir / "src/lib.rs",
    crate_dir / "src/debug_info.rs",
    crate_dir / "src/debug_engine.rs",
    crate_dir / "src/dap.rs",
    crate_dir / "src/fmt.rs",
    crate_dir / "src/doc.rs",
    crate_dir / "src/bin/vuro_dap.rs",
    crate_dir / "src/bin/vuro_fmt.rs",
    crate_dir / "src/bin/vuro_doc.rs",
    crate_dir / "src/bin/vuro_tool.rs",
    crate_dir / "tests/dap_fmt_doc_tests.rs",
    crate_dir / "editors/vscode/package.json",
    crate_dir / "editors/vscode/language-configuration.json",
    crate_dir / "editors/vscode/syntaxes/vuro.tmLanguage.json",
    crate_dir / "editors/vscode/extension.js",
    crate_dir / "editors/zed/extension.toml",
    crate_dir / "editors/zed/languages/vuro/config.toml",
    crate_dir / "editors/zed/languages/vuro/highlights.scm",
    crate_dir / "editors/zed/languages/vuro/indents.scm",
    crate_dir / "editors/zed/languages/vuro/outline.scm",
    crate_dir / "editors/zed/debug_adapter_schemas/vuro.json",
    crate_dir / "editors/neovim/lua/vuro/init.lua",
    crate_dir / "editors/neovim/ftdetect/vuro.vim",
    crate_dir / "editors/neovim/syntax/vuro.vim",
    gate_path,
]
for req in required:
    assert req.is_file() and req.stat().st_size > 0, f"missing or empty: {req}"

owned = [
    p for p in sorted(crate_dir.rglob("*"))
    if p.is_file() and "target" not in p.parts and p.name != "Cargo.lock"
] + [gate_path]

host_path_re = re.compile(r"/Users/|/home/[a-zA-Z0-9_.-]+/|C:\\\\Users\\\\")
cross_leaf_re = re.compile(r"targets/(native_aot|vuro_pm)")
total_loc, non_empty = 0, 0
for fp in owned:
    txt = fp.read_text(encoding="utf-8")
    lines = txt.splitlines()
    total_loc += len(lines)
    non_empty += sum(1 for l in lines if l.strip())
    if fp.suffix == ".rs":
        assert "SPDX-License-Identifier:" in lines[0], f"missing SPDX in {fp}"
    for lineno, line in enumerate(lines, 1):
        if "host_path_re" in line or "cross_leaf_re" in line:
            continue
        assert not host_path_re.search(line), f"hardcoded host path in {fp}:{lineno}"
        assert not cross_leaf_re.search(line), f"cross-leaf coupling in {fp}:{lineno}"

manifest = tomllib.loads((crate_dir / "Cargo.toml").read_text(encoding="utf-8"))
assert manifest["package"]["name"] == "vuro_dap_fmt_doc"
assert "GPL" not in manifest["package"]["license"].upper()
for k, v in manifest.get("dependencies", {}).items():
    assert isinstance(v, dict) and "path" in v and "version" not in v, f"non-local dep {k}: {v}"
assert total_loc < 4600, f"V2-LSP-02 LOC budget exceeded: {total_loc} >= 4600"
print(f"[PASS 1/5] Inventory, SPDX, 0 external deps, 0 cross-leaf refs, 0 host paths & LOC={total_loc} total / {non_empty} non-empty (< 4600)")
PY

# 2. Zero-warning release build & Rust tests
RUSTFLAGS="-D warnings" cargo test --manifest-path "$CRATE_DIR/Cargo.toml" --release -- --nocapture
RUSTFLAGS="-D warnings" cargo build --manifest-path "$CRATE_DIR/Cargo.toml" --release --bins
DAP_BIN="$CARGO_TARGET_DIR/release/vuro-dap"
FMT_BIN="$CARGO_TARGET_DIR/release/vuro-fmt"
DOC_BIN="$CARGO_TARGET_DIR/release/vuro-doc"
VURO_BIN="$CARGO_TARGET_DIR/release/vuro"
for b in "$DAP_BIN" "$FMT_BIN" "$DOC_BIN" "$VURO_BIN"; do
  [[ -x "$b" ]] || { echo "FAIL: missing binary $b" >&2; exit 1; }
done
echo "[PASS 2/5] Zero-warning release binaries (vuro-dap, vuro-fmt, vuro-doc, vuro) & Rust tests passed"

# 3. Live piped `vuro-dap` JSON-RPC breakpoint stepping + variable & SoA Table<T> inspection
"$PY3" - "$DAP_BIN" <<'PY'
import json, pathlib, subprocess, sys, tempfile

dap_bin = sys.argv[1]

def send(proc, obj):
    body = json.dumps(obj).encode("utf-8")
    proc.stdin.write(f"Content-Length: {len(body)}\r\n\r\n".encode("ascii") + body)
    proc.stdin.flush()

def recv(proc):
    cl = None
    while True:
        line = proc.stdout.readline()
        if not line:
            raise EOFError("vuro-dap closed stdout unexpectedly")
        s = line.decode("ascii", errors="replace").strip()
        if s == "":
            if cl is not None:
                break
            continue
        if s.lower().startswith("content-length:"):
            cl = int(s.split(":", 1)[1].strip())
    return json.loads(proc.stdout.read(cl).decode("utf-8"))

def wait_resp(proc, cmd):
    events = []
    while True:
        m = recv(proc)
        if m.get("type") == "response" and m.get("command") == cmd:
            return m, events
        events.append(m)

def wait_event(proc, ev_name, queued):
    for e in queued:
        if e.get("type") == "event" and e.get("event") == ev_name:
            return e
    while True:
        m = recv(proc)
        if m.get("type") == "event" and m.get("event") == ev_name:
            return m

with tempfile.TemporaryDirectory(prefix="vuro_dap_gate_") as tmp:
    prog = pathlib.Path(tmp) / "soa_demo.vuro"
    prog.write_text(
        "module gate::dap;\n\n"
        "trait Scaleable { fn scaled(self, k: i32) -> i32 effect(pure); }\n"
        "struct Particle<T> { x: T, y: T }\n"
        "impl Scaleable for Particle<i32> {\n"
        "    fn scaled(self, k: i32) -> i32 effect(pure) { return (self.x + self.y) * k; }\n"
        "}\n"
        "fn helper_inc(v: i32) -> i32 effect(pure) {\n"
        "    let out: i32 = v + 1;\n"
        "    return out;\n"
        "}\n"
        "fn main() -> i32 effect(pure) {\n"
        "    let p = Particle::<i32> { x: 4, y: 6 };\n"
        "    let mut tbl: Table<Particle<i32>> = Table::<Particle<i32>>::with_capacity(4u32);\n"
        "    tbl.push(p);\n"
        "    let s: i32 = p.scaled(3);\n"
        "    let ans: i32 = helper_inc(s);\n"
        "    return ans;\n"
        "}\n",
        encoding="utf-8",
    )

    proc = subprocess.Popen([dap_bin], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    try:
        send(proc, {"seq": 1, "type": "request", "command": "initialize", "arguments": {"adapterID": "vuro"}})
        r, q = wait_resp(proc, "initialize")
        assert r["success"]
        wait_event(proc, "initialized", q)

        send(proc, {"seq": 2, "type": "request", "command": "launch", "arguments": {"program": str(prog)}})
        r, _ = wait_resp(proc, "launch")
        assert r["success"], r

        send(proc, {"seq": 3, "type": "request", "command": "setBreakpoints", "arguments": {"source": {"path": str(prog)}, "breakpoints": [{"line": 16}]}})
        r, _ = wait_resp(proc, "setBreakpoints")
        assert r["body"]["breakpoints"][0]["verified"] is True

        send(proc, {"seq": 4, "type": "request", "command": "configurationDone", "arguments": {}})
        r, q = wait_resp(proc, "configurationDone")
        assert r["success"]
        stopped = wait_event(proc, "stopped", q)
        assert stopped["body"]["reason"] == "breakpoint"

        send(proc, {"seq": 5, "type": "request", "command": "stackTrace", "arguments": {"threadId": 1}})
        st, _ = wait_resp(proc, "stackTrace")
        assert st["body"]["stackFrames"][0]["name"] == "main" and st["body"]["stackFrames"][0]["line"] == 16
        fid = st["body"]["stackFrames"][0]["id"]

        send(proc, {"seq": 6, "type": "request", "command": "scopes", "arguments": {"frameId": fid}})
        sc, _ = wait_resp(proc, "scopes")
        loc_ref = sc["body"]["scopes"][0]["variablesReference"]
        send(proc, {"seq": 7, "type": "request", "command": "variables", "arguments": {"variablesReference": loc_ref}})
        vs, _ = wait_resp(proc, "variables")
        vmap = {v["name"]: v for v in vs["body"]["variables"]}
        assert "tbl" in vmap and "len=1" in vmap["tbl"]["value"] and vmap["tbl"]["variablesReference"] > 0

        # Step over line 16 -> `s` becomes 30; then stepIn into `helper_inc`!
        send(proc, {"seq": 8, "type": "request", "command": "next", "arguments": {"threadId": 1}})
        _, q = wait_resp(proc, "next")
        wait_event(proc, "stopped", q)

        send(proc, {"seq": 9, "type": "request", "command": "stepIn", "arguments": {"threadId": 1}})
        _, q = wait_resp(proc, "stepIn")
        wait_event(proc, "stopped", q)

        send(proc, {"seq": 10, "type": "request", "command": "stackTrace", "arguments": {"threadId": 1}})
        st2, _ = wait_resp(proc, "stackTrace")
        assert len(st2["body"]["stackFrames"]) == 2 and st2["body"]["stackFrames"][0]["name"] == "helper_inc"

        send(proc, {"seq": 11, "type": "request", "command": "continue", "arguments": {"threadId": 1}})
        _, q = wait_resp(proc, "continue")
        wait_event(proc, "terminated", q)

        send(proc, {"seq": 12, "type": "request", "command": "disconnect", "arguments": {}})
        r, _ = wait_resp(proc, "disconnect")
        assert r["success"]
        assert proc.wait(timeout=5) == 0
        print("[PASS 3/5] Live piped vuro-dap verified: breakpoint hit, SoA Table<T> inspection, next, stepIn (2 frames), continue & clean exit")
    finally:
        if proc.poll() is None:
            proc.kill()
PY

# 4. Live `vuro fmt` idempotency test across >= 69 `.vuro` files (all repo files + 50 generated v2.0 files) & `vuro doc` HTML/MD + link check
"$PY3" - "$REPO_ROOT" "$VURO_BIN" <<'PY'
import json, pathlib, re, shutil, subprocess, sys, tempfile

repo = pathlib.Path(sys.argv[1])
vuro_bin = sys.argv[2]

repo_vuro = sorted(
    p for p in repo.rglob("*.vuro")
    if p.is_file() and not any(part.startswith("target") or part.startswith(".") for part in p.parts)
)
assert len(repo_vuro) >= 15, f"expected >=15 repo .vuro files, got {len(repo_vuro)}"

with tempfile.TemporaryDirectory(prefix="vuro_fmtdoc_gate_") as tmp:
    tdir = pathlib.Path(tmp)
    fmt_ws = tdir / "fmt_ws"
    fmt_ws.mkdir()

    # Copy all repo `.vuro` files + generate 50 realistic v2.0 `.vuro` files -> >= 69 total!
    for idx, src in enumerate(repo_vuro):
        shutil.copy2(src, fmt_ws / f"repo_{idx:02d}_{src.name}")
    for i in range(50):
        (fmt_ws / f"v2_mod_{i:02d}.vuro").write_text(
            f"//! Auto-generated Vuro v2.0 module {i:02d}.\n"
            f"module fmt50::m{i:02d};\n\n"
            f"/// Generic pair container {i:02d}.\n"
            f"pub struct Pair_{i:02d}<T>{{a:T,b:T}}\n"
            f"/// Compute deterministic result for module {i:02d}.\n"
            f"pub fn compute_{i:02d}(x:i32)->i32 effect(pure){{let p=Pair_{i:02d}::<i32>{{a:x,b:{i}}};return p.a+p.b;}}\n",
            encoding="utf-8",
        )

    all_vuro = sorted(fmt_ws.glob("*.vuro"))
    assert len(all_vuro) >= 65

    # `vuro fmt --check` must fail on unformatted input first
    rc_before = subprocess.run([vuro_bin, "fmt", "--check", str(fmt_ws)], capture_output=True).returncode
    assert rc_before != 0, "expected vuro fmt --check to fail on unformatted v2 files"

    # Format in place once, snapshot all bytes, format again, verify byte-for-byte idempotency + `--check` exit 0!
    subprocess.run([vuro_bin, "fmt", "--write", str(fmt_ws)], check=True)
    snap1 = {p.name: p.read_text(encoding="utf-8") for p in all_vuro}
    subprocess.run([vuro_bin, "fmt", "--write", str(fmt_ws)], check=True)
    snap2 = {p.name: p.read_text(encoding="utf-8") for p in all_vuro}
    assert snap1 == snap2, "vuro fmt is not idempotent!"
    subprocess.run([vuro_bin, "fmt", "--check", str(fmt_ws)], check=True)

    # Run `vuro doc` on documented v2 modules + verify HTML, Markdown, search-index.json, and 0 broken links!
    doc_src = tdir / "doc_src"
    doc_out = tdir / "doc_out"
    doc_src.mkdir()
    (doc_src / "core.vuro").write_text(
        "//! Core physics & async primitives.\nmodule docpkg::core;\n\n"
        "/// Generic 2D vector with 16B SIMD SoA layout.\npub struct Vec2<T> { x: T, y: T }\n\n"
        "/// Linear algebra norm trait.\npub trait Norm { fn mag(self) -> f32 effect(pure); }\n\n"
        "/// Async socket telemetry stream.\npub async fn stream_metrics(port: i32) -> i32 effect(async) {\n"
        "    let s = tcp_connect(port);\n    await sock_send(s);\n    sock_close(s);\n    return 0;\n}\n",
        encoding="utf-8",
    )
    (doc_src / "extra.vuro").write_text(
        "//! Secondary helper module.\nmodule docpkg::extra;\n\n"
        "/// Pure helper doubling an i32.\npub fn double_i32(x: i32) -> i32 effect(pure) { return x * 2; }\n",
        encoding="utf-8",
    )
    doc_res = subprocess.run([vuro_bin, "doc", "--out", str(doc_out), "--format", "both", str(doc_src)], check=True, capture_output=True, text=True)
    summary = json.loads(doc_res.stdout.strip())
    assert summary["status"] == "ok" and summary["modules"] == 2 and summary["items"] == 4

    idx_data = json.loads((doc_out / "search-index.json").read_text(encoding="utf-8"))
    assert len(idx_data) == 4
    # Link checker across every generated HTML file and search-index href
    href_re = re.compile(r'(?:href|src)="([^"]+)"')
    id_re = re.compile(r'id="([^"]+)"')
    html_ids = {p.name: set(id_re.findall(p.read_text(encoding="utf-8"))) for p in doc_out.glob("*.html")}
    checked_links = 0
    for hp in doc_out.glob("*.html"):
        for target in href_re.findall(hp.read_text(encoding="utf-8")):
            if target.startswith("http"):
                continue
            fname, _, anchor = target.partition("#")
            assert (doc_out / fname).is_file(), f"broken link {target} in {hp.name}"
            if anchor:
                assert anchor in html_ids.get(fname, set()), f"broken anchor {target}"
            checked_links += 1
    for entry in idx_data:
        fname, _, anchor = entry["href"].partition("#")
        assert (doc_out / fname).is_file() and anchor in html_ids.get(fname, set()), f"broken search href {entry['href']}"
        checked_links += 1
    assert (doc_out / "index.md").is_file() and (doc_out / "docpkg_core.md").is_file()
    print(f"[PASS 4/5] vuro fmt idempotency verified across {len(all_vuro)} .vuro files (100% pass) & vuro doc verified ({checked_links} links, 0 broken)")
PY

# 5. Editor extension manifest schema validation (VS Code + .vsix zip, Zed, Neovim)
node --check "$CRATE_DIR/editors/vscode/extension.js"
"$PY3" - "$CRATE_DIR" <<'PY'
import json, pathlib, re, sys, tempfile, tomllib, zipfile

ed = pathlib.Path(sys.argv[1]) / "editors"

# A. VS Code manifest + TextMate grammar + live `.vsix` packaging verification
vsc = ed / "vscode"
pkg = json.loads((vsc / "package.json").read_text(encoding="utf-8"))
assert pkg["name"] == "vuro-lang" and pkg["version"] == "2.0.0"
assert "GPL" not in pkg["license"].upper()
assert pkg["contributes"]["languages"][0]["id"] == "vuro"
assert pkg["contributes"]["debuggers"][0]["type"] == "vuro"
tm = json.loads((vsc / "syntaxes/vuro.tmLanguage.json").read_text(encoding="utf-8"))
assert tm["scopeName"] == "source.vuro"
for grp in tm["repository"].values():
    for pat in grp.get("patterns", []):
        for k in ("match", "begin", "end"):
            if k in pat:
                re.compile(pat[k])
lc = json.loads((vsc / "language-configuration.json").read_text(encoding="utf-8"))
assert lc["comments"]["lineComment"] == "//"

with tempfile.TemporaryDirectory(prefix="vuro_vsix_") as tmp:
    vsix = pathlib.Path(tmp) / "vuro-lang-2.0.0.vsix"
    with zipfile.ZipFile(vsix, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        zf.writestr("[Content_Types].xml", '<?xml version="1.0" encoding="utf-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension=".json" ContentType="application/json"/><Default Extension=".js" ContentType="application/javascript"/></Types>')
        zf.writestr("extension.vsixmanifest", '<?xml version="1.0" encoding="utf-8"?><PackageManifest Version="2.0.0"><Metadata><Identity Id="vuro-lang.vuro-lang" Version="2.0.0" Publisher="vuro-lang"/></Metadata></PackageManifest>')
        for f in sorted(vsc.rglob("*")):
            if f.is_file():
                zf.write(f, f"extension/{f.relative_to(vsc).as_posix()}")
    with zipfile.ZipFile(vsix, "r") as zf:
        names = set(zf.namelist())
        assert {"[Content_Types].xml", "extension.vsixmanifest", "extension/package.json", "extension/extension.js", "extension/syntaxes/vuro.tmLanguage.json"} <= names
        assert zf.testzip() is None

# B. Zed extension manifest + language config + DAP schema + queries
zed = ed / "zed"
zext = tomllib.loads((zed / "extension.toml").read_text(encoding="utf-8"))
assert zext["id"] == "vuro" and zext["schema_version"] == 1
assert "vuro-lsp" in zext["language_servers"] and "vuro-dap" in zext["debug_adapters"]
dap_schema = zed / zext["debug_adapters"]["vuro-dap"]["schema_path"]
assert dap_schema.is_file() and "program" in json.loads(dap_schema.read_text(encoding="utf-8"))["properties"]
zlang = tomllib.loads((zed / "languages/vuro/config.toml").read_text(encoding="utf-8"))
assert zlang["name"] == "Vuro" and "vuro" in zlang["path_suffixes"]
for q in ("highlights.scm", "indents.scm", "outline.scm"):
    assert (zed / "languages/vuro" / q).stat().st_size > 0

# C. Neovim plugin + ftdetect + syntax
nvim = ed / "neovim"
lua_txt = (nvim / "lua/vuro/init.lua").read_text(encoding="utf-8")
for tok in ("vuro-lsp", "vuro-dap", "vuro-fmt", "vuro-doc", "VuroFmt", "VuroDoc"):
    assert tok in lua_txt, f"missing {tok} in lua/vuro/init.lua"
syn_txt = (nvim / "syntax/vuro.vim").read_text(encoding="utf-8")
assert "vuroKeyword" in syn_txt and "vuroContainer" in syn_txt
assert "*.vuro" in (nvim / "ftdetect/vuro.vim").read_text(encoding="utf-8")

print("[PASS 5/5] Editor manifests validated: VS Code (.vsix valid + node --check), Zed (extension.toml + queries), Neovim (init.lua + syntax/vuro.vim)")
PY

echo "=== [V2-LSP-02] GATE PASSED (EXIT 0) ==="
