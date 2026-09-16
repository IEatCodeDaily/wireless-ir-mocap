"""Exercise actual installer on temporary copies of this project's patch chain."""
from pathlib import Path
import hashlib
import json
import re
import sys
import time
import managed_patch_layers as m


def check(value, message):
    if not value:
        raise RuntimeError(message)


def main():
    project = Path(__file__).resolve().parents[1]
    output = Path(sys.argv[1]).resolve()
    output.mkdir(parents=True, exist_ok=True)
    script = (project/'tools/apply_managed_patches.ps1').read_text()
    patches = [project/p.replace('\\', '/') for p in
               re.findall(r'"(patches\\[^\"]+)"', script)]
    names = m.patch_files(patches)
    live_before = m.snapshot(project, names)
    installed, original, final, base = m.plan(project, patches)
    check(installed == len(patches), 'Current complete chain not recognized')
    check(original == final, 'Idempotent plan changes current bytes')
    cases = []
    start = time.perf_counter()
    with m.scratch() as temp:
        for prefix in [0, 1, 5, len(patches)-1, len(patches)]:
            root = temp/f'actual-{prefix}'
            m.materialize(root, base)
            for patch in patches[:prefix]:
                check(m.apply(root, patch), f'Fixture prefix application failed: {patch}')
            unrelated = root/'managed_components/user-not-in-patches.txt'
            unrelated.write_bytes(b'Unrelated user data\r\n')
            # Existing referenced-file content outside modified hunks survives.
            target = root/'managed_components/espressif__esp32-camera/driver/cam_hal.c'
            sentinel = b'/* unrelated user comment retained verbatim */\r\n'
            target.write_bytes(sentinel+target.read_bytes())
            i, changed = m.install(root, patches)
            check(i == prefix, f'Wrong prefix: expected {prefix}, got {i}')
            check(target.read_bytes().startswith(sentinel), 'Unrelated referenced-file edit lost')
            check(unrelated.read_bytes() == b'Unrelated user data\r\n', 'Unrelated file changed')
            check(m.text_equal(m.snapshot(root, names),
                               {k: sentinel+v if k.endswith('/driver/cam_hal.c') else v
                                for k,v in final.items()}), 'Final chain differs')
            stable = m.snapshot(root, names)
            i2, changed2 = m.install(root, patches)
            check(i2 == len(patches) and not changed2 and m.snapshot(root,names)==stable,
                  'Second install not byte-idempotent')
            cases.append({'case': f'actual_prefix_{prefix}', 'changed_files': len(changed), 'passed': True})

        conflict = temp/'conflict'
        m.materialize(conflict, original)
        target = conflict/'managed_components/espressif__esp32-camera/driver/include/ftmcs_camera_eof_trace.h'
        data = target.read_bytes()
        check(b'uint32_t' in data, 'Conflict fixture missing actual trace declaration')
        target.write_bytes(data.replace(b'uint32_t', b'uint64_t', 1))
        before = m.snapshot(conflict, names)
        try:
            m.install(conflict, patches)
        except m.PatchError:
            pass
        else:
            raise RuntimeError('Conflicting user modification was accepted')
        check(m.snapshot(conflict,names)==before, 'Conflict caused live writes')
        cases.append({'case':'conflict_no_writes','passed':True})

        # A minimal real two-layer chain with overlapping context, a new file,
        # a removed file and CRLF local content checks generic edge cases.
        fixture = temp/'eol'; fixture.mkdir()
        synthetic_base = {'managed_components/a.c':b'alpha\r\nbeta\r\ngamma\r\n',
                          'managed_components/remove.txt':b'remove me\n',
                          'managed_components/new.h':None}
        m.materialize(fixture,synthetic_base)
        p1=temp/'one.patch';p2=temp/'two.patch'
        p1.write_text('--- a/managed_components/a.c\n+++ b/managed_components/a.c\n@@ -1,3 +1,3 @@\n alpha\n-beta\n+beta-one\n gamma\n--- /dev/null\n+++ b/managed_components/new.h\n@@ -0,0 +1 @@\n+new file\n')
        p2.write_text('--- a/managed_components/a.c\n+++ b/managed_components/a.c\n@@ -1,3 +1,3 @@\n alpha\n-beta-one\n+beta-two\n gamma\n--- a/managed_components/remove.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-remove me\n')
        m.install(fixture,[p1,p2]); snap=m.snapshot(fixture,list(synthetic_base))
        check(snap['managed_components/remove.txt'] is None,'Deleted file remains')
        check(snap['managed_components/new.h'].replace(b'\r\n',b'\n')==b'new file\n','New file wrong')
        check(b'alpha\r\n' in snap['managed_components/a.c'], 'Unchanged CRLF context normalized')
        _,changes=m.install(fixture,[p1,p2]);check(not changes,'Synthetic final not idempotent')
        cases.append({'case':'overlap_crlf_new_delete','passed':True})
        failure=temp/'io-failure';m.materialize(failure,synthetic_base)
        before=m.snapshot(failure,list(synthetic_base));real_replace=m.os.replace
        replacements=0
        def fail_second(src,dst):
            nonlocal replacements
            replacements+=1
            if replacements==2:
                raise OSError('injected commit failure')
            return real_replace(src,dst)
        m.os.replace=fail_second
        try:
            try:
                m.install(failure,[p1,p2])
            except OSError as exc:
                check('injected' in str(exc),'Unexpected failure')
            else:
                raise RuntimeError('Commit fault injection did not fire')
        finally:
            m.os.replace=real_replace
        check(m.snapshot(failure,list(synthetic_base))==before,'Commit failure did not restore bytes')
        check(not list(failure.rglob('.ftmcs-layer-*')),'Staging files leaked after failure')
        cases.append({'case':'commit_failure_rollback_and_cleanup','passed':True})
        unsafe=temp/'unsafe.patch'
        unsafe.write_text('--- /dev/null\n+++ b/../escape\n@@ -0,0 +1 @@\n+bad\n')
        try:
            m.patch_files([unsafe])
        except m.PatchError:
            cases.append({'case':'unsafe_path_rejected','passed':True})
        else:
            raise RuntimeError('Unsafe path accepted')
    check(m.snapshot(project,names)==live_before,'Canonical managed source changed during fixture tests')
    report={'passed':True,'patches':[{'path':str(p),'sha256':hashlib.sha256(p.read_bytes()).hexdigest()} for p in patches],
            'cases':cases,'seconds':time.perf_counter()-start,'canonical_managed_unchanged':True,
            'helper_sha256':hashlib.sha256(Path(m.__file__).read_bytes()).hexdigest()}
    (output/'result.json').write_text(json.dumps(report,indent=2)+'\n')
    print(f'PASS {len(cases)} cases, {len(patches)} real layers; canonical managed files unchanged')


if __name__=='__main__':
    main()
