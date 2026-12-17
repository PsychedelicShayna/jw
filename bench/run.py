"""Compare full index creation on one or more already prepared trees."""
import argparse
import os
from pathlib import Path
import shlex
import subprocess


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('trees', nargs='+', type=Path)
    parser.add_argument('--runs', type=int, default=10)
    parser.add_argument('--baseline', type=Path, help='optional original jw executable')
    parser.add_argument('--results', type=Path, required=True)
    args = parser.parse_args()
    args.results.mkdir(parents=True, exist_ok=True)
    root = Path(__file__).resolve().parents[1]
    subprocess.run(['cargo', 'build', '-j4', '--release', '--features', 'eval'], cwd=root, check=True)
    binary = Path(os.environ.get('CARGO_TARGET_DIR', root / 'target')).resolve() / 'release/jw'
    for n, tree in enumerate(args.trees):
        if not tree.is_dir():
            parser.error(f'not a directory: {tree}')
        print(f'Target {n}: {tree}', flush=True)
        commands = ['hyperfine', '--shell=none', '--warmup=3', f'--runs={args.runs}',
                    '--export-json', str(args.results / f'{n}.json')]
        for name, flags in [('walk', []), ('xxh3', ['-c']), ('blake3', ['-C', 'blake3']),
                            ('xxh32', ['-C', 'xxh32']), ('hybrid', ['-C', 'hybrid']),
                            ('hybrid-reverse', ['-C', 'hybrid-reverse']), ('hybrid3', ['-C', 'hybrid3'])]:
            if args.baseline and name in ('walk', 'xxh3', 'blake3'):
                commands.extend(['-n', 'original-' + name, shlex.join([str(args.baseline), *flags, str(tree.resolve())])])
            commands.extend(['-n', name, shlex.join([str(binary), *flags, str(tree.resolve())])])
        subprocess.run(commands, check=True)


if __name__ == '__main__':
    main()
