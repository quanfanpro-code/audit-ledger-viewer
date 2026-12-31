"""将待测程序路径作为第一个参数，可另给一份账套测试副本。"""
from pathlib import Path
import json
import subprocess
import sys
import hashlib

exe = Path(sys.argv[1]).resolve()

def run(*args, request=None, ok=True):
    result = subprocess.run([exe, '--cli', *args], capture_output=True, timeout=45,
                            input=json.dumps(request, ensure_ascii=False).encode('utf-8'))
    assert (result.returncode == 0) == ok, (result.returncode, result.stderr[:300])
    return json.loads(result.stdout.decode('utf-8-sig'))

assert run('--help')
assert run(request={}, ok=False)['ok'] is False
if len(sys.argv) > 2:
    book = Path(sys.argv[2]).resolve()
    original = hashlib.sha256(book.read_bytes()).digest()
    for op in ['info', 'mark', 'config', 'commit', 'new', 'auditAck', 'split', 'patchMapping', 'manual']:
        result = run(request={'book': str(book), 'steps': [{'op':op}]}, ok=op=='info')
        assert result['ok'] == (op == 'info')
    assert original == hashlib.sha256(book.read_bytes()).digest()
print('后台入口、错误状态与指定范围验收通过')
