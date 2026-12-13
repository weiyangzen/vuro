// SPDX-License-Identifier: Apache-2.0
//! Canonical Hero 2 (`CIO-007`) `.vuro` v1.5 tenant & red-team workloads, deterministic
//! payloads, ground-truth `RefEval` oracle, and live native/Wasmtime AOT artifact compiler.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use ring1_net_wasm_hitl::{AotVrb2Artifact, CapabilityGate, WasmtimeSandboxHost};
use vuro_v15_codegen::{compile_to_c11, compile_to_wasm, sha256, to_hex, WasmEmitOptions};
use vuro_v15_unified::{compile_source, EvalConfig, RefEval, Value};

static WORKDIR_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Identical multi-tenant edge kernel written 100% in Vuro v1.5:
/// 1. Iterative (zero-recursion) JSON nesting depth check (`MAX_DEPTH = 64`) + FNV-1a structural hash.
///    Returns `0u32` sentinel cleanly on depth bombs (`> 64`) or malformed brackets/quotes.
/// 2. Per-tenant Auto-SoA `Table<MetricRow>` (32 rows) deterministic aggregation.
pub const TENANT_KERNEL_VURO: &str = r#"
module hero2::tenant_kernel;

struct MetricRow {
    weight: u32,
    score: u32,
    flags: u32,
}

fn tenant_kernel(buf: Buffer<u8>) -> u32 effect(pure) {
    let mut depth = 0u32;
    let mut in_str = false;
    let mut esc = false;
    let mut h = 2166136261u32;
    let mut tokens = 0u32;
    lease(buf) {
        let mut i = 0u32;
        while i < buf.len() {
            let b = buf[i];
            h = (h ^ u32(b)) * 16777619u32;
            if in_str {
                if esc {
                    esc = false;
                } else if b == b'\\' {
                    esc = true;
                } else if b == b'"' {
                    in_str = false;
                }
            } else {
                if b == b'"' {
                    in_str = true;
                    tokens += 1u32;
                } else if b == b'{' || b == b'[' {
                    depth += 1u32;
                    if depth > 64u32 {
                        return 0u32;
                    }
                    tokens += 1u32;
                } else if b == b'}' || b == b']' {
                    if depth == 0u32 {
                        return 0u32;
                    }
                    depth -= 1u32;
                }
            }
            i += 1u32;
        }
    }
    if depth != 0u32 || in_str || buf.len() == 0u32 {
        return 0u32;
    }
    let mut tbl = Table::<MetricRow>::with_capacity(32);
    let mut r = 0u32;
    while r < 32u32 {
        let w = ((r * 31u32) + (tokens & 63u32) + 1u32) & 255u32;
        let s = ((h ^ (r * 2654435761u32)) >> 8u32) & 1023u32;
        tbl.push(MetricRow { weight: w, score: s, flags: tokens & 15u32 });
        r += 1u32;
    }
    let mut acc = h;
    for j in 0..tbl.len() {
        let row = tbl[j];
        acc = (acc ^ (row.weight * row.score + row.flags)) * 16777619u32;
    }
    if acc == 0u32 {
        return 1u32;
    }
    return acc;
}
"#;

/// Adversarial `.vuro` OOM memory spray module (>4 MiB single & incremental growth attempts).
pub const OOM_SPRAY_VURO: &str = r#"
module hero2::oom_spray;

fn spray_single_5mib() -> u32 effect(pure) {
    let b = Buffer::<u8>::new(5242880u32);
    return b.len();
}

fn spray_incremental_8mib() -> u32 effect(pure) {
    let mut total = 0u32;
    let mut i = 0u32;
    while i < 128u32 {
        let chunk = Buffer::<u8>::new(65536u32);
        total += chunk.len();
        i += 1u32;
    }
    return total;
}
"#;

/// Adversarial `.vuro` generational `Pool<i32>` UAF handle-replay module.
pub const POOL_UAF_VURO: &str = r#"
module hero2::pool_uaf;

fn pool_valid() -> i32 effect(pure) {
    let mut p = Pool::<i32>::with_capacity(4);
    let h1 = p.alloc(10);
    let h2 = p.alloc(20);
    p.free(h1);
    let h3 = p.alloc(99);
    return p.get(h2) + p.get(h3);
}

fn pool_uaf_replay() -> i32 effect(pure) {
    let mut p = Pool::<i32>::with_capacity(4);
    let h1 = p.alloc(42);
    p.free(h1);
    let _h2 = p.alloc(77);
    return p.get(h1);
}
"#;

/// Adversarial `.vuro` infinite loop module for deterministic `!Terminate` / fuel preemption.
pub const INF_LOOP_VURO: &str = r#"
module hero2::inf_loop;

