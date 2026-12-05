//! **Flag when…** rules for **Read Notion database**
//! (docs/NOTION-CONNECTOR-PLAN.md, Phase 3).
//!
//! A catch-up ([`super::sync`]) says what changed; rules pick out the few
//! pages worth a look. They read page properties only, by property id:
//! never page text, and no model.
//!
//! - **becomes**: a status or select property *becomes* one of the chosen
//!   values: it changed to one of them, or a new page arrived with one. The
//!   first sync is the baseline: pages already at a value didn't become it,
//!   so none is raised.
//! - **new**: the page is new since the last run. The first sync is the
//!   baseline, so every page in it is new and none is raised as new.
//! - **due**: a date property is *due within N days*: from today to N days
//!   ahead, both ends included. It's raised when the page enters that span:
//!   when it's first seen in it, when its date moves into it, or when the
//!   days pass. A page that stays in it isn't raised again until its date
//!   changes and still falls in it.
//!
//! Each raise carries `at`, when it happened: the page's last edit for an
//! edit, the run's time for days passing. The Inbox reopens a reviewed item
//! only for a raise after the one the person reviewed, so a rerun, or an
//! edit that matches no rule (a body-only edit), leaves it closed.
//!
//! Rules are part of the published config: nothing a page holds can add,
//! change or remove one, or point one at another property.

use std::collections::BTreeMap;

use chrono::{DateTime, Local, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::sync::{self, Applied, Kind, Prop, Seen, Snapshot, SyncState};

/// Rules a step may have at most.
pub const MAX_RULES: usize = 10;
/// The longest "due within" span, in days.
pub const MAX_DAYS: i64 = 365;
/// Values a **becomes** rule may list at most.
const MAX_VALUES: usize = 20;

/// One **Flag when…** rule, as the config holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "when", rename_all = "camelCase")]
pub enum Rule {
    /// A status or select property becomes one of `values`.
    #[serde(rename_all = "camelCase")]
    Becomes {
        /// The property's id.
        property: String,
        /// Its name when the rule was made, for showing.
        #[serde(default)]
        property_name: String,
        values: Vec<String>,
    },
    /// The page is new since the last run.
    New,
    /// A date property is due within `days` days.
    #[serde(rename_all = "camelCase")]
    Due {
        property: String,
        #[serde(default)]
        property_name: String,
        days: i64,
    },
}

impl Rule {
    fn property(&self) -> Option<&str> {
        match self {
            Self::Becomes { property, .. } | Self::Due { property, .. } => Some(property),
            Self::New => None,
        }
    }

    /// The rule in a phrase, as the node and Inbox show it.
    pub fn text(&self, schema: &BTreeMap<String, Prop>) -> String {
        let name = |id: &str, fallback: &str| {
            schema
                .get(id)
                .map(|p| p.name.clone())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| fallback.to_string())
        };
        match self {
            Self::Becomes {
                property,
                property_name,
                values,
            } => format!(
                "{} becomes {}",
                name(property, property_name),
                values.join(" or ")
            ),
            Self::New => "page is new".into(),
            Self::Due {
                property,
                property_name,
                days,
            } => {
                let name = name(property, property_name);
                let plural = if *days == 1 { "" } else { "s" };
                // "Due within 3 days", "Deadline is due within 3 days".
                if name.to_lowercase().contains("due") {
                    format!("{name} within {days} day{plural}")
                } else {
                    format!("{name} is due within {days} day{plural}")
                }
            }
        }
    }
}

