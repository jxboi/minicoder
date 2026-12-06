//! What a new draft lost of what its description asked for in so many
//! words: settings that fell back to defaults, an explicit "no AI", a
//! schedule's time and time zone, and which form fields are required.
//! These are warnings for the user to check before relying on the draft,
//! unlike the harmless repairs in a draft's notes.

use flow_core::{NodeCategory, Workflow};
use serde_json::Value;

use crate::check::Catalog;

/// Warnings for `wf`, a draft of `description`, worded with node names.
/// `notes` are the repairs made to the model's reply.
pub(crate) fn draft_warnings(
    description: &str,
    wf: &Workflow,
    catalog: &Catalog,
    notes: &[String],
) -> Vec<String> {
    let name = |id: &str| flow_core::check::name_of(wf, |k| catalog.get(k), id);
    let text = description.to_lowercase();
    let mut out = Vec::new();

    for note in notes.iter().filter(|n| n.contains("default settings")) {
        if let Some(id) = node_in(note) {
            out.push(format!(
                "“{}”: its settings couldn't be read, so it starts from the defaults. Anything you asked it to show or do is missing.",
                name(id)
            ));
        }
    }

    if forbids_ai(&text) {
        let ai: Vec<String> = wf
            .nodes
            .iter()
            .filter(|n| {
                catalog
                    .get(&n.kind)
                    .is_some_and(|d| d.category == NodeCategory::Ai)
            })
            .map(|n| format!("“{}”", name(&n.id)))
            .collect();
        if !ai.is_empty() {
            out.push(format!(
                "You asked for no AI, but the draft uses {}.",
                ai.join(", ")
            ));
        }
    }

    let times = times_in(&text);
    let schedules: Vec<_> = wf
        .nodes
        .iter()
        .filter(|n| n.kind == "trigger.schedule")
        .collect();
    if !times.is_empty() {
        let asked = times
            .iter()
            .map(|&(h, m)| clock(h, m))
            .collect::<Vec<_>>()
            .join(" or ");
        if schedules.is_empty() && repeats(&text) {
            out.push(format!(
                "You asked for it to run at {asked}, but the draft has no Schedule trigger."
            ));
        }
        for s in &schedules {
            if let Some(at) = cron_time(s.config["cron"].as_str().unwrap_or(""))
                && !times.contains(&at)
            {
                out.push(format!(
                    "You asked for {asked}, but “{}” runs at {}.",
                    name(&s.id),
                    clock(at.0, at.1)
                ));
            }
        }
        if let Some((place, zones)) = zone_in(&text) {
            for s in &schedules {
                let tz = s.config["timezone"].as_str().unwrap_or("local");
                if !zones.iter().any(|z| z.eq_ignore_ascii_case(tz.trim())) {
                    let shown = if tz.trim().is_empty() || tz.eq_ignore_ascii_case("local") {
                        "this computer's time zone"
                    } else {
                        tz
                    };
                    out.push(format!(
                        "You asked for {place} time, but “{}” uses {shown}.",
                        name(&s.id)
                    ));
                }
            }
        }
    }

    for n in wf
        .nodes
        .iter()
        .filter(|n| n.kind == "trigger.form" || n.kind == "trigger.manual")
    {
        for f in n.config["fields"].as_array().into_iter().flatten() {
            let Some(asked) = requirement(&text, f) else {
                continue;
            };
            let has = f["required"].as_bool().unwrap_or(false);
            if asked != has {
                let field = field_name(f);
                out.push(if asked {
                    format!(
                        "You asked for “{field}” to be required, but “{}” leaves it optional.",
                        name(&n.id)
                    )
                } else {
                    format!(
                        "You asked for “{field}” to be optional, but “{}” requires it.",
                        name(&n.id)
                    )
                });
            }
        }
    }
    out
}

/// The node id in a note like "node `show`: …".
fn node_in(note: &str) -> Option<&str> {
    let rest = note.split_once("node `")?.1;
    Some(rest.split_once('`')?.0)
}

fn words(s: &str) -> Vec<&str> {
    s.split(|c: char| !c.is_alphanumeric() && c != '\'' && c != '’')
        .filter(|w| !w.is_empty())
        .collect()
}

/// Clauses of a description: split at sentence ends and semicolons, not
/// at the dots of "a.m.".
fn clauses(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    for (i, c) in text.char_indices() {
        let end = match c {
            ';' | '!' | '?' | '\n' => true,
            // A dot followed by a space, unless it ends "a.m." / "p.m.".
            '.' => {
                let next_space = bytes.get(i + 1).is_none_or(|b| b.is_ascii_whitespace());
                let am_pm = i >= 3 && matches!(&text[i - 3..i], "a.m" | "p.m");
                next_space && !am_pm
            }
            _ => false,
        };
        if end {
            out.push(&text[start..i]);
            start = i + c.len_utf8();
        }
    }
    out.push(&text[start..]);
    out
}

