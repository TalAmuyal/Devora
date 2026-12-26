# User Guide

Work in Devora is organized around **profiles** and **workspaces**.

When you start Devora for the first time, you'll be prompted to create a **profile**.
A **profile** is a named configuration scope.
Each profile has its own root directory and configurations (that can override global defaults).
Profiles provide isolation between different contexts; for example, you might have one profile for company-internal projects and another for OSS projects.

To do work in Devora, you create a **task**.
A **task** is a **workspace** with a title describing the work.

A **workspace** is a directory that contains a set of git worktrees.
The idea is that each task you do involves one or more repos, so when you start a task, you select the relevant repositories, and a workspace is created with a git worktree for each selected repo.

When you create a task, a workspace is created (or reused from cache if it already exists for the same set of repos) and a **session** is launched.

A **session** is a task that is open in Devora in a dedicated tab.
You can switch between sessions by clicking on the tabs, or cycle through them with `ctrl + left / right`.
Within a session, you have a shell where you can run commands, and a special `ccc` command to launch Customized Claude Code in the workspace context.
It is recommended to run Neovim (or Tmux) within the session to take advantage of pane splits and file navigation/editing features.

## First Launch

When you start Devora for the first time, it will prompt you to create your first profile.
You choose a root directory (defaults to `~/devora`) and give the profile a name.
Once the profile is created, you land on the Workspace Hub - Devora's home screen, where you can create and manage tasks and workspaces.

If the chosen directory already contains an initialized profile, Devora detects it and registers it as-is instead of creating a new one.

## Profiles

Each profile is a self-contained directory with the following structure:

```
<profile-root>/
├─ config.json
├─ repos/
│  └─ ...
└─ workspaces/
   └─ ...
```

- `config.json` holds profile-level settings (like the prepare command and additionally registered repos)
- `repos/` is where auto-discovered repositories live
- `workspaces/` contains the worktrees Devora creates for your workspaces

Each workspace belongs to the profile it lives in.
A session opened on a workspace uses that profile's settings (Claude models and effort, default app, git shortcuts, and the profile `debi` commands run with), whichever profile is selected at the time.

You can have multiple profiles.
To select a profile (or manage them) go to the **Settings Hub**.
That can be done from the Workspace Hub's "Settings" item in the top-right corner.
In addition, you can open it through the Command Palette (rapid shift-shift) by selecting the "Settings / Manage Profiles" command.

**Note**: Deleting a profile (also via the Settings Hub) only removes it from Devora's registry. The profile directory and all its contents remain on disk.

## Repos

Each profile maintains its own repo directory and list of additional registered git repositories.
There are two ways to add repos to a profile:

1. **Auto-discovered repos**: Clone a git repository directly into `<profile-root>/repos/`
	- Devora automatically picks it up - no extra registration needed
2. **Explicitly registered repos**: Register repos at arbitrary paths - this is currently not implemented in the you and requires a manual editing of the profile's configuration.
	- This can be used to include repos that are shared across profiles, or that you don't want to live inside the profile directory for any reason

## Workspaces

Workspaces are built to span multiple repositories simultaneously.
This is achieved by including a separate git worktree for each selected repo, so you can work across repos within a single workspace without affecting other workspaces - even for work that touches the same repo(s).

From the Workspace Hub:

1. Press `n` to start a new task
2. Select one or more repos from the list
3. Enter a short title (shorter is better, e.g: "login bug", "refactor auth", "<project name initials>")
4. Devora creates a git worktree from each selected repo and opens a terminal session in the workspace directory
	- If a "prepare command" is set in the profile's settings, it runs in each worktree as part of its setup (e.g., to install dependencies)
	- An automated `CLAUDE.md` is generated in the workspace root, where you can supplement Claude with context about the work and why each worktree was included in the workspace
5. Run the `ccc` command to launch Claude Code in the workspace context
	- Now, Claude Code is ready with all of the Devora features and has access to all of the worktrees in the workspace

Once a workspace exists, you can manage it from the Workspace Hub (open it with `ctrl + s` or from the Command Palette, then press `1`)

## Agents

An agent is a persistent Claude Code agent with its own directory, memory and conversation, which it keeps from task to task.
The Workspace Hub lists the profile's agents as a kind of its own: `ctrl + s` opens the hub on them (and shows them when the hub is already open), and `a` shows them from a workspace category.
An agent open in a tab shows the same status emoji as its tab, beside its name (⚙️ working, ❓ waiting for you, 💤 idle, ⏸️ paused, ⚠️ failed).
On the agents, `n` creates one (the New Agent dialog), `enter` opens the selected one in its tab, and `d` deletes it, after asking.
The filter matches an agent's name and its role, and switching between the agents and the workspaces clears it.

## Quick Open and Little Dev

**Open File…** in the Command Palette opens Quick Open, to find a file and read it beside your work.

- With a workspace or an agent space in focus, what you type is matched fuzzily against its files, as fzf matches: `mrs` finds `src/main.rs`.
	The files are those git lists in each worktree (what git ignores is left out), and the space's other files.
- What starts with `/` or `~` is a path: Quick Open lists the folder it names, by the name you're typing, and `enter` on a folder goes into it.
	Without a workspace or an agent space in focus, only a path finds anything.
