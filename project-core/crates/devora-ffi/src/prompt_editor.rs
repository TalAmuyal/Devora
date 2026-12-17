//! What the embedded Neovim prompt editor runs (`devora-nvim`), for Sapphire's NeovimKit to start.

use std::collections::HashMap;
use std::path::Path;

use devora_core::nvim;

use crate::CoreError;

#[derive(uniffi::Record)]
pub struct PromptEditorSpec {
    pub program: String,
    pub args: Vec<String>,
    pub env: HashMap<String, String>,
    pub env_remove: Vec<String>,
}

/// The prompt editor's spawn spec. Its config, data, state and cache go in `neovim` beside `state_path`, the app
/// state's database (`sapphire_state_path`), so that side-by-side installs and tests keep their own.
///
/// `resources_dir` is the app bundle's `Resources` directory, which holds the bundled Neovim and its runtime files.
/// `system_clipboard`: the editor's yank and put use the system's clipboard, as the app's do; a test's keep their own.
#[uniffi::export]
pub fn prompt_editor_spec(
    resources_dir: Option<String>,
    state_path: String,
    system_clipboard: bool,
) -> Result<PromptEditorSpec, CoreError> {
    let home = Path::new(&state_path)
        .parent()
        .ok_or_else(|| format!("the app state {state_path} has no directory"))?
        .join("neovim");
    let spec = nvim::spawn_spec(
        resources_dir.as_deref().map(Path::new),
        &home,
        std::env::var_os("PATH").as_deref(),
        if system_clipboard {
            nvim::Clipboard::System
        } else {
            nvim::Clipboard::Private
        },
    )?;
    Ok(PromptEditorSpec {
        program: spec.program.display().to_string(),
        args: spec.args,
        env: spec.env.into_iter().collect(),
        env_remove: spec.env_remove,
    })
}

/// `agent.prompt-editor-spell-file` checked: the word list's path, none for Devora's own, and what is wrong with the
/// setting, if anything, for Settings to show while the editor keeps Devora's own list.
#[derive(uniffi::Record)]
pub struct PromptEditorSpellFile {
    pub path: Option<String>,
    pub problem: Option<String>,
}

#[uniffi::export]
pub fn prompt_editor_spell_file(setting: String) -> Result<PromptEditorSpellFile, CoreError> {
    Ok(
        match devora_core::prompt_editor_config::spell_file(&setting) {
            Ok(path) => PromptEditorSpellFile {
                path: path.map(|path| path.display().to_string()),
                problem: None,
            },
            Err(problem) => PromptEditorSpellFile {
                path: None,
                problem: Some(problem),
            },
        },
    )
}
