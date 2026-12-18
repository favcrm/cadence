#!/usr/bin/env python3
"""Run repeated gate scenarios in one process, with fixture-backed command adapters."""
import contextlib
import hashlib
import importlib.machinery
import importlib.util
import io
import json
import os
import subprocess
import sys

root = sys.argv[1]
loader = importlib.machinery.SourceFileLoader('enqueue_reviewed', os.path.join(root, 'scripts/enqueue-reviewed'))
spec = importlib.util.spec_from_loader(loader.name, loader)
gate = importlib.util.module_from_spec(spec)
loader.exec_module(gate)
stub_path = os.path.join(root, 'tests/fixtures/cad2081_gate_stub.py')
with open(stub_path) as fh:
    stub = compile(fh.read(), stub_path, 'exec')
git_cache = {}
real_run = gate.run


def command(argv, input_text=None, exact=False):
    if argv[0] == 'git':
        key = (tuple(argv), input_text, exact)
        if key not in git_cache:
            result = real_run(argv, input_text, exact)
            # Fetch mutates the repository; missing objects may become available later.
            if argv[1] != 'fetch' and result[0] == 0:
                git_cache[key] = result
            return result
        return git_cache[key]
    if argv[0] not in ('gh', 'cadence'):
        raise AssertionError(f'unexpected command: {argv!r}')
    args = argv[1:]
    scope = scenario.get('scope')
    if argv[0] == 'cadence' and scope and args[:2] == ['audit', 'scope']:
        digest = hashlib.sha256(scope['body'].strip().encode()).hexdigest()
        return 0, json.dumps({'state': 'ok', 'issue': 'CAD-1', 'approvals': [{
            'revoked': False, 'digest': digest, 'recorded_via': 'operator-connection',
            'approval_id': 'sa-1', 'source': 'operator'}]}) + '\n', ''
    old_argv = sys.argv
    stdout, stderr = io.StringIO(), io.StringIO()
    try:
        sys.argv = argv
        with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            try:
                exec(stub, {'__name__': '__main__', 'S': scenario,
                            'NAME': argv[0], 'ARGS': args})
                code = 0
            except SystemExit as e:
                code = e.code or 0
    finally:
        sys.argv = old_argv
    out = stdout.getvalue()
    if argv[0] == 'cadence' and scope and args[:3] == ['issue', 'show', 'CAD-1'] and code == 0:
        doc = json.loads(out)
        doc.update(body=scope['body'], status=scope['status'],
                   refs=[{'kind': 'branch', 'path': 'feature', 'closed': False}])
        doc['comments'][0]['body'] += 'Operator approval id: sa-1\n'
        out = json.dumps(doc)
    return code, out, stderr.getvalue()


gate.run = command
# The fixture's origin/main never changes during a test. Preserve the real copy
# check, but avoid spawning git for the same immutable ref on every scenario.
real_ref, real_blob = gate.main_ref_present, gate.git_main_blob
ref = real_ref()
blobs = {}
gate.main_ref_present = lambda: ref

def blob(name):
    if name not in blobs:
        blobs[name] = real_blob(name)
    return blobs[name]
gate.git_main_blob = blob

for line in sys.stdin:
    request = json.loads(line)
    scenario = request['scenario']
    stdout, stderr = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
        try:
            code = gate.main(request['args'])
        except SystemExit as e:
            code = e.code or 0
    print(json.dumps([code, stdout.getvalue(), stderr.getvalue()]), flush=True)
