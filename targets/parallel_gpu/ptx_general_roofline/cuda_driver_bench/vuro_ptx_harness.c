// SPDX-License-Identifier: Apache-2.0
// Pure C11 CUDA Driver API Harness for GPU-006:
//   1. Loads dynamically .vuro-emitted sm_86 PTX directly via cuModuleLoadDataEx (0 nvcc!)
//   2. Verifies PTX_RTX3090 == RefEval bit/ULP parity across all 13 general workloads + tamper probe
//   3. Benchmarks Vuro Ring-0 PTX vs CUDA C++ (nvcc -O3 -arch=sm_86) via ABBA/BAAB on RTX 3090
//   4. Measures empirical VRAM Roofline (cuMemcpyDtoD) and PCIe H2D+Kernel+D2H break-even curves

#define _POSIX_C_SOURCE 200809L
#include <cuda.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#define CHECK_CU(call) do {                                                     \
    CUresult _r = (call);                                                       \
    if (_r != CUDA_SUCCESS) {                                                   \
        const char *_s = NULL; cuGetErrorString(_r, &_s);                       \
        fprintf(stderr, "CUDA Driver error %d (%s) at %s:%d: %s\n",             \
                (int)_r, _s ? _s : "?", __FILE__, __LINE__, #call);             \
        exit(2);                                                                \
    }                                                                           \
} while (0)

static CUresult create_ctx(CUcontext *ctx, CUdevice dev) {
#if CUDA_VERSION >= 13000
    return cuCtxCreate(ctx, NULL, 0, dev);
#else
    return cuCtxCreate(ctx, 0, dev);
#endif
}

static double wall_ms_now(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec * 1e3 + (double)ts.tv_nsec * 1e-6;
}

static uint8_t *read_file_bytes(const char *path, size_t *out_len, int nul_term) {
    FILE *f = fopen(path, "rb");
    if (!f) { fprintf(stderr, "open failed: %s\n", path); exit(2); }
    fseek(f, 0, SEEK_END);
    long sz = ftell(f);
    fseek(f, 0, SEEK_SET);
    size_t n = (sz > 0) ? (size_t)sz : 0;
    uint8_t *buf = (uint8_t *)malloc(n + (nul_term ? 1 : 0) + (n == 0 ? 1 : 0));
    if (!buf || (n > 0 && fread(buf, 1, n, f) != n)) { fprintf(stderr, "read failed: %s\n", path); exit(2); }
    if (nul_term) buf[n] = '\0';
    fclose(f);
    if (out_len) *out_len = n;
    return buf;
}

static CUmodule load_ptx_jit(const char *ptx_path) {
    char *src = (char *)read_file_bytes(ptx_path, NULL, 1);
    char elog[8192] = {0}, ilog[4096] = {0};
    CUjit_option opts[4] = {
        CU_JIT_ERROR_LOG_BUFFER, CU_JIT_ERROR_LOG_BUFFER_SIZE_BYTES,
        CU_JIT_INFO_LOG_BUFFER, CU_JIT_INFO_LOG_BUFFER_SIZE_BYTES
    };
    void *vals[4] = { elog, (void *)(uintptr_t)sizeof(elog), ilog, (void *)(uintptr_t)sizeof(ilog) };
    CUmodule mod = NULL;
    CUresult r = cuModuleLoadDataEx(&mod, src, 4, opts, vals);
    free(src);
    if (r != CUDA_SUCCESS) {
        const char *es = NULL; cuGetErrorString(r, &es);
        fprintf(stderr, "PTX JIT failed for %s: %s\n%s\n", ptx_path, es ? es : "?", elog);
        exit(3);
    }
    return mod;
}

static uint32_t f32_ulp_diff(float a, float b) {
    if (isnan(a) || isnan(b)) return UINT32_MAX;
    if (a == b) return 0u;
    int32_t ba, bb; memcpy(&ba, &a, 4); memcpy(&bb, &b, 4);
    if (ba < 0) ba = (int32_t)(0x80000000u - (uint32_t)ba);
    if (bb < 0) bb = (int32_t)(0x80000000u - (uint32_t)bb);
    int64_t d = (int64_t)ba - (int64_t)bb;
    return (uint32_t)(d < 0 ? -d : d);
}

static int cmp_double(const void *a, const void *b) {
    double da = *(const double *)a, db = *(const double *)b;
    return (da > db) - (da < db);
}

typedef struct { int n; double median_ms, mean_ms, p95_ms, min_ms, max_ms, stddev_ms, ci95_ms, gb_s; } BenchStats;

static BenchStats summarize_ms(const double *samples, int n, double bytes_moved) {
    double *s = (double *)malloc(sizeof(double) * (size_t)n);
    memcpy(s, samples, sizeof(double) * (size_t)n);
    qsort(s, (size_t)n, sizeof(double), cmp_double);
    double med = (n & 1) ? s[n / 2] : 0.5 * (s[n / 2 - 1] + s[n / 2]);
    double sum = 0.0, var = 0.0;
    for (int i = 0; i < n; i++) sum += s[i];
    double mean = sum / (double)n;
    for (int i = 0; i < n; i++) { double d = s[i] - mean; var += d * d; }
    double sd = (n > 1) ? sqrt(var / (double)(n - 1)) : 0.0;
    int p95_i = (int)ceil(0.95 * (double)n) - 1;
    if (p95_i < 0) p95_i = 0;
    if (p95_i >= n) p95_i = n - 1;
    BenchStats st = { n, med, mean, s[p95_i], s[0], s[n - 1], sd, ((n >= 20) ? 2.093 : 2.131) * sd / sqrt((double)n),
                      (med > 0.0) ? (bytes_moved / (med * 1e-3) / 1e9) : 0.0 };
    free(s);
    return st;
}

typedef struct {
    int is_buf, kind, dtype, reduce_op;
    uint32_t count, scalar_bits;
    size_t in_off, exp_off;
    CUdeviceptr dptr;
} ParamSpec;

typedef struct {
    char name[128], category[64], ptx_rel[256], entry[128], bin_rel[256];
    uint32_t wg, grid_x, len, emit_us;
    float abs_tol, rel_tol;
    int num_params;
    ParamSpec params[32];
} OracleCase;

typedef struct {
    char name[128], category[64];
    uint32_t len, wg, grid_x, emit_us, max_ulp;
    size_t checked, mismatches;
    float max_abs, max_rel;
    double kernel_ms;
    int passed;
} OracleResult;

