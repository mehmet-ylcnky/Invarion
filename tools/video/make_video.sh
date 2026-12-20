#!/bin/sh
# Builds a narrated video of a simulation's presentation:
#   transcript.md --Piper--> narration.wav + subtitles.srt + timeline.json
#   presentation.html --Playwright, frame by frame on the timeline--> screen.mp4
#   ffmpeg --> <sim>.mp4 with narration and burned-in subtitles, plus <sim>-soft-subs.mkv
#
# Usage: tools/video/make_video.sh [SIMULATION_DIR]   (default: 01-central-vs-local-baseline)
# Output goes to docs/simulations/<sim>/video/ (not committed). Setup: tools/video/README.md.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
name=${1:-01-central-vs-local-baseline}
sim="$repo/docs/simulations/$name"
out="$sim/video"
piper="${PIPER_BIN:-$here/piper/piper/piper}"
model="${PIPER_MODEL:-$here/piper/en_US-ryan-high.onnx}"

for f in "$sim/transcript.md" "$sim/presentation.html" "$piper" "$model"; do
  [ -e "$f" ] || { echo "missing $f (see tools/video/README.md)" >&2; exit 1; }
done
command -v ffmpeg >/dev/null || { echo "ffmpeg not installed" >&2; exit 1; }

python3 "$here/build_audio.py" "$sim/transcript.md" "$out" "$piper" "$model"
(cd "$here" && node record.mjs "$sim/presentation.html" "$out/timeline.json" "$out")

# The screen and the narration both start at time 0 of the timeline: no offset to trim.
ffmpeg -y -loglevel error -i "$out/screen.mp4" -i "$out/narration.wav" \
  -vf "subtitles=$out/subtitles.srt:force_style='FontSize=10,MarginV=12,Outline=1.5,Shadow=0.5'" \
  -c:v libx264 -crf 20 -preset medium -pix_fmt yuv420p -c:a aac -b:a 160k -shortest \
  "$out/$name.mp4"
# Same video with switchable subtitles instead of burned-in ones.
ffmpeg -y -loglevel error -i "$out/screen.mp4" -i "$out/narration.wav" -i "$out/subtitles.srt" \
  -map 0:v -map 1:a -map 2:s -c:v copy -c:a aac -b:a 160k -c:s srt -shortest \
  "$out/$name-soft-subs.mkv"
echo "wrote $out/$name.mp4 and $out/$name-soft-subs.mkv"
