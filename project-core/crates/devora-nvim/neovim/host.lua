-- Devora's side of the embedded editor's RPC protocol, loaded with `--cmd` before the vendored config. Exposes
-- `DevoraHost` for the host's `nvim_exec_lua` calls.
local M = {}

-- Neovim serves RPC requests while the config is still running, so the host waits for this before it touches the
-- editor: a call made right after `nvim_ui_attach` raced the config.
vim.api.nvim_create_autocmd("VimEnter", {
	once = true,
	callback = function()
		vim.rpcnotify(0, "devora_ready")
	end,
})

DevoraHost = M
