//! Run the canvas user scenario (E21) — headless Chromes over CDP, no model
//!
//!
//! One host, ONE user: a tab opens the canvas, and a popup cell is a child of the canvas
//! (`user around` is fantastic-user's unit check, `around_answers_the_cells_of_a_canvas_near_a_point_nearest_first`).

use super::builds;
use super::canvas::{cell_frames, Host, CANVAS, CANVAS_MODULE, FOLDER, TREE_MODULE};
use crate::cdp::chrome::{chrome_path, launch_argv};
use crate::cdp::page::{list_pages, new_tab};
use crate::cdp::{Chrome, Page};
use crate::host::free_port;
use crate::oslayer;
use crate::ui::Ui;
use crate::verdict::Outcome;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// One Chrome = one identity (its own storage).
pub struct Browser {
    /// Its debugging port.
    pub port: u16,
    chrome: Chrome,
    used_first: bool,
    size: (u32, u32),
}

impl Browser {
    /// Launch a Chrome with its own user-data dir `chrome-<name>` under `tmp`; its stdout and
    /// stderr are kept in `chrome-<name>.log` for a failure's evidence.
    ///
    /// # Errors
    /// No Chrome, or it would not start.
    pub fn launch(tmp: &Path, name: &str, w: &Value) -> crate::Result<Self> {
        let exe = chrome_path()?;
        let port = free_port()?;
        let size = super::canvas::window(w)?;
        let argv = launch_argv(
            &exe,
            false,
            size.0,
            size.1,
            port,
            &tmp.join(format!("chrome-{name}")),
            &[],
        );
        let chrome = Chrome::launch(argv, &tmp.join(format!("chrome-{name}.log")), port)?;
        Ok(Self {
            port,
            chrome,
            used_first: false,
            size,
        })
    }

    /// The debugger socket of this browser's next tab: its first page, then a new one each time.
    ///
    /// # Errors
    /// Chrome never answered in 15 s.
    pub async fn ws_url(&mut self) -> crate::Result<String> {
        let port = self.port;
        let used = self.used_first;
        let url = self
            .chrome
            .wait_port(
                Duration::from_secs(15),
                Duration::from_millis(200),
                || async move {
                    let tabs = list_pages(port).await?;
                    if !used && !tabs.is_empty() {
                        return Ok::<_, crate::Error>((tabs[0].clone(), true));
                    }
                    Ok((new_tab(port).await?, used))
                },
            )
            .await?;
        self.used_first = self.used_first || url.1;
        Ok(url.0)
    }

    /// Stop it.
    pub async fn close(&mut self) {
        self.chrome.stop().await;
    }
}

/// A tab of `b` on `url`, enabled, sized and loaded.
///
/// # Errors
/// As [`Page::cdp`].
pub async fn tab(b: &mut Browser, url: &str) -> crate::Result<Page> {
    let p = Page::connect(&b.ws_url().await?).await?;
    p.cdp("Runtime.enable", json!({})).await?;
    p.cdp("Page.enable", json!({})).await?;
    p.viewport(i64::from(b.size.0), i64::from(b.size.1)).await?;
    p.open(url).await?;
    Ok(p)
}

/// The canvas is drawn once its world is (nothing floats); then the user picks the free canvas
/// (the page opens in fit, where a cell is not placed by a double click).
///
/// # Errors
/// As [`Page::cdp`].
pub async fn ready(p: &Page) -> crate::Result<bool> {
    let ui = Ui::new(p);
    if !ui
        .until(20.0, || async {
            Ok(ui.canvas().present().await?
                && ui.at(&[crate::ui::Q::part("world")]).present().await?)
        })
        .await?
    {
        return Ok(false);
    }
    ui.canvas().set_view_mode("spatial").await?;
    Ok(true)
}

