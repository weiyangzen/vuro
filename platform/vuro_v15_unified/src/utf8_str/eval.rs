// SPDX-License-Identifier: Apache-2.0
//! Executable `RefEval` runtime backing for validated UTF-8 `Str`, owned `String`,
//! byte/char slicing, and compile-time-verified `format(...)` intrinsics (`VUR-Z-001`).

use std::collections::BTreeMap;

use crate::ref_eval::{EvalError, Value};
use crate::utf8_str::format::{render_format, FmtArgValue};
use crate::utf8_str::rodata::RodataStringTable;
use crate::utf8_str::slicing::{
    byte_at, char_at, slice_bytes, slice_chars, str_contains, str_ends_with, str_eq,
    str_find_byte, str_is_ascii, str_len_bytes, str_len_chars, str_starts_with,
};
use crate::utf8_str::{ARENA_TAG_BIT, STRING_STRUCT_NAME, STR_STRUCT_NAME};

/// Zero-GC slot arena backing dynamically created `String` buffers during `RefEval`.
#[derive(Debug, Clone, Default)]
pub struct StringArena {
    slots: Vec<Option<String>>,
    live_count: usize,
    total_allocs: usize,
    total_drops: usize,
}

impl StringArena {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn alloc(&mut self, s: String) -> u32 {
        let idx = self.slots.len() as u32;
        self.slots.push(Some(s));
        self.live_count += 1;
        self.total_allocs += 1;
        ARENA_TAG_BIT | idx
    }

    pub fn alloc_with_capacity(&mut self, cap: usize) -> u32 {
        self.alloc(String::with_capacity(cap))
    }

    pub fn get(&self, tagged_id: u32) -> Result<&str, EvalError> {
        if (tagged_id & ARENA_TAG_BIT) == 0 {
            return Err(EvalError::TypeError(format!(
                "expected owned String arena id, got .rodata id 0x{:08x}",
                tagged_id
            )));
        }
        let idx = (tagged_id & !ARENA_TAG_BIT) as usize;
        match self.slots.get(idx) {
            Some(Some(s)) => Ok(s.as_str()),
            Some(None) => Err(EvalError::UseAfterFree {
                slot: idx as u32,
                expected_gen: 1,
                got_gen: 0,
            }),
            None => Err(EvalError::TypeError(format!("invalid String arena handle {}", idx))),
        }
    }

    pub fn push_str(&mut self, tagged_id: u32, suffix: &str) -> Result<u32, EvalError> {
        let idx = (tagged_id & !ARENA_TAG_BIT) as usize;
        match self.slots.get_mut(idx) {
            Some(Some(s)) => {
                s.push_str(suffix);
                Ok(s.len() as u32)
            }
            Some(None) => Err(EvalError::UseAfterFree {
                slot: idx as u32,
                expected_gen: 1,
                got_gen: 0,
            }),
            None => Err(EvalError::TypeError(format!("invalid String arena handle {}", idx))),
        }
    }

    pub fn push_ascii_byte(&mut self, tagged_id: u32, byte: u8) -> Result<u32, EvalError> {
        if byte > 0x7F {
            return Err(EvalError::TypeError(format!(
                "push_byte(0x{:02x}) rejected: non-ASCII byte would break UTF-8 invariant",
                byte
            )));
        }
        let idx = (tagged_id & !ARENA_TAG_BIT) as usize;
        match self.slots.get_mut(idx) {
            Some(Some(s)) => {
                s.push(byte as char);
                Ok(s.len() as u32)
            }
            Some(None) => Err(EvalError::UseAfterFree {
                slot: idx as u32,
                expected_gen: 1,
                got_gen: 0,
            }),
            None => Err(EvalError::TypeError(format!("invalid String arena handle {}", idx))),
        }
    }

    pub fn drop_slot(&mut self, tagged_id: u32) -> Result<(), EvalError> {
        let idx = (tagged_id & !ARENA_TAG_BIT) as usize;
        match self.slots.get_mut(idx) {
            Some(slot @ Some(_)) => {
                *slot = None;
                self.live_count = self.live_count.saturating_sub(1);
                self.total_drops += 1;
                Ok(())
            }
            Some(None) => Err(EvalError::UseAfterFree {
                slot: idx as u32,
                expected_gen: 1,
                got_gen: 0,
            }),
            None => Err(EvalError::TypeError(format!("invalid String arena handle {}", idx))),
        }
    }

    pub fn live_count(&self) -> usize {
        self.live_count
    }

