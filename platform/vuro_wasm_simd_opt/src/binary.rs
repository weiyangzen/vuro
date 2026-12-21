// SPDX-License-Identifier: Apache-2.0
//! Encoder for the Wasm instructions and sections used by the Web ABI.
pub const I32: u8 = 0x7f;
pub const F32: u8 = 0x7d;
pub const F64: u8 = 0x7c;
pub const V128: u8 = 0x7b;
pub const HEAP_BASE: i32 = 16384;
pub const MAX_BYTES: i32 = 1 << 30;

fn leb(out: &mut Vec<u8>, mut n: usize) {
    while n >= 128 {
        out.push((n as u8) | 128);
        n >>= 7;
    }
    out.push(n as u8);
}
fn signed(out: &mut Vec<u8>, mut n: i32) {
    loop {
        let b = n as u8 & 127;
        n >>= 7;
        if (n == 0 && b & 64 == 0) || (n == -1 && b & 64 != 0) {
            out.push(b);
            break;
        }
        out.push(b | 128);
    }
}
fn blob(out: &mut Vec<u8>, bytes: &[u8]) {
    leb(out, bytes.len());
    out.extend(bytes);
}

pub struct Func {
    name: Option<String>,
    pub params: Vec<u8>,
    results: Vec<u8>,
    locals: Vec<u8>,
    code: Vec<u8>,
}
impl Func {
    pub fn new(name: &str, params: &[u8], results: &[u8]) -> Self {
        Self {
            name: (!name.is_empty()).then(|| name.to_owned()),
            params: params.to_vec(),
            results: results.to_vec(),
            locals: vec![],
            code: vec![],
        }
    }
    pub fn local(&mut self, t: u8) -> usize {
        let i = self.params.len() + self.locals.len();
        self.locals.push(t);
        i
    }
    pub fn op(&mut self, byte: u8) {
        self.code.push(byte);
    }
    pub fn raw(&mut self, bytes: &[u8]) {
        self.code.extend(bytes);
    }
    pub fn imm(&mut self, op: u8, x: usize) {
        self.op(op);
        leb(&mut self.code, x);
    }
    pub fn get(&mut self, i: usize) {
        self.imm(0x20, i);
    }
    pub fn set(&mut self, i: usize) {
        self.imm(0x21, i);
    }
    pub fn tee(&mut self, i: usize) {
        self.imm(0x22, i);
    }
    pub fn global(&mut self, i: usize) {
        self.imm(0x23, i);
    }
    pub fn put_global(&mut self, i: usize) {
        self.imm(0x24, i);
    }
    pub fn int(&mut self, n: i32) {
        self.op(0x41);
        signed(&mut self.code, n);
    }
    pub fn float(&mut self, n: f32) {
        self.op(0x43);
        self.raw(&n.to_le_bytes());
    }
    pub fn double(&mut self, n: f64) {
        self.op(0x44);
        self.raw(&n.to_le_bytes());
    }
    pub fn simd(&mut self, n: usize) {
        self.imm(0xfd, n);
    }
    pub fn mem(&mut self, op: u8, offset: usize) {
        self.op(op);
        self.op(2);
        leb(&mut self.code, offset);
    }
    pub fn addr(&mut self, base: usize, i: usize) {
        self.get(base);
        self.get(i);
        self.int(2);
        self.op(0x74);
        self.op(0x6a);
    }
    pub fn inc(&mut self, idx: usize, n: i32) {
        self.get(idx);
        self.int(n);
        self.op(0x6a);
        self.set(idx);
    }
    pub fn block(&mut self) {
        self.raw(&[0x02, 0x40]);
    }
    pub fn start_loop(&mut self) {
        self.raw(&[0x03, 0x40]);
    }
    pub fn when(&mut self) {
        self.raw(&[0x04, 0x40]);
    }
    pub fn end(&mut self) {
        self.op(0x0b);
    }
    pub fn trap_if(&mut self) {
        self.when();
        self.op(0);
        self.end();
    }
    pub fn br_if(&mut self, depth: usize) {
        self.imm(0x0d, depth);
    }
    pub fn br(&mut self, depth: usize) {
        self.imm(0x0c, depth);
    }
    pub fn call(&mut self, i: usize) {
        self.imm(0x10, i);
    }
    /// Reject wrapped lengths and addresses before dereferencing any range.
    pub fn range(&mut self, ptr: usize, bytes: usize) {
        self.get(ptr);
        self.int(HEAP_BASE);
        self.op(0x49);
        self.trap_if();
        self.get(ptr);
        self.int(3);
        self.op(0x71);
        self.trap_if();
        self.get(ptr);
        self.raw(&[0x3f, 0]);
        self.int(16);
        self.op(0x74);
        self.get(bytes);
        self.op(0x6b);
        self.op(0x4b);
        self.trap_if();
    }
    pub fn byte_count(&mut self, len: usize) -> usize {
        let bytes = self.local(I32);
        self.get(len);
        self.int((MAX_BYTES - HEAP_BASE) / 4);
        self.op(0x4b);
        self.trap_if();
        self.get(len);
        self.int(2);
        self.op(0x74);
        self.tee(bytes);
        self.raw(&[0x3f, 0]);
        self.int(16);
        self.op(0x74);
        self.op(0x4b);
        self.trap_if();
        bytes
    }
}

#[derive(Default)]
pub struct Module(pub Vec<Func>);
impl Module {
    pub fn add(&mut self, f: Func) -> usize {
        let id = self.0.len();
        self.0.push(f);
        id
    }
    pub fn finish(self) -> Vec<u8> {
        let mut out = b"\0asm\x01\0\0\0".to_vec();
        let (mut types, mut funcs, mut memory, mut globals, mut exports, mut bodies) =
            (vec![], vec![], vec![1, 1, 2], vec![3], vec![], vec![]);
        // Two initial pages, 1 GiB ceiling. No imports, start function or data.
        leb(&mut memory, (MAX_BYTES >> 16) as usize);
        for val in [HEAP_BASE, 0, 0] {
            globals.extend([I32, 1, 0x41]);
            signed(&mut globals, val);
            globals.push(0x0b);
        }
        let n = self.0.len();
        leb(&mut types, n);
        leb(&mut funcs, n);
        leb(&mut bodies, n);
        leb(
            &mut exports,
            1 + self.0.iter().filter(|f| f.name.is_some()).count(),
        );
        blob(&mut exports, b"memory");
        exports.extend([2, 0]);
        for (i, mut f) in self.0.into_iter().enumerate() {
            types.push(0x60);
            blob(&mut types, &f.params);
            blob(&mut types, &f.results);
            leb(&mut funcs, i);
            if let Some(ref name) = f.name {
                blob(&mut exports, name.as_bytes());
                exports.push(0);
                leb(&mut exports, i);
            }
            let mut body = vec![];
            let chunks: Vec<_> = f.locals.chunk_by(|a, b| a == b).collect();
            leb(&mut body, chunks.len());
            for chunk in chunks {
                leb(&mut body, chunk.len());
                body.push(chunk[0]);
            }
            f.end();
            body.extend(f.code);
            blob(&mut bodies, &body);
        }
        for (id, s) in [
            (1, types),
            (3, funcs),
            (5, memory),
            (6, globals),
            (7, exports),
            (10, bodies),
        ] {
            out.push(id);
            blob(&mut out, &s);
        }
        out
    }
}
