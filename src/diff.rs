use super::*;
use std::collections::{hash_map::Entry, HashMap};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, BufWriter, Seek, Write};
use std::thread;

type Index = HashMap<String, String>;

pub(super) fn compare(
    options: &Options,
    algorithm: &HashAlgorithm,
    paths: &[String],
    bases: &[PathBuf],
) -> io::Result<bool> {
    if paths.len() < 2 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "--diff needs at least two indexes or exactly two directories.",
        ));
    }

    let mut directories = 0;
    for path in paths {
        let metadata = fs::metadata(path).map_err(|e| input_error(path, e))?;
        if metadata.is_dir() {
            directories += 1;
        } else if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{path}: expected an index file or a directory"),
            ));
        }
    }
    if directories != 0 && directories != paths.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "--diff cannot mix directories and index files.",
        ));
    }
    if directories > 2 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "--diff takes exactly two directories.",
        ));
    }
    if directories != 0 && !bases.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "--relative-to cannot be used with directory diff; each directory is its own base.",
        ));
    }
    if bases.len() > 1 && bases.len() != paths.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "--relative-to given {} times for {} indexes; give one per index, or one for all.",
                bases.len(),
                paths.len()
            ),
        ));
    }

    let index_options = (directories == 2).then(|| Options {
        silent: false,
        live_print: false,
        ..options.clone()
    });
    let read = |i: usize| {
        let path = &paths[i];
        let base = bases.get(i).or_else(|| bases.first()).map(PathBuf::as_path);
        let file = if let Some(index_options) = &index_options {
            directory_index(Path::new(path), index_options, algorithm)
        } else {
            File::open(path)
        };
        file.and_then(|file| read_index(file, base, algorithm.digest_size() * 2))
            .map_err(|e| input_error(path, e))
    };

    let mut report = Report::default();
    if directories == 2 {
        let (left, right) = thread::scope(|scope| -> io::Result<_> {
            let left = thread::Builder::new().spawn_scoped(scope, || read(0))?;
            let right = read(1);
            let left = left
                .join()
                .map_err(|_| io::Error::other("directory indexing thread panicked"))?;
            Ok((left?, right?))
        })?;
        report.compare(&left, right, &paths[1], options.silent);
    } else {
        let reference = read(0)?;
        for (i, path) in paths.iter().enumerate().skip(1) {
            report.compare(&reference, read(i)?, path, options.silent);
        }
    }
    report.print(options.print_stats)
}

fn input_error(path: &str, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{path}: {error}"))
}

fn directory_index(root: &Path, options: &Options, algorithm: &HashAlgorithm) -> io::Result<File> {
    let mut file = tempfile::tempfile()?;
    {
        let mut out = BufWriter::new(&mut file);
        write_index(root, Some(root), options, algorithm, &mut out)?;
        out.flush()?;
    }
    file.rewind()?;
    Ok(file)
}

fn read_index(file: File, base: Option<&Path>, digest_length: usize) -> io::Result<Index> {
    let mut index = Index::new();
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    for number in 1usize.. {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let text = line.strip_suffix('\n').unwrap_or(&line);
        let text = text.strip_suffix('\r').unwrap_or(text);
        let Some((hash, path)) = text.split_at_checked(digest_length).filter(|(hash, path)| {
            hash.bytes().all(|b| b.is_ascii_hexdigit()) && !path.is_empty() && !path.contains('\0')
        }) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("malformed index line {number}: expected {digest_length} hex digits followed by a path"),
            ));
        };
        match index.entry(index_key(base, path.to_owned())) {
            Entry::Vacant(entry) => {
                entry.insert(hash.to_owned());
            }
            Entry::Occupied(entry) if entry.get() != hash => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("conflicting hashes for {} on line {number}", entry.key()),
                ));
            }
            Entry::Occupied(_) => {}
        }
    }
    Ok(index)
}

#[derive(Default)]
struct Changes {
    count: usize,
    messages: Vec<String>,
}

impl Changes {
    fn record(&mut self, silent: bool, message: impl FnOnce() -> String) {
        self.count += 1;
        if !silent {
            self.messages.push(message());
        }
    }
}

#[derive(Default)]
struct Report {
    mismatches: Changes,
    missing: Changes,
    excess: Changes,
}

impl Report {
    fn compare(&mut self, reference: &Index, mut other: Index, label: &str, silent: bool) {
        for (path, expected) in reference {
            match other.remove(path) {
                Some(actual) if actual != *expected => self.mismatches.record(silent, || {
                    format!("[!({label})] {actual} != {expected} == {path}")
                }),
                None => self
                    .missing
                    .record(silent, || format!("[-({label})] {path}")),
                Some(_) => {}
            }
        }
        for (path, hash) in other {
            self.excess
                .record(silent, || format!("[+({label})] {hash} {path}"));
        }
    }

    fn print(mut self, stats: bool) -> io::Result<bool> {
        let total = self.mismatches.count + self.missing.count + self.excess.count;
        let mut out = io::stdout().lock();
        for changes in [&mut self.mismatches, &mut self.missing, &mut self.excess] {
            changes.messages.sort_unstable();
            for message in &changes.messages {
                writeln!(out, "{message}")?;
            }
        }
        if stats {
            if total == 0 {
                writeln!(out, "All entries validated without any discrepancies.")?;
            } else {
                writeln!(out, "\nFound {total} total discrepancies!")?;
                writeln!(out, "  {} Mismatching Hashes", self.mismatches.count)?;
                writeln!(out, "  {} Missing Files", self.missing.count)?;
                writeln!(out, "  {} Excess Files", self.excess.count)?;
            }
        }
        Ok(total == 0)
    }
}
