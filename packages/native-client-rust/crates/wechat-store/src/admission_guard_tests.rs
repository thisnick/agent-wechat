//! Static source-scanning CI guard preventing accidental raw descriptor opens
//! or `try_clone()` calls on live `control.sqlite` / `registry.sqlite` files
//! outside the tracked admission helper (#1209).
//!
//! Runs automatically in `cargo test -p wechat-store` on Linux, macOS, and Windows.
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("failed to read source directory {}: {e}", dir.display()));
    for entry in entries {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

fn is_test_only_file(rel: &str) -> bool {
    rel.ends_with("_tests.rs")
        || rel.ends_with("/tests.rs")
        || rel == "tests.rs"
        || rel.contains("/tests/")
        || rel.starts_with("tests/")
        || rel.ends_with("/test_accounts.rs")
        || rel == "test_accounts.rs"
}

fn is_cfg_test_attr(code: &str) -> bool {
    if code == "#[cfg(test)]" {
        return true;
    }
    let Some(inner) = code
        .strip_prefix("#[cfg(")
        .and_then(|s| s.strip_suffix(")]"))
    else {
        return false;
    };
    inner.starts_with("all(")
        && inner
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|tok| tok == "test")
}

#[derive(Default)]
struct LexState {
    block_comment_depth: usize,
    raw_string_hashes: Option<usize>,
    in_string: bool,
}

fn raw_string_start(bytes: &[u8], i: usize) -> Option<(usize, usize)> {
    let start = if bytes[i] == b'r' {
        i + 1
    } else if i + 1 < bytes.len() && bytes[i] == b'b' && bytes[i + 1] == b'r' {
        i + 2
    } else {
        return None;
    };
    // Avoid treating identifier suffixes like `err"` or `str#` as raw strings.
    if i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_') {
        return None;
    }
    let mut j = start;
    while j < bytes.len() && bytes[j] == b'#' {
        j += 1;
    }
    if j < bytes.len() && bytes[j] == b'"' {
        Some((j - start, j - i + 1))
    } else {
        None
    }
}

fn char_literal_len(bytes: &[u8], i: usize) -> Option<usize> {
    if bytes[i] != b'\'' || i + 2 >= bytes.len() {
        return None;
    }
    if bytes[i + 1] == b'\\' {
        // Escaped char literal like `'\''`, `'\"'`, `'\\'` or `'\x20'`.
        bytes[i + 3..bytes.len().min(i + 10)]
            .iter()
            .position(|&b| b == b'\'')
            .map(|offset| offset + 4)
    } else if bytes[i + 2] == b'\'' {
        Some(3)
    } else {
        None
    }
}

/// Strip `//` and nested `/* ... */` comments outside strings/chars/raw strings,
/// returning the cleaned line plus `{` and `}` counts outside literals.
fn lex_line(raw: &str, state: &mut LexState) -> (String, usize, usize) {
    let mut cleaned = String::with_capacity(raw.len());
    let mut opens = 0usize;
    let mut closes = 0usize;
    let bytes = raw.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if state.block_comment_depth > 0 {
            if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                state.block_comment_depth += 1;
                i += 2;
            } else if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                state.block_comment_depth -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if let Some(hashes) = state.raw_string_hashes {
            if bytes[i] == b'"'
                && i + hashes < bytes.len()
                && bytes[i + 1..=i + hashes].iter().all(|b| *b == b'#')
            {
                cleaned.push_str(&raw[i..=i + hashes]);
                state.raw_string_hashes = None;
                i += 1 + hashes;
            } else {
                let ch = raw[i..].chars().next().unwrap();
                cleaned.push(ch);
                i += ch.len_utf8();
            }
            continue;
        }
        if state.in_string {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                cleaned.push('\\');
                let next = raw[i + 1..].chars().next().unwrap();
                cleaned.push(next);
                i += 1 + next.len_utf8();
                continue;
            }
            if bytes[i] == b'"' {
                state.in_string = false;
            }
            let ch = raw[i..].chars().next().unwrap();
            cleaned.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            break;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            state.block_comment_depth += 1;
            i += 2;
            continue;
        }
        if let Some((hashes, len)) = raw_string_start(bytes, i) {
            cleaned.push_str(&raw[i..i + len]);
            state.raw_string_hashes = Some(hashes);
            i += len;
            continue;
        }
        if let Some(len) = char_literal_len(bytes, i) {
            cleaned.push_str(&raw[i..i + len]);
            i += len;
            continue;
        }
        if bytes[i] == b'"' {
            state.in_string = true;
            cleaned.push('"');
            i += 1;
            continue;
        }
        if bytes[i] == b'{' {
            opens += 1;
        } else if bytes[i] == b'}' {
            closes += 1;
        }
        let ch = raw[i..].chars().next().unwrap();
        cleaned.push(ch);
        i += ch.len_utf8();
    }
    (cleaned, opens, closes)
}

