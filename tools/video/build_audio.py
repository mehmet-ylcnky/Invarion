#!/usr/bin/env python3
"""Turns a narration transcript into speech, subtitles and a timeline for the recorder.

Usage: build_audio.py TRANSCRIPT OUT_DIR PIPER_BIN PIPER_MODEL

The transcript has sections "## Slide N. Title", and text in [square brackets] is an
on-screen cue, not spoken. Each cue starts a segment: the cue's action runs while the
text after it is spoken. A cue ending in "(hold N s)" lasts at least N seconds; silence fills the rest. Each sentence is spoken separately, followed by a short gap.
Writes to OUT_DIR:
  narration.wav   all segments in order
  subtitles.srt   one subtitle per sentence, timed exactly to its audio
  timeline.json   [{slide, cue, cue_index, start, duration}] for record.mjs
Standard library only; speech comes from Piper (https://github.com/rhasspy/piper).
"""
import json
import os
import re
import subprocess
import sys
import tempfile
import textwrap
import wave
from pathlib import Path

SENTENCE_GAP_S = 0.45  # silence after each sentence within a segment
PAUSE_S = 0.8          # silence after each segment
MIN_CUE_S = 2.0        # a cue with little or no text still gets time for its action
# Piper's speaking rate: 1.0 is the voice's normal pace, 1.1 is 10% slower.
LENGTH_SCALE = os.environ.get("PIPER_LENGTH_SCALE", "1.1")


def clean(text):
    return re.sub(r"\s+", " ", text).strip()


def sentences(text):
    return [s for s in re.split(r"(?<=[.!?])\s+", text) if s]


def parse(md):
    slides = []
    pattern = r"^## Slide (\d+)\. ([^\n]*)\n(.*?)(?=^## Slide |\Z)"
    for m in re.finditer(pattern, md, re.S | re.M):
        parts = re.split(r"\[([^\]]+)\]", m.group(3))  # text, cue, text, cue, ...
        segments = []
        if clean(parts[0]):
            segments.append({"cue": None, "text": clean(parts[0])})
        for i in range(1, len(parts), 2):
            segments.append({"cue": parts[i].strip(), "text": clean(parts[i + 1])})
        slides.append({"slide": int(m.group(1)), "segments": segments})
    if not slides:
        sys.exit("no '## Slide N. Title' sections found")
    return slides


def speak(piper, model, text, path):
    subprocess.run([piper, "--model", model, "--length_scale", LENGTH_SCALE, "--output_file", str(path)],
                   input=text.encode(), check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def srt_time(t):
    ms = int(round(t * 1000))
    return f"{ms // 3600000:02}:{ms // 60000 % 60:02}:{ms // 1000 % 60:02},{ms % 1000:03}"


def main():
    if len(sys.argv) != 5:
        sys.exit(__doc__)
    transcript, out_dir, piper, model = sys.argv[1:]
    out = Path(out_dir)
    out.mkdir(parents=True, exist_ok=True)
    slides = parse(Path(transcript).read_text(encoding="utf-8"))

    # Pass 1: speak every sentence.
    spoken = []  # (slide, segment, [(sentence, frames, seconds)])
    params = None
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "s.wav"
        for s in slides:
            for seg in s["segments"]:
                said = []
                for x in sentences(seg["text"]):
                    speak(piper, model, x, path)
                    with wave.open(str(path)) as w:
                        params = params or w.getparams()
                        said.append((x, w.readframes(w.getnframes()), w.getnframes() / w.getframerate()))
                spoken.append((s["slide"], seg, said))
    if params is None:
        sys.exit("the transcript has no spoken text")
    bytes_per_s = params.framerate * params.sampwidth * params.nchannels

    def silence(seconds):
        return b"\0" * (int(seconds * params.framerate) * params.sampwidth * params.nchannels)

    # Pass 2: lay sentences and segments out in time.
    chunks, timeline, subs, cue_counts = [], [], [], {}
    t = 0.0
    for slide, seg, said in spoken:
        start, used = t, 0.0
        for i, (x, audio, seconds) in enumerate(said):
            subs.append((t + used, t + used + seconds, "\n".join(textwrap.wrap(x, 70))))
            chunks.append(audio)
            used += len(audio) / bytes_per_s
            if i < len(said) - 1:
                chunks.append(silence(SENTENCE_GAP_S))
                used += SENTENCE_GAP_S
        # A cue ending in "(hold N s)" lasts at least N s, e.g. to let an animation play out.
        hold = re.search(r"\(hold (\d+(?:\.\d+)?) s\)", seg["cue"] or "")
        length = max(used + PAUSE_S, MIN_CUE_S if seg["cue"] else 0.0, float(hold.group(1)) if hold else 0.0)
        chunks.append(silence(length - used))
        cue_index = None
        if seg["cue"]:
            cue_index = cue_counts.get(slide, 0)
            cue_counts[slide] = cue_index + 1
        timeline.append({"slide": slide, "cue": seg["cue"], "cue_index": cue_index,
                         "start": round(start, 3), "duration": round(length, 3)})
        # The exact position in samples, so rounding never accumulates.
        t = sum(len(c) for c in chunks) / bytes_per_s

    with wave.open(str(out / "narration.wav"), "wb") as w:
        w.setparams(params)
        for c in chunks:
            w.writeframes(c)
    (out / "timeline.json").write_text(json.dumps(timeline, indent=1), encoding="utf-8")
    (out / "subtitles.srt").write_text(
        "".join(f"{i}\n{srt_time(a)} --> {srt_time(b)}\n{text}\n\n" for i, (a, b, text) in enumerate(subs, 1)),
        encoding="utf-8")
    print(f"{len(slides)} slides, {len(timeline)} segments, {len(subs)} sentences, {t / 60:.1f} min of narration in {out}")


if __name__ == "__main__":
    main()
