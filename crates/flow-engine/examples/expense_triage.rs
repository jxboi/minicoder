//! Expense Triage is an offline smoke test for the M5 copilot.
//!
//! ```sh
//! cargo run -p flow-engine --example expense_triage -- --amount 499
//! cargo run -p flow-engine --example expense_triage -- --save
//! ```
//!
//! Reopen Minicoder after `--save`, then open Expense Triage and ask the
//! copilot to change the review threshold from 500 to 501. Check that the
//! proposal edits the condition and that only the 500 case changes in Preview
//! when running 499, 500, and 501.

#[expect(
    dead_code,
    reason = "The shared helpers include live AI provider setup"
)]
mod common;

use common::{Args, edge, node, run, save_to_app};
use flow_ai::Ai;
use flow_core::Workflow;
use serde_json::json;

fn workflow(amount: f64) -> Workflow {
    Workflow {
        id: "expense-triage".into(),
        name: "Expense Triage".into(),
        frames: Vec::new(),
        nodes: vec![
            node(
                "expense",
                "trigger.manual",
                "Expense amount",
                (48.0, 168.0),
                json!({ "fields": [{ "name": "amount", "type": "number", "value": amount.to_string() }] }),
            ),
            node(
                "threshold",
                "logic.if",
                "Review threshold",
                (304.0, 168.0),
                json!({ "condition": "{{ input.amount >= 500 }}" }),
            ),
            node(
                "review",
                "output.display",
                "Needs review",
                (560.0, 80.0),
                json!({ "title": "Needs review", "format": "auto" }),
            ),
            node(
                "approve",
                "output.display",
                "Auto-approved",
                (560.0, 256.0),
                json!({ "title": "Auto-approved", "format": "auto" }),
            ),
        ],
        edges: vec![
            edge("expense", "out", "threshold"),
            edge("threshold", "true", "review"),
            edge("threshold", "false", "approve"),
        ],
    }
}

#[tokio::main]
async fn main() {
    let args = Args::parse();
    let amount = args
        .value("--amount")
        .unwrap_or("500")
        .parse::<f64>()
        .ok()
        .filter(|amount| amount.is_finite())
        .expect("--amount must be a finite number");
    let wf = workflow(amount);
    if args.flag("--save") {
        save_to_app(&wf);
    }
    run(&wf, Ai::offline(), &["approve", "review"]).await;
}
