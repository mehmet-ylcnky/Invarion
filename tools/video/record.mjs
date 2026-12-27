// Records presentation.html frame by frame, in step with timeline.json.
//
// The page's clock is frozen (Playwright's clock API): the recorder advances it by exactly
// one frame, performs any cue that is due, and captures a screenshot. Every frame is at its
// exact place in the narration, however fast or slow the machine is, so sound and picture
// cannot drift apart. Frames are piped to ffmpeg; writes screen.mp4 and console.log.
//
// Usage: node record.mjs PRESENTATION_HTML TIMELINE_JSON OUT_DIR   (VIDEO_FPS, default 25)
//
// DECKS lists, per presentation and slide, one action per [cue] in its transcript, in order. If a
// transcript's cues change, change its list; the script stops on a count mismatch.

import { chromium } from "playwright";
import { spawn } from "node:child_process";
import { once } from "node:events";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

const [, , html, timelinePath, outDir] = process.argv;
if (!outDir) {
  console.error("usage: node record.mjs PRESENTATION_HTML TIMELINE_JSON OUT_DIR");
  process.exit(2);
}
const FPS = Number(process.env.VIDEO_FPS || 25);
const FRAME_MS = 1000 / FPS;
const timeline = JSON.parse(fs.readFileSync(timelinePath, "utf8"));

// ---- actions: (segment ms) => [[offset ms, async page => {}], ...] ----
// DOM events instead of Playwright clicks: Playwright's click waits for animation frames,
// which never come while the page's clock is frozen.
const now = f => () => [[0, f]];
const noop = () => [];
const right = now(p => p.evaluate(() => {
  document.activeElement?.blur();
  document.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
}));
const click = sel => now(p => p.$eval(sel, el => el.click()));
const select = (sel, value) => now(p => p.$eval(sel, (el, v) => { el.value = v; el.dispatchEvent(new Event("change")); }, value));
const ramp = (a, b, n) => Array.from({ length: n }, (_, i) => Math.round(a + ((b - a) * i) / (n - 1)));
const drag = (sel, values, maxMs) => ms => {
  const step = Math.min(ms, maxMs) / values.length;
  return values.map((v, i) => [i * step, p => p.$eval(sel, (el, v) => { el.value = v; el.dispatchEvent(new Event("input")); }, v)]);
};
// Spreads several actions evenly over the segment.
const seq = (...fs) => ms => fs.flatMap((f, i) => f(ms / fs.length).map(([t, g]) => [(i * ms) / fs.length + t, g]));
const times = (n, f) => Array.from({ length: n }, () => f);

