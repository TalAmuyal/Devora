use crate::CoreError;

/// `seconds` in Devora's shorthand for a duration ("45s", "3m 5s", "1h 4m"; `devora_core::format::duration`).
#[uniffi::export]
pub fn format_duration(seconds: u64) -> Result<String, CoreError> {
    Ok(devora_core::format::duration(seconds))
}

/// A name as it reads inside a sentence: lowercased when it is only capitalized ("Work" → "work"), else as it is
/// (`devora_core::format::in_sentence`).
#[uniffi::export]
pub fn format_in_sentence(name: String) -> Result<String, CoreError> {
    Ok(devora_core::format::in_sentence(&name))
}