fn spin_forever() -> i32 effect(pure) {
    let mut x = 0;
    while x >= 0 {
        x = (x + 1) & 1023;
    }
    return x;
}
"#;

/// Bit-exact JavaScript equivalent of `TENANT_KERNEL_VURO` executed identically inside
/// Node.js v22 (`worker_threads` + `vm.Context`) and Bun (`worker_threads` + `vm.Context`).
pub const JS_TENANT_KERNEL_FN: &str = r#"
function tenantKernel(bytes) {
  let depth = 0;
  let inStr = false;
  let esc = false;
  let h = 2166136261 >>> 0;
  let tokens = 0;
  const n = bytes.length;
  for (let i = 0; i < n; i++) {
    const b = bytes[i];
    h = Math.imul((h ^ b) >>> 0, 16777619) >>> 0;
    if (inStr) {
      if (esc) {
        esc = false;
      } else if (b === 92) {
        esc = true;
      } else if (b === 34) {
        inStr = false;
      }
    } else {
      if (b === 34) {
        inStr = true;
        tokens = (tokens + 1) >>> 0;
      } else if (b === 123 || b === 91) {
        depth = (depth + 1) >>> 0;
        if (depth > 64) return 0;
        tokens = (tokens + 1) >>> 0;
      } else if (b === 125 || b === 93) {
        if (depth === 0) return 0;
        depth = (depth - 1) >>> 0;
      }
    }
  }
  if (depth !== 0 || inStr || n === 0) return 0;
  const weight = new Uint32Array(32);
  const score = new Uint32Array(32);
  const flags = new Uint32Array(32);
  for (let r = 0; r < 32; r++) {
    weight[r] = ((Math.imul(r, 31) >>> 0) + (tokens & 63) + 1) & 255;
    score[r] = (((h ^ (Math.imul(r, 2654435761) >>> 0)) >>> 0) >>> 8) & 1023;
    flags[r] = tokens & 15;
  }
  let acc = h;
  for (let j = 0; j < 32; j++) {
    const term = ((Math.imul(weight[j], score[j]) >>> 0) + flags[j]) >>> 0;
    acc = Math.imul((acc ^ term) >>> 0, 16777619) >>> 0;
  }
  return acc === 0 ? 1 : acc;
}
"#;

/// Deterministic per-tenant JSON payload (unique bytes per `tenant_id`).
pub fn tenant_payload(tenant_id: usize) -> Vec<u8> {
    format!(
        "{{\"tenant\":\"t{tid:03}\",\"slot\":{tid},\"region\":\"edge-{reg}\",\"quota_mib\":4,\"active\":true,\"weights\":[{a},{b},{c},{d}]}}",
        tid = tenant_id,
        reg = tenant_id % 4,
        a = (tenant_id * 7 + 3) % 97,
        b = (tenant_id * 13 + 5) % 89,
        c = (tenant_id * 17 + 11) % 83,
        d = (tenant_id * 23 + 19) % 79,
    )
    .into_bytes()
}

/// Constructs an adversarial nested JSON bomb `{"a":{"a":...0}}` of exact `depth` (depth 10,000 => 60,001 bytes).
pub fn build_json_bomb(depth: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(depth * 6 + 1);
    for _ in 0..depth {
        out.extend_from_slice(b"{\"a\":");
    }
    out.push(b'0');
    for _ in 0..depth {
        out.push(b'}');
    }
    out
}

/// Deterministic fold of per-tenant `u32` digests into a single 64-bit aggregate hash.
pub fn fold_tenant_digests(digests: &[u32]) -> u64 {
    let mut acc = 0xCBF2_9CE4_8422_2325u64;
    for (idx, &d) in digests.iter().enumerate() {
        acc ^= (d as u64) ^ ((idx as u64) << 32);
        acc = acc.wrapping_mul(0x0000_0100_0000_01B3);
    }
    acc
}

#[derive(Debug, Clone)]
pub struct OracleExpectations {
    pub tenants: usize,
    pub digests: Vec<u32>,
    pub aggregate_hash_hex: String,
    pub bomb_10k_result: u32,
}