- `cmd + i` shows what git ignores, and hidden files, too (`node_modules`, `.env`); `cmd + i` again hides them. For a path, it shows the folder's hidden files.

`enter` opens the selected file in a **Little Dev** window: a small window of its own, beside Devora's, showing the file highlighted (Markdown, Python, JavaScript, TypeScript, CSS, HTML, Rust, SQL, CSV, JSON, Swift and more).
- It follows the file: an edit saved in any editor shows at once, where you were reading, and it says so if the file is deleted.
- Opening a file that's already open brings its window forward; each file has one.
- A file over 512 KB shows as plain text, and one over 10 MB, or one that isn't text, isn't shown.
- `esc` or `cmd + w` closes it. Closing Devora's window quits, with its Little Dev windows.

## Git shortcuts

Devora's git tooling is centered on `debi git`, a thin namespace over git:

- **Custom subcommands** with self-describing names (e.g. `debi git add-all-commit "msg"`, `debi git rebase-latest --push`) - run `debi git` to list them
- **Passthrough**: anything else is forwarded to the real git (e.g. `debi git status`, `debi git -C repo log`)
- **Multi-repo fan-out**: when run from a directory that is not inside a repository but whose immediate children are git repos (e.g. a workspace root), read-only subcommands (`status`, `diff`, `log`, `show`, `fetch`, `grep`, `blame`, `shortlog`, `describe`, `ls-files`) run in every child repo in parallel, printed under a `## <repo>` header per repo

Devora session shells additionally provide short aliases for the common flows (controlled by the `terminal.git-shortcuts` setting):

| Alias | Runs | Description |
|-------|------|-------------|
| `gst` | `debi git status` | `git status` passthrough; fans out per-repo at a workspace root |
| `gsum` | `debi git summary` | Aligned per-repo summary: branch, staged/unstaged/untracked counts, commits behind origin, and PR state |
| `gd` | `debi git diff` | `git diff` passthrough; fan-out capable |
| `gl` | `debi git log` | `git log` passthrough; fan-out capable |
| `gg` | `debi git grep` | `git grep` passthrough; fan-out capable |
| `gfo` | `debi git fetch origin` | Fetch the latest changes from origin; fan-out capable |
| `gaa` | `debi git add .` | Stage all changes (including untracked files) |
| `gaac <msg>` | `debi git add-all-commit` | Stage all changes and commit with the given message |
| `gaacp <msg>` | `debi git add-all-commit-push` | `gaac`, then push to origin |
| `gaaa` | `debi git add-all-amend` | Stage all changes and amend the previous commit |
| `gaaap` | `debi git add-all-amend-push` | `gaaa`, then force-push |
| `gb` | `debi git branch` | `git branch` passthrough |
| `gbd` | `debi git branch -D` | Force-delete branches |
| `gbdc` | `debi git branch-delete-current` | Delete the current branch (detaches first) |
| `gcom` | `debi git checkout-origin-default` | Check out `origin/<default>`* in detached mode |
| `gcl` | `debi git checkout-latest` | Fetch origin, then `gcom`; workspace-aware (see below) |
| `gri [N]` | `debi git rebase-interactive` | Interactive rebase of the last N commits (default: all since branching) |
| `grom` | `debi git rebase-origin-default` | Rebase onto `origin/<default>`* without fetching |
| `grl` | `debi git rebase-latest` | Fetch origin, then `grom` |
| `grlp` | `debi git rebase-latest --push` | `grl`, then force-push |
| `gpo` | `debi git push origin` | Push to origin |
| `gpof` | `debi git push origin --force` | Force-push to origin |
| `gstash` | `debi git stash` | `git stash` passthrough |
| `gpop` | `debi git stash pop` | Pop the git stash |

* The name of the default branch is detected automatically, so it works even if it's not called "master"

### Workspace-level git shortcuts

From the exact root of a workspace directory (`ws-N/`):

- Read-only shortcuts (`gst`, `gd`, `gl`, `gg`, `gfo`, …) fan out across every worktree in parallel
- `gsum` prints an aligned per-worktree summary across every worktree in the workspace: branch (or `HEAD` if detached), staged/unstaged/untracked file counts, commits behind `origin/<default>`, and PR state
- `gcl` performs the "checkout latest" workflow across every worktree in the workspace in parallel, with a pre-check to ensure all worktrees are clean and on detached HEAD before doing any operations
	- This makes it easy to sync up an entire workspace to the latest origin state with one command without worrying about accidentally losing uncommitted changes in any of the worktrees

The fan-out is not limited to workspaces: it works in any directory whose immediate children are git repositories (e.g. `<profile-root>/repos/`).

## Debi

Devora includes a CLI tool called `debi` for CLI-based workflows.
Debi implements the `debi git` namespace described above, as well as other utilities.

Highlights:

- **PR**:
	- `debi pr check` to check the status of the current branch's PR
	- `debi pr submit` to create a PR from detached HEAD
		- It commits the whole working tree, wherever in the repo you run it.
		- With nothing left to commit, it submits the commits you already made on top of the default branch.
	- `debi pr close` to close the current branch's PR and clean up branches
