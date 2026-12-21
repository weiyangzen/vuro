// SPDX-License-Identifier: Apache-2.0
//! VUROGL2 version 1. All fields little-endian. Both the encoder and the
//! validator work directly on caller-owned memory without heap allocation.
#![forbid(unsafe_code)]

pub const MAGIC: &[u8; 8] = b"VUROGL2\0";
pub const VERSION: u32 = 1;
pub const HEADER: usize = 20;
pub const UPLOAD_SOA_RANGE: u32 = 1;
pub const UPDATE_UBO: u32 = 2;
pub const BIND_PIPELINE: u32 = 3;
pub const DRAW_INSTANCED: u32 = 4;
pub const MULTI_DRAW_ELEMENTS: u32 = 5;
pub const RUN_TRANSFORM_FEEDBACK: u32 = 6;
pub const FENCE_PACE: u32 = 7;
const GL_MAX: u32 = i32::MAX as u32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Capacity,
    Header,
    Version,
    Length,
    Count,
    Opcode,
    Range,
    Alignment,
    Enum,
    MissingPipeline,
    AfterFence,
    Resource,
    Empty,
}
pub type Result<T> = std::result::Result<T, Error>;

/// Byte ranges refer to the same Wasm memory as the command buffer.
/// Pipeline, buffer and feedback IDs are zero-based resource indices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    UploadSoaRange {
        buffer: u32,
        dst: u32,
        src: u32,
        bytes: u32,
    },
    UpdateUbo {
        buffer: u32,
        binding: u32,
        dst: u32,
        src: u32,
        bytes: u32,
    },
    BindPipeline {
        pipeline: u32,
    },
    DrawInstanced {
        mode: u32,
        first: u32,
        count: u32,
        instances: u32,
    },
    MultiDrawElements {
        mode: u32,
        index_type: u32,
        counts: u32,
        offsets: u32,
        draws: u32,
    },
    RunTransformFeedback {
        feedback: u32,
        first: u32,
        count: u32,
    },
    FencePace,
}

impl Command {
    fn words(self) -> ([u32; 6], usize) {
        match self {
            Self::UploadSoaRange {
                buffer,
                dst,
                src,
                bytes,
            } => ([UPLOAD_SOA_RANGE, buffer, dst, src, bytes, 0], 5),
            Self::UpdateUbo {
                buffer,
                binding,
                dst,
                src,
                bytes,
            } => ([UPDATE_UBO, buffer, binding, dst, src, bytes], 6),
            Self::BindPipeline { pipeline } => ([BIND_PIPELINE, pipeline, 0, 0, 0, 0], 2),
            Self::DrawInstanced {
                mode,
                first,
                count,
                instances,
            } => ([DRAW_INSTANCED, mode, first, count, instances, 0], 5),
            Self::MultiDrawElements {
                mode,
                index_type,
                counts,
                offsets,
                draws,
            } => (
                [
                    MULTI_DRAW_ELEMENTS,
                    mode,
                    index_type,
                    counts,
                    offsets,
                    draws,
                ],
                6,
            ),
            Self::RunTransformFeedback {
                feedback,
                first,
                count,
            } => ([RUN_TRANSFORM_FEEDBACK, feedback, first, count, 0, 0], 4),
            Self::FencePace => ([FENCE_PACE, 0, 0, 0, 0, 0], 1),
        }
    }
    fn read(src: &[u8]) -> Result<(Self, usize)> {
        let op = word(src, 0)?;
        let command = match op {
            UPLOAD_SOA_RANGE => Self::UploadSoaRange {
                buffer: word(src, 1)?,
                dst: word(src, 2)?,
                src: word(src, 3)?,
                bytes: word(src, 4)?,
            },
            UPDATE_UBO => Self::UpdateUbo {
                buffer: word(src, 1)?,
                binding: word(src, 2)?,
                dst: word(src, 3)?,
                src: word(src, 4)?,
                bytes: word(src, 5)?,
            },
            BIND_PIPELINE => Self::BindPipeline {
                pipeline: word(src, 1)?,
            },
            DRAW_INSTANCED => Self::DrawInstanced {
                mode: word(src, 1)?,
                first: word(src, 2)?,
                count: word(src, 3)?,
                instances: word(src, 4)?,
            },
            MULTI_DRAW_ELEMENTS => Self::MultiDrawElements {
                mode: word(src, 1)?,
                index_type: word(src, 2)?,
                counts: word(src, 3)?,
                offsets: word(src, 4)?,
                draws: word(src, 5)?,
            },
            RUN_TRANSFORM_FEEDBACK => Self::RunTransformFeedback {
                feedback: word(src, 1)?,
                first: word(src, 2)?,
                count: word(src, 3)?,
            },
            FENCE_PACE => Self::FencePace,
            _ => return Err(Error::Opcode),
        };
        Ok((command, command.words().1 * 4))
    }
}

