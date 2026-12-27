//! Prompt templates (ADR-012): a template is the ordered list of the prompt sections an agent's instructions are made
//! of. A scope keeps its own in its `templates/` folder, one `<name>.template` file each, as `inventory` keeps them;
//! the built-in ones are the files of the repository's `prompt-templates/` directory, compiled in.
//!
//! A template's file names one section per line; blank lines and the spaces around a name don't count. A name is
//! `built-in/<name>`, `global/<name>` or `profile/<name>`, or bare for the template's own scope (a built-in template's
//! names are all built-in). A first line `extends: <name>`, named the same way, makes the template its base's sections
//! followed by its own; section names can't hold a colon or a slash, so neither form can be taken for a section.
//!
//! A template that extends itself through its bases, or names a section its bases already have, or a global one that
//! names something of a profile, is refused when saved (`check`); in a file edited by hand, a loop is an error when the
//! template is resolved, and a repeated section keeps its first place.
//!
//! A line that can't be read (a name that can't be one, an `extends:` that isn't first) makes the template fail to
//! resolve, as a loop does, rather than leave a section out: an agent's instructions then stay as they were, and the
//! user is told, as for any render that fails. A repeated section loses nothing, so it is only reported.
use super::inventory::Inventory;
use super::sections;
use std::path::{Path, PathBuf};

pub use super::inventory::key;

const TEMPLATES: Inventory = Inventory {
    folder: "templates",
    extension: "template",
    noun: "template",
};

const EXTENDS: &str = "extends:";

/// The built-in template used when a profile has no template of its own.
pub const DEFAULT: &str = "Devora";

// The files of the repository's `prompt-templates/` directory, as build.rs lists them.
include!(concat!(env!("OUT_DIR"), "/builtin_templates.rs"));

/// The built-in templates Devora ships, in name order: each its name and its text.
pub fn builtins() -> impl Iterator<Item = (&'static str, &'static str)> {
    BUILTIN.iter().copied()
}

/// A built-in template's text, for a name that matches one.
pub fn builtin(name: &str) -> Option<&'static str> {
    let wanted = key(name);
    BUILTIN
        .iter()
        .find(|(found, _)| key(found) == wanted)
        .map(|(_, text)| *text)
}

/// The templates of a scope whose directory is `root`: a profile's folder, or the global config file's directory.
pub fn folder(root: &Path) -> PathBuf {
    TEMPLATES.folder(root)
}

pub fn check_name(name: &str) -> Result<(), String> {
    TEMPLATES.check_name(name)
}

/// The scope's templates, by name.
pub fn list(folder: &Path) -> Result<Vec<sections::Entry>, String> {
    TEMPLATES.list(folder)
}

/// The name a template has on disk, for a name that matches it.
pub fn find(folder: &Path, name: &str) -> Result<Option<String>, String> {
    TEMPLATES.find(folder, name)
}

pub fn read(folder: &Path, name: &str) -> Result<String, String> {
    TEMPLATES.read(folder, name)
}

/// Writes a template, creating it when there is none by that name; `check` it first.
pub fn save(folder: &Path, name: &str, content: &str) -> Result<(), String> {
    TEMPLATES.save(folder, name, content)
}

pub fn rename(folder: &Path, name: &str, new_name: &str) -> Result<(), String> {
    TEMPLATES.rename(folder, name, new_name)
}

/// Copies an entry to `new_name`, the first step of a rename that a stop can't break (`Inventory::copy`).
pub fn copy(folder: &Path, name: &str, new_name: &str) -> Result<(), String> {
    TEMPLATES.copy(folder, name, new_name)
}

pub fn remove(folder: &Path, name: &str) -> Result<(), String> {
    TEMPLATES.remove(folder, name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    BuiltIn,
    Global,
    Profile,
}

impl Scope {
    fn prefix(self) -> &'static str {
        match self {
            Scope::BuiltIn => "built-in",
            Scope::Global => "global",
            Scope::Profile => "profile",
        }
    }

    /// Whether a template of this scope may name something of `other`: a built-in one only what is built in, a global
    /// one nothing of a profile.
    fn sees(self, other: Scope) -> bool {
        match self {
            Scope::BuiltIn => other == Scope::BuiltIn,
            Scope::Global => other != Scope::Profile,
            Scope::Profile => true,
        }
    }
}

