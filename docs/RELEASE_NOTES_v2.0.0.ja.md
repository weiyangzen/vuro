<!-- SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception -->
# Vuro v2.0.0 正式版リリースノート

[English](RELEASE_NOTES_v2.0.0.md)・[简体中文](RELEASE_NOTES_v2.0.0.zh-CN.md)・**日本語**

- **リリース**：`Vuro v2.0.0`（オープンソース言語・ツールチェーン正式版）
- **ライセンス**：`Apache-2.0 WITH LLVM-exception`（統合ルート Cargo ワークスペース内のアクティブ `11` クレート全体で GPL/AGPL/LGPL 依存は `0` 件）
- **後方互換性**：`Vuro v1.6.0` と `100%` の後方互換性を維持（`vuro_rt_v1`・`VRB2`・`HitlSignedReceipt@0.3.0`・`VuroHostABI v2` および凍結済み CLI 全 `9` ターゲット）
- **形式検証**：Lean `4.34.0` 定理 `Vuro2Sound.vuro2_monomorph_async_sound`（`sorry` `0` 件、`leanchecker` 通過）および `b3elean` 証明書 `formal/V20StackCert.lean`（`16` ノード・`26` エッジ・`sorry` `0` 件）
- **実測環境**：Apple Silicon（`Darwin arm64`）、`rustc 1.99.1`、`Lean 4.34.0`、`Node.js v22.14.0`

> [!NOTE]
> **過去のタグに関する補足**：[`RELEASE_ERRATUM_V14_V20.md`](RELEASE_ERRATUM_V14_V20.md) に記録した初期プロトタイプタグは、Git 履歴を書き換えることなく明示的に非推奨としています。本 `v2.0.0` 正式版は検証済みの `v1.6.0`（`78/78` `b3elean` ベースライン）コアの上に構築されており、設計書 `5` 本にわたる全 `16` 項目を完了しています。以下に示す数値はすべて、`verify/waves_v2/wave1_core_receipt.json` および `verify/waves_v2/wave2_ecosystem_receipt.json` の実機計測値です。

---

## 1. 形式検証済みジェネリクス・トレイト・多相 SoA `Table<T>`

Vuro `v2.0.0` では、凍結済みの `v1.6.0` キーワード `18` 語に対し `10` 語（`trait`、`impl`、`where`、`type`、`async`、`await`、`scope`、`use`、`pub`、`mod`）を追加して計 `28` 語としながら、ゼロ GC による予測可能なレイテンシを維持しています。

- **コンパイル時単相化（`platform/vuro_v20_generics`）**：`<T: Trait>` 境界、関連型、決定論的なオーファン規則によるトレイト一貫性検査、および多相 Auto-SoA `Table<T>` 列レイアウト（`16` バイト SIMD 整列、`MAX_MONO_DEPTH = 16`、仮想関数テーブル呼び出し `0` 回、ヒープボクシング `0` 件）を実装しました。
- **Lean `4.34.0` 健全性証明（`formal/Proofs/Vuro2Sound.lean`）**：`Vuro2Sound.vuro2_monomorph_async_sound`（`sorry` `0` 件、警告 `0` 件、標準公理 `[propext, Classical.choice, Quot.sound]` のみ使用）により、単相化に伴う型とエフェクト集合の保存、`await` およびキャンセル経路をまたぐ線形ハンドル所有権の安全性、さらに `v1.6.0` サブセットの保存的埋め込みを機械検証しています。
- **実測検証**：ジェネリクス・トレイト・多相 SoA を用いた正常系 `41` プログラムで `RefEval == Wasm32 == C11` のビット完全一致を確認し、境界未充足や一貫性違反を含む異常系 `20` 件をコンパイル時に静的拒否します。

---

## 2. ネイティブ・スタックレス `async`/`await` と複数ファイル増分コンパイラ

