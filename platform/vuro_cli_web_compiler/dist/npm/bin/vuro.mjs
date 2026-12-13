#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// `npx @vurolang/cli` launcher: resolves the platform-native Ring-0 `vuro` binary and forwards args.

import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const ext = process.platform === "win32" ? ".exe" : "";

function resolveBinary() {
  const candidates = [
    process.env.VURO_BIN,
    path.join(here, "..", "vendor", `${process.platform}-${process.arch}`, `vuro${ext}`),
    path.join(os.homedir(), ".vuro", "bin", `vuro${ext}`),
  ].filter(Boolean);

  for (const c of candidates) {
    if (fs.existsSync(c)) {
      return c;
    }
  }
  return `vuro${ext}`;
}

const bin = resolveBinary();
const res = spawnSync(bin, process.argv.slice(2), { stdio: "inherit" });
if (res.error) {
  if (res.error.code === "ENOENT") {
    console.error(
      "error: native `vuro` binary not found. Install via:\n" +
        "  curl -fsSL https://vurolang.com/install.sh | sh\n" +
        "or set VURO_BIN=/path/to/vuro",
    );
    process.exit(127);
  }
  console.error(`error: failed to execute '${bin}': ${res.error.message}`);
  process.exit(1);
}
process.exit(res.status ?? 1);
