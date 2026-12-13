//! Turning workflows' schedule, webhook and file triggers on and off. The
//! on/off switch is saved per workflow, so whichever adapter starts next
//! (the desktop app or `minicoder-cli serve`) turns the same ones back on.
//!
//! These are the editor's ("legacy") triggers. Once a workflow is
//! published, the background runner owns its triggers instead
//! ([`crate::routines`]): the switch is left as it was, but this hub no
//! longer admits its events ([`guard`]) or turns it on.

use std::sync::Arc;

use flow_core::Workflow;
use flow_trigger::{TriggerHub, WorkflowTriggers};

use crate::{AppResult, Db};

/// Why the editor's hub doesn't run a published workflow.
pub const PUBLISHED: &str = "Published: the background runner runs this workflow's triggers now";

/// Makes `hub` check the database before each trigger event becomes a run,
/// and refuse events of published workflows. The check reads what's saved,
/// so it holds even when another process published the workflow while
/// this hub still has its triggers on. [`crate::AppServices::build`]
/// installs it on the hub it builds.
pub fn guard(db: &Db, hub: &TriggerHub) {
    let db = db.clone();
    hub.set_admission(Arc::new(move |workflow_id| {
        match db.with(|s| s.is_published(workflow_id)) {
            Ok(true) => Some(PUBLISHED.into()),
            Ok(false) => None,
            Err(e) => {
                eprintln!("couldn't check whether {workflow_id} is published: {e}");
                None
            }
        }
    }));
}

/// Turns a workflow's triggers on and saves the switch. Fails if it can't
/// run or has no schedule, webhook or file trigger.
pub async fn enable(db: &Db, hub: &TriggerHub, workflow_id: &str) -> AppResult<WorkflowTriggers> {
    let id = workflow_id.to_string();
    let (workflow, history, published) = db
        .call(move |s| Ok((s.load(&id)?, s.list_runs(&id)?, s.is_published(&id)?)))
        .await?;
    if published {
        return Err(PUBLISHED.into());
    }
    let wf = workflow.clone();
    let problems = db
        .call(move |s| Ok(crate::mini_apps::check_workflow(s, &wf)))
        .await?;
    if !problems.is_empty() {
        return Err(problems.join("\n"));
    }
    let status = hub
        .enable(workflow, &history)
        .await
        .map_err(|e| e.to_string())?;
    let id = workflow_id.to_string();
    db.call(move |s| s.set_triggers_enabled(&id, true)).await?;
    crate::mini_apps::dispatch(db, hub).await;
    Ok(status)
}

/// Turns a workflow's triggers off and saves the switch.
pub async fn disable(db: &Db, hub: &TriggerHub, workflow_id: &str) -> AppResult<WorkflowTriggers> {
    let status = hub.disable(workflow_id).await;
    let id = workflow_id.to_string();
    db.call(move |s| s.set_triggers_enabled(&id, false)).await?;
    Ok(status)
}

/// Turns on the triggers of every workflow whose switch was left on,
/// except published ones (the background runner runs those). Returns each
/// workflow's id with its status, or why it couldn't start; one failing
/// workflow doesn't stop the others.
pub async fn restore(db: &Db, hub: &TriggerHub) -> Vec<(String, AppResult<WorkflowTriggers>)> {
    let ids = db
        .call(|s| {
            let mut ids = s.triggers_enabled()?;
            let published: Vec<String> = s
                .published_all()?
                .into_iter()
                .map(|p| p.workflow_id)
                .collect();
            ids.retain(|id| !published.contains(id));
            Ok(ids)
        })
        .await
        .unwrap_or_default();
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let key = id.clone();
        let result = match db
            .call(move |s| Ok((s.load(&key)?, s.list_runs(&key)?)))
            .await
        {
            Ok((wf, history)) => hub.enable(wf, &history).await.map_err(|e| e.to_string()),
            Err(e) => Err(e),
        };
        out.push((id, result));
    }
    // Records added while no process was starting their runs, or whose
    // start a stopped process had claimed, start now.
    let _ = db.call(|s| s.recover_starts()).await;
    crate::mini_apps::dispatch(db, hub).await;
    out
}

/// Saves an edited workflow (its draft: a published revision is never
/// touched). If its triggers are on they pick up the edit, and the switch
/// is saved off if its last trigger node is gone.
pub async fn save_workflow(db: &Db, hub: &TriggerHub, workflow: Workflow) -> AppResult<()> {
    let saved = workflow.clone();
    db.call(move |s| s.save(&saved)).await?;
    refresh_saved(db, hub, &workflow).await
}

pub async fn refresh_saved(db: &Db, hub: &TriggerHub, workflow: &Workflow) -> AppResult<()> {
    if hub.status(&workflow.id).enabled {
        hub.update(workflow).await;
        if !hub.status(&workflow.id).enabled {
            let id = workflow.id.clone();
            db.call(move |s| s.set_triggers_enabled(&id, false)).await?;
        }
    }
    Ok(())
}

/// Deletes a workflow, turning its triggers off first.
pub async fn delete_workflow(db: &Db, hub: &TriggerHub, id: &str) -> AppResult<()> {
    hub.disable(id).await;
    let id = id.to_string();
    db.call(move |s| s.delete(&id)).await
}
