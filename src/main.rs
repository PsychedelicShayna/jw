use clap::parser::ValueSource;
use clap::{self, value_parser, Arg, ArgAction, Command};
use jwalk::WalkDir;
use rayon::iter::*;
use std::io::{self, BufRead, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::exit;

mod diff;

pub mod hashutil;
use hashutil::*;

/// Paths from stdin, one per line. Whole lines, so paths with spaces survive;
/// blank lines are skipped.
fn read_stdin() -> io::Result<Vec<String>> {
    std::io::stdin()
        .lock()
        .lines()
        .filter(|line| !matches!(line, Ok(s) if s.is_empty()))
        .collect()
}

const EXCLUDE_FILES: usize = 1;
const EXCLUDE_DIRS: usize = 2;
const EXCLUDE_HIDDEN: usize = 4;
const EXCLUDE_OTHER: usize = 8;

#[derive(Clone, Debug)]
struct Options {
    live_print: bool,
    checksum: Option<HashAlgorithm>,
    depth: usize,
    exclude: usize,
    silent: bool,
    directories: Vec<String>,
    print_stats: bool,
    relative_to: Option<PathBuf>,
}

fn walk(root: &Path, options: &Options) -> WalkDir {
    WalkDir::new(root)
        .skip_hidden(options.exclude & EXCLUDE_HIDDEN != 0)
        .max_depth(if options.depth == 0 {
            usize::MAX
        } else {
            options.depth
        })
}

fn traverse(options: &Options, out: &mut impl Write) -> io::Result<()> {
    for dir in &options.directories {
        let mut counts = [0usize; 3];
        let mut paths = Vec::new();
        for entry in walk(Path::new(dir), options) {
            let entry = entry.map_err(io::Error::other)?;
            if options.print_stats || options.exclude & !EXCLUDE_HIDDEN != 0 {
                let kind = entry.file_type();
                let kind = if kind.is_symlink() {
                    entry.path().metadata().map_or(kind, |m| m.file_type())
                } else {
                    kind
                };
                let (slot, flag) = if kind.is_file() {
                    (0, EXCLUDE_FILES)
                } else if kind.is_dir() {
                    (1, EXCLUDE_DIRS)
                } else {
                    (2, EXCLUDE_OTHER)
                };
                if options.exclude & flag != 0 {
                    continue;
                }
                counts[slot] += 1;
            }
            if !options.silent {
                if options.live_print {
                    writeln!(out, "{}", entry.path().display())?;
                } else {
                    paths.push(entry);
                }
            }
        }
        for entry in paths {
            writeln!(out, "{}", entry.path().display())?;
        }
        if options.print_stats {
            writeln!(
                out,
                "\nCounted {} files, {} directories, and {} misc entries.",
                counts[0], counts[1], counts[2]
            )?;
        }
    }
    Ok(())
}

/// A base given as a virtual cwd, in the form the string maths below want:
/// no trailing slash, so `base + "/"` is the exact prefix a child carries.
fn base_str(base: &Path) -> &str {
    let s = base.to_str().expect("non-UTF-8 --relative-to");
    s.trim_end_matches('/')
}

/// What `cd base && jw <path-as-seen-from-there>` would have printed for a
/// path jwalk produced while walking from outside. Purely textual: jwalk
/// spells paths exactly the way the root was typed, symlinks and all, so
/// canonicalizing would leave this unable to match anything.
fn relativize<'a>(base: Option<&Path>, path: &'a str) -> &'a str {
    base.and_then(|b| path.strip_prefix(base_str(b)))
        .and_then(|s| s.strip_prefix('/'))
        .filter(|s| !s.is_empty())
        .unwrap_or(path)
}

/// Index entries have to key identically however the index was taken, so a
/// leading `./` (what walking `.` produces) is dropped once the base is gone.
fn index_key(base: Option<&Path>, path: String) -> String {
    let key = relativize(base, &path);
    let key = key.strip_prefix("./").unwrap_or(key);
    if key.len() == path.len() {
        path
    } else {
        key.to_owned()
    }
}