/// "No AI", "without AI", "no notifications, network calls, AI…": a
/// negation with AI after it in the same clause, and no "but"/"use" in
/// between to turn it around.
fn forbids_ai(text: &str) -> bool {
    const AI: &[&str] = &["ai", "llm", "llms", "gpt", "chatgpt", "claude"];
    clauses(text).into_iter().any(|clause| {
        let w = words(clause);
        let Some(neg) = w.iter().position(|x| {
            matches!(
                *x,
                "no" | "without" | "avoid" | "never" | "don't" | "don’t" | "dont"
            ) || *x == "not"
        }) else {
            return false;
        };
        // "don't use AI": the verb belongs to the negation.
        let after = &w[neg + 1..];
        let after = match after.first() {
            Some(&("use" | "using" | "need" | "want" | "include" | "add")) => &after[1..],
            _ => after,
        };
        after
            .iter()
            .take_while(|x| !matches!(**x, "but" | "use" | "using" | "except"))
            .any(|x| AI.contains(x))
    })
}

/// Clock times the description names: "9:30", "9:30 a.m.", "5pm", "17:45".
fn times_in(text: &str) -> Vec<(u32, u32)> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit()
            || (i > 0 && (b[i - 1].is_ascii_digit() || b[i - 1] == b':' || b[i - 1] == b'/'))
        {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < b.len() && b[j].is_ascii_digit() && j - i < 3 {
            j += 1;
        }
        let hour: u32 = text[i..j].parse().unwrap_or(99);
        let mut minute = 0;
        let mut colon = false;
        if b.get(j) == Some(&b':')
            && b.get(j + 1).is_some_and(u8::is_ascii_digit)
            && b.get(j + 2).is_some_and(u8::is_ascii_digit)
        {
            minute = text[j + 1..j + 3].parse().unwrap_or(99);
            colon = true;
            j += 3;
        }
        let rest = text[j..].trim_start();
        let half = if rest.starts_with("am") || rest.starts_with("a.m") {
            Some(false)
        } else if rest.starts_with("pm") || rest.starts_with("p.m") {
            Some(true)
        } else {
            None
        };
        let at = match half {
            Some(pm) if (1..=12).contains(&hour) => {
                Some((hour % 12 + if pm { 12 } else { 0 }, minute))
            }
            None if colon && hour < 24 => Some((hour, minute)),
            _ => None,
        };
        if let Some(at) = at.filter(|&(_, m)| m < 60)
            && !out.contains(&at)
        {
            out.push(at);
        }
        i = j.max(i + 1);
    }
    out
}

/// Words that ask for a repeating run, as opposed to a time that is only
/// mentioned.
fn repeats(text: &str) -> bool {
    words(text).iter().any(|w| {
        matches!(
            *w,
            "every"
                | "each"
                | "daily"
                | "weekday"
                | "weekdays"
                | "weekly"
                | "monthly"
                | "hourly"
                | "nightly"
                | "morning"
                | "evening"
                | "schedule"
                | "scheduled"
        )
    })
}

/// The hour and minute a cron line fires at, when both are plain numbers.
fn cron_time(cron: &str) -> Option<(u32, u32)> {
    let mut f = cron.split_whitespace();
    let (m, h) = (f.next()?, f.next()?);
    Some((h.parse().ok()?, m.parse().ok()?))
}

fn clock(h: u32, m: u32) -> String {
    let (h12, half) = match h {
        0 => (12, "AM"),
        1..=11 => (h, "AM"),
        12 => (12, "PM"),
        _ => (h - 12, "PM"),
    };
    format!("{h12}:{m:02} {half}")
}

