//! Lists the built-in prompt sections and templates, the files of the repository's `prompt-sections/` (Markdown) and
//! `prompt-templates/` directories, for `agent::sections` and `agent::templates` to include; and tells Cargo to build
//! again when a directory changes, since a file that nothing mentions yet (one just added) wouldn't otherwise be
//! noticed.
use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    list("prompt-sections", "md", "sections", "builtin_sections.rs");
    list(
        "prompt-templates",
        "template",
        "templates",
        "builtin_templates.rs",
    );
}

fn list(directory: &str, extension: &str, what: &str, output: &str) {
    let folder = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap())
        .join("../../..")
        .join(directory);
    println!("cargo:rerun-if-changed={}", folder.display());
    let mut files: Vec<PathBuf> = fs::read_dir(&folder)
        .unwrap_or_else(|_| panic!("the built-in prompt {what}' directory"))
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|found| found == extension))
        .collect();
    files.sort();
    let mut listed =
        format!("// Written by build.rs: the built-in prompt {what}, in file name order.\n");
    listed.push_str(&format!("const COUNT: usize = {};\n", files.len()));
    listed.push_str("pub(super) static BUILTIN: [(&str, &str); COUNT] = [\n");
    for file in &files {
        let name = file.file_stem().unwrap().to_string_lossy();
        listed.push_str(&format!(
            "    ({name:?}, include_str!(r#\"{}\"#)),\n",
            file.display()
        ));
    }
    listed.push_str("];\n");
    fs::write(
        PathBuf::from(env::var("OUT_DIR").unwrap()).join(output),
        listed,
    )
    .unwrap();
}
