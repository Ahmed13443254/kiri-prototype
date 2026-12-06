// Conditional rules loader (`.kiri/rules/*.mdc`).
// Supports YAML frontmatter (`description`, `globs`, `alwaysApply`), always
// injects `alwaysApply: true` rules, and conditionally injects glob-matching
// rules whenever the session touches (reads/writes/edits) matching paths.

use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct MdcRule {
    pub path: PathBuf,
    pub name: String,
    pub description: Option<String>,
    pub globs: Vec<String>,
    pub always_apply: bool,
    pub body: String,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Frontmatter {
    description: Option<String>,
    globs: Option<GlobsField>,
    #[serde(alias = "always_apply")]
    always_apply: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum GlobsField {
    One(String),
    Many(Vec<String>),
}

impl GlobsField {
    fn into_vec(self) -> Vec<String> {
        match self {
            GlobsField::One(s) => s
                .split(',')
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect(),
            GlobsField::Many(v) => v
                .into_iter()
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect(),
        }
    }
}

pub fn parse_mdc(path: &Path, raw: &str) -> Option<MdcRule> {
    let trimmed = raw.trim_start_matches('\u{feff}');
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("rule")
        .to_string();

    let (fm, body) = if let Some(rest) = trimmed.strip_prefix("---\n").or_else(|| trimmed.strip_prefix("---\r\n")) {
        if let Some((yaml_part, body_part)) = split_frontmatter(rest) {
            let parsed = serde_yaml::from_str::<Frontmatter>(yaml_part).unwrap_or_default();
            (parsed, body_part.trim().to_string())
        } else {
            (Frontmatter::default(), trimmed.trim().to_string())
        }
    } else {
        (Frontmatter::default(), trimmed.trim().to_string())
    };

    if body.is_empty() {
        return None;
    }

    Some(MdcRule {
        path: path.to_path_buf(),
        name,
        description: fm.description,
        globs: fm.globs.map(GlobsField::into_vec).unwrap_or_default(),
        always_apply: fm.always_apply.unwrap_or(false),
        body,
    })
}

fn split_frontmatter(s: &str) -> Option<(&str, &str)> {
    let mut offset = 0usize;
    for line in s.split_inclusive('\n') {
        let bare = line.trim_end_matches(&['\r', '\n'][..]).trim();
        if bare == "---" {
            let yaml = &s[..offset];
            let body = &s[offset + line.len()..];
            return Some((yaml, body));
        }
        offset += line.len();
    }
    None
}

pub fn discover_rules(cwd: &Path) -> Vec<MdcRule> {
    let mut dirs = Vec::new();
    let user_rules = crate::session_state::home().join("rules");
    if user_rules.is_dir() {
        dirs.push(user_rules);
    }
    let proj_rules = cwd.join(".kiri").join("rules");
    if proj_rules.is_dir() {
        dirs.push(proj_rules);
    }

    let mut rules = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let mut paths: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("mdc"))
            })
            .collect();
        paths.sort();
        for p in paths {
            if let Ok(raw) = std::fs::read_to_string(&p) {
                if let Some(rule) = parse_mdc(&p, &raw) {
                    rules.push(rule);
                }
            }
        }
    }
    rules
}

fn glob_matches_path(pattern: &str, rel_unix: &str) -> bool {
    if let Ok(glob) = globset::Glob::new(pattern) {
        if glob.compile_matcher().is_match(rel_unix) {
            return true;
        }
    }
    crate::permissions::glob_match(pattern, rel_unix)
}

pub fn matching_rules(cwd: &Path, touched_files: &[PathBuf]) -> Vec<MdcRule> {
    let all = discover_rules(cwd);
    if all.is_empty() {
        return all;
    }

    let rel_paths: Vec<String> = touched_files
        .iter()
        .map(|p| {
            let rel = p.strip_prefix(cwd).unwrap_or(p);
            rel.to_string_lossy().replace('\\', "/")
        })
        .collect();

    all.into_iter()
        .filter(|rule| {
            if rule.always_apply {
                return true;
            }
            if rule.globs.is_empty() || rel_paths.is_empty() {
                return false;
            }
            rule.globs
                .iter()
                .any(|g| rel_paths.iter().any(|rp| glob_matches_path(g, rp)))
        })
        .collect()
}

pub fn render_for_prompt(cwd: &Path, touched_files: &[PathBuf]) -> String {
    let matched = matching_rules(cwd, touched_files);
    if matched.is_empty() {
        return String::new();
    }
    let mut out = String::from("<kiri_rules>\n");
    for r in matched {
        let desc = r.description.as_deref().unwrap_or("");
        out.push_str(&format!(
            "### Rule: {} ({})\n",
            r.name,
            if desc.is_empty() { "scoped" } else { desc }
        ));
        out.push_str(&r.body);
        out.push_str("\n\n");
    }
    out.push_str("</kiri_rules>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mdc_frontmatter_and_conditional_glob_matching() {
        let dir = std::env::temp_dir().join(format!("kiri-mdc-test-{}", uuid::Uuid::new_v4()));
        let rules_dir = dir.join(".kiri").join("rules");
        std::fs::create_dir_all(&rules_dir).unwrap();

        std::fs::write(
            rules_dir.join("01-global.mdc"),
            "---\ndescription: Global style\nalwaysApply: true\n---\nAlways use strict types.\n",
        )
        .unwrap();
        std::fs::write(
            rules_dir.join("02-rust.mdc"),
            "---\ndescription: Rust rules\nglobs:\n  - \"src/**/*.rs\"\n  - \"Cargo.toml\"\nalwaysApply: false\n---\nNever use unwrap in engine.\n",
        )
        .unwrap();

        // No files touched yet: only alwaysApply rule injects.
        let matched_none = matching_rules(&dir, &[]);
        assert_eq!(matched_none.len(), 1);
        assert_eq!(matched_none[0].name, "01-global");

        // Touching a TS file does NOT inject the Rust rule.
        let matched_ts = matching_rules(&dir, &[dir.join("src/App.tsx")]);
        assert_eq!(matched_ts.len(), 1);

        // Touching a Rust file DOES inject 02-rust.
        let matched_rs = matching_rules(&dir, &[dir.join("src/exec/shell.rs")]);
        assert_eq!(matched_rs.len(), 2);
        assert!(matched_rs.iter().any(|r| r.name == "02-rust"));

        let rendered = render_for_prompt(&dir, &[dir.join("src/exec/shell.rs")]);
        assert!(rendered.contains("Always use strict types."));
        assert!(rendered.contains("Never use unwrap in engine."));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
