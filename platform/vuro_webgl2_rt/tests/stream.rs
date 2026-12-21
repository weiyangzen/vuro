// SPDX-License-Identifier: Apache-2.0
use std::io::Write;
use std::process::{Command as Process, Stdio};
use vuro_webgl2_rt::{Command::*, *};
const LIMITS: Limits = Limits {
    memory_bytes: 65536,
    buffer_sizes: &[256, 64],
    pipeline_count: 2,
    feedback_count: 1,
    uniform_bindings: 8,
};
const BIND: Command = BindPipeline { pipeline: 0 };
const UPLOAD: Command = UploadSoaRange {
    buffer: 0,
    dst: 4,
    src: 1024,
    bytes: 17,
};
const UBO: Command = UpdateUbo {
    buffer: 1,
    binding: 2,
    dst: 0,
    src: 2048,
    bytes: 16,
};
const DRAW: Command = DrawInstanced {
    mode: 4,
    first: 0,
    count: 3,
    instances: 7,
};
const MULTI: Command = MultiDrawElements {
    mode: 4,
    index_type: 0x1403,
    counts: 256,
    offsets: 272,
    draws: 3,
};
const TF: Command = RunTransformFeedback {
    feedback: 0,
    first: 1,
    count: 8,
};

fn encoded() -> Vec<u8> {
    let mut buf = [0; 256];
    let mut e = Encoder::new(&mut buf, LIMITS).unwrap();
    for cmd in [
        UPLOAD,
        UPLOAD,
        UBO,
        UBO,
        BIND,
        BIND,
        DRAW,
        MULTI,
        BindPipeline { pipeline: 1 },
        TF,
        FencePace,
    ] {
        e.push(cmd).unwrap();
    }
    e.finish().unwrap().to_vec()
}

#[test]
fn round_trip_and_negative_streams() {
    let bytes = encoded();
    let info = validate(&bytes, LIMITS).unwrap();
    assert_eq!(
        info,
        Summary {
            commands: 11,
            draws: 5,
            uploads: 4,
            uploaded_bytes: 66,
            feedback_runs: 1,
            paced: true
        }
    );
    for i in 0..bytes.len() {
        assert!(validate(&bytes[..i], LIMITS).is_err());
    }
    for i in 0..HEADER {
        let mut bad = bytes.clone();
        bad[i] ^= 1;
        assert!(validate(&bad, LIMITS).is_err());
    }
    let mut bad = bytes;
    bad[HEADER] = 255;
    assert_eq!(validate(&bad, LIMITS), Err(Error::Opcode));
    let mut buf = [0; 128];
    let mut e = Encoder::new(&mut buf, LIMITS).unwrap();
    for cmd in [DRAW, TF, MULTI] {
        assert_eq!(e.push(cmd), Err(Error::MissingPipeline));
    }
    for cmd in [
        UploadSoaRange {
            buffer: 2,
            dst: 0,
            src: 0,
            bytes: 1,
        },
        UploadSoaRange {
            buffer: 0,
            dst: 255,
            src: 0,
            bytes: 2,
        },
        UploadSoaRange {
            buffer: 0,
            dst: 0,
            src: u32::MAX,
            bytes: 2,
        },
        UpdateUbo {
            buffer: 1,
            binding: 8,
            dst: 0,
            src: 0,
            bytes: 16,
        },
        UpdateUbo {
            buffer: 1,
            binding: 0,
            dst: 1,
            src: 0,
            bytes: 16,
        },
        BindPipeline { pipeline: 3 },
    ] {
        assert!(e.push(cmd).is_err());
    }
    e.push(BIND).unwrap();
    for cmd in [
        MultiDrawElements {
            mode: 7,
            index_type: 0x1403,
            counts: 0,
            offsets: 4,
            draws: 1,
        },
        MultiDrawElements {
            mode: 0,
            index_type: 0,
            counts: 0,
            offsets: 4,
            draws: 1,
        },
        MultiDrawElements {
            mode: 0,
            index_type: 0x1405,
            counts: 0,
            offsets: 5,
            draws: 1,
        },
        MultiDrawElements {
            mode: 0,
            index_type: 0x1403,
            counts: 0,
            offsets: 4,
            draws: u32::MAX,
        },
        DrawInstanced {
            mode: 0,
            first: 0,
            count: 0,
            instances: 1,
        },
        DrawInstanced {
            mode: 0,
            first: 0,
            count: 3,
            instances: 0,
        },
        RunTransformFeedback {
            feedback: 1,
            first: 0,
            count: 1,
        },
    ] {
        assert!(e.push(cmd).is_err());
    }
    e.push(FencePace).unwrap();
    assert_eq!(e.push(BIND), Err(Error::AfterFence));
    assert_eq!(validate(e.finish().unwrap(), LIMITS).unwrap().commands, 2);
}

#[test]
fn transaction_and_bounds() {
    let mut b = [0; 28];
    assert!(matches!(
        Encoder::new(&mut b[..19], LIMITS),
        Err(Error::Capacity)
    ));
    let mut e = Encoder::new(&mut b, LIMITS).unwrap();
    assert_eq!(e.push(UPLOAD), Err(Error::Capacity));
    e.push(BIND).unwrap();
    assert_eq!(e.push(FencePace), Err(Error::Capacity));
    assert_eq!(e.finish().unwrap().len(), 28);
    let bytes = encoded();
    let mut mem = vec![0; 65536];
    mem[..bytes.len()].copy_from_slice(&bytes);
    let n = bytes.len() as u32;
    validate_memory(&mem, 0, n, LIMITS).unwrap();
    assert_eq!(validate_memory(&mem, 3, n, LIMITS), Err(Error::Alignment));
    mem[272] = 3;
    assert_eq!(validate_memory(&mem, 0, n, LIMITS), Err(Error::Alignment));
    mem[259] = 128;
    assert_eq!(validate_memory(&mem, 0, n, LIMITS), Err(Error::Range));
}

#[test]
fn rust_to_esm() {
    let mut node = Process::new("node")
        .arg("tests/execute.mjs")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    node.stdin.take().unwrap().write_all(&encoded()).unwrap();
    assert!(node.wait().unwrap().success());
}
