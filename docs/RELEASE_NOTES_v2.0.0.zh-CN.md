<!-- SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception -->
# Vuro v2.0.0 正式版发布说明

[English](RELEASE_NOTES_v2.0.0.md) · **简体中文** · [日本語](RELEASE_NOTES_v2.0.0.ja.md)

- **发布版本**：`Vuro v2.0.0`（开源语言与工具链正式版）
- **开源协议**：`Apache-2.0 WITH LLVM-exception`（统一根工作区 `11` 个活跃 Crate 全部零 GPL/AGPL/LGPL 依赖，违规数为 `0`）
- **基线兼容性**：与 `Vuro v1.6.0` 保持 `100%` 向后兼容（冻结 `vuro_rt_v1`、`VRB2`、`HitlSignedReceipt@0.3.0`、`VuroHostABI v2` 及全部 `9` 个原有 CLI 目标）
- **形式化认证**：Lean `4.34.0` 定理 `Vuro2Sound.vuro2_monomorph_async_sound`（`0` 个 `sorry`，通过 `leanchecker` 复核）与 `b3elean` 证书 `formal/V20StackCert.lean`（`16` 个节点、`26` 条依赖边、`0` 个 `sorry`）
- **实测环境**：Apple Silicon（`Darwin arm64`）、`rustc 1.99.1`、`Lean 4.34.0`、`Node.js v22.14.0`

> [!NOTE]
> **历史版本说明**：[`RELEASE_ERRATUM_V14_V20.md`](RELEASE_ERRATUM_V14_V20.md) 中记录的早期原型标签已在不改写 Git 历史的前提下明确弃用。本次 `v2.0.0` 正式版完全构建在经验证的 `v1.6.0`（`78/78` `b3elean` 基线）内核之上，完成全部 `5` 份蓝图共 `16` 项交付；下文所有指标均直接采自实盘生成的 `verify/waves_v2/wave1_core_receipt.json` 与 `verify/waves_v2/wave2_ecosystem_receipt.json`。

---

## 1. 形式化验证的泛型、Trait 约束与多态 SoA `Table<T>`

Vuro `v2.0.0` 在冻结的 `18` 个 `v1.6.0` 关键字基础上增量引入 `10` 个关键字（`trait`、`impl`、`where`、`type`、`async`、`await`、`scope`、`use`、`pub`、`mod`），合计 `28` 个关键字，严格恪守零 GC 与可预测延迟契约：

- **编译期单态化（`platform/vuro_v20_generics`）**：支持 `<T: Trait>` 约束、关联类型、确定性孤儿规则一致性校验以及多态 Auto-SoA `Table<T>` 列布局（`16` 字节 SIMD 对齐、`MAX_MONO_DEPTH = 16`、`0` 虚表分发、`0` 堆装箱）。
- **Lean `4.34.0` 健全性证明（`formal/Proofs/Vuro2Sound.lean`）**：`Vuro2Sound.vuro2_monomorph_async_sound`（`0` 个 `sorry`、`0` 警告，仅依赖标准公理 `[propext, Classical.choice, Quot.sound]`）机检证明了单态化保持类型与副作用集合、跨 `await` 与取消路径的线性句柄安全，以及 `v1.6.0` 子集的保守嵌入性质。
- **实盘验证**：`41` 个正向泛型、Trait 与多态 SoA 程序在 `RefEval == Wasm32 == C11` 三端输出比特级一致，同时对 `20` 个不满足约束或冲突实现的负向用例实现编译期静态拦截。

---

## 2. 原生无栈 `async`/`await` 与多文件增量编译器

- **零堆无栈状态机（`platform/vuro_v20_async`）**：将 `async fn` 与 `await` 降级为定长枚举状态机（基准测试中为 `3` 状态、`32` 字节帧），并由 `linear_contract_checker` 在每个挂起点执行静态检查（捕获 `E_LEASE_ACROSS_AWAIT` 等 `9` 类静态违例）。
- **结构化并发运行时**：直接接入 `platform/async_net_tls`（`kqueue`、`io_uring`/`epoll`、`IOCP`）。在 `500` 个并发取消任务压测中（`200` 个完成、`300` 个中途取消、申请 `650` 个句柄、取消路径回收 `400` 个句柄），实现 `0` 句柄泄漏、`0` 双重释放、`0` 残留活跃套接字，且每次轮询分配堆内存为 `0`。
- **多文件模块图与 BLAKE3 增量缓存（`platform/vuro_v20_modules_incr`）**：引入 `vuro.toml` 包清单、有向无环模块加载（`use pkg::mod::sym;`）、`pub`/`pub(pkg)` 可见性、`E_IMPORT_CYCLE` 环检测与内容寻址构建缓存。在 `50` 模块泛型与异步工程上，冷构建耗时 `10.914 ms`（SLO `< 150 ms`），单叶增量重编耗时 P50 `2.214 ms` / P95 `2.745 ms`（SLO `< 20 ms`，仅重编 `1` 个模块、命中 `49` 项缓存，产物与全新构建逐字节一致）。

---

## 3. 独立 3-OS 原生机器码 AOT 后端

