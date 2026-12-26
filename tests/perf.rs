//! Release-mode performance measurements. Run with:
//!   scripts/bench.sh   (or: cargo test --release --test perf -- --ignored --nocapture)
//! These are `#[ignore]` so normal `cargo test` stays quick and debug builds
//! don't fail the release budgets.

mod common;

use std::process::Command;
use std::time::{Duration, Instant};

use common::PtyShell;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rsh")
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap());
    values[values.len() / 2]
}

fn p95(values: &[f64]) -> f64 {
    let idx = ((values.len() as f64 * 0.95).ceil() as usize).saturating_sub(1);
    values[idx.min(values.len() - 1)]
}

#[test]
#[ignore = "performance benchmark; run through scripts/bench.sh"]
fn startup_latency_release() {
    // Warm up the binary/page cache.
    for _ in 0..3 {
        let _ = Command::new(bin()).args(["-c", "exit"]).output().unwrap();
    }
    let mut times = Vec::new();
    for _ in 0..60 {
        let start = Instant::now();
        let out = Command::new(bin())
            .args(["-c", "exit"])
            .env("NO_COLOR", "1")
            .output()
            .expect("spawn rsh");
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        assert!(
            out.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        times.push(elapsed);
    }
    let med = median(&mut times);
    let tail = p95(&times);
    println!("BENCH startup `rsh -c exit`: median {med:.2} ms, p95 {tail:.2} ms (n=60)");
    assert!(
        med < 20.0,
        "startup median {med:.2} ms exceeds 20 ms budget"
    );
}

#[test]
#[ignore = "performance benchmark; run through scripts/bench.sh"]
fn interactive_first_prompt_latency_release() {
    let mut times = Vec::new();
    for _ in 0..7 {
        let start = Instant::now();
        let sh = PtyShell::spawn(None, None, &[]);
        let ok = sh.wait_initial_prompt(Duration::from_secs(3));
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        assert!(ok, "no prompt: {:?}", sh.text());
        times.push(elapsed);
        let status = sh.finish();
        assert!(status.success(), "clean exit failed: {status:?}");
    }
    let med = median(&mut times);
    let tail = p95(&times);
    println!(
        "BENCH interactive first prompt (empty dir, isolated HOME): median {med:.2} ms, p95 {tail:.2} ms (n=7)"
    );
    assert!(
        med < 100.0,
        "first prompt median {med:.2} ms exceeds 100 ms budget"
    );
}

#[test]
#[ignore = "performance benchmark; run through scripts/bench.sh"]
fn interactive_first_prompt_with_typical_rc_release() {
    let rc = "\
alias gs='git status'
alias ll='ls -l'
export EDITOR=vim
prompt segments status user path git duration
prompt rsegments time battery
prompt theme powerline
prompt glyphs nerd
prompt symbol '❯'
";
    let mut times = Vec::new();
    for _ in 0..7 {
        let start = Instant::now();
        let sh = PtyShell::spawn(None, Some(rc), &[]);
        // The rc changes the prompt symbol to ❯, so wait for that instead of
        // the default ».
        let ok = sh.wait_until(|t| t.contains('❯'), Duration::from_secs(3));
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        assert!(ok, "no prompt: {:?}", sh.text());
        times.push(elapsed);
        let _ = sh.finish();
    }
    let med = median(&mut times);
    let tail = p95(&times);
    println!(
        "BENCH interactive first prompt with rc aliases/powerline: median {med:.2} ms, p95 {tail:.2} ms (n=7)"
    );
    assert!(
        med < 120.0,
        "first prompt with rc median {med:.2} ms exceeds 120 ms budget"
    );
}
