// SPDX-License-Identifier: Apache-2.0
//! Ring-1 Real `wasmtime` Tier-S2 Untrusted `.vrb` (`\0asm`) Sandbox Host.
//!
//! Unpacks and SHA-256 verifies real executable `VRB2` envelopes emitted by `vuro_v15_codegen`
//! (`PLT-029`), enforces static capability & import gating (0 WASI / filesystem / network
//! capabilities by default), precompiles Wasm32 to native AOT `.cwasm` machine code, and
//! instantiates via no-JIT `Module::deserialize` with:
//! - Deterministic `!Terminate` CPU preemption (`Config::consume_fuel(true)`)
//! - Hard linear-memory ceiling (`StoreLimitsBuilder` + `SandboxResourceLimiter`, default `4 MiB`)
//! - Strict zero-capability import gating (rejects unauthorized WASI / `env` imports)
//! - Clean trap classification distinguishing `OutOfFuel`, `MemoryLimitExceeded`, and `RuntimeTrap`

use std::collections::BTreeSet;
use std::fmt;
use std::time::Instant;

use sha2::{Digest, Sha256};
use vuro_v15_codegen::{
    unpack_and_verify_vrb2, Vrb2Error, Vrb2Verified, CAP_EXTERN_IMPORT, CAP_IO, CAP_NAPI_EXPORT,
    CAP_PURE, CAP_SHADER,
};
use wasmtime::{
    Config, Engine, Instance, Linker, Memory, Module, OptLevel, ResourceLimiter, Store,
    StoreLimits, StoreLimitsBuilder, Trap,
};

pub const DEFAULT_FUEL_BUDGET: u64 = 1_000_000;
pub const DEFAULT_MAX_MEMORY_BYTES: usize = 4 * 1024 * 1024; // 4 MiB hard ceiling
pub const DEFAULT_MAX_TABLE_ELEMENTS: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxError {
    Vrb2Rejected(String),
    CapabilityDenied { required_mask: u64, allowed_mask: u64 },
    UnauthorizedImport { module: String, name: String },
    AotIntegrityMismatch,
    CompileFailed(String),
    InstantiateFailed(String),
    MissingExport(String),
    OutOfFuel { fuel_budget: u64, fuel_consumed: u64 },
    MemoryLimitExceeded { limit_bytes: usize, attempted_bytes: usize, peak_bytes: usize, fuel_consumed: u64 },
    RuntimeTrap { kind: String, fuel_consumed: u64 },
    GuestMemoryOutOfBounds { ptr: usize, len: usize, mem_len: usize },
}

impl fmt::Display for SandboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Vrb2Rejected(e) => write!(f, "VRB2 envelope rejected: {}", e),
            Self::CapabilityDenied { required_mask, allowed_mask } => write!(
                f,
                "VRB2 capability mask 0x{:x} denied by sandbox policy 0x{:x}",
                required_mask, allowed_mask
            ),
            Self::UnauthorizedImport { module, name } => {
                write!(f, "unauthorized Wasm host import `{}::{}` blocked (zero-capability default)", module, name)
            }
            Self::AotIntegrityMismatch => write!(f, "AOT .cwasm SHA-256 integrity verification failed"),
            Self::CompileFailed(e) => write!(f, "wasmtime compilation failed: {}", e),
            Self::InstantiateFailed(e) => write!(f, "wasmtime instantiation failed: {}", e),
            Self::MissingExport(e) => write!(f, "missing Wasm export `{}`", e),
            Self::OutOfFuel { fuel_budget, fuel_consumed } => write!(
                f,
                "deterministic !Terminate fuel exhaustion trap ({}/{} fuel consumed)",
                fuel_consumed, fuel_budget
            ),
            Self::MemoryLimitExceeded { limit_bytes, attempted_bytes, peak_bytes, fuel_consumed } => write!(
                f,
                "hard linear-memory ceiling exceeded (attempted {} B > limit {} B, peak {} B, fuel={})",
                attempted_bytes, limit_bytes, peak_bytes, fuel_consumed
            ),
            Self::RuntimeTrap { kind, fuel_consumed } => {
                write!(f, "Wasm guest runtime trap: {} (fuel={})", kind, fuel_consumed)
            }
            Self::GuestMemoryOutOfBounds { ptr, len, mem_len } => {
                write!(f, "guest memory slice {}..{} out of bounds (len={})", ptr, ptr + len, mem_len)
            }
        }
    }
}

