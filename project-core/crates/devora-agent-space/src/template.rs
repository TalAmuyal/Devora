use devora_config::agent::templates;
use std::collections::BTreeMap;
use std::sync::LazyLock;

/// The built-in template, used when no `agent.template-file` is configured: the default built-in template's sections,
/// then the agent's own sections.
pub static DEFAULT: LazyLock<String> = LazyLock::new(|| {
    let composed = templates::compose_builtin(templates::DEFAULT)
        .expect("the default built-in template names built-in sections only");
    composed + "\n{{custom.sections}}\n"
});

/// Placeholders of the built-in template that may stay empty; they default to an empty value, so an unset optional section doesn't block creation.
pub const OPTIONAL: [&str; 2] = ["intro", "custom.sections"];

/// Literal, single-pass {{key}} replacement.
/// Dotted/underscored identifier keys are supported.
/// Missing keys, stray delimiters and malformed keys are errors.
/// A line of nothing but placeholders that are all empty goes, so an optional item in a list leaves no gap in it; a line with text of its own stays.
pub fn render(template: &str, inputs: &BTreeMap<String, String>) -> Result<String, String> {
    render_lines(template, inputs, false)
}

/// [`render`] for the text of a prompt section or an intro, which its writer may have written to quote another tool's
/// braces: a well-formed placeholder takes its value or is an error naming it (a typo is caught), and anything else
/// between double braces is copied as written, as are braces that don't close or have no opening (`${{ secrets.TOKEN }}`,
/// a Jinja or Handlebars example).
pub fn render_section(text: &str, inputs: &BTreeMap<String, String>) -> Result<String, String> {
    render_lines(text, inputs, true)
}

fn render_lines(
    template: &str,
    inputs: &BTreeMap<String, String>,
    quoted: bool,
) -> Result<String, String> {
    let mut output = String::new();
    for line in template.split_inclusive('\n') {
        let mut rendered = String::new();
        let mut only_empty_placeholders = true;
        let mut placeholders = 0;
        walk(line, quoted, |piece| {
            match piece {
                Piece::Text(text) => {
                    only_empty_placeholders &= text.trim().is_empty();
                    rendered.push_str(text);
                }
                Piece::Placeholder(key) => {
                    let value = inputs
                        .get(key)
                        .ok_or_else(|| format!("missing template value: {key}"))?;
                    placeholders += 1;
                    only_empty_placeholders &= value.is_empty();
                    rendered.push_str(value);
                }
            }
            Ok(())
        })?;
        if placeholders == 0 || !only_empty_placeholders {
            output.push_str(&rendered);
        }
    }
    Ok(output)
}

/// Collapses the blank lines that empty optional values leave into one, and ends the text with a single newline.
pub fn tidy(rendered: &str) -> String {
    let mut output = String::new();
    let mut blank = false;
    for line in rendered.trim().lines() {
        let line = line.trim_end();
        if line.is_empty() {
            if !blank {
                output.push('\n');
            }
            blank = true;
        } else {
            output.push_str(line);
            output.push('\n');
            blank = false;
        }
    }
    output
}

/// The template's placeholders, in order of first appearance, under the same syntax rules as [`render`].
/// [`placeholders`] for the text of a prompt section, read as [`render_section`] reads it: braces that aren't a
/// placeholder are text.
pub fn section_placeholders(text: &str) -> Vec<String> {
    let mut keys: Vec<String> = vec![];
    let _ = walk(text, true, |piece| {
        if let Piece::Placeholder(key) = piece {
            if !keys.iter().any(|k| k == key) {
                keys.push(key.into());
            }
        }
        Ok(())
    });
    keys
}

pub fn placeholders(template: &str) -> Result<Vec<String>, String> {
    let mut keys: Vec<String> = vec![];
    walk(template, false, |piece| {
        if let Piece::Placeholder(key) = piece {
            if !keys.iter().any(|k| k == key) {
                keys.push(key.into());
            }
        }
        Ok(())
    })?;
    Ok(keys)
}

