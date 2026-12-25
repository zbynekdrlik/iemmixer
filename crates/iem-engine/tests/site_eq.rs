//! The 15 EQs of a real site as REAPER rendered them (`goldens/s1b`,
//! `site-eq-96000`): the engine's equaliser gives them within 1e-9, and the
//! curve the page draws follows its sound within 0.01 dB. astack proves the
//! rest of the equaliser and knows no application (#186).

use std::f64::consts::PI;

use astack_eq::{Band, BandKind, EqParams, Equalizer, response_db};
use iem_golden::golden::{Case, Goldens, s1b_dir};
use serde_json::Value;

const FS: f64 = 96_000.0;

fn cases() -> Vec<Case> {
    let cases = Goldens::open(&s1b_dir())
        .unwrap()
        .cases("site-eq-96000")
        .unwrap();
    assert_eq!(cases.len(), 15);
    cases
}

fn band(v: &Value) -> Band {
    let kind = match v["kind"].as_str().unwrap() {
        "high_pass" => BandKind::HighPass,
        "low_shelf" => BandKind::LowShelf,
        "band" => BandKind::Peak,
        "high_shelf" => BandKind::HighShelf,
        other => panic!("unknown band kind {other}"),
    };
    Band {
        kind,
        enabled: v["enabled"].as_bool().unwrap(),
        freq_hz: v["freq_hz"].as_f64().unwrap(),
        gain_lin: v["gain_lin"].as_f64().unwrap(),
        bw_oct: v["bw_oct"].as_f64().unwrap(),
    }
}

fn eq_of(case: &Case) -> EqParams {
    let eq = &case.meta["eq"];
    let bands: Vec<Band> = eq["bands"].as_array().unwrap().iter().map(band).collect();
    EqParams {
        bands: bands.try_into().unwrap(),
        global_gain: eq["global_gain"].as_f64().unwrap(),
    }
}

fn impulse_response(p: &EqParams, n: usize) -> Vec<f64> {
    let mut x = vec![0.0; n];
    x[0] = 1.0;
    Equalizer::<1>::new(p, FS).process([x.as_mut_slice()]);
    x
}

fn dtft_db(h: &[f64], f: f64) -> f64 {
    let w = 2.0 * PI * f / FS;
    let (re, im) = h.iter().enumerate().fold((0.0, 0.0), |(re, im), (n, x)| {
        let ph = w * n as f64;
        (re + x * ph.cos(), im - x * ph.sin())
    });
    10.0 * (re * re + im * im).log10()
}

#[test]
fn every_site_eq_matches_reaper_within_1e_9() {
    let mut worst = 0.0f64;
    for c in cases() {
        let y = impulse_response(&eq_of(&c), c.data.len());
        let err = y
            .iter()
            .zip(&c.data)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f64::max);
        assert!(err <= 1e-9, "{}: {err:e}", c.name);
        worst = worst.max(err);
    }
    println!("golden site EQs: max {worst:.3e} over 15 cases (≤ 1e-9)");
}

#[test]
fn the_curve_of_every_site_eq_follows_its_sound() {
    let mut worst = 0.0f64;
    for c in cases() {
        let p = eq_of(&c);
        let h = impulse_response(&p, 1 << 16);
        for i in 0..=30 {
            let f = 20.0 * 1000f64.powf(f64::from(i) / 30.0);
            worst = worst.max((dtft_db(&h, f) - response_db(&p, FS, f)).abs());
        }
    }
    assert!(worst < 1e-6, "{worst}");
    println!("golden site EQ curves: max {worst:.3e} dB (≤ 0.01 dB)");
}
