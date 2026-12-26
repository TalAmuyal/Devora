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

local function log(message)
	vim.rpcnotify(0, "devora_log", message)
end

-- Neovim writes its ShaDa file (registers, histories, marks) as it exits, after every VimLeavePre, and an error then
-- makes it wait for a key: one whose host is gone waits forever, deaf to SIGTERM. So it's written here, where an error
-- is caught, and the exit is left with none to write.
vim.api.nvim_create_autocmd("VimLeavePre", {
	callback = function()
		local ok, error = pcall(vim.cmd, "wshada")
		if not ok then
			log("couldn't write Neovim's ShaDa file: " .. tostring(error))
		end
		vim.o.shada = ""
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

-- Sets `text` as where the prompt starts: not a change, so `u` doesn't take it away, and any history before it is gone.
local function start_text(text)
	local undolevels = vim.bo[prompt].undolevels
	vim.bo[prompt].undolevels = -1
	M.set_text(text)
	vim.bo[prompt].undolevels = undolevels
	vim.bo[prompt].modified = false
end

-- A draft's undo history and cursor, kept between runs of the editor so that a draft comes back from a crash or a
-- relaunch with them; its text is the host's to keep. One pair of files per draft, named by its key's SHA-256: a key
-- holds a profile's path, which encoded in full outgrew the file system's 255-byte names, and characters replaced
-- would make two keys share a history. They hold what the user deleted and sent too, and are deleted once unused for
-- `DRAFT_DAYS`.
local DRAFT_DAYS = 30
local drafts_dir = vim.fn.stdpath("state") .. "/drafts"
-- The current draft's files, and the `changedtick` its history was last written at.
local draft
local draft_timer
-- How long typing stops before the change being typed is closed and written (`save_draft`): every pause that closed it
-- would make `u` undo a sentence a few words at a time, while a crash within this of the last key, in the middle of an
-- insert, is rare, and loses that draft's history only, never its text.
local TYPING_QUIET_MS = 2000
local typing_timer

-- Writes the cursor, and the history if the text changed since it was last written: `:wundo` rewrites the whole
-- history, which a cursor move alone doesn't need. In insert or replace mode, the history only when `close_typing`
-- says so, closing the change being typed first (setting 'undolevels' to itself breaks the undo sequence, as `<C-g>u`
-- does): unclosed, it isn't in the history written, whose text then isn't the one the host keeps, and Neovim would
-- refuse the whole history after a crash.
-- Each file is written under a temporary name and renamed over the one kept, so that a file that exists is complete:
-- `:wundo` deletes the file it replaces first, and fills the new one only as it closes it.
local function save_draft(close_typing)
	-- Neovim ending on its own unloads the buffer before VimLeavePre: its history would be written empty.
	if not draft or not vim.api.nvim_buf_is_loaded(prompt) then
		return
	end
	vim.fn.mkdir(drafts_dir, "p")
	local window = vim.fn.bufwinid(prompt)
	if window ~= -1 then
		local cursor = vim.api.nvim_win_get_cursor(window)
		vim.fn.writefile({ vim.json.encode({ line = cursor[1], col = cursor[2] }) }, draft.cursor .. ".tmp")
		assert(vim.uv.fs_rename(draft.cursor .. ".tmp", draft.cursor))
	end
	local tick = vim.api.nvim_buf_get_changedtick(prompt)
	local typing = vim.api.nvim_get_mode().mode:match("^[iR]")
	if tick ~= draft.tick and (close_typing or not typing) then
		vim.api.nvim_buf_call(prompt, function()
			if typing then
				vim.cmd("let &l:undolevels = &l:undolevels")
			end
			vim.cmd("wundo! " .. vim.fn.fnameescape(draft.undo .. ".tmp"))
		end)
		-- Without a history `:wundo!` writes nothing, after deleting what a kill left under the temporary name; the one
		-- kept before is for other text.
		if vim.uv.fs_stat(draft.undo .. ".tmp") then
			assert(vim.uv.fs_rename(draft.undo .. ".tmp", draft.undo))
		else
			vim.uv.fs_unlink(draft.undo)
		end
		draft.tick = tick
	end
end

-- A save that fails is logged, not raised: a Lua error would show as output, and the host spends the next key (an
-- Escape leaving insert mode, say) on closing it.
local function save_draft_logged(close_typing)
	local ok, error = pcall(save_draft, close_typing)
	if not ok then
		log("couldn't keep the prompt draft's undo history and cursor: " .. tostring(error))
	end
end

-- Saves everything, the change being typed included: the last chance to.
local function save_draft_all()
	save_draft_logged(true)
end

-- The host saves before it shuts Neovim down, since VimLeavePre comes too late.
M.save_draft = save_draft_all

-- After the last change or move, so typing writes once it pauses; a kill loses at most that pause, as the text does.
-- In insert or replace mode, the change being typed waits for `TYPING_QUIET_MS` without a key.
local function save_draft_soon()
	draft_timer = draft_timer or vim.uv.new_timer()
	draft_timer:stop()
	draft_timer:start(250, 0, vim.schedule_wrap(function()
		save_draft_logged(false)
	end))
	typing_timer = typing_timer or vim.uv.new_timer()
	typing_timer:stop()
	if vim.api.nvim_get_mode().mode:match("^[iR]") then
		typing_timer:start(TYPING_QUIET_MS, 0, vim.schedule_wrap(save_draft_all))
	end
end

-- Makes `key` the current draft, and brings back its history and cursor if it has them. Neovim refuses a history
-- whose text isn't the buffer's (it checks a hash of it), which a crash between the host's save of the text and this
-- one's of the history can cause: the draft then starts with its text alone, and the log says so, since a refusal
-- every time would mean the text doesn't come back as it was written.
local function load_draft(key)
	local name = vim.fn.sha256(key)
	draft = { undo = drafts_dir .. "/" .. name .. ".undo", cursor = drafts_dir .. "/" .. name .. ".cursor" }
	if vim.fn.filereadable(draft.undo) == 1 then
		vim.api.nvim_buf_call(prompt, function()
			vim.cmd("silent! rundo " .. vim.fn.fnameescape(draft.undo))
		end)
		-- `:wundo` writes nothing without a history, so a file that loaded leaves one.
		if vim.fn.undotree(prompt).seq_last == 0 then
			log("the prompt draft's undo history doesn't match its text, so it starts without one")
			-- Its cursor was for that other text too.
			draft.tick = vim.api.nvim_buf_get_changedtick(prompt)
			return
		end
	end
	local ok, saved = pcall(function()
		return vim.json.decode(table.concat(vim.fn.readfile(draft.cursor), ""))
	end)
	local window = vim.fn.bufwinid(prompt)
	if ok and type(saved) == "table" and window ~= -1 then
		local line = math.min(math.max(tonumber(saved.line) or 1, 1), vim.api.nvim_buf_line_count(prompt))
		local length = #vim.api.nvim_buf_get_lines(prompt, line - 1, line, false)[1]
		vim.api.nvim_win_set_cursor(window, { line, math.min(math.max(tonumber(saved.col) or 0, 0), length) })
	end
	draft.tick = vim.api.nvim_buf_get_changedtick(prompt)
end

-- Deletes the drafts' files unused for `DRAFT_DAYS`: only those, directly in the drafts directory, and never through
-- a link, since it runs on the user's own app state at each start. A draft's two go together, once both are that old,
-- since moving the cursor rewrites only one of them, with what a kill mid-write left under the temporary names.
local function prune_drafts()
	if vim.fn.isdirectory(drafts_dir) == 0 then
		return
	end
	local oldest = os.time() - DRAFT_DAYS * 86400
	local drafts = {}
	for name, kind in vim.fs.dir(drafts_dir) do
		local base = kind == "file" and (name:match("^(.*)%.undo$") or name:match("^(.*)%.cursor$")
			or name:match("^(.*)%.undo%.tmp$") or name:match("^(.*)%.cursor%.tmp$"))
		local stat = base and vim.uv.fs_lstat(drafts_dir .. "/" .. name)
		if stat and stat.type == "file" then
			drafts[base] = drafts[base] or { paths = {}, newest = 0 }
			table.insert(drafts[base].paths, drafts_dir .. "/" .. name)
			drafts[base].newest = math.max(drafts[base].newest, stat.mtime.sec)
		end
	end
	for _, files in pairs(drafts) do
		if files.newest < oldest then
			for _, path in ipairs(files.paths) do
				os.remove(path)
			end
		end
	end
end

-- The prompt is now the draft `key` (none: no draft is kept), holding `text`: the current draft's files are written
-- first, and the new one starts with its own history, not the previous draft's.
function M.switch_draft(key, text)
	save_draft_all()
	draft = nil
	start_text(text)
	if key ~= nil and key ~= vim.NIL then
		load_draft(key)
	end
end

-- Completion of the prompt (`devora_complete`): `/` at the very start of the prompt completes a slash command, which
-- Claude Code runs only there, and `@` at the start of a word a path in the agent's space. The host is asked with a
-- notification, never a request, since a request would hold Neovim until the answer, and listing a large tree takes
-- a while; it answers with `complete_answer`, and an answer that is no longer the latest, or whose word the cursor has
-- left, is dropped. Each key asks again, so the host matches as it means to (a path's component too), rather than
-- Neovim narrowing the last answer by its prefix.
local completion = { id = 0 }

-- What the cursor is completing, or nil: the kind, the word's start (a 1-based byte column, after the trigger), and the
-- text typed after the trigger.
local function completion_context()
	if vim.api.nvim_get_current_buf() ~= prompt or not vim.api.nvim_get_mode().mode:match("^i") then
		return nil
	end
	local row, col = unpack(vim.api.nvim_win_get_cursor(0))
	local before = vim.api.nvim_get_current_line():sub(1, col)
	local typed = row == 1 and before:match("^/(%S*)$")
	if typed then
		return { kind = "command", row = row, start = 2, typed = typed }
	end
	-- A path with a space in it is written quoted (`@"my notes.txt"`), which Claude Code reads as one path; its word
	-- starts at the quote.
	for _, form in ipairs({ { pattern = '()@"([^"]*)$', quoted = true }, { pattern = "()@(%S*)$", quoted = false } }) do
		local at, path = before:match(form.pattern)
		if at and (at == 1 or before:sub(at - 1, at - 1):match("%s")) then
			return { kind = "path", row = row, start = at + 1, typed = path, quoted = form.quoted }
		end
	end
	return nil
end

local function ask_completion()
	-- An item picked with <C-n> or <C-p> changes the text too; asking then would replace the menu being cycled.
	if vim.fn.pumvisible() == 1 and vim.fn.complete_info({ "selected" }).selected ~= -1 then
		return
	end
	local context = completion_context()
	completion.id = completion.id + 1
	completion.context = context
	if context then
		vim.rpcnotify(0, "devora_complete", completion.id, context.kind, context.typed)
	end
end

-- The host's answer to request `id`: `items`, each `{ word, description, hint }`, shown in the popup menu if the
-- request is still the latest and the cursor still in its word. A failure is logged, never raised (see `CLAUDE.md`).
function M.complete_answer(id, items)
	local ok, error = pcall(function()
		local asked = completion.context
		if id ~= completion.id or not asked then
			return
		end
		-- An item of the open menu is picked (<C-n>, <C-p>), as `ask_completion` checks: showing the answer would rebuild
		-- the menu with nothing picked, and <C-y> would then accept nothing.
		if vim.fn.pumvisible() == 1 and vim.fn.complete_info({ "selected" }).selected ~= -1 then
			return
		end
		local now = completion_context()
		if not now or now.kind ~= asked.kind or now.row ~= asked.row or now.start ~= asked.start then
			return
		end
		local entries = {}
		for _, item in ipairs(items) do
			local word = item.word
			-- Quoted when it has a space, or in a quoted word: closed after a file, left open after a directory, whose
			-- paths come next.
			if now.kind == "path" and (now.quoted or word:match("%s")) then
				word = '"' .. word .. (word:sub(-1) == "/" and "" or '"')
			end
			local abbr = item.word
			if item.hint ~= nil and item.hint ~= "" then
				abbr = abbr .. " " .. item.hint
			end
			table.insert(entries, { word = word, abbr = abbr, menu = item.description, icase = 1, dup = 1 })
		end
		vim.fn.complete(now.start, entries)
	end)
	if not ok then
		log("couldn't show the prompt's completions: " .. tostring(error))
	end
end

-- Closes a menu the host opened, and drops the answers still to come: what it completes from has changed (the new
-- message's recipient).
function M.complete_cancel()
	completion.id = completion.id + 1
	completion.context = nil
	if vim.fn.pumvisible() == 1 and vim.api.nvim_get_mode().mode:match("^i") then
		vim.fn.complete(vim.fn.col("."), {})
	end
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

-- Control+h/j/k/l: to the Neovim window that way, and at the edge out of the editor (`devora_edge`), where the host
-- moves the focus to its own view on that side, if it has one. In a floating window wincmd can stay put for reasons
-- other than an edge, so there the keys do nothing.
local function move_focus(direction)
	if vim.api.nvim_win_get_config(0).relative ~= "" then
		return
	end
	local before = vim.api.nvim_get_current_win()
	local ok, error = pcall(vim.cmd, vim.v.count1 .. "wincmd " .. direction)
	if not ok then
		log("couldn't move to the window " .. direction .. ": " .. tostring(error))
	elseif vim.api.nvim_get_current_win() == before then
		vim.rpcnotify(0, "devora_edge", direction)
	end
end

-- The focus comes in from the host's view on `side` ("k": above): the nearest window on that side.
function M.enter(side)
	vim.cmd("999wincmd " .. side)
end

-- Makes the current buffer the prompt, holding `text`, as the draft `key` (none: no draft is kept), and tells the user
-- `notice` if there is one.
--
-- `:w` only marks the buffer as saved (`acwrite`, whose write is ours): the host keeps the draft as it changes.
function M.setup_prompt(text, notice, key)
	prompt = vim.api.nvim_get_current_buf()
	vim.api.nvim_buf_set_name(prompt, "Devora prompt")
	vim.bo[prompt].buftype = "acwrite"
	vim.bo[prompt].bufhidden = "hide"
	vim.bo[prompt].swapfile = false
	vim.bo[prompt].filetype = "markdown"
	start_text(text)
	prune_drafts()
	if key ~= nil and key ~= vim.NIL then
		load_draft(key)
	end
	vim.api.nvim_create_autocmd({ "TextChanged", "TextChangedI", "CursorMoved", "CursorMovedI", "InsertLeave" }, {
		buffer = prompt,
		callback = function()
			if draft then
				save_draft_soon()
			end
		end,
	})
	vim.api.nvim_create_autocmd({ "TextChangedI", "TextChangedP" }, {
		buffer = prompt,
		callback = function()
			local ok, error = pcall(ask_completion)
			if not ok then
				log("couldn't ask for the prompt's completions: " .. tostring(error))
			end
		end,
	})
	-- A directory picked goes on into it.
	vim.api.nvim_create_autocmd("CompleteDone", {
		buffer = prompt,
		callback = function()
			local word = (vim.v.completed_item or {}).word
			if word and word:sub(-1) == "/" then
				vim.schedule(function()
					local ok, error = pcall(ask_completion)
					if not ok then
						log("couldn't ask for the prompt's completions: " .. tostring(error))
					end
				end)
			end
		end,
	})
	vim.api.nvim_create_autocmd("VimLeavePre", {
		callback = function()
			for _, timer in ipairs({ draft_timer, typing_timer }) do
				timer:stop()
			end
			save_draft_all()
		end,
	})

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
	-- Set here, after the config and every VimEnter autocommand, so they win over the config's own. Not in Insert
	-- mode, where Control+h is Backspace and Control+j a newline.
	for _, direction in ipairs({ "h", "j", "k", "l" }) do
		vim.keymap.set({ "n", "x" }, "<C-" .. direction .. ">", function()
			move_focus(direction)
		end, { desc = "Devora: move the focus " .. direction })
	end
	-- Escape in the prompt with nothing left for Vim to cancel (Normal mode, no count) is the host's (`devora_escape`):
	-- the inbox marks the conversation read, then closes it. A mapping, rather than the host reading the mode, since
	-- Neovim takes keys in order: `i<Esc>` typed faster than the mode is reported still leaves Insert mode. Only in the
	-- prompt's buffer, so Escape in a `:help` split or the `q:` window doesn't close the conversation.
	vim.keymap.set("n", "<Esc>", function()
		if vim.v.count == 0 then
			vim.rpcnotify(0, "devora_escape")
		end
	end, { buffer = prompt, desc = "Devora: Escape" })

	-- A nil over RPC arrives as `vim.NIL`, which is true.
	if notice ~= nil and notice ~= vim.NIL then
		vim.api.nvim_echo({ { notice } }, false, {})
	end
end

-- The word list `zg` adds to: `path` (the core has checked it), or the config's own when none. A path Neovim refuses
-- anyway is logged and leaves the config's own list, never raised: at the start a raise would fail the editor, and
-- later it would show as output that spends the next key.
local own_spellfile
function M.set_spellfile(path)
	own_spellfile = own_spellfile or vim.o.spellfile
	-- A nil over RPC arrives as `vim.NIL`.
	if path == nil or path == vim.NIL then
		vim.o.spellfile = own_spellfile
		return
	end
	local ok, error = pcall(vim.api.nvim_set_option_value, "spellfile", path, {})
	if not ok then
		log("Neovim refused the spell file " .. path .. ", so zg adds to Devora's own list: " .. tostring(error))
		vim.o.spellfile = own_spellfile
	end
end

-- The editor's colours: the system's, resolved by the host for the current appearance (`NeovimPalette`), so that the
-- editor looks like the native views around it and follows the appearance, the accent colour and Increase Contrast.
-- `palette` maps each name to "#rrggbb", and `background` to "light" or "dark".
function M.apply_palette(palette)
	-- `background` first: setting it reloads the default highlights, which the groups below then replace.
	vim.o.background = palette.background
	vim.g.colors_name = "devora"
	local function hi(group, spec)
		vim.api.nvim_set_hl(0, group, spec)
	end
	hi("Normal", { fg = palette.fg, bg = palette.bg })
	hi("NormalNC", { link = "Normal" })
	hi("NonText", { fg = palette.tertiary })
	hi("EndOfBuffer", { fg = palette.bg })
	hi("Visual", { bg = palette.selection })
	hi("Search", { bg = palette.find })
	hi("CurSearch", { bg = palette.find, bold = true })
	hi("IncSearch", { link = "CurSearch" })
	hi("MatchParen", { bg = palette.fill, bold = true })
	hi("Cursor", { fg = palette.bg, bg = palette.accent })
	hi("lCursor", { link = "Cursor" })
	hi("SpellBad", { undercurl = true, sp = palette.red })
	hi("SpellCap", { undercurl = true, sp = palette.accent })
	hi("SpellRare", { undercurl = true, sp = palette.purple })
	hi("SpellLocal", { undercurl = true, sp = palette.teal })
	hi("Comment", { fg = palette.secondary, italic = true })
	hi("Special", { fg = palette.purple })
	hi("Title", { fg = palette.indigo, bold = true })
	hi("@markup.heading", { fg = palette.indigo, bold = true })
	hi("@markup.strong", { bold = true })
	hi("@markup.italic", { italic = true })
	hi("@markup.strikethrough", { strikethrough = true })
	hi("@markup.raw", { fg = palette.orange, bg = palette.fill })
	hi("@markup.raw.block", { fg = palette.orange })
	hi("@markup.link", { fg = palette.link })
	hi("@markup.link.label", { fg = palette.link })
	hi("@markup.link.url", { fg = palette.link, underline = true })
	hi("@markup.list", { fg = palette.teal })
	hi("@markup.quote", { fg = palette.secondary, italic = true })
	hi("@punctuation.special", { fg = palette.tertiary })
	hi("@conceal", { fg = palette.tertiary })
	hi("@label", { fg = palette.secondary })
	hi("CursorLine", { bg = palette.fill })
	hi("LineNr", { fg = palette.tertiary })
	hi("CursorLineNr", { fg = palette.secondary, bold = true })
	hi("Whitespace", { fg = palette.tertiary })
	hi("DiagnosticError", { fg = palette.red })
	hi("DiagnosticWarn", { fg = palette.orange })
	hi("DiagnosticInfo", { fg = palette.link })
	hi("DiagnosticHint", { fg = palette.purple })
	hi("DiagnosticOk", { fg = palette.teal })
	-- render-markdown's: a heading's level shows in its `#`s, on one background for all; code blocks share the inline
	-- code's fill.
	for level = 1, 6 do
		hi("RenderMarkdownH" .. level .. "Bg", { bg = palette.fill })
	end
	hi("RenderMarkdownCode", { bg = palette.fill })
	hi("RenderMarkdownBullet", { fg = palette.teal })
end

-- A fenced code block is in `@markup.raw.block`'s one colour, whatever its language: the bundled parsers (Lua, C, Vim)
-- would otherwise colour some languages' blocks token by token, in the default scheme's colours, and others not at all.
-- Only the inline Markdown is injected; the other languages Neovim's query injects (HTML, YAML, TOML) aren't bundled.
vim.treesitter.query.set("markdown", "injections", [[
([
  (inline)
  (pipe_table_cell)
] @injection.content
  (#set! injection.language "markdown_inline"))
]])

-- The cursor takes the `Cursor` group's colours (the accent), which the host reads from each mode's `attr_id`.
vim.o.guicursor = "n-v-c-sm:block-Cursor,i-ci-ve:ver25-Cursor,r-cr-o:hor20-Cursor"
-- A text field shows nothing past the end of its text.
vim.opt.fillchars:append({ eob = " " })

-- The palette at the start comes in the environment, so that the editor's first redraw already has it.
if vim.env.DEVORA_NVIM_PALETTE then
	M.apply_palette(vim.json.decode(vim.env.DEVORA_NVIM_PALETTE))
	vim.env.DEVORA_NVIM_PALETTE = nil
end

DevoraHost = M