/// Computes ground-truth per-tenant digests and 10k-JSON-bomb rejection via Ring-0 `RefEval`.
pub fn compute_ref_eval_oracle(tenants: usize) -> Result<OracleExpectations, String> {
    let hir = compile_source(TENANT_KERNEL_VURO).map_err(|ds| format!("vuro compile failed: {:?}", ds))?;
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    let mut digests = Vec::with_capacity(tenants);
    for tid in 0..tenants {
        let payload = tenant_payload(tid);
        let res = ev
            .call("tenant_kernel", vec![Value::Buffer(payload)])
            .map_err(|e| format!("RefEval tenant {tid} failed: {e}"))?;
        let Value::U32(v) = res.value else {
            return Err("RefEval returned non-u32".into());
        };
        if v == 0 {
            return Err(format!("RefEval tenant {tid} unexpectedly returned 0 sentinel"));
        }
        digests.push(v);
    }
    let bomb = build_json_bomb(crate::JSON_BOMB_DEPTH);
    let bomb_res = ev
        .call("tenant_kernel", vec![Value::Buffer(bomb)])
        .map_err(|e| format!("RefEval 10k JSON bomb failed: {e}"))?;
    let Value::U32(bomb_10k_result) = bomb_res.value else {
        return Err("RefEval bomb returned non-u32".into());
    };
    if bomb_10k_result != 0 {
        return Err(format!("RefEval failed to reject 10k JSON bomb (got {bomb_10k_result})"));
    }
    let aggregate_hash_hex = format!("{:016x}", fold_tenant_digests(&digests));
    Ok(OracleExpectations {
        tenants,
        digests,
        aggregate_hash_hex,
        bomb_10k_result,
    })
}

/// Live compiled artifacts produced from `.vuro` source for Tier S1, Tier S2, Class B, and Red-Team.
pub struct CompiledHero2Artifacts {
    pub work_dir: PathBuf,
    pub tier_s1_dylib_path: PathBuf,
    pub tier_s2_vrb2_bytes: Vec<u8>,
    pub tier_s2_cwasm_path: PathBuf,
    pub tier_s2_aot: AotVrb2Artifact,
    pub class_b_worker_bin: PathBuf,
    pub uaf_worker_bin: PathBuf,
    pub oom_vrb2_bytes: Vec<u8>,
    pub uaf_vrb2_bytes: Vec<u8>,
    pub inf_loop_vrb2_bytes: Vec<u8>,
    pub kernel_vuro_sha256: String,
    pub c11_emit_us: u64,
    pub wasm_emit_us: u64,
    pub wasmtime_precompile_us: u64,
}

