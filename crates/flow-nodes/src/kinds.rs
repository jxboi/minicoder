//! Kinds other crates refer to by name. The catalog test checks that each
//! one exists.

pub const MANUAL: &str = "trigger.manual";
pub const SCHEDULE: &str = "trigger.schedule";
pub const WEBHOOK: &str = "trigger.webhook";
pub const FILE_WATCH: &str = "trigger.file_watch";
pub const AGENT: &str = "ai.agent";
pub const LOOP: &str = "logic.loop";
pub const CALL_WORKFLOW: &str = "logic.call_workflow";
pub const DISPLAY: &str = "output.display";

/// Every constant above.
pub const ALL: &[&str] = &[
    MANUAL,
    SCHEDULE,
    WEBHOOK,
    FILE_WATCH,
    AGENT,
    LOOP,
    CALL_WORKFLOW,
    DISPLAY,
];
