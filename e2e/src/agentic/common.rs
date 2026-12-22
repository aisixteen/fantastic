//! WHAT EVERY AGENTIC AND CODING PROBE STARTS WITH: the kernel spec, a kernel in a throwaway
//! tree (the ONE [`Rig`]), and the one way a fixture agent is created.
//!
//! The kernel runs in a throwaway dir (its working directory: the file bridges root at `.`,
//! an exec bridge's `cwd` is the same dir), so a probe writes its fixture there and reads
//! the result back off the disk. The tree is [`Rig::work`] and a probe joins its relative
//! names to it.

use crate::ai::backends::Backend;
use crate::ai::connect::{connect, human, human_line, ConnectOpts, Connected, HumanOpts};
use crate::ai::drive::{drive, DriveOpts};
use crate::ai::memstore;
use crate::ai::proxy::Limits;
use crate::ai::wire::{self, HOME};
use crate::host::{ensure_runtime, runtime, Faces, HostKernel, KernelSpec};
use crate::probe::Ctx;
use crate::value::truthy;
use crate::verdict::Outcome;
use crate::{oslayer, Result};
use serde_json::{json, Map, Value};
use std::path::PathBuf;

/// The runtime under test and the staged kernel that runs it.
#[derive(Debug, Clone)]
pub struct Env {
    /// The repo root.
    pub repo: PathBuf,
    /// The runtime name (`rust`).
    pub rt: String,
    /// How to start the kernel.
    pub spec: KernelSpec,
}

impl Env {
    /// The env of a probe's ctx: the runtime named by `RUNTIME`, its kernel staged.
    ///
    /// # Errors
    /// An unnamed runtime or a failed staging.
    pub fn of(ctx: &Ctx) -> Result<Self> {
        let rt = runtime(&ctx.runtime)?;
        let spec = ensure_runtime(&ctx.repo, &rt)?;
        Ok(Self {
            repo: ctx.repo.clone(),
            rt,
            spec,
        })
    }

    /// A kernel booted in a fresh throwaway tree named `<rt>_<prefix>…`.
    ///
    /// # Errors
    /// A tree that cannot be made or a kernel that does not serve.
    pub async fn rig(&self, prefix: &str, faces: Faces) -> Result<Rig> {
        let work = oslayer::mkdtemp(&format!("{}_{prefix}", self.rt))?;
        // THE KERNEL'S SEND CEILING (`SEND_TIMEOUT`, seconds, from the test's env): the root
        // record's `send_timeout` field, written before boot (`rest` holds no `update` there)
        if let Ok(v) = std::env::var("SEND_TIMEOUT") {
            let secs: f64 = v
                .trim()
                .parse()
                .map_err(|e| format!("SEND_TIMEOUT is not a number: {e}"))?;
            std::fs::create_dir_all(work.join(".fantastic"))?;
            std::fs::write(
                work.join(".fantastic/agent.yaml"),
                serde_yaml::to_string(
                    &json!({"id": self.spec.root_id, "handler_module": "kernel_state.tools", "send_timeout": secs, "daemon": true}),
                )?,
            )?;
        }
        match HostKernel::boot_with(&self.spec, &work, faces.clone()).await {
            Ok(k) => Ok(Rig {
                k,
                work,
                spec: self.spec.clone(),
                faces,
                placeholder: std::sync::atomic::AtomicI64::new(PLACEHOLDER_BASE),
            }),
            Err(e) => {
                crate::system_blocks::keep(&work);
                let _ = std::fs::remove_dir_all(&work);
                Err(e)
            }
        }
    }
}

/// [`Faces`] naming the ids OUTSIDE `rest`'s tree the legs call (`reach`).
#[must_use]
pub fn reach(ids: &[&str]) -> Faces {
    Faces {
        reach: ids.iter().map(|s| (*s).to_string()).collect(),
        ..Faces::default()
    }
}

