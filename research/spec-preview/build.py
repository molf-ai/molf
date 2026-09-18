from pathlib import Path
import base64
import hashlib
import json
import subprocess

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
paths = sorted((ROOT / 'docs/spec').glob('*.md'))
paths += [ROOT / p for p in ['README.md', 'docs/vision.md', 'docs/decisions.md', 'docs/requirements/projects.md', 'docs/requirements/windowing.md', 'research/spec-review/answers-2026-09-18.md']]
for directory in sorted((ROOT / 'research').iterdir()):
    if directory.is_dir() and directory != HERE:
        for name in ['README.md', 'measurements.md', 'log.md']:
            path = directory / name
            if path.exists():
                paths.append(path)
paths += [ROOT / 'research/assembly/spike/crates/molf/assets/fonts' / p for p in ['lilex/OFL.txt', 'ibm-plex-sans/license.txt']]
sources = {str(p.relative_to(ROOT)): p.read_text() for p in paths}
digest = hashlib.sha256(''.join(sources[k] for k in sorted(sources)).encode()).hexdigest()[:12]
data = json.loads((HERE / 'content.json').read_text())
data['sources'] = sources
data['snapshot'] = {'date': '2026-09-18', 'digest': digest, 'commit': subprocess.check_output(['git', 'rev-parse', '--short', 'HEAD'], cwd=ROOT, text=True).strip(), 'spec_files': 16}
encoded = json.dumps(data, ensure_ascii=False).replace('<', '\\u003c')
html = (HERE / 'template.html').read_text().replace('/* REVIEW_DATA */', 'const DATA = ' + encoded + ';').replace('/* REVIEW_APP */', (HERE / 'app.js').read_text())
fonts = []
for family, weight, path in [
    ('Lilex', 400, 'lilex/Lilex-Regular.ttf'),
    ('IBM Plex Sans', 400, 'ibm-plex-sans/IBMPlexSans-Regular.ttf'),
    ('IBM Plex Sans', 600, 'ibm-plex-sans/IBMPlexSans-SemiBold.ttf'),
]:
    font_path = ROOT / 'research/assembly/spike/crates/molf/assets/fonts' / path
    font_bytes = base64.b64encode(font_path.read_bytes()).decode()
    fonts.append(f"@font-face{{font-family:'{family}';font-weight:{weight};font-style:normal;font-display:swap;src:url(data:font/ttf;base64,{font_bytes}) format('truetype')}}")
html = html.replace('/* REVIEW_FONTS */', '\n'.join(fonts))
(HERE / 'index.html').write_text(html)
print(f'Built {HERE / "index.html"}: {len(html.encode()):,} bytes; {len(sources)} embedded documents; {digest}')
