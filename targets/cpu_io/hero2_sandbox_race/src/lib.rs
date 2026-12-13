// SPDX-License-Identifier: Apache-2.0
//! Hero 2 (`CIO-007`): Equalized 100-Sandbox Isolation Race & Live Adversarial Red-Team Suite.
//!
//! Strictly separates isolation classes so in-process cages are NEVER conflated with OS kernel
//! process isolation:
//! - **Class A (`class_a`)**: In-process / same-process multi-tenant isolation (100 live tenants):
//!   - Tier S1 (`VirtualCage` + trusted `vuroc` AOT C11 dylib + `VuroStackGuard` + `SandboxQuota`)
//!   - Tier S2 (`wasmtime` AOT no-JIT `.cwasm` from verified `VRB2` `\0asm`, fuel + 4 MiB cap)
//!   - Node.js (`worker_threads` V8 Isolates AND `vm.Context` shared-isolate realms)
//!   - Bun (`worker_threads` JSC Isolates AND `vm.Context` shared-VM realms)
//! - **Class B (`class_b`)**: OS kernel process confinement (100 live Apple Seatbelt / Linux
//!   seccomp-Landlock worker processes) reported in an honest separate table.
//! - **Live Red-Team (`redteam`)**: 5 real live attack classes (10k-deep JSON bomb, >4 MiB OOM
//!   memory spray, generational UAF handle-replay, infinite loop `!Terminate` preemption, and
//!   Class B kernel `EPERM` egress/fs-write + Tier S2 WASI import escape probes) across all tiers.

pub mod class_a;
pub mod class_b;
pub mod mem_probe;
pub mod redteam;
pub mod stats;
pub mod workload;

pub const RING_CLASS: &str = "ring1";
pub const BLUEPRINT_ITEM: &str = "CIO-007";
pub const DEFAULT_TENANTS: usize = 100;
pub const DEFAULT_ABBA_ROUNDS: usize = 16;
pub const MAX_TENANT_MEMORY_BYTES: usize = 4 * 1024 * 1024;
pub const JSON_BOMB_DEPTH: usize = 10_000;
pub const JSON_MAX_ALLOWED_DEPTH: usize = 64;
