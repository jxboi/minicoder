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
pub const MINI_APP: &str = "trigger.mini_app";
pub const MINI_APP_ADD: &str = "output.mini_app_add";
pub const MINI_APP_EMAIL: &str = "output.mini_app_email";
pub const EVENT_AVAILABILITY: &str = "data.event_availability";
pub const MINI_APP_FIND: &str = "data.mini_app_find";
pub const LIST_CHANGED: &str = "trigger.list_changed";
pub const LIST_ADD: &str = "output.list_add";
pub const LIST_REMOVE: &str = "output.list_remove";
pub const LIST_CHECK: &str = "data.list_check";
pub const LIST_MEMBERS: &str = "data.list_members";
pub const LIST_EMAIL: &str = "output.list_email";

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
    MINI_APP,
    MINI_APP_ADD,
    MINI_APP_EMAIL,
    EVENT_AVAILABILITY,
    MINI_APP_FIND,
    LIST_CHANGED,
    LIST_ADD,
    LIST_REMOVE,
    LIST_CHECK,
    LIST_MEMBERS,
    LIST_EMAIL,
];
