-- SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
-- Official Neovim integration for Vuro v2.0 (`vuro-lsp`, `vuro-dap`, `vuro-fmt`, `vuro-doc`).

local M = {}

M.defaults = {
  lsp_cmd = { "vuro-lsp" },
  dap_cmd = "vuro-dap",
  fmt_cmd = "vuro-fmt",
  doc_cmd = "vuro-doc",
  format_on_save = false,
}

function M.setup(opts)
  local cfg = vim.tbl_deep_extend("force", {}, M.defaults, opts or {})
  vim.filetype.add({ extension = { vuro = "vuro" } })

  -- Register `vuro_lsp` with nvim-lspconfig if installed
  local ok_lsp, lspconfig = pcall(require, "lspconfig")
  if ok_lsp then
    local configs = require("lspconfig.configs")
    if not configs.vuro_lsp then
      configs.vuro_lsp = {
        default_config = {
          cmd = cfg.lsp_cmd,
          filetypes = { "vuro" },
          root_dir = lspconfig.util.root_pattern("vuro.toml", ".git"),
          single_file_support = true,
        },
      }
    end
    lspconfig.vuro_lsp.setup({})
  end

  -- Register `vuro` adapter with nvim-dap if installed
  local ok_dap, dap = pcall(require, "dap")
  if ok_dap then
    dap.adapters.vuro = { type = "executable", command = cfg.dap_cmd, args = {} }
    dap.configurations.vuro = {
      {
        type = "vuro",
        request = "launch",
        name = "Launch Vuro program",
        program = "${file}",
        stopOnEntry = false,
      },
    }
  end

  -- Canonical `:VuroFmt` command
  vim.api.nvim_create_user_command("VuroFmt", function()
    local file = vim.fn.expand("%:p")
    vim.fn.system({ cfg.fmt_cmd, "--write", file })
    vim.cmd("edit!")
  end, {})

  -- Documentation `:VuroDoc` command
  vim.api.nvim_create_user_command("VuroDoc", function(cmd)
    local out = (cmd.args ~= "" and cmd.args) or "target/vuro_doc"
    vim.fn.system({ cfg.doc_cmd, "--out", out, "." })
  end, { nargs = "?" })
end

return M