- **Health check**: `debi health` verifies that all required dependencies are installed
- **Read config**: `debi get-conf [--profile <name>] <key>` reads a resolved config value and prints it to stdout, intended for use in shell scripts

### Repository worktrees

Run `debi repo list` inside a workspace or Agent Space to see the profile's available repository names, one per line.
The list includes registered repositories and those discovered under the profile's `repos/` directory, with each name shown once.

Run `debi repo add <repo> [--postfix <postfix>]` to add a detached worktree of the repository's default branch here, using the same checkout and prepare steps as the Add Repo dialog.
The destination is `<repo>` or `<repo>-<postfix>`.
Existing destinations are refused, and ambiguous names report the candidate repository paths.

Progress and warnings go to stderr, and the final absolute worktree path goes to stdout.
A prepare-command failure keeps the worktree and prints a warning, matching the UI.
Ctrl+C stops the operation's subprocesses and waits for the added worktree to be rolled back.

### Shell Completions

`debi` supports tab-completion for bash, zsh, and fish.
Run `debi completion <shell>` to generate the completion script, and `debi completion <shell> -h` for shell-specific installation instructions.

For zsh (add to `~/.zshrc` before `compinit`):

```zsh
fpath=(~/.zsh/completions $fpath)
autoload -U compinit; compinit
```

Then generate the completion file:

```
mkdir -p ~/.zsh/completions
debi completion zsh > ~/.zsh/completions/_debi
```

## Prompt editor

The Agent card's **Prompt editor** setting (`agent.prompt-editor`, global and per profile) chooses where you write to agents and in the User Inbox: the plain editor (the default), or Neovim.
The Neovim editor ships with Devora and runs a config of Devora's own, never yours.
Its colours are the system's, light or dark with the app's appearance, with your accent colour for the cursor.

