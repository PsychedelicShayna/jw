use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::tempdir;

const SHA256_ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
const SHA256_EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

fn jw(cwd: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_jw"));
    cmd.current_dir(cwd)
        .env("RAYON_NUM_THREADS", "2")
        .env("TMPDIR", cwd);
    cmd
}

fn run(cwd: &Path, args: &[&str], code: i32) -> String {
    let out = jw(cwd).args(args).output().unwrap();
    assert_eq!(out.status.code(), Some(code), "{args:?}: {out:?}");
    assert!(out.stderr.is_empty(), "{args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn assert_error(out: Output) {
    assert!(
        matches!(out.status.code(), Some(code) if code != 0 && code != 101),
        "{out:?}"
    );
    assert!(!out.stderr.is_empty(), "{out:?}");
}

fn sorted_lines(text: &str) -> Vec<&str> {
    let mut lines: Vec<_> = text.lines().collect();
    lines.sort_unstable();
    lines
}

// Historical jw indexes encode the native bytes of the XXH3-128 integer.
fn xxh3_hex(hash: u128) -> String {
    format!("{:032x}", hash.to_be())
}

#[test]
fn checksum_algorithms_emit_known_digests_immediately_followed_by_paths() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir(root.join("data")).unwrap();
    fs::write(root.join("data/abc"), b"abc").unwrap();
    fs::write(root.join("data/empty"), b"").unwrap();

    let xx_abc = xxh3_hex(0x06b05ab6733a618578af5f94892f3950);
    let xx_empty = xxh3_hex(0x99aa06d3014798d86001c324468d497f);
    for (algorithm, abc, empty) in [
        ("xxh3", xx_abc.as_str(), xx_empty.as_str()),
        (
            "blake3",
            "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85",
            "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262",
        ),
        (
            "sha224",
            "23097d223405d8228642a477bda255b32aadbce4bda0b3f7e36c9da7",
            "d14a028c2a3a2bc9476102bb288234c415a2b01f828ea62ac5b3e42f",
        ),
        ("sha256", SHA256_ABC, SHA256_EMPTY),
        (
            "sha384",
            "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7",
            "38b060a751ac96384cd9327eb1b1e36a21fdb71114be07434c0cc7bf63f6e1da274edebfe76f65fbd51ad2f14898b95b",
        ),
        (
            "sha512",
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f",
            "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e",
        ),
        ("md5", "900150983cd24fb0d6963f7d28e17f72", "d41d8cd98f00b204e9800998ecf8427e"),
    ] {
        let expected = format!("{abc}data/abc\n{empty}data/empty\n");
        let actual = run(root, &["-C", algorithm, "data"], 0);
        assert_eq!(sorted_lines(&actual), sorted_lines(&expected), "{algorithm}");
    }
}

#[test]
fn binary_files_match_one_shot_hashes_across_read_and_parallel_update_boundaries() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir(root.join("data")).unwrap();
    const CHUNK: usize = 128 * 1024;
    const BLAKE3_CHUNK: usize = 1024 * 1024;
    let mut bytes = vec![0; BLAKE3_CHUNK + 1];
    for (i, chunk) in bytes.chunks_mut(4093).enumerate() {
        chunk[0] = i as u8;
    }
    for size in [
        CHUNK - 1,
        CHUNK,
        CHUNK + 1,
        BLAKE3_CHUNK - 1,
        BLAKE3_CHUNK,
        BLAKE3_CHUNK + 1,
    ] {
        let payload = &bytes[..size];
        fs::write(root.join("data/binary"), payload).unwrap();
        let hash = xxh3_hex(xxhash_rust::xxh3::xxh3_128(payload));
        assert_eq!(
            run(root, &["-c", "data"], 0),
            format!("{hash}data/binary\n"),
            "{size} bytes"
        );
        let hash = blake3::hash(payload).to_hex();
        assert_eq!(
            run(root, &["-C", "blake3", "data"], 0),
            format!("{hash}data/binary\n"),
            "{size} bytes"
        );
    }
}

#[test]
fn traversal_filters_entries_without_pruning_visible_subdirectories() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("tree/sub")).unwrap();
    fs::create_dir(root.join("tree/.hidden")).unwrap();
    for file in ["a", ".dot", "sub/b", ".hidden/child"] {
        fs::write(root.join("tree").join(file), b"abc").unwrap();
    }

    assert_eq!(
        sorted_lines(&run(root, &["-x", "dirs", "-d", "1", "tree"], 0)),
        ["tree/.dot", "tree/a"]
    );
    assert_eq!(
        sorted_lines(&run(root, &["-l", "-x", "dirs,dot", "tree"], 0)),
        ["tree/a", "tree/sub/b"]
    );
    assert_eq!(
        sorted_lines(&run(root, &["-x", "files,dot", "tree"], 0)),
        ["tree", "tree/sub"]
    );
    let stats = run(root, &["-S", "-s", "-x", "dot", "tree"], 0);
    assert_eq!(
        stats.trim(),
        "Counted 2 files, 2 directories, and 0 misc entries."
    );
    assert_eq!(
        run(root, &["-C", "sha256", "-x", "dot", "-d", "1", "tree"], 0),
        format!("{SHA256_ABC}tree/a\n")
    );
}