/// Strip comments and `#[cfg(test)]` / `#[cfg(all(..., test))]` items/blocks
/// (both top-level `mod foo;` declarations and inline `{ ... }` blocks) while
/// continuing to scan production code that follows them.
fn non_test_code_lines(source: &str) -> Vec<(usize, String, Option<String>)> {
    let mut lines = Vec::new();
    let mut lex = LexState::default();
    let mut current_fn: Option<String> = None;
    let mut pending_cfg_test = false;
    let mut skip_brace_depth: usize = 0;

    for (idx, raw) in source.lines().enumerate() {
        let line_no = idx + 1;
        let (cleaned, opens, closes) = lex_line(raw, &mut lex);
        let code = cleaned.trim();
        if code.is_empty() {
            continue;
        }
        if skip_brace_depth > 0 {
            skip_brace_depth = skip_brace_depth
                .saturating_add(opens)
                .saturating_sub(closes);
            continue;
        }
        if is_cfg_test_attr(code) {
            pending_cfg_test = true;
            continue;
        }
        if pending_cfg_test {
            if code.starts_with("#[") {
                continue;
            }
            if opens > 0 {
                skip_brace_depth = opens.saturating_sub(closes);
                pending_cfg_test = false;
                continue;
            }
            if code.ends_with(';') {
                pending_cfg_test = false;
                continue;
            }
            continue;
        }

        if let Some(name) = extract_fn_name(code) {
            current_fn = Some(name);
        }
        lines.push((line_no, code.to_owned(), current_fn.clone()));
    }
    lines
}

