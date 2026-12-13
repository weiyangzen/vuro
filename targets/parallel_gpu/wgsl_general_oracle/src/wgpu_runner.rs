// SPDX-License-Identifier: Apache-2.0
//! Headless WebGPU (`wgpu` / Apple Metal) Compute Executor for General `VuroHIR -> WGSL` Shaders.
//! Compiles real WGSL emitted by `wgsl_backend` into live `wgpu::ShaderModule` + `ComputePipeline`
//! objects with explicit `BindGroupLayout`s, dispatches compute workgroups on hardware GPU,
//! collects 1-ns hardware timestamps when supported, and reads back storage buffers via staging.

use std::collections::BTreeMap;
use std::sync::mpsc;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use wgsl_backend::{WgslAccess, WgslArtifact, WgslBindingDesc, WgslBufferData, WgslScalarTy};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpuAdapterInfo {
    pub name: String,
    pub backend: String,
    pub device_type: String,
    pub vendor: u32,
    pub device_id: u32,
    pub driver: String,
    pub driver_info: String,
    pub supports_timestamp_query: bool,
    pub timestamp_period_ns: f32,
    pub max_storage_buffer_binding_size: u32,
    pub max_compute_workgroup_size_x: u32,
    pub max_compute_workgroups_per_dimension: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum GpuBufferPayload {
    F32(Vec<f32>),
    I32(Vec<i32>),
    U32(Vec<u32>),
    UniformBytes(Vec<u8>),
}

impl GpuBufferPayload {
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Self::F32(v) => bytemuck::cast_slice(v),
            Self::I32(v) => bytemuck::cast_slice(v),
            Self::U32(v) => bytemuck::cast_slice(v),
            Self::UniformBytes(v) => v.as_slice(),
        }
    }

    pub fn decode_like(&self, raw: &[u8]) -> Self {
        match self {
            Self::F32(v) => Self::F32(bytemuck::cast_slice::<u8, f32>(&raw[..v.len() * 4]).to_vec()),
            Self::I32(v) => Self::I32(bytemuck::cast_slice::<u8, i32>(&raw[..v.len() * 4]).to_vec()),
            Self::U32(v) => Self::U32(bytemuck::cast_slice::<u8, u32>(&raw[..v.len() * 4]).to_vec()),
            Self::UniformBytes(v) => Self::UniformBytes(raw[..v.len()].to_vec()),
        }
    }

    pub fn to_wgsl_buffer_data(&self) -> WgslBufferData {
        match self {
            Self::F32(v) => WgslBufferData::F32(v.clone()),
            Self::I32(v) => WgslBufferData::I32(v.clone()),
            Self::U32(v) => WgslBufferData::U32(v.clone()),
            Self::UniformBytes(v) => WgslBufferData::UniformBytes(v.clone()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct GpuDispatchResult {
    pub outputs: BTreeMap<u32, GpuBufferPayload>,
    pub compile_ms: f64,
    pub dispatch_ms: f64,
    pub e2e_ms: f64,
    pub gpu_timestamp_ms: Option<f64>,
    pub num_workgroups: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct RawBindingSpec {
    pub binding: u32,
    pub access: WgslAccess,
}

pub struct CompiledComputeKernel {
    pub label: String,
    pub entry_point: String,
    pub bind_group_layout: wgpu::BindGroupLayout,
    pub pipeline: wgpu::ComputePipeline,
    pub bindings: Vec<RawBindingSpec>,
}

struct TimestampHarness {
    query_set: wgpu::QuerySet,
    resolve_buf: wgpu::Buffer,
    read_buf: wgpu::Buffer,
}

impl TimestampHarness {
    fn new(device: &wgpu::Device) -> Self {
        let query_set = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("vuro_ts_queries"),
            ty: wgpu::QueryType::Timestamp,
            count: 2,
        });
        let resolve_buf = mk_buf(
            device,
            "vuro_ts_resolve",
            16,
            wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
        );
        let read_buf = mk_buf(
            device,
            "vuro_ts_read",
            16,
            wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        );
        Self { query_set, resolve_buf, read_buf }
    }

    fn pass_writes(&self) -> wgpu::ComputePassTimestampWrites<'_> {
        wgpu::ComputePassTimestampWrites {
            query_set: &self.query_set,
            beginning_of_pass_write_index: Some(0),
            end_of_pass_write_index: Some(1),
        }
    }

    fn resolve_into(&self, encoder: &mut wgpu::CommandEncoder) {
        encoder.resolve_query_set(&self.query_set, 0..2, &self.resolve_buf, 0);
        encoder.copy_buffer_to_buffer(&self.resolve_buf, 0, &self.read_buf, 0, 16);
    }

    fn read_ms(&self, ctx: &GpuContext) -> Result<f64, String> {
        let bytes = ctx.read_mapped_buffer(&self.read_buf)?;
        let ticks: &[u64] = bytemuck::cast_slice(&bytes[..16]);
        Ok((ticks[1].saturating_sub(ticks[0]) as f64) * (ctx.info.timestamp_period_ns as f64) / 1e6)
    }
}

pub struct GpuContext {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub info: GpuAdapterInfo,
}

impl GpuContext {
    pub fn new_headless() -> Result<Self, String> {
        pollster::block_on(Self::new_headless_async())
    }

    async fn new_headless_async() -> Result<Self, String> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL | wgpu::Backends::VULKAN,
            ..Default::default()
        });
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: None,
            })
            .await
            .map_err(|e| format!("failed to acquire hardware WebGPU adapter: {e:?}"))?;

        let raw = adapter.get_info();
        let supports_ts = adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
        let required_features = if supports_ts { wgpu::Features::TIMESTAMP_QUERY } else { wgpu::Features::empty() };
        let limits = adapter.limits();
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("vuro_wgsl_general_oracle_device"),
                required_features,
                required_limits: limits.clone(),
                ..Default::default()
            })
            .await
            .map_err(|e| format!("failed to open WebGPU device: {e:?}"))?;

        let info = GpuAdapterInfo {
            name: raw.name,
            backend: format!("{:?}", raw.backend),
            device_type: format!("{:?}", raw.device_type),
            vendor: raw.vendor,
            device_id: raw.device,
            driver: raw.driver,
            driver_info: raw.driver_info,
            supports_timestamp_query: supports_ts,
            timestamp_period_ns: queue.get_timestamp_period(),
            max_storage_buffer_binding_size: limits.max_storage_buffer_binding_size,
            max_compute_workgroup_size_x: limits.max_compute_workgroup_size_x,
            max_compute_workgroups_per_dimension: limits.max_compute_workgroups_per_dimension,
        };
        Ok(Self { device, queue, info })
    }

    pub fn compile_artifact(&self, artifact: &WgslArtifact, entry_point: &str) -> Result<CompiledComputeKernel, String> {
        let bds = artifact.bindings_for_entry(entry_point);
        if bds.is_empty() {
            return Err(format!("artifact `{}` has no bindings for `{entry_point}`", artifact.module_name));
        }
        let specs: Vec<RawBindingSpec> = bds.iter().map(|b| RawBindingSpec { binding: b.binding, access: b.access }).collect();
        self.compile_raw_wgsl(&artifact.module_name, &artifact.wgsl_source, entry_point, &specs)
    }

    pub fn compile_raw_wgsl(
        &self,
        label: &str,
        wgsl_src: &str,
        entry_point: &str,
        specs: &[RawBindingSpec],
    ) -> Result<CompiledComputeKernel, String> {
        self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = self.device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(wgsl_src.into()),
        });
        let entries: Vec<wgpu::BindGroupLayoutEntry> = specs
            .iter()
            .map(|s| wgpu::BindGroupLayoutEntry {
                binding: s.binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: match s.access {
                        WgslAccess::Read => wgpu::BufferBindingType::Storage { read_only: true },
                        WgslAccess::ReadWrite => wgpu::BufferBindingType::Storage { read_only: false },
                        WgslAccess::Uniform => wgpu::BufferBindingType::Uniform,
                    },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            })
            .collect();
        let bind_group_layout = self.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(label),
            entries: &entries,
        });
        let pipeline_layout = self.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(label),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });
        let pipeline = self.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(label),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some(entry_point),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        if let Some(err) = pollster::block_on(self.device.pop_error_scope()) {
            return Err(format!("wgpu validation failed for `{label}::{entry_point}`: {err}"));
        }
        Ok(CompiledComputeKernel {
            label: label.to_string(),
            entry_point: entry_point.to_string(),
            bind_group_layout,
            pipeline,
            bindings: specs.to_vec(),
        })
    }

    pub fn verify_wgsl_rejected(&self, bad_wgsl: &str, entry_point: &str) -> Result<String, String> {
        let specs = [RawBindingSpec { binding: 0, access: WgslAccess::ReadWrite }];
        match self.compile_raw_wgsl("negative_probe", bad_wgsl, entry_point, &specs) {
            Ok(_) => Err("expected wgpu validation error, but malformed WGSL compiled".into()),
            Err(msg) => Ok(msg),
        }
    }

    pub fn run_artifact(
        &self,
        artifact: &WgslArtifact,
        entry_point: &str,
        num_workgroups: u32,
        inputs: &BTreeMap<u32, GpuBufferPayload>,
    ) -> Result<GpuDispatchResult, String> {
        let t_compile = Instant::now();
        let kernel = self.compile_artifact(artifact, entry_point)?;
        let compile_ms = t_compile.elapsed().as_secs_f64() * 1e3;

        let t_e2e = Instant::now();
        let ep_bindings: Vec<&WgslBindingDesc> = artifact.bindings_for_entry(entry_point);
        let mut buffers = Vec::with_capacity(ep_bindings.len());
        let mut readbacks: Vec<(usize, u32, u64, &GpuBufferPayload)> = Vec::new();
        for (slot, bdesc) in ep_bindings.iter().enumerate() {
            let payload = inputs.get(&bdesc.binding).ok_or_else(|| format!("missing binding {} (`{}`)", bdesc.binding, bdesc.wgsl_var))?;
            let raw = payload.as_bytes();
            let sz = aligned_gpu_size(raw.len(), bdesc.access == WgslAccess::Uniform);
            let buf = mk_buf(&self.device, &bdesc.wgsl_var, sz, usage_for(bdesc.access));
            if !raw.is_empty() {
                self.queue.write_buffer(&buf, 0, raw);
            }
            if bdesc.access == WgslAccess::ReadWrite {
                readbacks.push((slot, bdesc.binding, sz, payload));
            }
            buffers.push((bdesc.binding, buf));
        }

        let bg_entries: Vec<wgpu::BindGroupEntry<'_>> = buffers
            .iter()
            .map(|(binding, buf)| wgpu::BindGroupEntry { binding: *binding, resource: buf.as_entire_binding() })
            .collect();
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vuro_oracle_bg"),
            layout: &kernel.bind_group_layout,
            entries: &bg_entries,
        });
        let ts = self.info.supports_timestamp_query.then(|| TimestampHarness::new(&self.device));
        let staging: Vec<(u32, u64, &GpuBufferPayload, wgpu::Buffer)> = readbacks
            .iter()
            .map(|(_, b, sz, p)| (*b, *sz, *p, mk_buf(&self.device, "vuro_stg", *sz, wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ)))
            .collect();

        let t_disp = Instant::now();
        let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("vuro_enc") });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("vuro_pass"),
                timestamp_writes: ts.as_ref().map(TimestampHarness::pass_writes),
            });
            pass.set_pipeline(&kernel.pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(num_workgroups.max(1), 1, 1);
        }
        if let Some(t) = &ts {
            t.resolve_into(&mut enc);
        }
        for ((slot, _, _, _), (_, sz, _, stg)) in readbacks.iter().zip(staging.iter()) {
            enc.copy_buffer_to_buffer(&buffers[*slot].1, 0, stg, 0, *sz);
        }
        self.queue.submit(Some(enc.finish()));
        self.poll_wait()?;
        let dispatch_ms = t_disp.elapsed().as_secs_f64() * 1e3;
        let gpu_timestamp_ms = ts.as_ref().map(|t| t.read_ms(self)).transpose()?;

        let mut outputs = BTreeMap::new();
        for (binding, _, tmpl, stg) in &staging {
            outputs.insert(*binding, tmpl.decode_like(&self.read_mapped_buffer(stg)?));
        }
        Ok(GpuDispatchResult {
            outputs,
            compile_ms,
            dispatch_ms,
            e2e_ms: t_e2e.elapsed().as_secs_f64() * 1e3,
            gpu_timestamp_ms,
            num_workgroups: num_workgroups.max(1),
        })
    }

    pub fn poll_wait(&self) -> Result<(), String> {
        self.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| format!("wgpu poll error: {e:?}"))?;
        Ok(())
    }

    pub fn read_mapped_buffer(&self, staging: &wgpu::Buffer) -> Result<Vec<u8>, String> {
        let slice = staging.slice(..);
        let (tx, rx) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        self.poll_wait()?;
        rx.recv()
            .map_err(|e| format!("map_async channel dropped: {e}"))?
            .map_err(|e| format!("map_async failed: {e:?}"))?;
        let data = slice.get_mapped_range().to_vec();
        staging.unmap();
        Ok(data)
    }
}

