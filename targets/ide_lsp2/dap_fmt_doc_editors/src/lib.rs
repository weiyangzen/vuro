// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Vuro v2.0 Source-Level DAP Debugger (`vuro-dap`), Idempotent Canonical Formatter (`vuro fmt`),
//! Static HTML/Markdown Doc Generator (`vuro doc`), and Editor Extensions.

pub mod dap;
pub mod debug_engine;
pub mod debug_info;
pub mod doc;
pub mod fmt;

pub use dap::DapServer;
pub use debug_info::{parse_binary_debug_info, DebugFormat, DebugInfoSummary, LineEntry};
pub use doc::{extract_module_doc, generate_docs, DocFormat, DocGenSummary, ModuleDoc};
pub use fmt::format_vuro;