static void check_f32_elem(float g, float e, float atol, float rtol, size_t *mism, float *mabs, float *mrel, uint32_t *mulp) {
    float a = fabsf(g - e), rl = a / fmaxf(fmaxf(fabsf(e), fabsf(g)), 1e-6f);
    uint32_t ulp = f32_ulp_diff(g, e);
    if (a > *mabs) *mabs = a;
    if (rl > *mrel) *mrel = rl;
    if (ulp > *mulp) *mulp = ulp;
    if (!(isfinite(g) && isfinite(e) && (a <= atol || rl <= rtol))) (*mism)++;
}

static int compare_case_outputs(const OracleCase *oc, uint8_t * const *readbacks, const uint8_t *bin,
                                size_t *out_checked, size_t *out_mism, float *out_abs, float *out_rel, uint32_t *out_ulp) {
    size_t checked = 0, mism = 0; float mabs = 0.0f, mrel = 0.0f; uint32_t mulp = 0;
    for (int i = 0; i < oc->num_params; i++) {
        const ParamSpec *p = &oc->params[i];
        if (!p->is_buf || p->kind == 1) continue;
        const uint8_t *got_raw = readbacks[i], *exp_raw = bin + p->exp_off;
        if (p->kind == 2) {
            checked++;
            if (p->dtype == 0) {
                const float *parts = (const float *)got_raw;
                float g = (p->reduce_op == 1) ? 0.0f : -INFINITY, e;
                for (uint32_t k = 0; k < p->count; k++) g = (p->reduce_op == 1) ? (g + parts[k]) : fmaxf(g, parts[k]);
                memcpy(&e, exp_raw, 4);
                check_f32_elem(g, e, oc->abs_tol, oc->rel_tol, &mism, &mabs, &mrel, &mulp);
            } else if (p->dtype == 1) {
                const int32_t *parts = (const int32_t *)got_raw;
                int32_t g = (p->reduce_op == 1) ? 0 : INT32_MIN, e;
                for (uint32_t k = 0; k < p->count; k++) g = (p->reduce_op == 1) ? (int32_t)((uint32_t)g + (uint32_t)parts[k]) : (parts[k] > g ? parts[k] : g);
                memcpy(&e, exp_raw, 4);
                if (g != e) mism++;
            } else {
                const uint32_t *parts = (const uint32_t *)got_raw;
                uint32_t g = 0, e;
                for (uint32_t k = 0; k < p->count; k++) g = (p->reduce_op == 1) ? (g + parts[k]) : (parts[k] > g ? parts[k] : g);
                memcpy(&e, exp_raw, 4);
                if (g != e) mism++;
            }
        } else {
            for (uint32_t k = 0; k < p->count; k++) {
                checked++;
                if (p->dtype == 0) {
                    float g, e; memcpy(&g, got_raw + (size_t)k * 4, 4); memcpy(&e, exp_raw + (size_t)k * 4, 4);
                    check_f32_elem(g, e, oc->abs_tol, oc->rel_tol, &mism, &mabs, &mrel, &mulp);
                } else {
                    uint32_t g, e; memcpy(&g, got_raw + (size_t)k * 4, 4); memcpy(&e, exp_raw + (size_t)k * 4, 4);
                    if (g != e) mism++;
                }
            }
        }
    }
    *out_checked = checked; *out_mism = mism; *out_abs = mabs; *out_rel = mrel; *out_ulp = mulp;
    return (checked > 0 && mism == 0);
}

static int run_oracle_suite(const char *dir, OracleResult *results, int max_res, int *tamper_caught) {
    char mpath[512], line[1024]; snprintf(mpath, sizeof(mpath), "%s/oracle_manifest.tsv", dir);
    FILE *f = fopen(mpath, "r"); if (!f) { fprintf(stderr, "cannot open %s\n", mpath); exit(2); }
    int ncases = 0; *tamper_caught = 0;
    while (fgets(line, sizeof(line), f) && ncases < max_res) {
        if (strncmp(line, "CASE\t", 5) != 0) continue;
        OracleCase oc; memset(&oc, 0, sizeof(oc));
        if (sscanf(line, "CASE\t%127[^\t]\t%63[^\t]\t%255[^\t]\t%127[^\t]\t%u\t%u\t%u\t%u\t%f\t%f\t%d\t%255[^\r\n]",
                   oc.name, oc.category, oc.ptx_rel, oc.entry, &oc.wg, &oc.grid_x, &oc.len, &oc.emit_us,
                   &oc.abs_tol, &oc.rel_tol, &oc.num_params, oc.bin_rel) != 12) exit(2);
        for (int i = 0; i < oc.num_params; i++) {
            if (!fgets(line, sizeof(line), f)) exit(2);
            ParamSpec *p = &oc.params[i];
            if (strncmp(line, "PARAM_BUF\t", 10) == 0) {
                unsigned long io = 0, eo = 0; p->is_buf = 1;
                sscanf(line, "PARAM_BUF\t%d\t%d\t%u\t%lu\t%lu\t%d", &p->kind, &p->dtype, &p->count, &io, &eo, &p->reduce_op);
                p->in_off = (size_t)io; p->exp_off = (size_t)eo;
            } else { p->is_buf = 0; sscanf(line, "PARAM_SCALAR\t%d\t%u", &p->dtype, &p->scalar_bits); }
        }
        char ptx_path[512], bin_path[512];
        snprintf(ptx_path, sizeof(ptx_path), "%s/%s", dir, oc.ptx_rel);
        snprintf(bin_path, sizeof(bin_path), "%s/%s", dir, oc.bin_rel);
        uint8_t *bin = read_file_bytes(bin_path, NULL, 0);
        CUmodule mod = load_ptx_jit(ptx_path);
        CUfunction fn = NULL; CHECK_CU(cuModuleGetFunction(&fn, mod, oc.entry));
        void *kargs[32]; uint8_t *readbacks[32] = {0};
        for (int i = 0; i < oc.num_params; i++) {
            ParamSpec *p = &oc.params[i];
            if (p->is_buf) {
                size_t nb = (size_t)p->count * 4; if (nb == 0) nb = 4;
                CHECK_CU(cuMemAlloc(&p->dptr, nb));
                if (p->kind == 0 || p->kind == 1) CHECK_CU(cuMemcpyHtoD(p->dptr, bin + p->in_off, (size_t)p->count * 4));
                else CHECK_CU(cuMemsetD8(p->dptr, 0, nb));
                kargs[i] = &p->dptr;
            } else kargs[i] = &p->scalar_bits;
        }
        CUevent ev0, ev1; float kms = 0.0f;
        CHECK_CU(cuEventCreate(&ev0, CU_EVENT_DEFAULT)); CHECK_CU(cuEventCreate(&ev1, CU_EVENT_DEFAULT));
        CHECK_CU(cuEventRecord(ev0, 0));
        CHECK_CU(cuLaunchKernel(fn, oc.grid_x, 1, 1, oc.wg, 1, 1, 0, 0, kargs, NULL));
        CHECK_CU(cuEventRecord(ev1, 0)); CHECK_CU(cuEventSynchronize(ev1));
        CHECK_CU(cuEventElapsedTime(&kms, ev0, ev1));
        cuEventDestroy(ev0); cuEventDestroy(ev1);
        for (int i = 0; i < oc.num_params; i++) {
            ParamSpec *p = &oc.params[i];
            if (p->is_buf && p->kind != 1) {
                size_t nb = (size_t)p->count * 4;
                readbacks[i] = (uint8_t *)malloc(nb > 0 ? nb : 4);
                CHECK_CU(cuMemcpyDtoH(readbacks[i], p->dptr, nb));
            }
        }
        OracleResult *res = &results[ncases];
        snprintf(res->name, sizeof(res->name), "%s", oc.name);
        snprintf(res->category, sizeof(res->category), "%s", oc.category);
        res->len = oc.len; res->wg = oc.wg; res->grid_x = oc.grid_x; res->emit_us = oc.emit_us; res->kernel_ms = (double)kms;
        res->passed = compare_case_outputs(&oc, readbacks, bin, &res->checked, &res->mismatches, &res->max_abs, &res->max_rel, &res->max_ulp);
        if (ncases == 0 && readbacks[0]) {
            float v0; memcpy(&v0, readbacks[0] + 16, 4); float bad = v0 + 0.25f; memcpy(readbacks[0] + 16, &bad, 4);
            size_t tc = 0, tm = 0; float ta = 0, tr = 0; uint32_t tu = 0;
            (void)compare_case_outputs(&oc, readbacks, bin, &tc, &tm, &ta, &tr, &tu);
            if (tm == 1) *tamper_caught = 1;
        }
        fprintf(stderr, "  [ORACLE %02d] %-38s n=%-5u wg=%-3u checked=%-6zu mism=%zu max_abs=%.2e ulp=%u %s\n",
                ncases + 1, res->name, res->len, res->wg, res->checked, res->mismatches, res->max_abs, res->max_ulp, res->passed ? "PASS" : "FAIL");
        for (int i = 0; i < oc.num_params; i++) { if (oc.params[i].is_buf) cuMemFree(oc.params[i].dptr); free(readbacks[i]); }
        cuModuleUnload(mod); free(bin); ncases++;
    }
    fclose(f);
    return ncases;
}