pub struct PreparedGpuJob {
    pub kernel: CompiledComputeKernel,
    pub num_workgroups: u32,
    pub buffers: Vec<wgpu::Buffer>,
    pub staging: BTreeMap<usize, (u64, wgpu::Buffer)>,
    pub bind_group: wgpu::BindGroup,
    ts: Option<TimestampHarness>,
}

impl PreparedGpuJob {
    pub fn new(
        ctx: &GpuContext,
        kernel: CompiledComputeKernel,
        num_workgroups: u32,
        initial_bytes: &[&[u8]],
        readback_slots: &[usize],
    ) -> Result<Self, String> {
        if initial_bytes.len() != kernel.bindings.len() {
            return Err(format!("binding count mismatch for `{}`", kernel.label));
        }
        let mut buffers = Vec::with_capacity(kernel.bindings.len());
        let mut sizes = Vec::with_capacity(kernel.bindings.len());
        for (spec, raw) in kernel.bindings.iter().zip(initial_bytes.iter()) {
            let sz = aligned_gpu_size(raw.len(), spec.access == WgslAccess::Uniform);
            let buf = mk_buf(&ctx.device, &kernel.label, sz, usage_for(spec.access));
            if !raw.is_empty() {
                ctx.queue.write_buffer(&buf, 0, raw);
            }
            buffers.push(buf);
            sizes.push(sz);
        }
        ctx.poll_wait()?;
        let entries: Vec<wgpu::BindGroupEntry<'_>> = kernel
            .bindings
            .iter()
            .zip(buffers.iter())
            .map(|(s, b)| wgpu::BindGroupEntry { binding: s.binding, resource: b.as_entire_binding() })
            .collect();
        let bind_group = ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(&kernel.label),
            layout: &kernel.bind_group_layout,
            entries: &entries,
        });
        let staging = readback_slots
            .iter()
            .map(|&slot| {
                let sz = sizes[slot];
                (slot, (sz, mk_buf(&ctx.device, "vuro_bench_stg", sz, wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ)))
            })
            .collect();
        let ts = ctx.info.supports_timestamp_query.then(|| TimestampHarness::new(&ctx.device));
        Ok(Self { kernel, num_workgroups: num_workgroups.max(1), buffers, staging, bind_group, ts })
    }

    pub fn run_dispatch_only(&self, ctx: &GpuContext) -> Result<(f64, Option<f64>), String> {
        let t0 = Instant::now();
        let mut enc = ctx.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("bench_disp") });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("bench_pass"),
                timestamp_writes: self.ts.as_ref().map(TimestampHarness::pass_writes),
            });
            pass.set_pipeline(&self.kernel.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.dispatch_workgroups(self.num_workgroups, 1, 1);
        }
        if let Some(t) = &self.ts {
            t.resolve_into(&mut enc);
        }
        ctx.queue.submit(Some(enc.finish()));
        ctx.poll_wait()?;
        let wall_ms = t0.elapsed().as_secs_f64() * 1e3;
        let ts_ms = self.ts.as_ref().map(|t| t.read_ms(ctx)).transpose()?;
        Ok((wall_ms, ts_ms))
    }

    pub fn run_e2e(&self, ctx: &GpuContext, uploads: &[(usize, &[u8])], read_slots: &[usize]) -> Result<(f64, Vec<Vec<u8>>), String> {
        let t0 = Instant::now();
        for &(slot, raw) in uploads {
            if !raw.is_empty() {
                ctx.queue.write_buffer(&self.buffers[slot], 0, raw);
            }
        }
        let mut enc = ctx.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("bench_e2e") });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("e2e_pass"), timestamp_writes: None });
            pass.set_pipeline(&self.kernel.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.dispatch_workgroups(self.num_workgroups, 1, 1);
        }
        for &slot in read_slots {
            let (sz, stg) = self.staging.get(&slot).ok_or_else(|| format!("slot {slot} has no staging buffer"))?;
            enc.copy_buffer_to_buffer(&self.buffers[slot], 0, stg, 0, *sz);
        }
        ctx.queue.submit(Some(enc.finish()));
        ctx.poll_wait()?;
        let mut out = Vec::with_capacity(read_slots.len());
        for &slot in read_slots {
            out.push(ctx.read_mapped_buffer(&self.staging[&slot].1)?);
        }
        Ok((t0.elapsed().as_secs_f64() * 1e3, out))
    }

    pub fn readback_slot(&self, ctx: &GpuContext, slot: usize) -> Result<Vec<u8>, String> {
        let (sz, stg) = self.staging.get(&slot).ok_or_else(|| format!("slot {slot} has no staging buffer"))?;
        let mut enc = ctx.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("bench_verify") });
        enc.copy_buffer_to_buffer(&self.buffers[slot], 0, stg, 0, *sz);
        ctx.queue.submit(Some(enc.finish()));
        ctx.read_mapped_buffer(stg)
    }
}

fn mk_buf(device: &wgpu::Device, label: &str, size: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage, mapped_at_creation: false })
}

fn usage_for(access: WgslAccess) -> wgpu::BufferUsages {
    match access {
        WgslAccess::Uniform => wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        WgslAccess::Read => wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        WgslAccess::ReadWrite => wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
    }
}

pub fn aligned_gpu_size(raw_bytes: usize, is_uniform: bool) -> u64 {
    let align = if is_uniform { 16 } else { 4 };
    let n = raw_bytes.max(align);
    ((n + align - 1) / align * align) as u64
}

pub fn zero_payload_for_scalar(ty: WgslScalarTy, count: usize) -> GpuBufferPayload {
    let n = count.max(1);
    match ty {
        WgslScalarTy::F32 => GpuBufferPayload::F32(vec![0.0; n]),
        WgslScalarTy::I32 => GpuBufferPayload::I32(vec![0; n]),
        WgslScalarTy::U32 | WgslScalarTy::Bool => GpuBufferPayload::U32(vec![0; n]),
    }
}
