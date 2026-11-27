//! Prints the tone stack's response for a few knob settings.
use innate_dsp::tonestack::ToneStack;

fn main() {
    let freqs = [50.0, 80.0, 160.0, 320.0, 640.0, 1250.0, 2500.0, 5000.0, 10_000.0];
    println!("{:>14} {}", "b / m / t", freqs.map(|f| format!("{f:>7.0}")).join(""));
    for (b, m, t) in [(0.5, 0.5, 0.5), (0.0, 0.5, 0.5), (0.2, 0.5, 0.5), (0.9, 0.5, 0.5), (1.0, 0.5, 0.5), (0.5, 0.0, 0.5), (0.5, 1.0, 0.5), (0.5, 0.5, 0.0), (0.5, 0.5, 1.0)] {
        let mut ts = ToneStack::new(384_000.0);
        ts.set(b, m, t);
        println!("{b:>4.1} {m:>4.1} {t:>4.1} {}", freqs.map(|f| format!("{:>7.1}", ts.magnitude_db(f))).join(""));
    }
}
