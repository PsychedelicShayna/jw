#!/usr/bin/env python3
"""Build a bounded jw benchmark corpus without copying source names or contents.

    python3 bench/corpus.py /tmp/jw-mixed --source "$HOME" --max-mib 512
    python3 bench/corpus.py /tmp/jw-small --preset small
    python3 bench/corpus.py /tmp/jw-large --preset large

Source mode counts regular files on the source filesystem by logical size, skipping
symlinks and inaccessible entries. Each generated size represents the mean of an equal-count quantile of
that distribution. This keeps rare, very large files in the byte mix even when
reducing the file count substantially. Sizes are scaled down to the byte budget,
then shuffled across synthetic directories. Only aggregate JSON goes to stdout.
"""

import argparse
from collections import Counter
import hashlib
import json
import os
from pathlib import Path
import random
import stat


MIB = 1 << 20
PRESETS = {
    "small": (128, 512, 2048, 8192),
    "large": (8 * MIB, 16 * MIB, 32 * MIB, 64 * MIB),
}


def scan(root):
    device = root.stat().st_dev
    sizes = Counter()
    skipped = 0
    pending = [os.fsencode(root)]
    while pending:
        directory = pending.pop()
        try:
            with os.scandir(directory) as entries:
                for entry in entries:
                    try:
                        info = entry.stat(follow_symlinks=False)
                    except OSError:
                        skipped += 1
                        continue
                    if info.st_dev != device:
                        continue
                    if stat.S_ISDIR(info.st_mode):
                        pending.append(entry.path)
                    elif stat.S_ISREG(info.st_mode):
                        sizes[info.st_size] += 1
        except OSError:
            skipped += 1
    return sizes, skipped


def quantile_means(histogram, count, limit):
    # Measure ranks in units of 1 / bins of a file. Even when count is not
    # divisible by bins, every bin has exactly the same weight (count units).
    bins = min(count, limit)
    used = weighted_size = 0
    for size, frequency in sorted(histogram.items()):
        units = frequency * bins
        while units:
            take = min(count - used, units)
            weighted_size += take * size
            used += take
            units -= take
            if used == count:
                yield (weighted_size + count // 2) // count
                used = weighted_size = 0


def fit(sizes, budget):
    total = sum(sizes)
    if total <= budget:
        return
    # Reserve one byte per nonempty file. Cumulative rounding spends the
    # exact remaining budget without turning small files into empty ones.
    nonempty = len(sizes) - sizes.count(0)
    weight = allocated = 0
    for i, size in enumerate(sizes):
        if size:
            weight += size - 1
            target = weight * (budget - nonempty) // (total - nonempty)
            sizes[i] = 1 + target - allocated
            allocated = target


def generate(output, sizes):
    random.Random(0).shuffle(sizes)
    output.mkdir(parents=True)
    nonzero = bytes.maketrans(b"\x00", b"\xff")
    for i, size in enumerate(sizes):
        if i % 128 == 0:
            directory = output / f"d{i // 128:06d}"
            directory.mkdir()
        with (directory / f"f{i:08d}").open("xb") as handle:
            for offset in range(0, size, MIB):
                key = f"jw:{i}:{offset}".encode()
                data = hashlib.shake_128(key).digest(min(MIB, size - offset))
                handle.write(data.translate(nonzero))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("output", type=Path, help="new directory; must not already exist")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--source", type=Path, help="sample regular-file sizes from this tree")
    mode.add_argument("--preset", choices=PRESETS, help="use a synthetic size distribution")
    parser.add_argument("--max-files", type=int, default=10_000, help="file limit (default: 10000)")
    parser.add_argument("--max-mib", type=int, default=512, help="logical size limit in MiB (default: 512)")
    args = parser.parse_args()
    if args.max_files < 1 or args.max_mib < 1:
        parser.error("both limits must be positive")
    if os.path.lexists(args.output):
        parser.error("output already exists")

    budget = args.max_mib * MIB
    limit = min(args.max_files, budget)
    report = {"mode": args.preset or "source"}
    if args.source is not None:
        histogram, skipped = scan(args.source)
        count = sum(histogram.values())
        if not count:
            parser.error("no accessible regular files in source")
        report.update(source_files=count, source_bytes=sum(s * n for s, n in histogram.items()),
                      scan_errors=skipped)
        sizes = list(quantile_means(histogram, count, limit))
    else:
        pattern = PRESETS[args.preset]
        count = min(limit, max(1, budget * len(pattern) // sum(pattern)))
        sizes = [pattern[i % len(pattern)] for i in range(count)]

    fit(sizes, budget)
    try:
        generate(args.output, sizes)
    except OSError as error:
        parser.error(f"cannot create corpus: {error.strerror}")
    print(json.dumps(dict(report, files=len(sizes), bytes=sum(sizes))))


if __name__ == "__main__":
    main()
