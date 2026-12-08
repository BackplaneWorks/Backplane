command -v ffmpeg >/dev/null 2>&1 || { echo noffmpeg; exit 3; }
[ -f "$1" ] || { echo "no such file"; exit 1; }
m=$(stat -c '%s-%Y' "$1" 2>/dev/null || stat -f '%z-%m' "$1" 2>/dev/null) || { echo "could not read the video"; exit 1; }
k=$(printf %s "$1" | cksum | cut -d' ' -f1)
mkdir -p "$2" || { echo "could not create the video cache"; exit 1; }
o="$2/v1-$k-$m"
if [ ! -f "$o/done" ]; then
  t=$(mktemp -d "$2/.vid.XXXXXX") || { echo "could not create a frame directory"; exit 1; }
  trap 'rm -rf "$t"' 0
  trap 'exit 1' 1 2 15
  # the first 60 s at 8 frames a second, at most 640 px wide: about 480 small JPEGs, made once per file version
  ffmpeg -nostdin -loglevel error -t 60 -i "$1" -an -sn -vf "fps=8,scale='min(640,iw)':-2" -q:v 5 "$t/f%05d.jpg" && [ -s "$t/f00001.jpg" ] || { echo "could not decode the video"; exit 1; }
  d=$(ffprobe -v error -show_entries format=duration -of default=nw=1:nk=1 "$1" 2>/dev/null)
  printf '%s' "$d" > "$t/duration"; : > "$t/done"
  rm -rf "$o"; mv "$t" "$o" || { echo "could not keep the frames"; exit 1; }
  trap - 0
  # keep the 12 newest videos' frames
  ls -1dt "$2"/v1-* 2>/dev/null | tail -n +13 | while read -r x; do rm -rf "$x"; done
fi
n=$(ls "$o" | grep -c '^f[0-9]*\.jpg$')
printf '%s\t%s\t8\t%s' "$o" "$n" "$(cat "$o/duration" 2>/dev/null)"