fn write_index(
    root: &Path,
    base: Option<&Path>,
    options: &Options,
    algorithm: &HashAlgorithm,
    out: &mut impl Write,
) -> io::Result<()> {
    let files = walk(root, options).into_iter().filter_map(|entry| {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => return Some(Err(io::Error::other(err))),
        };
        let kind = entry.file_type();
        if !kind.is_file() && !kind.is_symlink() {
            return None;
        }
        let path = entry.path();
        if kind.is_symlink() && !path.is_file() {
            return None;
        }
        Some(Ok(path))
    });
    let hash = |path: io::Result<PathBuf>| {
        let path = path?;
        let digest = hash_file(algorithm, &path)
            .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
        Ok::<_, io::Error>((path, digest))
    };
    let emit = |out: &mut dyn Write, (path, digest): (PathBuf, String)| {
        let path = path
            .into_os_string()
            .into_string()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 index path"))?;
        let recorded = relativize(base, &path);
        if recorded.contains('\n') || recorded.ends_with('\r') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("cannot represent path {recorded:?} in a line-based index"),
            ));
        }
        writeln!(out, "{digest}{recorded}")
    };
    if options.live_print && !options.silent {
        return files.par_bridge().try_for_each(|file| {
            let result = hash(file)?;
            emit(&mut io::stdout().lock(), result)
        });
    }
    let files = files.collect::<io::Result<Vec<_>>>()?;
    let hashes = files.into_par_iter().map(|path| hash(Ok(path)));
    if options.silent {
        return hashes.try_for_each(|result| result.map(drop));
    }
    let results = hashes.collect::<io::Result<Vec<_>>>()?;
    for result in results {
        emit(out, result)?;
    }
    Ok(())
}

fn run(options: &Options, out: &mut impl Write) -> io::Result<()> {
    if let Some(algorithm) = &options.checksum {
        let base = options.relative_to.as_deref();
        for dir in &options.directories {
            let root = base.map_or_else(|| PathBuf::from(dir), |base| base.join(dir));
            write_index(&root, base, options, algorithm, out)?;
        }
    } else {
        traverse(options, out)?;
    }
    out.flush()
}