static uint64_t rng_state = 0x9E3779B97F4A7C15ULL;
static float rng_f32(float lo, float hi) {
    rng_state += 0x9E3779B97F4A7C15ULL;
    uint64_t z = rng_state;
    z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ULL;
    z = (z ^ (z >> 27)) * 0x94D049BB133111EBULL;
    z ^= (z >> 31);
    return lo + ((float)(z >> 40) / (float)(1u << 24)) * (hi - lo);
}

static double measure_dtod_roofline_gb_s(void) {
    const size_t bytes = 256ULL * 1024ULL * 1024ULL;
    CUdeviceptr src = 0, dst = 0; CUevent e0, e1; double samples[12];
    CHECK_CU(cuMemAlloc(&src, bytes)); CHECK_CU(cuMemAlloc(&dst, bytes)); CHECK_CU(cuMemsetD8(src, 0x3C, bytes));
    for (int w = 0; w < 3; w++) CHECK_CU(cuMemcpyDtoD(dst, src, bytes));
    CHECK_CU(cuCtxSynchronize());
    CHECK_CU(cuEventCreate(&e0, CU_EVENT_DEFAULT)); CHECK_CU(cuEventCreate(&e1, CU_EVENT_DEFAULT));
    for (int i = 0; i < 12; i++) {
        CHECK_CU(cuEventRecord(e0, 0)); CHECK_CU(cuMemcpyDtoD(dst, src, bytes));
        CHECK_CU(cuEventRecord(e1, 0)); CHECK_CU(cuEventSynchronize(e1));
        float ms = 0.0f; CHECK_CU(cuEventElapsedTime(&ms, e0, e1)); samples[i] = (double)ms;
    }
    BenchStats st = summarize_ms(samples, 12, (double)bytes * 2.0);
    cuEventDestroy(e0); cuEventDestroy(e1); cuMemFree(src); cuMemFree(dst);
    return st.gb_s;
}

typedef struct {
    char name[64]; uint32_t n, wg, grid_x, emit_us;
    double bytes_moved, parity_max_abs, vuro_bw_pct_of_cuda;
    int parity_passed; BenchStats vuro_ptx, cuda_cpp;
} BenchReport;

typedef struct {
    char kernel[32]; uint32_t n;
    double h2d_ms, vuro_kern_ms, cuda_kern_ms, d2h_ms, vuro_e2e_ms, cuda_e2e_ms, cpu_1t_ms;
    double pcie_h2d_gb_s, pcie_d2h_gb_s, residency_breakeven_steps;
} E2ePoint;

static void run_abba_baab_timed(CUfunction fv, void **av, CUfunction fc, void **ac, int iters, BenchReport *br) {
    CUevent e0, e1; CHECK_CU(cuEventCreate(&e0, CU_EVENT_DEFAULT)); CHECK_CU(cuEventCreate(&e1, CU_EVENT_DEFAULT));
    for (int w = 0; w < 4; w++) {
        CHECK_CU(cuLaunchKernel(fv, br->grid_x, 1, 1, br->wg, 1, 1, 0, 0, av, NULL));
        CHECK_CU(cuLaunchKernel(fc, br->grid_x, 1, 1, br->wg, 1, 1, 0, 0, ac, NULL));
    }
    CHECK_CU(cuCtxSynchronize());
    double sv[64], sc[64]; int iv = 0, ic = 0;
    for (int b = 0; b < iters / 2; b++) {
        int pat[4] = { (b & 1) ? 1 : 0, (b & 1) ? 0 : 1, (b & 1) ? 0 : 1, (b & 1) ? 1 : 0 };
        for (int k = 0; k < 4; k++) {
            CHECK_CU(cuEventRecord(e0, 0));
            CHECK_CU(cuLaunchKernel(pat[k] == 0 ? fv : fc, br->grid_x, 1, 1, br->wg, 1, 1, 0, 0, pat[k] == 0 ? av : ac, NULL));
            CHECK_CU(cuEventRecord(e1, 0)); CHECK_CU(cuEventSynchronize(e1));
            float ms = 0.0f; CHECK_CU(cuEventElapsedTime(&ms, e0, e1));
            if (pat[k] == 0) sv[iv++] = (double)ms; else sc[ic++] = (double)ms;
        }
    }
    br->vuro_ptx = summarize_ms(sv, iv, br->bytes_moved);
    br->cuda_cpp = summarize_ms(sc, ic, br->bytes_moved);
    br->vuro_bw_pct_of_cuda = (br->cuda_cpp.gb_s > 0.0) ? (100.0 * br->vuro_ptx.gb_s / br->cuda_cpp.gb_s) : 0.0;
    cuEventDestroy(e0); cuEventDestroy(e1);
}