impl std::error::Error for SandboxError {}

impl From<Vrb2Error> for SandboxError {
    fn from(e: Vrb2Error) -> Self {
        Self::Vrb2Rejected(e.to_string())
    }
}

/// Static capability gate applied to `VRB2` envelopes & Wasm import tables BEFORE execution.
#[derive(Debug, Clone)]
pub struct CapabilityGate {
    /// Bitmask of allowed `VRB2` capability bits (default: `CAP_PURE | CAP_NAPI_EXPORT | CAP_SHADER`,
    /// rejecting `CAP_IO` and `CAP_EXTERN_IMPORT` unless explicitly granted).
    pub allowed_vrb2_mask: u64,
    /// Explicitly allowlisted `"env"` import names (empty by default: 0 host imports allowed).
    pub allowed_env_imports: BTreeSet<String>,
}

impl Default for CapabilityGate {
    fn default() -> Self {
        Self::strict_pure()
    }
}

impl CapabilityGate {
    /// Zero-capability pure compute sandbox: denies `CAP_IO`, denies `CAP_EXTERN_IMPORT`,
    /// and denies 100% of WASI / filesystem / network / host imports.
    pub fn strict_pure() -> Self {
        Self {
            allowed_vrb2_mask: CAP_PURE | CAP_NAPI_EXPORT | CAP_SHADER,
            allowed_env_imports: BTreeSet::new(),
        }
    }

    /// Allowlisted `env` host import opt-in (still denies WASI / IO unless explicitly masked).
    pub fn with_allowed_env_imports(mut self, names: &[&str]) -> Self {
        self.allowed_vrb2_mask |= CAP_EXTERN_IMPORT;
        for &n in names {
            self.allowed_env_imports.insert(n.to_string());
        }
        self
    }

    pub fn allow_io(mut self) -> Self {
        self.allowed_vrb2_mask |= CAP_IO;
        self
    }

    pub fn check_vrb2(&self, verified: &Vrb2Verified) -> Result<(), SandboxError> {
        let disallowed = verified.capability_mask & !self.allowed_vrb2_mask;
        if disallowed != 0 {
            return Err(SandboxError::CapabilityDenied {
                required_mask: verified.capability_mask,
                allowed_mask: self.allowed_vrb2_mask,
            });
        }
        Ok(())
    }

    pub fn check_module_imports(&self, module: &Module) -> Result<(), SandboxError> {
        for imp in module.imports() {
            let m = imp.module();
            let n = imp.name();
            if m != "env" || !self.allowed_env_imports.contains(n) {
                return Err(SandboxError::UnauthorizedImport {
                    module: m.to_string(),
                    name: n.to_string(),
                });
            }
        }
        Ok(())
    }
}

/// Per-instance resource ceilings enforced inside `wasmtime::Store`.
#[derive(Debug, Clone, Copy)]
pub struct SandboxLimits {
    pub fuel_budget: u64,
    pub max_memory_bytes: usize,
    pub max_table_elements: usize,
    pub max_instances: usize,
    pub max_memories: usize,
}

impl Default for SandboxLimits {
    fn default() -> Self {
        Self {
            fuel_budget: DEFAULT_FUEL_BUDGET,
            max_memory_bytes: DEFAULT_MAX_MEMORY_BYTES,
            max_table_elements: DEFAULT_MAX_TABLE_ELEMENTS,
            max_instances: 1,
            max_memories: 1,
        }
    }
}

impl SandboxLimits {
    pub fn with_fuel(mut self, fuel_budget: u64) -> Self {
        self.fuel_budget = fuel_budget;
        self
    }

    pub fn with_max_memory_bytes(mut self, max_memory_bytes: usize) -> Self {
        self.max_memory_bytes = max_memory_bytes;
        self
    }
}

