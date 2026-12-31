//! Read a bounded snapshot only when the user asks to review the prompt.
use super::{Source, workspace};
use anyhow::{Result, ensure};
use serde_json::json;
use std::{io::Read, path::Path};

fn excerpt(text: &str, tail: bool) -> String {
    const LIMIT: usize = 1500;
    let clean: String = text
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .collect();
    if clean.len() <= LIMIT {
        return clean;
    }
    if tail {
        format!(
            "…{}",
            &clean[clean.ceil_char_boundary(clean.len() - LIMIT)..]
        )
    } else {
        format!("{}…", &clean[..clean.floor_char_boundary(LIMIT)])
    }
}

fn file_text(path: &Path) -> Result<String> {
    ensure!(path.is_absolute(), "Expected an absolute file path");
    let file = crate::components::images::regular(path)?;
    let mut bytes = Vec::new();
    file.take(1504).read_to_end(&mut bytes)?;
    ensure!(!bytes.contains(&0), "Select a text file");
    Ok(excerpt(
        &String::from_utf8_lossy(&bytes).replace('\t', "    "),
        false,
    ))
}

#[derive(Debug, PartialEq)]
pub(super) enum Composition {
    Ready(String),
    Waiting(&'static str),
}

pub(super) fn input_label(name: &str) -> Option<&'static str> {
    Some(match name {
        "file" => "a file",
        "screenshot" => "a screenshot",
        "terminal" => "terminal output",
        "errors" => "failed command output",
        "latest" => "command output",
        "text" => "text",
        "diff" => "a diff",
        _ => return None,
    })
}

pub(super) fn compose(draft: &str, sources: &[Source]) -> Result<Composition> {
    ensure!(!draft.trim().is_empty(), "Describe your task first");
    let draft = draft.trim();
    let explicit = draft.split("{{").skip(1).any(|part| {
        part.split_once("}}")
            .is_some_and(|(key, _)| input_label(key).is_some())
    });
    let mut groups = std::collections::BTreeMap::<&str, String>::new();
    let mut output = String::new();
    for source in sources {
        let key = source.key();
        if explicit && !draft.contains(&format!("{{{{{key}}}}}")) {
            continue;
        }
        let text = if explicit {
            groups.entry(key).or_default()
        } else {
            &mut output
        };
        match source {
            Source::Text("text", value) if explicit => {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&excerpt(value, false));
            }
            Source::Text(name, value) => {
                text.push_str(&format!(
                    "\n\n{name}:\n{}",
                    excerpt(value, *name == "errors" || *name == "latest")
                ));
            }
            Source::File(path) => text.push_str(&format!(
                "\n\nFile: {path}\n{}",
                file_text(Path::new(path))?
            )),
            Source::Image(path) => {
                let image = Path::new(path);
                ensure!(
                    image.is_absolute() && image.is_file(),
                    "Screenshot unavailable"
                );
                text.push_str(&format!("\n\nScreenshot: {path}"));
            }
            Source::Terminal(id, title) => {
                let capture = workspace::call("pane.capture", &json!({"id":id}))?;
                let output = capture["text"].as_str().unwrap_or_default().trim();
                if !output.is_empty() {
                    text.push_str(&format!("\n\nTerminal {title}:\n{}", excerpt(output, true)));
                }
            }
        }
        ensure!(text.len() <= 8192, "Too much context. Disconnect a source");
    }
    // Expand once so placeholders embedded in untrusted tool output remain literal.
    let mut text = String::new();
    let mut rest = draft;
    while let Some((before, after)) = rest.split_once("{{") {
        text.push_str(before);
        if let Some((name, suffix)) = after.split_once("}}")
            && let Some(label) = input_label(name)
        {
            let value = groups.get(name).map(|s| s.trim()).unwrap_or_default();
            if value.is_empty() {
                return Ok(Composition::Waiting(label));
            }
            text.push_str(value);
            rest = suffix;
        } else {
            text.push_str("{{");
            rest = after;
        }
        ensure!(text.len() <= 8192, "Prompt exceeds 8 KiB");
    }
    text.push_str(rest);
    text.push_str(&output);
    ensure!(
        !text.chars().any(|c| c.is_control() && c != '\n'),
        "Unsupported control character"
    );
    ensure!(
        serde_json::to_string(&text)?.len() <= 8192,
        "Prompt exceeds 8 KiB. Shorten it or disconnect a source"
    );
    Ok(Composition::Ready(text))
}

#[test]
fn context_is_bounded_and_does_not_follow_links() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("hello.rs");
    std::fs::write(&file, "🐀".repeat(900)).unwrap();
    let source = Source::File(file.display().to_string());
    let Composition::Ready(text) = compose("Review", &[source]).unwrap() else {
        panic!("file is available")
    };
    assert!(text.ends_with("🐀…") && text.len() < 1700);
    let link = dir.path().join("alias");
    std::os::unix::fs::symlink(&file, &link).unwrap();
    assert!(file_text(&link).is_err());
    assert!(excerpt(&format!("{}end", "🐀".repeat(900)), true).ends_with("end"));
}

#[test]
fn placeholders_only_expand_requested_inputs_once() {
    let sources = [
        Source::Text("errors", "unexpected {{diff}}".into()),
        Source::File("/nonexistent".into()),
    ];
    assert_eq!(
        compose("Fix {{errors}}", &sources).unwrap(),
        Composition::Ready("Fix errors:\nunexpected {{diff}}".into())
    );
    assert_eq!(
        compose("Fix {{diff}}", &sources).unwrap(),
        Composition::Waiting("a diff")
    );
}