enum Piece<'a> {
    Text(&'a str),
    Placeholder(&'a str),
}

/// `quoted`: the text is a section's, where braces that don't make a placeholder are text, not an error.
fn walk<'a>(
    template: &'a str,
    quoted: bool,
    mut visit: impl FnMut(Piece<'a>) -> Result<(), String>,
) -> Result<(), String> {
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let before = &rest[..start];
        if !quoted && before.contains("}}") {
            return Err("unmatched template closing delimiter".into());
        }
        visit(Piece::Text(before))?;
        rest = &rest[start + 2..];
        let Some(end) = rest.find("}}") else {
            if !quoted {
                return Err("unclosed template placeholder".into());
            }
            // The text goes on from just after the opening braces.
            visit(Piece::Text("{{"))?;
            continue;
        };
        let key = &rest[..end];
        if !devora_config::agent::valid_placeholder_key(key) {
            if !quoted {
                return Err(format!("invalid template placeholder: {key}"));
            }
            // Same: what follows the opening braces is text until the next pair of braces.
            visit(Piece::Text("{{"))?;
            continue;
        }
        visit(Piece::Placeholder(key))?;
        rest = &rest[end + 2..];
    }
    if !quoted && rest.contains("}}") {
        return Err("unmatched template closing delimiter".into());
    }
    visit(Piece::Text(rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    // The built-in template's text as it was before it was made of the built-in sections: composing them must give
    // every agent the very same instructions. It proves that one step only: the first intended edit to a built-in
    // section or template fails it, and deletes this test and its fixture, rather than editing the fixture to match.
    #[test]
    fn the_built_in_template_made_of_sections_is_the_text_it_was_before() {
        let before = include_str!("../tests/fixtures/default-template-before-sections.md");
        assert_eq!(DEFAULT.as_str(), before);
    }

    // A built-in section was checked as strictly as a template while its text was the template's: still check it so.
    #[test]
    fn every_built_in_sections_placeholders_are_known_and_its_braces_are_placeholders() {
        let known: Vec<&str> = crate::inputs::DERIVED_KEYS
            .into_iter()
            .chain(["agent.role", "intro"])
            .collect();
        let values = inputs(&known.iter().map(|key| (*key, "x")).collect::<Vec<_>>());
        for (name, text) in devora_config::agent::sections::builtins() {
            if let Err(error) = render(text, &values) {
                panic!("the built-in section {name:?}: {error}");
            }
        }
    }

    #[test]
    fn a_sections_placeholders_take_values_and_a_well_formed_unknown_one_is_an_error() {
        let values = inputs(&[("agent.name", "Vitus")]);
        assert_eq!(
            render_section("Hi {{agent.name}}", &values).unwrap(),
            "Hi Vitus"
        );
        assert_eq!(
            render_section("{{agent.nmae}}", &values).unwrap_err(),
            "missing template value: agent.nmae"
        );
    }

    #[test]
    fn braces_that_arent_a_placeholder_are_copied_as_written_in_a_section() {
        let values = inputs(&[]);
        for quoted in [
            "${{ secrets.TOKEN }}",
            "{{ name }}",
            "{{user.name | upper}}",
            "{{ not closed",
            "no opening }}",
            "{{ }}",
        ] {
            assert_eq!(render_section(quoted, &values).unwrap(), quoted, "{quoted}");
        }
        // The template itself still refuses them.
        assert!(render("{{ name }}", &values).is_err());
        assert!(render("{{ not closed", &values).is_err());
    }

    #[test]
    fn a_line_of_only_empty_placeholders_goes_and_a_line_with_text_stays() {
        let template = "- one\n{{a}}\n  {{a}}{{b}}\n- two {{a}}\n{{c}}\n";
        assert_eq!(
            render(template, &inputs(&[("a", ""), ("b", ""), ("c", "- three")])).unwrap(),
            "- one\n- two \n- three\n"
        );
    }
}