/// Verified AOT-precompiled `.cwasm` artifact derived from a `VRB2` envelope.
#[derive(Debug, Clone)]
pub struct AotVrb2Artifact {
    pub vrb2_sha256_hex: String,
    pub capability_mask: u64,
    pub manifest_json: String,
    pub wasm_bytes_len: usize,
    pub cwasm_bytes: Vec<u8>,
    pub cwasm_sha256: [u8; 32],
    pub precompile_us: u64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ExecReceipt<T> {
    pub value: T,
    pub fuel_budget: u64,
    pub fuel_consumed: u64,
    pub fuel_remaining: u64,
    pub peak_memory_bytes: usize,
    pub exec_us: u64,
    pub aot_no_jit: bool,
}

struct SandboxResourceLimiter {
    inner: StoreLimits,
    max_memory_bytes: usize,
    peak_memory_bytes: usize,
    memory_grow_attempts: u64,
    memory_limit_denied: bool,
    last_denied_bytes: usize,
}

impl SandboxResourceLimiter {
    fn new(limits: SandboxLimits) -> Self {
        let inner = StoreLimitsBuilder::new()
            .memory_size(limits.max_memory_bytes)
            .table_elements(limits.max_table_elements)
            .instances(limits.max_instances)
            .memories(limits.max_memories)
            .build();
        Self {
            inner,
            max_memory_bytes: limits.max_memory_bytes,
            peak_memory_bytes: 0,
            memory_grow_attempts: 0,
            memory_limit_denied: false,
            last_denied_bytes: 0,
        }
    }
}

impl ResourceLimiter for SandboxResourceLimiter {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        self.memory_grow_attempts += 1;
        let allow = self.inner.memory_growing(current, desired, maximum)?;
        if allow {
            self.peak_memory_bytes = self.peak_memory_bytes.max(desired);
        } else {
            self.memory_limit_denied = true;
            self.last_denied_bytes = desired;
        }
        Ok(allow)
    }

    fn table_growing(
        &mut self,
        current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        self.inner.table_growing(current, desired, maximum)
    }
}

struct SandboxStoreState {
    limiter: SandboxResourceLimiter,
}

/// Real `wasmtime` Tier-S2 host supporting AOT precompilation, no-JIT deserialization,
/// deterministic fuel preemption, and hard linear-memory ceilings.
pub struct WasmtimeSandboxHost {
    engine: Engine,
}