/// The config's rules, checked. Rules are fixed when the routine is
/// published: none may be a template.
pub fn parse(config: &Value) -> Result<Vec<Rule>, String> {
    let Some(list) = config.get("rules").filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    let rules: Vec<Rule> = serde_json::from_value(list.clone())
        .map_err(|e| format!("a Flag when… rule isn't valid: {e}"))?;
    if rules.len() > MAX_RULES {
        return Err(format!("use at most {MAX_RULES} Flag when… rules"));
    }
    let templated = |s: &str| s.contains("{{") || s.contains("{%");
    for r in &rules {
        if let Some(p) = r.property() {
            if p.trim().is_empty() {
                return Err("choose the property each Flag when… rule reads".into());
            }
            if templated(p) || p.len() > 200 {
                return Err(
                    "a Flag when… rule's property is fixed when the routine is published; it can't be a template"
                        .into(),
                );
            }
        }
        match r {
            Rule::Becomes { values, .. } => {
                if values.iter().all(|v| v.trim().is_empty()) {
                    return Err("choose at least one value for each “becomes” rule".into());
                }
                if values.len() > MAX_VALUES || values.iter().any(|v| templated(v)) {
                    return Err(format!(
                        "a “becomes” rule takes up to {MAX_VALUES} fixed values, not templates"
                    ));
                }
            }
            Rule::Due { days, .. } if !(0..=MAX_DAYS).contains(days) => {
                return Err(format!("“due within” takes 0 to {MAX_DAYS} days"));
            }
            _ => {}
        }
    }
    Ok(rules)
}

/// What raised a page: the rule, the property it read, and its old and
/// new values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Raise {
    /// `becomes`, `new` or `due`.
    pub rule: String,
    /// The rule in a phrase: "Status becomes Urgent".
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub property_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub property: Option<String>,
    /// The value before (null when there was none to compare with).
    pub old: Value,
    pub new: Value,
    /// When it happened: the page's last edit, or the run's time when days
    /// passing brought a date into the span.
    pub at: String,
}

/// A page some rule raised.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Flagged {
    pub id: String,
    pub title: String,
    pub url: Option<String>,
    pub last_edited: String,
    pub raised: Vec<Raise>,
}

/// A rule that couldn't be checked this run, and why.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Skipped {
    pub rule: String,
    pub reason: String,
}

/// The value as text, for comparing with a rule's values.
fn as_text(v: &Value) -> Option<&str> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty())
}

/// The day a date property's value starts on: `2026-12-07`, a date and
/// time (on this computer's calendar), or a range's start.
pub fn due_day(v: &Value) -> Option<NaiveDate> {
    let text = as_text(v)?;
    let start = text.split(" → ").next()?.trim();
    if let Ok(d) = NaiveDate::parse_from_str(start, "%Y-%m-%d") {
        return Some(d);
    }
    DateTime::parse_from_rfc3339(start)
        .ok()
        .map(|t| t.with_timezone(&Local).date_naive())
}

/// Whether `day` is due within `days` of `today`: today up to `days` ahead.
pub fn due_within(day: NaiveDate, today: NaiveDate, days: i64) -> bool {
    let left = (day - today).num_days();
    (0..=days).contains(&left)
}

fn day_text(day: NaiveDate, today: NaiveDate) -> String {
    let left = (day - today).num_days();
    let when = match left {
        0 => "today".to_string(),
        1 => "tomorrow".to_string(),
        n => format!("in {n} days"),
    };
    format!("{} ({when})", day.format("%b %-d"))
}

/// A page as the rules see it.
struct Page<'a> {
    id: &'a str,
    title: &'a str,
    url: Option<&'a str>,
    edited: &'a str,
}

impl<'a> From<&'a Seen> for Page<'a> {
    fn from(s: &'a Seen) -> Self {
        Self {
            id: &s.id,
            title: &s.title,
            url: s.url.as_deref(),
            edited: &s.edited_text,
        }
    }
}