fn main() {
    let matches = Command::new("jw")
        .version(env!("CARGO_PKG_VERSION"))
        .about("A CLI frontend to jwalk for blazingly fast filesystem traversal!")
        .arg(Arg::new("live-print")
            .long("live")
            .short('l')
            .action(ArgAction::SetTrue)
            .help("Display results in realtime, rather than collecting first and displaying later.")
            .long_help("Display results in realtime, rather than collecting first and displaying later.
This will result in a significant drop in performance due to the constant terminal output."))

        .arg(Arg::new("checksum")
            .long("checksum")
            .short('c')
            .action(ArgAction::SetTrue)
            .help("Generate an index of file hashes and their associated file names, and print it.")
            .long_help("Generate an index of file hashes and their associated file names, and print it.
The algorithm used by default is Xxh3, which is the recommended choice. Though
if you want to use a different algorithm, use --checksum-with (-C) instead."))

        .arg(Arg::new("checksum-algo")
            .long("checksum-with")
            .short('C')
            .value_parser(["xxh3", "blake3", "sha224", "sha256", "sha384", "sha512", "md5",
                #[cfg(feature = "eval")] "xxh32",
                #[cfg(feature = "eval")] "hybrid",
                #[cfg(feature = "eval")] "hybrid-reverse",
                #[cfg(feature = "eval")] "hybrid3",
            ])
            .default_value("xxh3")
            .ignore_case(true)
            .value_name("algorithm")
            .help("Select the algorithm for checksums or comparisons (default: XXH3-128)."))

        .arg(Arg::new("hdiff")
            .long("diff")
            .short('D')
            .value_names(["left", "right"])
            .num_args(1..)
            .help("Compare two directories or two or more checksum indexes.")
            .long_help("Compare two directories or two or more checksum indexes.
Directory pairs are indexed in parallel relative to their own roots, using
temporary files. Use -C to choose the algorithm, -d to limit depth or -x dot
to skip hidden entries. For saved indexes, use the same -C as at creation.
The first input is the reference. Exit status: 0 equal, 1 different, 2 error."))

        .arg(Arg::new("relative-to")
            .long("relative-to")
            .short('r')
            .action(ArgAction::Append)
            .value_parser(value_parser!(PathBuf))
            .value_name("path")
            .help("Behave as if this were the current directory, without cd'ing there.")
            .long_help("Behave as if this were the current directory, without cd'ing there.
An index entry is identified by its path, so two trees indexed from different
places never line up under --diff; every entry looks new on both sides even when
the bytes are identical. The fix used to be cd'ing into each root and indexing `.`
so both recorded `./sub/file`. --relative-to does that without the cd:

  jw -c -r /mnt/backup1 > a.hf        # records ./sub/file, as `cd /mnt/backup1; jw -c` would
  jw -c -r /mnt/backup2 > b.hf
  jw -s -D a.hf b.hf

With --checksum, directories default to `.` and relative ones resolve under the
base, exactly as they would from a shell sitting there. An absolute directory is
walked as typed and must sit under the base; it is recorded with the base removed.

With --diff, the base is instead removed from the entries of an index that was
written with absolute paths, so old indexes diff without being rewritten. Give it
once to apply to every index, or once per index in order:

  jw -c /mnt/backup1 > a.hf           # entries are /mnt/backup1/sub/file
  jw -c /mnt/backup2 > b.hf
  jw -s -D a.hf b.hf -r /mnt/backup1 -r /mnt/backup2

A leading `./` is ignored when comparing, so an index taken by cd'ing in, one
taken with -r, and an absolute one paired with -r under --diff all agree.

Everything is lexical. Nothing is canonicalized, because jwalk records paths
spelled exactly the way the root was typed, symlinks and all (walking `link`
records `link/f`, not `real/f`), and resolving the base would leave it unable to
match those. Spell the base the way you spell the directories."))

        .arg(Arg::new("depth")
            .long("depth")
            .short('d')
            .value_parser(value_parser!(usize))
            .value_name("limit")
            .default_value("0")
            .help("The recursion depth limit. Setting this to 1 effectively disables recursion."))


        .arg(Arg::new("exclude")
            .long("exclude")
            .short('x')
            .value_parser(["files", "dirs", "dot", "other"])
            .ignore_case(true)
            .action(ArgAction::Append)
            .value_name("t1,t2")
            .value_delimiter(',')
            .help("Exclude one or more types of entries, separated by comma.")
            .num_args(1))

        .arg(Arg::new("silent")
            .long("silent")
            .short('S')
            .action(ArgAction::SetTrue)
            .help("Suppress output, useful for benchmarking, or just counting files via --stats"))

        .arg(Arg::new("stats")
            .long("stats")
            .short('s')
            .action(ArgAction::SetTrue)
            .help("Show entry counts after traversal or a summary after comparison."))

        .arg(Arg::new("directories")
            .default_value(".")
            .num_args(1..)
            .help("The target directories to traverse, can be multiple. Use - to read paths from stdin, one per line."))
        .get_matches();

    let bases: Vec<PathBuf> = matches
        .get_many::<PathBuf>("relative-to")
        .map(|b| b.cloned().collect())
        .unwrap_or_default();

    let mut walk_dirs: Vec<String> = matches
        .get_many::<String>("directories")
        .map(|dirs| dirs.cloned().collect())
        .expect("No directories provided!");

    let dirs_given = matches!(
        matches.value_source("directories"),
        Some(ValueSource::CommandLine)
    );

    let exclude_flags = matches.get_many::<String>("exclude").map_or(0, |flags| {
        flags.fold(0, |acc, flag| match flag.to_lowercase().as_str() {
            "files" => acc | EXCLUDE_FILES,
            "dirs" => acc | EXCLUDE_DIRS,
            "dot" => acc | EXCLUDE_HIDDEN,
            "other" => acc | EXCLUDE_OTHER,
            _ => acc,
        })
    });

    let checksum_mode = matches!(
        matches.value_source("checksum"),
        Some(ValueSource::CommandLine)
    ) || matches!(
        matches.value_source("checksum-algo"),
        Some(ValueSource::CommandLine)
    );
    let algorithm = HashAlgorithm::from(matches.get_one::<String>("checksum-algo").unwrap());
    let mut options = Options {
        live_print: matches.get_flag("live-print"),
        exclude: exclude_flags,
        checksum: None,
        silent: matches.get_flag("silent"),
        depth: *matches.get_one("depth").unwrap(),
        directories: Vec::new(),
        print_stats: matches.get_flag("stats"),
        relative_to: None,
    };
    if let Some(mut checksum_files) = matches
        .get_many::<String>("hdiff")
        .map(|fp| fp.cloned().collect::<Vec<String>>())
    {
        // An option between two index files ends -D's own values, so whatever
        // landed in the positional slot is more index files, in order.
        if dirs_given {
            checksum_files.append(&mut walk_dirs);
        }

        match diff::compare(&options, &algorithm, &checksum_files, &bases) {
            Ok(equal) => exit(i32::from(!equal)),
            Err(err) => {
                eprintln!("jw: {err}");
                exit(2);
            }
        }
    }

    // clap swallows `--` as the end-of-options marker, so it can never reach us
    // as a value; `-` is the sentinel that actually arrives. It may sit among
    // real directories, and is replaced in place by the lines read from stdin.
    if let Some(at) = walk_dirs.iter().position(|s| s == "-") {
        if walk_dirs[at + 1..].iter().any(|dir| dir == "-") {
            eprintln!("jw: stdin can only be read once; give '-' once.");
            exit(2);
        }
        let paths = read_stdin().unwrap_or_else(|err| {
            eprintln!("jw: stdin: {err}");
            exit(2);
        });
        walk_dirs.splice(at..=at, paths);
    }

    let relative_to: Option<PathBuf> = match bases.len() {
        0 => None,
        1 => bases.into_iter().next(),
        n => {
            eprintln!("--relative-to given {} times; an index has one base.", n);
            exit(2);
        }
    };

    if let Some(base) = &relative_to {
        // Only a checksum index records paths, so anywhere else this would be a
        // silent no-op. Say so instead of pretending it did something.
        if !checksum_mode {
            eprintln!("--relative-to requires --checksum (-c) or --checksum-with (-C).");
            exit(2);
        }

        // Relative directories resolve under the base, so they are always inside
        // it. An absolute one is walked as typed, and the strip is lexical, so
        // one that isn't textually under the base would leave its entries
        // untouched and the index half rewritten. Refuse up front instead.
        let outside = walk_dirs
            .iter()
            .find(|d| Path::new(d).is_absolute() && !Path::new(d).starts_with(base));

        if let Some(outside) = outside {
            eprintln!(
                "--relative-to {:?} is not an ancestor of {:?}; both must be spelled the same way (no canonicalization is performed).",
                base, outside
            );
            exit(2);
        }
    }

    options.directories = walk_dirs;
    options.relative_to = relative_to;
    options.checksum = checksum_mode.then_some(algorithm);

    let result = if options.live_print {
        run(&options, &mut io::stdout())
    } else {
        run(
            &options,
            &mut BufWriter::with_capacity(128 * 1024, io::stdout().lock()),
        )
    };
    if let Err(err) = result {
        if err.kind() != io::ErrorKind::BrokenPipe {
            eprintln!("jw: {err}");
            exit(2);
        }
    }
}