#[test]
fn directory_diff_uses_each_root_and_cleans_up_after_both_outcomes() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    for tree in ["left", "snapshots/right"] {
        fs::create_dir_all(root.join(tree).join("sub")).unwrap();
        fs::write(root.join(tree).join("sub/a file"), b"abc").unwrap();
        fs::write(root.join(tree).join("same"), b"unchanged").unwrap();
    }
    let args = ["-C", "sha256", "-D", "left", "snapshots/right"];
    assert_eq!(run(root, &args, 0), "");
    assert_eq!(fs::read_dir(root).unwrap().count(), 2);

    fs::write(root.join("snapshots/right/sub/a file"), b"").unwrap();
    fs::write(root.join("left/missing"), b"abc").unwrap();
    fs::write(root.join("snapshots/right/extra"), b"").unwrap();
    let output = run(root, &args, 1);
    assert_eq!(
        output,
        format!(
            "[!(snapshots/right)] {SHA256_EMPTY} != {SHA256_ABC} == sub/a file\n\
         [-(snapshots/right)] missing\n\
         [+(snapshots/right)] {SHA256_EMPTY} extra\n"
        )
    );
    let stats = run(root, &["-S", "-s", "-D", "left", "snapshots/right"], 1);
    assert_eq!(
        stats.trim(),
        "Found 3 total discrepancies!\n  1 Mismatching Hashes\n  1 Missing Files\n  1 Excess Files"
    );
    assert_eq!(run(root, &["-S", "-D", "left", "snapshots/right"], 1), "");
    assert_eq!(fs::read_dir(root).unwrap().count(), 2);
}

#[test]
fn directory_diff_honors_depth_and_hidden_filters_independently() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("a/deep")).unwrap();
    fs::create_dir(root.join("b")).unwrap();
    fs::write(root.join("a/.hidden"), b"hidden").unwrap();
    fs::write(root.join("a/deep/file"), b"deep").unwrap();
    assert_eq!(
        run(root, &["-D", "a", "b", "-d", "1"], 1),
        "[-(b)] .hidden\n"
    );
    assert_eq!(
        run(root, &["-x", "dot", "-D", "a", "b"], 1),
        "[-(b)] deep/file\n"
    );
    let stats = run(root, &["-s", "-d", "1", "-x", "dot", "-D", "a", "b"], 0);
    assert!(stats.contains("without any discrepancies"), "{stats}");
}

#[test]
fn saved_indexes_compare_every_input_to_the_first_without_stats() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let reference = format!("{SHA256_ABC}dir/a file\n{SHA256_EMPTY}same\n");
    fs::write(root.join("one"), &reference).unwrap();
    fs::write(root.join("two"), &reference).unwrap();
    fs::write(
        root.join("three"),
        format!("{SHA256_EMPTY}dir/a file\n{SHA256_EMPTY}same\n"),
    )
    .unwrap();
    assert_eq!(run(root, &["-C", "sha256", "-D", "one", "two"], 0), "");
    let dirty = run(root, &["-C", "sha256", "-D", "one", "three", "two"], 1);
    assert_eq!(
        dirty,
        format!("[!(three)] {SHA256_EMPTY} != {SHA256_ABC} == dir/a file\n")
    );
}

#[test]
fn invalid_diff_operands_are_errors_not_clean_comparisons() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    for dir in ["a", "b", "c"] {
        fs::create_dir(root.join(dir)).unwrap();
    }
    fs::write(root.join("index"), b"").unwrap();
    for args in [
        &["-D", "index"][..],
        &["-D", "index", "absent"],
        &["-D", "index", "a"],
        &["-D", "a", "index"],
        &["-D", "a", "b", "c"],
        &["-D", "a", "b", "-r", "a"],
    ] {
        assert_error(jw(root).args(args).output().unwrap());
    }
}

#[test]
fn malformed_saved_records_cannot_silently_disappear() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("empty"), b"").unwrap();
    for bad in [
        &b"short\n"[..],
        b"zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzpath\n",
        b"0123456789abcdef0123456789abcdef\n",
        b"0123456789abcdef0123456789abcdef\xff\n",
    ] {
        fs::write(root.join("bad"), bad).unwrap();
        assert_error(jw(root).args(["-D", "empty", "bad"]).output().unwrap());
    }
}

#[cfg(unix)]
#[test]
fn directory_diff_reports_an_unusable_temp_directory() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir(root.join("a")).unwrap();
    fs::create_dir(root.join("b")).unwrap();
    let not_a_dir = root.join("regular-file");
    fs::write(&not_a_dir, b"").unwrap();
    assert_error(
        jw(root)
            .env("TMPDIR", not_a_dir)
            .args(["-D", "a", "b"])
            .output()
            .unwrap(),
    );
}

#[cfg(feature = "eval")]
#[test]
fn hybrid_indexes_select_by_size_and_detect_middle_edits() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    for dir in ["a", "b"] {
        fs::create_dir(root.join(dir)).unwrap();
        fs::write(root.join(dir).join("small"), vec![1; 131071]).unwrap();
        fs::write(root.join(dir).join("large"), vec![2; 131072]).unwrap();
    }
    for (policy, small, large) in [
        ("hybrid", "01", "03"),
        ("hybrid-reverse", "03", "01"),
        ("hybrid3", "03", "02"),
    ] {
        let text = run(root, &["-C", policy, "a"], 0);
        for (name, tag) in [("a/small", small), ("a/large", large)] {
            let record = text.lines().find(|s| s.ends_with(name)).unwrap();
            assert_eq!(&record[..2], tag);
            assert_eq!(&record[66..], name);
        }
        assert_eq!(run(root, &["-C", policy, "-D", "a", "b"], 0), "");
    }
    let mut data = vec![2; 131072];
    data[65536] ^= 1;
    fs::write(root.join("b/large"), data).unwrap();
    for policy in ["hybrid", "hybrid-reverse", "hybrid3"] {
        assert!(run(root, &["-C", policy, "-D", "a", "b"], 1).ends_with(" == large\n"));
    }
}
