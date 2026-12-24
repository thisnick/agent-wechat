use super::*;
use clap::Parser;

const APP: &str = "wx0123456789abcdef";

/// A package in the format's layout: header, then name, offset and size for each file, then
/// the contents. The files may name the same bytes.
fn package(files: &[(&str, usize, usize)], data: &[u8]) -> Vec<u8> {
    let word = |value: usize| u32::try_from(value).unwrap().to_be_bytes();
    let index: usize = 4 + files
        .iter()
        .map(|(name, ..)| name.len() + 12)
        .sum::<usize>();
    let mut bytes = vec![0xbe, 0, 0, 0, 0];
    bytes.extend(word(index));
    bytes.extend(word(data.len()));
    bytes.push(0xed);
    bytes.extend(word(files.len()));
    for (name, start, size) in files {
        bytes.extend(word(name.len()));
        bytes.extend(name.as_bytes());
        bytes.extend(word(14 + index + start));
        bytes.extend(word(*size));
    }
    bytes.extend(data);
    bytes
}

fn unpack(package: Vec<u8>, target: &Path) -> Result<(usize, u64)> {
    Unpacked::stage(APP, package, target.to_owned())?.publish()
}

/// Names left in a directory, to see that a failure leaves nothing behind.
fn listing(directory: &Path) -> Vec<String> {
    fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

#[test]
fn files_are_unpacked_into_a_new_directory() {
    let temporary = tempfile::tempdir().unwrap();
    let target = temporary.path().join("demo");
    let files = [("/app.js", 0, 3), ("/pages/a/b.js", 1, 2), ("/empty", 0, 0)];
    let result = unpack(package(&files, b"xyz"), &target).unwrap();
    assert_eq!(result, (3, 5));
    assert_eq!(fs::read(target.join("app.js")).unwrap(), b"xyz");
    assert_eq!(fs::read(target.join("pages/a/b.js")).unwrap(), b"yz");
    assert_eq!(fs::read(target.join("empty")).unwrap(), b"");
    assert_eq!(listing(temporary.path()), ["demo"]);
}

#[test]
fn a_destination_is_a_full_path_in_a_directory_that_exists() {
    let current = std::env::current_dir().unwrap().canonicalize().unwrap();
    let bare = destination(Path::new("no-such-output")).unwrap();
    assert_eq!(bare, current.join("no-such-output"));
    assert_eq!(destination(Path::new("./no-such-output/")).unwrap(), bare);
    for refused in ["", ".", "..", "no-such-directory/output", "Cargo.toml"] {
        assert!(destination(Path::new(refused)).is_err(), "{refused:?}");
    }
}

#[test]
fn an_existing_directory_is_left_alone() {
    let temporary = tempfile::tempdir().unwrap();
    let target = temporary.path().join("demo");
    fs::create_dir(&target).unwrap();
    assert!(unpack(package(&[("/a", 0, 1)], b"x"), &target).is_err());
    assert!(listing(&target).is_empty());
    assert_eq!(listing(temporary.path()), ["demo"]);
}

#[test]
fn a_package_that_cannot_be_unpacked_safely_leaves_nothing_behind() {
    let deep = format!("/{}x", "d/".repeat(MAX_DEPTH));
    // Seventeen files that share 16 MiB pass every limit on the package itself.
    let shared: Vec<String> = (0..17).map(|n| format!("/{n}")).collect();
    let size = 16 * 1024 * 1024;
    let bomb: Vec<_> = shared.iter().map(|name| (name.as_str(), 0, size)).collect();
    for (label, package) in [
        ("parent", package(&[("/../out", 0, 1)], b"x")),
        ("inner parent", package(&[("/a/../../out", 0, 1)], b"x")),
        ("absolute", package(&[("//etc/out", 0, 1)], b"x")),
        ("backslash", package(&[("/..\\out", 0, 1)], b"x")),
        ("twice", package(&[("/a", 0, 1), ("/a", 0, 1)], b"x")),
        (
            "file as directory",
            package(&[("/a", 0, 1), ("/a/b", 0, 1)], b"x"),
        ),
        ("too deep", package(&[(&deep, 0, 1)], b"x")),
        ("too large", package(&bomb, &vec![0; size])),
    ] {
        let temporary = tempfile::tempdir().unwrap();
        assert!(
            unpack(package, &temporary.path().join("demo")).is_err(),
            "{label}"
        );
        assert!(listing(temporary.path()).is_empty(), "{label}");
    }
}

#[test]
fn names_windows_would_change_are_refused_there() {
    for name in [
        "C:x", "a:b", "nul", "CON.js", "com1", "LPT9.txt", "COM¹", "aux .js", "a.", "a ", "a?",
    ] {
        assert!(!windows_can_store(name), "{name}");
        let archive = Archive::open(APP, package(&[(name, 0, 1)], b"x")).unwrap();
        assert!(checked_files(&archive, true).is_err(), "{name}");
        assert!(checked_files(&archive, false).is_ok(), "{name}");
    }
    for name in [
        "app.js",
        "@babel",
        "console.js",
        "com10",
        "common",
        "页面.js",
        ".a",
    ] {
        assert!(windows_can_store(name), "{name}");
    }
}

#[test]
fn fetch_needs_somewhere_to_put_the_package() {
    let parse = |arguments: &[&str]| {
        crate::Cli::try_parse_from(["wx", "miniprogram", "fetch", APP].iter().chain(arguments))
    };
    assert!(parse(&[]).is_err());
    assert!(parse(&["-o", "a.wxapkg"]).is_ok());
    assert!(parse(&["--unpack", "a"]).is_ok());
    assert!(parse(&["--output", "a.wxapkg", "--unpack", "a"]).is_ok());
}