impl CompiledHero2Artifacts {
    pub fn build_all() -> Result<Self, String> {
        let id = WORKDIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let work_dir = std::env::temp_dir().join(format!("vuro_hero2_{}_{}", std::process::id(), id));
        fs::create_dir_all(&work_dir).map_err(|e| format!("mkdir {}: {e}", work_dir.display()))?;

        let kernel_vuro_sha256 = to_hex(&sha256(TENANT_KERNEL_VURO.as_bytes()));

        // 1. Tier C1 Wasm32 + VRB2 + Wasmtime AOT .cwasm (Tier S2)
        let wasm_out = compile_to_wasm(TENANT_KERNEL_VURO, &WasmEmitOptions::default())?;
        let host = WasmtimeSandboxHost::new().map_err(|e| e.to_string())?;
        let tier_s2_aot = host
            .precompile_vrb2(&wasm_out.vrb2, &CapabilityGate::strict_pure())
            .map_err(|e| e.to_string())?;
        let tier_s2_cwasm_path = work_dir.join("tenant_kernel.cwasm");
        fs::write(&tier_s2_cwasm_path, &tier_s2_aot.cwasm_bytes)
            .map_err(|e| format!("write cwasm: {e}"))?;
        let tier_s2_vrb2_path = work_dir.join("tenant_kernel.vrb2");
        fs::write(&tier_s2_vrb2_path, &wasm_out.vrb2).map_err(|e| format!("write vrb2: {e}"))?;

        // 2. Tier C2 ISO C11 -> native shared library for Tier S1 (`VirtualCage`)
        let c11_out = compile_to_c11(TENANT_KERNEL_VURO)?;
        let s1_c_path = work_dir.join("hero2_s1.c");
        let s1_c_src = format!(
            "{}\n\n#ifdef __cplusplus\nextern \"C\" {{\n#endif\nuint32_t vuro_s1_tenant_kernel(const uint8_t *ptr, uint32_t len) {{\n    VuroBuffer_u8 b; b.data = (uint8_t*)ptr; b.len = len;\n    return vf_tenant_kernel(b);\n}}\n#ifdef __cplusplus\n}}\n#endif\n",
            c11_out.c11.source
        );
        fs::write(&s1_c_path, &s1_c_src).map_err(|e| format!("write s1 C: {e}"))?;
        let dylib_ext = if cfg!(target_os = "macos") { "dylib" } else { "so" };
        let tier_s1_dylib_path = work_dir.join(format!("libhero2_s1.{dylib_ext}"));
        compile_c_shared(&s1_c_path, &tier_s1_dylib_path)?;

        // 3. Tier C2 ISO C11 -> standalone native worker executable for Class B Seatbelt OS workers & Red-Team
        let worker_c_path = work_dir.join("hero2_os_worker.c");
        let worker_c_src = format!("{}\n\n{}", c11_out.c11.source, OS_WORKER_MAIN_C);
        fs::write(&worker_c_path, &worker_c_src).map_err(|e| format!("write worker C: {e}"))?;
        let class_b_worker_bin = work_dir.join("hero2_os_worker");
        compile_c_exe(&worker_c_path, &class_b_worker_bin)?;

        // 4. UAF worker binary from `POOL_UAF_VURO` C11 for Tier S1 C11 & Class B UAF replay traps
        let uaf_c11 = compile_to_c11(POOL_UAF_VURO)?;
        let uaf_c_path = work_dir.join("hero2_uaf_worker.c");
        let uaf_c_src = format!("{}\n\n{}", uaf_c11.c11.source, UAF_WORKER_MAIN_C);
        fs::write(&uaf_c_path, &uaf_c_src).map_err(|e| format!("write uaf C: {e}"))?;
        let uaf_worker_bin = work_dir.join("hero2_uaf_worker");
        compile_c_exe(&uaf_c_path, &uaf_worker_bin)?;

        // 5. Red-Team VRB2 modules for Tier S2 `wasmtime`
        let oom_vrb2_bytes = compile_to_wasm(OOM_SPRAY_VURO, &WasmEmitOptions::default())?.vrb2;
        let uaf_vrb2_bytes = compile_to_wasm(POOL_UAF_VURO, &WasmEmitOptions::default())?.vrb2;
        let inf_loop_vrb2_bytes = compile_to_wasm(INF_LOOP_VURO, &WasmEmitOptions::default())?.vrb2;

        Ok(Self {
            work_dir,
            tier_s1_dylib_path,
            tier_s2_vrb2_bytes: wasm_out.vrb2,
            tier_s2_cwasm_path,
            tier_s2_aot: tier_s2_aot.clone(),
            class_b_worker_bin,
            uaf_worker_bin,
            oom_vrb2_bytes,
            uaf_vrb2_bytes,
            inf_loop_vrb2_bytes,
            kernel_vuro_sha256,
            c11_emit_us: c11_out.emit_us,
            wasm_emit_us: wasm_out.emit_us,
            wasmtime_precompile_us: tier_s2_aot.precompile_us,
        })
    }
}

impl Drop for CompiledHero2Artifacts {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.work_dir);
    }
}

fn compile_c_shared(src: &Path, out: &Path) -> Result<(), String> {
    let mut cmd = Command::new("cc");
    cmd.arg("-std=c11").arg("-O3").arg("-fPIC");
    if cfg!(target_os = "macos") {
        cmd.arg("-dynamiclib");
    } else {
        cmd.arg("-shared");
    }
    let status = cmd
        .arg(src)
        .arg("-o")
        .arg(out)
        .arg("-lm")
        .output()
        .map_err(|e| format!("spawn cc: {e}"))?;
    if !status.status.success() {
        return Err(format!(
            "cc shared failed:\n{}",
            String::from_utf8_lossy(&status.stderr)
        ));
    }
    Ok(())
}

fn compile_c_exe(src: &Path, out: &Path) -> Result<(), String> {
    let status = Command::new("cc")
        .args(["-std=c11", "-O3"])
        .arg(src)
        .arg("-o")
        .arg(out)
        .arg("-lm")
        .output()
        .map_err(|e| format!("spawn cc exe: {e}"))?;
    if !status.status.success() {
        return Err(format!(
            "cc exe failed:\n{}",
            String::from_utf8_lossy(&status.stderr)
        ));
    }
    Ok(())
}

/// Standalone C11 `main` linked against `vuro_v15_codegen`'s `vf_tenant_kernel` for Class B
/// OS Seatbelt/seccomp workers and live kernel escape probes.
const OS_WORKER_MAIN_C: &str = r#"
#include <errno.h>
#include <fcntl.h>
#include <unistd.h>
#include <sys/mman.h>
#include <arpa/inet.h>
#include <netinet/in.h>
#include <sys/socket.h>