/// A section or a template, as a template names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ref {
    pub scope: Scope,
    pub name: String,
}

impl Ref {
    pub fn new(scope: Scope, name: &str) -> Self {
        Ref {
            scope,
            name: name.to_owned(),
        }
    }

    fn same(&self, other: &Ref) -> bool {
        self.scope == other.scope && key(&self.name) == key(&other.name)
    }

    /// How a template of scope `own` writes it: bare in its own scope.
    pub fn written(&self, own: Scope) -> String {
        if self.scope == own {
            self.name.clone()
        } else {
            format!("{}/{}", self.scope.prefix(), self.name)
        }
    }

    /// With its scope, whatever the file it is written in.
    pub(crate) fn describe(&self) -> String {
        format!("{}/{}", self.scope.prefix(), self.name)
    }
}

/// What a template's file says: its base, if it extends one, and its own sections, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    pub base: Option<Ref>,
    pub sections: Vec<Ref>,
}

/// Reads a template's file, written in scope `own`; each line it can't read is a problem, and is left out.
pub fn parse(text: &str, own: Scope) -> (Template, Vec<String>) {
    let mut template = Template {
        base: None,
        sections: vec![],
    };
    let mut problems = vec![];
    let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    for (index, line) in lines.enumerate() {
        if let Some(base) = line.strip_prefix(EXTENDS) {
            match (index, name_ref(base.trim(), own, check_name)) {
                (0, Ok(base)) => template.base = Some(base),
                (0, Err(problem)) => problems.push(problem),
                _ => problems.push(format!(
                    "\"{line}\": only a template's first line can say what it extends."
                )),
            }
            continue;
        }
        match name_ref(line, own, sections::check_name) {
            Ok(section) => template.sections.push(section),
            Err(problem) => problems.push(problem),
        }
    }
    (template, problems)
}

/// A template's file, for a template of scope `own`.
pub fn write(template: &Template, own: Scope) -> String {
    let base = template
        .base
        .iter()
        .map(|base| format!("{EXTENDS} {}", base.written(own)));
    let sections = template.sections.iter().map(|section| section.written(own));
    base.chain(sections).map(|line| line + "\n").collect()
}

/// The section or template a line names; `check` is the rule its name must meet.
/// How a name of what a line names is checked: a section's, or a template's.
type CheckName = fn(&str) -> Result<(), String>;

/// What a rename rewrites in a template that names the renamed thing: its `extends:` line, or its section lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Named {
    Base,
    Section,
}

/// A template's text with every line that names `from` (as its base, or as a section) naming `to` instead, the other
/// lines as they were, so a line the parser can't read isn't lost; none when no line names it.
pub fn renamed_in(text: &str, own: Scope, named: Named, from: &Ref, to: &str) -> Option<String> {
    let mut changed = false;
    let lines: String = text
        .split_inclusive('\n')
        .map(|written_line| {
            // The line's own ending (none, "\n" or "\r\n") stays as it was written.
            let line = written_line.trim_end_matches(['\n', '\r']);
            let ending = &written_line[line.len()..];
            let trimmed = line.trim();
            let (prefix, written, check): (&str, &str, CheckName) =
                match (named, trimmed.strip_prefix(EXTENDS)) {
                    (Named::Base, Some(base)) => (EXTENDS, base.trim(), check_name),
                    (Named::Section, None) if !trimmed.is_empty() => {
                        ("", trimmed, sections::check_name)
                    }
                    _ => return written_line.to_owned(),
                };
            match name_ref(written, own, check) {
                Ok(found) if found.same(from) => {
                    changed = true;
                    let renamed = Ref::new(from.scope, to).written(own);
                    match prefix {
                        "" => format!("{renamed}{ending}"),
                        prefix => format!("{prefix} {renamed}{ending}"),
                    }
                }
                _ => written_line.to_owned(),
            }
        })
        .collect();
    changed.then_some(lines)
}

