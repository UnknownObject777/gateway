use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let dist_dir = manifest_dir.join("../../web/apps/console/dist");
    let index_path = dist_dir.join("index.html");

    println!("cargo:rerun-if-changed=../../web/apps/console/dist");
    println!("cargo:rerun-if-changed=../../web/apps/console/dist/index.html");

    let out_file = out_dir.join("embedded_console_assets.rs");

    if !index_path.is_file() {
        let fallback = "\
pub(crate) const HAS_EMBEDDED_SPA: bool = false;\n\
pub(crate) const EMBEDDED_INDEX_HTML: &[u8] = b\"\";\n\
pub(crate) fn lookup_asset(_rel_path: &str) -> Option<(&'static [u8], &'static str)> {\n\
    None\n\
}\n";
        fs::write(&out_file, fallback).expect("write fallback embedded_console_assets.rs");
        return;
    }

    let mut files = Vec::new();
    collect_files_sorted(&dist_dir, &dist_dir, &mut files);

    for (rel_unix, _) in &files {
        println!("cargo:rerun-if-changed=../../web/apps/console/dist/{rel_unix}");
    }

    let index_abs = fs::canonicalize(&index_path).expect("canonicalize dist/index.html");
    let index_abs_lit = escape_rust_path(&index_abs);

    let mut code = String::new();
    code.push_str("pub(crate) const HAS_EMBEDDED_SPA: bool = true;\n");
    let _ = writeln!(
        code,
        "pub(crate) const EMBEDDED_INDEX_HTML: &[u8] = include_bytes!(\"{index_abs_lit}\");"
    );
    code.push_str(
        "pub(crate) fn lookup_asset(rel_path: &str) -> Option<(&'static [u8], &'static str)> {\n",
    );
    code.push_str("    let normalized = rel_path.trim_start_matches('/');\n");
    code.push_str("    match normalized {\n");

    for (rel_unix, abs_path) in &files {
        let abs_canon = fs::canonicalize(abs_path).unwrap_or_else(|_| abs_path.clone());
        let abs_lit = escape_rust_path(&abs_canon);
        let rel_lit = rel_unix.replace('\\', "\\\\").replace('"', "\\\"");
        let mime = mime_for_path(rel_unix);
        let _ = writeln!(
            code,
            "        \"{rel_lit}\" => Some((include_bytes!(\"{abs_lit}\"), \"{mime}\")),"
        );
    }

    code.push_str("        _ => None,\n");
    code.push_str("    }\n");
    code.push_str("}\n");

    fs::write(&out_file, code).expect("write embedded_console_assets.rs");
}

fn collect_files_sorted(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .collect();
    paths.sort();

    for path in paths {
        if path.is_dir() {
            collect_files_sorted(root, &path, out);
        } else if path.is_file() {
            if let Ok(rel) = path.strip_prefix(root) {
                let rel_unix = rel.to_string_lossy().replace('\\', "/");
                out.push((rel_unix, path));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
}

fn escape_rust_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    stripped.replace('\\', "/")
}

fn mime_for_path(rel_unix: &str) -> &'static str {
    let ext = Path::new(rel_unix)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("json" | "map") => "application/json; charset=utf-8",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("ico") => "image/x-icon",
        _ => "application/octet-stream",
    }
}
