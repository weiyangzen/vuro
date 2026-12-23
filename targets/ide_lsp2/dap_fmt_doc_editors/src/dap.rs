// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Real Debug Adapter Protocol (DAP) JSON-RPC stdio Server (`vuro-dap`).
//!
//! Supports `initialize`, `launch`, `setBreakpoints`, `configurationDone`, `threads`,
//! `continue`, `next`, `stepIn`, `stepOut`, `stackTrace`, `scopes`, `variables`,
//! `evaluate`, `terminate`, and `disconnect`.

use std::fs;
use std::io::{self, BufRead, Write};
use std::path::Path;

use crate::debug_engine::{DebugSession, StopEvent};
use crate::debug_info::{parse_binary_debug_file, DebugInfoSummary};
use vuro_lsp_v2::json::{parse_json, read_framed_message, write_framed_message, JsonValue};

pub struct DapServer {
    seq: i64,
    session: Option<DebugSession>,
    pub binary_debug_info: Option<DebugInfoSummary>,
    stop_on_entry: bool,
    disconnected: bool,
}

impl Default for DapServer { fn default() -> Self { Self::new() } }

impl DapServer {
    pub fn new() -> Self {
        Self { seq: 1, session: None, binary_debug_info: None, stop_on_entry: false, disconnected: false }
    }

    fn next_seq(&mut self) -> i64 { let s = self.seq; self.seq += 1; s }

    pub fn run_stdio<R: BufRead, W: Write>(&mut self, mut reader: R, mut writer: W) -> io::Result<i32> {
        while !self.disconnected {
            let Some(raw) = read_framed_message(&mut reader)? else { break; };
            let Ok(val) = parse_json(&raw) else { continue; };
            for out in self.handle_message(&val) {
                write_framed_message(&mut writer, &out.to_json())?;
            }
        }
        Ok(0)
    }

