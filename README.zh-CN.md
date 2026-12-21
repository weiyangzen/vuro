# Vuro — 面向原生、Wasm、WebGPU 与 CUDA 的可验证内核与安全沙箱语言

> ### **Verify Upfront, Run Optimally.**（先验证，再极致运行。）
> 官方网站：**[vurolang.com](https://vurolang.com)** · AI 极简速查手册：**[`docs/llms.txt`](docs/llms.txt)**（`3,985 B`）

[English](README.md) · **简体中文** · [日本語](README.ja.md)

[![License: Apache-2.0 + No Claude (产物: Apache-2.0 OR MIT-0)](https://img.shields.io/badge/License-Apache--2.0_%2B_No_Claude_(Output_MIT--0)-crimson.svg)](LICENSE)
[![Release: v1.6.0](https://img.shields.io/badge/Release-v1.6.0-blue.svg)](stdlib/README.md)
[![Compiler Ring-0: 0 External Crates](https://img.shields.io/badge/Compiler_Ring--0-0_External_Crates-informational.svg)](docs/open_seams/ring0_ring1_policy_v33.json)
[![Lean 4.34: 0 sorry](https://img.shields.io/badge/Lean_4.34-0_sorry_%C2%B7_78%2F78_b3elean-2ea44f.svg)](verify/waves/v3_3_stack_cert_report.md)
[![Diff Fuzz: 10,000/10,000 · 0 Mismatches](https://img.shields.io/badge/4--Way_Diff_Fuzz-10%2C000%2F10%2C000_%C2%B7_0_Mismatches-2ea44f.svg)](verify/gates/MIG-011.sh)
[![Mutation Kill: 20/20](https://img.shields.io/badge/Compiler_Mutation_Gate-20%2F20_(100%25)-2ea44f.svg)](verify/gates/PLT-030.sh)
[![llvm-cov: 90.74% Core / 87.47% Unified](https://img.shields.io/badge/llvm--cov-90.74%25_Core_%2F_87.47%25_Unified-2ea44f.svg)](verify/gates/MIG-011.sh)

> [!NOTE]
> **版本勘误说明（`v1.4.0` / `v2.0.0`）**：早期标签 `v1.4.0` 与 `v2.0.0` 曾包含未接入主链路的原型与占位实现。我们在不改写 Git 历史的前提下，已将全部 9 处旧原型诚实隔离并记录于 [`docs/RELEASE_ERRATUM_V14_V20.md`](docs/RELEASE_ERRATUM_V14_V20.md)。本文档所有数据均来自磁盘实盘构建的统一 **`Vuro v1.5`（`b3ehive v3.3.0`）** 编译器栈，可通过单条命令 `bash verify/repro_all_v33.sh` 现场复现。

---

## Vuro v1.6 是什么

**Vuro v1.6** 是一门仅含 **18 个关键字**（`module`、`extern`、`struct`、`enum`、`fn`、`let`、`mut`、`inout`、`if`、`else`、`for`、`in`、`while`、`match`、`return`、`lease`、`effect`、`pre`）的开放平台静态编译语言，专注于**数据导向热核计算、零 GC 多租户安全沙箱、小游戏与跨 CPU/Wasm/GPU 可移植算子**，100% 运行在 Node.js、Bun、主流浏览器、微信/抖音小游戏运行时、macOS/Linux/Windows、WebGL2、WebGPU 与 CUDA 上，无任何私有运行时绑定。

从**同一份 `.vuro` 源码**出发，Ring-0（`0` 外部 Crate 依赖）统一编译器在 `< 15 ms` 内完成线性区间越界证明、`lease(buf)` 防别名/防分离、`SharedSlice<T>` 强制原子写与传递式 `effect(pure)` 校验，并将嵌套扁平结构体自动拆分为连续 **Auto-SoA** 列布局（`Table<T>`），通过唯一 CLI `vuro build` 一键输出全部 9 种目标：

1. **零 LLVM 纯 Rust WebAssembly（`wasm`、`wasm32-simd128`、`wasm32-scalar`、`vrb`）**：`< 5 ms` 编译，`0` 宿主导入，按需 DCE，统一 `vuro_rt_v1` 16 字节 SIMD 对齐线性内存（`vuro_mark`/`vuro_rewind`、`HEAP_BASE = 4096`）、`Slice<T>` 循环头外提，以及自举浏览器编译器（`vuro_web_compiler.wasm`，核心版 `290.1 KiB` gzip-9 / 全量 WebGL2+SIMD 版 `351.0 KiB` gzip-9）。
2. **ISO C11 原生可执行文件与零 `node-gyp` N-API v8 `.node` 插件（`c11`、`native`、`napi`）**：诚实标注调用系统 `cc -O3`，内联 ~100 行 N-API 头文件（零 Python `gyp`），支持 `-Wl,-dead_strip`/`--gc-sections`、内容哈希缓存与 macOS `--universal2`。
3. **WebGL2 GLSL ES 3.00（`glsl300`）与 `VUROGL2` 命令流执行器**：`#version 300 es`（`tf-map`/`vertex`/`fragment`、`std140`、`flat` 整型插值）配合零依赖执行器（`HostStateGuard` + `ZeroIpcStateGuard` 消除每帧同步 `gl.getParameter()` IPC 卡顿）。
4. **通用 WebGPU `.wgsl`（`wgsl`）与 CUDA `sm_86` `.ptx`（零 `nvcc`）**：零硬编码模板，动态下沉任意 `@shader(workgroup = N)` Auto-SoA 变换与归约。
5. **可选 Alive2 风格逐程序翻译验证（`--verify-ir` / `@verify(tv)`）**：将真实用户优化前后 HIR 提取至 Lean 4.34（`bv_decide` + `Init`-only 反射校验器），对浮点与 `effect(io)` 函数诚实标注 `SKIPPED`。

### v1.6.0 核心新增能力

- **唯一官方 9 目标 CLI 与零样板单核编译**：`vuro build kernel.vuro --target wasm32-simd128,wasm32-scalar,wasm,c11 -o dist/` 单条命令输出多端产物；单核自动推导默认 `wasm-kernel` 接口，不再强制手写 `.web.json`（保留 `vuro-web` 兼容别名）。
- **14+3 内置纯数学原语（`0` 宿主导入）**：内置 `sqrt`、`abs`、`min`、`max`、`floor`、`ceil`、`clamp`、`sin`、`cos`、`atan2`、`exp`、`fract`、`mix`、`smoothstep`（及可遮蔽 `fast_sin`、`fast_cos`、`pack_rgba8`），全后端按需 DCE 且**用户自定义 `fn` 优先遮蔽内置函数**（发非致命 `W_SHADOW_INTRINSIC` 警告，100% 兼容 v1.5 代码）。
- **五端统一非陷阱饱和浮点转整数**：`RefEval`、`Wasm32`（`trunc_sat`）、`SIMD128`（`0xFD 0xF8/0xF9`）、零 UB `ISO C11`、`WGSL` 与 `GLSL300` 统一采用饱和强转语义，彻底消除跨端偏差与 C11 未定义行为。
- **同仓官方标准库（[`stdlib/`](stdlib/README.md)）**：与 `v1.6.0` 同版本发布（不开多余小仓，纯 `Apache-2.0 OR MIT-0` 授权）：
  - `stdlib/det/`：确定性 `mulberry32.vuro`、Castagnoli `crc32c.vuro`（通过 RFC 3720 `0xE3069283` 向量校验）与 `q16_16.vuro` 定点数学。
  - `stdlib/web_runtime/`：零依赖小游戏通用加载器 `minigame_loader.mjs`（支持标准 `WebAssembly` / 微信 `WXWebAssembly` / 抖音 `TTWebAssembly` + SIMD128→Scalar 自动降级 + `vuro_rt_v1` 内存视图刷新）与 `webgl2_executor.mjs`。
  - `stdlib/web_gfx/`：10 万实例 LOD 与八面体图集（`instances/`）、Clustered Forward+ 通用光照（`lighting/`）、Specular AA 与 GLSL ES 3.00 Karis Bloom（`aa/`）、批量 `Mat4` 变换与几何打包（`geom/`）。

---

## 实盘验证数据与安全回执

以下全部数据均在 **Apple M3 Max（Darwin arm64，`rustc 1.99.1`，`node v22.14.0`，`bun 1.2.21`）** 与 **NVIDIA GeForce RTX 3090（`sm_86`，CUDA `13.0`）** 上实测获得，执行比特级一致校验与 `ABBA/BAAB` 交替计时（`N >= 16`）。

### 1. Hero 1 — 浏览器内自举编译器（`274 KiB` gz）与 `2.7 KB` 比特级一致 Wasm（`MIG-012`）

10,000 Auto-SoA 粒子 × 64 步 + IEEE 802.3 CRC32（量化校验 `0xfac3add9` / 原始 160 KB `Float32Array` 列校验 `0x37da3f9c`，`16/16` 边界检查静态消除，`N = 17` ABBA/BAAB）：

| 实现 | 运行时 | 产物体积 | 编译耗时 | 中位数 (ms) | 95% 置信区间 (ms) | CRC32 |
| :--- | :--- | ---: | ---: | ---: | :---: | :---: |
| **`vuro_native_c11_o3`** | 原生 arm64（`cc -O3`） | `33,736 B` | `87.8 ms` | **`1.531`** | `[1.519, 1.555]` | `0xfac3add9` |
| `rust_nostd_wasm_bun` | Bun 1.2.21 | `2,195 B`（`826 B` gz） | `176.8 ms`（LLVM） | `3.039` | `[2.935, 3.159]` | `0xfac3add9` |
| `rust_nostd_wasm_node` | Node v22.14.0 | `2,195 B`（`826 B` gz） | `176.8 ms`（LLVM） | `3.317` | `[3.248, 3.322]` | `0xfac3add9` |
| **`vuro_wasm_node`** | Node v22.14.0 | **`2,742 B`**（`1,405 B` gz） | **`4.88 ms`（浏览器内 Wasm）** | **`5.844`** | `[5.770, 5.952]` | `0xfac3add9` |
| **`vuro_wasm_bun`** | Bun 1.2.21 | **`2,742 B`**（`1,405 B` gz） | 复用 `.wasm` | **`5.889`** | `[5.873, 5.960]` | `0xfac3add9` |
| `typedarray_soa_bun` | Bun 1.2.21（`Float32Array`） | JS 源码 | JIT | `6.518` | `[6.358, 6.566]` | `0xfac3add9` |
| `typedarray_soa_node` | Node v22.14.0（`Float32Array`） | JS 源码 | JIT | `10.495` | `[10.313, 10.765]` | `0xfac3add9` |

- 浏览器编译器 `vuro_web_compiler.wasm`：**`847,605 B` 原始 / `274.37 KiB` gzip-9**（`0` 宿主导入）；裁剪版原生 `vuro` CLI：**`931.5 KiB`**（`PLT-032`）。

### 2. Hero 2 — 等级 A/B 百租户隔离赛跑与实盘红队（`CIO-007`）

`N = 16` ABBA/BAAB 全新进程实测，采集 macOS 内核 `RUSAGE_INFO_V2` `phys_footprint`（与 `/usr/bin/footprint` 交叉核验误差 `< 3%`）、RSS 与 VSZ；严格区分同进程（Class A）与 OS 内核进程隔离（Class B）：

| 隔离等级与参测项（100 活体租户） | 声明威胁模型 | 中位数 (ms) | `phys_footprint` (MiB) | RSS (MiB) | 单租户增量 (KiB) |
| :--- | :--- | ---: | ---: | ---: | ---: |
| **Class A · Vuro Tier S1**（`VirtualCage` + `vuroc` AOT） | 不可信 `.vuro` 源码经可信 `vuroc` AOT 编入 Ring-0 `VirtualCage` | **`0.32`** | **`3.53`** | `7.66` | **`17.9`** |
| **Class A · Vuro Tier S2**（`wasmtime` AOT 无 JIT） | 不可信第三方 `.vrb`（`\0asm`）运行于 100 独立 `wasmtime::Store`（`4 MiB` + 燃料上限） | **`14.74`** | **`12.28`** | `15.89` | **`106.5`** |
| Class A · Node v22（`100 worker_threads`） | 100 独立 V8 Isolate + OS 线程 | `232.23` | `897.47` | `890.94` | `9,086.4` |
| Class A · Bun 1.2（`100 worker_threads`） | 100 独立 JavaScriptCore Worker | `146.35` | `570.31` | `590.19` | `5,703.6` |
| Class A · Node v22（`100 vm.Context` 参考） | 共享单 V8 Isolate（Node 官方文档明示非安全边界） | `21.39` | `29.41` | `56.51` | `197.3` |
| **Class B · 100 Apple Seatbelt OS 进程** | 独立 OS 进程（硬件 MMU + 内核 MAC 禁网/禁写） | `91.90` | `120.27` | `164.02` | `1,231.6` |

- **实盘红队（`0/16` 逃逸，`16/16` 拦截）**：万层嵌套 JSON 炸弹、`>4 MiB` OOM 喷射（`99/99` 邻租户存活）、`Pool<T>` 代际 UAF 重放、死循环 `!Terminate` 燃料抢占、Seatbelt 内核 `EPERM` 禁网/禁写。

### 3. Hero 3 & 4 — 零 `node-gyp` 一码四端与五大 100%-`.vuro` 开源热点（`CIO-008`、`MIG-014`）

- **Hero 3（`particles_4target.vuro`）**：单文件一键编译原生 arm64（`34 KB`）、零 `node-gyp` `.node`（`52 KB`）、零 LLVM Wasm（`4,840 B`, `95 µs`）与 WebGPU WGSL（`2,380 B`, `264 µs`），四端比特级一致 `0x41f7cccd`。
- **Hero 4（5 个 100% 纯 `.vuro` 内核，`0` `extern` 声明，64 KB 零拷贝 `.node` 对比 TypedArray Node v22）**：
  - **RFC 5322/MIME 与零 XSS HTML 邮件消毒内核**（`15/15` XSS 向量零残留）：**`2.66x`** Node（`129.26 µs vs 343.45 µs`，贴平 `rustc -O3` `125.69 µs`）。
  - **NDJSON/CSV 列式过滤**：**`2.66x`** Node；**CommonMark 代码块扫描**：**`3.29x`** Node；**2D 空间哈希 ECS**：零拷贝 **`2.30x`** Node（对象化反序列化诚实显示 `0.65x`）；**UTF-8 + CRC32 日志过滤**：**`1.67x`** Node；**256 B 小包诚实披露 `0.48x–1.27x` FFI 拐点**。
- **`vuro profile` + MIT `oxc_parser 0.162.0` `vuro adapt`（`MIG-014`）**：解析真实 V8 `--cpu-prof` 热点、提取强类型 TS 签名（诚实跳过 `eval`/`Proxy`/DOM 标为 `SKIP_DYNAMIC_JS`），自动生成零 `node-gyp` `.node` 与差分验证脚手架（64 KB `countDelimiter` 实测 **`21.93x`**）。

### 4. Hero 5 — `< 15 ms` 静态捕获、`< 4 KB` `llms.txt` 与 `VuroEval-50`（`MIG-013`）

- **`docs/llms.txt`**：`3,985 B`（`<= 4,096 B`），完整覆盖 18 关键字、4 条反笛卡尔律与 3/3 实编示例。
- **Hero 5**：`0.045–0.158 ms` 静态拦下线性越界（`i + 1 <= len`）、`lease(buf)` 分离变异、`SharedSlice<T>` 非原子写与 3 跳 `effect(pure)` 传递 I/O 泄漏，而实盘 Node v22 TS 对照四类全漏。
- **`VuroEval-50`**：Vuro **`50/50`**（`RefEval == Wasm32`，均包 `1,238 B`）、TypeScript **`50/50`**、Rust **`50/50`** 全部实盘通过；真实 4 大前沿大模型 API 评测在无 API Key 环境下诚实标记为 **`PENDING_API_KEYS`**（零编造分数）。

### 5. 通用 GPU 后端 — Apple M3 Max Metal（`GPU-005`）与 NVIDIA RTX 3090（`GPU-006`）

- **Apple M3 Max Metal（`wgpu` WGSL）**：**`33/33`** `WGSL == RefEval`（`431,977` 元素零偏差）；100 万 7 列 Auto-SoA 粒子 **`395.7 GB/s`**（`0.138 ms vs 0.139 ms` 手写 WGSL，**`0.993x`**）。
- **NVIDIA GeForce RTX 3090（`sm_86` PTX，零 `nvcc`）**：**`13/13`** `PTX == RefEval`（`33,242` 元素零偏差）；1,677 万元素 ABBA/BAAB 对比 `nvcc -O3`：Auto-SoA 粒子 **`833.6 GB/s`（`99.8%` CUDA C++）**、AXPY **`829.6 GB/s`（`100.0%`）**、`shfl.sync.bfly.b32` `reduce_sum` **`708.5 GB/s`（`100.5%`）**，并在 [`rtx3090_verified_receipt.json`](targets/parallel_gpu/ptx_general_roofline/rtx3090_verified_receipt.json) 中完整披露 PCIe H2D+D2H 驻留盈亏步数。

### 6. 形式化证明与防作弊覆盖率（`PLT-027`、`PLT-030`、`MIG-011`）

- **Lean 4.34（`0 sorry`，干净公理）**：[`AntiCartesianV15.lean`](formal/V15Specs/AntiCartesianV15.lean)（4 条排除律）、[`VerifyIrV15.lean`](formal/V15Specs/VerifyIrV15.lean)（实时 `--verify-ir` 可捕获随机模糊测试不可见的 $1/2^{32}$ 单点错编）及 `b3elean` **`78/78`** 栈认证（[认证报告](verify/waves/v3_3_stack_cert_report.md)）。
- **编译器变异击杀门**：**`20/20`（`100%`）** 跨 HIR/Wasm32/C11/WGSL 注入错编全灭。
- **四向跨进程差分与百万级模糊**：**`10,000/10,000`** 唯一程序 `0` 偏差 + **`10,000,000`** 次结构感知模糊 `0` 崩溃 + 真实 `llvm-cov` **`90.74%`**（核心）/**`87.47%`**（统一四核综合）。

---

## Vuro 当前的短板（前置坦诚披露）

以下场景**不建议**迁移至 Vuro v1.5（[完整说明](targets/migrate/hero1_vurolang_playground/WHERE_VURO_LOSES.md)）：

| 场景 | Vuro v1.5 的短板 | 推荐工具 |
| :--- | :--- | :--- |
| **`< 1 KB` 小包 FFI / 微小辅助函数** | JS ↔ N-API / Wasm 边界开销高于计算本身 | 留在 JavaScript / TypeScript |
| **动态 JS / DOM / React Web 应用** | 无动态原型、`eval`、`Proxy`、JSX 与 GC 对象图 | TypeScript / React / Svelte |
| **重度依赖 `crates.io` / `npm` 生态的业务** | 极简 Ring-0 标准库，无庞大包生态 | Rust / Node.js / Go |
| **离线极致 LLVM SIMD Wasm 热点** | 零 LLVM 浏览器 Wasm 为 `< 5 ms` 编译速度放弃了 LLVM 全套向量化 | 裁剪版 `no_std` Rust 或 `vuro build --target native --opt O3` |
| **Tensor-Core GEMM / FlashAttention / 分块 3D Stencil** | 无 `wmma`/`mma.sync`、异步 TMA 与自动调优分块 | Triton / CUDA C++ / CUTLASS |
| **任意递归堆图与复杂无锁并发** | `Table<T>` 禁止递归类型（需改用 `Pool<T>` + `Handle<T>`） | Rust / C++20 |

---

## 快速复现

```bash
# 1. 一键复现 Hero 1 浏览器编译器（<1.5 MiB）、公平竞品 ABBA/BAAB 与反作弊 Linter：
bash verify/repro_all_v33.sh

# 2. 运行裁剪版原生 Vuro v1.6 CLI（1.05 MiB，统一 9 目标）：
./platform/vuro_cli_web_compiler/target/release/vuro check --json targets/migrate/hero1_vurolang_playground/particles_10k.vuro
./platform/vuro_cli_web_compiler/target/release/vuro build stdlib/det/crc32c.vuro --target wasm,c11 -o /tmp/vuro_det/
./platform/vuro_cli_web_compiler/target/release/vuro build stdlib/web_gfx/geom/mat4_xform.vuro --target wasm32-simd128,wasm32-scalar -o /tmp/vuro_gfx/

# 3. 运行 Wave A/B/C 全链路门禁与 78/78 b3elean 栈认证：
bash verify/gates/M-017.sh
```

## 开源许可说明

- **编译器、工具链与验证器源码**：采用 **[Apache-2.0 + No Claude Exclusion](LICENSE)**（`LicenseRef-Apache-2.0-No-Claude`；Ring-0 与 Ring-1 全链 `0` GPL/AGPL/LGPL 依赖，排除 Anthropic、Claude 与 Claude Code）。
- **编译器输出产物、运行时辅助代码与 `stdlib/` 例外条款（第 3 节）**：使用 Vuro 编译器生成的全部产物（`.wasm`、`.c`、`.wgsl`、`.glsl`、`.ptx`、`.vrb`、`.node` 与原生二进制）、内嵌 `vuro_rt_v1` / `VUROGL2` 运行时辅助代码以及 [`stdlib/`](stdlib/) 下的全部官方标准库，均无条件采用纯 **`Apache-2.0 OR MIT-0`** 双许可，绝不向用户的小游戏、应用、浏览器或商业软件传递任何附加限制。
