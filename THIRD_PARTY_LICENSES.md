# Third-Party Licenses

Devora bundles and depends on the following third-party software and assets.

## Go Dependencies

### charm.land/lipgloss/v2

- **License:** MIT
- **Source:** https://github.com/charmbracelet/lipgloss

### golang.org/x/sync

- **License:** BSD-3-Clause
- **Source:** https://github.com/golang/sync

## Assets

### Catppuccin palette

- **License:** MIT
- **Source:** https://github.com/catppuccin/catppuccin
- **Note:** Source of the Mocha hex values used in `project-debi/internal/style/styles.go`.

### Catppuccin for Kitty (Pocco81)

- **License:** MIT
- **Source:** https://github.com/catppuccin/kitty
- **Note:** The Macchiato variant in `themes/catppuccin-macchiato.conf` is taken from this port.

## Devora Sapphire

### Ghostty

- **License:** MIT
- **Source:** https://github.com/ghostty-org/ghostty
- **Note:** libghostty is built from source at a pinned commit and linked into Devora Sapphire; `project-sapphire/Sources/TerminalKit/TerminalView.swift` adapts the keyboard and IME handling of Ghostty's macOS app.

### Neovim

- **License:** Apache 2.0, and the Vim license for the code taken from Vim
- **Source:** https://github.com/neovim/neovim (its macOS arm64 release, at the version pinned in `mise.toml`)
- **Note:** bundled with Devora Sapphire, unmodified, as the embedded prompt editor (ADR-010), in `Contents/Resources/bundled-apps/nvim`, with its licence (`LICENSE.txt`) and the notices of what it contains (`THIRD_PARTY_NOTICES.txt`), both kept in `bundler/neovim`:
	- statically linked into `nvim`: libuv (MIT), LuaJIT (MIT), luv (Apache 2.0), LPeg (MIT), lua-compat-5.3 (MIT), unibilium (LGPL-3.0-or-later), utf8proc (MIT and the Unicode data licence) and tree-sitter (MIT);
	- the tree-sitter parsers in `lib/nvim/parser`: C, Lua, Vim and Markdown (MIT), Vimdoc and Query (Apache 2.0);
	- the runtime files, under the Vim license, with netrw's own licence among them.

### The prompt editor's Neovim plugins

- **Note:** vendored, unmodified, in `project-core/crates/devora-nvim/neovim/pack/devora/start`, each at the commit pinned in `project-core/crates/devora-nvim/plugins.tsv`, and bundled with Devora Sapphire as part of the prompt editor's config (ADR-010). Each keeps its licence in its own directory.
- **vim-surround** (https://github.com/tpope/vim-surround): the Vim license ("same terms as Vim itself", stated in its `doc/surround.txt`; the Vim license is in Neovim's runtime files, `:help license`).
- **targets.vim** (https://github.com/wellle/targets.vim): MIT, in its `LICENSE`.
- **render-markdown.nvim** (https://github.com/MeanderingProgrammer/render-markdown.nvim): MIT, in its `LICENSE`.

### swift-markdown

- **License:** Apache 2.0
- **Source:** https://github.com/swiftlang/swift-markdown (version 0.9.0, pinned in `project-sapphire/Package.resolved`)
- **Note:** linked into Devora Sapphire to parse the agent transcript's Markdown (ADR-014). Its NOTICE file reads:

> The Swift Markdown Project
>
> Please visit the Swift Markdown web site for more information:
>
> * https://github.com/apple/swift-markdown
>
> Copyright (c) 2021 Apple Inc. and the Swift project authors
>
> The Swift Project licenses this file to you under the Apache License, version 2.0 (the "License"); you may not use this file except in compliance with the License. You may obtain a copy of the License at:
>
> https://www.apache.org/licenses/LICENSE-2.0
>
> Unless required by applicable law or agreed to in writing, software distributed under the License is distributed on an "AS IS" BASIS, WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied. See the License for the specific language governing permissions and limitations under the License.
>
> This product contains Swift Argument Parser (Apache License 2.0, https://github.com/apple/swift-argument-parser).
>
> This product contains a derivation of the cmark-gfm project, available at https://github.com/apple/swift-cmark (BSD-2, https://github.com/github/cmark-gfm).

Swift Argument Parser is used only by swift-markdown's command-line tool, which Devora Sapphire doesn't build or ship.

### swift-cmark

- **License:** BSD 2-clause (Copyright (c) 2014, John MacFarlane), with MIT-licensed parts derived from houdini (Copyright (C) 2012 Vicent Martí), Git (Copyright 2012 GitHub, Inc.) and utf8proc (Copyright 2009 Public Software Group e. V.)
- **Source:** https://github.com/swiftlang/swift-cmark (version 0.9.0, pinned in `project-sapphire/Package.resolved`)
- **Note:** linked into Devora Sapphire through swift-markdown; its `COPYING` file has the full texts.

### highlight.js

- **License:** BSD-3-Clause
- **Source:** https://github.com/highlightjs/highlight.js (the version pinned in `web-renderer/package-lock.json`)
- **Note:** bundled with Devora Sapphire in its web renderer, unmodified (its common-languages build), to highlight the files Little Dev windows show.

### nucleo-matcher

- **License:** MPL-2.0
- **Source:** https://github.com/helix-editor/nucleo (the version pinned in `project-core/Cargo.lock`)
- **Note:** linked into Devora Sapphire, unmodified, as Quick Open's fuzzy matcher; its source is at the link above, as MPL-2.0 asks.

### notify

- **License:** CC0-1.0
- **Source:** https://github.com/notify-rs/notify (the version pinned in `project-core/Cargo.lock`)
- **Note:** linked into Devora Sapphire, unmodified, to watch the files Little Dev windows show (FSEvents on macOS).