    pub fn total_allocs(&self) -> usize {
        self.total_allocs
    }

    pub fn total_drops(&self) -> usize {
        self.total_drops
    }
}

fn make_str_val(id: u32, offset: u32, len: u32) -> Value {
    let mut fields = BTreeMap::new();
    fields.insert("id".into(), Value::U32(id));
    fields.insert("offset".into(), Value::U32(offset));
    fields.insert("len".into(), Value::U32(len));
    Value::Struct { name: STR_STRUCT_NAME.into(), fields }
}

fn make_string_val(arena_id: u32, len: u32, cap: u32) -> Value {
    let mut fields = BTreeMap::new();
    fields.insert("arena_id".into(), Value::U32(arena_id));
    fields.insert("len".into(), Value::U32(len));
    fields.insert("cap".into(), Value::U32(cap));
    Value::Struct { name: STRING_STRUCT_NAME.into(), fields }
}

fn field_u32(val: &Value, key: &str) -> Result<u32, EvalError> {
    if let Value::Struct { fields, .. } = val {
        match fields.get(key) {
            Some(Value::U32(v)) => Ok(*v),
            Some(Value::I32(v)) if *v >= 0 => Ok(*v as u32),
            _ => Err(EvalError::TypeError(format!("missing u32 field `{}`", key))),
        }
    } else {
        Err(EvalError::TypeError(format!("expected Str/String struct for `{}`", key)))
    }
}

fn as_usize(val: &Value) -> Result<usize, EvalError> {
    match *val {
        Value::U32(v) => Ok(v as usize),
        Value::U64(v) => Ok(v as usize),
        Value::U8(v) => Ok(v as usize),
        Value::I32(v) if v >= 0 => Ok(v as usize),
        Value::I64(v) if v >= 0 => Ok(v as usize),
        Value::I32(v) => Err(EvalError::IndexOutOfBounds { index: v as i64, len: 0 }),
        Value::I64(v) => Err(EvalError::IndexOutOfBounds { index: v, len: 0 }),
        _ => Err(EvalError::TypeError("string index must be an integer".into())),
    }
}

/// Resolve either a `Str` or `String` runtime `Value` into its live validated `&str` contents.
pub fn resolve_str_bytes<'a>(
    val: &Value,
    rodata: &'a RodataStringTable,
    arena: &'a StringArena,
) -> Result<&'a str, EvalError> {
    match val {
        Value::Struct { name, .. } if name == STR_STRUCT_NAME => {
            let id = field_u32(val, "id")?;
            let offset = field_u32(val, "offset")?;
            let len = field_u32(val, "len")?;
            if (id & ARENA_TAG_BIT) != 0 {
                let full = arena.get(id)?;
                let start = offset as usize;
                let end = start.saturating_add(len as usize);
                if end > full.len() || !full.is_char_boundary(start) || !full.is_char_boundary(end) {
                    return Err(EvalError::IndexOutOfBounds { index: end as i64, len: full.len() });
                }
                Ok(&full[start..end])
            } else {
                rodata
                    .get_slice(id, offset, len)
                    .map_err(|e| EvalError::TypeError(e.to_string()))
            }
        }
        Value::Struct { name, .. } if name == STRING_STRUCT_NAME => {
            let arena_id = field_u32(val, "arena_id")?;
            arena.get(arena_id)
        }
        _ => Err(EvalError::TypeError("expected `Str` or `String` value".into())),
    }
}

fn value_to_fmt_arg(
    val: &Value,
    rodata: &RodataStringTable,
    arena: &StringArena,
) -> Result<FmtArgValue, EvalError> {
    match val {
        Value::I32(v) => Ok(FmtArgValue::I32(*v)),
        Value::I64(v) => Ok(FmtArgValue::I64(*v)),
        Value::U32(v) => Ok(FmtArgValue::U32(*v)),
        Value::U64(v) => Ok(FmtArgValue::U64(*v)),
        Value::U8(v) => Ok(FmtArgValue::U8(*v)),
        Value::F32(v) => Ok(FmtArgValue::F32(*v)),
        Value::F64(v) => Ok(FmtArgValue::F64(*v)),
        Value::Bool(v) => Ok(FmtArgValue::Bool(*v)),
        Value::Struct { name, .. } if name == STR_STRUCT_NAME || name == STRING_STRUCT_NAME => {
            Ok(FmtArgValue::Text(resolve_str_bytes(val, rodata, arena)?.to_string()))
        }
        _ => Err(EvalError::TypeError(format!("unformattable runtime value {:?}", val))),
    }
}