/// A place or zone the description names, and the time zones that match it.
fn zone_in(text: &str) -> Option<(String, Vec<String>)> {
    // An IANA name written out, like "Asia/Singapore".
    for w in text.split(|c: char| c.is_whitespace() || c == ',' || c == '(' || c == ')') {
        let w = w.trim_end_matches('.');
        if let Some((area, city)) = w.split_once('/')
            && matches!(
                area,
                "africa"
                    | "america"
                    | "asia"
                    | "atlantic"
                    | "australia"
                    | "europe"
                    | "pacific"
                    | "indian"
            )
            && !city.is_empty()
        {
            return Some((w.to_string(), vec![w.to_string()]));
        }
    }
    const PLACES: &[(&str, &[&str])] = &[
        ("singapore", &["Asia/Singapore"]),
        ("tokyo", &["Asia/Tokyo"]),
        ("japan", &["Asia/Tokyo"]),
        ("hong kong", &["Asia/Hong_Kong"]),
        ("shanghai", &["Asia/Shanghai"]),
        ("beijing", &["Asia/Shanghai"]),
        ("india", &["Asia/Kolkata", "Asia/Calcutta"]),
        ("sydney", &["Australia/Sydney"]),
        ("london", &["Europe/London"]),
        ("uk", &["Europe/London"]),
        ("paris", &["Europe/Paris"]),
        ("berlin", &["Europe/Berlin"]),
        ("new york", &["America/New_York"]),
        ("eastern", &["America/New_York"]),
        ("pacific", &["America/Los_Angeles"]),
        ("los angeles", &["America/Los_Angeles"]),
        ("san francisco", &["America/Los_Angeles"]),
        ("utc", &["UTC", "Etc/UTC"]),
        ("gmt", &["UTC", "Etc/UTC", "GMT", "Europe/London"]),
    ];
    let padded = format!(" {} ", words(text).join(" "));
    PLACES
        .iter()
        .find(|(p, _)| padded.contains(&format!(" {p} ")))
        .map(|(p, zones)| {
            let place = if p.len() <= 3 {
                p.to_uppercase()
            } else {
                title_case(p)
            };
            (place, zones.iter().map(|z| z.to_string()).collect())
        })
}

fn title_case(s: &str) -> String {
    s.split(' ')
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect())
                .unwrap_or_default()
        })
        .collect::<Vec<String>>()
        .join(" ")
}

fn field_name(f: &Value) -> String {
    f["label"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| f["name"].as_str())
        .unwrap_or("field")
        .to_string()
}

/// Whether the description asks for this form field to be required
/// (`Some(true)`) or optional (`Some(false)`): a clause that names the
/// field and says one of the two, not both.
fn requirement(text: &str, f: &Value) -> Option<bool> {
    let names: Vec<String> = [f["label"].as_str(), f["name"].as_str()]
        .into_iter()
        .flatten()
        .map(|s| s.trim().to_lowercase().replace('_', " "))
        .filter(|s| !s.is_empty())
        .collect();
    let mut found = None;
    // Commas split "name and email required, message optional".
    for clause in clauses(text).iter().flat_map(|c| c.split(',')) {
        let padded = format!(" {} ", words(clause).join(" "));
        if !names.iter().any(|n| padded.contains(&format!(" {n} "))) {
            continue;
        }
        let req = padded.contains(" required ")
            || padded.contains(" mandatory ")
            || padded.contains(" must ");
        let opt = padded.contains(" optional ");
        match (req, opt) {
            (true, false) => found = Some(true),
            (false, true) => found = Some(false),
            _ => {}
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_times() {
        assert_eq!(
            times_in("every weekday at 9:30 a.m. singapore time"),
            vec![(9, 30)]
        );
        assert_eq!(
            times_in("at 5pm and 17:45, not 2026/12/06"),
            vec![(17, 0), (17, 45)]
        );
        assert_eq!(times_in("12 am"), vec![(0, 0)]);
        assert!(times_in("send 3 emails").is_empty());
    }

    #[test]
    fn reads_no_ai() {
        assert!(forbids_ai(
            "no real notifications, network calls, ai, or publication; just draft it."
        ));
        assert!(forbids_ai("do this without ai"));
        assert!(forbids_ai("please do not use ai."));
        assert!(!forbids_ai("no emails, but use ai to summarize"));
        assert!(!forbids_ai("use ai to summarize the page"));
    }

    #[test]
    fn reads_zones() {
        assert_eq!(
            zone_in("9:30 a.m. singapore time").unwrap().1,
            vec!["Asia/Singapore"]
        );
        assert_eq!(
            zone_in("at 9:00 (europe/paris)").unwrap().1,
            vec!["europe/paris"]
        );
        assert!(zone_in("at 9:00 every day").is_none());
    }

    #[test]
    fn reads_required_fields() {
        let email = serde_json::json!({ "label": "Email", "name": "email" });
        let message = serde_json::json!({ "label": "Message", "name": "message" });
        let text = "a form with name and email required, message optional.";
        assert_eq!(requirement(text, &email), Some(true));
        assert_eq!(requirement(text, &message), Some(false));
        assert_eq!(requirement("a form with an email", &email), None);
    }
}
