#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
B3_EXEC_SCRIPTS="${B3EHIVE_EXEC_SCRIPTS:-$HOME/.codex/skills/execution-cron-builder/scripts}"

export PATH="$HOME/.elan/bin:$PATH"

# 1. Verify required PLT-008 artifacts exist and are non-empty.
for req in \
  "$REPO_ROOT/formal/lakefile.toml" \
  "$REPO_ROOT/formal/Specs/Models/PoolU32Model.lean" \
  "$REPO_ROOT/formal/Specs/Models/PerceusI32Model.lean" \
  "$REPO_ROOT/formal/Specs/Models/IoReactorModel.lean" \
  "$REPO_ROOT/formal/Specs/Models/SandboxLeaseModel.lean" \
  "$REPO_ROOT/formal/Specs/Models/VuroCoreSemModel.lean" \
  "$REPO_ROOT/formal/Proofs/VuroModel.lean" \
  "$REPO_ROOT/formal/Proofs/VuroModel/PoolU32Proof.lean" \
  "$REPO_ROOT/formal/Proofs/VuroModel/PerceusI32Proof.lean" \
  "$REPO_ROOT/formal/Proofs/VuroModel/IoReactorProof.lean" \
  "$REPO_ROOT/formal/Proofs/VuroModel/SandboxLeaseProof.lean" \
  "$REPO_ROOT/formal/Proofs/VuroModel/VuroCoreSemProof.lean" \
  "$REPO_ROOT/formal/Proofs/VuroModel/OracleCli.lean" \
  "$REPO_ROOT/formal/coverage_obligations.json"
do
  if [[ ! -s "$req" ]]; then
    echo "ERROR: missing or empty PLT-008 artifact: $req" >&2
    exit 1
  fi
done

# 2. Enforce zero forbidden tokens and strict total LOC < 4500 budget across owned files.
python3 - "$REPO_ROOT" <<'PY'
import pathlib, re, sys

repo = pathlib.Path(sys.argv[1])
forbidden = re.compile(r"\b(sorry|axiom|native_decide)\b")
for sub in ("formal/Specs", "formal/Proofs"):
    for fp in sorted((repo / sub).rglob("*.lean")):
        in_block = False
        for lineno, line in enumerate(fp.read_text(encoding="utf-8").splitlines(), 1):
            if "/-" in line:
                in_block = True
            if in_block:
                if "-/" in line:
                    in_block = False
                continue
            code = line.split("--", 1)[0]
            m = forbidden.search(code)
            if m:
                raise SystemExit(f"ERROR: forbidden Lean token '{m.group(1)}' in {fp}:{lineno}")

owned = [
    repo / "formal/lakefile.toml",
    *sorted((repo / "formal/Specs/Models").glob("*.lean")),
    repo / "formal/Proofs/VuroModel.lean",
    *sorted((repo / "formal/Proofs/VuroModel").glob("*.lean")),
    repo / "formal/coverage_obligations.json",
    repo / "verify/gates/PLT-008.sh",
]
total_loc = sum(len(p.read_text(encoding="utf-8").splitlines()) for p in owned)
if total_loc >= 4500:
    raise SystemExit(f"ERROR: PLT-008 total LOC {total_loc} >= 4500 budget")
print(f"Token purity & LOC budget passed: {total_loc} LOC (< 4500), 0 forbidden tokens.")
PY

# 3. Kernel-certify VuroModel.model_soundness (lake build + leanchecker + strict axiom allowlist).
python3 "$B3_EXEC_SCRIPTS/verify_lean.py" oracle lean:VuroModel.model_soundness \
  --project "$REPO_ROOT/formal" \
  --spec-dir Specs

# 4. Re-run PLT-002.sh to guarantee zero regression on VuroFormal.core_soundness.
bash "$REPO_ROOT/verify/gates/PLT-002.sh"

