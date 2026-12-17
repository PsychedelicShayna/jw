# jw - Jwalk CLI Frontend

Are you frustrated with tools like `find`, `fd`, `erd`, `lsd`, `legdur` and others that seem to excel in some areas but fall short in others? I was too, so I built a solution that prioritizes speed and simplicity above all else. The design philosophy of modern tools have a tendency to stray away from the original Linux philosophy of each command doing a single thing, and doing it very well, instead opting to cram as many features in as possible. 

This isn't necessarily a bad thing, I enjoy those features, but there are many times where I simply want to grep every single path from the root of my drive, and that's when those abstractions start backfiring. All the additional rendering tanks performance, the colorized output sometimes messes up your regex, you pipe it to Neovim and are met with a clusterfuck of ANSI escape codes. Higher level languages that are easier to make pretty CLI/TUIs with being single threaded, the creator never anticipating that someone would feed a terrabyte of data to it, and output immediately starts getting dumped to the terminal creating massive I/O bottlenecks... **enough**

Sometimes you just need to take a page out of the Sesto Elemento's book.

## What is jw exactly?
jw is a command line frontend for [jwalk](https://github.com/byron/jwalk), a blazingly fast filesystem traversal library. While jwalk itself provides unparalleled performance in recursively traversing directories, it lacks a CLI, so I created jw to fill that gap. This utility leverages the power of jwalk to allow you to efficiently sift through directories containing a massive number of files, with a focus on raw performance and minimal abstraction.

It also doubles as a way to hash a very large number of files, thanks to the insanely fast [xxHash](https://github.com/Cyan4973/xxHash) algorithm; jwalk and xxh3 go together like bread and butter.

Rather than fancy colorized outputs, TUIs, gathering statistics, etc, jw sticks to the essentials, providing the raw performance without any of the bloat.

It simply gives you the raw output as fast as possible, for you to pipe to other utilities, such as ripgrep/grep, xargs, fzf, and the like, with no additional nonsense.


https://github.com/user-attachments/assets/9f4a3cf5-4dfa-4a57-845b-a26ded3f660a



https://github.com/user-attachments/assets/f27bda63-a97f-441f-be86-2514fdc64d37


## Performance

Default output is buffered; `--live` trades throughput for immediate results. Traversal uses directory-entry types for counts and filters, following symlinks for classification. Checksums reuse read buffers across files and hash independent files in parallel. The default index still uses the original XXH3-128 byte order.

To give you a rough idea of the performance, JWalk was capable of traversing thorugh 492 GB worth of files in **3 seconds**. That's all it takes, three seconds and you can already grep for file paths.

As for Xxh3 combined with JWalk, it was capable of hashing 7.2GB across more than 10,000 files, in **500 milliseconds**. Yes, it's that fast. Stupid fast.

The SHA2 family and MD5 is also supported but that's only there for compatibility.

### A Personal Request
Making Rust go fast is a different beast than making C++ go fast. A lot of the techniques that came to mind when trying to squeeze even more performance out of this utility simply don't apply to Rust without breaking the spirit of the language. I'm not a Rust wizard, there's a lot I still don't know. However, I know for a fact that `jw` could run even faster. This [article proving that an optimization "impossible" in Rust, is possible in Rust](https://tunglevo.com/note/an-optimization-thats-impossible-in-rust/) is a prime example of how Rust has its own flavor of black magic I've yet to grasp. I welcome any and all PRs, it's a much appreciated learning experience. By all means, if you spot a way to make it faster, don't hesitate to make a PR, I'd love to learn, even if it's just shaving off a few milliseconds.

The main aspiration I have for `jw` is **speed** above all else, both traversal and hashing, but especially hashing.


https://github.com/user-attachments/assets/2db684a0-a6f6-4416-a2fc-4b65c0da5963



https://github.com/user-attachments/assets/1ecdfc70-8233-4fdb-b75d-00d3c7ca22a5



https://github.com/user-attachments/assets/9d959641-2fcd-41bc-b397-2d7098d59174




## Diffing two copies of the same tree

For a one-off comparison, run `jw -s -D /mnt/backup1 /mnt/backup2`. Both directories are indexed concurrently into private temporary files in the OS temp directory. Each root is removed before comparison, so `photos/cat.jpg` matches across roots. Temporary files close automatically, including on errors. Use `-C blake3`, `-d N` or `-x dot` to control both walks. Don't mix directories with saved indexes or supply `-r` for directory pairs.

The first operand is the reference. `!` means changed, `-` missing and `+` extra. `-S` hides details; `-s` adds totals. Exit status is 0 for equal, 1 for differences, 2 on diff errors.

An index entry is identified by its path, and `jw` records paths exactly the way you typed them. That's fine when you're re-checking the same directory later, but it falls apart the moment you want to compare two copies of the same data living under different roots: `/mnt/backup1/photos/cat.jpg` and `/mnt/backup2/photos/cat.jpg` are the same bytes, but `--diff` has no way to tell, so every single entry gets reported as missing on one side and excess on the other.

The old answer was to `cd` into each tree and index `.`, so both came out as `./photos/cat.jpg`. `--relative-to` (`-r`) is that, without the `cd`: it makes `jw` behave as if the given path were the current directory.

```sh
jw -c -r /mnt/backup1 > backup1.hf     # same bytes as: cd /mnt/backup1 && jw -c
jw -c -r /mnt/backup2 > backup2.hf
jw -s -D backup1.hf backup2.hf
```

Directories default to `.` and relative ones resolve under the base, so `jw -c -r /mnt/backup1 photos` records `photos/cat.jpg`, as it would from a shell sitting there. An absolute directory is walked as typed, has to be under the base, and is recorded with the base removed.

`--diff` takes `-r` as well, for indexes you already wrote with absolute paths. The base is stripped from that index's entries on the way in, so nothing has to be re-indexed. Give it once for every index, or once per index, in order, and it can sit right after the index it belongs to:

```sh
jw -s -D backup1.hf -r /mnt/backup1 backup2.hf -r /mnt/backup2
```

A leading `./` is ignored when comparing, so an index taken by `cd`'ing in, one taken with `-r`, and an absolute one paired with `-r` under `--diff` all agree with each other.

Everything is lexical. Nothing is canonicalized, because jwalk records paths spelled exactly the way the root was typed, symlinks and all, so the base has to be spelled the way the directories are.

## Usage

```sh
jw [OPTIONS] [directories]...
jw -x dirs,dot -d 2 src tests    # files up to two levels down
printf 'src\ntests\n' | jw -     # one root per line, spaces preserved
jw -Ss .                         # counts only
jw -C blake3 . > ../tree.hf     # keep the index outside the tree
jw -C blake3 -D ../tree.hf ../other.hf
jw -D left right
```

`-x` accepts `files`, `dirs`, `other` and `dot`, repeated or comma-separated.
Only `dot` prunes hidden trees during indexing. `-l` prints live; `-S` suppresses
entries even with `-l`. `-s` gives traversal or comparison totals.

Index records contain a fixed-width lowercase hex digest followed immediately
by a UTF-8 path and a newline. The default XXH3-128 digest occupies 32 hex digits.
Paths containing a newline or ending in a carriage return cannot be represented.
Read failures are errors; check the exit status before keeping a new index.
Index stable trees: large XXH3 and BLAKE3 inputs can be memory-mapped.
Modifying or truncating them during a scan can invalidate the mapping.
See `jw --help` for algorithms and more examples.

## Testing

Run `cargo test -j4` for the hash and CLI suites, then `cargo clippy -j4 --all-targets -- -D warnings`.
The CLI tests run the built binary against temporary trees, not your own files.

## Hash evaluation

The optional `eval` feature adds XXH32 and three experimental size policies.
It does not change `-c`. Every policy reads every byte. The decision depends
only on size, not worker timing or other files, so two independent walks agree.

| `-C` | Below 128 KiB | 128 KiB and up |
| --- | --- | --- |
| `hybrid` | XXH32 | BLAKE3 |
| `hybrid-reverse` | BLAKE3 | XXH32 |
| `hybrid3` | BLAKE3 | XXH3-128 below 64 MiB, parallel BLAKE3 otherwise |

Experimental records use a two-digit algorithm tag (`01` XXH32, `02` XXH3,
`03` BLAKE3) and a digest right-padded with zeros to 64 hex digits. Padding
doesn't add collision resistance. Don't use XXH32 for integrity checks.

With Python 3 and hyperfine, from the repository root:

```sh
work=$(mktemp -d)
python3 bench/corpus.py "$work/mixed" --source "$HOME"
python3 bench/corpus.py "$work/small" --preset small
python3 bench/corpus.py "$work/large" --preset large
python3 bench/run.py --results "$work/results" "$work/mixed" "$work/small" "$work/large"
```

Source mode scans logical sizes on one filesystem, without reading file contents
or retaining names. It averages equal-count size quantiles, scales them to fit
`--max-mib` (512 by default) and generates at most `--max-files` (10,000)
deterministic synthetic files. It models size skew, not directory structure,
compression or disk latency. A large source still takes time to scan.

Pass any existing trees to `bench/run.py` to measure them directly, or add
`--baseline /path/to/old/jw` to compare executables. Hyperfine runs the whole
CLI with output discarded, three warmups and `--runs` timed repetitions
(default 10). JSON files are numbered in argument order. Use a separate target
directory and `RUSTFLAGS='-C target-cpu=native'` to try local SIMD optimizations;
don't distribute that binary to machines with different CPUs.

To profile without overwriting an existing `perf.data`, use a scratch directory:

```sh
manifest="$PWD/Cargo.toml"
(cd "$work" && CARGO_BUILD_JOBS=4 CARGO_PROFILE_RELEASE_DEBUG=1 \
  cargo flamegraph --manifest-path "$manifest" --features eval \
  -c 'record -F 997 --call-graph dwarf,2048 -e cpu-clock:u' -- -C hybrid3 "$work/large" >/dev/null)
```