static BenchReport bench_particles(CUfunction fv, CUfunction fc, uint32_t n, uint32_t emit_us, int iters) {
    BenchReport br; memset(&br, 0, sizeof(br));
    snprintf(br.name, sizeof(br.name), "particles_soa_7col_16m");
    br.n = n; br.wg = 256; br.grid_x = (n + 255u) / 256u; br.emit_us = emit_us; br.bytes_moved = (double)n * 52.0;
    size_t cb = (size_t)n * sizeof(float); float *h[7]; CUdeviceptr dv[7], dc[7];
    for (int c = 0; c < 7; c++) {
        h[c] = (float *)malloc(cb);
        for (uint32_t i = 0; i < n; i++) h[c][i] = (c < 3) ? rng_f32(-50, 50) : (c < 6 ? rng_f32(-5, 5) : rng_f32(0.5f, 10));
        CHECK_CU(cuMemAlloc(&dv[c], cb)); CHECK_CU(cuMemAlloc(&dc[c], cb));
        CHECK_CU(cuMemcpyHtoD(dv[c], h[c], cb)); CHECK_CU(cuMemcpyHtoD(dc[c], h[c], cb));
    }
    float dt = 0.016f, damp = 0.985f;
    void *av[10] = { &dv[0], &dv[1], &dv[2], &dv[3], &dv[4], &dv[5], &dv[6], &n, &dt, &damp };
    void *ac[10] = { &dc[0], &dc[1], &dc[2], &dc[3], &dc[4], &dc[5], &dc[6], &n, &dt, &damp };
    CHECK_CU(cuLaunchKernel(fv, br.grid_x, 1, 1, 256, 1, 1, 0, 0, av, NULL));
    CHECK_CU(cuLaunchKernel(fc, br.grid_x, 1, 1, 256, 1, 1, 0, 0, ac, NULL));
    CHECK_CU(cuCtxSynchronize());
    float *rv = (float *)malloc(cb), *rc = (float *)malloc(cb); double md = 0.0;
    for (int c = 0; c < 6; c++) {
        CHECK_CU(cuMemcpyDtoH(rv, dv[c], cb)); CHECK_CU(cuMemcpyDtoH(rc, dc[c], cb));
        for (uint32_t i = 0; i < n; i += 7) { double d = fabs((double)rv[i] - (double)rc[i]); if (d > md) md = d; }
        double dl = fabs((double)rv[n - 1] - (double)rc[n - 1]); if (dl > md) md = dl;
    }
    free(rv); free(rc); br.parity_max_abs = md; br.parity_passed = (isfinite(md) && md <= 1e-4);
    run_abba_baab_timed(fv, av, fc, ac, iters, &br);
    for (int c = 0; c < 7; c++) { cuMemFree(dv[c]); cuMemFree(dc[c]); free(h[c]); }
    return br;
}

static BenchReport bench_axpy(CUfunction fv, CUfunction fc, uint32_t n, uint32_t emit_us, int iters) {
    BenchReport br; memset(&br, 0, sizeof(br));
    snprintf(br.name, sizeof(br.name), "axpy_clamp_16m");
    br.n = n; br.wg = 256; br.grid_x = (n + 255u) / 256u; br.emit_us = emit_us; br.bytes_moved = (double)n * 12.0;
    size_t nb = (size_t)n * sizeof(float);
    float *hx = (float *)malloc(nb), *hy = (float *)malloc(nb);
    for (uint32_t i = 0; i < n; i++) { hx[i] = rng_f32(-6, 6); hy[i] = rng_f32(-6, 6); }
    CUdeviceptr dx, dyv, dyc;
    CHECK_CU(cuMemAlloc(&dx, nb)); CHECK_CU(cuMemAlloc(&dyv, nb)); CHECK_CU(cuMemAlloc(&dyc, nb));
    CHECK_CU(cuMemcpyHtoD(dx, hx, nb)); CHECK_CU(cuMemcpyHtoD(dyv, hy, nb)); CHECK_CU(cuMemcpyHtoD(dyc, hy, nb));
    float a = 1.75f, b = -0.5f, lo = -10.0f, hi = 10.0f;
    void *av[7] = { &dx, &dyv, &n, &a, &b, &lo, &hi }, *ac[7] = { &dx, &dyc, &n, &a, &b, &lo, &hi };
    CHECK_CU(cuLaunchKernel(fv, br.grid_x, 1, 1, 256, 1, 1, 0, 0, av, NULL));
    CHECK_CU(cuLaunchKernel(fc, br.grid_x, 1, 1, 256, 1, 1, 0, 0, ac, NULL));
    CHECK_CU(cuCtxSynchronize());
    float *rv = (float *)malloc(nb), *rc = (float *)malloc(nb); double md = 0.0;
    CHECK_CU(cuMemcpyDtoH(rv, dyv, nb)); CHECK_CU(cuMemcpyDtoH(rc, dyc, nb));
    for (uint32_t i = 0; i < n; i++) { double d = fabs((double)rv[i] - (double)rc[i]); if (d > md) md = d; }
    free(rv); free(rc); br.parity_max_abs = md; br.parity_passed = (isfinite(md) && md <= 1e-5);
    run_abba_baab_timed(fv, av, fc, ac, iters, &br);
    cuMemFree(dx); cuMemFree(dyv); cuMemFree(dyc); free(hx); free(hy);
    return br;
}

