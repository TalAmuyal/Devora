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
-- The prompt's completions (the host's) show as a menu, even of one, with nothing picked or inserted until <C-n> or
-- <C-p>: Return stays a newline. `popup` shows an item's `info`, which none has yet.
vim.opt.completeopt = { "menu", "menuone", "noselect", "noinsert", "popup" }

-- The plugins vendored beside this file (`pack/devora/start`, pinned in `plugins.tsv`), first on the package path, so
-- the app and the tests load the same ones and nothing else.
vim.opt.packpath:prepend(vim.fn.fnamemodify(debug.getinfo(1, "S").source:sub(2), ":p:h"))

-- The system clipboard only when the app asks for it; otherwise one of the editor's own, so that a test or a script
-- running this config never writes to the clipboard of the Mac it runs on.
if not vim.env.DEVORA_NVIM_SYSTEM_CLIPBOARD then
	local held = {}
	local function copy(register)
		return function(lines, regtype)
			held[register] = { lines, regtype }
		end
	end
	local function paste(register)
		return function()
			return held[register] or { {}, "v" }
		end
	end
	vim.g.clipboard = {
		name = "devora-private",
		copy = { ["+"] = copy("+"), ["*"] = copy("*") },
		paste = { ["+"] = paste("+"), ["*"] = paste("*") },
	}
end
vim.env.DEVORA_NVIM_SYSTEM_CLIPBOARD = nil

-- The maintainer's own settings, curated for a prompt.
vim.g.mapleader = " "
vim.o.number = true
vim.o.relativenumber = true
vim.o.cursorline = true
vim.o.ignorecase = true
vim.o.smartcase = true
vim.o.inccommand = "nosplit"
vim.o.shiftwidth = 4
vim.o.tabstop = 4
vim.o.expandtab = false
vim.o.copyindent = true
vim.o.splitbelow = true
vim.o.splitright = true
-- No `eol` mark: it would end every line of prose.
vim.o.list = true
vim.opt.listchars = { tab = "«-", trail = "·", nbsp = "·" }
-- Yank, delete and put go through the system clipboard (the app's choice above).
vim.opt.clipboard:append("unnamedplus")
-- Neovim bundles `en.utf-8.spl`, so spell never asks to download one.
vim.o.spell = true
vim.o.spelllang = "en_us"
-- Devora's own word list, until the host names another (`DevoraHost.set_spellfile`). `zg` can't create its folder.
vim.o.spellfile = vim.fn.stdpath("config") .. "/spell/en.utf-8.add"
vim.fn.mkdir(vim.fn.fnamemodify(vim.o.spellfile, ":h"), "p")

vim.keymap.set("i", "<C-c>", "<Esc>", { desc = "Leave Insert mode" })
for key, letter in pairs({ ["<Left>"] = "h", ["<Down>"] = "j", ["<Up>"] = "k", ["<Right>"] = "l" }) do
	vim.keymap.set("n", key, function()
		vim.api.nvim_echo({ { "Use " .. letter } }, false, { err = true })
	end, { desc = "Use " .. letter })
end

vim.api.nvim_create_autocmd("TextYankPost", {
	callback = function()
		vim.hl.on_yank({ timeout = 200 })
	end,
})
vim.api.nvim_create_user_command("TrimTrailingWhitespace", function()
	vim.cmd([[%s/\s\+$//e]])
end, { desc = "Remove trailing whitespace from all lines" })

-- render-markdown's own icons are Nerd Font glyphs, which the grid's font (the system's monospaced one) lacks: plain
-- Unicode symbols or none instead. A heading keeps its `#`s, told apart by its background.
local render_markdown = require("render-markdown")
render_markdown.setup({
	sign = { enabled = false },
	heading = { icons = { "# ", "## ", "### ", "#### ", "##### ", "###### " }, signs = { "" } },
	code = { language_icon = false },
	checkbox = {
		unchecked = { icon = "☐ " },
		checked = { icon = "☑ " },
		custom = { todo = { raw = "[-]", rendered = "◐ ", highlight = "RenderMarkdownTodo" } },
	},
	-- Three spaces in the icon's place, which make a callout's label as wide as the `[!NOTE]` render-markdown lays it
	-- over: a shorter one leaves the end of the raw text showing, if only until Neovim's highlighter conceals the `]`.
	callout = vim.tbl_map(function(callout)
		return { rendered = (callout.rendered:match("^%S+ (.+)$") or callout.rendered) .. "   " }
	end, render_markdown.default.callout),
	link = {
		footnote = { icon = "" },
		image = "",
		email = "",
		hyperlink = "",
		wiki = { icon = "" },
		custom = vim.tbl_map(function()
			return { icon = "" }
		end, render_markdown.default.link.custom),
	},
})