fn word(src: &[u8], i: usize) -> Result<u32> {
    let bytes = src.get(i * 4..i * 4 + 4).ok_or(Error::Length)?;
    Ok(u32::from_le_bytes(bytes.try_into().unwrap()))
}
fn put(out: &mut [u8], i: usize, x: u32) {
    out[i * 4..i * 4 + 4].copy_from_slice(&x.to_le_bytes());
}

/// Registry capacities, in bytes. JS additionally checks the actual WebGL
/// resource objects and the multi-draw arrays before any submission.
#[derive(Clone, Copy, Debug)]
pub struct Limits<'a> {
    pub memory_bytes: u32,
    pub buffer_sizes: &'a [u32],
    pub pipeline_count: u32,
    pub feedback_count: u32,
    pub uniform_bindings: u32,
}

fn range(offset: u32, n: u32, limit: u32) -> Result<()> {
    if n == 0 || offset.checked_add(n).is_none_or(|end| end > limit) {
        Err(Error::Range)
    } else {
        Ok(())
    }
}
fn aligned(v: u32) -> Result<()> {
    if v & 3 != 0 {
        Err(Error::Alignment)
    } else {
        Ok(())
    }
}
fn mode(m: u32) -> Result<()> {
    if m > 6 {
        Err(Error::Enum)
    } else {
        Ok(())
    }
}
fn index_size(t: u32) -> Result<u32> {
    match t {
        0x1401 => Ok(1),
        0x1403 => Ok(2),
        0x1405 => Ok(4),
        _ => Err(Error::Enum),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub commands: u32,
    pub draws: u32,
    pub uploads: u32,
    pub uploaded_bytes: u64,
    pub feedback_runs: u32,
    pub paced: bool,
}
#[derive(Clone, Copy, Default)]
struct State {
    info: Summary,
    bound: bool,
}
impl State {
    fn accept(&mut self, c: Command, l: Limits<'_>) -> Result<()> {
        use Command::*;
        if self.info.paced {
            return Err(Error::AfterFence);
        }
        if matches!(
            c,
            DrawInstanced { .. } | MultiDrawElements { .. } | RunTransformFeedback { .. }
        ) && !self.bound
        {
            return Err(Error::MissingPipeline);
        }
        let info = &mut self.info;
        match c {
            UploadSoaRange {
                buffer,
                dst,
                src,
                bytes,
            }
            | UpdateUbo {
                buffer,
                dst,
                src,
                bytes,
                ..
            } => {
                let capacity = *l.buffer_sizes.get(buffer as usize).ok_or(Error::Resource)?;
                range(dst, bytes, capacity)?;
                range(src, bytes, l.memory_bytes)?;
                if let UpdateUbo { binding, .. } = c {
                    if binding >= l.uniform_bindings {
                        return Err(Error::Resource);
                    }
                    aligned(dst | src | bytes)?;
                }
                info.uploads += 1;
                info.uploaded_bytes += u64::from(bytes);
            }
            BindPipeline { pipeline } => {
                if pipeline >= l.pipeline_count {
                    return Err(Error::Resource);
                }
                self.bound = true;
            }
            DrawInstanced {
                mode: m,
                first,
                count,
                instances,
            } => {
                mode(m)?;
                range(first, count, GL_MAX)?;
                range(0, instances, GL_MAX)?;
                info.draws = info.draws.checked_add(1).ok_or(Error::Range)?;
            }
            MultiDrawElements {
                mode: m,
                index_type,
                counts,
                offsets,
                draws,
            } => {
                mode(m)?;
                index_size(index_type)?;
                aligned(counts | offsets)?;
                let size = draws.checked_mul(4).ok_or(Error::Range)?;
                range(counts, size, l.memory_bytes)?;
                range(offsets, size, l.memory_bytes)?;
                info.draws = info.draws.checked_add(draws).ok_or(Error::Range)?;
            }
            RunTransformFeedback {
                feedback,
                first,
                count,
            } => {
                if feedback >= l.feedback_count {
                    return Err(Error::Resource);
                }
                range(first, count, GL_MAX)?;
                info.feedback_runs += 1;
                info.draws = info.draws.checked_add(1).ok_or(Error::Range)?;
            }
            FencePace => info.paced = true,
        }
        info.commands += 1;
        Ok(())
    }
}

pub struct Encoder<'a> {
    out: &'a mut [u8],
    len: usize,
    limits: Limits<'a>,
    state: State,
}
impl<'a> Encoder<'a> {
    pub fn new(out: &'a mut [u8], limits: Limits<'a>) -> Result<Self> {
        if out.len() < HEADER {
            return Err(Error::Capacity);
        }
        out[..HEADER].fill(0);
        Ok(Self {
            out,
            len: HEADER,
            limits,
            state: State::default(),
        })
    }
    /// Commits a whole command or leaves length and state unchanged.
    pub fn push(&mut self, c: Command) -> Result<()> {
        let (words, n) = c.words();
        let end = self.len.checked_add(n * 4).ok_or(Error::Capacity)?;
        if end > self.out.len() || end > u32::MAX as usize {
            return Err(Error::Capacity);
        }
        let mut next = self.state;
        next.accept(c, self.limits)?;
        for (i, w) in words[..n].iter().enumerate() {
            put(&mut self.out[self.len..], i, *w);
        }
        self.state = next;
        self.len = end;
        Ok(())
    }
    pub fn finish(self) -> Result<&'a [u8]> {
        if self.state.info.commands == 0 {
            return Err(Error::Empty);
        }
        self.out[..8].copy_from_slice(MAGIC);
        put(self.out, 2, VERSION);
        put(self.out, 3, self.len as u32);
        put(self.out, 4, self.state.info.commands);
        Ok(&self.out[..self.len])
    }
}