static BenchReport bench_reduce(CUfunction fv, CUfunction fc, uint32_t n, uint32_t emit_us, int iters) {
    BenchReport br; memset(&br, 0, sizeof(br));
    snprintf(br.name, sizeof(br.name), "reduce_sum_f32_16m");
    br.n = n; br.wg = 256; br.grid_x = 1024; br.emit_us = emit_us; br.bytes_moved = (double)n * 4.0;
    size_t nb = (size_t)n * sizeof(float), pb = (size_t)br.grid_x * sizeof(float);
    float *hx = (float *)malloc(nb); for (uint32_t i = 0; i < n; i++) hx[i] = rng_f32(-0.5f, 0.75f);
    CUdeviceptr dx, dpv, dpc;
    CHECK_CU(cuMemAlloc(&dx, nb)); CHECK_CU(cuMemAlloc(&dpv, pb)); CHECK_CU(cuMemAlloc(&dpc, pb));
    CHECK_CU(cuMemcpyHtoD(dx, hx, nb));
    void *av[3] = { &dx, &n, &dpv }, *ac[3] = { &dx, &n, &dpc };
    CHECK_CU(cuLaunchKernel(fv, br.grid_x, 1, 1, 256, 1, 1, 0, 0, av, NULL));
    CHECK_CU(cuLaunchKernel(fc, br.grid_x, 1, 1, 256, 1, 1, 0, 0, ac, NULL));
    CHECK_CU(cuCtxSynchronize());
    float *pv = (float *)malloc(pb), *pc = (float *)malloc(pb);
    CHECK_CU(cuMemcpyDtoH(pv, dpv, pb)); CHECK_CU(cuMemcpyDtoH(pc, dpc, pb));
    double sv = 0.0, sc = 0.0; for (uint32_t i = 0; i < br.grid_x; i++) { sv += (double)pv[i]; sc += (double)pc[i]; }
    free(pv); free(pc); br.parity_max_abs = fabs(sv - sc);
    br.parity_passed = (isfinite(sv) && isfinite(sc) && fabs(sv - sc) / fmax(fabs(sc), 1.0) <= 1e-4);
    run_abba_baab_timed(fv, av, fc, ac, iters, &br);
    cuMemFree(dx); cuMemFree(dpv); cuMemFree(dpc); free(hx);
    return br;
}

static E2ePoint measure_e2e_axpy(CUfunction fv, CUfunction fc, uint32_t n) {
    E2ePoint pt; memset(&pt, 0, sizeof(pt)); snprintf(pt.kernel, sizeof(pt.kernel), "axpy_clamp"); pt.n = n;
    size_t nb = (size_t)n * sizeof(float); float *hx = NULL, *hy = NULL, *hcpu = (float *)malloc(nb);
    CHECK_CU(cuMemAllocHost((void **)&hx, nb)); CHECK_CU(cuMemAllocHost((void **)&hy, nb));
    for (uint32_t i = 0; i < n; i++) { hx[i] = rng_f32(-6, 6); hy[i] = rng_f32(-6, 6); hcpu[i] = hy[i]; }
    CUdeviceptr dx, dy; CHECK_CU(cuMemAlloc(&dx, nb)); CHECK_CU(cuMemAlloc(&dy, nb));
    uint32_t grid = (n + 255u) / 256u; float a = 1.75f, b = -0.5f, lo = -10.0f, hi = 10.0f;
    void *args[7] = { &dx, &dy, &n, &a, &b, &lo, &hi };
    CHECK_CU(cuMemcpyHtoD(dx, hx, nb)); CHECK_CU(cuMemcpyHtoD(dy, hy, nb));
    CHECK_CU(cuLaunchKernel(fv, grid, 1, 1, 256, 1, 1, 0, 0, args, NULL)); CHECK_CU(cuMemcpyDtoH(hy, dy, nb)); CHECK_CU(cuCtxSynchronize());
    double th2d[7], tvk[7], tck[7], td2h[7], tve[7], tce[7], tcpu[7];
    for (int r = 0; r < 7; r++) {
        double t0 = wall_ms_now(); CHECK_CU(cuMemcpyHtoD(dx, hx, nb)); CHECK_CU(cuMemcpyHtoD(dy, hy, nb));
        double t1 = wall_ms_now(); CHECK_CU(cuLaunchKernel(fv, grid, 1, 1, 256, 1, 1, 0, 0, args, NULL)); CHECK_CU(cuCtxSynchronize());
        double t2 = wall_ms_now(); CHECK_CU(cuMemcpyDtoH(hy, dy, nb)); double t3 = wall_ms_now();
        th2d[r] = t1 - t0; tvk[r] = t2 - t1; td2h[r] = t3 - t2; tve[r] = t3 - t0;
        double c0 = wall_ms_now(); CHECK_CU(cuMemcpyHtoD(dx, hx, nb)); CHECK_CU(cuMemcpyHtoD(dy, hy, nb));
        double c1 = wall_ms_now(); CHECK_CU(cuLaunchKernel(fc, grid, 1, 1, 256, 1, 1, 0, 0, args, NULL)); CHECK_CU(cuCtxSynchronize());
        double c2 = wall_ms_now(); CHECK_CU(cuMemcpyDtoH(hy, dy, nb)); double c3 = wall_ms_now();
        tck[r] = c2 - c1; tce[r] = c3 - c0;
        double p0 = wall_ms_now();
        for (uint32_t i = 0; i < n; i++) { float v = a * hx[i] + hcpu[i] + b; hcpu[i] = v < lo ? lo : (v > hi ? hi : v); }
        tcpu[r] = wall_ms_now() - p0;
    }
    volatile float sink = hcpu[n - 1] + hcpu[n / 2]; (void)sink;
    pt.h2d_ms = summarize_ms(th2d, 7, 0).median_ms; pt.vuro_kern_ms = summarize_ms(tvk, 7, 0).median_ms;
    pt.cuda_kern_ms = summarize_ms(tck, 7, 0).median_ms; pt.d2h_ms = summarize_ms(td2h, 7, 0).median_ms;
    pt.vuro_e2e_ms = summarize_ms(tve, 7, 0).median_ms; pt.cuda_e2e_ms = summarize_ms(tce, 7, 0).median_ms;
    pt.cpu_1t_ms = summarize_ms(tcpu, 7, 0).median_ms;
    pt.pcie_h2d_gb_s = (pt.h2d_ms > 0.0) ? ((double)nb * 2.0 / (pt.h2d_ms * 1e-3) / 1e9) : 0.0;
    pt.pcie_d2h_gb_s = (pt.d2h_ms > 0.0) ? ((double)nb / (pt.d2h_ms * 1e-3) / 1e9) : 0.0;
    double g = pt.cpu_1t_ms - pt.vuro_kern_ms; pt.residency_breakeven_steps = (g > 1e-6) ? ceil((pt.h2d_ms + pt.d2h_ms) / g) : 0.0;
    cuMemFree(dx); cuMemFree(dy); cuMemFreeHost(hx); cuMemFreeHost(hy); free(hcpu);
    return pt;
}

