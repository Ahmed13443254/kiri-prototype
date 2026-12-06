// Lightweight local file, symbol, and @docs indexer.
// Respects `.gitignore` and `.kiriignore`, skips binary files and files > 512 KB,
// and runs in bounded memory with zero network access.

use serde::Serialize;
use std::path::{Path, PathBuf};

pub const MAX_INDEX_FILE_BYTES: u64 = 512 * 1024;
pub const MAX_FILES_SCANNED: usize = 4_000;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexedSymbol {
    pub name: String,
    pub kind: String,
    pub file: String,
    pub line: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexedDoc {
    pub name: String,
    pub path: String,
    pub preview: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceIndexResult {
    pub files: Vec<String>,
    pub symbols: Vec<IndexedSymbol>,
    pub docs: Vec<IndexedDoc>,
}

fn should_skip_component(path: &Path) -> bool {
    path.components().any(|c| {
        let s = c.as_os_str().to_string_lossy();
        matches!(
            s.as_ref(),
            ".git" | "node_modules" | "target" | "dist" | ".next" | "build" | ".venv" | "venv"
        )
    })
}

fn looks_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(1024).any(|&b| b == 0)
}

fn is_source_ext(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "rs" | "ts" | "tsx" | "js" | "jsx" | "mts" | "cts" | "py" | "go" | "java" | "kt" | "c" | "cpp" | "h" | "hpp" | "cs" | "rb" | "php"
    )
}

fn extract_symbols(rel: &str, text: &str, out: &mut Vec<IndexedSymbol>) {
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with("//") || trimmed.starts_with('#') || trimmed.starts_with("/*") {
            continue;
        }
        let cleaned = trimmed
            .strip_prefix("export default ")
            .or_else(|| trimmed.strip_prefix("export "))
            .or_else(|| trimmed.strip_prefix("pub(crate) "))
            .or_else(|| trimmed.strip_prefix("pub(super) "))
            .or_else(|| trimmed.strip_prefix("pub "))
            .unwrap_or(trimmed);
        let cleaned = cleaned.strip_prefix("async ").unwrap_or(cleaned);

        let candidate: Option<(&str, &str)> = if let Some(r) = cleaned.strip_prefix("fn ") {
            Some(("fn", r))
        } else if let Some(r) = cleaned.strip_prefix("function ") {
            Some(("function", r))
        } else if let Some(r) = cleaned.strip_prefix("struct ") {
            Some(("struct", r))
        } else if let Some(r) = cleaned.strip_prefix("enum ") {
            Some(("enum", r))
        } else if let Some(r) = cleaned.strip_prefix("trait ") {
            Some(("trait", r))
        } else if let Some(r) = cleaned.strip_prefix("interface ") {
            Some(("interface", r))
        } else if let Some(r) = cleaned.strip_prefix("class ") {
            Some(("class", r))
        } else if let Some(r) = cleaned.strip_prefix("type ") {
            Some(("type", r))
        } else if let Some(r) = cleaned.strip_prefix("def ") {
            Some(("def", r))
        } else if let Some(r) = cleaned.strip_prefix("const ") {
            Some(("const", r))
        } else {
            None
        };

        let Some((kind, rest)) = candidate else { continue };
        let ident: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '$')
            .collect();
        if ident.len() >= 2 {
            out.push(IndexedSymbol {
                name: ident,
                kind: kind.to_string(),
                file: rel.to_string(),
                line: idx + 1,
            });
        }
    }
}

