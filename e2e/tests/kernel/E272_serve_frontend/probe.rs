//! kernel/serve_frontend — the DECOUPLED FRONTEND: a host with no view bundle serves the real
//! sovereign frontend artifact generically through a `file_bridge`. NO MODEL.
//!
//! The artifact is `src/lib/ts/dist/js_kernel.zip` (built by `sh src/lib/ts/scripts/pack.sh`); a
//! checkout without it, or a machine without `unzip`, skips by name. Otherwise, on the packaged
//! rust kernel:
//!
//!   1. the one member we serve, `bundle.min.js`, is pulled out of the zip (no unzip of the rest)
//!      into a plain directory, and the artifact's own `readme.md` is read for its
//!      `# expected: <sha256>` integrity line;
//!   2. a `file_bridge` rooted at that directory is created and `web` serves
//!      `/js_kernel/file/bundle.min.js` through it: HTTP 200;
//!   3. the delivered bytes hash to the artifact's own digest (no corruption end to end), and to
//!      the locally pulled bytes (no local I/O corruption).

use fantastic_e2e::host::{ensure_runtime, runtime, Faces, HostKernel};
use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{http, oslayer, Result};
use regex::Regex;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::Duration;

pub const PROBE: Probe = Probe { id: "serve_frontend", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

const ZIP: &str = "src/lib/ts/dist/js_kernel.zip";
const MEMBER: &str = "bundle.min.js";

/// One member of the zip, straight to stdout (`unzip -p`): never a full unzip.
fn pull(unzip: &Path, zip: &Path, member: &str) -> Result<Vec<u8>> {
    let out = std::process::Command::new(unzip).arg("-p").arg(zip).arg(member).output()?;
    if !out.status.success() {
        return Err(format!("unzip -p {member}: {}", String::from_utf8_lossy(&out.stderr)).into());
    }
    Ok(out.stdout)
}

fn hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let zip = ctx.repo.join(ZIP);
    if !zip.is_file() {
        return Ok(Outcome::Skip(format!("the frontend artifact is not built: {ZIP} (sh src/lib/ts/scripts/pack.sh)")));
    }
    let Some(unzip) = oslayer::which("unzip") else {
        return Ok(Outcome::Skip("no `unzip` on the PATH to pull a member out of the artifact".into()));
    };
    let name = runtime(&ctx.runtime)?;
    let spec = ensure_runtime(&ctx.repo, &name)?;
    let work = oslayer::mkdtemp("e2e-serve-frontend-")?;
    let mut c = Checks::new();
    let r = steps(&spec, &work, &zip, &unzip, &mut c).await;
    let _ = std::fs::remove_dir_all(&work);
    r?;
    Ok(c.outcome(&ctx.runtime))
}

async fn steps(spec: &fantastic_e2e::host::KernelSpec, work: &Path, zip: &Path, unzip: &Path, c: &mut Checks) -> Result<()> {
    let served = work.join("servedir");
    std::fs::create_dir_all(&served)?;
    let bundle = pull(unzip, zip, MEMBER)?;
    std::fs::write(served.join(MEMBER), &bundle)?;
    let readme = String::from_utf8_lossy(&pull(unzip, zip, "readme.md")?).to_string();
    let sha_line = Regex::new(r"(?m)^#\s*expected:\s*([0-9a-f]{64})\s*$")?;
    let expected = sha_line.captures(&readme).map(|m| m[1].to_string());
    c.need(expected.is_some(), "the artifact's readme.md carries a `# expected: <sha256>` integrity line");
    let Some(expected) = expected else { return Ok(()) };

    let mut hk = HostKernel::boot_with(spec, work, Faces { reach: vec!["js_kernel".into()], ..Faces::default() }).await?;
    let r = async {
        // A generic file agent: no view bundle is involved, the host is view-agnostic. `web`
        // serves `/js_kernel/file/...` by calling it, on the line the seed gives it (`reach`).
        let rec = hk
            .create(json!({"parent_id": "rest", "handler_module": "file_bridge.tools", "id": "js_kernel",
                           "root": "servedir", "allow": ["."]}))
            .await?;
        c.need(rec["id"] == "js_kernel", format!("create the file agent: {}", rec.data));
        let resp = http::request(hk.port, "GET", &format!("/js_kernel/file/{MEMBER}"), &[], &[], Duration::from_secs(30)).await?;
        c.need(resp.status == 200, format!("GET /js_kernel/file/{MEMBER} answers {}", resp.status));
        let got = hex(&resp.body);
        c.need(got == expected, format!("served bundle sha {got} equals the artifact's expected {expected}"));
        c.need(got == hex(&bundle), format!("served sha {got} equals the locally pulled sha {}", hex(&bundle)));
        Ok::<(), fantastic_e2e::Error>(())
    }
    .await;
    hk.close().await;
    r
}
