"""Decode a downloaded crash with IDF Python and the matching archived ELF."""
import argparse
from pathlib import Path
import shutil
import subprocess
from esp_coredump.corefile.loader import ESPCoreDumpFileLoader


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('directory', type=Path)
    parser.add_argument('--elf', type=Path, required=True)
    parser.add_argument('--gdb', default='xtensa-esp32s3-elf-gdb')
    args = parser.parse_args()
    output = args.directory.resolve()
    loader = ESPCoreDumpFileLoader(str(output/'coredump.bin'), False)
    loader.create_corefile(exe_name=str(args.elf.resolve()))
    shutil.copyfile(loader.core_elf_file, output/'coredump.elf')
    commands = ['info registers', 'thread apply all bt',
                'p s_recent_fb', 'p s_stream', 'p s_run_mom',
                'p s_second_mom', 'p s_parent', 'p s_rank', 'p s_frame_guard_fault']
    arguments = [args.gdb, '-batch', '-nx']
    for command in commands:
        arguments += ['-ex', command]
    result = subprocess.run(arguments + [str(args.elf.resolve()), str(output/'coredump.elf')],
                            capture_output=True, text=True, encoding='utf-8', errors='replace', timeout=60)
    (output/'gdb.txt').write_text(result.stdout + result.stderr, encoding='utf-8')
    print(output/'gdb.txt')
    return result.returncode


if __name__ == '__main__':
    raise SystemExit(main())