impl WasmtimeSandboxHost {
    pub fn new() -> Result<Self, SandboxError> {
        let mut cfg = Config::new();
        cfg.consume_fuel(true);
        cfg.cranelift_opt_level(OptLevel::Speed);
        // Note: `wasmtime` `threads` feature is disabled at compile time (strictly single-threaded).
        let engine = Engine::new(&cfg).map_err(|e| SandboxError::CompileFailed(e.to_string()))?;
        Ok(Self { engine })
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// Unpack & verify a `VRB2` envelope, check static capabilities & imports, and AOT-precompile
    /// the executable `\0asm` payload into a tamper-checked `.cwasm` artifact.
    pub fn precompile_vrb2(
        &self,
        vrb2_bytes: &[u8],
        gate: &CapabilityGate,
    ) -> Result<AotVrb2Artifact, SandboxError> {
        let verified = unpack_and_verify_vrb2(vrb2_bytes)?;
        gate.check_vrb2(&verified)?;

        // Validate Wasm bytecode & inspect import table before emitting AOT machine code.
        let parsed = Module::new(&self.engine, &verified.wasm_bytes)
            .map_err(|e| SandboxError::CompileFailed(e.to_string()))?;
        gate.check_module_imports(&parsed)?;

        let t0 = Instant::now();
        let cwasm_bytes = self
            .engine
            .precompile_module(&verified.wasm_bytes)
            .map_err(|e| SandboxError::CompileFailed(e.to_string()))?;
        let precompile_us = t0.elapsed().as_micros() as u64;
        let cwasm_sha256: [u8; 32] = Sha256::digest(&cwasm_bytes).into();

        Ok(AotVrb2Artifact {
            vrb2_sha256_hex: verified.sha256_hex,
            capability_mask: verified.capability_mask,
            manifest_json: verified.manifest_json,
            wasm_bytes_len: verified.wasm_bytes.len(),
            cwasm_bytes,
            cwasm_sha256,
            precompile_us,
        })
    }

    /// Instantiate a verified AOT `.cwasm` artifact via no-JIT `Module::deserialize`.
    pub fn instantiate_aot(
        &self,
        aot: &AotVrb2Artifact,
        gate: &CapabilityGate,
        limits: SandboxLimits,
    ) -> Result<SandboxInstance, SandboxError> {
        let computed: [u8; 32] = Sha256::digest(&aot.cwasm_bytes).into();
        if !ct_eq_32(&computed, &aot.cwasm_sha256) {
            return Err(SandboxError::AotIntegrityMismatch);
        }
        // SAFETY: `cwasm_bytes` were produced by this `Engine::precompile_module` and passed
        // SHA-256 integrity verification above.
        let module = unsafe { Module::deserialize(&self.engine, &aot.cwasm_bytes) }
            .map_err(|e| SandboxError::InstantiateFailed(e.to_string()))?;
        gate.check_module_imports(&module)?;
        self.instantiate_module(&module, limits, true)
    }

    /// Full Tier-S2 pipeline: unpack/verify `VRB2` -> capability/import gate -> AOT precompile
    /// -> no-JIT deserialize & instantiate with fuel + memory limits.
    pub fn instantiate_vrb2(
        &self,
        vrb2_bytes: &[u8],
        gate: &CapabilityGate,
        limits: SandboxLimits,
    ) -> Result<(AotVrb2Artifact, SandboxInstance), SandboxError> {
        let aot = self.precompile_vrb2(vrb2_bytes, gate)?;
        let inst = self.instantiate_aot(&aot, gate, limits)?;
        Ok((aot, inst))
    }

    /// Instantiate raw `\0asm` bytes directly (useful for adversarial raw-Wasm import/OOM tests).
    pub fn instantiate_raw_wasm(
        &self,
        wasm_bytes: &[u8],
        gate: &CapabilityGate,
        limits: SandboxLimits,
    ) -> Result<SandboxInstance, SandboxError> {
        let module = Module::new(&self.engine, wasm_bytes)
            .map_err(|e| SandboxError::CompileFailed(e.to_string()))?;
        gate.check_module_imports(&module)?;
        self.instantiate_module(&module, limits, false)
    }

    fn instantiate_module(
        &self,
        module: &Module,
        limits: SandboxLimits,
        aot_no_jit: bool,
    ) -> Result<SandboxInstance, SandboxError> {
        let mut store = Store::new(
            &self.engine,
            SandboxStoreState { limiter: SandboxResourceLimiter::new(limits) },
        );
        store.limiter(|s| &mut s.limiter);
        store
            .set_fuel(limits.fuel_budget)
            .map_err(|e| SandboxError::InstantiateFailed(e.to_string()))?;

        // Strictly empty Linker: 0 WASI, 0 filesystem, 0 network, 0 ambient host authority.
        let linker = Linker::<SandboxStoreState>::new(&self.engine);
        let instance = match linker.instantiate(&mut store, module) {
            Ok(inst) => inst,
            Err(err) => {
                let lim = &store.data().limiter;
                if lim.memory_limit_denied {
                    return Err(SandboxError::MemoryLimitExceeded {
                        limit_bytes: lim.max_memory_bytes,
                        attempted_bytes: lim.last_denied_bytes,
                        peak_bytes: lim.peak_memory_bytes,
                        fuel_consumed: 0,
                    });
                }
                return Err(SandboxError::InstantiateFailed(err.to_string()));
            }
        };

        let memory = instance.get_memory(&mut store, "memory");
        if let Some(mem) = memory {
            let sz = mem.data_size(&store);
            let lim = &mut store.data_mut().limiter;
            lim.peak_memory_bytes = lim.peak_memory_bytes.max(sz);
        }

        Ok(SandboxInstance { store, instance, memory, limits, aot_no_jit })
    }
}

pub struct SandboxInstance {
    store: Store<SandboxStoreState>,
    instance: Instance,
    memory: Option<Memory>,
    limits: SandboxLimits,
    aot_no_jit: bool,
}

impl SandboxInstance {
    pub fn memory_size_bytes(&self) -> usize {
        self.memory.map(|m| m.data_size(&self.store)).unwrap_or(0)
    }

    pub fn peak_memory_bytes(&self) -> usize {
        self.store.data().limiter.peak_memory_bytes.max(self.memory_size_bytes())
    }

    pub fn fuel_remaining(&self) -> u64 {
        self.store.get_fuel().unwrap_or(0)
    }

    pub fn fuel_consumed(&self) -> u64 {
        self.limits.fuel_budget.saturating_sub(self.fuel_remaining())
    }

    pub fn reset_heap_and_refuel(&mut self, fuel_budget: u64) -> Result<(), SandboxError> {
        self.limits.fuel_budget = fuel_budget;
        self.store
            .set_fuel(fuel_budget)
            .map_err(|e| SandboxError::InstantiateFailed(e.to_string()))?;
        self.store.data_mut().limiter.memory_limit_denied = false;
        if let Ok(reset_fn) = self.instance.get_typed_func::<(), ()>(&mut self.store, "vuro_reset") {
            reset_fn
                .call(&mut self.store, ())
                .map_err(|e| self.classify_call_error(e))?;
        }
        self.store
            .set_fuel(fuel_budget)
            .map_err(|e| SandboxError::InstantiateFailed(e.to_string()))?;
        Ok(())
    }

