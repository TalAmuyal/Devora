-- The embedded prompt editor's config (ADR-010), run with `-u` in place of the user's.

-- A killed editor would leave a swap file behind, and the next start would stop at its ATTENTION prompt.
vim.o.swapfile = false
-- No intro screen over the prompt.
vim.opt.shortmess:append("I")
-- A prompt is prose: wrap it at word boundaries.
vim.o.wrap = true
vim.o.linebreak = true
-- The composer around the editor shows what a status line would.
vim.o.laststatus = 0
vim.o.ruler = false
-- The prompt's completions (the host's) show as a menu, even of one, with nothing picked until <C-n> or <C-p>: Return
-- stays a newline.
vim.opt.completeopt = { "menuone", "noselect" }