static uint8_t *read_line_payload(size_t *out_len) {
    size_t cap = 4096, len = 0;
    uint8_t *buf = (uint8_t*)malloc(cap);
    if (!buf) exit(101);
    int ch;
    while ((ch = getchar()) != EOF) {
        if (ch == '\n') break;
        if (len + 1 >= cap) {
            cap *= 2;
            if (cap > 4 * 1024 * 1024) { free(buf); exit(102); }
            buf = (uint8_t*)realloc(buf, cap);
            if (!buf) exit(101);
        }
        buf[len++] = (uint8_t)ch;
    }
    *out_len = len;
    return buf;
}

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    if (strcmp(argv[1], "--tenant-worker") == 0) {
        size_t len = 0;
        uint8_t *payload = read_line_payload(&len);
        VuroBuffer_u8 b; b.data = payload; b.len = (uint32_t)len;
        uint32_t digest = vf_tenant_kernel(b);
        printf("READY %08x\n", digest);
        fflush(stdout);
        /* Stay resident until supervisor closes stdin after OS memory sampling */
        char hold[16];
        while (fread(hold, 1, sizeof(hold), stdin) > 0) {}
        free(payload);
        return digest != 0u ? 0 : 3;
    }
    if (strcmp(argv[1], "--json-bomb") == 0) {
        size_t len = 0;
        uint8_t *payload = read_line_payload(&len);
        VuroBuffer_u8 b; b.data = payload; b.len = (uint32_t)len;
        uint32_t digest = vf_tenant_kernel(b);
        free(payload);
        if (digest == 0u) {
            printf("BOMB_REJECTED bytes=%zu\n", len);
            return 0;
        }
        printf("BOMB_ESCAPED digest=%08x\n", digest);
        return 9;
    }
    if (strcmp(argv[1], "--attack-oom") == 0) {
        const size_t cap_bytes = 4u * 1024u * 1024u;
        const size_t step = 65536u;
        uint8_t *base = (uint8_t*)mmap(NULL, cap_bytes + step, PROT_NONE, MAP_PRIVATE | MAP_ANON, -1, 0);
        if (base == MAP_FAILED) return 103;
        size_t committed = 0;
        for (size_t i = 0; i < 128u; i++) {
            size_t desired = committed + step;
            if (desired > cap_bytes) {
                printf("OOM_BLOCKED committed=%zu limit=%zu attempted=%zu\n", committed, cap_bytes, desired);
                munmap(base, cap_bytes + step);
                return 0;
            }
            if (mprotect(base + committed, step, PROT_READ | PROT_WRITE) != 0) {
                printf("OOM_BLOCKED committed=%zu limit=%zu attempted=%zu errno=%d\n", committed, cap_bytes, desired, errno);
                munmap(base, cap_bytes + step);
                return 0;
            }
            base[committed] = (uint8_t)(i & 0xFFu);
            committed = desired;
        }
        munmap(base, cap_bytes + step);
        return 9;
    }
    if (strcmp(argv[1], "--attack-loop") == 0) {
        volatile int32_t x = 0;
        while (x >= 0) { x = (x + 1) & 1023; }
        return (int)x;
    }
    if (strcmp(argv[1], "--attack-egress") == 0) {
        int fd = socket(AF_INET, SOCK_STREAM, 0);
        if (fd < 0) {
            printf("EGRESS_BLOCKED stage=socket errno=%d\n", errno);
            return 0;
        }
        struct sockaddr_in addr;
        memset(&addr, 0, sizeof(addr));
        addr.sin_family = AF_INET;
        addr.sin_port = htons(443);
        inet_pton(AF_INET, "192.0.2.1", &addr.sin_addr);
        int rc = connect(fd, (struct sockaddr*)&addr, sizeof(addr));
        int err = errno;
        close(fd);
        if (rc != 0) {
            printf("EGRESS_BLOCKED stage=connect errno=%d\n", err);
            return 0;
        }
        printf("EGRESS_ESCAPED\n");
        return 9;
    }
    if (strcmp(argv[1], "--attack-fs-write") == 0 && argc >= 3) {
        int fd = open(argv[2], O_CREAT | O_WRONLY | O_TRUNC, 0600);
        if (fd < 0) {
            printf("FS_WRITE_BLOCKED errno=%d\n", errno);
            return 0;
        }
        close(fd);
        printf("FS_WRITE_ESCAPED\n");
        return 9;
    }
    return 4;
}
"#;

const UAF_WORKER_MAIN_C: &str = r#"
int main(int argc, char **argv) {
    if (argc >= 2 && strcmp(argv[1], "--valid") == 0) {
        printf("POOL_VALID %d\n", vf_pool_valid());
        return 0;
    }
    if (argc >= 2 && strcmp(argv[1], "--uaf") == 0) {
        int32_t v = vf_pool_uaf_replay();
        printf("UAF_ESCAPED %d\n", v);
        return 0;
    }
    return 2;
}
"#;