const next = click(".slide.active .nextpt");
const strat = (id, s) => click(`#${id} button[data-v=${s}]`);
// Several clicks at the same moment (one cue that changes two controls).
const clicks = (...sels) => now(async p => { for (const sel of sels) await p.$eval(sel, el => el.click()); });
// One action list per deck, chosen by the presentation's folder name.
const DECKS = {
  "01-central-vs-local-baseline": {
    1: [noop],
    2: [right],
    3: [right, drag("#outTok", [...ramp(1074, 100, 15), ...ramp(100, 2048, 25)], 9000)],
    4: [right, click("#pPlay"), seq(click("#pMode button[data-v=shared]"), click("#pPlay"))],
    5: [right, next, next, next, next],
    6: [right, strat("arSel", "Central"), strat("arSel", "StaticQuota"), strat("arSel", "Hierarchical"), strat("arSel", "Optimistic"), strat("arSel", "all")],
    7: [right, next, next],
    8: [right, next, next, next],
    9: [right, ...times(4, click("#tcNext"))],
    10: [right, strat("rpStrat", "StaticQuota"), strat("rpStrat", "Hierarchical"),
      seq(strat("rpStrat", "Optimistic"), click('#rpCase button[data-v="uniform L = 20 ms"]'))],
    11: [right, drag("#tlT", ramp(0, 900, 91), 25000), click('#tlCase button[data-v="uniform L = 20 ms"]')],
    12: [right, drag("#lat", [...ramp(20, 1, 10), ...ramp(1, 100, 40), ...ramp(100, 300, 40)], 20000)],
    13: [right, strat("fsStrat", "StaticQuota"), strat("fsStrat", "Hierarchical")],
    14: [right],
    15: [right, select("#swSel", "1"), select("#swSel", "2"), select("#swSel", "6")],
    16: [right, click("#emSel button[data-v=central50]"), click("#emSel button[data-v=hier]"), click("#emSel button[data-v=hier50]"), click("#emSel button[data-v=strands]")],
    17: [right, seq(
      click('#toCase button[data-v="uniform L = 20 ms"]'),
      click('#toCase button[data-v="s = 2.25"]'),
      click('#toCase button[data-v="K = 30"]'),
      click('#toCase button[data-v="M = 1"]'),
      click('#toCase button[data-v="skewed L = 20 ms"]'),
    )],
    18: [right],
    19: [right],
  },
  "02-network-partition": {
    1: [noop],
    2: [right],
    3: [right],
    4: [right, click("#ptCut")],
    5: [right, next, next, next],
    6: [right, next, next],
    // Every strategy on both cases, each replay in full.
    7: [right, strat("rpStrat", "StaticQuota"), strat("rpStrat", "Hierarchical"), strat("rpStrat", "Optimistic"),
      clicks('#rpCase button[data-v="quietest cut off"]', "#rpStrat button[data-v=Central]"),
      strat("rpStrat", "StaticQuota"), strat("rpStrat", "Hierarchical"), strat("rpStrat", "Optimistic")],
    8: [right, click("#lvMet button[data-v=liveness_spend_cut]")],
    9: [right],
    10: [right, click("#hiMet button[data-v=utilization]"), clicks("#hiSide button[data-v=quietest]", "#hiMet button[data-v=liveness_admitted_cut]")],
    11: [right],
    12: [right, click("#tcNext"), click("#tcNext"), click("#tcNext"), seq(click("#tcNext"), click("#tcNext"))],
    13: [right, ...times(16, click("#tbNext"))],
    14: [right],
    15: [right, click("#emSel button[data-v=central50]"), click("#emSel button[data-v=hier]"), click("#emSel button[data-v=hier50]"), click("#emSel button[data-v=strands]")],
    16: [right],
    17: [right, next, next],
    18: [right],
    19: [right],
    20: [right],
  },
  "03-subagent-crash-reclaim": {
    1: [noop],
    2: [right],
    3: [right],
    4: [right, click("#crStep"), click("#crStep")],
    5: [right, next, next, next],
    6: [right, next, next, next],
    7: [right, next, next],
    // Every strategy on both crash cases, and Central and Hierarchical on both false-suspicion cases, each replay in full.
    8: [right, strat("rpStrat", "StaticQuota"), strat("rpStrat", "Hierarchical"), strat("rpStrat", "Optimistic"),
      clicks('#rpCase button[data-v="quietest crash"]', "#rpStrat button[data-v=Central]"),
      strat("rpStrat", "StaticQuota"), strat("rpStrat", "Hierarchical"), strat("rpStrat", "Optimistic"),
      clicks('#rpCase button[data-v="busiest cut off 120-420 s / epochs on"]', "#rpStrat button[data-v=Central]"), strat("rpStrat", "Hierarchical"),
      clicks('#rpCase button[data-v="busiest cut off 120-420 s / epochs off"]', "#rpStrat button[data-v=Central]"), strat("rpStrat", "Hierarchical")],
    9: [right, click('#stCase button[data-v="busiest crash"]')],
    10: [right, click("#utCase button[data-v=busy]")],
    11: [right],
    12: [right],
    13: [right, ...times(5, click("#tcNext")), click('#tcSel button[data-v="reclaim-live-noforward"]'),
      seq(click("#tcNext"), click("#tcNext"), click("#tcNext")), seq(click("#tcNext"), click("#tcNext"), click("#tcNext")),
      seq(click("#tcNext"), click("#tcNext"), click("#tcNext")), seq(click("#tcNext"), click("#tcNext"), click("#tcNext"), click("#tcNext"))],
    14: [right, click("#emSel button[data-v=hier]"), click("#emSel button[data-v=false]"), click("#emSel button[data-v=full]"), click("#emSel button[data-v=strands]")],
    15: [right],
    16: [right, next, next, next],
    17: [right],
    18: [right],
    19: [right],
  },
  "04-reservation-estimation-error": {
    1: [noop],
    2: [right],
    3: [right],
    4: [right, click("#pbSel button[data-v=q50]"), click("#pbSel button[data-v=none]")],
    5: [right, next, next, next, next],
    6: [right, next, next],
    // Every strategy holding the worst case and holding nothing, then the 95th percentile and the 128k cap.
    7: [right, strat("rpStrat", "StaticQuota"), strat("rpStrat", "Hierarchical"), strat("rpStrat", "Optimistic"),
      clicks('#rpCase button[data-v="none"]', "#rpStrat button[data-v=Central]"), strat("rpStrat", "StaticQuota"), strat("rpStrat", "Hierarchical"), strat("rpStrat", "Optimistic"),
      clicks('#rpCase button[data-v="q95"]', "#rpStrat button[data-v=Central]"),
      clicks('#rpCase button[data-v="cap 128k / worst case"]', "#rpStrat button[data-v=Central]"), strat("rpStrat", "StaticQuota"), strat("rpStrat", "Hierarchical")],
    8: [right, click("#poStrat button[data-v=StaticQuota]"), click("#poStrat button[data-v=Hierarchical]")],
    9: [right],
    10: [right],
    11: [right, click("#caSel button[data-v='32']"), click("#caSel button[data-v='2']")],
    12: [right],
    13: [right, ...times(6, click("#tcNext")), click('#tcSel button[data-v="none-tight2"]'),
      seq(click("#tcNext"), click("#tcNext"), click("#tcNext")), seq(click("#tcNext"), click("#tcNext")), seq(click("#tcNext"), click("#tcNext"), click("#tcNext"))],
    14: [right, click("#emSel button[data-v=hier]"), click("#emSel button[data-v=small]"), click("#emSel button[data-v=strands]")],
    15: [right],
    16: [right, next, next, next],
    17: [right],
    18: [right],
    19: [right],
  },
  "00-introduction": {
    1: [noop],
    2: [right],
    3: [right, next, next],
    4: [right],
    5: [right, next, next, next],
    6: [right, next, next, next],
    7: [right, ...times(9, next)],
    8: [right],
    9: [right],
    10: [right],
  },
  "05-uncertain-outcome": {
    1: [noop],
    2: [right],
    3: [right],
    4: [right, click("#pbSel button[data-v=lost]")],
    5: [right, next, next, next, next],
    6: [right, next, next],
    // Every hard strategy under each of the four policies.
    7: [right, strat("rpStrat", "StaticQuota"), strat("rpStrat", "Hierarchical"),
      clicks('#rpCase button[data-v="worst case"]', "#rpStrat button[data-v=Central]"), strat("rpStrat", "StaticQuota"), strat("rpStrat", "Hierarchical"),
      clicks('#rpCase button[data-v="reconcile"]', "#rpStrat button[data-v=Central]"), strat("rpStrat", "StaticQuota"), strat("rpStrat", "Hierarchical"),
      clicks('#rpCase button[data-v="release then correct"]', "#rpStrat button[data-v=Central]"), strat("rpStrat", "StaticQuota"), strat("rpStrat", "Hierarchical")],
    8: [right, click("#poStrat button[data-v=StaticQuota]"), click("#poStrat button[data-v=Hierarchical]")],
    9: [right],
    10: [right],
    11: [right],
    12: [right],
    13: [right, ...times(4, click("#tcNext")), click('#tcSel button[data-v="release-correct-tight"]'),
      seq(click("#tcNext"), click("#tcNext")), seq(click("#tcNext"), click("#tcNext")), seq(click("#tcNext"), click("#tcNext"))],
    14: [right, click("#emSel button[data-v=hier]"), click("#emSel button[data-v=small]"), click("#emSel button[data-v=strands]")],
    15: [right],
    16: [right, next, next, next, next],
    17: [right],
    18: [right],
    19: [right],
  },
};
const deck = path.basename(path.dirname(path.resolve(html)));
const ACTIONS = DECKS[deck];
if (!ACTIONS) {
  console.error(`no actions for ${deck}; add them to DECKS in record.mjs`);
  process.exit(2);
}

