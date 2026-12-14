-- Neovim for the screenshots stage: a built-in light colour scheme in true colour, undercurl
-- diagnostics injected without any language server. Read from $XDG_CONFIG_HOME/nvim, which
-- the stage points at its scratch directory; never the developer's own configuration.
vim.o.termguicolors = true
vim.o.background = "light"
vim.cmd.colorscheme("default")
vim.o.number = true
vim.o.cursorline = true
vim.o.swapfile = false
vim.o.shadafile = "NONE"
vim.o.showmode = false
vim.opt.shortmess:append("I")
vim.o.signcolumn = "yes"
vim.o.wrap = false
vim.o.scrolloff = 0

-- Let the terminal profile's background show through.
for _, group in ipairs({ "Normal", "NormalNC", "SignColumn", "LineNr", "EndOfBuffer" }) do
  vim.api.nvim_set_hl(0, group, { bg = "NONE" })
end
vim.api.nvim_set_hl(0, "DiagnosticUnderlineError", { undercurl = true, sp = "#d20f39" })
vim.api.nvim_set_hl(0, "DiagnosticUnderlineWarn", { undercurl = true, sp = "#df8e1d" })
vim.diagnostic.config({ virtual_text = false, underline = true, signs = true, update_in_insert = false })

vim.api.nvim_create_autocmd("VimEnter", {
  callback = function()
    local ns = vim.api.nvim_create_namespace("demo")
    vim.diagnostic.set(ns, 0, {
      { lnum = 1, col = 4, end_lnum = 1, end_col = 22, severity = vim.diagnostic.severity.WARN,
        message = "unused import: `std::time::Instant`", source = "rustc" },
      { lnum = 12, col = 21, end_lnum = 12, end_col = 33, severity = vim.diagnostic.severity.ERROR,
        message = "cannot find function `cell` in module `render`", source = "rustc" },
    })
    vim.api.nvim_win_set_cursor(0, { 13, 21 })
  end,
})
