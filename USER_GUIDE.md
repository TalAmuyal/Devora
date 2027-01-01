# User Guide

Devora is a place to work with coding agents.
You give an **agent** a name, a folder of its own and the repos it needs, and it keeps its memory and its conversation from one piece of work to the next.
Devora tells it what happens while it waits (a review, a CI result), brings you its questions, and holds everything with one button.

This guide gets you from the first launch to working with agents.
The rest of Devora is meant to be found as you go; the [reference](https://github.com/TalAmuyal/Devora/blob/master/docs/reference.md) has every detail.

## First launch

Devora needs [Claude Code](https://docs.anthropic.com/en/docs/claude-code) installed and logged in.

On its first start, Devora asks you to create a **profile**: a name and a root folder (`~/devora` by default).
A profile keeps one context apart from another, such as your company's projects and your open-source ones: each has its own repos, settings and agents.

Then give the profile its repos: clone each one into `<profile root>/repos/`, or use **Clone Repo** in the Settings Hub.
Devora picks up whatever is there.

You land on the **Workspace Hub**, Devora's home screen, which `ctrl + s` opens from anywhere.

## Your first agent

In the Workspace Hub, press `n` on the agents list to open the **New Agent** dialog.

- Give the agent a **name**. It is how you, and Devora, will address it.
- Check the **repos** it works on. It gets a git worktree of each in its own folder, so it never touches your clones or another agent's work.
- Pick its **model** and **effort**, or keep the defaults.
- Write an **intro** if you like: a few lines on who the agent is and what it is for.
- The preview on the right shows the instructions the agent will start with.

The agent opens in a tab of its own, with a chat.
Write what you want and send it with `cmd + return`; Send's tooltip shows the keys, and a setting makes Return send.

- **Replies** appear as they are written. Tool calls and the agent's thinking are hidden until you turn off **Messages only** under the prompt.
- **Permission requests** show as a card in the chat when the agent wants to run something Devora doesn't approve by itself. Answer with its buttons, or with `cmd + y` (allow), `cmd + n` (deny) or `cmd + shift + y` (always allow).
- **Stop** takes Send's place while the agent works, and ends its turn.
- The bar under the prompt shows the agent's **context** (how full its conversation is), its **model** and its **effort**; click one to change it.

`ctrl + left / right` switch between tabs, and closing a tab doesn't end the agent: open it again from the Workspace Hub and the conversation is there.

## What an agent keeps

An agent's folder is its **Agent Space**, under the profile's `agent-spaces/`.
It holds the agent's worktrees and its `memory/` folder.

- **Its conversation** survives quitting Devora, and a crash.
- **Its memory.** `memory/README.md` is the agent's memory core: its standing rules and an index of its other notes. Devora puts it in front of the agent at every session start, so what you tell an agent to remember, it has next time.
- **Compaction.** A conversation can't grow forever. When it fills 40% of the model's context window, Devora asks the agent for a short sweep (loose ends, lessons not written down yet) and then has the conversation summarized. The agent carries on from the summary and its memory core. Click the context widget to compact now, or to change the threshold for that agent.

## An agent's instructions

What an agent is told before your first message comes from a **prompt template**: a list of **prompt sections**, with the agent's name and paths filled in.
Devora's own template works as it is.

To make it yours, open the **Settings Hub** (the gear in the Workspace Hub) and go to **Agent system prompt**:

- Write a section of your own, such as how your team reviews code, or link a file you already keep.
- Build a template from sections, or extend Devora's with yours.
- An edit reaches every agent that uses the section, which is asked to refresh its session so that it runs on the new instructions.

A profile can also name **knowledge bases**: a repo or a folder where your team keeps what every agent should know.
New agents get a worktree of each and are told what it is for.

## Agents that follow things

An agent doesn't have to sit and wait.
It can subscribe to a **pull request**, a **command** or a **timer**, and Devora tells it what happened once it is idle: a review came in, CI finished, the build passed.
Ask for it in plain words ("follow this PR and fix what the review asks"), and the agent subscribes itself.

- When an agent's work is ready, it opens a pull request with Devora's `submit_pr` tool and follows it from then on.
- The tray under the prompt shows what is waiting for the agent and what it is subscribed to, and lets you remove a subscription.
- An agent acts on GitHub as you, unless you give it an identity of its own (**GitHub identity…** in the ⋯ menu under its prompt).

Subscriptions work while the agent runs; what came in while it was paused or closed reaches it when it is back.

## Your inbox

When an agent needs you, it doesn't have to wait for you to look at its tab: it sends you a message.
The inbox button in the toolbar shows how many are unread.

- A message is a **question**, something for you to know, or a **suggestion** about what misled the agent.
- Reply under the conversation, and the agent reads your answer.
- **New Message…** (or `n`) starts a conversation with any of your agents.
- The inbox takes subscriptions of your own too: a pull request, a command or a timer, each reporting into its own conversation.

## Pause, and quitting

The **Pause** button in the toolbar holds every agent: each finishes the turn it is on and then waits, across a relaunch too, until you resume.
An agent's own Pause, under its prompt, holds only that agent.

Quitting waits for agents to finish their turn, and shows who it is waiting for; you can cut it short.

## Workspaces and `ccc`

For a piece of work you do yourself in a terminal, create a **task**: in the Workspace Hub, switch to the workspaces (`1`), press `n`, pick the repos and give it a title.
Devora makes a **workspace** with a worktree of each repo, and opens a terminal in it.

In that terminal, `ccc` starts Claude Code with Devora's setup: your model and effort settings, and **Judgess**, which approves known-safe commands by itself and leaves the rest to you.
Agents run with Judgess too.

## Keys worth knowing

- Shift twice: the **Command Palette**, with every command and setting
- `ctrl + s`: the Workspace Hub
- `ctrl + left / right`: the previous and next tab
- `ctrl + shift + s`: a shell in a new tab
- `ctrl + 1 / 2 / 3`: the terminal's font size
- `F1`: this guide

## When something is wrong

- **Health Hub**, in the Command Palette, checks what Devora depends on and says how to fix what is missing; `debi health` does the same in a terminal.
- An agent that can't start says why in its chat, with **Retry**.
- Devora's log is `/tmp/devora-<timestamp>.log`.

For everything else, see the [reference](https://github.com/TalAmuyal/Devora/blob/master/docs/reference.md).