# 5. Build vuro_model_oracle and verify deterministic parity of coverage_obligations.json + proof_ref audit.
(cd "$REPO_ROOT/formal" && lake build vuro_model_oracle)
ORACLE_BIN="$REPO_ROOT/formal/.lake/build/bin/vuro_model_oracle"
TMP_OB="$(mktemp)"
trap 'rm -f "$TMP_OB"' EXIT
"$ORACLE_BIN" --export-obligations "$TMP_OB"
diff -u "$REPO_ROOT/formal/coverage_obligations.json" "$TMP_OB"

python3 - "$REPO_ROOT" <<'PY'
import json, pathlib, subprocess, sys

repo = pathlib.Path(sys.argv[1])
doc = json.loads((repo / "formal/coverage_obligations.json").read_text(encoding="utf-8"))
obs = doc["obligations"]
req = {"id", "machine", "state_class", "event_class", "guard_outcome", "reachable", "proof_ref"}
ids = set()
machines = set()
proof_refs = set()
for o in obs:
    assert req <= set(o.keys()), f"missing keys in {o}"
    assert o["id"] not in ids, f"duplicate obligation id {o['id']}"
    ids.add(o["id"])
    machines.add(o["machine"])
    proof_refs.add(o["proof_ref"])
assert machines == {"PoolU32", "PerceusI32", "IoReactor", "SandboxLease", "VuroCoreSem"}, machines
reach = sum(1 for o in obs if o["reachable"])
unreach = sum(1 for o in obs if not o["reachable"])
assert doc["total_cells"] == len(obs) and doc["reachable_cells"] == reach and doc["unreachable_cells"] == unreach

snippet = "import VuroModel\n" + "\n".join(f"#check @{r}" for r in sorted(proof_refs)) + "\n"
res = subprocess.run(["lake", "env", "lean", "--stdin"], cwd=repo / "formal", input=snippet, capture_output=True, text=True)
if res.returncode != 0:
    raise SystemExit(f"ERROR: invalid proof_ref in coverage_obligations.json:\n{res.stdout}{res.stderr}")
print(f"Coverage obligations verified: {len(obs)} cells ({reach} reachable, {unreach} proved-unreachable), {len(proof_refs)} theorem refs checked.")
PY

# 6. Smoke-test vuro_model_oracle --step-stdin across all 5 state machines.
python3 - "$ORACLE_BIN" <<'PY'
import json, subprocess, sys