    pub fn handle_message(&mut self, msg: &JsonValue) -> Vec<JsonValue> {
        let req_seq = msg.get("seq").and_then(JsonValue::as_i64).unwrap_or(0);
        let cmd = msg.get("command").and_then(JsonValue::as_str).unwrap_or("");
        let args = msg.get("arguments");

        match cmd {
            "initialize" => {
                let caps = JsonValue::obj(vec![
                    ("supportsConfigurationDoneRequest", JsonValue::Bool(true)),
                    ("supportsEvaluateForHovers", JsonValue::Bool(true)),
                    ("supportsTerminateRequest", JsonValue::Bool(true)),
                    ("supportsSteppingGranularity", JsonValue::Bool(true)),
                ]);
                vec![
                    self.dap_resp(req_seq, cmd, true, Some(caps), None),
                    self.dap_event("initialized", None),
                ]
            }
            "launch" => {
                let Some(prog) = args.and_then(|a| a.get("program")).and_then(JsonValue::as_str) else {
                    return vec![self.dap_resp(req_seq, cmd, false, None, Some("missing `program` path"))];
                };
                self.stop_on_entry = args.and_then(|a| a.get("stopOnEntry")).and_then(JsonValue::as_bool).unwrap_or(false);
                let entry = args.and_then(|a| a.get("entry")).and_then(JsonValue::as_str);
                if let Some(dbg_path) = args.and_then(|a| a.get("debugInfoPath")).and_then(JsonValue::as_str) {
                    self.binary_debug_info = parse_binary_debug_file(Path::new(dbg_path));
                }
                let src = match fs::read_to_string(prog) {
                    Ok(s) => s,
                    Err(e) => return vec![self.dap_resp(req_seq, cmd, false, None, Some(&format!("failed to read `{}`: {}", prog, e)))],
                };
                match DebugSession::load(prog.to_string(), &src, entry) {
                    Ok(sess) => {
                        self.session = Some(sess);
                        vec![self.dap_resp(req_seq, cmd, true, None, None)]
                    }
                    Err(e) => vec![self.dap_resp(req_seq, cmd, false, None, Some(&e))],
                }
            }
            "setBreakpoints" => {
                let req_lines: Vec<u32> = args
                    .and_then(|a| a.get("breakpoints"))
                    .and_then(JsonValue::as_array)
                    .map(|arr| arr.iter().filter_map(|b| b.get("line").and_then(JsonValue::as_u32)).collect())
                    .unwrap_or_default();
                let verified = if let Some(sess) = self.session.as_mut() {
                    sess.set_breakpoints(&req_lines)
                } else {
                    req_lines.into_iter().map(|l| (true, l)).collect()
                };
                let bps: Vec<JsonValue> = verified.into_iter().map(|(ok, line)| {
                    JsonValue::obj(vec![("verified", JsonValue::Bool(ok)), ("line", JsonValue::Int(line as i64))])
                }).collect();
                vec![self.dap_resp(req_seq, cmd, true, Some(JsonValue::obj(vec![("breakpoints", JsonValue::Array(bps))])), None)]
            }
            "configurationDone" => {
                let mut out = vec![self.dap_resp(req_seq, cmd, true, None, None)];
                if let Some(sess) = self.session.as_mut() {
                    let ev = sess.start(self.stop_on_entry);
                    out.extend(self.stop_to_events(ev));
                }
                out
            }
            "threads" => {
                let threads = vec![JsonValue::obj(vec![("id", JsonValue::Int(1)), ("name", JsonValue::Str("main".into()))])];
                vec![self.dap_resp(req_seq, cmd, true, Some(JsonValue::obj(vec![("threads", JsonValue::Array(threads))])), None)]
            }
            "continue" => {
                let mut out = vec![self.dap_resp(req_seq, cmd, true, Some(JsonValue::obj(vec![("allThreadsContinued", JsonValue::Bool(true))])), None)];
                if let Some(sess) = self.session.as_mut() {
                    let ev = sess.continue_exec();
                    out.extend(self.stop_to_events(ev));
                }
                out
            }
            "next" => {
                let mut out = vec![self.dap_resp(req_seq, cmd, true, None, None)];
                if let Some(sess) = self.session.as_mut() {
                    let ev = sess.step_over();
                    out.extend(self.stop_to_events(ev));
                }
                out
            }
            "stepIn" => {
                let mut out = vec![self.dap_resp(req_seq, cmd, true, None, None)];
                if let Some(sess) = self.session.as_mut() {
                    let ev = sess.step_in();
                    out.extend(self.stop_to_events(ev));
                }
                out
            }
            "stepOut" => {
                let mut out = vec![self.dap_resp(req_seq, cmd, true, None, None)];
                if let Some(sess) = self.session.as_mut() {
                    let ev = sess.step_out();
                    out.extend(self.stop_to_events(ev));
                }
                out
            }
            "stackTrace" => {
                let frames: Vec<JsonValue> = self.session.as_ref().map(|s| {
                    s.stack_frames().into_iter().map(|f| {
                        let name_only = Path::new(&f.source_path).file_name().and_then(|n| n.to_str()).unwrap_or(&f.source_path).to_string();
                        JsonValue::obj(vec![
                            ("id", JsonValue::Int(f.id as i64)),
                            ("name", JsonValue::Str(f.name)),
                            ("source", JsonValue::obj(vec![("name", JsonValue::Str(name_only)), ("path", JsonValue::Str(f.source_path))])),
                            ("line", JsonValue::Int(f.line as i64)),
                            ("column", JsonValue::Int(f.column as i64)),
                        ])
                    }).collect()
                }).unwrap_or_default();
                let tot = frames.len() as i64;
                vec![self.dap_resp(req_seq, cmd, true, Some(JsonValue::obj(vec![("stackFrames", JsonValue::Array(frames)), ("totalFrames", JsonValue::Int(tot))])), None)]
            }
            "scopes" => {
                let fid = args.and_then(|a| a.get("frameId")).and_then(JsonValue::as_usize).unwrap_or(1);
                let scopes: Vec<JsonValue> = self.session.as_mut().map(|s| {
                    s.scopes_for_frame(fid).into_iter().map(|(name, vref)| {
                        JsonValue::obj(vec![
                            ("name", JsonValue::Str(name)),
                            ("variablesReference", JsonValue::Int(vref as i64)),
                            ("expensive", JsonValue::Bool(false)),
                        ])
                    }).collect()
                }).unwrap_or_default();
                vec![self.dap_resp(req_seq, cmd, true, Some(JsonValue::obj(vec![("scopes", JsonValue::Array(scopes))])), None)]
            }
            "variables" => {
                let vref = args.and_then(|a| a.get("variablesReference")).and_then(JsonValue::as_usize).unwrap_or(0);
                let vars: Vec<JsonValue> = self.session.as_ref().map(|s| {
                    s.variables_for_ref(vref).into_iter().map(|v| {
                        JsonValue::obj(vec![
                            ("name", JsonValue::Str(v.name)),
                            ("value", JsonValue::Str(v.value)),
                            ("type", JsonValue::Str(v.ty)),
                            ("variablesReference", JsonValue::Int(v.variables_reference as i64)),
                        ])
                    }).collect()
                }).unwrap_or_default();
                vec![self.dap_resp(req_seq, cmd, true, Some(JsonValue::obj(vec![("variables", JsonValue::Array(vars))])), None)]
            }
            "evaluate" => {
                let expr = args.and_then(|a| a.get("expression")).and_then(JsonValue::as_str).unwrap_or("");
                if let Some((val, ty)) = self.session.as_ref().and_then(|s| s.evaluate_expr(expr)) {
                    vec![self.dap_resp(req_seq, cmd, true, Some(JsonValue::obj(vec![("result", JsonValue::Str(val)), ("type", JsonValue::Str(ty)), ("variablesReference", JsonValue::Int(0))])), None)]
                } else {
                    vec![self.dap_resp(req_seq, cmd, false, None, Some("cannot evaluate expression"))]
                }
            }
            "disconnect" | "terminate" => {
                self.disconnected = true;
                vec![self.dap_resp(req_seq, cmd, true, None, None)]
            }
            _ => vec![self.dap_resp(req_seq, cmd, true, None, None)],
        }
    }

