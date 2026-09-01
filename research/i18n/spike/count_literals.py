import re, sys, pathlib

# Strip comments (line + doc), then find string literals in code.
# Rough lexer: good enough for this codebase (no raw strings with quotes, no
# multi-line block comments containing quotes that matter).
root = pathlib.Path(sys.argv[1])
lit_re = re.compile(r'"(?:[^"\\]|\\.)*"')
total = 0
by_file = {}
all_lits = []
for p in sorted(root.rglob('*.rs')):
    n = 0
    for i, line in enumerate(p.read_text().splitlines(), 1):
        # drop comments: //, ///, //!
        code = re.sub(r'//.*', '', line)
        for m in lit_re.finditer(code):
            n += 1
            all_lits.append((str(p.relative_to(root)), i, m.group(0)))
    if n:
        by_file[str(p.relative_to(root))] = n
    total += n
print("total literals in code (excl. comments):", total)
for f, n in sorted(by_file.items(), key=lambda kv: -kv[1]):
    print(f"{n:4} {f}")
with open('literals.txt', 'w') as out:
    for f, i, s in all_lits:
        out.write(f"{f}:{i}\t{s}\n")