    pub fn call_f32(&mut self, fn_name: &str) -> Result<ExecReceipt<f32>, SandboxError> {
        let func = self
            .instance
            .get_typed_func::<(), f32>(&mut self.store, fn_name)
            .map_err(|_| SandboxError::MissingExport(fn_name.to_string()))?;
        let t0 = Instant::now();
        let val = func.call(&mut self.store, ()).map_err(|e| self.classify_call_error(e))?;
        Ok(self.make_receipt(val, t0))
    }

    pub fn call_i32_0(&mut self, fn_name: &str) -> Result<ExecReceipt<i32>, SandboxError> {
        let func = self
            .instance
            .get_typed_func::<(), i32>(&mut self.store, fn_name)
            .map_err(|_| SandboxError::MissingExport(fn_name.to_string()))?;
        let t0 = Instant::now();
        let val = func.call(&mut self.store, ()).map_err(|e| self.classify_call_error(e))?;
        Ok(self.make_receipt(val, t0))
    }

    pub fn call_i32_1(&mut self, fn_name: &str, a0: i32) -> Result<ExecReceipt<i32>, SandboxError> {
        let func = self
            .instance
            .get_typed_func::<i32, i32>(&mut self.store, fn_name)
            .map_err(|_| SandboxError::MissingExport(fn_name.to_string()))?;
        let t0 = Instant::now();
        let val = func.call(&mut self.store, a0).map_err(|e| self.classify_call_error(e))?;
        Ok(self.make_receipt(val, t0))
    }

    pub fn call_i32_2(&mut self, fn_name: &str, a0: i32, a1: i32) -> Result<ExecReceipt<i32>, SandboxError> {
        let func = self
            .instance
            .get_typed_func::<(i32, i32), i32>(&mut self.store, fn_name)
            .map_err(|_| SandboxError::MissingExport(fn_name.to_string()))?;
        let t0 = Instant::now();
        let val = func
            .call(&mut self.store, (a0, a1))
            .map_err(|e| self.classify_call_error(e))?;
        Ok(self.make_receipt(val, t0))
    }

    pub fn call_i64_0(&mut self, fn_name: &str) -> Result<ExecReceipt<i64>, SandboxError> {
        let func = self
            .instance
            .get_typed_func::<(), i64>(&mut self.store, fn_name)
            .map_err(|_| SandboxError::MissingExport(fn_name.to_string()))?;
        let t0 = Instant::now();
        let val = func.call(&mut self.store, ()).map_err(|e| self.classify_call_error(e))?;
        Ok(self.make_receipt(val, t0))
    }

    /// Allocate a guest `Buffer<u8>` via `vuro_alloc` + `vuro_buf_wrap`, write `input`, and call `fn(Buffer<u8>) -> u32`.
    pub fn call_u32_with_buffer(&mut self, fn_name: &str, input: &[u8]) -> Result<ExecReceipt<u32>, SandboxError> {
        let t0 = Instant::now();
        let bhdr = self.marshal_buffer_u8(input)?;
        let func = self
            .instance
            .get_typed_func::<i32, i32>(&mut self.store, fn_name)
            .map_err(|_| SandboxError::MissingExport(fn_name.to_string()))?;
        let raw = func.call(&mut self.store, bhdr).map_err(|e| self.classify_call_error(e))?;
        Ok(self.make_receipt(raw as u32, t0))
    }

    /// Call an RFC 5322 scanner returning a 2-field `(u32, u32)` struct pointer (`header_count`, `body_offset`).
    pub fn call_u32_pair_with_buffer(
        &mut self,
        fn_name: &str,
        input: &[u8],
    ) -> Result<ExecReceipt<(u32, u32)>, SandboxError> {
        let t0 = Instant::now();
        let bhdr = self.marshal_buffer_u8(input)?;
        let func = self
            .instance
            .get_typed_func::<i32, i32>(&mut self.store, fn_name)
            .map_err(|_| SandboxError::MissingExport(fn_name.to_string()))?;
        let sptr = func.call(&mut self.store, bhdr).map_err(|e| self.classify_call_error(e))? as usize;
        let bytes = self.read_guest_bytes(sptr, 8)?;
        let a = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let b = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        Ok(self.make_receipt((a, b), t0))
    }

