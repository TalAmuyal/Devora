use std::collections::BTreeMap;

/// The built-in template, used when no `agent.template-file` is configured.
pub const DEFAULT: &str = include_str!("default-template.md");

/// Placeholders of the built-in template that may stay empty; they default to
/// an empty value, so an unset optional section doesn't block creation.
pub const OPTIONAL: [&str; 2] = ["intro", "custom.sections"];

/// Literal, single-pass {{key}} replacement. Dotted/underscored identifier keys
/// are supported. Missing keys, stray delimiters and malformed keys are errors.
/// A line of nothing but placeholders that are all empty goes, so an optional item
/// in a list leaves no gap in it; a line with text of its own stays.
pub fn render(template: &str, inputs: &BTreeMap<String, String>) -> Result<String, String> {
    let mut output = String::new();
    for line in template.split_inclusive('\n') {
        let mut rendered = String::new();
        let mut only_empty_placeholders = true;
        let mut placeholders = 0;
        walk(line, |piece| {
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

/// Collapses the blank lines that empty optional values leave into one, and
/// ends the text with a single newline.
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

/// The template's placeholders, in order of first appearance, under the same
/// syntax rules as [`render`].
pub fn placeholders(template: &str) -> Result<Vec<String>, String> {
    let mut keys: Vec<String> = vec![];
    walk(template, |piece| {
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

fn walk<'a>(
    template: &'a str,
    mut visit: impl FnMut(Piece<'a>) -> Result<(), String>,
) -> Result<(), String> {
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let before = &rest[..start];
        if before.contains("}}") {
            return Err("unmatched template closing delimiter".into());
        }
        visit(Piece::Text(before))?;
        rest = &rest[start + 2..];
        let end = rest.find("}}").ok_or("unclosed template placeholder")?;
        let key = &rest[..end];
        if !devora_config::agent::valid_placeholder_key(key) {
            return Err(format!("invalid template placeholder: {key}"));
        }
        visit(Piece::Placeholder(key))?;
        rest = &rest[end + 2..];
    }
    if rest.contains("}}") {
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

    #[test]
    fn a_line_of_only_empty_placeholders_goes_and_a_line_with_text_stays() {
        let template = "- one\n{{a}}\n  {{a}}{{b}}\n- two {{a}}\n{{c}}\n";
        assert_eq!(
            render(template, &inputs(&[("a", ""), ("b", ""), ("c", "- three")])).unwrap(),
            "- one\n- two \n- three\n"
        );
    }
}