Vuro `v2.0.0` 新增 `4` 个基于 Cranelift（`0.116.1`）的独立原生机器码目标，全程调用外部 `cc`/`clang` 次数为 `0`：

- **跨系统代码生成与零 `clang` 链接（`targets/native_aot/cranelift_codegen`）**：直接输出 Mach-O（`native-macos-arm64`、`aarch64-apple-darwin`、`0xfeedfacf`）、PE/COFF（`native-win-x64`、`x86_64-pc-windows-msvc`、`0x8664`）和 ELF64（`native-linux-x64`、`native-linux-arm64`、`0x7f454c46`）目标文件与可执行程序。在投毒 `cc`/`clang`/`gcc`/`c99` 的 `PATH` 隔离环境下通过验证：`64/64` 基准程序满足 `Native AOT == Wasm32 == RefEval`，`50` 模块原生编译耗时 `32.28 ms`（SLO `< 200 ms`，含 `100` 个函数、`152,400` 字节目标代码）。
- **NEON/AVX2 SIMD、C-ABI 导出与 DWARF v5 调试信息（`targets/native_aot/simd_ffi_debuginfo`）**：对 SoA `Table<T>` 循环实施自动向量化（并提供可选 `--release-llvm` 向量 IR 输出），在 `1,000,000` 行 SoA 基准中于 Apple Silicon 实测 `9.39x` 加速（标量 `15.351 ms` 对比 NEON SIMD `1.634 ms`，`max_abs_diff = 0.0`，SLO `>= 3.5x`）。支持导出 `.a`（`staticlib`）、`.dylib`（`cdylib`）与 `.h` 头文件并经 C11 宿主实盘链接执行，同时生成通过 `dwarfdump --verify`（`No errors.`）及 `lldb` `.vuro` 源码行断点的 DWARF v5 与 CodeView PDB 符号。
- **4 端差分一致性验证（`targets/native_aot/diff_fuzz_conformance`）**：在 `7.98 s` 内跨 `RefEval`、`Wasm32`、`C11`、`Native AOT` 执行 `10,000` 条随机泛型、异步状态机、SoA 与陷阱程序（`8,500` 条求值、`1,000` 条异步状态机、`500` 条陷阱、`1,500` 条 ASan/UBSan 轨迹、`12,406` 个 `--verify-ir` 函数），录得 `0` 偏差、`0` 未定义行为错误与 `0` 次原生 AOT `cc` 调用（另有独立随机种子 `500` 条 CLI 复测，同样为 `0` 偏差与 `0` 未定义行为错误）。

---

## 4. 生产级 `vuro.pm` 主权包注册中心与供应链安全

- **内容寻址注册服务与边缘适配器（`targets/vuro_pm/registry_server`）**：提供可自托管的 `vuro-pm-server` 以及 Cloudflare Workers/R2/D1 边缘适配器，托管不可变 BLAKE3/SHA-256 `.vpkg` 归档与稀疏 SemVer 索引；强制只撤回不覆盖（覆盖返回 HTTP `409`）、Levenshtein 仿冒名拦截（拦截 `3` 类攻击名称）、OIDC 与 Ed25519 发布者鉴权，以及 RFC 6962 Merkle 透明日志证明（绕过数 `0`）。
- **确定性 PubGrub 解析器与零 `postinstall` CLI（`targets/vuro_pm/cli_resolver_lockfile`）**：在 `11.985 ms` 内求解 `120` 包（`340` 条依赖边）菱形依赖图（SLO `< 80 ms`）并给出 `11` 步可读冲突解释；支持离线 `vuro vendor`、拒绝被篡改的 `.vpkg` 包体与未声明的 `effect(net/fs)` 权限提升，并从架构上禁止安装脚本（子进程派生 `0` 次；二进制符号审计确认导入进程派生符号为 `0`）。
- **供应链审计与官方种子包（`targets/vuro_pm/audit_sbom_seeds`）**：`vuro audit` 输出逐字节可复现的 `CycloneDX 1.5` 与 `SPDX 2.3` SBOM、传递式 `effect(...)` 能力图以及 Ed25519 签名安全通告校验。全部 `25/25` 个官方种子包（`vuro-json`、`vuro-http`、`vuro-sql`、`vuro-crypto`、`vuro-regex`、`vuro-csv`、`vuro-toml`、`vuro-simd-math` 及 `17` 个配套包）通过全链路发布、锁定安装、审计与 3 端一致验证（已签名 `25` 个、未签名 `0` 个、未验证 `0` 个）。

---

## 5. 跨文件 IDE `vuro-lsp` v2、`vuro-dap`、`vuro fmt` 与 `vuro doc`

