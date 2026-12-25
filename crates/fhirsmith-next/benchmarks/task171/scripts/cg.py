#!/usr/bin/env python3
"""cg.py UNIT -- one JSON line of the scope's cgroup: cpu seconds used, memory now / peak / anon (MiB), processes, oom kills"""
import sys, os, json, glob
d = glob.glob(f'/sys/fs/cgroup/user.slice/user-{os.getuid()}.slice/user@{os.getuid()}.service/**/{sys.argv[1]}.scope', recursive=True)[0]
rd = lambda n: open(f'{d}/{n}').read()
kv = lambda n: dict(l.split() for l in rd(n).splitlines())
mb = lambda v: round(int(v) / 2**20)
print(json.dumps({'cpu_s': int(kv('cpu.stat')['usage_usec']) / 1e6, 'throttled_s': int(kv('cpu.stat').get('throttled_usec', 0)) / 1e6,
                  'mem': mb(rd('memory.current')), 'peak': mb(rd('memory.peak')), 'anon': mb(kv('memory.stat')['anon']),
                  'file': mb(kv('memory.stat')['file']), 'procs': len(rd('cgroup.procs').split()), 'oom_kill': int(kv('memory.events')['oom_kill'])}))
