# Narrated videos of the presentations

`make_video.sh` turns a simulation's `transcript.md` and `presentation.html` into an MP4: Piper speaks the transcript, Playwright records the presentation and performs the on-screen cues in time with the narration, and ffmpeg adds the audio and subtitles. Everything runs locally and costs nothing.

## Setup (once)

```sh
sudo apt-get install -y ffmpeg nodejs npm python3
cd tools/video
npm install
npx playwright install --with-deps chromium

# Piper (offline text-to-speech) and a male English voice, recorded from a real speaker
mkdir -p piper && cd piper
curl -fL -o piper.tar.gz https://github.com/rhasspy/piper/releases/download/2023.11.14-2/piper_linux_x86_64.tar.gz
tar xzf piper.tar.gz
base=https://huggingface.co/rhasspy/piper-voices/resolve/v1.0.0/en/en_US/ryan/high
curl -fL -o en_US-ryan-high.onnx "$base/en_US-ryan-high.onnx"
curl -fL -o en_US-ryan-high.onnx.json "$base/en_US-ryan-high.onnx.json"
echo "Test, one two three." > t.txt
./piper/piper --model en_US-ryan-high.onnx --length_scale 1.1 --output_file test.wav < t.txt
```

Other voices: `PIPER_MODEL=/path/to/voice.onnx`. Piper needs the `.onnx.json` file next to the model. Speaking rate: `PIPER_LENGTH_SCALE` (default 1.1, 10% slower than the voice's normal pace).

## Make a video

```sh
docs/simulations/01-central-vs-local-baseline/build-presentation.sh
tools/video/make_video.sh 01-central-vs-local-baseline
```

Output, in `docs/simulations/<sim>/video/` (not committed): `<sim>.mp4` with burned-in subtitles, `<sim>-soft-subs.mkv` with switchable subtitles, plus `narration.wav`, `subtitles.srt`, `timeline.json`, `screen.webm` and `console.log` (browser errors during recording). The recorder freezes the page clock and advances it one frame at a time, so picture and narration stay in step; it takes roughly as long as the video, or longer on a slow machine. `VIDEO_FPS` sets the frame rate (default 25).

## Editing the narration

Text in `[square brackets]` in `transcript.md` is an on-screen cue. `record.mjs` has one action per cue, slide by slide, in `DECKS`, one list per simulation folder; after adding or removing a cue, change that list. The script stops if the counts differ. A cue ending in `(hold N s)`, for example `[Click "Static quota". (hold 28 s)]`, lasts at least N seconds, so an animation can finish before the next cue; silence fills the rest.

For spec 02: `docs/simulations/02-network-partition/build-presentation.sh` and `tools/video/make_video.sh 02-network-partition`.