- **ゼロヒープのスタックレス状態機械（`platform/vuro_v20_async`）**：`async fn` と `await` を固定長の列挙型状態機械（ベンチマーク対象で `3` 状態・`32` バイトフレーム）へ変換し、`linear_contract_checker` がすべての中断境界で線形契約を静的検証します（`E_LEASE_ACROSS_AWAIT` など異常系 `9` 件を静的拒否）。
- **構造化並行ランタイム**：`platform/async_net_tls`（`kqueue`、`io_uring`/`epoll`、`IOCP`）へ直結しています。`500` タスク並行キャンセル計測（完了 `200` 件・途中キャンセル `300` 件・ハンドル取得 `650` 件・キャンセル時解放 `400` 件）において、ハンドルリーク `0` 件、二重解放 `0` 件、残存ライブソケット `0` 件、ポーリング当たりのヒープ確保 `0` 件を確認しました。
- **複数ファイルモジュールグラフと BLAKE3 増分キャッシュ（`platform/vuro_v20_modules_incr`）**：`vuro.toml` マニフェスト、DAG モジュール読み込み（`use pkg::mod::sym;`）、`pub`/`pub(pkg)` 可視性、`E_IMPORT_CYCLE` 循環依存の拒否、およびコンテンツアドレス指定キャッシュを導入しました。ジェネリクスと非同期処理を含む `50` モジュール構成において、コールドビルドは `10.914 ms`（SLO `150 ms` 未満）、単一リーフ変更の増分リビルドは P50 `2.214 ms` / P95 `2.745 ms`（SLO `20 ms` 未満、再コンパイル `1` モジュール・キャッシュヒット `49` 件・クリーンビルドとバイト完全一致）で完了します。

---

## 3. 3 OS 対応のスタンドアロン・ネイティブ機械語 AOT バックエンド

Vuro `v2.0.0` では、Cranelift（`0.116.1`）を直接用いた `4` つのネイティブ機械語ターゲットを追加し、外部 `cc`/`clang` 呼び出し `0` 回で実行ファイルおよびオブジェクトを生成できます。

- **マルチ OS コード生成とゼロ `clang` リンク（`targets/native_aot/cranelift_codegen`）**：Mach-O（`native-macos-arm64`、`aarch64-apple-darwin`、`0xfeedfacf`）、PE/COFF（`native-win-x64`、`x86_64-pc-windows-msvc`、`0x8664`）、ELF64（`native-linux-x64`、`native-linux-arm64`、`0x7f454c46`）を直接出力します。`cc`/`clang`/`gcc`/`c99` を遮断した `PATH` 環境下で `64/64` ベンチマークの `Native AOT == Wasm32 == RefEval` 一致を検証し、`50` モジュールのネイティブコンパイルを `32.28 ms`（SLO `200 ms` 未満、`100` 関数、`152,400` バイト）で完了します。
- **NEON/AVX2 SIMD 自動ベクトル化・C-ABI 出力・DWARF v5 デバッグ情報（`targets/native_aot/simd_ffi_debuginfo`）**：SoA `Table<T>` ループを自動ベクトル化し（任意指定の `--release-llvm` ベクトル IR 出力にも対応）、`1,000,000` 行 SoA ベンチマークにおいて Apple Silicon で `9.39x` の高速化（スカラ `15.351 ms` 対 NEON SIMD `1.634 ms`、`max_abs_diff = 0.0`、SLO `3.5x` 以上）を達成しました。C11 ホストから実リンク検証した `.a`（`staticlib`）・`.dylib`（`cdylib`）・`.h` ヘッダ出力に加え、`dwarfdump --verify`（`No errors.`）および `lldb` の `.vuro` ソース行ブレークポイント検証を通過する DWARF v5・CodeView PDB シンボル情報を生成します。
- **4 バックエンド差分適合性検証（`targets/native_aot/diff_fuzz_conformance`）**：ジェネリクス・非同期状態機械・SoA・トラップを含むランダム生成プログラム `10,000` 件（内訳：値検証 `8,500` 件・非同期状態機械 `1,000` 件・トラップ `500` 件／ASan/UBSan 検査 `1,500` 件／`--verify-ir` 対象 `12,406` 関数）を `7.98 s` で `RefEval`・`Wasm32`・`C11`・`Native AOT` 間で比較し、不一致 `0` 件・未定義動作エラー `0` 件・ネイティブ AOT の `cc` 呼び出し `0` 回を確認しました（独立シード `500` 件の CLI 検証も不一致 `0` 件・未定義動作 `0` 件です）。

---

## 4. 本番対応 `vuro.pm` ソブリンパッケージレジストリとサプライチェーンセキュリティ

