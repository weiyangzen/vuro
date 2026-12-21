// SPDX-License-Identifier: Apache-2.0
//! Decode the emitted subset, skipping operands and non-code sections.
//! Use the host WebAssembly engine for full module and stack validation.
use std::collections::BTreeMap;
use vuro_web_ir::Result;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Instruction {
    Core(u8),
    Simd(u32),
    Bulk(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decoded {
    pub offset: usize,
    pub instruction: Instruction,
    pub loop_depth: usize,
}
struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(len).ok_or("truncated Wasm")?;
        self.0 = tail;
        Ok(head)
    }
    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn leb(&mut self) -> Result<u32> {
        let mut n = 0;
        for shift in (0..35).step_by(7) {
            let b = self.byte()?;
            if shift == 28 && b > 15 {
                return Err("overflowing ULEB".into());
            }
            n |= u32::from(b & 127) << shift;
            if b < 128 {
                return Ok(n);
            }
        }
        Err("invalid ULEB".into())
    }
    fn blob(&mut self) -> Result<&'a [u8]> {
        let n = self.leb()?;
        self.take(n as usize)
    }
    fn skip_signed(&mut self, max: usize) -> Result<()> {
        for _ in 0..max {
            if self.byte()? < 128 {
                return Ok(());
            }
        }
        Err("unterminated SLEB".into())
    }
    fn memarg(&mut self) -> Result<()> {
        self.leb()?;
        self.leb()?;
        Ok(())
    }

    fn instructions(&mut self, end: usize) -> Result<Vec<Decoded>> {
        for _ in 0..self.leb()? {
            self.leb()?;
            self.byte()?;
        }
        let mut result = vec![];
        let mut stack = vec![false];
        let mut loop_depth = 0;
        while !stack.is_empty() {
            let offset = end - self.0.len();
            let op = self.byte()?;
            let instruction = match op {
                0xfd => {
                    let n = self.leb()?;
                    match n {
                        0 | 11 => self.memarg()?,
                        12 => {
                            self.take(16)?;
                        }
                        0x1b | 0x1c | 0x1f | 0x20 => {
                            if self.byte()? > 3 {
                                return Err("invalid SIMD lane".into());
                            }
                        }
                        0x11
                        | 0x13
                        | 0x37..=0x46
                        | 0x4d..=0x52
                        | 0x67
                        | 0x68
                        | 0xa1
                        | 0xa4
                        | 0xab..=0xae
                        | 0xb1
                        | 0xb5
                        | 0xe0
                        | 0xe1
                        | 0xe3..=0xe9
                        | 0xfa
                        | 0xfb => {}
                        _ => return Err(format!("unrecognized SIMD opcode {n:x}")),
                    }
                    Instruction::Simd(n)
                }
                0xfc => {
                    let n = self.leb()?;
                    if n == 10 {
                        self.leb()?;
                    } else if n != 11 {
                        return Err("unexpected bulk opcode".into());
                    }
                    self.leb()?;
                    Instruction::Bulk(n)
                }
                _ => {
                    match op {
                        0x02..=0x04 => {
                            if self.byte()? != 0x40 {
                                return Err("unexpected block type".into());
                            }
                            stack.push(op == 3);
                            loop_depth += usize::from(op == 3);
                        }
                        0x0b => {
                            if stack.pop() == Some(true) {
                                loop_depth -= 1;
                            }
                        }
                        0x0c | 0x0d | 0x10 | 0x20..=0x24 | 0x3f | 0x40 => {
                            self.leb()?;
                        }
                        0x28..=0x3e => self.memarg()?,
                        0x41 => self.skip_signed(5)?,
                        0x42 => self.skip_signed(10)?,
                        0x43 => {
                            self.take(4)?;
                        }
                        0x44 => {
                            self.take(8)?;
                        }
                        0 | 0x05 | 0x0f | 0x1b | 0x45..=0xbf => {}
                        _ => return Err(format!("unexpected opcode {op:x} at {offset}")),
                    }
                    Instruction::Core(op)
                }
            };
            result.push(Decoded {
                offset,
                instruction,
                loop_depth,
            });
        }
        if !self.0.is_empty() {
            return Err("trailing code".into());
        }
        Ok(result)
    }
}

pub fn exports(bytes: &[u8]) -> Result<BTreeMap<String, Vec<Decoded>>> {
    let mut module = Reader(bytes);
    if module.take(8)? != b"\0asm\x01\0\0\0" {
        return Err("invalid Wasm magic/version".into());
    }
    let mut names = BTreeMap::new();
    let mut results = BTreeMap::new();
    let mut last = 0;
    while !module.0.is_empty() {
        let section = module.byte()?;
        let mut r = Reader(module.blob()?);
        if section == 0 {
            continue;
        }
        if last >= section {
            return Err("sections out of order".into());
        }
        last = section;
        match section {
            1 | 3 | 5 | 6 => continue,
            7 => {
                for _ in 0..r.leb()? {
                    let name = std::str::from_utf8(r.blob()?).map_err(|_| "bad export name")?;
                    let kind = r.byte()?;
                    let index = r.leb()?;
                    if kind == 0 && names.insert(index, name.to_owned()).is_some() {
                        return Err("aliased export".into());
                    }
                }
            }
            10 => {
                for i in 0..r.leb()? {
                    let mut body = Reader(r.blob()?);
                    let decoded = body.instructions(bytes.len() - module.0.len() - r.0.len())?;
                    if let Some(name) = names.remove(&i) {
                        if results.insert(name, decoded).is_some() {
                            return Err("duplicate export".into());
                        }
                    }
                }
            }
            _ => return Err("unexpected section in Web module".into()),
        }
        if !r.0.is_empty() {
            return Err("trailing section data".into());
        }
    }
    if !names.is_empty() || results.is_empty() {
        return Err("missing code".into());
    }
    Ok(results)
}