// Every cue in the transcript needs exactly one action.
const cues = {};
for (const seg of timeline) if (seg.cue !== null) cues[seg.slide] = (cues[seg.slide] ?? 0) + 1;
const mismatch = Object.keys({ ...cues, ...ACTIONS })
  .filter(s => (cues[s] ?? 0) !== (ACTIONS[s]?.length ?? 0))
  .map(s => `slide ${s}: ${cues[s] ?? 0} cues in the transcript, ${ACTIONS[s]?.length ?? 0} actions`);
if (mismatch.length) {
  console.error("cues and actions do not match:\n" + mismatch.join("\n"));
  process.exit(1);
}

// All actions on one virtual time line, in ms from the start of the narration.
const events = timeline
  .filter(seg => seg.cue !== null)
  .flatMap(seg => ACTIONS[seg.slide][seg.cue_index](seg.duration * 1000 * 0.9)
    .map(([t, f], k) => ({ t: seg.start * 1000 + t, f, label: k === 0 ? `slide ${seg.slide}: ${seg.cue}` : null })))
  .sort((a, b) => a.t - b.t);
const totalMs = timeline.reduce((m, s) => Math.max(m, (s.start + s.duration) * 1000), 0) + 800;
const frames = Math.ceil(totalMs / FRAME_MS);