/// Checks `rules` against what a catch-up found. `previous` is the state
/// the run compared with, `now` the run's time. Pages come out latest
/// edited first, each once with every rule that raised it.
pub fn check(
    rules: &[Rule],
    kind: Kind,
    previous: Option<&SyncState>,
    applied: &Applied,
    now: DateTime<Utc>,
) -> (Vec<Flagged>, Vec<Skipped>) {
    let today = now.with_timezone(&Local).date_naive();
    let schema = &applied.next.schema;
    let mut skipped = Vec::new();
    let mut raised: BTreeMap<String, Flagged> = BTreeMap::new();
    let mut raise = |p: Page, r: Raise| {
        raised
            .entry(p.id.to_string())
            .or_insert_with(|| Flagged {
                id: p.id.to_string(),
                title: p.title.to_string(),
                url: p.url.map(str::to_string),
                last_edited: p.edited.to_string(),
                raised: Vec::new(),
            })
            .raised
            .push(r);
    };
    for rule in rules {
        let text = rule.text(schema);
        // A rule's property must still be in the database, with a type it
        // can read.
        if let Some(id) = rule.property() {
            let fits = |ty: &str| match rule {
                Rule::Becomes { .. } => matches!(ty, "status" | "select"),
                _ => ty == "date",
            };
            match schema.get(id) {
                None => {
                    skipped.push(Skipped {
                        rule: text,
                        reason: "its property is no longer in the database".into(),
                    });
                    continue;
                }
                Some(p) if !fits(&p.ty) => {
                    skipped.push(Skipped {
                        rule: text,
                        reason: format!("its property is now a {}", p.ty.replace('_', " ")),
                    });
                    continue;
                }
                _ => {}
            }
        }
        let name = |id: &str| schema.get(id).map(|p| p.name.clone());
        match rule {
            Rule::New => {
                if kind == Kind::Baseline {
                    continue;
                }
                for s in &applied.new {
                    raise(
                        s.into(),
                        Raise {
                            rule: "new".into(),
                            text: text.clone(),
                            property_id: None,
                            property: None,
                            old: Value::Null,
                            new: json!(s.title),
                            at: s.edited_text.clone(),
                        },
                    );
                }
            }
            Rule::Becomes {
                property, values, ..
            } => {
                let wanted =
                    |v: &Value| as_text(v).is_some_and(|t| values.iter().any(|w| w.trim() == t));
                // Arrived with one of the values (after the baseline).
                let arrived = if kind == Kind::Baseline {
                    &[][..]
                } else {
                    &applied.new[..]
                };
                for s in arrived {
                    let Some(v) = s.props.get(property) else {
                        continue;
                    };
                    if wanted(v) {
                        raise(
                            s.into(),
                            Raise {
                                rule: "becomes".into(),
                                text: text.clone(),
                                property_id: Some(property.clone()),
                                property: name(property),
                                old: Value::Null,
                                new: sync::preview(v),
                                at: s.edited_text.clone(),
                            },
                        );
                    }
                }
                // Changed to one of them.
                for (s, changes) in &applied.changed {
                    for c in changes.iter().filter(|c| c.id == *property) {
                        if wanted(&c.new) {
                            raise(
                                s.into(),
                                Raise {
                                    rule: "becomes".into(),
                                    text: text.clone(),
                                    property_id: Some(property.clone()),
                                    property: Some(c.property.clone()),
                                    old: c.old.clone(),
                                    new: c.new.clone(),
                                    at: s.edited_text.clone(),
                                },
                            );
                        }
                    }
                }
            }
            Rule::Due { property, days, .. } => {
                let previous_day = previous
                    .and_then(|p| sync::parse_time(&p.synced_at))
                    .map(|t| t.with_timezone(&Local).date_naive());
                let changed: BTreeMap<&str, (&Seen, Option<&Value>)> = applied
                    .changed
                    .iter()
                    .map(|(s, cs)| {
                        let old = cs.iter().find(|c| c.id == *property).map(|c| &c.old);
                        (s.id.as_str(), (s, old))
                    })
                    .collect();
                let new: BTreeMap<&str, &Seen> =
                    applied.new.iter().map(|s| (s.id.as_str(), s)).collect();
                for (id, snap) in &applied.next.pages {
                    let Some((_, value)) = snap.props.get(property) else {
                        continue;
                    };
                    let Some(day) = due_day(value) else { continue };
                    if !due_within(day, today, *days) {
                        continue;
                    }
                    let edited = |s: &Seen| s.edited_text.clone();
                    // Why it enters the span now, and when that happened.
                    let (page, old, at) = if let Some(s) = new.get(id.as_str()) {
                        (Page::from(*s), Value::Null, edited(s))
                    } else if let Some((s, Some(old))) = changed.get(id.as_str()) {
                        // Its date moved, into the span.
                        let old = due_day(old).map_or_else(
                            || (*old).clone(),
                            |d| json!(d.format("%b %-d").to_string()),
                        );
                        (Page::from(*s), old, edited(s))
                    } else {
                        // Unchanged: raised only on the run the days
                        // brought it into the span.
                        let was_in = previous_day.is_none_or(|d| due_within(day, d, *days));
                        if was_in {
                            continue;
                        }
                        let old = json!(day.format("%b %-d").to_string());
                        (snapshot_page(id, snap), old, sync::time_text(now))
                    };
                    raise(
                        page,
                        Raise {
                            rule: "due".into(),
                            text: text.clone(),
                            property_id: Some(property.clone()),
                            property: name(property),
                            old,
                            new: json!(day_text(day, today)),
                            at,
                        },
                    );
                }
            }
        }
    }
    let mut out: Vec<Flagged> = raised.into_values().collect();
    out.sort_by(|a, b| {
        sync::parse_time(&b.last_edited)
            .cmp(&sync::parse_time(&a.last_edited))
            .then_with(|| a.id.cmp(&b.id))
    });
    (out, skipped)
}