    fn stop_to_events(&mut self, ev: StopEvent) -> Vec<JsonValue> {
        match ev {
            StopEvent::Entry(line) => vec![self.dap_event("stopped", Some(JsonValue::obj(vec![("reason", JsonValue::Str("entry".into())), ("threadId", JsonValue::Int(1)), ("allThreadsStopped", JsonValue::Bool(true)), ("text", JsonValue::Str(format!("Paused at entry line {}", line)))])))],
            StopEvent::Breakpoint(line) => vec![self.dap_event("stopped", Some(JsonValue::obj(vec![("reason", JsonValue::Str("breakpoint".into())), ("threadId", JsonValue::Int(1)), ("allThreadsStopped", JsonValue::Bool(true)), ("text", JsonValue::Str(format!("Hit breakpoint at line {}", line)))])))],
            StopEvent::Step(line) => vec![self.dap_event("stopped", Some(JsonValue::obj(vec![("reason", JsonValue::Str("step".into())), ("threadId", JsonValue::Int(1)), ("allThreadsStopped", JsonValue::Bool(true)), ("text", JsonValue::Str(format!("Stepped to line {}", line)))])))],
            StopEvent::Terminated { exit_code, return_display } => vec![
                self.dap_event("output", Some(JsonValue::obj(vec![("category", JsonValue::Str("stdout".into())), ("output", JsonValue::Str(format!("return = {}\n", return_display)))]))),
                self.dap_event("exited", Some(JsonValue::obj(vec![("exitCode", JsonValue::Int(exit_code as i64))]))),
                self.dap_event("terminated", None),
            ],
        }
    }

    fn dap_resp(&mut self, req_seq: i64, cmd: &str, ok: bool, body: Option<JsonValue>, err: Option<&str>) -> JsonValue {
        let mut entries = vec![
            ("seq", JsonValue::Int(self.next_seq())),
            ("type", JsonValue::Str("response".into())),
            ("request_seq", JsonValue::Int(req_seq)),
            ("success", JsonValue::Bool(ok)),
            ("command", JsonValue::Str(cmd.into())),
        ];
        if let Some(m) = err { entries.push(("message", JsonValue::Str(m.into()))); }
        if let Some(b) = body { entries.push(("body", b)); }
        JsonValue::obj(entries)
    }

    fn dap_event(&mut self, event: &str, body: Option<JsonValue>) -> JsonValue {
        let mut entries = vec![
            ("seq", JsonValue::Int(self.next_seq())),
            ("type", JsonValue::Str("event".into())),
            ("event", JsonValue::Str(event.into())),
        ];
        if let Some(b) = body { entries.push(("body", b)); }
        JsonValue::obj(entries)
    }
}
