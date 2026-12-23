// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Vuro v2.0 Cross-File Semantic LSP 3.17 Server (`vuro-lsp`).
//!
//! Integrates directly with `vuro_v20_modules_incr`, `vuro_v20_generics`, `vuro_v20_async`,
//! and `vuro_v15_unified` to deliver `< 25 ms` P99 cross-file diagnostics, go-to-definition,
//! workspace-wide references & rename, hover, completion, inlay hints, quick-fix code actions,
//! and semantic tokens over JSON-RPC 2.0 stdio framing.

pub mod json;
pub mod lexer;
pub mod server;
pub mod workspace;

pub use json::{parse_json, read_framed_message, write_framed_message, JsonValue};
pub use server::LspServer;
pub use workspace::{uri_to_path, path_to_uri, WorkspaceDb};