    /// Invoke guest `vuro_alloc(size)` directly (e.g., to test hard linear-memory ceiling enforcement).
    pub fn call_vuro_alloc(&mut self, size: i32) -> Result<ExecReceipt<i32>, SandboxError> {
        self.call_i32_1("vuro_alloc", size)
    }

    fn marshal_buffer_u8(&mut self, input: &[u8]) -> Result<i32, SandboxError> {
        let alloc = self
            .instance
            .get_typed_func::<i32, i32>(&mut self.store, "vuro_alloc")
            .map_err(|_| SandboxError::MissingExport("vuro_alloc".into()))?;
        let wrap = self
            .instance
            .get_typed_func::<(i32, i32), i32>(&mut self.store, "vuro_buf_wrap")
            .map_err(|_| SandboxError::MissingExport("vuro_buf_wrap".into()))?;

        let len_i32 = i32::try_from(input.len())
            .map_err(|_| SandboxError::GuestMemoryOutOfBounds { ptr: 0, len: input.len(), mem_len: self.memory_size_bytes() })?;
        let ptr = alloc
            .call(&mut self.store, len_i32.max(1))
            .map_err(|e| self.classify_call_error(e))?;
        let mem = self
            .memory
            .ok_or_else(|| SandboxError::MissingExport("memory".into()))?;
        let ptr_u = ptr as usize;
        let data = mem.data_mut(&mut self.store);
        if ptr_u.checked_add(input.len()).map_or(true, |end| end > data.len()) {
            return Err(SandboxError::GuestMemoryOutOfBounds {
                ptr: ptr_u,
                len: input.len(),
                mem_len: data.len(),
            });
        }
        data[ptr_u..ptr_u + input.len()].copy_from_slice(input);
        wrap.call(&mut self.store, (ptr, len_i32))
            .map_err(|e| self.classify_call_error(e))
    }

    fn read_guest_bytes(&self, ptr: usize, len: usize) -> Result<Vec<u8>, SandboxError> {
        let mem = self
            .memory
            .ok_or_else(|| SandboxError::MissingExport("memory".into()))?;
        let data = mem.data(&self.store);
        if ptr.checked_add(len).map_or(true, |end| end > data.len()) {
            return Err(SandboxError::GuestMemoryOutOfBounds { ptr, len, mem_len: data.len() });
        }
        Ok(data[ptr..ptr + len].to_vec())
    }

    fn classify_call_error(&self, err: wasmtime::Error) -> SandboxError {
        let fuel_consumed = self.fuel_consumed();
        let lim = &self.store.data().limiter;
        if let Some(trap) = err.downcast_ref::<Trap>() {
            match trap {
                Trap::OutOfFuel => {
                    return SandboxError::OutOfFuel {
                        fuel_budget: self.limits.fuel_budget,
                        fuel_consumed,
                    };
                }
                Trap::UnreachableCodeReached if lim.memory_limit_denied => {
                    return SandboxError::MemoryLimitExceeded {
                        limit_bytes: lim.max_memory_bytes,
                        attempted_bytes: lim.last_denied_bytes,
                        peak_bytes: lim.peak_memory_bytes,
                        fuel_consumed,
                    };
                }
                other => {
                    return SandboxError::RuntimeTrap {
                        kind: format!("{:?}", other),
                        fuel_consumed,
                    };
                }
            }
        }
        if lim.memory_limit_denied {
            return SandboxError::MemoryLimitExceeded {
                limit_bytes: lim.max_memory_bytes,
                attempted_bytes: lim.last_denied_bytes,
                peak_bytes: lim.peak_memory_bytes,
                fuel_consumed,
            };
        }
        SandboxError::RuntimeTrap { kind: err.to_string(), fuel_consumed }
    }

    fn make_receipt<T>(&self, value: T, t0: Instant) -> ExecReceipt<T> {
        let fuel_remaining = self.fuel_remaining();
        ExecReceipt {
            value,
            fuel_budget: self.limits.fuel_budget,
            fuel_consumed: self.limits.fuel_budget.saturating_sub(fuel_remaining),
            fuel_remaining,
            peak_memory_bytes: self.peak_memory_bytes(),
            exec_us: t0.elapsed().as_micros() as u64,
            aot_no_jit: self.aot_no_jit,
        }
    }
}

fn ct_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}
