// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"use strict";
const cp = require("child_process");
const vscode = require("vscode");

let lspProc = null;

function activate(context) {
  const cfg = vscode.workspace.getConfiguration("vuro");
  const lspPath = cfg.get("lsp.path", "vuro-lsp");
  const dapPath = cfg.get("dap.path", "vuro-dap");
  const fmtPath = cfg.get("fmt.path", "vuro-fmt");

  // Register vuro-dap executable factory for VS Code Debugger
  context.subscriptions.push(
    vscode.debug.registerDebugAdapterDescriptorFactory("vuro", {
      createDebugAdapterDescriptor() {
        return new vscode.DebugAdapterExecutable(dapPath, []);
      },
    })
  );

  // Register canonical idempotent `vuro-fmt --stdin` document formatter
  context.subscriptions.push(
    vscode.languages.registerDocumentFormattingEditProvider("vuro", {
      provideDocumentFormattingEdits(document) {
        const res = cp.spawnSync(fmtPath, ["--stdin"], {
          input: document.getText(),
          encoding: "utf8",
        });
        if (res.status !== 0 || !res.stdout) return [];
        const fullRange = new vscode.Range(
          document.positionAt(0),
          document.positionAt(document.getText().length)
        );
        return [vscode.TextEdit.replace(fullRange, res.stdout)];
      },
    })
  );

  // Launch `vuro-lsp` stdio server
  lspProc = cp.spawn(lspPath, [], { stdio: ["pipe", "pipe", "pipe"] });
  context.subscriptions.push({
    dispose() {
      if (lspProc && !lspProc.killed) lspProc.kill();
    },
  });
}

function deactivate() {
  if (lspProc && !lspProc.killed) lspProc.kill();
}

module.exports = { activate, deactivate };