/// The template a config's `agent.template` names; one without a scope, as a rename writes it, is the profile's.
pub fn named(written: &str) -> Result<Ref, String> {
    name_ref(written.trim(), Scope::Profile, check_name)
}

fn name_ref(written: &str, own: Scope, check: CheckName) -> Result<Ref, String> {
    let (scope, name) = match written.split_once('/') {
        Some(("built-in", name)) => (Scope::BuiltIn, name),
        Some(("global", name)) => (Scope::Global, name),
        Some(("profile", name)) => (Scope::Profile, name),
        Some(_) => {
            return Err(format!(
                "\"{written}\" isn't a name: a scope is built-in, global or profile."
            ))
        }
        None => (own, written),
    };
    if !own.sees(scope) {
        return Err(format!(
            "\"{written}\": a {} template can't name what a {} has.",
            own.prefix(),
            scope.prefix()
        ));
    }
    let name = name.trim();
    check(name).map_err(|problem| format!("\"{written}\": {problem}"))?;
    Ok(Ref::new(scope, name))
}

/// Where a scope's inventories are: the global config file's directory, and the profile's, if there is one.
#[derive(Debug, Clone, Copy)]
pub struct Scopes<'a> {
    pub global: &'a Path,
    pub profile: Option<&'a Path>,
}

impl Scopes<'_> {
    fn template_text(&self, template: &Ref) -> Result<String, String> {
        let missing = || format!("There's no template named \"{}\".", template.describe());
        let root = match template.scope {
            Scope::BuiltIn => {
                return builtin(&template.name)
                    .map(str::to_owned)
                    .ok_or_else(missing)
            }
            Scope::Global => self.global,
            Scope::Profile => self.profile.ok_or_else(missing)?,
        };
        let folder = folder(root);
        match find(&folder, &template.name)? {
            Some(found) => read(&folder, &found),
            None => Err(missing()),
        }
    }
}

/// A template's sections, its bases' first, as the agent's instructions are made of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub sections: Vec<Ref>,
    /// The sections a file edited by hand repeats, each kept at its first place; each names its template.
    pub problems: Vec<String>,
}

/// The sections `template` is made of, through its bases. An error when it, or a base, can't be read, has a line that
/// can't be, or extends itself.
pub fn resolve(scopes: Scopes, template: &Ref) -> Result<Resolved, String> {
    let mut resolved = Resolved {
        sections: vec![],
        problems: vec![],
    };
    resolve_into(scopes, template, &mut vec![], &mut resolved)?;
    Ok(resolved)
}

fn resolve_into(
    scopes: Scopes,
    template: &Ref,
    visiting: &mut Vec<Ref>,
    resolved: &mut Resolved,
) -> Result<(), String> {
    if visiting.iter().any(|seen| seen.same(template)) {
        return Err(format!(
            "The template \"{}\" extends itself, through {}.",
            template.describe(),
            visiting
                .iter()
                .map(Ref::describe)
                .collect::<Vec<_>>()
                .join(" → ")
        ));
    }
    let text = scopes.template_text(template)?;
    let (parsed, problems) = parse(&text, template.scope);
    if let Some(problem) = problems.into_iter().next() {
        return Err(format!(
            "The template \"{}\": {problem}",
            template.describe()
        ));
    }
    visiting.push(template.clone());
    if let Some(base) = &parsed.base {
        resolve_into(scopes, base, visiting, resolved)?;
    }
    visiting.pop();
    for section in parsed.sections {
        if resolved.sections.iter().any(|found| found.same(&section)) {
            resolved.problems.push(format!(
                "{}: \"{}\" is in it twice; it keeps its first place.",
                template.describe(),
                section.describe()
            ));
        } else {
            resolved.sections.push(section);
        }
    }
    Ok(())
}