fn extract_fn_name(line: &str) -> Option<String> {
    let fn_pos = line.find("fn ")?;
    let prefix = &line[..fn_pos];
    if !prefix.is_empty()
        && !prefix.split_whitespace().all(|tok| {
            matches!(
                tok,
                "pub" | "pub(crate)" | "pub(super)" | "async" | "unsafe" | "const"
            )
        })
    {
        return None;
    }
    let rest = &line[fn_pos + 3..];
    let name: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

fn scan_store_file(rel: &str, source: &str) -> Vec<String> {
    const FORBIDDEN_PATTERNS: [&str; 12] = [
        "File::open(",
        "File::options(",
        "File::create(",
        "File::create_new(",
        "OpenOptions::new(",
        "OpenOptions::default(",
        ".try_clone(",
        "fs::read(",
        "fs::read_to_string(",
        "fs::write(",
        "fs::copy(",
        "sync_file(",
    ];
    let mut violations = Vec::new();
    for (line_no, code, enclosing_fn) in non_test_code_lines(source) {
        for pattern in FORBIDDEN_PATTERNS {
            if !code.contains(pattern) {
                continue;
            }
            let allowed = match (rel, enclosing_fn.as_deref(), pattern) {
                // `try_clone` is forbidden everywhere in live database code:
                // closing a dup'd descriptor strips POSIX fcntl locks.
                (_, _, ".try_clone(") => false,
                // Single tracked raw-descriptor helpers in admission.rs.
                (
                    "admission.rs",
                    Some("open_live_member" | "open_live_probe"),
                    "OpenOptions::new(",
                ) => true,
                // Scratch copy outputs, marker files (OPENING/RETAINED), and
                // out-of-process read-only CLI inspection (`wx daemon doctor`).
                (
                    "admission.rs",
                    Some("copy_to" | "write_scratch_marker" | "inspect_readonly"),
                    "OpenOptions::new(",
                ) => true,
                // `lib.rs` only uses raw opens for `owner.lock` / profile lease
                // locks, creating a missing `registry.sqlite` before SQLite
                // opens, and creating/syncing a newly staged `control.sqlite`
                // before publishing (after `drop(control)`).
                (
                    "lib.rs",
                    Some("lock" | "open_inner" | "register"),
                    "OpenOptions::new(" | "sync_file(",
                ) => true,
                // `query_plan_guard.rs` reads `.rs` source files in tests and
                // `wx-dev check-plans` to resolve caller function names; it
                // never touches live SQLite databases.
                ("query_plan_guard.rs", Some("resolve_function"), "fs::read_to_string(") => true,
                _ => false,
            };
            if !allowed {
                violations.push(format!(
                    "crates/wechat-store/src/{rel}:{line_no} (in {}): forbidden `{pattern}`: {code}",
                    enclosing_fn.as_deref().unwrap_or("<top-level>")
                ));
            }
        }
    }
    violations
}

fn find_store_raw_fd_violations(src_dir: &Path) -> Vec<String> {
    // Modules that operate strictly on non-SQLite files (official profile copies,
    // media payload blobs under agent/media/, vault encryption key, or second-process
    // probe helper which is never called on the owner process's live store).
    const NON_LIVE_DB_FILES: [&str; 4] = [
        "copy.rs",
        "media_files.rs",
        "vault.rs",
        "admission_probe.rs",
    ];
    let mut files = Vec::new();
    collect_rs_files(src_dir, &mut files);
    files.sort();
    let mut violations = Vec::new();
    for path in files {
        let rel = path
            .strip_prefix(src_dir)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if is_test_only_file(&rel) || NON_LIVE_DB_FILES.contains(&rel.as_str()) {
            continue;
        }
        let source = fs::read_to_string(&path).unwrap();
        violations.extend(scan_store_file(&rel, &source));
    }
    violations
}

fn scan_external_file(crate_name: &str, rel: &str, source: &str) -> Vec<String> {
    const DB_NAMES: [&str; 2] = ["control.sqlite", "registry.sqlite"];
    const DIRECT_OPEN_PATTERNS: [&str; 10] = [
        "File::open(",
        "File::options(",
        "File::create(",
        "OpenOptions::new(",
        "OpenOptions::default(",
        "Connection::open",
        "fs::read(",
        "fs::read_to_string(",
        "fs::write(",
        "fs::copy(",
    ];

    let parsed = non_test_code_lines(source);
    let mut fns_referencing_store_db = BTreeSet::new();
    let mut violations = Vec::new();

    for (line_no, code, enclosing_fn) in &parsed {
        // Opening SQLite directly outside `wechat-store` (or `wechat-profile`)
        // is forbidden anywhere in `wechat-api`, `wechat-core`, and `wx`.
        if code.contains("Connection::open") {
            violations.push(format!(
                "crates/{crate_name}/src/{rel}:{line_no} (in {}): direct rusqlite Connection::open outside wechat-store: {code}",
                enclosing_fn.as_deref().unwrap_or("<top-level>")
            ));
            continue;
        }
        if !DB_NAMES.iter().any(|name| code.contains(name)) {
            continue;
        }
        if let Some(name) = enclosing_fn {
            fns_referencing_store_db.insert(name.clone());
        }
        let allowed_reference = match (crate_name, rel) {
            // `wx daemon doctor` runs in a separate CLI process and delegates
            // all DB reads/writes to `wechat_store` and `wechat_core`.
            (
                "wx",
                "doctor.rs" | "doctor_discovery.rs" | "doctor_storage.rs" | "doctor_trim.rs",
            ) => true,
            ("wx", "service.rs") => code.contains(".is_file()"),
            _ => false,
        };
        if !allowed_reference {
            violations.push(format!(
                "crates/{crate_name}/src/{rel}:{line_no} (in {}): direct store database path reference: {code}",
                enclosing_fn.as_deref().unwrap_or("<top-level>")
            ));
        }
    }

    // For functions in allowlisted `wx` diagnostic files that name a store DB,
    // verify no line in that function opens or copies files directly (even when
    // the path was bound on an earlier line).
    if crate_name == "wx"
        && matches!(
            rel,
            "doctor.rs" | "doctor_discovery.rs" | "doctor_storage.rs" | "doctor_trim.rs"
        )
    {
        for (line_no, code, enclosing_fn) in &parsed {
            if enclosing_fn
                .as_ref()
                .is_some_and(|name| fns_referencing_store_db.contains(name))
            {
                for pattern in DIRECT_OPEN_PATTERNS {
                    if code.contains(pattern) {
                        violations.push(format!(
                            "crates/{crate_name}/src/{rel}:{line_no} (in {}): direct `{pattern}` in store-DB diagnostic function: {code}",
                            enclosing_fn.as_deref().unwrap_or("<top-level>")
                        ));
                    }
                }
            }
        }
    }

    violations
}

fn find_external_live_db_violations(crates_dir: &Path) -> Vec<String> {
    // `wechat-api` and `wechat-core` access store databases exclusively through
    // `wechat_store::Store` and never open `control.sqlite` or `registry.sqlite`
    // paths directly. `wx` only references them in out-of-process CLI checks:
    // `doctor*.rs` (delegating to `wechat_store::inspect_database_readonly` /
    // `read_accounts_immutable`) and `service.rs` (`is_file()` metadata check).
    const CRATES: [&str; 3] = ["wechat-api", "wechat-core", "wx"];
    let mut violations = Vec::new();
    for crate_name in CRATES {
        let src_dir = crates_dir.join(crate_name).join("src");
        let mut files = Vec::new();
        collect_rs_files(&src_dir, &mut files);
        files.sort();
        for path in files {
            let rel = path
                .strip_prefix(&src_dir)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if is_test_only_file(&rel) {
                continue;
            }
            let source = fs::read_to_string(&path).unwrap();
            violations.extend(scan_external_file(crate_name, &rel, &source));
        }
    }
    violations
}

#[test]
fn live_database_raw_opens_stay_inside_tracked_admission_helper() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let violations = find_store_raw_fd_violations(&manifest_dir.join("src"));
    assert!(
        violations.is_empty(),
        "raw descriptor open or try_clone() outside the tracked admission helper (#1209):\n{}",
        violations.join("\n")
    );
}