In Neovim:
- `:wq`, `:x`, `ZZ`, Control+Return and Command+Return (in any mode) send the prompt.
- `:q`, `:q!` and `ZQ` discard the draft; `u` brings it back, as it does a prompt you've just sent.
- `:w` does nothing: the draft is kept as you type.
- A draft keeps its undo history and cursor when Devora quits or crashes, so `u` still works after a relaunch. A crash in the middle of typing keeps it too, unless it comes within 2 seconds of your last key. That history holds what you deleted from the draft and the prompts you sent from it, so a token pasted and then deleted is still in it. It's kept in `~/Library/Application Support/Devora Sapphire/neovim/state/nvim/drafts`, two files per draft, and deleted once unused for 30 days. A new agent with the name of one deleted in the last 30 days starts with that one's undo history.
- With several windows open, these commands close the current window, as in Vim.
- `/` at the very start of a prompt opens a menu of the skills and commands the agent can run: yours, its project's and its plugins', each with what it takes and what it does. Claude Code runs a command only from the start of a prompt, so the menu opens only there. Claude Code's own commands (`/clear`, `/model`, `/compact`…) aren't offered, and neither are the skills that ship with Claude Code. A skill you add shows without restarting Devora: once the list is a minute old, the next `/` is served it once more while it's looked up again, and the one after shows the new skill.
- `@` at the start of a word opens a menu of the files and folders in the agent's space, leaving out what git ignores. Claude Code reads a file you name this way before the agent answers. Typing narrows the menu, matching the start of the path or of any folder or file in it; a folder you pick lists what's inside. A path with a space in it is written quoted (`@"my notes.txt"`), which is how Claude Code reads it as one path.
- In those menus, Control+N and Control+P pick, and Control+Y keeps the pick; Return stays a newline. The chat completes for its agent, a reply for the agent of its conversation, and a new message for the agent To names, once it names one.
- Command+V pastes; the mouse doesn't place the cursor or scroll yet.
- The command line shows over the editor's bottom row, and completion menus and messages show around the editor. Messages fade after a few seconds (errors and warnings after a few more); longer output, such as `:ls` or `:messages`, stays until the next key, and Return, Space or Escape only close it, as at Vim's press-enter prompt.
- Escape is Neovim's while it has something to cancel: it leaves Insert, Visual or Command-line mode, or drops a count or a half-typed command. In the prompt's own window, Escape in Normal mode is the User Inbox's, as it is outside the editor (in another window, such as a `:help` split, it stays Neovim's): from the reply bar it marks the conversation read and then closes it, so from Insert mode the first Escape goes to Normal mode, the next clears the "New" divider and the one after closes the conversation; in a new message's body it cancels the message, asking first whether to keep it as a draft, as Cancel does. Shift+Tab leaves a new message's body for its subject; from the reply bar, Control+Left and Control+Right still switch tabs, and a click leaves it.
- Control+H, Control+J, Control+K and Control+L move to the window on that side, then out of the editor at its edge, to what is on that side. Today only a new message has something there: Control+K at its top goes up to the subject, and Control+J in the subject comes back down. Elsewhere a key at the edge does nothing. These four keys are Devora's in Normal and Visual mode, so no config can change them there; in Insert mode they stay Vim's, and `h`, `j`, `k`, `l` and `Control+W` stay as they are in Vim.
- The prompt's Markdown is drawn in place: headings on a band, checkboxes as ☐ and ☑, code on a fill. The line the cursor is on shows as typed.
- Yank, delete and put use the system clipboard, so `dd` or `x` in a prompt replaces what you last copied, in Devora and elsewhere.
- Spelling is checked in US English. `zg` adds a word to Devora's own word list, kept in `~/Library/Application Support/Devora Sapphire/neovim/config/nvim/spell/en.utf-8.add`; the Agent card's **Spell file** setting (`agent.prompt-editor-spell-file`) names another, such as your own Neovim's (its name must end in `.utf-8.add`, and Neovim refuses a path with a comma, a parenthesis, a bracket and some other punctuation; Settings says when it does).
- Line numbers are relative to the cursor's line. Control+C leaves Insert mode, and the arrow keys in Normal mode only say which letter to use. `:TrimTrailingWhitespace` removes the spaces at the ends of lines.
- The config adds [vim-surround](https://github.com/tpope/vim-surround) (`ys`, `cs`, `ds`), [targets.vim](https://github.com/wellle/targets.vim) (more text objects, such as `ci,`) and [render-markdown.nvim](https://github.com/MeanderingProgrammer/render-markdown.nvim).

If Neovim can't start, or keeps ending, the plain editor takes its place, keeping the draft, and says why.

## Agent context and compaction

The Context widget below an agent's prompt shows how full its context is.
Near the compaction threshold (`agent.compact-threshold`, 40% by default), Devora asks the agent for a short sweep (loose ends, and lessons not yet written where they belong; not a save of its state, which the summary keeps), then compacts the conversation with instructions naming what the summary keeps.
Click the widget to see the numbers, set a threshold for this agent only, or compact now.
The slider applies when you release it, and Reset makes the agent follow its profile's threshold again; the widget shows a small mark while an agent has its own, even one equal to the profile's.
An agent reads its profile's threshold when it starts, so a change to the profile's reaches a running agent at its next start.
Compact Now runs the same steps the threshold does: right away on an idle agent, or when the current turn ends.
A paused agent shows its context, but its threshold and Compact Now wait until it runs.

## Prompt sections

An agent's instructions are its **prompt template**'s sections, in order, with the agent's values filled in.
Devora's own template, **Devora** (built in), starts with **Introduction**, which greets the agent with its name and role and then its intro, and goes on with Devora's own sections.

**Prompt sections** come from inventories: the global one (User Defaults), each profile's, and Devora's built-in ones, which can be read but not changed.
A section is either written in Devora, or a file you keep (a team's guidelines in a knowledge base, say), which Devora reads and never writes to.
A section goes into the instructions as written, so start it with its own `##` heading.
Its placeholders take the agent's values (`{{agent.name}}`, `{{space.path}}`).
A placeholder Devora doesn't know leaves the agent with the instructions it already had, and Devora tells you so in your inbox, once; braces that aren't a placeholder, such as a snippet quoted from another tool, stay as written.

Manage both in the Settings Hub's **Agent Prompt** section, of User Defaults (the global ones) or of a profile, which the Command Palette's "Prompt Sections" opens on the active profile.
The sections list shows their sizes, and the selected one shows the agents that use it and the templates that list it; a section over 8 KB is marked, as a budget, not a limit.
Under it, **Prompt Templates** lists the global templates, the profile's and the built-in ones, each with the agents that use it.
A template either **extends** another, and follows it: its base's sections come first, greyed, and a later change to the base reaches it; then its own sections, which you add, reorder and remove. Or it's a list of its own, as a **copy** is: a later change to the template it was copied from doesn't reach it.
The + menu makes a new template, a copy of the selected one, or one that extends it, in the profile or globally; a global template can't name a profile's section.
Renaming a section or a template renames it in every template, setting and agent that names it.
A section a template lists, and a template an agent uses, another extends or a setting names as its default, can't be removed.

The Agent card's **Default template** (`agent.template`) is the template the New Agent dialog starts with; pick another there, where its sections are listed, or later with **Instructions…** in the ⋯ menu of an agent's widget bar.
An edit to a section, a template or a linked file reaches every agent whose template lists it, through every template that extends it, as any change to its instructions does: the agent is asked to refresh its session.
A section that can't be read (removed, its file missing, too large or not text) leaves the agent with the text it last had, and its chat says so above the prompt.

An agent from before templates moves to one at Devora's first start with them, keeping its instructions exactly as they were: an agent with sections of its own gets a template that extends the profile's with them, named after what it adds ("Devora + Review"), and a profile's `agent.template-file` becomes a template that links the file, so your edits to the file still reach its agents.
An agent whose instructions would change can't move: it stays as it was, and Devora tells you once, in your inbox, as it does when a template file is no longer read or an intro section became an agent's own intro.

## Agent memory core

An agent's memory core is `memory/README.md` in its space: its standing rules and a one-line index of its other memory files.
Devora loads it into the agent's context at every session start and after every compaction.
The core has a 4 KB budget, and at most its first 8 KB are loaded.
An agent whose core is over the budget is told to prune it; when it is still over at the second compaction in a row, Devora tells you once, in your inbox, with the core's path, and your reply reaches the agent.

## Agent model

The Model widget beside Context names the model the agent's latest reply came from; an orange glyph marks a reply from a model the agent isn't set to, and hovering it says why.
Click the widget to change the agent's model: type to search, use ↑ and ↓ to move and Return to pick, or click one; Escape closes it.
"Aliases" follow Claude Code to newer models ("Opus (currently 5.5)"); "Model IDs" pin one model.
The list is what Claude Code offers the agent's profile.
A pick is kept with the agent at once: an idle agent switches now, a running turn finishes on its model first, and a paused agent uses it when it resumes.
Until a reply comes from the new model, the widget shows it in orange.
If Claude Code refuses it, the widget and the popover say so; the agent keeps its current model for now and tries the pick again at its next launch.

### Models Devora doesn't know

Claude Code can be set up to offer models under other IDs: another provider's models, or Claude's under a provider's own IDs.
Devora shows such an ID as it is, lists it after Claude's models, and marks every reply as a mismatch when the provider answers under another name.
Describe the model once and Devora shows it by your name, places it where you say, and matches its replies.
The Settings Hub's **Models** card does it, on User Defaults and on each profile: Add, Edit… (or a double click) and Remove, with a sheet for a model's fields. The sheet refuses what Devora couldn't read back, under the field at fault, and its Model ID field suggests the IDs Claude Code lists that aren't described yet. On a profile's page, each row says where it is written; editing a User Defaults entry there makes the profile's own, which replaces it, and removing that one brings the User Defaults entry back. Removing doesn't ask first.
The card writes `claude.models` in `~/.config/devora/config.json`, or in a profile's `config.json`, which can also be edited by hand:

```json
{
  "claude": {
    "models": [
      {"id": "example.models.zeta-2[1m]", "name": "Zeta 2", "family": "zeta", "version": "2", "answers-as": ["zeta-2-serving-v1"]}
    ]
  }
}
```

- `id`: the ID exactly as Claude Code lists it, a `[1m]`-style suffix included. An entry for an ID Claude Code doesn't list changes nothing. It may be one of Claude's own IDs, to rename it.
- `name`: what Devora shows, in the model fields, a tier's "currently …" and the Model widget.
- `family` and `version` (`2` or `2.1`): its place among the Model IDs. A family that is one of Claude's tiers (`opus`, `sonnet`, …) sorts with that tier's models; any other family comes before Claude's models, by family, then newest version first.
- `answers-as` (optional): the model names its replies may carry. A reply under one of them is this model, so the Model widget names it and marks a mismatch only when another model answered. The widget's tooltip shows the name the reply carried, which is the one to put here.

A profile's entry replaces the User Defaults' entry with the same `id` whole.
An edit needs no restart: it shows the next time Devora reads the models (a model field opening, an agent's next reply from another model).
A hand-edited entry with no `id`, `name`, `family` or `version`, a `version` that isn't one, or an `id` listed twice in a file is refused, and no model is listed until it's fixed: the Models card shows what is wrong, naming the file and the entry, in place of its list, and the log has it too.

## Agent notifications

An agent can ask Devora to watch something for it, instead of keeping a background task alive to wait: Devora gives each agent tools for that, to subscribe, to list its subscriptions and to end one, and to submit a pull request and subscribe to it at once (`submit_pr`, which does what `debi pr submit` does in a worktree of its space). What a subscription finds reaches the agent as a notification: Devora collects them and sends them to the agent as one prompt once it is idle, shown in the chat as a collapsed row ("3 notifications") that a click opens.

- A **command** subscription runs a shell command in the agent's space; each line it prints is a notification, and when it exits Devora runs it again after a wait. A watcher script that prints what is new and exits fits as it is. It can also end by itself with the first run that succeeds ("tell me when the build passes").
- A **pull request** subscription watches a pull request on GitHub, with no script: every two minutes Devora asks GitHub through `gh`, as the agent's GitHub identity (below) or, without one, as you, and tells the agent of each new comment, review and review comment (not edits, and not the agent's own), each push, the CI result once every check, workflow run and status of the latest commit has finished (and again when a re-run changes it), and the merge or close, which ends the subscription. A check that is required but hasn't started yet can't be seen, so another CI service's late check may come after "CI passed". What the agent posts with `gh` is recorded as its own, and what it posts another way it marks with an invisible `<!-- devora-agent:<name> -->`; only those, and only from the login it acts as, are left out, so an agent that shares your GitHub account still hears your comments, and another agent's. It does hear of its own pushes. A poll that fails is retried, and the agent is told once that it fails and once when it works again.
- A **timer** is one notification at a time the agent names.

Subscriptions are the agent's and outlast restarts, but they work only while the agent runs: pausing an agent, the Global Pause, or closing its tab stops its commands, and what came in meanwhile reaches it when it runs again. Judgess judges a command when an agent subscribes to it, as it would the same command run in the agent's shell (for a pull request, the `gh api` call Devora makes for it; for `submit_pr`, the `debi pr submit` it runs), and what Judgess leaves alone is permitted as any other call is. If you are asked, the card has no "Always allow": each new subscription is checked on its own. Once subscribed, the command runs with your rights again and again with nothing checking each run, so look at what an agent has subscribed to when in doubt (below), and remove what you don't want. An agent holds at most 20 subscriptions; a command that prints more than 200 notifications in an hour, or fails for more than a day, is stopped and says so.

The tray in an agent's widget bar shows what is waiting for it ("2 queued"), or else how many subscriptions it has ("3 subscribed"); it is hidden when there is neither. A click opens its two lists: **Queued**, the notifications waiting for the agent's next batch (a paused agent gets them when it resumes), and **Subscriptions**, each with its number, which a click copies (to quote it to the agent), what it watches, and how it runs. A subscription that fails while the Mac is online, awake and unlocked turns orange after 10 minutes of that, and the tray gets an orange dot; failures while the Mac is offline, asleep or locked, or a pull request that GitHub couldn't be reached for, stay grey, since there's nothing to do but wait. One that Devora stopped is red. **Remove** (the minus button) ends a subscription, and the agent is told in its next batch, with your message if you write one. The Workspace Hub shows the same summary in the selected agent's details ("5 subscriptions · 1 queued", and how many need attention).

## An agent's GitHub identity

An agent's `gh` is Devora's (`debi gh`, first on the agent's `PATH`), which runs your `gh`. Without an identity it acts as you. With one, which only you set (when creating the agent, or later), everything the agent does on GitHub goes as that identity: its `gh` calls, its pushes over HTTPS, `submit_pr`, and its pull request subscriptions.

Set it in the GitHub identity sheet: **Set…** beside "GitHub identity" in the New Agent dialog (once the agent has a name), or **GitHub identity…** in the ⋯ menu at the left of an agent's widget bar, which also says what it is now. Its steps: who the agent acts as (you, a token, or a GitHub App, each with what it needs), the App's ID, where the secret is, and **Check**, which asks GitHub as the identity and shows the login it is. **Save** first reads the secret as the agent will, and refuses one it can't (a file others can read, a keychain item that isn't there), saying why. Reading a keychain item Devora didn't make makes macOS ask you, once, on Save or Check. For a running agent, the sheet notes that pushes use the identity from the agent's next launch. Removing an identity (choosing "You") leaves a keychain item Devora stored in place; remove it in Keychain Access if you no longer need it.

- A **personal access token**: `gh` runs with it.
- A **GitHub App**, by its App ID and private key: Devora mints the App's installation token for each repository's owner, keeps it in memory for the hour it lasts, and renews it before it expires. Pull requests are opened by the App, while commits stay yours as their author.

The secret (the token, or the App's private key) is a file, which must be yours and readable by no one else (`chmod 600`, as ssh wants of a key), or a keychain item; Devora can store a pasted secret in the keychain for you: each paste goes to a new item, service `devora-github`, with the agent's name and a short suffix as its account (`Builder-7f3a`), so a paste never replaces another agent's secret, nor the agent's own before you save. **Save** also stores what is still in the paste field. A paste you don't save (the sheet cancelled, or the New Agent dialog closed without creating the agent) is removed again.

What this protects, and no more: the secret, and any token minted from it, never lands in the transcript, a notification, a tool's answer, the agent's database or the log, and the agent can't switch its identity through Devora. The agent's `gh` won't print the token on its own commands (`gh auth token`, `gh auth status --show-token`), but the agent runs as you, so it can still obtain the token, or read the secret's file or keychain item itself. With an identity, the agent's launch drops your own `GH_TOKEN` and `GITHUB_TOKEN`, so nothing it runs acts as you through them.

With an identity, the agent's git reaches github.com over HTTPS as the identity, a repository whose remote is SSH (`git@github.com:` or `ssh://git@github.com/`) included, so a repository the identity can't read or push to fails for that agent, even where your own SSH key could. Its remotes on disk stay as they are, and your own terminals keep your git. If your own git config sends github.com to SSH (`insteadOf`, or `pushInsteadOf` for pushes), your rule still applies where it matches: an HTTPS remote then fetches or pushes over SSH with your key, and so does an SSH remote's push with a `pushInsteadOf` for `git@github.com:`. An identity's git takes effect from the agent's next launch; its `gh` calls and subscriptions, at once.

## Agent permission questions

When an agent asks before running something, the question shows as a card in its chat: answer with its buttons, or with ⌘Y (allow), ⌘N (deny) or ⌘⇧Y (always allow).
For half a second after a card's buttons come on screen they ignore clicks, so that a click meant for something else can't answer a question that just landed under the pointer; click again, or use the keys, which always answer at once.

## Agent effort

The Effort widget beside Model shows the effort level the agent runs at, in Claude Code's words ("high", "xhigh"), or "default" for Claude Code's own default.
Click it to pick another: the menu lists only the levels the agent's model takes.
A pick is kept with the agent at once: an idle agent uses it from its next turn, a running turn finishes on its level first (the new one shows in orange until then), and a paused agent uses it when it resumes.
If you change to a model that doesn't take the agent's level, the level is kept for when you switch back, and the widget shows in orange the level the model runs instead.
A model that takes no effort level shows "—".

## Global Pause

Use the title-bar Pause Devora button or the Pause Devora command in the palette to hold background work.
An agent finishes its current turn, including permission requests, and then pauses.
Its tab shows Pausing… until the turn ends, then Paused, and the window shows one Paused hint.
Permission answers and Stop remain available while the turn finishes.
The hold also prevents the next sweep or compaction turn from starting.

Sending during the hold shows a hint to resume Devora and keeps the prompt as a saved draft.
Resume Devora releases agents held by Global Pause.
Agents paused individually before or during the hold stay paused during that run.
The Pause widget beside Context controls the individual agent's pause and shows the global hold.
Turn on Keep paused there to leave the agent paused when Devora resumes, or turn it off to let the agent resume with Devora.
The switch remembers your choice if you quit and reopen Devora during Global Pause.
An agent already individually paused shows the switch on and disabled; resume that agent after Devora resumes.
Stop takes Send's place while a turn runs.

The global hold survives quitting and relaunching Devora.
Restored agent tabs show their history while held, and Resume Devora releases those whose Keep paused switch is off.
Each suffixed installation keeps its own hold.

## Repository Updates

Devora can update clean, detached parent clones in every profile's `repos/` directory shortly after launch and once per hour.
Periodic updates are on by default.
User Defaults has a Repository Updates card with an on/off setting and an interval in minutes.
The Run Repo Updates palette command requests a round even when periodic updates are off.
Global Pause lets the current repo finish and holds the next one until resume.
Dirty repos, attached branches, active Git operations and leftover Git lock files are skipped, with the reason in the app log.
Fetch failures are logged and later repos can still update.
The next periodic interval starts when the round completes.

## Usage

Devora counts how often you run each Command Palette command, so you can see which ones you use and which you never do.
Only a run from the palette counts: a command run by its keyboard shortcut or a button doesn't.
The counts are kept per day in Devora's own state on this Mac, and are never sent anywhere.

The **Usage** palette command opens the Usage page: every palette command with how often it ran in the last 3, 7 and 21 days (today included) and the day it was last run, the most run first.
A command never run shows 0, and every Switch Profile counts as one command.
**Reset…** (or `x`) clears the counts, after asking.

## Settings

Devora's behavior is configured from the **[Settings Hub](#profiles)** (the Workspace Hub, or the Command Palette).
Each setting is edited at the **User Defaults** (global) scope and per-profile: a profile setting overrides the User Default, and leaving a setting on **Default** inherits it (profile → User Defaults → Devora's built-in).
Pick the scope in the left bar, and under it the section: **General** (shown when the Hub opens), or **Agent Prompt**, which has the [prompt sections and templates](#prompt-sections) and the Agent card.

General manages:

- **Claude Launch Settings** — the Claude Code command, the default model, the model for each tier, the effort level, and the permission mode (see [The `ccc` Command](#the-ccc-command) below)
- **Terminal & Session** — the per-session app launched instead of a bare shell (e.g. `nvim`), whether Devora exposes Debi's [git shortcuts](#git-shortcuts), and the prepare command run after each worktree is created
- **Pull Requests** — auto-merge, the PR title prefix (prepended verbatim, so include any trailing space), and the feature-branch prefix used by `debi pr submit`
- **Task Tracker** — the provider and, for Asana, the workspace/project/tag/section IDs plus the API token (stored in your OS keychain, shared with `debi`)

## The `ccc` Command

`ccc` (Customized Claude Code) is a launcher that wraps Claude Code with Devora-specific configuration.
Run it from within a workspace to start a Claude Code session with all Devora integrations active.

What it does:

- **Default model**: Sets the default model to `opusplan` by default (Opus while planning, Sonnet during execution) -- toggle it off to let Claude Code pick its own model
- **Model tiers**: Claude Code picks the model behind each tier (Opus, Sonnet, Haiku) unless you set one
	- Set a tier's model in the Claude Launch Settings, globally or per profile, to pin it (for example, Fable as Opus, and Opus as Sonnet)
	- A tier's Custom field suggests every model Claude Code offers your login by its version, newest major version first, then by tier, and narrows them as you type ("opus", "5-5"); any other model ID still works
	- To list them, Devora starts Claude Code briefly in the background (no session, none of your hooks or MCP servers) and keeps the list for a day
	- A model you already set there stays as it is
	- The default model, and the effort level and permission mode below, are configurable too (globally and per profile)
- **Effort level**: Sets the effort level to `medium` by default; a value in `config.json` that isn't an effort level is ignored, as if it weren't set
- **Plan mode**: Claude Code starts in plan permission mode by default, which requires explicit approval before making changes -- the permission mode is configurable
- **Plugins**: Auto-loads Devora plugins (including Judgess -- see below)
- **Claude Code command**: Runs `claude` unless you set another command in the Claude Launch Settings, globally or per profile -- for example a wrapper script of yours that starts Claude Code through a gateway
	- It is a command name on your login shell's `PATH`, or a full path (`/…` or `~/…`); the whole value is the program, so it takes no arguments
	- The wrapper must run Claude Code with the arguments it is given and pass its input and output through, `--version` included
	- `ccc` uses it from its next run, `ccc --update` included
	- A profile's agents run it too: each agent keeps the command it was created with, so changing the setting applies to agents created afterwards
	- To move an existing agent to another command, open the ⋯ menu at the left of its chat's widget bar and choose Claude Code command: the agent uses it from its next launch, and Restart Now makes that now, once its current turn has ended
	- If the agent's conversation can't be resumed through the new command (some wrappers keep Claude Code's sessions elsewhere), its chat offers to revert to the previous command, or to clear the conversation and start a new one through the new command

A change to any of these settings reaches the next `ccc` you run, in a terminal that is already open.

## Judgess

Judgess is a permission auto-manager plugin for Claude Code.
It automatically handles Claude Code's permission requests to reduce permission fatigue during development.
Known-safe commands (like `cat`, `ls`, `git diff`, etc.) are approved automatically, commands that break Devora's conventions are declined with a redirect (for example, a raw `go build` is redirected to `mise exec -- go build`), and anything else is left to Claude Code's normal permission flow.
Judgess understands shell syntax (pipelines, `&&`, newlines, subshells, `$(...)`, `bash -c`, etc.), so every command in a compound command line is checked.
Judgess runs automatically when using `ccc`.

Judgess records what it does and what it does not know under `~/.claude/judgess/`:
- `audit.jsonl` -- one line per permission request with the verdict (`jq` is handy for slicing it)
- `unknown.jsonl` -- requests Judgess had no rule for

To help expand Judgess's coverage, from a Devora source checkout:
1. Run `mise run -C project-judgess classify` to label the unknown requests (approve, deny, defer, abstain, delete, or skip)
2. Have an agent implement the rules for the labelled requests (see `project-judgess/CLAUDE.md`)
3. Run `mise run -C project-judgess export` to move the labelled requests, with private details redacted, into the project's regression cases (`project-judgess/cases.json`)

## Optional Additions

### CC Status Line

A Devora-provided status line is available to show the current context-window usage and session cost.

To enable it, copy `cc-simple-statusline` to your `~/.claude/` directory and add the following to your `~/.claude/settings.json`:

```json
{
  "statusLine": {
    "type": "command",
    "command": "~/.claude/cc-simple-statusline",
    "padding": 0
  }
}
```

### Mise en place

[Mise](https://mise.jdx.dev) is a great tool to manage project-specific setups in a very automated way.
It can usually replace:
- System package managers (`apt`, `dnf`, `brew`, `nix`, etc.)
- Programming-language version managers (`nvm`, `pyenv`, `rbenv`, `asdf`, etc.)
- [Task](https://mise.jdx.dev/tasks) management tools (like common non-build-system `make` usages)

It can also automate:
- Programming-language package-managements (`npm`, `poetry`, `uv`, `gem`, `cargo`, etc.) with its [deps](https://mise.jdx.dev/dev-tools/deps.html) feature
- Setting up env-vars

## Versioning

Devora follows a date-based version format: `YYYY-MM-DD.PATCH` (e.g., `2026-03-28.0`).
Development builds between releases show as `YYYY-MM-DD.PATCH-dev.N` where N is the number of commits since the last release.

The current version is displayed in the window title.

## Cheatsheet

### Devora-wide

- Rapid `shift + shift`: Open the Command Palette for quick access to all commands and settings
- `ctrl + s`: Open the Workspace Hub on the agents (covers the whole window)
- `ctrl + shift + s`: Open shell in a new tab
- `ctrl + left / right`: Navigate between tabs (sessions)
- `ctrl + shift + left / right`: Reorder tabs
- `ctrl + 1 / 2 / 3`: Set font size to small / medium / large
- `ctrl + shift + minus / plus`: Decrease / increase font size
- `F1`: Open this User Guide (this)

### Quick Open

- `up / down` or `ctrl + p / n`: Move the selection
- `<enter>`: Open the selected file in Little Dev, or go into the selected folder
- `cmd + i`: Show or hide what git ignores, and hidden files (for a path, hidden files)
- `esc`: Close Quick Open (and, in a Little Dev window, close it, as `cmd + w` does)

### Workspace Hub

- `<enter>`: Open the selected task in a new session tab, or the selected agent in its tab
- `n`: New task (reuses or creates a workspace and opens it in a new tab), or new agent while the agents are shown
- `a`: Show the agents
- `d`: Delete the selected agent (asks first)
- `R`: Refresh Workspace Hub
- `1 / 2 / 3`: Filter workspaces by "Active" (has a task, default) / "Inactive" / "All"
- `j / k`: Navigate list
- `q`: Quit (or back in other pages)
- `esc`: Same as `q`, and also "unfocuses" on text inputs

## Troubleshooting

### Crash Logs

If Devora crashes, a log file is written to your system's temp directory with the name `devora_crash_<YYYYMMDD_HHMMSS>.log`.
On macOS, the temp directory is typically under `/var/folders/`.
The crash output also prints the exact file path to stderr.

### Dependency Issues

Open the **Health Hub** from the Command Palette, or use `debi health` to see the status of each dependency, credential, and config.

From a terminal, `debi health --verbose` shows the status and location of each dependency (`--strict` also checks optional dependencies, `--json` prints the machine-readable report the Health Hub renders).
