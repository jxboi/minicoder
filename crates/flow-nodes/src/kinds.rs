//! Kinds other crates refer to by name. The catalog test checks that each
//! one exists.

pub const MANUAL: &str = "trigger.manual";
pub const SCHEDULE: &str = "trigger.schedule";
pub const WEBHOOK: &str = "trigger.webhook";
pub const FILE_WATCH: &str = "trigger.file_watch";
pub const FORM: &str = "trigger.form";
pub const AGENT: &str = "ai.agent";
pub const LOOP: &str = "logic.loop";
pub const CALL_WORKFLOW: &str = "logic.call_workflow";
pub const DISPLAY: &str = "output.display";
pub const APPROVE: &str = "logic.approve";
pub const WAIT_FOR_WEBHOOK: &str = "logic.wait_for_webhook";
pub const ASK: &str = "logic.ask";

/// Every constant above.
pub const ALL: &[&str] = &[
    MANUAL,
    SCHEDULE,
    WEBHOOK,
    FILE_WATCH,
    FORM,
    AGENT,
    LOOP,
    CALL_WORKFLOW,
    DISPLAY,
    APPROVE,
    WAIT_FOR_WEBHOOK,
    ASK,
];
