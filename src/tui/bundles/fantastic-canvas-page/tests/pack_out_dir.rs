//! THE PACK WRITES WHERE IT IS TOLD (#304): `build.rs` runs `scripts/pack.sh <zip>` with a zip
//! under OUT_DIR. Two packs of one checkout at once, each to its own folder, both succeed, each
//! leaves its own zip, and the canvas app's tree is left as it was.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

/// Every file under the canvas app: path -> (size, modified). `tools/esbuild/<platform>/` is
/// left out: the packer builds its esbuild there once on a clean checkout (an untracked file).
fn tree(app: &Path) -> BTreeMap<PathBuf, (u64, SystemTime)> {
    fn walk(app: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, (u64, SystemTime)>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            let rel = p.strip_prefix(app).unwrap().to_path_buf();
            if rel.starts_with("tools/esbuild") && rel.components().count() >= 3 {
                continue;
            }
            let m = e.metadata().unwrap();
            if m.is_dir() {
                walk(app, &p, out);
            } else {
                out.insert(rel, (m.len(), m.modified().unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(app, app, &mut out);
    out
}

#[test]
fn two_packs_at_once_write_only_their_own_zips() {
    let app = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../web/canvas")
        .canonicalize()
        .unwrap();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!("canvas-pack-{}-{nanos}", std::process::id()));
    let zips: Vec<PathBuf> = (1..=2)
        .map(|i| base.join(format!("out{i}")).join("canvas.zip"))
        .collect();
    for z in &zips {
        std::fs::create_dir_all(z.parent().unwrap()).unwrap();
    }
    let before = tree(&app);

    let packs: Vec<_> = zips
        .iter()
        .map(|z| {
            Command::new("sh")
                .arg("scripts/pack.sh")
                .arg(z.to_string_lossy().replace('\\', "/"))
                .current_dir(&app)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("sh runs")
        })
        .collect();
    for (i, p) in packs.into_iter().enumerate() {
        let out = p.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "pack {} failed:\n{}{}",
            i + 1,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    for z in &zips {
        let len = std::fs::metadata(z).map(|m| m.len()).unwrap_or(0);
        assert!(len > 0, "{} holds the zip", z.display());
    }
    let after = tree(&app);
    let changed: BTreeSet<_> = before
        .keys()
        .chain(after.keys())
        .filter(|k| before.get(*k) != after.get(*k))
        .collect();
    assert!(
        changed.is_empty(),
        "the pack wrote into the canvas app: {changed:?}"
    );
    std::fs::remove_dir_all(&base).unwrap();
}
