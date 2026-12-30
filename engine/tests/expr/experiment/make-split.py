#!/usr/bin/env python3
"""Build engine/tests/data/expr/expression-split.json for the expression
experiment (engine/tests/expr_experiment.rs).

Candidates are the distinct table strings reached on the Canon slice under
`-j -struct -G -all` that PPI classifies as a single expression
(ppiclass.pl levels L0_pure_expr and L0h_expr_with_helper). A third of them,
those whose UTF-8 text's SHA-256 starts with a byte divisible by 3, are held
out; the rest are the development set the evaluator was written against.
`hand_port_sample` is 60 candidates (dev and held-out), those first in
order of SHA-256 of "hand-port sample:" + text, ported by hand for the
size and pass-rate comparison. `new_in_13.60` are the candidates ExifTool 13.60 reaches on the same files
that 13.59 doesn't.

Usage: make-split.py GOLDENS_13.59_DIR GOLDENS_13.60_DIR OUT.json
(needs PPI: perl -I ~/perl5/lib/perl5)
"""
import glob, hashlib, json, os, subprocess, sys, tempfile

def reached(d):
    out = {}
    for p in sorted(glob.glob(d + '/*.jsonl')):
        for line in open(p, encoding='utf-8'):
            r = json.loads(line)
            if r.get('conv_type') == 'string':
                out.setdefault((r['kind'], r['site'], r['expr']), 0)
    return list(out)

def levels(texts):
    here = os.path.dirname(os.path.abspath(__file__))
    with tempfile.TemporaryDirectory() as t:
        src, dst = t + '/strings.json', t + '/levels.json'
        json.dump([[x, 1] for x in texts], open(src, 'w'), ensure_ascii=True)
        subprocess.run(['perl', '-I' + os.path.expanduser('~/perl5/lib/perl5'), here + '/ppiclass.pl', src, dst],
                       check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        return json.load(open(dst, encoding='latin-1'))

SINGLE = ('L0_pure_expr', 'L0h_expr_with_helper')
old = reached(sys.argv[1])
new = [k for k in reached(sys.argv[2]) if k not in set(old)]
lv = levels(sorted({k[2] for k in old + new}))
dev, held = [], []
for kind, site, text in old:
    if lv[text] in SINGLE:
        (held if hashlib.sha256(text.encode('utf-8')).digest()[0] % 3 == 0 else dev).append([kind, site, text])
sample = sorted(dev + held, key=lambda c: hashlib.sha256(('hand-port sample:' + c[2]).encode()).hexdigest())[:60]
out = {'dev': dev, 'held_out': held, 'hand_port_sample': sample,
       'new_in_13.60': [[k, s, t] for k, s, t in new if lv[t] in SINGLE]}
json.dump(out, open(sys.argv[3], 'w'), indent=1)
print({k: len(v) for k, v in out.items()})