- **コンテンツアドレス指定レジストリサーバとエッジアダプタ（`targets/vuro_pm/registry_server`）**：セルフホスト可能な `vuro-pm-server` と Cloudflare Workers/R2/D1 エッジアダプタを提供し、不変の BLAKE3/SHA-256 `.vpkg` アーカイブとスパース SemVer インデックスを配信します。上書き禁止・取り下げ（yank）専用ポリシー（上書き要求は HTTP `409` で拒否）、Levenshtein 距離によるタイポスクワッティング対策（悪意ある類似パッケージ名 `3` 件を遮断）、OIDC および Ed25519 公開者認証、RFC 6962 Merkle 透明性ログ包含証明を適用しています（バイパス `0` 件）。
- **決定論的 PubGrub 依存解決とゼロ `postinstall` CLI（`targets/vuro_pm/cli_resolver_lockfile`）**：`120` パッケージ（`340` 依存エッジ）のダイヤモンド依存グラフを `11.985 ms`（SLO `80 ms` 未満）で解決し、`11` 段階の競合説明を出力します。オフライン対応の `vuro vendor` を備え、改ざん `.vpkg` や未宣言の `effect(net/fs)` 権限昇格を拒否するほか、インストール時スクリプトを設計上全面禁止しています（子プロセス起動 `0` 回、バイナリシンボル監査でプロセス起動系インポート `0` 件）。
- **サプライチェーン監査と公式シードパッケージ（`targets/vuro_pm/audit_sbom_seeds`）**：`vuro audit` はバイト単位で再現可能な `CycloneDX 1.5` および `SPDX 2.3` 形式の SBOM、推移的 `effect(...)` 権限グラフ、Ed25519 署名済みアドバイザリ検証を提供します。公式シードパッケージ全 `25/25` 件（`vuro-json`、`vuro-http`、`vuro-sql`、`vuro-crypto`、`vuro-regex`、`vuro-csv`、`vuro-toml`、`vuro-simd-math` および関連 `17` パッケージ）が公開・ロック済みインストール・監査・3 バックエンド一致をすべて通過しています（署名済み `25` 件・未署名 `0` 件・未検証 `0` 件）。

---

## 5. ファイル横断 IDE `vuro-lsp` v2・`vuro-dap`・`vuro fmt`・`vuro doc`

- **ファイル横断セマンティック言語サーバ（`targets/ide_lsp2/vuro_lsp_v2`）**：外部クレート非依存の LSP `3.17` サーバとして、ファイル横断の定義ジャンプ、全参照検索、ワークスペース一括リネーム（`17` ファイル一括変更後のビルド破損 `0` 件）、推論型・エフェクト付きホバー、補完、インレイヒント、セマンティックトークン、クイックフィックス（`E_LEASE_ACROSS_AWAIT`、`E_TRAIT_UNSATISFIED`、`E_IMPORT_CYCLE`、未インポート補完）を提供します。`50` ファイル構成に対するライブ stdio JSON-RPC 計測で、P99 レイテンシは診断 `0.078 ms`・ホバー `0.039 ms`・補完 `0.129 ms`（SLO `25 ms` 未満）を記録し、`1,000` 回のファズ部分編集でクラッシュ `0` 件でした。
- **デバッガ・フォーマッタ・ドキュメント生成・エディタ連携（`targets/ide_lsp2/dap_fmt_doc_editors`）**：ライブ `vuro-dap` がブレークポイント、ステップ実行、SoA `Table<T>` 変数検査に対応します（`vuro-aot-ext` が `cc` 呼び出し `0` 回で生成した行エントリ `5` 件の DWARF v5 オブジェクトとのクロスリーフ結合検証済み）。標準フォーマッタ `vuro fmt` は `69` 個の `.vuro` ファイルで `100%` のバイト単位べき等性検証を通過し、`vuro doc` は HTML・Markdown・`search-index.json` を出力します（リンク `12` 件検査・リンク切れ `0` 件）。VS Code（`.vsix`）、Zed、Neovim の各エディタ拡張マニフェストも検証済みです。

---

## 6. `v2.0.0` 正式版 実測サマリ

