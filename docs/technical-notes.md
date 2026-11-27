# Technical notes

How the model is built, what it was measured against, and which values were changed on the way.
Figures are for 48 kHz unless stated. "Scale" means a knob's 0 to 10.

## Signal chain

```
input level → gate → V1a → [channel II: V2a → pad] or [channel IV: V1b → V2a] → V3a
           → tone stack → brightness shelf → volume → V4a → power amp → cab IR → output
```

- **Triode stages.** V1a, V1b, V2a, V3a and V4a are 12AX7 stages computed from Koren's triode
  model (mu 100, ex 1.4, kg1 1060, kp 600, kvb 300) as a 4096-point table per stage, on a 367 V
  supply with 120k plate resistors. Each stage has its coupling capacitor with grid-current bias
  shift, grid conduction above the cathode voltage, a cathode bypass capacitor where the circuit
  has one, and two one-pole low-passes (grid and plate).
- **Tone stack.** The closed-form passive treble/mid/bass network of Yeh and Smith, discretised
  with the bilinear transform.
- **Power amp.** Not a tube model: `x / (1 + |x|^k)^(1/k)` with k = 3.1, a 2.4 kHz presence
  shelf and a 110 Hz deep peak in front, and a resonant 80 Hz high-pass (Q 1.2) behind.
- **Cab.** Partitioned FFT convolution. IRs are taken from the left channel, trimmed of leading
  silence, resampled to the session rate, cut to 200 ms and scaled by their average gain between
  80 Hz and 6 kHz on a log frequency axis, so switching the cab on or off keeps the level
  (measured: +0.1 dB with a test IR).
- **Gate.** In front of the amp, with 6 dB hysteresis, 60 ms hold and a 150 ms release.

## Where the values come from

Channel IV started from a published transcription of a four-channel high-gain head's lead
channel. It was then fitted against recordings of a commercial amp sim: one 16.8 s dry guitar
take, rendered through the reference and through this model at default settings without a cab,
and compared per third-octave band after level matching. A coordinate-descent search moved about
twenty values inside fenced ranges and kept a change only when the comparison improved.