fn snapshot_page<'a>(id: &'a str, s: &'a Snapshot) -> Page<'a> {
    Page {
        id,
        title: &s.title,
        url: s.url.as_deref(),
        edited: &s.edited,
    }
}

#[cfg(test)]
mod tests {
    use chrono::Duration;

    use super::*;
    use crate::nodes::notion::sync::{apply, time_text};

    fn now() -> DateTime<Utc> {
        // Noon here, so "today" doesn't depend on the test machine's zone.
        Local::now()
            .date_naive()
            .and_hms_opt(12, 0, 0)
            .unwrap()
            .and_local_timezone(Local)
            .unwrap()
            .with_timezone(&Utc)
    }

    fn at(minutes_ago: i64) -> DateTime<Utc> {
        now() - Duration::minutes(minutes_ago)
    }

    fn day(offset: i64) -> String {
        (now().with_timezone(&Local).date_naive() + Duration::days(offset))
            .format("%Y-%m-%d")
            .to_string()
    }

    fn schema() -> BTreeMap<String, Prop> {
        [
            ("title", "Name", "title"),
            ("st", "Status", "status"),
            ("du", "Due", "date"),
        ]
        .into_iter()
        .map(|(id, name, ty)| {
            (
                id.to_string(),
                Prop {
                    name: name.into(),
                    ty: ty.into(),
                },
            )
        })
        .collect()
    }

    fn seen(id: &str, status: &str, due: Option<&str>, minutes_ago: i64) -> Seen {
        let edited = at(minutes_ago);
        let mut props = BTreeMap::from([
            ("title".to_string(), json!(id.to_uppercase())),
            ("st".to_string(), json!(status)),
        ]);
        props.insert("du".into(), due.map_or(Value::Null, |d| json!(d)));
        Seen {
            id: id.into(),
            edited,
            edited_text: time_text(edited),
            title: id.to_uppercase(),
            url: Some(format!("https://www.notion.so/{id}")),
            props,
            removed: false,
            row: json!({ "id": id }),
        }
    }

    const WEEK: i64 = 60 * 24 * 7;

    /// A baseline, then one later run over `listing`, `minutes` later.
    fn run(
        rules: &[Rule],
        first: Vec<Seen>,
        listing: Vec<Seen>,
        minutes: i64,
    ) -> (Vec<Flagged>, Vec<Skipped>) {
        let base = apply(
            Kind::Baseline,
            None,
            &schema(),
            first,
            None,
            at(0),
            at(WEEK),
        );
        let later = at(0) + Duration::minutes(minutes);
        let a = apply(
            Kind::Changes,
            Some(&base.next),
            &schema(),
            listing,
            None,
            later,
            later - Duration::minutes(WEEK),
        );
        check(rules, Kind::Changes, Some(&base.next), &a, later)
    }

    fn becomes(values: &[&str]) -> Rule {
        Rule::Becomes {
            property: "st".into(),
            property_name: "Status".into(),
            values: values.iter().map(|v| v.to_string()).collect(),
        }
    }

    fn due(days: i64) -> Rule {
        Rule::Due {
            property: "du".into(),
            property_name: "Due".into(),
            days,
        }
    }

