# Innate

A free, open-source guitar amp plugin for heavy music, written in Rust. CLAP and VST3, for Linux,
Windows and macOS. Two channels: II goes from clean to a rhythm crunch with its Gain knob, IV is
the high-gain channel. A cab IR loader with a cab built in.

![The Innate plugin window](site/img/innate.webp)

Downloads are on the [releases page](https://github.com/rkkeepstrack/innate/releases/latest); the
[project page](https://rkkeepstrack.github.io/innate/) says where to put them.

The code was written by an AI coding agent (Claude Code) directed by one guitarist, and voiced
for his taste: 7-string, down-tuned, heavy music. `docs/technical-notes.md` has the model, the
measurements and the values that were changed.

## Build and install

```sh
cargo xtask bundle innate --release   # builds target/bundled/innate.{clap,vst3}
scripts/install.sh                    # copies them to the user plugin folders
```

Then rescan plugins in the host. A cab is built in, so it sounds like an amp straight away. To
use your own, press LOAD or click the file name and pick a mono or stereo WAV impulse response.

## Controls

- **II / IV**: channel. On II, Gain 0 to 2 is clean, 4 to 6 breaks up, 10 is a crunch. IV is saturated
  almost wherever its Gain sits.
- **Level**: input level, ±12 dB, in front of the gate. The IN meter shows the result.
- **Gate**: noise gate threshold, -60 dB by default; fully left is off.
- **Gain, Bass, Mid, Treble, Volume**: preamp. Volume near 10 pushes the last preamp tube into clipping.
- **Master, Presence, Deep**: power amp. It stays clean until Master is near 10.
- **Cab IR**: LOAD (or a click on the name) picks a file, the arrows step through the WAVs in the
  same folder and past the last one back to the built-in cab, CAB ON
  bypasses the cab. IRs are resampled to the session rate and cut to 200 ms.
- **Output**: level after everything else.

Drag a knob up or down, hold Shift for fine steps, double-click to reset.

When the host bypasses the plugin, everything that glows orange goes dark: tubes, power light,
knob rings, button lights and meters. Silence alone does not do that.

## Layout

- `crates/innate-dsp`: the amp itself, no plugin code. Tube stages, tone stack, power amp, gate,
  oversampling, cab.
- `crates/innate-plugin`: parameters, audio callback, editor.
- `crates/innate-render`: runs a WAV or a built-in test signal through the amp:
  `cargo run --release -p innate-render -- --signal chord --channel 4 --gain 7 --ir cab.wav --out out.wav --analyze`
- `tools/ui`: the HTML the editor's background is rendered from. After changing it run
  `python3 tools/ui/build.py` (needs Google Chrome).

## Testing

`cargo run --release -p innate-render --bin compare -- reference.wav candidate.wav` puts two recordings
of the same take side by side: level, peak-to-average, third-octave balance.

`scripts/validate.sh` runs the unit and measurement tests, bundles, and runs clap-validator and
pluginval. The editor test writes a screenshot to `target/editor-snapshot.png`.

## What the model is built on

- The preamp is five 12AX7 triode stages, each computed from Norman Koren's triode model
  ("Improved vacuum tube models for SPICE simulations", 1996) inside its own circuit: plate and
  cathode resistors, bypass and coupling capacitors, grid conduction.
- The tone stack is the closed-form passive network from David Yeh and Julius Smith,
  "Discretization of the '59 Fender Bassman Tone Stack" (DAFx-06), with this amp's part values.
- The power amp is not a tube model: one push-pull clipping curve with presence and deep filters.
- Channel IV started from a published transcription of a four-channel high-gain amp's lead
  channel and was then fitted by measurement to recordings; about fifteen part values no longer
  match that transcription. Channel II has no schematic behind it. See `docs/technical-notes.md`.

Built with [nice-plug](https://crates.io/crates/nice-plug) (plugin framework),
[halfband](https://crates.io/crates/halfband) (oversampling filters) and
[fft-convolver](https://crates.io/crates/fft-convolver) (cabinet convolution).

## Known limits

- Voiced for one player's taste, see `docs/technical-notes.md`.
- Developed and tested on Apple Silicon macOS. `.github/workflows/build.yml` also builds for Linux and
  Windows (x86-64); those builds have not been played yet.
- At 44.1/48 kHz the gain stages run at 8x oversampling, the input stage at 2x and everything after
  the tone stack at 4x: about 1.2% of one Apple Silicon core per instance, playing or not. Volume or
  Master near 10 alias more than the rest, because that is where the back end starts to clip.

## Licence

MIT, see `LICENSE`. Innate is not affiliated with or endorsed by any amplifier manufacturer.