Values the fit changed (starting value in brackets; the tone stack parts and coupling capacitors
started at the transcription's values, the filter corners and the knee at first estimates):

| Part | Value |
|---|---|
| Tone stack slope resistor | 47k (39k) |
| Tone stack treble capacitor | 680p (560p) |
| Tone stack bass and mid capacitors | 15n, 27n (22n, 22n) |
| Coupling capacitor into channel IV's V2a | 4.7n (2.2n) |
| Coupling capacitor into V3a | 5.6n (4.7n) |
| V3a low-passes | 5.3 kHz, 14 kHz (3.4 kHz, 9 kHz) |
| V4a low-passes | 40 kHz, 25 kHz (8 kHz, 9 kHz) |
| Presence corner, deep centre, clipping knee | 2.4 kHz, 110 Hz, 3.1 (3 kHz, 90 Hz, 2.5) |

Not in the transcription at all: a 16 dB loss between the tone stack and V4a, the resonant
high-pass after the power amp, and a fixed +2 dB shelf from 700 Hz after the tone stack.

Channel II has no schematic behind it. It reuses channel IV's stages without V1b, with a 2.2 nF
coupling capacitor, a gain pot that reaches -34 dB at 0, a 20 dB pad in front of V3a and 3 dB of
make-up.

## Fit against the reference

Channel IV at default settings on the reference take, model against reference:

| | First build | After fitting |
|---|---|---|
| Frequency balance, rms over 24 third-octave bands | 3.1 dB | 0.7 dB |
| Worst band | 8.1 dB | 1.6 dB |
| Peak-to-average ratio | 5.7 dB lower | equal |
| Level | 10.5 dB higher | 0.3 dB higher |

The first build's output was close to a square wave (peak-to-average 6.8 dB against the
reference's 12.5 dB), because the power amp clipped at Master 5. Lowering its sensitivity fixed
that. It also had 8 dB too much at 50 Hz and 7 dB too little at 10 kHz.

The fit covers one take, one guitar and default knob positions. The later brightness shelf moved
the default away from it on purpose: the balance figure is 1.1 dB with the shelf.

## Gain structure

- **Channel IV** saturates fully from about -36 dBFS input at the default Gain. Its gain pot
  follows `-50 dB × (1 - k)^1.474`, which puts noon at -18 dB.
- **Channel II**, measured on the reference take, whose dry level varies by 25 dB between quiet
  and loud passages:

| Gain (scale) | Output | Level variation |
|---|---|---|
| 0 | -39 dBFS | 26 dB |
| 2 | -33 dBFS | 24 dB |
| 4 | -29 dBFS | 20 dB |
| 6 | -26 dBFS | 15 dB |
| 8 | -23 dBFS | 10 dB |
| 10 | -22 dBFS | 7 dB |

Channel IV shows 3.5 dB of level variation at about -23 dBFS.

- **Deep** follows `10 dB × k^1.85`: 2.8 dB at noon, 10 dB at full.

## Oversampling and aliasing

The three stages that clip (V1b, V2a, V3a) run at 8x. The input stage runs at 2x and everything
from the tone stack on at 4x. At 96 kHz the factors are 1x, 4x and 2x; at 192 kHz 1x, 2x and 1x.

Worst folded harmonic relative to a 1237 Hz note, channel IV at Gain 10, by oversampling factor
of the clipping stages:

| 1x | 2x | 4x | 8x |
|---|---|---|---|
| -27 dB | -34 dB | -41 dB | -48 dB |

Everything at 8x against the split rates:

| Setting | 1237 Hz note | 4993 Hz note |
|---|---|---|
| Rest at defaults | -48.3 / -48.3 dB | -44.3 / -44.1 dB |
| Volume 10 | -50.6 / -51.3 dB | -43.2 / -43.7 dB |
| Master 10 | -50.7 / -50.7 dB | -44.2 / -44.1 dB |
| Volume and Master 10 | -52.9 / -51.8 dB | -42.7 / -39.5 dB |
| Volume, Master, Treble and Presence 10 | -53.9 / -47.9 dB | -40.6 / -36.9 dB |

Frequency response of the split rates against everything at 8x: 0.0 dB below 5 kHz and +0.1 to
+0.2 dB from 8 to 16 kHz, at any Treble and Presence setting. Subtracted sample by sample, the
two differ by -31 dB overall. For scale, a 0.1 dB input level change leaves -36 dB.

V4a's cathode is unbypassed, so its grid conduction is part of its lookup table. Looking the
cathode voltage up with a delay, as the bypassed stages do, cost 0.5 to 0.7 dB above 10 kHz at
4x once Treble was above 5.

## Performance

Channel IV on the reference take, one core of an Apple M3 Pro:

| Step | CPU | Output change |
|---|---|---|
| First build, everything at 8x | 9.2% | |
| No divisions or `powf` per sample, stages processed block-wise | 5.4% | none |
| Tube lookup uses the cathode voltage of four samples earlier; one-pole filters computed four samples ahead; fused multiply-add | 2.3% | -34 dB against no delay |
| Tube loop without branches, biquads and tone stack in state-space form | 1.8% | -130 dB |
| Split oversampling rates | 1.2% | -31 dB |

A loaded 200 ms IR adds about 0.3%. Running every stage from one per-sample loop was measured
twice and was slower both times. Delaying the grid current the way the cathode voltage is
delayed was measured and rejected: -17 dB in the worst 10 ms.

Denormals are flushed during processing. The amp does not stop computing on silent input.

## Tests

`scripts/validate.sh` runs the unit tests of every block, the tests of the whole chain (silence,
invalid input, DC, gain ranges, aliasing limit, click-free switching, no allocation on the audio
thread), the plugin's IR loading tests, the offscreen editor tests, clap-validator and pluginval.
`cargo run --release -p innate-render --bin compare -- reference.wav candidate.wav` prints the
level, peak-to-average ratio, third-octave balance and sample-by-sample difference of two
recordings of the same take.