/// Whether `template` can be saved as `name` in scope `own`: every line read, no loop through its bases, and no
/// section twice. Its sections themselves needn't exist yet.
pub fn check(scopes: Scopes, own: Scope, name: &str, text: &str) -> Result<(), String> {
    let (template, problems) = parse(text, own);
    if let Some(problem) = problems.into_iter().next() {
        return Err(problem);
    }
    let mut sections: Vec<Ref> = vec![];
    if let Some(base) = &template.base {
        let mut visiting = vec![Ref::new(own, name)];
        let mut resolved = Resolved {
            sections: vec![],
            problems: vec![],
        };
        resolve_into(scopes, base, &mut visiting, &mut resolved)?;
        sections = resolved.sections;
    }
    for section in &template.sections {
        if sections.iter().any(|found| found.same(section)) {
            return Err(format!(
                "\"{}\" is in the template twice (once through what it extends, perhaps).",
                section.describe()
            ));
        }
        sections.push(section.clone());
    }
    Ok(())
}

/// A built-in template's sections joined into one text, each separated from the next by a blank line: what an agent's
/// instructions are, before their placeholders are filled in. `None` when there's no such template or it names a
/// section that isn't built in.
pub fn compose_builtin(name: &str) -> Option<String> {
    let (template, problems) = parse(builtin(name)?, Scope::BuiltIn);
    if !problems.is_empty() || template.base.is_some() {
        return None;
    }
    let texts = template
        .sections
        .iter()
        .map(|section| sections::builtin(&section.name).map(str::trim_end))
        .collect::<Option<Vec<_>>>()?;
    Some(texts.join("\n\n") + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The default built-in template's section names, in order.
    fn default_names() -> Vec<String> {
        let (template, problems) = parse(builtin(DEFAULT).unwrap(), Scope::BuiltIn);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(template.base.is_none());
        template
            .sections
            .into_iter()
            .map(|section| section.name)
            .collect()
    }

    struct Fixture {
        _root: tempfile::TempDir,
        global: PathBuf,
        profile: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let global = root.path().join("global");
            let profile = root.path().join("profile");
            Fixture {
                _root: root,
                global,
                profile,
            }
        }

        fn scopes(&self) -> Scopes<'_> {
            Scopes {
                global: &self.global,
                profile: Some(&self.profile),
            }
        }

        fn save(&self, scope: Scope, name: &str, text: &str) {
            let root = match scope {
                Scope::Global => &self.global,
                _ => &self.profile,
            };
            save(&folder(root), name, text).unwrap();
        }

        fn resolve(&self, scope: Scope, name: &str) -> Result<Resolved, String> {
            resolve(self.scopes(), &Ref::new(scope, name))
        }
    }

    fn written(sections: &[Ref]) -> Vec<String> {
        sections.iter().map(Ref::describe).collect()
    }

    #[test]
    fn the_default_template_is_built_in_and_every_section_it_names_is_built_in() {
        assert!(
            builtin(DEFAULT).is_some(),
            "the repository's prompt-templates/ directory holds it"
        );
        for name in default_names() {
            assert!(
                sections::builtin(&name).is_some(),
                "{name:?} isn't a built-in section"
            );
        }
        assert!(compose_builtin(DEFAULT).is_some());
    }

    #[test]
    fn every_built_in_section_is_in_the_default_template_once() {
        let listed: Vec<String> = default_names().iter().map(|name| key(name)).collect();
        for (name, _) in sections::builtins() {
            let times = listed.iter().filter(|found| **found == key(name)).count();
            assert_eq!(
                times, 1,
                "{name:?} is in the default template {times} times"
            );
        }
    }

    #[test]
    fn sections_are_joined_by_a_blank_line_and_the_text_ends_in_one_newline() {
        let composed = compose_builtin(DEFAULT).unwrap();
        let first = default_names().remove(0);
        assert!(composed.starts_with(sections::builtin(&first).unwrap().trim_end()));
        assert!(composed.ends_with('\n') && !composed.ends_with("\n\n"));
        assert!(compose_builtin("No such template").is_none());
    }

    #[test]
    fn a_template_names_one_section_per_line_trimmed_and_skips_blank_lines() {
        let (template, problems) = parse(
            "Memory\n\n  Notes  \n\t\nglobal/Style\nbuilt-in/Proactiveness",
            Scope::Profile,
        );
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(template.base, None);
        assert_eq!(
            written(&template.sections),
            [
                "profile/Memory",
                "profile/Notes",
                "global/Style",
                "built-in/Proactiveness"
            ]
        );
    }

    #[test]
    fn only_the_first_line_says_what_a_template_extends() {
        let (template, problems) = parse(
            "extends: built-in/Devora\nNotes\nextends: Other",
            Scope::Profile,
        );
        assert_eq!(template.base, Some(Ref::new(Scope::BuiltIn, "Devora")));
        assert_eq!(written(&template.sections), ["profile/Notes"]);
        assert_eq!(problems.len(), 1, "{problems:?}");
    }

    #[test]
    fn a_global_template_cant_name_a_profiles_and_a_built_in_one_only_built_ins() {
        let (template, problems) = parse(
            "profile/Notes\nextends: x\nweird/Name\nStyle",
            Scope::Global,
        );
        assert_eq!(written(&template.sections), ["global/Style"]);
        assert_eq!(problems.len(), 3, "{problems:?}");
        let (template, _) = parse("Memory", Scope::BuiltIn);
        assert_eq!(written(&template.sections), ["built-in/Memory"]);
        assert!(!parse("global/Notes", Scope::BuiltIn).1.is_empty());
    }

    #[test]
    fn a_line_must_name_something_a_name_can_be() {
        for line in [
            "global/",
            "built-in/a/b",
            "extends:",
            "extends: global/",
            "profile/.hidden",
        ] {
            let (template, problems) = parse(line, Scope::Profile);
            assert_eq!(problems.len(), 1, "{line:?}: {problems:?}");
            assert!(
                template.base.is_none() && template.sections.is_empty(),
                "{line:?}"
            );
        }
    }

    #[test]
    fn a_line_that_cant_be_read_makes_the_template_fail_to_resolve_rather_than_lose_a_section() {
        let fixture = Fixture::new();
        fixture.save(
            Scope::Profile,
            "Base",
            "One
global/
",
        );
        fixture.save(
            Scope::Profile,
            "Extension",
            "extends: Base
Two
",
        );
        for name in ["Base", "Extension"] {
            let error = fixture.resolve(Scope::Profile, name).unwrap_err();
            assert!(error.contains("profile/Base"), "{error}");
        }
    }

    #[test]
    fn a_template_written_and_read_back_is_the_same() {
        let template = Template {
            base: Some(Ref::new(Scope::Global, "Team")),
            sections: vec![
                Ref::new(Scope::Profile, "Notes"),
                Ref::new(Scope::BuiltIn, "Memory"),
            ],
        };
        let text = write(&template, Scope::Profile);
        assert_eq!(text, "extends: global/Team\nNotes\nbuilt-in/Memory\n");
        assert_eq!(parse(&text, Scope::Profile), (template, vec![]));
    }

    #[test]
    fn an_extending_template_is_its_bases_sections_then_its_own_through_every_base() {
        let fixture = Fixture::new();
        fixture.save(Scope::Global, "Team", "extends: built-in/Devora\nStyle\n");
        fixture.save(
            Scope::Profile,
            "Mine",
            "extends: global/Team\nNotes\nReview\n",
        );
        let resolved = fixture.resolve(Scope::Profile, "Mine").unwrap();
        let mut expected: Vec<String> = default_names()
            .into_iter()
            .map(|name| format!("built-in/{name}"))
            .collect();
        expected.extend([
            "global/Style".into(),
            "profile/Notes".into(),
            "profile/Review".into(),
        ]);
        assert_eq!(written(&resolved.sections), expected);
        assert!(resolved.problems.is_empty(), "{:?}", resolved.problems);
    }

    #[test]
    fn a_change_to_a_base_reaches_the_templates_that_extend_it_and_not_a_copy() {
        let fixture = Fixture::new();
        fixture.save(Scope::Profile, "Base", "One\n");
        fixture.save(Scope::Profile, "Extension", "extends: Base\nTwo\n");
        fixture.save(Scope::Profile, "Copy", "One\nTwo\n");
        fixture.save(Scope::Profile, "Base", "One\nThree\n");
        let sections = |name| written(&fixture.resolve(Scope::Profile, name).unwrap().sections);
        assert_eq!(
            sections("Extension"),
            ["profile/One", "profile/Three", "profile/Two"]
        );
        assert_eq!(sections("Copy"), ["profile/One", "profile/Two"]);
    }

    #[test]
    fn a_loop_edited_into_the_files_is_an_error_naming_it_not_a_hang() {
        let fixture = Fixture::new();
        fixture.save(Scope::Profile, "A", "extends: B\nOne\n");
        fixture.save(Scope::Profile, "B", "extends: A\nTwo\n");
        let error = fixture.resolve(Scope::Profile, "A").unwrap_err();
        assert!(error.contains("extends itself"), "{error}");
        fixture.save(Scope::Profile, "Self", "extends: Self\n");
        assert!(fixture.resolve(Scope::Profile, "Self").is_err());
    }

    #[test]
    fn a_section_its_base_already_has_keeps_the_bases_place_and_is_a_problem() {
        let fixture = Fixture::new();
        fixture.save(Scope::Profile, "Base", "One\nTwo\n");
        fixture.save(
            Scope::Profile,
            "Extension",
            "extends: Base\nthree\nONE\nthree\n",
        );
        let resolved = fixture.resolve(Scope::Profile, "Extension").unwrap();
        assert_eq!(
            written(&resolved.sections),
            ["profile/One", "profile/Two", "profile/three"]
        );
        assert_eq!(resolved.problems.len(), 2, "{:?}", resolved.problems);
    }

    #[test]
    fn a_missing_base_is_an_error() {
        let fixture = Fixture::new();
        fixture.save(Scope::Profile, "Extension", "extends: Gone\nOne\n");
        assert!(fixture.resolve(Scope::Profile, "Extension").is_err());
        assert!(fixture.resolve(Scope::Profile, "Nothing").is_err());
    }

    #[test]
    fn saving_refuses_a_loop_a_repeated_section_and_what_its_scope_cant_name() {
        let fixture = Fixture::new();
        fixture.save(Scope::Profile, "Base", "extends: Mine\nOne\n");
        let check = |own, name, text| check(fixture.scopes(), own, name, text);
        assert!(check(Scope::Profile, "Mine", "extends: Base\n")
            .unwrap_err()
            .contains("extends itself"));
        assert!(check(Scope::Profile, "Mine", "extends: Mine\n").is_err());
        assert!(check(
            Scope::Profile,
            "Other",
            "extends: built-in/Devora\nbuilt-in/Memory\n"
        )
        .is_err());
        assert!(check(Scope::Profile, "Other", "Two\ntwo\n").is_err());
        assert!(check(Scope::Global, "Team", "profile/Notes\n").is_err());
        assert!(check(Scope::Profile, "Other", "extends: built-in/Devora\nNotes\n").is_ok());
    }

    #[test]
    fn a_rename_rewrites_only_the_lines_that_name_it_and_keeps_the_rest_as_they_were() {
        let text = "extends: global/Base\nOne\nprofile/one\n  bad//line\nglobal/One\n";
        let one = Ref::new(Scope::Profile, "ONE");
        assert_eq!(
            renamed_in(text, Scope::Profile, Named::Section, &one, "First").as_deref(),
            Some("extends: global/Base\nFirst\nFirst\n  bad//line\nglobal/One\n")
        );
        let base = Ref::new(Scope::Global, "base");
        assert_eq!(
            renamed_in(text, Scope::Profile, Named::Base, &base, "Root").as_deref(),
            Some("extends: global/Root\nOne\nprofile/one\n  bad//line\nglobal/One\n")
        );
        assert_eq!(
            renamed_in(text, Scope::Profile, Named::Base, &one, "X"),
            None
        );
    }
}
