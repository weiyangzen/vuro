// SPDX-License-Identifier: Apache-2.0
//! Structured `CheckReport`, per-site `CheckStatus`, and JSON `fix_hint` engine.

use std::fmt;
use vuro_v15_unified::diag::json_escape;
use vuro_v15_unified::Span;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckStatus { StaticProven, CheckedAtRuntime, Error }

impl CheckStatus {
    pub const fn as_str(self) -> &'static str {
        match self { Self::StaticProven => "static_proven", Self::CheckedAtRuntime => "checked_at_runtime", Self::Error => "error" }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckKind { Bounds, Divisor, LeaseNonAliasing, SharedSliceAtomic, EffectPurity }

impl CheckKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bounds => "bounds", Self::Divisor => "divisor", Self::LeaseNonAliasing => "lease_non_aliasing",
            Self::SharedSliceAtomic => "shared_slice_atomic", Self::EffectPurity => "effect_purity",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity { Error, Warning, Info }

impl Severity {
    pub const fn as_str(self) -> &'static str {
        match self { Self::Error => "error", Self::Warning => "warning", Self::Info => "info" }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckSite {
    pub fn_name: String, pub kind: CheckKind, pub status: CheckStatus,
    pub line: u32, pub col: u32, pub target: String, pub expr_summary: String,
    pub provenance: String, pub can_elide_runtime_check: bool,
}

impl CheckSite {
    pub fn new(
        fn_name: impl Into<String>, kind: CheckKind, status: CheckStatus, span: Span,
        target: impl Into<String>, expr_summary: impl Into<String>, provenance: impl Into<String>,
    ) -> Self {
        Self {
            fn_name: fn_name.into(), kind, status, line: span.line, col: span.col,
            target: target.into(), expr_summary: expr_summary.into(), provenance: provenance.into(),
            can_elide_runtime_check: status == CheckStatus::StaticProven,
        }
    }

    pub fn to_json(&self) -> String {
        format!(
            "{{\"fn_name\":\"{}\",\"kind\":\"{}\",\"status\":\"{}\",\"line\":{},\"col\":{},\"target\":\"{}\",\"expr_summary\":\"{}\",\"provenance\":\"{}\",\"can_elide_runtime_check\":{}}}",
            json_escape(&self.fn_name), self.kind.as_str(), self.status.as_str(), self.line, self.col,
            json_escape(&self.target), json_escape(&self.expr_summary), json_escape(&self.provenance), self.can_elide_runtime_check,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckDiagnostic {
    pub code: String, pub severity: Severity, pub fn_name: String, pub line: u32, pub col: u32,
    pub message: String, pub fix_hint: String, pub provenance: String,
}

impl CheckDiagnostic {
    pub fn error(
        code: impl Into<String>, fn_name: impl Into<String>, span: Span,
        message: impl Into<String>, fix_hint: impl Into<String>, provenance: impl Into<String>,
    ) -> Self {
        Self {
            code: code.into(), severity: Severity::Error, fn_name: fn_name.into(),
            line: span.line, col: span.col, message: message.into(),
            fix_hint: fix_hint.into(), provenance: provenance.into(),
        }
    }

    pub fn to_json(&self) -> String {
        format!(
            "{{\"code\":\"{}\",\"severity\":\"{}\",\"fn_name\":\"{}\",\"line\":{},\"col\":{},\"message\":\"{}\",\"fix_hint\":\"{}\",\"provenance\":\"{}\"}}",
            json_escape(&self.code), self.severity.as_str(), json_escape(&self.fn_name), self.line, self.col,
            json_escape(&self.message), json_escape(&self.fix_hint), json_escape(&self.provenance),
        )
    }
}

impl fmt::Display for CheckDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {} ({}:{}:{}) {} | fix_hint: {} | provenance: {}",
            self.code, self.severity.as_str(), self.fn_name, self.line, self.col, self.message, self.fix_hint, self.provenance)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CheckSummary {
    pub functions_checked: usize, pub total_sites: usize,
    pub static_proven: usize, pub checked_at_runtime: usize, pub errors: usize,
}

impl CheckSummary {
    pub fn to_json(&self) -> String {
        format!(
            "{{\"functions_checked\":{},\"total_sites\":{},\"static_proven\":{},\"checked_at_runtime\":{},\"errors\":{}}}",
            self.functions_checked, self.total_sites, self.static_proven, self.checked_at_runtime, self.errors,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckReport {
    pub module_name: String, pub elapsed_us: u64,
    pub sites: Vec<CheckSite>, pub diagnostics: Vec<CheckDiagnostic>, pub summary: CheckSummary,
}

impl CheckReport {
    pub fn new(
        module_name: String, functions_checked: usize, elapsed_us: u64,
        sites: Vec<CheckSite>, diagnostics: Vec<CheckDiagnostic>,
    ) -> Self {
        let (mut sp, mut cr, mut se) = (0usize, 0usize, 0usize);
        for s in &sites {
            match s.status { CheckStatus::StaticProven => sp += 1, CheckStatus::CheckedAtRuntime => cr += 1, CheckStatus::Error => se += 1 }
        }
        let de = diagnostics.iter().filter(|d| d.severity == Severity::Error).count();
        let summary = CheckSummary { functions_checked, total_sites: sites.len(), static_proven: sp, checked_at_runtime: cr, errors: de.max(se) };
        Self { module_name, elapsed_us, sites, diagnostics, summary }
    }

    pub fn is_ok(&self) -> bool { self.diagnostics.iter().all(|d| d.severity != Severity::Error) }
    pub fn has_code(&self, code: &str) -> bool { self.diagnostics.iter().any(|d| d.code == code) }
    pub fn elapsed_ms(&self) -> f64 { self.elapsed_us as f64 / 1000.0 }
    pub fn sites_for_fn(&self, fn_name: &str) -> Vec<&CheckSite> { self.sites.iter().filter(|s| s.fn_name == fn_name).collect() }

    pub fn to_json(&self) -> String {
        let status = if self.is_ok() { "ok" } else { "error" };
        let sites_json = self.sites.iter().map(CheckSite::to_json).collect::<Vec<_>>().join(",");
        let diags_json = self.diagnostics.iter().map(CheckDiagnostic::to_json).collect::<Vec<_>>().join(",");
        format!(
            "{{\"status\":\"{}\",\"module\":\"{}\",\"elapsed_us\":{},\"elapsed_ms\":{:.3},\"summary\":{},\"sites\":[{}],\"diagnostics\":[{}]}}",
            status, json_escape(&self.module_name), self.elapsed_us, self.elapsed_ms(),
            self.summary.to_json(), sites_json, diags_json,
        )
    }
}