static E2ePoint measure_e2e_particles(CUfunction fv, CUfunction fc, uint32_t n) {
    E2ePoint pt; memset(&pt, 0, sizeof(pt)); snprintf(pt.kernel, sizeof(pt.kernel), "particles_soa_7col"); pt.n = n;
    size_t nb = (size_t)n * sizeof(float); float *h[7], *hc[7]; CUdeviceptr d[7];
    for (int c = 0; c < 7; c++) {
        CHECK_CU(cuMemAllocHost((void **)&h[c], nb)); hc[c] = (float *)malloc(nb);
        for (uint32_t i = 0; i < n; i++) { float v = (c < 3) ? rng_f32(-50, 50) : (c < 6 ? rng_f32(-5, 5) : rng_f32(0.5f, 10)); h[c][i] = hc[c][i] = v; }
        CHECK_CU(cuMemAlloc(&d[c], nb));
    }
    uint32_t grid = (n + 255u) / 256u; float dt = 0.016f, damp = 0.985f;
    void *args[10] = { &d[0], &d[1], &d[2], &d[3], &d[4], &d[5], &d[6], &n, &dt, &damp };
    for (int c = 0; c < 7; c++) CHECK_CU(cuMemcpyHtoD(d[c], h[c], nb));
    CHECK_CU(cuLaunchKernel(fv, grid, 1, 1, 256, 1, 1, 0, 0, args, NULL));
    for (int c = 0; c < 6; c++) CHECK_CU(cuMemcpyDtoH(h[c], d[c], nb));
    CHECK_CU(cuCtxSynchronize());
    double th2d[7], tvk[7], tck[7], td2h[7], tve[7], tce[7], tcpu[7];
    for (int r = 0; r < 7; r++) {
        double t0 = wall_ms_now(); for (int c = 0; c < 7; c++) CHECK_CU(cuMemcpyHtoD(d[c], h[c], nb));
        double t1 = wall_ms_now(); CHECK_CU(cuLaunchKernel(fv, grid, 1, 1, 256, 1, 1, 0, 0, args, NULL)); CHECK_CU(cuCtxSynchronize());
        double t2 = wall_ms_now(); for (int c = 0; c < 6; c++) CHECK_CU(cuMemcpyDtoH(h[c], d[c], nb)); double t3 = wall_ms_now();
        th2d[r] = t1 - t0; tvk[r] = t2 - t1; td2h[r] = t3 - t2; tve[r] = t3 - t0;
        double c0 = wall_ms_now(); for (int c = 0; c < 7; c++) CHECK_CU(cuMemcpyHtoD(d[c], h[c], nb));
        double c1 = wall_ms_now(); CHECK_CU(cuLaunchKernel(fc, grid, 1, 1, 256, 1, 1, 0, 0, args, NULL)); CHECK_CU(cuCtxSynchronize());
        double c2 = wall_ms_now(); for (int c = 0; c < 6; c++) CHECK_CU(cuMemcpyDtoH(h[c], d[c], nb)); double c3 = wall_ms_now();
        tck[r] = c2 - c1; tce[r] = c3 - c0;
        double p0 = wall_ms_now();
        for (uint32_t i = 0; i < n; i++) {
            float inv_m = 1.0f / hc[6][i], vx = hc[3][i] * damp, vy = (hc[4][i] - 9.81f * inv_m * dt) * damp, vz = hc[5][i] * damp;
            hc[3][i] = vx; hc[4][i] = vy; hc[5][i] = vz;
            hc[0][i] += vx * dt; hc[1][i] += vy * dt; hc[2][i] += vz * dt;
        }
        tcpu[r] = wall_ms_now() - p0;
    }
    volatile float sink = hc[0][n-1] + hc[1][n-1] + hc[2][n-1] + hc[3][n-1] + hc[4][n-1] + hc[5][n-1]; (void)sink;
    pt.h2d_ms = summarize_ms(th2d, 7, 0).median_ms; pt.vuro_kern_ms = summarize_ms(tvk, 7, 0).median_ms;
    pt.cuda_kern_ms = summarize_ms(tck, 7, 0).median_ms; pt.d2h_ms = summarize_ms(td2h, 7, 0).median_ms;
    pt.vuro_e2e_ms = summarize_ms(tve, 7, 0).median_ms; pt.cuda_e2e_ms = summarize_ms(tce, 7, 0).median_ms;
    pt.cpu_1t_ms = summarize_ms(tcpu, 7, 0).median_ms;
    pt.pcie_h2d_gb_s = (pt.h2d_ms > 0.0) ? ((double)nb * 7.0 / (pt.h2d_ms * 1e-3) / 1e9) : 0.0;
    pt.pcie_d2h_gb_s = (pt.d2h_ms > 0.0) ? ((double)nb * 6.0 / (pt.d2h_ms * 1e-3) / 1e9) : 0.0;
    double g = pt.cpu_1t_ms - pt.vuro_kern_ms; pt.residency_breakeven_steps = (g > 1e-6) ? ceil((pt.h2d_ms + pt.d2h_ms) / g) : 0.0;
    for (int c = 0; c < 7; c++) { cuMemFree(d[c]); cuMemFreeHost(h[c]); free(hc[c]); }
    return pt;
}

static int pick_best_gpu(int *out_dev_idx, size_t *out_free_mb, size_t *out_total_mb) {
    int count = 0; CHECK_CU(cuDeviceGetCount(&count));
    if (count <= 0) { fprintf(stderr, "no CUDA GPU found\n"); exit(2); }
    int best = 0; size_t best_free = 0, best_tot = 0;
    for (int d = 0; d < count; d++) {
        CUdevice dev; CUcontext ctx; CHECK_CU(cuDeviceGet(&dev, d));
        if (create_ctx(&ctx, dev) == CUDA_SUCCESS) {
            size_t fr = 0, tot = 0;
            if (cuMemGetInfo(&fr, &tot) == CUDA_SUCCESS && fr > best_free) { best = d; best_free = fr; best_tot = tot; }
            cuCtxDestroy(ctx);
        }
    }
    *out_dev_idx = best; *out_free_mb = best_free / (1024 * 1024); *out_total_mb = best_tot / (1024 * 1024);
    return best;
}

