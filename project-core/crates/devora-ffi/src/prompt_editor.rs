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
#[uniffi::export]
pub fn prompt_editor_spec(
    resources_dir: Option<String>,
    state_path: String,
) -> Result<PromptEditorSpec, CoreError> {
    let home = Path::new(&state_path)
        .parent()
        .ok_or_else(|| format!("the app state {state_path} has no directory"))?
        .join("neovim");
    let spec = nvim::spawn_spec(
        resources_dir.as_deref().map(Path::new),
        &home,
        std::env::var_os("PATH").as_deref(),
    )?;
    Ok(PromptEditorSpec {
        program: spec.program.display().to_string(),
        args: spec.args,
        env: spec.env.into_iter().collect(),
        env_remove: spec.env_remove,
    })
}