| 主要領域 | 実機計測結果 | SLO 目標 | 検証ゲート |
| :--- | :--- | :--- | :--- |
| 形式健全性・スタック証明 | `sorry` `0` 件・`leanchecker` 通過・`16` ノード / `26` エッジ認定 | `sorry` `0` 件・標準公理のみ | `V2-PLT-01`、`V2-M-04` |
| ジェネリクス・多相 SoA | 正常系 `41` 件一致（`RefEval == Wasm32 == C11`）・異常系 `20` 件拒否・ボクシング `0` 件 | 仮想関数テーブル・ヒープボクシング `0` 件 | `V2-PLT-02` |
| スタックレス `async`/`await` | 並行 `500` タスク（キャンセル `300` 件）・リーク `0` 件・確保 `0` 件/ポーリング | ハンドルリーク `0` 件 | `V2-PLT-03` |
| 複数ファイル増分ビルド | `50` モジュール：コールド `10.914 ms`・増分 P95 `2.745 ms`（ヒット `49` 件） | コールド `150 ms` 未満・P95 `20 ms` 未満 | `V2-PLT-04` |
| 直接ネイティブ AOT（4 ターゲット） | `64/64` 一致・`50` モジュール `32.28 ms`・`cc`/`clang` 呼び出し `0` 回 | `200 ms` 未満・`cc` 呼び出し `0` 回 | `V2-AOT-01` |
| ネイティブ SIMD・C-ABI・DWARF v5 | `9.39x` NEON 高速化（`1,000,000` 行）・`.a`/`.dylib` および `dwarfdump` 通過 | `3.5x` 以上の高速化 | `V2-AOT-02` |
| 4 バックエンド差分適合性 | `10,000` トレース（`7.98 s`）・不一致 `0` 件・UB `0` 件・IR 検証 `12,406` 関数 | 不一致 `0` 件・UB `0` 件 | `V2-AOT-03` |
| ライブ `vuro.pm`・PubGrub CLI | `120` パッケージ解決 `11.985 ms`・子プロセス起動 `0` 回・バイパス `0` 件 | `80 ms` 未満・`postinstall` `0` 件 | `V2-PM-01`、`V2-PM-02` |
| SBOM 監査・シードパッケージ | 署名済みシード `25/25` 件・未署名 `0` 件・再現可能 `CycloneDX 1.5` および `SPDX 2.3` | `25/25` 件署名・未署名 `0` 件 | `V2-PM-03` |
| IDE `vuro-lsp` v2・DAP・`fmt`/`doc` | P99 診断 `0.078 ms` / 補完 `0.129 ms`・ファズ編集 `1,000` 回クラッシュ `0` 件・`fmt` `69` ファイル | P99 `25 ms` 未満・クラッシュ `0` 件 | `V2-LSP-01`、`V2-LSP-02` |

---

## 7. `v1.6.0` 後方互換性と再現検証コマンド

凍結済みの `v1.6.0` 契約はすべてバイト互換を維持しています。具体的には `vuro_rt_v1`（`16` バイト整列 Auto-SoA および `8` バイト世代付き `Handle<T>`）、`VRB2`（`112` バイトヘッダ + `52` バイト `VEAT` トレイラ）、`HitlSignedReceipt@0.3.0`（不変 SHA-256、`@0.2.0` および `@0.1.0` との共存、`symmetric_mac_allowed = false`）、`VuroHostABI v2`（`24` バイト `ReactorCompletion`）、凍結済み CLI 全 `9` ターゲット（`wasm`、`vrb`、`js`、`c`、`wgsl`、`glsl`、`ptx`、`node`、`check`）、ライブ `.node` N-API v8 アドオン、およびブラウザ内セルフホストコンパイラ `vuro_web_compiler.wasm` がそのまま動作します。

アクティブな `v2.0.0` 全 `11` クレートは統合ルート Cargo ワークスペースでクリーンにビルドでき、すべてのテストを通過します（警告 `0` 件・SPDX 違反 `0` 件・ハードコードされたホストパス `0` 件）。一連の認定検証は以下のコマンドで一気通貫に再現できます。

```bash
cargo test --workspace --release
bash verify/gates/V2-M-01.sh
bash verify/gates/V2-M-02.sh
bash verify/gates/V2-M-03.sh
bash verify/gates/V2-M-04.sh
```
