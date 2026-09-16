"""Validate ordered managed-source patch layers in isolation before installation.

Only an installed PREFIX of the declared chain is accepted. Later layers may
overlap earlier context: peel the candidate prefix in reverse order, replay it,
and require a round trip before applying missing layers to an untouched copy.
No git index, checkout, or unrelated managed file is modified.
"""
from __future__ import annotations
import argparse
import contextlib
import os
from pathlib import Path, PurePosixPath
import shutil
import subprocess
import tempfile


class PatchError(RuntimeError):
    pass


def patch_files(patches: list[Path]) -> list[str]:
    paths: set[str] = set()
    for patch in patches:
        headers = [line[4:].split('\t', 1)[0] for line in
                   patch.read_text(encoding='utf-8-sig').splitlines()
                   if line.startswith(('--- ', '+++ '))]
        if not headers or len(headers) % 2:
            raise PatchError(f'Unsupported or empty unified patch: {patch}')
        for old, new in zip(headers[::2], headers[1::2]):
            names = []
            for name in (old, new):
                if name == '/dev/null':
                    continue
                if not name.startswith(('a/', 'b/')):
                    raise PatchError(f'Unsupported patch path: {name}')
                name = name[2:]
                parts = PurePosixPath(name).parts
                if (not parts or parts[0] != 'managed_components' or
                        '..' in parts or '\\' in name or ':' in name or
                        name.startswith('/') or '"' in name):
                    raise PatchError(f'Unsafe managed patch path: {name}')
                names.append(name)
                paths.add(name)
            if not names or len(set(names)) != 1:
                raise PatchError(f'Renames are not supported: {old} -> {new}')
    return sorted(paths)


def contained(root: Path, name: str) -> Path:
    target = root / name
    if not target.resolve().is_relative_to(root.resolve()):
        raise PatchError(f'Managed path escapes project: {name}')
    # A symlink inside the tree could change its target after validation.
    for parent in [target, *target.parents]:
        if parent == root:
            break
        if parent.is_symlink():
            raise PatchError(f'Symlink is not a managed patch target: {name}')
    return target


def snapshot(root: Path, names: list[str]) -> dict[str, bytes | None]:
    result = {}
    for name in names:
        p = contained(root, name)
        if p.exists() and not p.is_file():
            raise PatchError(f'Not a regular managed file: {p}')
        result[name] = p.read_bytes() if p.exists() else None
    return result


def materialize(root: Path, data: dict[str, bytes | None]) -> None:
    root.mkdir(parents=True, exist_ok=True)
    for name, content in data.items():
        p = contained(root, name)
        if content is not None:
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(content)


@contextlib.contextmanager
def scratch():
    parent = Path(tempfile.gettempdir()).resolve()
    root = Path(tempfile.mkdtemp(prefix='ftmcs-patch-layers-', dir=parent)).resolve()
    try:
        yield root
    finally:
        # Check the absolute deletion target, using one filesystem API only.
        if root.parent != parent or not root.name.startswith('ftmcs-patch-layers-'):
            raise PatchError('Refusing cleanup outside owned temporary directory')
        shutil.rmtree(root)


def apply(root: Path, patch: Path, reverse: bool = False) -> bool:
    args = ['git', 'apply', '--ignore-space-change', '--whitespace=nowarn']
    if reverse:
        args.append('--reverse')
    # git apply without --index/--3way works in this non-repository directory.
    check = subprocess.run(args + ['--check', str(patch)], cwd=root,
                           stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if check.returncode:
        return False
    run = subprocess.run(args + [str(patch)], cwd=root,
                         stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if run.returncode:
        raise PatchError(f'Apply failed after check in scratch copy: {patch.name}')
    return True


def text_equal(a: dict[str, bytes | None], b: dict[str, bytes | None]) -> bool:
    # Reversing/replaying text patches can normalize inserted CRLF lines. Only
    # that round-trip equivalence ignores EOL; final writes start from original
    # bytes so already-installed and unrelated lines are not normalized.
    def norm(value):
        return value.replace(b'\r\n', b'\n') if value is not None else None
    return a.keys() == b.keys() and all(norm(a[k]) == norm(b[k]) for k in a)


def plan(project: Path, patches: list[Path]):
    names = patch_files(patches)
    original = snapshot(project, names)
    with scratch() as temp:
        for installed in range(len(patches), -1, -1):
            candidate = temp / f'prefix-{installed}'
            materialize(candidate, original)
            if not all(apply(candidate, p, True) for p in reversed(patches[:installed])):
                continue
            base = snapshot(candidate, names)
            if not all(apply(candidate, p) for p in patches[:installed]):
                continue
            if not text_equal(snapshot(candidate, names), original):
                continue
            if not all(apply(candidate, p) for p in patches[installed:]):
                continue
            expected = snapshot(candidate, names)
            # Apply only missing layers to ORIGINAL bytes, preserving EOLs and
            # unrelated edits instead of copying the peeled/replayed version.
            final_root = temp / f'final-{installed}'
            materialize(final_root, original)
            if not all(apply(final_root, p) for p in patches[installed:]):
                continue
            final = snapshot(final_root, names)
            if not text_equal(expected, final):
                continue
            return installed, original, final, base
    raise PatchError('Managed source conflicts with the ordered patch chain; '
                     'no live files changed. Preserve local edits and inspect patch context.')


def install(project: Path, patches: list[Path], check_only: bool = False):
    installed, original, final, _ = plan(project, patches)
    names = list(original)
    if snapshot(project, names) != original:
        raise PatchError('Managed files changed during validation; no live files changed')
    changed = [name for name in names if original[name] != final[name]]
    if check_only or not changed:
        return installed, changed
    # Stage every result first; no source write happens until the complete
    # chain has passed validation and the live snapshot has been rechecked.
    staged: dict[str, Path] = {}
    written = []
    try:
        for name in changed:
            target = contained(project, name)
            target.parent.mkdir(parents=True, exist_ok=True)
            if final[name] is not None:
                fd, path = tempfile.mkstemp(prefix='.ftmcs-layer-', dir=target.parent)
                with os.fdopen(fd, 'wb') as f:
                    f.write(final[name])
                staged[name] = Path(path)
        if snapshot(project, names) != original:
            raise PatchError('Managed files changed while staging; no live files changed')
        for name in changed:
            target = contained(project, name)
            if final[name] is None:
                target.unlink()
            else:
                os.replace(staged[name], target)
                del staged[name]
            written.append(name)
    except Exception:
        # Best-effort restore for an I/O failure during commit. Concurrent
        # writers must not mutate these same referenced files during install.
        for name in reversed(written):
            target = contained(project, name)
            if original[name] is None:
                target.unlink(missing_ok=True)
            else:
                target.write_bytes(original[name])
        raise
    finally:
        for path in staged.values():
            path.unlink(missing_ok=True)
    return installed, changed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--project-root', type=Path, required=True)
    parser.add_argument('--patches', type=Path, nargs='+', required=True)
    parser.add_argument('--check-only', action='store_true')
    args = parser.parse_args()
    project = args.project_root.resolve()
    patches = [p.resolve(strict=True) for p in args.patches]
    try:
        installed, changed = install(project, patches, args.check_only)
    except (PatchError, OSError) as exc:
        parser.exit(1, f'[managed-patches] {exc}\n')
    verb = 'validated' if args.check_only else 'installed'
    print(f'[managed-patches] {verb} ordered chain: {installed}/{len(patches)} '
          f'layers already present; {len(changed)} files need changes')


if __name__ == '__main__':
    main()