#[test]
fn api_core_and_wx_never_open_store_databases_directly() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let crates_dir = manifest_dir
        .parent()
        .expect("wechat-store lives under crates/");
    let violations = find_external_live_db_violations(crates_dir);
    assert!(
        violations.is_empty(),
        "unexpected store database reference outside wechat-store (#1209):\n{}",
        violations.join("\n")
    );
}

#[test]
fn guard_scanner_handles_top_level_cfg_test_raw_strings_and_catches_bypasses() {
    let sample = r###"
#[cfg(test)]
mod external_tests;

#[cfg(all(unix, test))]
mod inline_tests {
    fn ok() {
        let _ = std::fs::File::open("control.sqlite");
        let _ = '{';
    }
}

/* nested /* comment */ still commented: File::open("control.sqlite") */
fn production() {
    let _raw = r#"/* not a comment */"#;
    let _ = File::open("control.sqlite");
}
"###;
    let store_hits = scan_store_file("operations.rs", sample);
    assert_eq!(store_hits.len(), 1, "{store_hits:?}");
    assert!(store_hits[0].contains("operations.rs:16"), "{store_hits:?}");

    let api_hits = scan_external_file("wechat-api", "lib.rs", sample);
    assert_eq!(api_hits.len(), 1, "{api_hits:?}");
    assert!(
        api_hits[0].contains("wechat-api/src/lib.rs:16"),
        "{api_hits:?}"
    );

    let doctor_multiline = r#"
fn inspect_live(dir: &Path) {
    let control = dir.join("control.sqlite");
    let _ = std::fs::File::open(&control);
}
"#;
    let doctor_hits = scan_external_file("wx", "doctor.rs", doctor_multiline);
    assert_eq!(doctor_hits.len(), 1, "{doctor_hits:?}");
    assert!(
        doctor_hits[0].contains("wx/src/doctor.rs:4"),
        "{doctor_hits:?}"
    );
}