pub fn validate(stream: &[u8], limits: Limits<'_>) -> Result<Summary> {
    walk(stream, limits, None)
}

/// Full preflight, including the signed counts and index byte offsets in memory.
pub fn validate_memory(
    memory: &[u8],
    offset: u32,
    bytes: u32,
    limits: Limits<'_>,
) -> Result<Summary> {
    aligned(offset)?;
    if memory.len() < limits.memory_bytes as usize {
        return Err(Error::Range);
    }
    range(offset, bytes, limits.memory_bytes)?;
    walk(
        &memory[offset as usize..(offset + bytes) as usize],
        limits,
        Some(memory),
    )
}

fn walk(stream: &[u8], limits: Limits<'_>, memory: Option<&[u8]>) -> Result<Summary> {
    if stream.len() < HEADER || &stream[..8] != MAGIC {
        return Err(Error::Header);
    }
    if word(stream, 2)? != VERSION {
        return Err(Error::Version);
    }
    if word(stream, 3)? as usize != stream.len() || stream.len() % 4 != 0 {
        return Err(Error::Length);
    }
    let count = word(stream, 4)?;
    if count == 0 {
        return Err(Error::Empty);
    }
    let mut s = State::default();
    let mut rest = &stream[HEADER..];
    while !rest.is_empty() {
        let (command, size) = Command::read(rest)?;
        s.accept(command, limits)?;
        if let (
            Some(mem),
            Command::MultiDrawElements {
                index_type,
                counts,
                offsets,
                draws,
                ..
            },
        ) = (memory, command)
        {
            let align = index_size(index_type)?;
            for i in 0..draws as usize {
                let count = word(&mem[counts as usize..], i)?;
                let off = word(&mem[offsets as usize..], i)?;
                if count > GL_MAX || off > GL_MAX {
                    return Err(Error::Range);
                }
                if off % align != 0 {
                    return Err(Error::Alignment);
                }
            }
        }
        rest = &rest[size..];
    }
    if count != s.info.commands {
        return Err(Error::Count);
    }
    Ok(s.info)
}
