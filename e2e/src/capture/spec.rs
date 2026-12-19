//! THE SPEC CHECKS of a captured state (#927): its manifest held against what the state must
//! draw. Every problem is a line that starts with the state's name.

use super::manifest::{Manifest, Part};
use super::png::Image;

/// What a state must draw.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Spec {
    /// Parts that must be there, each at least once ([`Part::is`] selectors).
    pub required: Vec<String>,
    /// Parts whose every instance must lie inside the viewport with a non-zero size.
    pub inside: Vec<String>,
    /// Parts whose instances of DIFFERENT agents must not overlap (frames in fit and col).
    pub apart: Vec<String>,
}

/// How far a rectangle may stick out of the viewport and still be inside (sub-pixel layout).
const SLACK: f64 = 1.0;

fn overlap(a: &[f64; 4], b: &[f64; 4]) -> bool {
    let w = (a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0]);
    let h = (a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1]);
    w > SLACK && h > SLACK
}

fn outside(p: &Part, vp: [f64; 2]) -> bool {
    let r = p.rect;
    r[0] < -SLACK || r[1] < -SLACK || r[0] + r[2] > vp[0] + SLACK || r[1] + r[3] > vp[1] + SLACK
}

/// Every problem of `m` against `s`.
#[must_use]
pub fn check(m: &Manifest, s: &Spec) -> Vec<String> {
    let mut bad = Vec::new();
    for sel in &s.required {
        if m.all(sel).is_empty() {
            bad.push(format!("{}: no {sel} drawn", m.state));
        }
    }
    for sel in &s.inside {
        for p in m.all(sel) {
            if p.rect[2] <= 0.0 || p.rect[3] <= 0.0 {
                bad.push(format!(
                    "{}: {} has no size ({} x {})",
                    m.state,
                    p.label(),
                    p.rect[2],
                    p.rect[3]
                ));
            } else if outside(p, m.viewport) {
                bad.push(format!(
                    "{}: {} at {:?} lies outside the {} x {} viewport",
                    m.state,
                    p.label(),
                    p.rect,
                    m.viewport[0],
                    m.viewport[1]
                ));
            }
        }
    }
    for sel in &s.apart {
        let all = m.all(sel);
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                if a.agent != b.agent && overlap(&a.rect, &b.rect) {
                    bad.push(format!(
                        "{}: {} and {} overlap",
                        m.state,
                        a.label(),
                        b.label()
                    ));
                }
            }
        }
    }
    bad
}

/// The picture's problem, when it has one: blank (one colour over the page).
#[must_use]
pub fn picture(state: &str, img: &Image) -> Option<String> {
    img.blank().then(|| {
        format!(
            "{state}: the picture is blank ({:.1}% one colour)",
            img.dominant_share() * 100.0
        )
    })
}
