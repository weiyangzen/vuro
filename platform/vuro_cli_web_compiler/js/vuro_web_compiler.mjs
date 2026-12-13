// SPDX-License-Identifier: Apache-2.0
// Zero-dependency ES module wrapper for `vuro_web_compiler.wasm` (browser & Node.js >=20).

const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8");

/**
 * Instantiate the Ring-0 `vuro_web_compiler.wasm` browser compiler.
 * @param {Uint8Array | ArrayBuffer | WebAssembly.Module | Response} wasmInput
 */
export async function loadVuroWebCompiler(wasmInput) {
  let instance;
  if (wasmInput instanceof WebAssembly.Module) {
    instance = await WebAssembly.instantiate(wasmInput, {});
  } else if (typeof Response !== "undefined" && wasmInput instanceof Response) {
    if (typeof WebAssembly.instantiateStreaming === "function") {
      try {
        ({ instance } = await WebAssembly.instantiateStreaming(wasmInput.clone(), {}));
      } catch {
        const buf = await wasmInput.arrayBuffer();
        ({ instance } = await WebAssembly.instantiate(buf, {}));
      }
    } else {
      const buf = await wasmInput.arrayBuffer();
      ({ instance } = await WebAssembly.instantiate(buf, {}));
    }
  } else {
    ({ instance } = await WebAssembly.instantiate(wasmInput, {}));
  }

  const ex = instance.exports;

  function readBytes(ptr, len) {
    if (len === 0) return new Uint8Array(0);
    return new Uint8Array(ex.memory.buffer, ptr, len).slice();
  }

  function readText(ptr, len) {
    if (len === 0) return "";
    return decoder.decode(new Uint8Array(ex.memory.buffer, ptr, len));
  }

  function withUtf8(str, fn) {
    const bytes = encoder.encode(str);
    const len = bytes.length;
    const ptr = len > 0 ? ex.vuro_web_alloc(len) : 0;
    try {
      if (len > 0) {
        new Uint8Array(ex.memory.buffer, ptr, len).set(bytes);
      }
      return fn(ptr, len);
    } finally {
      if (len > 0 && ptr !== 0) {
        ex.vuro_web_free(ptr, len);
      }
    }
  }

  function readResultBytes() {
    return readBytes(ex.vuro_web_result_ptr(), ex.vuro_web_result_len());
  }

  function readResultText() {
    return readText(ex.vuro_web_result_ptr(), ex.vuro_web_result_len());
  }

  function readMetaJson() {
    const txt = readText(ex.vuro_web_meta_ptr(), ex.vuro_web_meta_len());
    return txt ? JSON.parse(txt) : null;
  }

  function parseJsonOrRaw(txt) {
    try {
      return JSON.parse(txt);
    } catch {
      return { raw: txt };
    }
  }

  return {
    exports: ex,

    version() {
      return readText(ex.vuro_web_version_ptr(), ex.vuro_web_version_len());
    },

    checkJson(source) {
      return withUtf8(source, (ptr, len) => {
        const rc = ex.vuro_web_check_json(ptr, len);
        return { ok: rc === 0, code: rc, report: parseJsonOrRaw(readResultText()) };
      });
    },

    verifyIrJson(source) {
      return withUtf8(source, (ptr, len) => {
        const rc = ex.vuro_web_verify_ir_json(ptr, len);
        return { ok: rc === 0, code: rc, report: parseJsonOrRaw(readResultText()) };
      });
    },

    compileWasm(source) {
      return withUtf8(source, (ptr, len) => {
        const rc = ex.vuro_web_compile_wasm(ptr, len);
        if (rc === 0) {
          return { ok: true, wasmBytes: readResultBytes(), meta: readMetaJson(), error: null };
        }
        return { ok: false, wasmBytes: null, meta: null, error: parseJsonOrRaw(readResultText()) };
      });
    },

    compileDts(source) {
      return withUtf8(source, (ptr, len) => {
        const rc = ex.vuro_web_compile_dts(ptr, len);
        if (rc === 0) {
          return { ok: true, dts: readResultText(), meta: readMetaJson(), error: null };
        }
        return { ok: false, dts: null, meta: null, error: parseJsonOrRaw(readResultText()) };
      });
    },

    compileVrb2(source) {
      return withUtf8(source, (ptr, len) => {
        const rc = ex.vuro_web_compile_vrb2(ptr, len);
        if (rc === 0) {
          return { ok: true, vrb2Bytes: readResultBytes(), meta: readMetaJson(), error: null };
        }
        return { ok: false, vrb2Bytes: null, meta: null, error: parseJsonOrRaw(readResultText()) };
      });
    },

    compileWgsl(source) {
      return withUtf8(source, (ptr, len) => {
        const rc = ex.vuro_web_compile_wgsl(ptr, len);
        if (rc === 0) {
          return { ok: true, wgsl: readResultText(), manifest: readMetaJson(), error: null };
        }
        return { ok: false, wgsl: null, manifest: null, error: parseJsonOrRaw(readResultText()) };
      });
    },

    formatSource(source) {
      return withUtf8(source, (ptr, len) => {
        const rc = ex.vuro_web_fmt(ptr, len);
        if (rc === 0) {
          return { ok: true, formatted: readResultText(), error: null };
        }
        return { ok: false, formatted: null, error: parseJsonOrRaw(readResultText()) };
      });
    },

    evalRef(source, fnName = "") {
      return withUtf8(source, (sPtr, sLen) =>
        withUtf8(fnName, (fPtr, fLen) => {
          const rc = ex.vuro_web_eval_json(sPtr, sLen, fPtr, fLen);
          const payload = parseJsonOrRaw(readResultText());
          return rc === 0
            ? { ok: true, result: payload, error: null }
            : { ok: false, result: null, error: payload };
        }),
      );
    },
  };
}
