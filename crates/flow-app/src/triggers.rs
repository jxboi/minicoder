//! Turning workflows' schedule, webhook and file triggers on and off. The
//! on/off switch is saved per workflow, so whichever adapter starts next
//! (the desktop app or `minicoder-cli serve`) turns the same ones back on.

use flow_core::Workflow;
use flow_trigger::{TriggerHub, WorkflowTriggers};

use crate::{AppResult, Db};

/// Turns a workflow's triggers on and saves the switch. Fails if it can't
/// run or has no schedule, webhook or file trigger.
pub async fn enable(db: &Db, hub: &TriggerHub, workflow_id: &str) -> AppResult<WorkflowTriggers> {
    let id = workflow_id.to_string();
    let (workflow, history) = db
        .call(move |s| Ok((s.load(&id)?, s.list_runs(&id)?)))
        .await?;
    let status = hub
        .enable(workflow, &history)
        .await
        .map_err(|e| e.to_string())?;
    let id = workflow_id.to_string();
    db.call(move |s| s.set_triggers_enabled(&id, true)).await?;
    Ok(status)
}

/// Turns a workflow's triggers off and saves the switch.
pub async fn disable(db: &Db, hub: &TriggerHub, workflow_id: &str) -> AppResult<WorkflowTriggers> {
    let status = hub.disable(workflow_id).await;
    let id = workflow_id.to_string();
    db.call(move |s| s.set_triggers_enabled(&id, false)).await?;
    Ok(status)
}

/// Turns on the triggers of every workflow whose switch was left on.
/// Returns each workflow's id with its status, or why it couldn't start;
/// one failing workflow doesn't stop the others.
pub async fn restore(db: &Db, hub: &TriggerHub) -> Vec<(String, AppResult<WorkflowTriggers>)> {
    let ids = db.call(|s| s.triggers_enabled()).await.unwrap_or_default();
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
    out
}

/// Saves an edited workflow. If its triggers are on they pick up the edit,
/// and the switch is saved off if its last trigger node is gone.
pub async fn save_workflow(db: &Db, hub: &TriggerHub, workflow: Workflow) -> AppResult<()> {
    let saved = workflow.clone();
    db.call(move |s| s.save(&saved)).await?;
    if hub.status(&workflow.id).enabled {
        hub.update(&workflow).await;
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
