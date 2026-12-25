//! `mush docs`: the documents of this version, for persons and for agents. The files are in the
//! program, so they work with no network and always agree with the version.
use anyhow::{Result, bail};
use std::fmt::Write;

struct Doc {
    id: &'static str,
    title: &'static str,
    about: &'static str,
    text: &'static str,
}

// `DOCS`, made by build.rs from docs/index.json.
include!(concat!(env!("OUT_DIR"), "/docs.rs"));

pub fn show(page: Option<&str>, search: &[String], all: bool) -> Result<String> {
    if !search.is_empty() {
        return find(search);
    }
    if all {
        return Ok(DOCS
            .iter()
            .map(|d| format!("<!-- mush docs {} -->\n{}\n", d.id, d.text.trim_end()))
            .collect::<Vec<_>>()
            .join("\n"));
    }
    match page {
        Some(p) => one(p),
        None => Ok(list()),
    }
}

fn list() -> String {
    let width = DOCS.iter().map(|d| d.id.len()).max().unwrap_or(0);
    let mut out = format!("The documents of mush {}:\n\n", env!("CARGO_PKG_VERSION"));
    for d in DOCS {
        let _ = writeln!(out, "  {:<width$}  {}", d.id, d.about);
    }
    out + "\nmush docs <page>            print a page as Markdown\n\
           mush docs --search <words>  find the sections that contain all the words\n\
           mush docs --all             print all pages\n"
}

/// `doors`, `doors.md`, `docs/doors.md` and `doors.md#tailscale` are the same page, so a link
/// in a page works as it is.
fn one(page: &str) -> Result<String> {
    let name = page.split('#').next().unwrap_or("");
    let name = name.rsplit(['/', '\\']).next().unwrap_or("").to_lowercase();
    let name = name.strip_suffix(".md").unwrap_or(&name);
    if let Some(d) = DOCS.iter().find(|d| d.id == name) {
        return Ok(format!("{}\n", d.text.trim_end()));
    }
    if name == "architecture" {
        bail!(
            "this page is not in the program: https://github.com/nquandt/mush/blob/main/docs/ARCHITECTURE.md"
        );
    }
    bail!("no page has the name \"{page}\". `mush docs` lists the pages")
}

/// The sections of a page: the heading and the text. A `#` in a code block is not a heading.
fn sections(text: &str) -> Vec<(&str, String)> {
    let (mut out, mut code) = (vec![("", String::new())], false);
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            code = !code;
        }
        if !code && line.starts_with('#') {
            out.push((line.trim_start_matches('#').trim(), String::new()));
        }
        if let Some(last) = out.last_mut() {
            last.1 += line;
            last.1.push('\n');
        }
    }
    out
}

fn find(words: &[String]) -> Result<String> {
    let words: Vec<String> = words
        .iter()
        .flat_map(|w| w.split_whitespace())
        .map(str::to_lowercase)
        .collect();
    if words.is_empty() {
        bail!("give one word or more");
    }
    let mut out = String::new();
    for d in DOCS {
        for (heading, text) in sections(d.text) {
            let low = text.to_lowercase();
            if !words.iter().all(|w| low.contains(w)) {
                continue;
            }
            let _ = writeln!(
                out,
                "{}: {}",
                d.id,
                if heading.is_empty() { d.title } else { heading }
            );
            let hits = text
                .lines()
                .filter(|l| !l.starts_with('#'))
                .filter(|l| words.iter().any(|w| l.to_lowercase().contains(w)));
            for line in hits.take(3) {
                let _ = writeln!(out, "    {}", line.trim());
            }
        }
    }
    if out.is_empty() {
        bail!("no section contains \"{}\"", words.join(" "));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_in_a_page_finds_the_page() {
        for name in ["doors", "doors.md", "docs/doors.md#tailscale", "Doors"] {
            assert!(one(name).unwrap().starts_with("# Doors"), "{name}");
        }
        assert!(one("nosuch").is_err());
    }

    #[test]
    fn search_needs_all_words_in_one_section() {
        let out = find(&["Tailscale serve".into()]).unwrap();
        assert!(out.contains("doors: Tailscale"), "{out}");
        assert!(find(&["tailscale".into(), "zzzz".into()]).is_err());
    }

    #[test]
    fn a_comment_in_code_is_not_a_heading() {
        assert_eq!(sections("# A\n```\n# b\n```\n").len(), 2);
    }

    /// A new document must go in docs/index.json, or in the list here with a reason.
    #[test]
    fn each_document_is_in_the_index() {
        // The design history: long, and only for the persons who change mush.
        let outside = ["architecture"];
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs");
        for e in std::fs::read_dir(dir).unwrap() {
            let name = e.unwrap().file_name().into_string().unwrap().to_lowercase();
            if let Some(id) = name.strip_suffix(".md") {
                assert!(
                    outside.contains(&id) || DOCS.iter().any(|d| d.id == id),
                    "{id}"
                );
            }
        }
    }
}
