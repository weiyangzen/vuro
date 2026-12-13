// SPDX-License-Identifier: Apache-2.0
// Idiomatic CUDA C++ (-O3 -arch=sm_86) peer kernels for fair ABBA/BAAB
// RTX 3090 Roofline comparison against Vuro Ring-0 dynamically emitted PTX.

#include <cuda_runtime.h>

extern "C" __global__ __launch_bounds__(256)
void step_particles(
    float* __restrict__ pos_x,
    float* __restrict__ pos_y,
    float* __restrict__ pos_z,
    float* __restrict__ vel_x,
    float* __restrict__ vel_y,
    float* __restrict__ vel_z,
    const float* __restrict__ mass,
    unsigned int len,
    float dt,
    float damping
) {
    unsigned int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= len) return;
    float inv_m = 1.0f / mass[i];
    float vx = vel_x[i] * damping;
    float vy = (vel_y[i] - 9.81f * inv_m * dt) * damping;
    float vz = vel_z[i] * damping;
    vel_x[i] = vx;
    vel_y[i] = vy;
    vel_z[i] = vz;
    pos_x[i] = pos_x[i] + vx * dt;
    pos_y[i] = pos_y[i] + vy * dt;
    pos_z[i] = pos_z[i] + vz * dt;
}

extern "C" __global__ __launch_bounds__(256)
void axpy_clamp(
    const float* __restrict__ x,
    float* __restrict__ y,
    unsigned int len,
    float a,
    float b,
    float lo,
    float hi
) {
    unsigned int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= len) return;
    float v = fmaf(a, x[i], y[i]) + b;
    v = fminf(fmaxf(v, lo), hi);
    y[i] = v;
}

extern "C" __global__ __launch_bounds__(256)
void sum_all(
    const float* __restrict__ xs,
    unsigned int len,
    float* __restrict__ out_partials
) {
    unsigned int tid = threadIdx.x;
    unsigned int gid = blockIdx.x * blockDim.x + tid;
    unsigned int stride = gridDim.x * blockDim.x;
    float acc = 0.0f;
    for (unsigned int i = gid; i < len; i += stride) {
        acc += xs[i];
    }
    for (int offset = 16; offset > 0; offset >>= 1) {
        acc += __shfl_xor_sync(0xffffffffu, acc, offset);
    }
    __shared__ float smem[32];
    unsigned int lane = tid & 31u;
    unsigned int warp = tid >> 5;
    if (lane == 0u) {
        smem[warp] = acc;
    }
    __syncthreads();
    if (warp == 0u) {
        acc = (lane < (blockDim.x >> 5)) ? smem[lane] : 0.0f;
        for (int offset = 16; offset > 0; offset >>= 1) {
            acc += __shfl_xor_sync(0xffffffffu, acc, offset);
        }
        if (tid == 0u) {
            out_partials[blockIdx.x] = acc;
        }
    }
}
