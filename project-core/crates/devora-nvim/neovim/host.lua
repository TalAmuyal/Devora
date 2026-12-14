-- Devora's side of the embedded editor's RPC protocol, loaded with `--cmd` before the vendored config. Exposes
-- `DevoraHost` for the host's `nvim_exec_lua` calls, and notifies the host with `devora_*` notifications.
local M = {}

-- Neovim serves RPC requests while the config is still running, so the host waits for this before it touches the
-- editor: a call made right after `nvim_ui_attach` raced the config.
vim.api.nvim_create_autocmd("VimEnter", {
	once = true,
	callback = function()
		vim.rpcnotify(0, "devora_ready")
	end,
})

-- The prompt's buffer, once `setup_prompt` has made it.
local prompt

local function prompt_text()
	return table.concat(vim.api.nvim_buf_get_lines(prompt, 0, -1, false), "\n")
end

-- The host sends the text and, once it's sent, empties the prompt (`set_text`): a prompt that can't be sent yet keeps
-- its text.
function M.send()
	-- Sent from the command line (`:` then Control+Return), which is left unrun.
	if vim.fn.mode() == "c" then
		vim.api.nvim_feedkeys(vim.keycode("<C-c>"), "n", false)
	end
	vim.rpcnotify(0, "devora_send", prompt_text())
end

function M.discard()
	if prompt_text() == "" then
		return
	end
	-- An ordinary change, so that `u` brings the text back.
	vim.api.nvim_buf_set_lines(prompt, 0, -1, false, {})
	vim.api.nvim_echo({ { "Draft discarded. Press u to bring it back." } }, false, {})
end

-- Replaces the prompt's text from the host (the draft was sent, or changed outside the editor), as one change.
function M.set_text(text)
	vim.api.nvim_buf_set_lines(prompt, 0, -1, false, vim.split(text, "\n", { plain = true }))
end

-- Whether a command that closes the current window would end the editor: the last window of the last tab page.
-- Floating windows don't count, and closing one never ends it.
local function closing_ends_editor()
	if vim.api.nvim_win_get_config(0).relative ~= "" then
		return false
	end
	if #vim.api.nvim_list_tabpages() > 1 then
		return false
	end
	for _, win in ipairs(vim.api.nvim_tabpage_list_wins(0)) do
		if win ~= vim.api.nvim_get_current_win() and vim.api.nvim_win_get_config(win).relative == "" then
			return false
		end
	end
	return true
end

-- The quit commands, by their full names (`nvim_parse_cmd` expands abbreviations): what each does to the prompt, and
-- whether it acts on every window. A quit command acts on the prompt only when it would end the editor; one that
-- would close only one of several windows does just that, as in Vim.
local QUIT_COMMANDS = {
	quit = { action = "discard" },
	wq = { action = "send" },
	xit = { action = "send" },
	exit = { action = "send" },
	qall = { action = "discard", all = true },
	quitall = { action = "discard", all = true },
	wqall = { action = "send", all = true },
	xall = { action = "send", all = true },
}

-- What a quit command does here, or nil to let Neovim run it.
local function quit_action(name)
	local command = QUIT_COMMANDS[name]
	if command and (command.all or closing_ends_editor()) then
		return command
	end
end

local function act(command)
	if command.all then
		vim.cmd("silent! tabonly!")
		vim.cmd("silent! only!")
	end
	if command.action == "send" then
		M.send()
	else
		M.discard()
	end
end

-- Reads each `:` command as it's run, and aborts the quit commands that would end the editor, acting on the prompt
-- instead. Everything else, `:w` included, runs as usual.
local function on_cmdline_leave()
	if vim.v.event.abort then
		return
	end
	local ok, parsed = pcall(vim.api.nvim_parse_cmd, vim.fn.getcmdline(), {})
	-- `:w | q` and the like run as typed: only the first command would be read here.
	if not ok or (parsed.nextcmd or "") ~= "" then
		return
	end
	local command = quit_action(parsed.cmd)
	if not command then
		return
	end
	-- Through Vimscript: in Lua, `vim.v.event` is a copy, and setting its `abort` leaves the command to run.
	vim.cmd("let v:event.abort = v:true")
	vim.schedule(function()
		act(command)
	end)
end

-- Makes the current buffer the prompt, holding `text`, and tells the user `notice` if there is one.
--
-- `:w` only marks the buffer as saved (`acwrite`, whose write is ours): the host keeps the draft as it changes.
function M.setup_prompt(text, notice)
	prompt = vim.api.nvim_get_current_buf()
	vim.api.nvim_buf_set_name(prompt, "Devora prompt")
	vim.bo[prompt].buftype = "acwrite"
	vim.bo[prompt].bufhidden = "hide"
	vim.bo[prompt].swapfile = false
	vim.bo[prompt].filetype = "markdown"
	-- The text the editor starts with isn't a change: `u` doesn't take it away.
	local undolevels = vim.bo[prompt].undolevels
	vim.bo[prompt].undolevels = -1
	M.set_text(text)
	vim.bo[prompt].undolevels = undolevels
	vim.bo[prompt].modified = false

	vim.api.nvim_create_autocmd("BufWriteCmd", {
		buffer = prompt,
		callback = function()
			vim.bo[prompt].modified = false
		end,
	})
	vim.api.nvim_create_autocmd("CmdlineLeave", { pattern = ":", callback = on_cmdline_leave })

	local function quit_key(name, fallback)
		return function()
			local command = quit_action(name)
			if command then
				act(command)
			else
				vim.cmd(fallback)
			end
		end
	end
	vim.keymap.set("n", "ZZ", quit_key("xit", "xit"), { desc = "Send the prompt" })
	vim.keymap.set("n", "ZQ", quit_key("quit", "quit!"), { desc = "Discard the draft" })
	-- The host turns Control+Return and Command+Return into these keys, so they reach the editor in order with the
	-- keys typed before them.
	for _, key in ipairs({ "<C-CR>", "<D-CR>" }) do
		vim.keymap.set({ "n", "i", "v", "s", "o", "c" }, key, M.send, { desc = "Send the prompt" })
	end

	-- A nil over RPC arrives as `vim.NIL`, which is true.
	if notice ~= nil and notice ~= vim.NIL then
		vim.api.nvim_echo({ { notice } }, false, {})
	end
end

DevoraHost = M