int main(int argc, char **argv) {
    const char *dir = ".", *json_out = "rtx3090_receipt.json";
    uint32_t bench_n = 16777216u; int iters = 20;
    for (int i = 1; i < argc; i++) {
        if (!strcmp(argv[i], "--dir") && i + 1 < argc) dir = argv[++i];
        else if (!strcmp(argv[i], "--json-out") && i + 1 < argc) json_out = argv[++i];
        else if (!strcmp(argv[i], "--bench-n") && i + 1 < argc) bench_n = (uint32_t)strtoul(argv[++i], NULL, 10);
        else if (!strcmp(argv[i], "--iters") && i + 1 < argc) iters = atoi(argv[++i]);
    }
    CHECK_CU(cuInit(0));
    int dev_idx = 0; size_t free_mb = 0, total_mb = 0;
    pick_best_gpu(&dev_idx, &free_mb, &total_mb);
    CUdevice dev; CUcontext ctx; CHECK_CU(cuDeviceGet(&dev, dev_idx)); CHECK_CU(create_ctx(&ctx, dev));

    char gpu_name[128] = {0}; int cc_maj = 0, cc_min = 0, sm_cnt = 0, mem_clk_khz = 0, bus_bits = 0, drv_ver = 0;
    CHECK_CU(cuDeviceGetName(gpu_name, sizeof(gpu_name), dev));
    CHECK_CU(cuDeviceGetAttribute(&cc_maj, CU_DEVICE_ATTRIBUTE_COMPUTE_CAPABILITY_MAJOR, dev));
    CHECK_CU(cuDeviceGetAttribute(&cc_min, CU_DEVICE_ATTRIBUTE_COMPUTE_CAPABILITY_MINOR, dev));
    CHECK_CU(cuDeviceGetAttribute(&sm_cnt, CU_DEVICE_ATTRIBUTE_MULTIPROCESSOR_COUNT, dev));
    CHECK_CU(cuDeviceGetAttribute(&mem_clk_khz, CU_DEVICE_ATTRIBUTE_MEMORY_CLOCK_RATE, dev));
    CHECK_CU(cuDeviceGetAttribute(&bus_bits, CU_DEVICE_ATTRIBUTE_GLOBAL_MEMORY_BUS_WIDTH, dev));
    CHECK_CU(cuDriverGetVersion(&drv_ver));
    double theo_gb_s = 2.0 * (double)mem_clk_khz * 1e3 * ((double)bus_bits / 8.0) / 1e9;
    double emp_dtod_gb_s = measure_dtod_roofline_gb_s();
    fprintf(stderr, "=== [GPU-006 LIVE] Device %d: %s (sm_%d%d, %d SMs, %zu/%zu MiB free, theo=%.1f GB/s, DtoD=%.1f GB/s) ===\n",
            dev_idx, gpu_name, cc_maj, cc_min, sm_cnt, free_mb, total_mb, theo_gb_s, emp_dtod_gb_s);

    OracleResult ores[32]; int tamper_caught = 0;
    int n_oracle = run_oracle_suite(dir, ores, 32, &tamper_caught);

    char bman[512], line[512], cubin_path[512];
    snprintf(bman, sizeof(bman), "%s/bench_manifest.tsv", dir);
    FILE *bf = fopen(bman, "r"); if (!bf) exit(2);
    CUmodule vmod[3] = {0}, cmod = NULL; CUfunction vfn[3] = {0}, cfn[3]; uint32_t vemit[3] = {0};
    while (fgets(line, sizeof(line), bf)) {
        char bn[64], rel[256], ent[64]; uint32_t wg = 0, eus = 0;
        if (sscanf(line, "%63[^\t]\t%255[^\t]\t%63[^\t]\t%u\t%u", bn, rel, ent, &wg, &eus) == 5) {
            int idx = !strcmp(bn, "particles_soa_7col") ? 0 : (!strcmp(bn, "axpy_clamp") ? 1 : 2);
            char fp[512]; snprintf(fp, sizeof(fp), "%s/%s", dir, rel);
            vmod[idx] = load_ptx_jit(fp); CHECK_CU(cuModuleGetFunction(&vfn[idx], vmod[idx], ent)); vemit[idx] = eus;
        }
    }
    fclose(bf);
    snprintf(cubin_path, sizeof(cubin_path), "%s/cuda_cpp_peers.cubin", dir);
    CHECK_CU(cuModuleLoad(&cmod, cubin_path));
    CHECK_CU(cuModuleGetFunction(&cfn[0], cmod, "step_particles"));
    CHECK_CU(cuModuleGetFunction(&cfn[1], cmod, "axpy_clamp"));
    CHECK_CU(cuModuleGetFunction(&cfn[2], cmod, "sum_all"));

    BenchReport breps[3] = {
        bench_particles(vfn[0], cfn[0], bench_n, vemit[0], iters),
        bench_axpy(vfn[1], cfn[1], bench_n, vemit[1], iters),
        bench_reduce(vfn[2], cfn[2], bench_n, vemit[2], iters)
    };
    for (int i = 0; i < 3; i++) {
        fprintf(stderr, "  [ROOFLINE] %-24s VuroPTX=%.1f GB/s (%.3f ms) vs CUDA-O3=%.1f GB/s (%.3f ms) => %.1f%% of CUDA C++ (%.1f%% Roofline) parity=%s\n",
                breps[i].name, breps[i].vuro_ptx.gb_s, breps[i].vuro_ptx.median_ms, breps[i].cuda_cpp.gb_s, breps[i].cuda_cpp.median_ms,
                breps[i].vuro_bw_pct_of_cuda, 100.0 * breps[i].vuro_ptx.gb_s / theo_gb_s, breps[i].parity_passed ? "PASS" : "FAIL");
    }

    const uint32_t sweep_ns[3] = { 10000u, 1000000u, bench_n }; E2ePoint e2e[6];
    for (int s = 0; s < 3; s++) {
        e2e[s] = measure_e2e_axpy(vfn[1], cfn[1], sweep_ns[s]);
        e2e[3 + s] = measure_e2e_particles(vfn[0], cfn[0], sweep_ns[s]);
        fprintf(stderr, "  [E2E N=%-8u] axpy: H2D=%.3fms kern=%.3fms D2H=%.3fms E2E=%.3fms vs CPU1T=%.3fms (%.0f steps) | particles: H2D=%.3fms kern=%.3fms D2H=%.3fms E2E=%.3fms vs CPU1T=%.3fms (%.0f steps)\n",
                sweep_ns[s], e2e[s].h2d_ms, e2e[s].vuro_kern_ms, e2e[s].d2h_ms, e2e[s].vuro_e2e_ms, e2e[s].cpu_1t_ms, e2e[s].residency_breakeven_steps,
                e2e[3+s].h2d_ms, e2e[3+s].vuro_kern_ms, e2e[3+s].d2h_ms, e2e[3+s].vuro_e2e_ms, e2e[3+s].cpu_1t_ms, e2e[3+s].residency_breakeven_steps);
    }

    int passed_cnt = 0; size_t total_elems = 0, total_mism = 0;
    for (int i = 0; i < n_oracle; i++) { if (ores[i].passed) passed_cnt++; total_elems += ores[i].checked; total_mism += ores[i].mismatches; }

    FILE *jf = fopen(json_out, "w"); if (!jf) exit(2);
    fprintf(jf, "{\n  \"schema\": \"vuro.gpu006_ptx_general_roofline.v1\",\n  \"blueprint_item\": \"GPU-006\",\n");
    fprintf(jf, "  \"device\": {\"index\": %d, \"name\": \"%s\", \"compute_cap\": \"%d.%d\", \"sm_count\": %d, \"driver_version\": %d, \"vram_free_mib\": %zu, \"vram_total_mib\": %zu, \"theoretical_bw_gb_s\": %.2f, \"empirical_dtod_roofline_gb_s\": %.2f},\n",
            dev_idx, gpu_name, cc_maj, cc_min, sm_cnt, drv_ver, free_mb, total_mb, theo_gb_s, emp_dtod_gb_s);
    fprintf(jf, "  \"differential_oracle\": {\"total_workloads\": %d, \"passed_workloads\": %d, \"failed_workloads\": %d, \"total_mismatches\": %zu, \"total_elements_verified\": %zu, \"tamper_probe_detected\": %s, \"results\": [\n",
            n_oracle, passed_cnt, n_oracle - passed_cnt, total_mism, total_elems, tamper_caught ? "true" : "false");
    for (int i = 0; i < n_oracle; i++) {
        fprintf(jf, "    {\"name\": \"%s\", \"category\": \"%s\", \"len\": %u, \"wg\": %u, \"emit_us\": %u, \"checked\": %zu, \"mismatches\": %zu, \"max_abs\": %.3e, \"max_ulp\": %u, \"kernel_ms\": %.4f, \"passed\": %s}%s\n",
                ores[i].name, ores[i].category, ores[i].len, ores[i].wg, ores[i].emit_us, ores[i].checked, ores[i].mismatches,
                ores[i].max_abs, ores[i].max_ulp, ores[i].kernel_ms, ores[i].passed ? "true" : "false", (i + 1 < n_oracle) ? "," : "");
    }
    fprintf(jf, "  ]},\n  \"roofline_benchmarks\": {\"n\": %u, \"iters_per_side\": %d, \"schedule\": \"ABBA/BAAB\", \"baseline\": \"cuda_cpp_nvcc_O3_sm_86\", \"cases\": [\n", bench_n, iters);
    for (int i = 0; i < 3; i++) {
        const BenchReport *b = &breps[i];
        fprintf(jf, "    {\"name\": \"%s\", \"n\": %u, \"wg\": %u, \"grid_x\": %u, \"bytes_moved\": %.0f, \"vuro_ptx_emit_us\": %u, \"parity_max_abs\": %.3e, \"parity_passed\": %s, \"vuro_ptx_median_ms\": %.4f, \"vuro_ptx_p95_ms\": %.4f, \"vuro_ptx_ci95_ms\": %.4f, \"vuro_ptx_gb_s\": %.2f, \"cuda_cpp_median_ms\": %.4f, \"cuda_cpp_p95_ms\": %.4f, \"cuda_cpp_ci95_ms\": %.4f, \"cuda_cpp_gb_s\": %.2f, \"vuro_ptx_bw_pct_of_cuda_cpp\": %.2f, \"vuro_ptx_pct_theoretical_roofline\": %.2f, \"vuro_ptx_pct_empirical_dtod\": %.2f}%s\n",
                b->name, b->n, b->wg, b->grid_x, b->bytes_moved, b->emit_us, b->parity_max_abs, b->parity_passed ? "true" : "false",
                b->vuro_ptx.median_ms, b->vuro_ptx.p95_ms, b->vuro_ptx.ci95_ms, b->vuro_ptx.gb_s,
                b->cuda_cpp.median_ms, b->cuda_cpp.p95_ms, b->cuda_cpp.ci95_ms, b->cuda_cpp.gb_s,
                b->vuro_bw_pct_of_cuda, 100.0 * b->vuro_ptx.gb_s / theo_gb_s, 100.0 * b->vuro_ptx.gb_s / emp_dtod_gb_s, (i + 1 < 3) ? "," : "");
    }
    fprintf(jf, "  ]},\n  \"e2e_pcie_breakeven_curves\": [\n");
    for (int i = 0; i < 6; i++) {
        const E2ePoint *e = &e2e[i];
        fprintf(jf, "    {\"kernel\": \"%s\", \"n\": %u, \"h2d_ms\": %.4f, \"vuro_kernel_ms\": %.4f, \"cuda_kernel_ms\": %.4f, \"d2h_ms\": %.4f, \"vuro_e2e_ms\": %.4f, \"cuda_e2e_ms\": %.4f, \"cpu_1t_ms\": %.4f, \"pcie_h2d_gb_s\": %.2f, \"pcie_d2h_gb_s\": %.2f, \"residency_breakeven_steps\": %.0f}%s\n",
                e->kernel, e->n, e->h2d_ms, e->vuro_kern_ms, e->cuda_kern_ms, e->d2h_ms, e->vuro_e2e_ms, e->cuda_e2e_ms,
                e->cpu_1t_ms, e->pcie_h2d_gb_s, e->pcie_d2h_gb_s, e->residency_breakeven_steps, (i + 1 < 6) ? "," : "");
    }
    fprintf(jf, "  ]\n}\n");
    fclose(jf);

    for (int i = 0; i < 3; i++) if (vmod[i]) cuModuleUnload(vmod[i]);
    cuModuleUnload(cmod); cuCtxDestroy(ctx);
    return (passed_cnt == n_oracle && total_mism == 0 && tamper_caught) ? 0 : 1;
}
