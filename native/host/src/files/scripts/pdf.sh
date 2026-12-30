has_mutool=0; command -v mutool >/dev/null 2>&1 && has_mutool=1
has_poppler=0; command -v pdftoppm >/dev/null 2>&1 && has_poppler=1
[ "$has_mutool" = 1 ] || [ "$has_poppler" = 1 ] || { echo nopoppler; exit 3; }
[ -f "$1" ] || { echo "no such file"; exit 1; }
dpi="${4:-150}"
# Key by path hash + mtime + size (avoids reading multi-MB PDFs through cksum on every page).
s=$(stat -c '%s-%Y' "$1" 2>/dev/null || stat -f '%z-%m' "$1" 2>/dev/null || cksum < "$1" | tr ' ' '-') || { echo "could not read PDF"; exit 1; }
k=$(printf %s "$1" | cksum | cut -d' ' -f1)
mkdir -p "$3" || { echo "could not create PDF cache"; exit 1; }
base="$3/v3-$k-$s"
o="$base-r$dpi-$2"
if [ ! -s "$o.png" ]; then
  t=$(mktemp -d "$3/.pdf.XXXXXX") || { echo "could not create PDF render directory"; exit 1; }
  trap 'rm -rf "$t"' 0
  trap 'exit 1' 1 2 15
  if [ "$has_mutool" = 1 ]; then
    mutool draw -r "$dpi" -F png -o "$t/page.png" "$1" "$2" >/dev/null 2>&1
  fi
  if [ ! -s "$t/page.png" ] && [ "$has_poppler" = 1 ]; then
    pdftoppm -png -r "$dpi" -f "$2" -l "$2" -singlefile "$1" "$t/page" >/dev/null 2>&1
  fi
  [ -s "$t/page.png" ] || { echo "could not draw page $2"; exit 1; }
  mv -f "$t/page.png" "$o.png" || { echo "could not save PDF page $2"; exit 1; }
fi
if [ -s "$base.pages" ]; then
  n=$(cat "$base.pages" 2>/dev/null)
else
  n=$(pdfinfo "$1" 2>/dev/null | awk '/^Pages:/{print $2}')
  if [ -z "$n" ] && [ "$has_mutool" = 1 ]; then
    n=$(mutool show "$1" trailer/Root/Pages/Count 2>/dev/null | tr -cd '0-9')
  fi
  [ -n "$n" ] && printf '%s' "$n" > "$base.pages" 2>/dev/null || true
fi
printf '%s\t%s' "$o.png" "${n:-0}"