oracle = sys.argv[1]
cases = [
    # PoolU32: alloc, get ok, tag mismatch, free, UAF get, penultimate retirement, zap
    ({"machine":"PoolU32","op":"reset","max_slots":1}, "okReset", "RESET"),
    ({"machine":"PoolU32","op":"alloc","tag":5,"payload":777}, "okAlloc", "P01"),
    ({"machine":"PoolU32","op":"alloc","tag":5,"payload":888}, "errFull", "P02"),
    ({"machine":"PoolU32","op":"get","idx":0,"gen":0,"tag":5,"tag_lo":1,"tag_hi":10}, "okGet", "P03"),
    ({"machine":"PoolU32","op":"get","idx":0,"gen":0,"tag":5,"tag_lo":6,"tag_hi":10}, "errTagMismatch", "P05"),
    ({"machine":"PoolU32","op":"free","idx":0,"gen":0,"tag":5}, "okFreed", "P10"),
    ({"machine":"PoolU32","op":"get","idx":0,"gen":0,"tag":5,"tag_lo":0,"tag_hi":10}, "errNotLive", "P06"),
    ({"machine":"PoolU32","op":"reset","max_slots":1,"seed_penultimate":True}, "okReset", "RESET"),
    ({"machine":"PoolU32","op":"free","idx":0,"gen":4294967294,"tag":1}, "okRetired", "P11"),
    ({"machine":"PoolU32","op":"reclaim","idx":0}, "errNotZapped", "P16"),
    # PerceusI32: dropReuse unique vs shared, INT32_MAX -> INT32_MIN sticky immortal, promoteAtomic
    ({"machine":"PerceusI32","op":"reset","rc":0}, "okReset", "RESET"),
    ({"machine":"PerceusI32","op":"dropReuse"}, "okReuseToken", "R03"),
    ({"machine":"PerceusI32","op":"dup"}, "okLocalDup", "R01"),
    ({"machine":"PerceusI32","op":"dropReuse"}, "okDropNoReuse", "R09"),
    ({"machine":"PerceusI32","op":"promoteAtomic"}, "okPromoted", "R04"),
    ({"machine":"PerceusI32","op":"writeUnique"}, "errNotUnique", "R18"),
    ({"machine":"PerceusI32","op":"reset","rc":2147483647}, "okReset", "RESET"),
    ({"machine":"PerceusI32","op":"dup"}, "okSaturatedSticky", "R07"),
    ({"machine":"PerceusI32","op":"drop"}, "okStickyNoop", "R19"),
    # IoReactor: init grow, enterStatic, static grow forbidden, submit, reentrant, full, poisoned, futex collision
    ({"machine":"IoReactor","op":"reset","slabs":2,"op_cap":1}, "okReset", "RESET"),
    ({"machine":"IoReactor","op":"growSlabPool","count":1}, "okGrewSlabs", "I01"),
    ({"machine":"IoReactor","op":"enterStatic"}, "okEnteredStatic", "I02"),
    ({"machine":"IoReactor","op":"growSlabPool","count":1}, "errHeapForbiddenStatic", "I03"),
    ({"machine":"IoReactor","op":"setSubmitting","flag":True}, "okSubmittingUpdated", "I05"),
    ({"machine":"IoReactor","op":"submitOp","op_id":1,"slab_idx":0}, "errReentrant", "I05"),
    ({"machine":"IoReactor","op":"setSubmitting","flag":False}, "okSubmittingUpdated", "I05"),
    ({"machine":"IoReactor","op":"poisonSlab","slab_idx":1}, "okPoisoned", "I11"),
    ({"machine":"IoReactor","op":"submitOp","op_id":1,"slab_idx":1}, "errSlabPoisoned", "I08"),
    ({"machine":"IoReactor","op":"submitOp","op_id":1,"slab_idx":0}, "okSubmitted", "I04"),
    ({"machine":"IoReactor","op":"submitOp","op_id":2,"slab_idx":2}, "errOpPoolFull", "I06"),
    ({"machine":"IoReactor","op":"futexWait","addr":4096,"tid":10,"cur_val":0,"exp_val":0,"deadline":100}, "okFutexWaiting", "I14"),
    ({"machine":"IoReactor","op":"futexWait","addr":8192,"tid":11,"cur_val":0,"exp_val":0,"deadline":100}, "okFutexWaiting", "I14"),
    ({"machine":"IoReactor","op":"futexWakeExact","addr":4096,"count":5}, "okFutexWoken", "I16"),
    # SandboxLease: quota rollback, guard page, termination non-swallowable, shared no-mut, leases block detach/grow
    ({"machine":"SandboxLease","op":"reset","soft_limit":1024,"hard_limit":2048,"buf_state":"attached","buf_len":65536,"buf_max_pages":2}, "okReset", "RESET"),
    ({"machine":"SandboxLease","op":"allocBytes","bytes":1500,"reclaimable":0}, "okAllocSoftPressure", "S02"),
    ({"machine":"SandboxLease","op":"allocBytes","bytes":1000,"reclaimable":0}, "errQuotaExceeded", "S04"),
    ({"machine":"SandboxLease","op":"accessPayload","addr":4096,"len":16}, "errGuardPageViolation", "S07"),
    ({"machine":"SandboxLease","op":"enterCall"}, "okCallEntered", "S11"),
    ({"machine":"SandboxLease","op":"pushTryFrame"}, "okTryPushed", "S11"),
    ({"machine":"SandboxLease","op":"requestInterrupt","level":"terminateOnly"}, "okInterruptArmed", "S08"),
    ({"machine":"SandboxLease","op":"popTryFrame","try_swallow":True}, "okPropagateTermination", "S13"),
    ({"machine":"SandboxLease","op":"clearInterrupt"}, "errTerminationActive", "S10"),
    ({"machine":"SandboxLease","op":"acquireLease","want_mut":True}, "okLeaseAcquired", "S16"),
    ({"machine":"SandboxLease","op":"detachBuffer"}, "errLeasesActive", "S19"),
    ({"machine":"SandboxLease","op":"wasmGrow","delta_pages":1}, "errLeasesActive", "S19"),
    ({"machine":"SandboxLease","op":"releaseLease"}, "okLeaseReleased", "S16"),
    ({"machine":"SandboxLease","op":"wasmGrow","delta_pages":2}, "errWasmPageLimit", "S21"),
    ({"machine":"SandboxLease","op":"reset","soft_limit":1024,"hard_limit":2048,"buf_state":"shared","buf_len":65536,"buf_max_pages":2}, "okReset", "RESET"),
    ({"machine":"SandboxLease","op":"acquireLease","want_mut":True}, "errSharedNoMutSlice", "S18"),
    # VuroCoreSem: TypedArray wraparound, ToUint8Clamp, DoubleToInt32, INT64_MIN/-1, maskedShift, -0.0/NaN, JSON security, hash, AoS==SoA
    ({"machine":"VuroCoreSem","op":"validateTypedArray","kind":"f64","byte_offset":8,"length":4,"buf_len":40}, "okValid", "C01"),
    ({"machine":"VuroCoreSem","op":"validateTypedArray","kind":"f64","byte_offset":4,"length":1,"buf_len":40}, "errMisaligned", "C02"),
    ({"machine":"VuroCoreSem","op":"validateTypedArray","kind":"f64","byte_offset":0,"length":2305843009213693953,"buf_len":64}, "errOutOfBounds", "C03"),
    ({"machine":"VuroCoreSem","op":"toUint8Clamp","bits":4609434218613702656}, "okClampedU8", "C04"),
    ({"machine":"VuroCoreSem","op":"doubleToInt32","bits":9221120237041090560}, "okInt32", "C05"),
    ({"machine":"VuroCoreSem","op":"checkedDivI64","a":-9223372036854775808,"b":-1}, "errOverflow", "C08"),
    ({"machine":"VuroCoreSem","op":"maskedShift","y":100,"width":32}, "okMaskedShift", "C09"),
    ({"machine":"VuroCoreSem","op":"floatSem","bits":9221120237041090560}, "okFloatSem", "C10"),
    ({"machine":"VuroCoreSem","op":"parseJson","max_depth":4,"text":"{\"ok\":[1,true,null]}"}, "okJsonDone", "C11"),
    ({"machine":"VuroCoreSem","op":"parseJson","max_depth":2,"text":"[[[]]]"}, "errDepthExceeded", "C12"),
    ({"machine":"VuroCoreSem","op":"parseJson","max_depth":4,"bytes":[34,1,34]}, "errControlChar", "C13"),
    ({"machine":"VuroCoreSem","op":"parseJson","max_depth":4,"text":"\"\\uD800\""}, "errLoneSurrogate", "C14"),
    ({"machine":"VuroCoreSem","op":"parseJson","max_depth":4,"text":"007"}, "errLeadingZero", "C15"),
    ({"machine":"VuroCoreSem","op":"stringHash","seed":42,"text":"vuro"}, "okEquivAndNonZero", "C16"),
    ({"machine":"VuroCoreSem","op":"aosSoaCheck","dt":3}, "okEquivAndNonZero", "C16"),
]

payload = "\n".join(json.dumps(c[0]) for c in cases) + "\n"
proc = subprocess.run([oracle, "--step-stdin"], input=payload, capture_output=True, text=True, check=True)
lines = [l for l in proc.stdout.splitlines() if l.strip()]
assert len(lines) == len(cases), f"expected {len(cases)} responses, got {len(lines)}"
for (req, exp_out, exp_cid), raw in zip(cases, lines):
    resp = json.loads(raw)
    assert resp.get("ok") is True, f"step failed for {req}: {resp}"
    assert resp["outcome"] == exp_out, f"outcome mismatch for {req}: got {resp['outcome']} != {exp_out}"
    assert resp["cell_id"] == exp_cid, f"cell_id mismatch for {req}: got {resp['cell_id']} != {exp_cid}"
print(f"Oracle --step-stdin smoke suite passed: {len(cases)} steps across all 5 machines.")
PY

echo "PLT-008 gate PASSED."