/// Dispatch all built-in `__vuro_str_*` and `__vuro_string_*` runtime intrinsics in `RefEval`.
pub fn eval_str_intrinsic(
    callee: &str,
    args: &[Value],
    rodata: &RodataStringTable,
    arena: &mut StringArena,
) -> Option<Result<Value, EvalError>> {
    match callee {
        "__vuro_str_len" | "__vuro_string_len" => Some((|| {
            let s = resolve_str_bytes(args.first().ok_or_else(|| EvalError::TypeError("missing str arg".into()))?, rodata, arena)?;
            Ok(Value::U32(str_len_bytes(s)))
        })()),
        "__vuro_str_char_len" | "__vuro_string_char_len" => Some((|| {
            let s = resolve_str_bytes(args.first().ok_or_else(|| EvalError::TypeError("missing str arg".into()))?, rodata, arena)?;
            Ok(Value::U32(str_len_chars(s)))
        })()),
        "__vuro_str_is_empty" => Some((|| {
            let s = resolve_str_bytes(args.first().ok_or_else(|| EvalError::TypeError("missing str arg".into()))?, rodata, arena)?;
            Ok(Value::Bool(s.is_empty()))
        })()),
        "__vuro_str_is_ascii" => Some((|| {
            let s = resolve_str_bytes(args.first().ok_or_else(|| EvalError::TypeError("missing str arg".into()))?, rodata, arena)?;
            Ok(Value::Bool(str_is_ascii(s)))
        })()),
        "__vuro_str_byte_at" => Some((|| {
            let s = resolve_str_bytes(&args[0], rodata, arena)?;
            let idx = as_usize(&args[1])?;
            byte_at(s, idx)
                .map(Value::U8)
                .map_err(|_| EvalError::IndexOutOfBounds { index: idx as i64, len: s.len() })
        })()),
        "__vuro_str_char_at" => Some((|| {
            let s = resolve_str_bytes(&args[0], rodata, arena)?;
            let idx = as_usize(&args[1])?;
            char_at(s, idx)
                .map(Value::U32)
                .map_err(|_| EvalError::IndexOutOfBounds { index: idx as i64, len: s.chars().count() })
        })()),
        "__vuro_str_slice_bytes" => Some((|| {
            let s = resolve_str_bytes(&args[0], rodata, arena)?;
            let start = as_usize(&args[1])?;
            let end = as_usize(&args[2])?;
            let (delta, slen) = slice_bytes(s, start, end).map_err(|e| EvalError::TypeError(e.to_string()))?;
            let (base_id, base_off) = match &args[0] {
                Value::Struct { name, .. } if name == STR_STRUCT_NAME => {
                    (field_u32(&args[0], "id")?, field_u32(&args[0], "offset")?)
                }
                Value::Struct { name, .. } if name == STRING_STRUCT_NAME => {
                    (field_u32(&args[0], "arena_id")?, 0u32)
                }
                _ => return Err(EvalError::TypeError("expected Str or String".into())),
            };
            Ok(make_str_val(base_id, base_off + delta as u32, slen as u32))
        })()),
        "__vuro_str_slice_chars" => Some((|| {
            let s = resolve_str_bytes(&args[0], rodata, arena)?;
            let start = as_usize(&args[1])?;
            let end = as_usize(&args[2])?;
            let (delta, slen) = slice_chars(s, start, end).map_err(|e| EvalError::TypeError(e.to_string()))?;
            let (base_id, base_off) = match &args[0] {
                Value::Struct { name, .. } if name == STR_STRUCT_NAME => {
                    (field_u32(&args[0], "id")?, field_u32(&args[0], "offset")?)
                }
                Value::Struct { name, .. } if name == STRING_STRUCT_NAME => {
                    (field_u32(&args[0], "arena_id")?, 0u32)
                }
                _ => return Err(EvalError::TypeError("expected Str or String".into())),
            };
            Ok(make_str_val(base_id, base_off + delta as u32, slen as u32))
        })()),
        "__vuro_str_eq" => Some((|| {
            let a = resolve_str_bytes(&args[0], rodata, arena)?;
            let b = resolve_str_bytes(&args[1], rodata, arena)?;
            Ok(Value::Bool(str_eq(a, b)))
        })()),
        "__vuro_str_starts_with" => Some((|| {
            let a = resolve_str_bytes(&args[0], rodata, arena)?;
            let b = resolve_str_bytes(&args[1], rodata, arena)?;
            Ok(Value::Bool(str_starts_with(a, b)))
        })()),
        "__vuro_str_ends_with" => Some((|| {
            let a = resolve_str_bytes(&args[0], rodata, arena)?;
            let b = resolve_str_bytes(&args[1], rodata, arena)?;
            Ok(Value::Bool(str_ends_with(a, b)))
        })()),
        "__vuro_str_contains" => Some((|| {
            let a = resolve_str_bytes(&args[0], rodata, arena)?;
            let b = resolve_str_bytes(&args[1], rodata, arena)?;
            Ok(Value::Bool(str_contains(a, b)))
        })()),
        "__vuro_str_find_byte" => Some((|| {
            let s = resolve_str_bytes(&args[0], rodata, arena)?;
            let target = match args[1] {
                Value::U8(b) => b,
                Value::U32(b) if b <= 255 => b as u8,
                Value::I32(b) if (0..=255).contains(&b) => b as u8,
                _ => return Err(EvalError::TypeError("find_byte expects u8".into())),
            };
            Ok(Value::I32(str_find_byte(s, target)))
        })()),
        "__vuro_str_concat" => Some((|| {
            let a = resolve_str_bytes(&args[0], rodata, arena)?.to_string();
            let b = resolve_str_bytes(&args[1], rodata, arena)?.to_string();
            let mut out = String::with_capacity(a.len() + b.len());
            out.push_str(&a);
            out.push_str(&b);
            let len = out.len() as u32;
            let cap = out.capacity() as u32;
            let id = arena.alloc(out);
            Ok(make_string_val(id, len, cap))
        })()),
        "__vuro_str_fmt" => Some((|| {
            let tmpl = resolve_str_bytes(&args[0], rodata, arena)?.to_string();
            let mut fargs = Vec::with_capacity(args.len().saturating_sub(1));
            for a in &args[1..] {
                fargs.push(value_to_fmt_arg(a, rodata, arena)?);
            }
            let rendered = render_format(&tmpl, &fargs).map_err(EvalError::TypeError)?;
            let len = rendered.len() as u32;
            let cap = rendered.capacity() as u32;
            let id = arena.alloc(rendered);
            Ok(make_string_val(id, len, cap))
        })()),
        "__vuro_string_new" => Some({
            let id = arena.alloc(String::new());
            Ok(make_string_val(id, 0, 0))
        }),
        "__vuro_string_with_capacity" => Some((|| {
            let cap = as_usize(&args[0])?;
            let id = arena.alloc_with_capacity(cap);
            Ok(make_string_val(id, 0, cap as u32))
        })()),
        "__vuro_string_from_str" => Some((|| {
            let owned = resolve_str_bytes(&args[0], rodata, arena)?.to_string();
            let len = owned.len() as u32;
            let cap = owned.capacity() as u32;
            let id = arena.alloc(owned);
            Ok(make_string_val(id, len, cap))
        })()),
        "__vuro_string_as_str" => Some((|| {
            let arena_id = field_u32(&args[0], "arena_id")?;
            let len = arena.get(arena_id)?.len() as u32;
            Ok(make_str_val(arena_id, 0, len))
        })()),
        "__vuro_string_clone" => Some((|| {
            let s = resolve_str_bytes(&args[0], rodata, arena)?.to_string();
            let len = s.len() as u32;
            let cap = s.capacity() as u32;
            let id = arena.alloc(s);
            Ok(make_string_val(id, len, cap))
        })()),
        "__vuro_string_push_str" => Some((|| {
            let arena_id = field_u32(&args[0], "arena_id")?;
            let suffix = resolve_str_bytes(&args[1], rodata, arena)?.to_string();
            let _ = arena.push_str(arena_id, &suffix)?;
            Ok(Value::Void)
        })()),
        "__vuro_string_push_byte" => Some((|| {
            let arena_id = field_u32(&args[0], "arena_id")?;
            let byte = match args[1] {
                Value::U8(b) => b,
                Value::U32(b) if b <= 255 => b as u8,
                Value::I32(b) if (0..=255).contains(&b) => b as u8,
                _ => return Err(EvalError::TypeError("push_byte expects u8".into())),
            };
            let _ = arena.push_ascii_byte(arena_id, byte)?;
            Ok(Value::Void)
        })()),
        "__vuro_string_drop" => Some((|| {
            let arena_id = field_u32(&args[0], "arena_id")?;
            arena.drop_slot(arena_id)?;
            Ok(Value::Void)
        })()),
        _ => None,
    }
}
