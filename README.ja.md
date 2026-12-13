# Vuro — ネイティブ・Wasm・WebGPU・CUDA 向け検証済みカーネル＆安全サンドボックス言語

> ### **Verify Upfront, Run Optimally.**（事前に検証し、最適に実行する。）
> 公式サイト：**[vurolang.com](https://vurolang.com)** · AI 向けリファレンス：**[`docs/llms.txt`](docs/llms.txt)**（`3,985 B`）

[English](README.md) · [简体中文](README.zh-CN.md) · **日本語**

[![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](LICENSE)
[![Compiler Ring-0: 0 External Crates](https://img.shields.io/badge/Compiler_Ring--0-0_External_Crates-informational.svg)](docs/open_seams/ring0_ring1_policy_v33.json)
[![Lean 4.34: 0 sorry](https://img.shields.io/badge/Lean_4.34-0_sorry_%C2%B7_78%2F78_b3elean-2ea44f.svg)](verify/waves/v3_3_stack_cert_report.md)
[![Diff Fuzz: 10,000/10,000 · 0 Mismatches](https://img.shields.io/badge/4--Way_Diff_Fuzz-10%2C000%2F10%2C000_%C2%B7_0_Mismatches-2ea44f.svg)](verify/gates/MIG-011.sh)
[![Mutation Kill: 20/20](https://img.shields.io/badge/Compiler_Mutation_Gate-20%2F20_(100%25)-2ea44f.svg)](verify/gates/PLT-030.sh)
[![llvm-cov: 90.74% Core / 87.47% Unified](https://img.shields.io/badge/llvm--cov-90.74%25_Core_%2F_87.47%25_Unified-2ea44f.svg)](verify/gates/MIG-011.sh)

> [!NOTE]
> **リリース訂正のお知らせ（`v1.4.0` / `v2.0.0`）**：過去のタグ `v1.4.0` および `v2.0.0` には本流パイプラインへ未接続のプロトタイプやプレースホルダーが含まれていました。Git 履歴は書き換えずに透明性を保ったまま、該当 9 件の旧プロトタイプを [`docs/RELEASE_ERRATUM_V14_V20.md`](docs/RELEASE_ERRATUM_V14_V20.md) に隔離・記録しています。本ドキュメントに掲載する数値はすべて、実ディスク上の統合 **`Vuro v1.5`（`b3ehive v3.3.0`）** コンパイラスタックで実測した値であり、`bash verify/repro_all_v33.sh` の 1 コマンドで手元の環境から再現できます。

---

## Vuro v1.5 の概要

**Vuro v1.5** は、Apache-2.0 ライセンスのオープンな **18 キーワード**静的コンパイル言語（`module`、`extern`、`struct`、`enum`、`fn`、`let`、`mut`、`inout`、`if`、`else`、`for`、`in`、`while`、`match`、`return`、`lease`、`effect`、`pre`）です。データ指向のホットカーネル、ゼロ GC のマルチテナント安全サンドボックス、および CPU/Wasm/GPU 横断の計算処理に特化しており、Node.js・Bun・標準ブラウザ・macOS/Linux/Windows・WebGPU・CUDA 上で特定ランタイムへのロックインなしに単体動作します。

**単一の `.vuro` ソース**から、外部クレート依存 `0` の Ring-0 統合コンパイラが線形境界検査・`lease(buf)` の非エイリアス制約・`SharedSlice<T>` のアトミック書き込み・推移的 `effect(pure)` を `15 ms` 未満で静的検査し、ネストされたフラット構造体を連続な **Auto-SoA** 列レイアウト（`Table<T>`）へ自動変換したうえで、次のターゲットへ出力します。

1. **ゼロ LLVM 純 Rust WebAssembly（`Tier C1`）**：`5 ms` 未満で `10 KB` 以下の `.wasm`・`.d.ts`・実行可能 `\0asm` `VRB2` エンベロープを生成。コンパイラ自体もホストインポート `0`・**`272.8 KiB`（gzip-9）** のブラウザ向け Wasm（`vuro_web_compiler.wasm`）としてセルフホスト可能です。
2. **ISO C11 ネイティブ実行ファイル＆ゼロ `node-gyp` N-API v8 `.node` アドオン（`Tier C2`）**：システム `cc -O3` の利用を明示しつつ、約 100 行のインライン N-API ヘッダで Python `gyp` や `node-addon-api` を不要化します。
3. **汎用 WebGPU `.wgsl`（`Ring-0`）**：ハードコードされたベンチマークテンプレートを一切持たず、任意の `@shader(workgroup = N)` Auto-SoA 変換および `workgroupBarrier()` ツリーリダクションを `0.1 ms` 未満で標準 WGSL へ変換します。
4. **汎用 CUDA `sm_86` `.ptx`（`Ring-0`、`nvcc` 不要）**：Auto-SoA カーネルと `shfl.sync.bfly.b32` ワープリダクションを PTX ISA 7.8 へ直接出力します。
5. **オプトイン型の Alive2 風翻訳検証（`--verify-ir` / `@verify(tv)`）**：実際の最適化前後 HIR を Lean 4.34（`bv_decide` および `Init` のみのリフレクティブ検証器）へ変換して等価性を証明し、検証対象外の `@fast_math` 浮動小数点や `effect(io)` 関数は正直に `SKIPPED` として報告します。

---

## 実測ベンチマークと検証レシート

以下の数値はすべて **Apple M3 Max（Darwin arm64、`rustc 1.99.1`、`node v22.14.0`、`bun 1.2.21`）** および **NVIDIA GeForce RTX 3090（`sm_86`、CUDA `13.0`）** 上で、ビット完全一致検証と `ABBA/BAAB` 交互計測（`N >= 16`）によって取得したものです。

### 1. Hero 1 — ブラウザ内コンパイラ（`274 KiB` gz）＆ `2.7 KB` ビット一致 Wasm（`MIG-012`）

10,000 Auto-SoA 粒子 × 64 ステップ + IEEE 802.3 CRC32（量子化 `0xfac3add9` / 生 160 KB `Float32Array` 列 `0x37da3f9c`、`16/16` 境界検査を静的除去、`N = 17` ABBA/BAAB）：

| 実装 | ランタイム | バイナリサイズ | コンパイル時間 | 中央値 (ms) | 95% 信頼区間 (ms) | CRC32 |
| :--- | :--- | ---: | ---: | ---: | :---: | :---: |
| **`vuro_native_c11_o3`** | ネイティブ arm64（`cc -O3`） | `33,736 B` | `87.8 ms` | **`1.531`** | `[1.519, 1.555]` | `0xfac3add9` |
| `rust_nostd_wasm_bun` | Bun 1.2.21 | `2,195 B`（`826 B` gz） | `176.8 ms`（LLVM） | `3.039` | `[2.935, 3.159]` | `0xfac3add9` |
| `rust_nostd_wasm_node` | Node v22.14.0 | `2,195 B`（`826 B` gz） | `176.8 ms`（LLVM） | `3.317` | `[3.248, 3.322]` | `0xfac3add9` |
| **`vuro_wasm_node`** | Node v22.14.0 | **`2,742 B`**（`1,405 B` gz） | **`4.88 ms`（ブラウザ Wasm 内）** | **`5.844`** | `[5.770, 5.952]` | `0xfac3add9` |
| **`vuro_wasm_bun`** | Bun 1.2.21 | **`2,742 B`**（`1,405 B` gz） | 同一 `.wasm` 再利用 | **`5.889`** | `[5.873, 5.960]` | `0xfac3add9` |
| `typedarray_soa_bun` | Bun 1.2.21（`Float32Array`） | JS ソース | JIT | `6.518` | `[6.358, 6.566]` | `0xfac3add9` |
| `typedarray_soa_node` | Node v22.14.0（`Float32Array`） | JS ソース | JIT | `10.495` | `[10.313, 10.765]` | `0xfac3add9` |

- ブラウザ用コンパイラ `vuro_web_compiler.wasm`：**`847,605 B`（生）/ `274.37 KiB`（gzip-9）**、ネイティブストリップ済み `vuro` CLI：**`931.5 KiB`**（`PLT-032`）。

### 2. Hero 2 — 隔離クラス別 100 サンドボックス比較＆ライブレッドチーム（`CIO-007`）

`N = 16` ABBA/BAAB の独立プロセス計測により、macOS カーネル `RUSAGE_INFO_V2` の `phys_footprint`（`/usr/bin/footprint` と誤差 `3%` 未満で突合）・RSS・VSZ を 100 並列テナントで実測。同一プロセス内隔離（Class A）と OS カーネルプロセス隔離（Class B）を明確に分離しています。

| 隔離クラス・対象（100 稼働テナント） | 脅威モデル | 中央値 (ms) | `phys_footprint` (MiB) | RSS (MiB) | 増分 (KiB/テナント) |
| :--- | :--- | ---: | ---: | ---: | ---: |
| **Class A · Vuro Tier S1**（`VirtualCage` + `vuroc` AOT） | 信頼できる `vuroc` で AOT コンパイルした非信頼 `.vuro` を Ring-0 `VirtualCage` へ隔離 | **`0.32`** | **`3.53`** | `7.66` | **`17.9`** |
| **Class A · Vuro Tier S2**（`wasmtime` AOT ノン JIT） | 非信頼サードパーティ `.vrb`（`\0asm`）を 100 個の `wasmtime::Store` へ隔離（`4 MiB` + 燃料上限） | **`14.74`** | **`12.28`** | `15.89` | **`106.5`** |
| Class A · Node v22（`100 worker_threads`） | 100 個の独立 V8 Isolate + OS スレッド | `232.23` | `897.47` | `890.94` | `9,086.4` |
| Class A · Bun 1.2（`100 worker_threads`） | 100 個の独立 JavaScriptCore Worker | `146.35` | `570.31` | `590.19` | `5,703.6` |
| Class A · Node v22（`100 vm.Context` 参考） | 単一 V8 Isolate 共有（Node 公式仕様上セキュリティ境界ではない） | `21.39` | `29.41` | `56.51` | `197.3` |
| **Class B · 100 Apple Seatbelt OS ワーカー** | 独立 OS プロセス（MMU + カーネル MAC による通信・書込遮断） | `91.90` | `120.27` | `164.02` | `1,231.6` |

- **ライブレッドチーム（脱出 `0/16`・全 `16/16` 遮断）**：10,000 階層 JSON ボム、`4 MiB` 超 OOM スプレー（隣接 `99/99` テナント正常稼働）、世代付き `Pool<T>` の UAF ハンドルリプレイ、無限ループ `!Terminate` 燃料プリエンプション、Seatbelt カーネル `EPERM` 通信/ファイル書込遮断。

### 3. Hero 3 & 4 — ゼロ `node-gyp` 1 ファイル 4 ターゲット＆純 `.vuro` 5 大 OSS ホットスポット（`CIO-008`、`MIG-014`）

- **Hero 3（`particles_4target.vuro`）**：単一ファイルからネイティブ arm64（`34 KB`）・ゼロ `node-gyp` `.node`（`52 KB`）・ゼロ LLVM Wasm（`4,840 B`、`95 µs`）・WebGPU WGSL（`2,380 B`、`264 µs`）を生成し、`0x41f7cccd` で完全一致。
- **Hero 4（外部 `extern` 0 件の純 `.vuro` カーネル 5 種、64 KB ゼロコピー `.node` 対 TypedArray Node v22）**：
  - **RFC 5322/MIME ＆ ゼロ XSS HTML メールサニタイザ**（`15/15` XSS ベクタ残留ゼロ）：Node 比 **`2.66x`**（`129.26 µs` 対 `343.45 µs`、`rustc -O3` の `125.69 µs` と同等）。
  - **NDJSON/CSV 列フィルタ**：**`2.66x`** / **CommonMark フェンススキャナ**：**`3.29x`** / **2D 空間ハッシュ ECS**：ゼロコピー **`2.30x`**（JS オブジェクト化ありは `0.65x` と明示） / **UTF-8 + CRC32 ログフィルタ**：**`1.67x`**（256 B 小サイズ域では FFI 境界コストにより `0.48x–1.27x` となる点も開示）。
- **`vuro profile` + MIT `oxc_parser 0.162.0` `vuro adapt`（`MIG-014`）**：実 V8 `--cpu-prof` からホットスポットを抽出し、型付き TS 関数のみを `.vuro` 化（`eval`/`Proxy`/DOM は `SKIP_DYNAMIC_JS` として誠実に除外）、64 KB `countDelimiter` で **`21.93x`** を実測。

### 4. Hero 5 — `15 ms` 未満の静的検出・`4 KB` 未満 `llms.txt`・`VuroEval-50`（`MIG-013`）

- **`docs/llms.txt`**：`3,985 B`（`4,096 B` 以下）、全 18 キーワード・反デカルト 4 法則・ライブコンパイル済みサンプル 3 件を収録。
- **Hero 5**：線形境界外アクセス（`i + 1 <= len`）、`lease(buf)` 内の破壊的変更/デタッチ、`SharedSlice<T>` 非アトミック書き込み、3 段推移的 `effect(pure)` I/O 漏れを `0.045–0.158 ms` で静的検出し、Node v22 TS 対照では 4 種すべて静的素通しとなることを実証。
- **`VuroEval-50`**：Vuro **`50/50`**（`RefEval == Wasm32`、平均 `.wasm` `1,238 B`）・TypeScript **`50/50`**・Rust **`50/50`** のリファレンス検証を通過。外部 LLM 4 モデルのライブ API 計測は API キー未設定のため **`PENDING_API_KEYS`** として正直に記録（スコアの捏造なし）。

### 5. 汎用 GPU バックエンド — Apple M3 Max Metal（`GPU-005`）＆ NVIDIA RTX 3090（`GPU-006`）

- **Apple M3 Max Metal（`wgpu` WGSL）**：**`33/33`** `WGSL == RefEval`（`431,977` 要素・不一致 `0`）。100 万要素 7 列 Auto-SoA 粒子で **`395.7 GB/s`**（手書き WGSL 比 **`0.993x`**、`0.138 ms` 対 `0.139 ms`）。
- **NVIDIA GeForce RTX 3090（`sm_86` PTX、`nvcc` 不使用）**：**`13/13`** `PTX == RefEval`（`33,242` 要素・不一致 `0`）。1,677 万要素 ABBA/BAAB 対 `nvcc -O3` で Auto-SoA 粒子 **`833.6 GB/s`（CUDA C++ 比 `99.8%`）**、AXPY **`829.6 GB/s`（`100.0%`）**、`shfl.sync.bfly.b32` `reduce_sum` **`708.5 GB/s`（`100.5%`）** を達成し、PCIe H2D+D2H 損益分岐ステップも [`rtx3090_verified_receipt.json`](targets/parallel_gpu/ptx_general_roofline/rtx3090_verified_receipt.json) に開示しています。

### 6. 形式検証と厳格カバレッジ（`PLT-027`、`PLT-030`、`MIG-011`）

- **Lean 4.34（`sorry` 0 件・標準公理のみ）**：[`AntiCartesianV15.lean`](formal/V15Specs/AntiCartesianV15.lean)（反デカルト 4 法則）、[`VerifyIrV15.lean`](formal/V15Specs/VerifyIrV15.lean)（ランダムファジングでは見逃す $1/2^{32}$ 単一点誤コンパイルを `--verify-ir` で反証）、および `b3elean` **`78/78`** 認定スタック（[レポート](verify/waves/v3_3_stack_cert_report.md)）。
- **コンパイラミューテーション検出力**：HIR・Wasm32・C11・WGSL に注入した実バグ **`20/20`（`100%`）** を検出。
- **4 経路別プロセス差分ファジング＆カバレッジ**：ユニーク **`10,000/10,000`** プログラム不一致 `0` + **`10,000,000`** 回構造認識ファジングパニック `0` + 実 `llvm-cov` 行カバレッジ **`90.74%`**（コア）/ **`87.47%`**（統合 4 クレート合計）。

---

## 現時点で Vuro が不得手な領域（事前開示）

以下の用途では Vuro v1.5 への移行を**推奨しません**（[詳細一覧](targets/migrate/hero1_vurolang_playground/WHERE_VURO_LOSES.md)）。

| ワークロード | Vuro v1.5 が劣る理由 | 推奨ツール |
| :--- | :--- | :--- |
| **`1 KB` 未満の FFI 呼び出し・小規模処理** | JS ↔ N-API / Wasm の境界コストが計算時間を上回る | JavaScript / TypeScript のまま維持 |
| **動的 JS / DOM / React Web アプリ全体** | 動的プロトタイプ、`eval`、`Proxy`、JSX、GC オブジェクトグラフを持たない | TypeScript / React / Svelte |
| **大規模な `crates.io` / `npm` 依存アプリ** | 最小構成の Ring-0 標準ライブラリのみ提供 | Rust / Node.js / Go |
| **オフライン LLVM SIMD 最適化の限界性能** | ゼロ LLVM ブラウザ Wasm は `5 ms` 未満の即時コンパイルを優先 | ストリップ済み `no_std` Rust または `vuro build --target native --opt O3` |
| **Tensor Core GEMM / FlashAttention / 3D タイルステンシル** | `wmma`/`mma.sync`・非同期 TMA・自動タイル探索を持たない | Triton / CUDA C++ / CUTLASS |
| **任意の再帰ヒープグラフ・複雑なロックフリー並行処理** | `Table<T>` 内での再帰型を禁止（`Pool<T>` + `Handle<T>` を使用） | Rust / C++20 |

---

## 再現手順

```bash
# 1. Hero 1 ブラウザコンパイラ（<1.5 MiB）・公平ベンチマーク・改ざん検出 Linter を一括再現
bash verify/repro_all_v33.sh

# 2. ネイティブ Vuro v1.5 CLI（931.5 KiB）を実行
./platform/vuro_cli_web_compiler/target/release/vuro check --json targets/migrate/hero1_vurolang_playground/particles_10k.vuro
./platform/vuro_cli_web_compiler/target/release/vuro build targets/migrate/hero1_vurolang_playground/particles_10k.vuro --target wasm -o /tmp/particles.wasm

# 3. Wave A/B/C 全ゲートと 78/78 b3elean スタック認定を検証
bash verify/gates/M-017.sh
```

ライセンスは **[Apache-2.0](LICENSE)** です（Ring-0・Ring-1 ともに GPL/AGPL/LGPL 依存 `0` 件）。