fs.mkdirSync(outDir, { recursive: true });
const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1600, height: 900 }, deviceScaleFactor: 1 });
const logs = [];
page.on("console", m => logs.push(`${m.type()}: ${m.text()}`));
page.on("pageerror", e => logs.push(`pageerror: ${e.message}`));
await page.clock.install({ time: new Date("2026-01-01T00:00:00Z") });
await page.goto(pathToFileURL(path.resolve(html)).href + "#1");
await page.evaluate(() => document.fonts.ready);
await page.clock.runFor(500);
const cdp = await page.context().newCDPSession(page);

const out = path.join(outDir, "screen.mp4");
const ffmpeg = spawn("ffmpeg", ["-y", "-loglevel", "error", "-f", "image2pipe", "-framerate", String(FPS), "-i", "-",
  "-c:v", "libx264", "-preset", "medium", "-crf", "20", "-pix_fmt", "yuv420p", out], { stdio: ["pipe", "inherit", "inherit"] });
const ffmpegDone = once(ffmpeg, "close");

let e = 0;
const started = Date.now();
for (let f = 0; f < frames; f++) {
  const t = f * FRAME_MS;
  while (e < events.length && events[e].t <= t) {
    if (events[e].label) console.log(`${(t / 60000).toFixed(2)} min  ${events[e].label}`);
    await events[e].f(page);
    e++;
  }
  const shot = await cdp.send("Page.captureScreenshot", { format: "jpeg", quality: 92 });
  if (!ffmpeg.stdin.write(Buffer.from(shot.data, "base64"))) await once(ffmpeg.stdin, "drain");
  await page.clock.runFor(FRAME_MS);
  if (f > 0 && f % (FPS * 60) === 0) {
    const done = f / frames;
    console.log(`  ${Math.round(done * 100)}% recorded, about ${Math.round(((Date.now() - started) / done - (Date.now() - started)) / 60000)} min left`);
  }
}
ffmpeg.stdin.end();
const [code] = await ffmpegDone;
await browser.close();
fs.writeFileSync(path.join(outDir, "console.log"), logs.join("\n") + "\n");
if (code !== 0) {
  console.error(`ffmpeg exited with ${code}`);
  process.exit(1);
}
console.log(`recorded ${frames} frames (${(totalMs / 60000).toFixed(1)} min); ${logs.filter(l => /error/i.test(l)).length} browser error(s), see console.log`);
