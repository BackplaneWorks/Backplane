#!/bin/sh
# Rebuilds web/vendor/codemirror/codemirror.js: CodeMirror 6 (every package MIT; VERSION lists them) as one minified ESM file,
# loaded only by the side editor's lazy chunk (web/src/viewers/editor.ts -> /assets/editor.js), never by app.js.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd); out="$here/web/vendor/codemirror"; tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
cd "$tmp"; echo '{"name":"cm6-vendor","private":true,"type":"module"}' > package.json
bun add codemirror@6 @codemirror/state @codemirror/view @codemirror/commands @codemirror/search @codemirror/language @codemirror/merge \
  @codemirror/lang-javascript @codemirror/lang-python @codemirror/lang-rust @codemirror/lang-json @codemirror/lang-markdown @codemirror/lang-cpp \
  @codemirror/lang-yaml @codemirror/lang-css @codemirror/legacy-modes @lezer/highlight
cp "$out/entry.ts.txt" entry.ts
bun build entry.ts --format esm --minify --target browser --outfile "$out/codemirror.js"
for d in node_modules/*/package.json node_modules/@*/*/package.json; do bun -e "const j=require('./$d');console.log(j.name+'@'+j.version+' '+j.license)"; done | grep -v '^@codemirror/@' > "$out/VERSION"
! grep -v ' MIT$' "$out/VERSION" || { echo "a non-MIT package: refuse" >&2; exit 1; }
# The page's CSP (net/webingress.rs: style-src 'self') refuses a <style> element: style-mod is made to take a constructed stylesheet on the
# document too (adoptedStyleSheets), as it already does in a shadow root. The one place it chooses, checked.
grep -q 'if(!e.head&&e.adoptedStyleSheets&&O.CSSStyleSheet)' "$out/codemirror.js" || { echo "style-mod's sheet choice moved: re-check the CSP patch" >&2; exit 1; }
sed -i 's/if(!e.head&&e.adoptedStyleSheets&&O.CSSStyleSheet)/if(e.adoptedStyleSheets\&\&O.CSSStyleSheet)/' "$out/codemirror.js"
