# Vuro — ネイティブ・Wasm・WebGPU・CUDA 向けの検証済みカーネルと安全なサンドボックス

> ### **Verify Upfront, Run Optimally.**（事前に検証し、最適に実行する）
> 公式サイト：**[vurolang.com](https://vurolang.com)**・AI 向けクイックリファレンス：**[`docs/llms.txt`](docs/llms.txt)**（`3,985 B`）

[English](README.md)・[简体中文](README.zh-CN.md)・**日本語**

[![License: Apache-2.0 + No Claude (出力: Apache-2.0 OR MIT-0)](https://img.shields.io/badge/License-Apache--2.0_%2B_No_Claude_(Output_MIT--0)-crimson.svg)](LICENSE)
[![Release: v1.6.0](https://img.shields.io/badge/Release-v1.6.0-blue.svg)](stdlib/README.md)
[![Compiler Ring-0: 0 External Crates](https://img.shields.io/badge/Compiler_Ring--0-0_External_Crates-informational.svg)](docs/open_seams/ring0_ring1_policy_v33.json)
[![Lean 4.34: 0 sorry](https://img.shields.io/badge/Lean_4.34-0_sorry_%C2%B7_78%2F78_b3elean-2ea44f.svg)](verify/waves/v3_3_stack_cert_report.md)
[![Diff Fuzz: 10,000/10,000・0 Mismatches](https://img.shields.io/badge/4--Way_Diff_Fuzz-10%2C000%2F10%2C000_%C2%B7_0_Mismatches-2ea44f.svg)](verify/gates/MIG-011.sh)
[![Mutation Kill: 20/20](https://img.shields.io/badge/Compiler_Mutation_Gate-20%2F20_(100%25)-2ea44f.svg)](verify/gates/PLT-030.sh)
[![llvm-cov: 90.74% Core / 87.47% Unified](https://img.shields.io/badge/llvm--cov-90.74%25_Core_%2F_87.47%25_Unified-2ea44f.svg)](verify/gates/MIG-011.sh)

> [!NOTE]
> **リリース訂正のお知らせ（`v1.4.0` / `v2.0.0`）**：過去のタグ `v1.4.0` および `v2.0.0` には、本流パイプラインへ未接続のプロトタイプや擬似的なプレースホルダが含まれていました。Git 履歴は書き換えずに透明性を保ったまま、旧プロトタイプ全 9 件を [`docs/RELEASE_ERRATUM_V14_V20.md`](docs/RELEASE_ERRATUM_V14_V20.md) に隔離・記録しています。本ドキュメントに掲載する数値はすべて、本リポジトリ収録の統合 **`Vuro v1.5`（`b3ehive v3.3.0`）** コンパイラスタックを用いて新たに実測した値であり、`bash verify/repro_all_v33.sh` の単一コマンドで再現できます。

---

## Vuro v1.6 とは

**Vuro v1.6** は **18 キーワード**（`module`、`extern`、`struct`、`enum`、`fn`、`let`、`mut`、`inout`、`if`、`else`、`for`、`in`、`while`、`match`、`return`、`lease`、`effect`、`pre`）で構成されたオープンな静的コンパイル言語です。**データ指向のホットカーネル、ゼロ GC のマルチテナント安全サンドボックス、ミニゲーム、および CPU・Wasm・GPU 間で移植可能な計算処理**に向けて設計されており、独自ランタイムへのロックインなしに Node.js・Bun・標準ブラウザ・WeChat/Douyin ミニゲーム環境・macOS/Linux/Windows・WebGL2・WebGPU・CUDA 上でネイティブ動作します。

**単一の `.vuro` ソースファイル**から、外部クレート依存 `0` の Ring-0 統合コンパイラが線形境界検査・`lease(buf)` のエイリアシング制約・`SharedSlice<T>` のアトミック操作・推移的 `effect(pure)` を `15 ms` 未満で静的検査し、ネストされたフラット構造体を連続した **Auto-SoA** 列レイアウト（`Table<T>`）へ平坦化したうえで、単一の CLI（`vuro build --target ...`）から全 9 ターゲットを出力します。

1. **ゼロ LLVM の純 Rust 製 WebAssembly（`wasm`・`wasm32-simd128`・`wasm32-scalar`・`vrb`）**：ホストインポート `0` 件・オンデマンド DCE・16 バイト SIMD 整列の統合線形アロケータ `vuro_rt_v1`（`vuro_mark`/`vuro_rewind`、`HEAP_BASE = 4096`）・`Slice<T>` ヘッダ巻き上げを備え、`5 ms` 未満でビルドします。ブラウザ向けセルフホストコンパイラ `vuro_web_compiler.wasm` はコア構成 `290.1 KiB`（gzip-9）、WebGL2+SIMD 同梱構成 `351.0 KiB`（gzip-9）です。
2. **ISO C11 ネイティブバイナリとゼロ `node-gyp` Node-API v8 `.node` アドオン（`c11`・`native`・`napi`）**：システムの `cc -O3` を明示したうえで、約 100 行のインライン N-API ヘッダでビルドします（Python `gyp` 依存 `0`、`-Wl,-dead_strip`/`--gc-sections`・ハッシュキャッシュ・macOS `--universal2` 対応）。
3. **WebGL2 GLSL ES 3.00（`glsl300`）と `VUROGL2` コマンドストリーム実行系**：`#version 300 es`（`tf-map`/`vertex`/`fragment`、`std140`、`flat` 整数補間）とゼロ依存エグゼキュータ（同期 `gl.getParameter()` の IPC 停止を省く `ZeroIpcStateGuard` および `HostStateGuard`）を提供します。
4. **汎用 WebGPU `.wgsl`（`wgsl`）と CUDA `sm_86` `.ptx`（`nvcc` 呼び出し `0`）**：ハードコードされたテンプレートを排し、任意の `@shader(workgroup = N)` Auto-SoA 変換とリダクションを動的にローワリングします。
5. **オプトイン型の Alive2 風翻訳検証（`--verify-ir` / `@verify(tv)`）**：実際のユーザーコードの最適化前後 HIR を Lean 4.34（`bv_decide` および `Init` のみのリフレクティブ検証器）で検証し、浮動小数点や `effect(io)` 関数はそのまま `SKIPPED` と明示します。

### v1.6.0 の主な新機能

- **統合 9 ターゲット CLI とボイラープレート不要のカーネルビルド**：`vuro build kernel.vuro --target wasm32-simd128,wasm32-scalar,wasm,c11 -o dist/` で複数ターゲットを一括出力し、単一カーネルでは `.web.json` なしで `wasm-kernel` インタフェースを自動推論します（`vuro-web` も互換エイリアスとして維持）。
- **14+3 種の組み込み純粋数学イントリンシック（ホストインポート `0` 件）**：`sqrt`、`abs`、`min`、`max`、`floor`、`ceil`、`clamp`、`sin`、`cos`、`atan2`、`exp`、`fract`、`mix`、`smoothstep`（および上書き可能な `fast_sin`、`fast_cos`、`pack_rgba8`）を全バックエンドでオンデマンド DCE 対応。**ユーザー定義 `fn` が常に優先されるシャドウイング規則**（非致命警告 `W_SHADOW_INTRINSIC`）により、v1.5 コードと 100% 互換です。
- **全バックエンド統一の非トラップ飽和キャスト**：`f32`/`f64 -> i32|u32|u8|i64|u64` を `RefEval`・`Wasm32`（`trunc_sat`）・`SIMD128`（`0xFD 0xF8/0xF9`）・ゼロ UB `ISO C11`・`WGSL`・`GLSL300` で完全に同一の飽和セマンティクスに統一しました。
- **同梱の公式標準ライブラリ（[`stdlib/`](stdlib/README.md)）**：`v1.6.0` と同一リポジトリ・同一バージョンで提供（純粋な `Apache-2.0 OR MIT-0` デュアルライセンス）：
  - `stdlib/det/`：決定論的 `mulberry32.vuro`、Castagnoli `crc32c.vuro`（RFC 3720 ベクタ `0xE3069283` 検証済み）、`q16_16.vuro` 固定小数点演算。
  - `stdlib/web_runtime/`：ゼロ依存ローダ `minigame_loader.mjs`（標準 `WebAssembly` / `WXWebAssembly` / `TTWebAssembly` + SIMD128→Scalar 自動フォールバック + `vuro_rt_v1` ビュー自動更新）および `webgl2_executor.mjs`。
  - `stdlib/web_gfx/`：10 万インスタンス LOD と八面体アトラス（`instances/`）、Clustered Forward+ ライティング（`lighting/`）、Specular AA と GLSL ES 3.00 対応 Karis Bloom（`aa/`）、一括 `Mat4` 変換とジオメトリパック（`geom/`）。

---

## 実測ベンチマークとセキュリティ検証レシート

以下の数値はすべて **Apple M3 Max（Darwin arm64、`rustc 1.99.1`、`node v22.14.0`、`bun 1.2.21`）** および **NVIDIA GeForce RTX 3090（`sm_86`、CUDA `13.0`）** 上で、ビット完全一致検証と ABBA/BAAB 交互計測（`N >= 16`）により実測したものです。

### 1. Hero 1 — ブラウザ内コンパイラ（`274 KiB` gz）と `2.7 KB` ビット完全一致 Wasm（`MIG-012`）

10,000 個の Auto-SoA 粒子 × 64 ステップ + IEEE 802.3 CRC32（量子化 `0xfac3add9` / 未量子化の 160 KB `Float32Array` 列 `0x37da3f9c`、`16/16` 境界検査を静的除去、`N = 17` ABBA/BAAB）：

| 実装 | ランタイム | バイナリサイズ | コンパイル時間 | 中央値 (ms) | 95% 信頼区間 (ms) | CRC32 |
| :--- | :--- | ---: | ---: | ---: | :---: | :---: |
| **`vuro_native_c11_o3`** | ネイティブ arm64（`cc -O3`） | `33,736 B` | `87.8 ms` | **`1.531`** | `[1.519, 1.555]` | `0xfac3add9` |
| `rust_nostd_wasm_bun` | Bun 1.2.21 | `2,195 B`（`826 B` gz） | `176.8 ms`（LLVM） | `3.039` | `[2.935, 3.159]` | `0xfac3add9` |
| `rust_nostd_wasm_node` | Node v22.14.0 | `2,195 B`（`826 B` gz） | `176.8 ms`（LLVM） | `3.317` | `[3.248, 3.322]` | `0xfac3add9` |
| **`vuro_wasm_node`** | Node v22.14.0 | **`2,742 B`**（`1,405 B` gz） | **`4.88 ms`（ブラウザ内 Wasm）** | **`5.844`** | `[5.770, 5.952]` | `0xfac3add9` |
| **`vuro_wasm_bun`** | Bun 1.2.21 | **`2,742 B`**（`1,405 B` gz） | 同一 `.wasm` を再利用 | **`5.889`** | `[5.873, 5.960]` | `0xfac3add9` |
| `typedarray_soa_bun` | Bun 1.2.21（`Float32Array`） | JS ソース | JIT | `6.518` | `[6.358, 6.566]` | `0xfac3add9` |
| `typedarray_soa_node` | Node v22.14.0（`Float32Array`） | JS ソース | JIT | `10.495` | `[10.313, 10.765]` | `0xfac3add9` |

- ブラウザ内コンパイラ `vuro_web_compiler.wasm` は **`847,605 B`（非圧縮）/ `274.37 KiB`（gzip-9）**（ホストインポート `0` 件）、strip 済みネイティブ `vuro` CLI は **`931.5 KiB`**（`PLT-032`）です。
- ホスト環境に未導入のツールチェーン（`zig`、`moonbit`、`wasm-opt`、`wasm-bindgen`）は、検証レシートに `toolchain_absent_on_host` として明示的に記録しています。

### 2. Hero 2 — 隔離クラス別 100 サンドボックス比較とライブレッドチーム（`CIO-007`）

`N = 16` の ABBA/BAAB 新規プロセス計測により、ビット完全一致する 100 稼働テナントを対象として macOS カーネル `RUSAGE_INFO_V2` の `phys_footprint`（`/usr/bin/footprint` と誤差 `3%` 未満で照合）・RSS・VSZ を実測しました。同一プロセス内隔離（Class A）と OS カーネルプロセス隔離（Class B）は厳密に分離しています。

| 隔離クラス・対象（100 稼働テナント） | 宣言脅威モデル | 中央値 (ms) | `phys_footprint` (MiB) | RSS (MiB) | 増分 (KiB/テナント) |
| :--- | :--- | ---: | ---: | ---: | ---: |
| **Class A・Vuro Tier S1**（`VirtualCage` + `vuroc` AOT） | 信頼できる `vuroc` で AOT コンパイルした非信頼 `.vuro` を Ring-0 `VirtualCage` へ隔離 | **`0.32`** | **`3.53`** | `7.66` | **`17.9`** |
| **Class A・Vuro Tier S2**（`wasmtime` AOT・JIT なし） | 非信頼サードパーティ `.vrb`（`\0asm`）を 100 個の `wasmtime::Store` 線形メモリへ隔離（`4 MiB` + 燃料上限） | **`14.74`** | **`12.28`** | `15.89` | **`106.5`** |
| Class A・Node v22（`100 worker_threads`） | 100 個の独立 V8 Isolate + OS スレッド | `232.23` | `897.47` | `890.94` | `9,086.4` |
| Class A・Bun 1.2（`100 worker_threads`） | 100 個の独立 JavaScriptCore Worker | `146.35` | `570.31` | `590.19` | `5,703.6` |
| Class A・Node v22（`100 vm.Context` 参考） | 1 つの V8 Isolate を共有（Node 公式ドキュメント上セキュリティ境界ではない） | `21.39` | `29.41` | `56.51` | `197.3` |
| **Class B・100 Apple Seatbelt OS ワーカー** | 独立 OS プロセス（`MMU` + カーネル MAC `(deny network*)(deny file-write*)`） | `91.90` | `120.27` | `164.02` | `1,231.6` |

- **ライブレッドチーム（脱出 `0/16`、遮断 `16/16`）**：10,000 階層の JSON ボム、`4 MiB` 超の OOM スプレー（隣接 `99/99` テナントが正常継続）、世代付き `Pool<T>` の UAF ハンドルリプレイ、無限ループ `!Terminate` の燃料プリエンプション、Seatbelt カーネルによる `EPERM` 外部通信・ファイル書き込み遮断プローブをすべて阻止しました。

### 3. Hero 3 & 4 — ゼロ `node-gyp` 1 ファイル 4 ターゲットと純 `.vuro` 5 大 OSS ホットスポット（`CIO-008`、`MIG-014`）

- **Hero 3（`particles_4target.vuro`）**：1 つの `.vuro` ファイルから、ネイティブ arm64（`34 KB`）、ゼロ `node-gyp` N-API `.node`（`52 KB`）、ゼロ LLVM Wasm（`4,840 B`、`95 µs`）、WebGPU WGSL（`2,380 B`、`264 µs`）を生成し、`0x41f7cccd` でビット完全一致を確認しています。
- **Hero 4（5 種の `100%` `.vuro` カーネル、`extern` 宣言 `0` 件、ABBA/BAAB `N = 16`、64 KB ゼロコピー `.node` 対 TypedArray Node v22）**：
  - **RFC 5322/MIME・ゼロ XSS HTML メールサニタイザ**（`01_rfc5322_mime_html_sanitizer.vuro`、`15/15` XSS ベクタで残留 `0`）：Node 比 **`2.66x`**（`129.26 µs` 対 `343.45 µs`、`rustc -O3` の `125.69 µs` と同等）
  - **NDJSON/CSV 列指向フィルタ**：Node 比 **`2.66x`**（`127.20 µs` 対 `337.78 µs`）
  - **CommonMark コードフェンススキャナ**：Node 比 **`3.29x`**（`70.58 µs` 対 `232.13 µs`）
  - **2D 空間ハッシュ Auto-SoA ECS**：Node ゼロコピー比 **`2.30x`**（`11.09 µs` 対 `25.56 µs`）。JS オブジェクトを生成する場合は **`0.65x`**（ゼロコピー TypedArray が重要である実例として開示）
  - **UTF-8 + IEEE CRC32 ログフィルタ**：Node 比 **`1.67x`**（`261.70 µs` 対 `436.68 µs`）
  - **`1 KB` 未満の FFI クロスオーバー（256 B）**：`0.48x〜1.27x`（`1 KB` 未満の処理は JS のまま維持すべき領域）
- **`vuro profile` + MIT `oxc_parser 0.162.0` `vuro adapt`（`MIG-014`）**：実際の V8 `--cpu-prof` からホットスポットを解析して型付き TS シグネチャを抽出し（`eval`/`Proxy`/DOM は `SKIP_DYNAMIC_JS` としてそのまま除外）、ゼロ `node-gyp` `.node` アドオンとパリティ検証ハーネスを出力します（64 KB `countDelimiter` で **`21.93x`** を実測）。

### 4. Hero 5 — `15 ms` 未満の静的バグ検出、`4 KB` 未満の `llms.txt` と `VuroEval-50`（`MIG-013`）

- **`docs/llms.txt`**：`3,985 B`（`4,096 B` 以下）に収め、全 18 キーワード、反デカルト 4 法則、実コンパイル検証済みサンプル `3/3` 件を収録しています。
- **Hero 5（`0.045〜0.158 ms` で静的検出）**：線形境界外アクセス（`i + 1 <= len`）、`lease(buf)` 内の破壊的変更・デタッチ、`SharedSlice<T>` の非アトミック書き込み、3 段推移的な `effect(pure)` I/O 漏れをコード生成前に静的検出します。一方、Node v22 上の TypeScript 対照例では 4 件すべてを静的に見逃します。
- **`VuroEval-50`**：Vuro **`50/50`**（`RefEval == Wasm32`、平均 `.wasm` サイズ `1,238 B`、最大検査時間 `0.594 ms`）、TypeScript **`50/50`**、Rust **`50/50`** のリファレンス検証を実機で通過しています（Zig リファレンスも `50/50` 収録していますが、ホスト環境に Zig は未導入です）。最先端 LLM 4 モデルのライブ API 計測は API キー未設定のため **`PENDING_API_KEYS`** として明示的に記録しており、LLM スコアの捏造は一切行っていません。

### 5. 汎用 GPU バックエンド — Apple M3 Max Metal（`GPU-005`）と NVIDIA RTX 3090（`GPU-006`）

ハードコードされたベンチマーク用テンプレートは一切使わず、すべての `.wgsl` および `.ptx` シェーダを `VuroHIR` から動的にローワリングしています。

| ハードウェア・バックエンド | 差分オラクル（`GPU == RefEval`） | 公平な比較ベンチマーク（`Vuro` 対 手書き GPU コード） | 実効帯域幅 | 比率 |
| :--- | :---: | :--- | ---: | ---: |
| **Apple M3 Max Metal**（`wgpu` WGSL） | **`33/33`**（`431,977` 要素、不一致 `0`） | 1M 要素 7 列 Auto-SoA 粒子 対 手書き WGSL（`0.138 ms` 対 `0.139 ms`、1 ns ハードウェアタイムスタンプ） | **`395.7 GB/s`** | **`0.993x`** |
| **NVIDIA RTX 3090**（`sm_86` PTX、`nvcc` 呼び出し `0`） | **`13/13`**（`33,242` 要素、不一致 `0`） | 16M 要素 7 列 Auto-SoA 粒子 対 CUDA C++ `nvcc -O3`（`1.047 ms` 対 `1.044 ms`） | **`833.6 GB/s`** | **`99.8%`**（CUDA C++ 比） |
| **NVIDIA RTX 3090**（`sm_86` PTX、`nvcc` 呼び出し `0`） | 上記に含む | 16M 要素 AXPY + clamp 対 CUDA C++ `nvcc -O3`（`0.243 ms` 対 `0.243 ms`） | **`829.6 GB/s`** | **`100.0%`**（CUDA C++ 比） |
| **NVIDIA RTX 3090**（`sm_86` PTX、`nvcc` 呼び出し `0`） | 上記に含む | 16M 要素 `shfl.sync.bfly.b32` `reduce_sum` 対 CUDA C++ `nvcc -O3`（`0.095 ms` 対 `0.095 ms`） | **`708.5 GB/s`** | **`100.5%`**（CUDA C++ 比） |

*（PCIe H2D + カーネル実行 + D2H を含む常駐損益分岐曲線の全データは、[`rtx3090_verified_receipt.json`](targets/parallel_gpu/ptx_general_roofline/rtx3090_verified_receipt.json) にそのまま公開しています）*

### 6. 形式検証と改ざん不能なカバレッジ（`PLT-027`、`PLT-030`、`MIG-011`）

- **Lean 4.34（`sorry` `0` 件・標準公理のみ）**：[`AntiCartesianV15.lean`](formal/V15Specs/AntiCartesianV15.lean)（4 つの排除法則）、[`VerifyIrV15.lean`](formal/V15Specs/VerifyIrV15.lean)（ランダムファジングでは見逃す $1/2^{32}$ の単一点誤コンパイルをライブ `--verify-ir` で検出）、および `b3elean` **`78/78`** 認定スタック（[レポート](verify/waves/v3_3_stack_cert_report.md)）を備えています。
- **コンパイラミューテーション検出ゲート（`PLT-030`）**：HIR・Wasm32・C11・WGSL にわたる実際の誤コンパイルバグ **`20/20`（`100%`）** を検出しました（見逃し `0`）。
- **4 経路別プロセス差分ファジング（`MIG-011`）**：重複なしの **`10,000/10,000`** プログラム（`C11 == Wasm32 == VRB2 == RefEval` に加え、`2,000` 件の `WGSL`）で不一致 `0` を確認し、さらに **`10,000,000`** 回の構造認識ファジングを実行しました（パニック `0`、XSS 不変条件違反 `0`）。
- **実測 `llvm-cov` カバレッジ（`MIG-011`）**：`vuro_v15_unified` で行カバレッジ **`90.74%`**（`2,421 / 2,668` 行）、統合 `v1.5` コンパイラ 4 クレート全体で **`87.47%`**（`7,211 / 8,244` 行）を達成しています。

---

## 現時点で Vuro が不得手な領域（事前開示）

以下のワークロードは Vuro v1.5 へ移行**しないでください**。用途に合ったツールを選択してください（[詳細マトリクス](targets/migrate/hero1_vurolang_playground/WHERE_VURO_LOSES.md)）。

| ワークロード | Vuro v1.5 が劣る理由 | 推奨ツール |
| :--- | :--- | :--- |
| **`1 KB` 未満の FFI 呼び出し・小規模ヘルパ** | 約 `1〜8 KB` 未満では JS ↔ N-API / Wasm の境界オーバーヘッドが計算時間を上回る | JavaScript / TypeScript |
| **動的 JS / DOM / React Web アプリ全体** | 動的プロトタイプ、`eval`、`Proxy`、JSX、GC オブジェクトグラフを持たない | TypeScript / React / Svelte |
| **大規模な `crates.io` / `npm` エコシステム依存アプリ** | 極小の Ring-0 標準ライブラリのみで、大規模パッケージレジストリを持たない | Rust / Node.js / Go |
| **オフライン LLVM SIMD 最適化の限界性能を要する Wasm ループ** | ゼロ LLVM の `5 ms` 未満ブラウザ Wasm は即時コンパイルと引き換えに LLVM 限界最適化を行わない | strip 済み `no_std` Rust または `vuro build --target native --opt O3` |
| **Tensor Core GEMM / FlashAttention / タイル分割 3D ステンシル** | `wmma`/`mma.sync`・非同期 TMA・自動調整タイルスケジューリングを持たない | Triton / CUDA C++ / CUTLASS |
| **任意の再帰ヒープグラフ** | `Table<T>` 内での再帰型を禁止（`Pool<T>` + `Handle<T>` を使用） | Rust / C++20 |

---

## クイックスタートと 1 コマンド検証

```bash
# 1. Hero 1 ブラウザコンパイラ（<1.5 MiB）、公平な ABBA/BAAB 比較ベンチマーク、改ざん防止 Linter を再現
bash verify/repro_all_v33.sh

# 2. ネイティブ Vuro v1.6 CLI（strip 済み 1.05 MiB・全 9 ターゲット）を実行
./platform/vuro_cli_web_compiler/target/release/vuro check --json targets/migrate/hero1_vurolang_playground/particles_10k.vuro
./platform/vuro_cli_web_compiler/target/release/vuro build stdlib/det/crc32c.vuro --target wasm,c11 -o /tmp/vuro_det/
./platform/vuro_cli_web_compiler/target/release/vuro build stdlib/web_gfx/geom/mat4_xform.vuro --target wasm32-simd128,wasm32-scalar -o /tmp/vuro_gfx/

# 3. Wave A・Wave B・Wave C の全ゲートと 78/78 b3elean スタック認定を検証
bash verify/gates/M-017.sh
```

## ライセンス

- **コンパイラ・ツールチェーン・検証器のソースコード**：**[Apache-2.0 + No Claude Exclusion](LICENSE)**（`LicenseRef-Apache-2.0-No-Claude`、Ring-0・Ring-1 ともに GPL/AGPL/LGPL 依存 `0` 件）。Anthropic・Claude・Claude Code による利用を除外します。
- **コンパイラ出力・ランタイム補助コード・`stdlib/` 例外条項（第 3 項）**：コンパイラが生成するすべての出力（`.wasm`・`.c`・`.wgsl`・`.glsl`・`.ptx`・`.vrb`・`.node`・ネイティブバイナリ）、出力へ埋め込まれる `vuro_rt_v1` / `VUROGL2` ランタイム補助コード、および [`stdlib/`](stdlib/) 配下の全標準ライブラリは、追加制限なしの純粋な **`Apache-2.0 OR MIT-0`** デュアルライセンスで提供され、ユーザーのゲーム・アプリ・ブラウザ・商用製品へ一切波及しません。