    #[test]
    fn becomes_raises_a_change_to_a_chosen_value_with_old_and_new() {
        let (flagged, skipped) = run(
            &[becomes(&["Urgent", "Blocked"])],
            vec![seen("a", "New", None, 30), seen("b", "New", None, 20)],
            vec![seen("a", "Urgent", None, 3), seen("b", "Planned", None, 2)],
            10,
        );
        assert!(skipped.is_empty());
        assert_eq!(flagged.len(), 1);
        assert_eq!(flagged[0].id, "a");
        let r = &flagged[0].raised[0];
        assert_eq!(r.rule, "becomes");
        assert_eq!(r.text, "Status becomes Urgent or Blocked");
        assert_eq!(
            (r.old.clone(), r.new.clone()),
            (json!("New"), json!("Urgent"))
        );
        assert_eq!(r.at, time_text(at(3)));
    }

    #[test]
    fn a_body_only_edit_or_a_rerun_raises_nothing() {
        let first = vec![seen("a", "Urgent", Some(&day(1)), 30)];
        // Body only: the edit time moves, no property does.
        let (flagged, _) = run(
            &[becomes(&["Urgent"]), due(3)],
            first.clone(),
            vec![seen("a", "Urgent", Some(&day(1)), 1)],
            5,
        );
        assert!(flagged.is_empty(), "{flagged:?}");
        let (flagged, _) = run(&[becomes(&["Urgent"]), due(3), Rule::New], first, vec![], 5);
        assert!(flagged.is_empty());
    }

    #[test]
    fn new_raises_pages_new_since_the_last_run_but_not_the_baseline() {
        let (flagged, _) = run(
            &[Rule::New],
            vec![seen("a", "New", None, 30)],
            vec![seen("c", "New", None, 1)],
            5,
        );
        assert_eq!(flagged.len(), 1);
        assert_eq!(flagged[0].id, "c");
        assert_eq!(flagged[0].raised[0].text, "page is new");
        // The baseline: every page is new, none is raised as new, and a page
        // already at a chosen value didn't become it. A due date is raised.
        let base = apply(
            Kind::Baseline,
            None,
            &schema(),
            vec![
                seen("a", "New", None, 30),
                seen("b", "Urgent", None, 20),
                seen("c", "New", Some(&day(2)), 10),
            ],
            None,
            at(0),
            at(WEEK),
        );
        let (flagged, _) = check(
            &[Rule::New, becomes(&["Urgent"]), due(2)],
            Kind::Baseline,
            None,
            &base,
            at(0),
        );
        assert_eq!(flagged.len(), 1);
        assert_eq!(flagged[0].id, "c");
        assert_eq!(flagged[0].raised[0].rule, "due");
        assert_eq!(flagged[0].raised[0].old, Value::Null);
    }