/// `create_agent` under `rest` (the test's world) — the fixture's one way to make an agent.
/// `fields` carries `id`, `handler_module` and the rest; a `parent_id` of its own wins.
///
/// # Errors
/// A refusal: a probe error, no verdict.
pub async fn make(k: &HostKernel, fields: Value) -> Result<Value> {
    let mut payload = json!({"type": "create_agent", "parent_id": HOME});
    if let (Some(p), Some(f)) = (payload.as_object_mut(), fields.as_object()) {
        p.extend(f.clone());
    }
    let id = payload["id"].as_str().unwrap_or("?").to_string();
    let r = wire::send(k, &k.root_id, payload).await?;
    if r.get("error").is_some_and(truthy) {
        return Err(format!("create {id}: {r}").into());
    }
    Ok(r)
}

/// A file agent (`file_bridge.tools`) `id` rooted at `root` (relative to the tree), allowing `.`.
///
/// # Errors
/// As [`make`].
pub async fn file_agent(
    k: &HostKernel,
    id: &str,
    root: &str,
    description: Option<&str>,
) -> Result<Value> {
    let mut f =
        json!({"id": id, "handler_module": "file_bridge.tools", "allow": ["."], "root": root});
    if let Some(d) = description {
        f["description"] = json!(d);
    }
    make(k, f).await
}

/// A spawned kernel and the dir it runs in.
pub struct Rig {
    /// The kernel.
    pub k: HostKernel,
    /// Its working directory: where the exercise lives.
    pub work: PathBuf,
    spec: KernelSpec,
    faces: Faces,
    placeholder: std::sync::atomic::AtomicI64,
}

/// What [`Rig::solo`] takes: one AI, one task, from the human.
pub struct Solo<'a> {
    /// The AI's own `can` lines (`user` and the organs it needs).
    pub can: Map<String, Value>,
    /// Extra record fields (`file_bridge_id`, a window, a strategy).
    pub record: Map<String, Value>,
    /// The task.
    pub task: &'a str,
    /// The client the conversation is for.
    pub client: &'a str,
}

impl Rig {
    /// Boot a kernel in a fresh dir named `<runtime>_<prefix>…`; `reach` is the ids
    /// outside `rest`'s tree its legs call.
    ///
    /// # Errors
    /// An unnamed runtime, a failed staging, a kernel that does not serve.
    pub async fn open(ctx: &Ctx, prefix: &str, reach: &[&str]) -> Result<Self> {
        Env::of(ctx)?.rig(prefix, self::reach(reach)).await
    }

    /// Stop the kernel and remove its tree.
    pub async fn close(mut self) {
        memstore::keep(&self.k, &self.work).await;
        self.k.close().await;
        crate::system_blocks::keep(&self.work);
        let _ = std::fs::remove_dir_all(&self.work);
    }

    /// Stop the kernel, drop the dir, and hand `out` back (the probe's `finally`).
    ///
    /// # Errors
    /// What `out` carried.
    pub async fn finish(mut self, out: Result<Outcome>) -> Result<Outcome> {
        memstore::keep(&self.k, &self.work).await;
        self.k.close().await;
        crate::system_blocks::keep(&self.work);
        let _ = std::fs::remove_dir_all(&self.work);
        out
    }

    /// A path in the run dir.
    #[must_use]
    pub fn path(&self, rel: &str) -> PathBuf {
        self.work.join(rel)
    }

    /// The run dir as the string an exec bridge's `cwd` takes.
    #[must_use]
    pub fn cwd(&self) -> String {
        self.work.display().to_string()
    }

    /// Write `text` to `rel` in the run dir (its parents made).
    ///
    /// # Errors
    /// A failed write.
    pub fn write(&self, rel: &str, text: &str) -> Result<()> {
        let p = self.path(rel);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(p, text)?;
        Ok(())
    }

    /// The text of `rel`, `None` when there is no such file.
    #[must_use]
    pub fn read(&self, rel: &str) -> Option<String> {
        std::fs::read_to_string(self.path(rel)).ok()
    }

    /// One call to `target`, the refusal's body kept.
    ///
    /// # Errors
    /// A transport failure.
    pub async fn call(&self, target: &str, payload: Value) -> Result<Value> {
        wire::send(&self.k, target, payload).await
    }