/// Double click the canvas at (x, y) and pick tile `kind` from the popup.
///
/// # Errors
/// As [`Page::cdp`].
pub async fn place(p: &Page, kind: &str, x: i64, y: i64) -> crate::Result<bool> {
    // (x, y) are the canvas pane's own; the nearest bare spot is the one used (columns and docks may cover the rest)
    let origin = Ui::new(p)
        .canvas()
        .pane()
        .rect()
        .await?
        .map_or((0.0, 0.0), |r| (r.x, r.y));
    let Some(at) = Ui::new(p)
        .canvas()
        .free_spot(origin.0 + x as f64, origin.1 + y as f64)
        .await?
    else {
        return Ok(false);
    };
    Ok(Ui::new(p).popup().spot(at.0, at.1, kind).await.is_ok())
}

/// A cell of this scenario's: not the tree cell, nor a nested canvas (the blueprint's garage).
#[must_use]
pub fn is_cell(rec: &Value) -> bool {
    ![TREE_MODULE, CANVAS_MODULE].contains(&rec["handler_module"].as_str().unwrap_or(""))
}

/// The cells of canvas `under` (the main canvas, `canvas_root`, or one nested in it) on
/// disk: its children's folders.
#[must_use]
pub fn members(cwd: &Path, under: &str) -> Vec<String> {
    let mut d = cwd.join(FOLDER);
    if under != CANVAS {
        d = d.join("agents").join(under);
    }
    let d = d.join("agents");
    let Ok(rd) = std::fs::read_dir(&d) else {
        return Vec::new();
    };
    let mut out: Vec<String> = rd
        .flatten()
        .map(|e| e.path().join("agent.yaml"))
        .filter(|f| f.is_file())
        .filter(|f| is_cell(&super::canvas::yaml_or_empty(f)))
        .filter_map(|f| {
            f.parent()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
        })
        .collect();
    out.sort();
    out
}

/// Poll the sync `cond` at each change under `root`, at most `timeout` s.
pub async fn wait_for(root: &Path, cond: impl FnMut() -> bool, timeout: f64) -> bool {
    crate::fswatch::until(root, cond, timeout).await
}

/// Wait until the page shows `want` cell frames, at most `timeout` s. The set of frames to
/// leave out (the tree cell) is re-read from the disk on EVERY read (its record reaches
/// the disk a moment after the page).
///
/// # Errors
/// As [`Page::cdp`].
pub async fn wait_frames(p: &Page, cwd: &Path, want: usize, timeout: f64) -> crate::Result<bool> {
    p.until_fn(timeout, || async {
        Ok(cell_frames(p, cwd).await?.len() == want)
    })
    .await
}

/// The scenario's runs; whether every one was green.
///
/// # Errors
/// The harness could not run (build, Chrome, host).
pub async fn run(sc: &Value, tmp: &Path) -> crate::Result<bool> {
    let cwd = tmp.join("work");
    std::fs::create_dir_all(&cwd)?;
    let binary = builds::build_bin(tmp).await?;
    let mut host = Host::new(&binary, &cwd, free_port()?);
    let mut browsers: Vec<Browser> = Vec::new();
    let mut results: Vec<(String, Vec<String>)> = Vec::new();
    let out: crate::Result<()> = async {
        host.start().await?;
        let url = host.url.clone().expect("started");
        browsers.push(Browser::launch(tmp, "me", &sc["window"])?);

        // ── a tab gets in ───────────────────────────────────────────────
        let mut bad: Vec<String> = Vec::new();
        let a = tab(&mut browsers[0], &url).await?;
        if !ready(&a).await? {
            bad.push(format!(
                "tab A never showed the canvas: {}",
                a.js("document.body.innerText.slice(0,200)").await?
            ));
        }
        if !place(&a, "terminal", 500, 300).await? {
            bad.push("no action popup on a dblclick in tab A".into());
        }
        // the tree cell's record reaches the disk a moment after the page: the count is read anew each time
        if !wait_frames(&a, &cwd, 1, 8.0).await? {
            bad.push(format!(
                "tab A shows {} cells, want 1",
                cell_frames(&a, &cwd).await?.len()
            ));
        }
        if !wait_for(&cwd, || !members(&cwd, CANVAS).is_empty(), 8.0).await {
            bad.push(format!("no cell on disk: {:?}", members(&cwd, CANVAS)));
        }
        results.push(("tab-gets-in".into(), bad));

        for l in a.logs() {
            if l.contains("EXC") {
                results.push(("page exceptions".into(), vec![l]));
            }
        }
        a.close().await;
        Ok(())
    }
    .await;
    if host.running() {
        let _ = host.stop().await;
    }
    for b in &mut browsers {
        b.close().await;
    }
    out?;
    for (name, bad) in &results {
        println!("  {} {name}", if bad.is_empty() { "✓" } else { "✗" });
        for x in bad {
            println!("      {x}");
        }
    }
    Ok(results.iter().all(|(_, b)| b.is_empty()))
}