pub fn search_workspace(root: &Path, query: &str, max_results: usize) -> WorkspaceIndexResult {
    let q = query.trim().to_ascii_lowercase();
    let mut files = Vec::new();
    let mut symbols = Vec::new();

    let mut builder = ignore::WalkBuilder::new(root);
    builder
        .hidden(false)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .add_custom_ignore_filename(".kiriignore")
        .filter_entry(|e| !should_skip_component(e.path()));

    let mut scanned = 0usize;
    for entry in builder.build().flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        scanned += 1;
        if scanned > MAX_FILES_SCANNED {
            break;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if meta.len() > MAX_INDEX_FILE_BYTES {
            continue;
        }
        let rel = p
            .strip_prefix(root)
            .unwrap_or(p)
            .to_string_lossy()
            .replace('\\', "/");
        if rel.is_empty() {
            continue;
        }

        if q.is_empty() || rel.to_ascii_lowercase().contains(&q) {
            if files.len() < max_results {
                files.push(rel.clone());
            }
        }

        if is_source_ext(p) && symbols.len() < max_results * 4 {
            if let Ok(bytes) = std::fs::read(p) {
                if !looks_binary(&bytes) {
                    let text = String::from_utf8_lossy(&bytes);
                    let mut file_syms = Vec::new();
                    extract_symbols(&rel, &text, &mut file_syms);
                    for s in file_syms {
                        if q.is_empty() || s.name.to_ascii_lowercase().contains(&q) {
                            symbols.push(s);
                            if symbols.len() >= max_results {
                                break;
                            }
                        }
                    }
                }
            }
        }
    }

    let docs = list_local_docs(root, &q, 15);
    WorkspaceIndexResult {
        files,
        symbols,
        docs,
    }
}

pub fn list_local_docs(root: &Path, query_lower: &str, max_docs: usize) -> Vec<IndexedDoc> {
    let dirs = [
        root.join(".kiri").join("docs"),
        crate::db::kiri_home().join("docs"),
    ];
    let mut out = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let p: PathBuf = entry.path();
            if !p.is_file() {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if meta.len() > MAX_INDEX_FILE_BYTES {
                continue;
            }
            let name = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            if name.is_empty() {
                continue;
            }
            if !query_lower.is_empty() && !name.to_ascii_lowercase().contains(query_lower) {
                continue;
            }
            let preview = std::fs::read_to_string(&p)
                .map(|s| s.lines().take(6).collect::<Vec<_>>().join("\n"))
                .unwrap_or_default();
            out.push(IndexedDoc {
                name,
                path: p.to_string_lossy().to_string(),
                preview,
            });
            if out.len() >= max_docs {
                return out;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexer_respects_kiriignore_skips_oversized_and_extracts_symbols() {
        let dir = std::env::temp_dir().join(format!("kiri-idx-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("ignored_dir")).unwrap();
        std::fs::create_dir_all(dir.join(".kiri").join("docs")).unwrap();

        std::fs::write(dir.join(".kiriignore"), "ignored_dir/\n*.secret.ts\n").unwrap();
        std::fs::write(
            dir.join("src/auth.ts"),
            "export interface AuthToken { sub: string }\nexport async function verifyUserToken() {}\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("ignored_dir/hidden.ts"),
            "export function shouldNotAppear() {}\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("src/keys.secret.ts"),
            "export const SECRET_FN = 1;\n",
        )
        .unwrap();
        std::fs::write(dir.join("src/huge.ts"), "a".repeat(600 * 1024)).unwrap();
        std::fs::write(dir.join(".kiri/docs/tauri-ipc.md"), "# Tauri IPC Guide\nLocal only.\n").unwrap();

        let res = search_workspace(&dir, "", 50);
        assert!(res.files.iter().any(|f| f == "src/auth.ts"));
        assert!(!res.files.iter().any(|f| f.contains("ignored_dir")));
        assert!(!res.files.iter().any(|f| f.contains("keys.secret.ts")));
        assert!(!res.files.iter().any(|f| f.contains("huge.ts")));

        assert!(res.symbols.iter().any(|s| s.name == "AuthToken" && s.kind == "interface"));
        assert!(res.symbols.iter().any(|s| s.name == "verifyUserToken" && s.kind == "function"));
        assert!(!res.symbols.iter().any(|s| s.name == "shouldNotAppear"));
        assert!(res.docs.iter().any(|d| d.name == "tauri-ipc"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