    #[test]
    fn due_within_includes_today_and_the_last_day_and_nothing_past_it() {
        let today = now().with_timezone(&Local).date_naive();
        assert!(due_within(today, today, 0));
        assert!(due_within(today + Duration::days(3), today, 3));
        assert!(!due_within(today + Duration::days(4), today, 3));
        assert!(!due_within(today - Duration::days(1), today, 3));
        assert_eq!(
            due_day(&json!("2026-12-07")),
            NaiveDate::from_ymd_opt(2026, 12, 7)
        );
        assert_eq!(
            due_day(&json!("2026-12-07 → 2026-12-09")),
            NaiveDate::from_ymd_opt(2026, 12, 7)
        );
        assert!(due_day(&json!("2026-12-07T10:00:00.000+00:00")).is_some());
        assert_eq!(due_day(&json!("soon")), None);
        // New pages: due on the last day is raised, a day later isn't.
        let (flagged, _) = run(
            &[due(3)],
            vec![],
            vec![
                seen("edge", "New", Some(&day(3)), 2),
                seen("past", "New", Some(&day(4)), 1),
            ],
            5,
        );
        let ids: Vec<&str> = flagged.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["edge"]);
        assert_eq!(flagged[0].raised[0].rule, "due");
        assert!(
            flagged[0].raised[0]
                .new
                .as_str()
                .unwrap()
                .ends_with("(in 3 days)")
        );
    }

    #[test]
    fn due_raises_once_when_a_date_moves_or_the_days_bring_it_into_the_span() {
        // Its date moves into the span: raised with the old date.
        let (flagged, _) = run(
            &[due(2)],
            vec![seen("a", "New", Some(&day(10)), 30)],
            vec![seen("a", "New", Some(&day(1)), 1)],
            5,
        );
        assert_eq!(flagged.len(), 1);
        let ten = now().with_timezone(&Local).date_naive() + Duration::days(10);
        assert_eq!(
            flagged[0].raised[0].old,
            json!(ten.format("%b %-d").to_string())
        );
        assert_eq!(flagged[0].raised[0].text, "Due within 2 days");
        // Unchanged, the days pass: raised on the first run it's in the
        // span, at the run's time, and not on the next.
        let base = apply(
            Kind::Baseline,
            None,
            &schema(),
            vec![seen("a", "New", Some(&day(3)), 30)],
            None,
            at(0),
            at(WEEK),
        );
        let tomorrow = at(0) + Duration::days(1);
        let a = apply(
            Kind::Changes,
            Some(&base.next),
            &schema(),
            vec![],
            None,
            tomorrow,
            tomorrow - Duration::minutes(WEEK),
        );
        let (flagged, _) = check(&[due(2)], Kind::Changes, Some(&base.next), &a, tomorrow);
        assert_eq!(flagged.len(), 1);
        assert_eq!(flagged[0].raised[0].at, time_text(tomorrow));
        let later = tomorrow + Duration::hours(1);
        let b = apply(
            Kind::Changes,
            Some(&a.next),
            &schema(),
            vec![],
            None,
            later,
            later - Duration::minutes(WEEK),
        );
        let (flagged, _) = check(&[due(2)], Kind::Changes, Some(&a.next), &b, later);
        assert!(flagged.is_empty());
    }

    #[test]
    fn a_page_raised_by_several_rules_shows_once_with_each() {
        let (flagged, _) = run(
            &[Rule::New, becomes(&["Urgent"]), due(5)],
            vec![],
            vec![seen("n", "Urgent", Some(&day(0)), 1)],
            5,
        );
        assert_eq!(flagged.len(), 1);
        let rules: Vec<&str> = flagged[0].raised.iter().map(|r| r.rule.as_str()).collect();
        assert_eq!(rules, ["new", "becomes", "due"]);
    }

    #[test]
    fn rules_on_a_missing_or_retyped_property_are_skipped_not_guessed() {
        let rules = [
            Rule::Becomes {
                property: "gone".into(),
                property_name: "Priority".into(),
                values: vec!["High".into()],
            },
            Rule::Due {
                property: "st".into(),
                property_name: "Status".into(),
                days: 3,
            },
        ];
        let (flagged, skipped) = run(&rules, vec![], vec![seen("a", "New", None, 1)], 5);
        assert!(flagged.is_empty());
        assert_eq!(skipped.len(), 2);
        assert_eq!(skipped[0].rule, "Priority becomes High");
        assert_eq!(skipped[1].reason, "its property is now a status");
    }

    #[test]
    fn rules_parse_and_refuse_templates() {
        let ok = json!({ "rules": [
            { "when": "becomes", "property": "st", "propertyName": "Status", "values": ["Urgent"] },
            { "when": "new" },
            { "when": "due", "property": "du", "days": 3 },
        ] });
        assert_eq!(parse(&ok).unwrap().len(), 3);
        assert_eq!(parse(&json!({})).unwrap(), vec![]);
        for bad in [
            json!({ "rules": [{ "when": "becomes", "property": "{{ input.p }}", "values": ["x"] }] }),
            json!({ "rules": [{ "when": "becomes", "property": "st", "values": ["{{ x }}"] }] }),
            json!({ "rules": [{ "when": "becomes", "property": "st", "values": [] }] }),
            json!({ "rules": [{ "when": "due", "property": "du", "days": 400 }] }),
            json!({ "rules": [{ "when": "sometimes" }] }),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
    }
}