    /// `create_agent` with `payload`'s fields as `rest`; a refusal is an error.
    ///
    /// # Errors
    /// The refusal, or a transport failure.
    pub async fn create(&self, payload: Value) -> Result<Value> {
        make(&self.k, payload).await
    }

    /// A `file_bridge.tools` agent `id` under `parent` (the leg when none), rooted at
    /// `root`, allowing `.`.
    ///
    /// # Errors
    /// As [`Rig::create`].
    pub async fn file_agent(&self, id: &str, root: &str, parent: Option<&str>) -> Result<Value> {
        self.create(json!({"parent_id": parent.unwrap_or(HOME), "id": id,
                           "handler_module": "file_bridge.tools", "allow": ["."], "root": root}))
            .await
    }

    /// An `exec_bridge.tools` agent `id` under `parent` (the leg when none), running in
    /// the run dir, allowed `allowed`, described as `description`.
    ///
    /// # Errors
    /// As [`Rig::create`].
    pub async fn exec_agent(
        &self,
        id: &str,
        cwd: &str,
        allowed: &[String],
        description: &str,
        parent: Option<&str>,
    ) -> Result<Value> {
        self.create(json!({"parent_id": parent.unwrap_or(HOME), "id": id, "handler_module": "exec_bridge.tools",
                           "cwd": cwd, "inherit_env": ["PATH", "HOME"], "allowed": allowed,
                           "description": description}))
            .await
    }

    /// A placeholder id for a row about to be planted (the wire cannot mint a real one).
    pub fn mint_id(&self) -> i64 {
        self.placeholder
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1
    }

    /// THE ONE-TASK RUN every organ probe makes: the human (its line on the AI once the
    /// AI exists), the AI, the task sent FROM the human, the chain driven to its end.
    /// Returns the AI (closed) and what the model said.
    ///
    /// # Errors
    /// A refused create or a transport failure.
    pub async fn solo(&self, bk: &Backend, s: Solo<'_>) -> Result<(Connected, String)> {
        human(
            &self.k,
            HumanOpts {
                ai: Vec::new(),
                ..HumanOpts::default()
            },
        )
        .await?;
        let mut conn = connect(
            &self.k,
            bk,
            ConnectOpts {
                can: s.can,
                limits: Some(Limits::from_env()?),
                record: s.record,
                ..ConnectOpts::default()
            },
        )
        .await?;
        human_line(&self.k, &conn.id, None).await?;
        drive(
            &self.k,
            &mut conn,
            s.task,
            DriveOpts {
                client_id: s.client,
                via: Some("user"),
            },
        )
        .await?;
        let said = conn.text();
        conn.close();
        Ok((conn, said))
    }

    /// STOP this kernel and START A NEW ONE on the same dir — the records on disk and
    /// the memory store's tables carried across. A `ram_store` dies with its process, so
    /// the tables are dumped BEFORE the stop and injected before the new kernel's first
    /// pass reads anything. The stop is the operator's SIGTERM (a graceful shutdown);
    /// returns its exit code, which the probe scores (a probe that does not care ignores it).
    ///
    /// # Errors
    /// A dump or inject that is refused, a stop that does not end, a kernel that does not serve.
    pub async fn restart(&mut self) -> Result<i32> {
        let tables = memstore::dump(&self.k).await?;
        let rc = self.k.stop().await?;
        self.k.close().await;
        let k2 = HostKernel::boot_with(&self.spec, &self.work, self.faces.clone()).await?;
        self.k = k2;
        memstore::inject(&self.k, tables).await?;
        Ok(rc)
    }
}

/// Placeholder ids start here — far above anything the kernel's counter reaches in a
/// test, so a remap tells a placeholder from a real id by value alone.
pub const PLACEHOLDER_BASE: i64 = 1_000_000_000;

/// A map from `(key, value)` pairs.
#[must_use]
pub fn map(pairs: &[(&str, Value)]) -> Map<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), v.clone()))
        .collect()
}