- **跨文件语义语言服务器（`targets/ide_lsp2/vuro_lsp_v2`）**：零外部 Crate 依赖的 LSP `3.17` 服务，提供跨文件跳转定义、全局引用查找、工作区重命名（跨 `17` 文件重命名后构建破坏数为 `0`）、含推导类型与副作用的悬停提示、上下文补全、内联提示、语义高亮及一键快速修复（`E_LEASE_ACROSS_AWAIT`、`E_TRAIT_UNSATISFIED`、`E_IMPORT_CYCLE`、缺失导入）。在 `50` 文件工作区实盘 stdio JSON-RPC 压测下，P99 延迟分别为诊断 `0.078 ms`、悬停 `0.039 ms`、补全 `0.129 ms`（远低于 `25 ms` SLO），并在 `1,000` 次模糊增量编辑中实现 `0` 崩溃。
- **调试器、格式化器、文档生成器与编辑器插件（`targets/ide_lsp2/dap_fmt_doc_editors`）**：实盘 `vuro-dap` 支持断点、单步与 SoA `Table<T>` 变量查看（已通过与 `vuro-aot-ext` DWARF v5 目标文件联调认证，含 `5` 条行号项与 `0` 次 `cc` 调用）；规范化格式化器 `vuro fmt` 在 `69` 个 `.vuro` 文件上实现 `100%` 逐字节幂等；`vuro doc` 生成 HTML、Markdown 与 `search-index.json`（核验 `12` 条链接，断链 `0` 条）；VS Code（`.vsix`）、Zed 与 Neovim 插件清单均通过校验。

---

## 6. `v2.0.0` 正式版实测指标总表

| 核心支柱 | 实盘验证结果 | SLO 目标 | 验证门禁 |
| :--- | :--- | :--- | :--- |
| 形式化健全性与栈证书 | `0` 个 `sorry`、`leanchecker` 通过、`16` 节点 / `26` 边已认证 | `0` 个 `sorry`、标准公理 | `V2-PLT-01`、`V2-M-04` |
| 泛型与多态 SoA | `41` 正向（`RefEval == Wasm32 == C11`）、`20` 负向拦截、`0` 装箱 | `0` 虚表 / 堆装箱 | `V2-PLT-02` |
| 无栈 `async`/`await` | `500` 并发任务（`300` 取消）、`0` 泄漏、`0` 堆分配/轮询 | `0` 句柄泄漏 | `V2-PLT-03` |
| 多文件增量编译 | `50` 模块：冷编 `10.914 ms`、增量 P95 `2.745 ms`（`49` 缓存命中） | 冷编 `< 150 ms`、P95 `< 20 ms` | `V2-PLT-04` |
| 直出原生 AOT（4 目标） | `64/64` 一致、`50` 模块 `32.28 ms`、`0` 次 `cc`/`clang` 调用 | `< 200 ms`、`0` 次 `cc` 调用 | `V2-AOT-01` |
| 原生 SIMD、C-ABI 与 DWARF v5 | `9.39x` NEON 加速（`1,000,000` 行）、`.a`/`.dylib` 与 `dwarfdump` 通过 | `>= 3.5x` 加速 | `V2-AOT-02` |
| 4 端差分一致性 | `10,000` 轨迹（`7.98 s`）、`0` 偏差、`0` UB、`12,406` IR 函数 | `0` 偏差、`0` UB | `V2-AOT-03` |
| `vuro.pm` 与 PubGrub CLI | `120` 包求解 `11.985 ms`、`0` 子进程派生、`0` 安全绕过 | `< 80 ms`、`0` `postinstall` | `V2-PM-01`、`V2-PM-02` |
| SBOM 审计与种子包 | `25/25` 签名种子包、`0` 未签名、可复现 `CycloneDX 1.5` 与 `SPDX 2.3` | `25/25` 签名、`0` 未签名 | `V2-PM-03` |
| IDE `vuro-lsp` v2、DAP、`fmt`/`doc` | P99 诊断 `0.078 ms` / 补全 `0.129 ms`、`1,000` 模糊编辑 `0` 崩溃、`69` `fmt` 文件 | `< 25 ms` P99、`0` 崩溃 | `V2-LSP-01`、`V2-LSP-02` |

---

## 7. `v1.6.0` 向后兼容性与端到端复现

全部冻结的 `v1.6.0` 契约均保持逐字节兼容：`vuro_rt_v1`（`16` 字节对齐 Auto-SoA、`8` 字节代际 `Handle<T>`）、`VRB2`（`112` 字节头 + `52` 字节 `VEAT` 尾签）、`HitlSignedReceipt@0.3.0`（不可变 SHA-256，保持 `@0.2.0` 与 `@0.1.0` 共存及 `symmetric_mac_allowed = false`）、`VuroHostABI v2`（`24` 字节 `ReactorCompletion`）、全部 `9` 个原有 CLI 目标（`wasm`、`vrb`、`js`、`c`、`wgsl`、`glsl`、`ptx`、`node`、`check`）、原生 `.node` N-API v8 扩展，以及浏览器自举编译器 `vuro_web_compiler.wasm`。

全部 `11` 个 `v2.0.0` 活跃 Crate 已统一纳入根目录 Cargo 工作区（`0` 警告、`0` SPDX 违规、`0` 硬编码宿主路径）。执行以下命令即可端到端复现完整认证：

```bash
cargo test --workspace --release
bash verify/gates/V2-M-01.sh
bash verify/gates/V2-M-02.sh
bash verify/gates/V2-M-03.sh
bash verify/gates/V2-M-04.sh
```