/// The scenario file's playing: its title, the runs, then the verdict.
///
/// # Errors
/// The scenario file is unreadable or the harness could not run.
pub async fn run_scenario(sc_path: &Path, code: &str) -> crate::Result<Outcome> {
    let sc: Value = serde_yaml::from_str(&std::fs::read_to_string(sc_path)?)?;
    println!(
        "{code}_{} · {}",
        sc["id"].as_str().unwrap_or(""),
        sc["title"].as_str().unwrap_or("")
    );
    builds::throwaway_home()?;
    let tmp: PathBuf = oslayer::mkdtemp("e2e-user-")?;
    let ok = run(&sc, &tmp).await;
    // Chrome's output is the run's evidence: kept beside the run's log, whether or not Chrome failed.
    if let Some(run_dir) = std::env::var("E2E_RUN_DIR").ok().filter(|s| !s.is_empty()) {
        if let Ok(rd) = std::fs::read_dir(&tmp) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                if n.starts_with("chrome-") && n.ends_with(".log") {
                    let _ = std::fs::copy(
                        e.path(),
                        Path::new(&run_dir).join(format!("canvas_user.{n}")),
                    );
                }
            }
        }
    }
    if std::env::var("E2E_KEEP").is_ok_and(|v| !v.is_empty()) {
        println!("  kept {}", tmp.display());
    } else {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    let ok = ok?;
    Ok(Outcome::of(
        ok,
        if ok {
            "all runs green"
        } else {
            "failures above"
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn members_are_cells_not_the_tree_or_a_nested_canvas() {
        let d = oslayer::mkdtemp("e2e-unit-user-").unwrap();
        let base = d.join(FOLDER).join("agents");
        for (dir, rec) in [
            ("canvas_garage", "handler_module: canvas.tools\n"),
            ("tree", "handler_module: agents.tools\n"),
            ("c1", "handler_module: exec_bridge.tools\n"),
            (
                "canvas_garage/agents/g1",
                "handler_module: exec_bridge.tools\n",
            ),
        ] {
            std::fs::create_dir_all(base.join(dir)).unwrap();
            std::fs::write(base.join(dir).join("agent.yaml"), rec).unwrap();
        }
        assert_eq!(members(&d, CANVAS), vec!["c1".to_string()]);
        assert_eq!(members(&d, "canvas_garage"), vec!["g1".to_string()]);
        assert!(members(&d, "other").is_empty());
        let _ = std::fs::remove_dir_all(d);
    }

    #[tokio::test]
    async fn waits_return_on_the_hit_and_give_up_at_the_deadline() {
        let mut n = 0;
        let d = oslayer::mkdtemp("e2e-unit-wait-").unwrap();
        assert!(
            wait_for(
                &d,
                || {
                    n += 1;
                    n >= 2
                },
                5.0
            )
            .await
        );
        assert!(!wait_for(&d, || false, 0.3).await);
        let _ = std::fs::remove_dir_all(d);
    }
}
