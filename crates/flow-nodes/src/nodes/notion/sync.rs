//! **Catch up since the last run** for **Read Notion database**
//! (docs/NOTION-CONNECTOR-PLAN.md, Phase 2).
//!
//! Notion has no delta cursor for data sources, so catching up works like
//! the GitHub digest's baselines: the state a run commits is a snapshot of
//! each page in the look-back window (its `last_edited_time` and a hash of
//! each tracked property, keyed by property id) and a high-water mark, the
//! latest edit seen. A later run lists the pages edited on or after the
//! mark minus [`OVERLAP`] (Notion rounds edit times to the minute) and
//! compares each with its snapshot: new pages show, edited pages show only
//! the properties that changed, and pages whose edits touch no tracked
//! property stay quiet.
//!
//! Notion's query doesn't return archived or trashed pages, so a **full
//! pass** — every stored page compared with a fresh listing — runs on the
//! first sync, once a day, after a gap longer than the window, and when a
//! tracked property was renamed or retyped. A stored page missing from a
//! full pass is listed once as gone.
//!
//! Everything here is pure: [`apply`] takes the previous state and a
//! complete listing and returns the next state and what to show. The node
//! commits the state with the run, only for a routine run that succeeded.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// How far before the mark a later run starts: Notion rounds edit times to
/// the minute, so an edit in the same minute as the mark may not have been
/// listed yet.
pub const OVERLAP: Duration = Duration::minutes(2);
/// How often a full pass runs at least.
pub const FULL_PASS_EVERY: Duration = Duration::hours(24);
/// The most pages the state keeps; the latest edited stay.
pub const MAX_TRACKED: usize = 5_000;
/// The longest text a snapshot keeps of a property, to show as the old
/// value. The hash covers the whole value.
const PREVIEW_CHARS: usize = 120;

/// A tracked property: its name and type now. Keyed by property id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prop {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: String,
}

/// One page as the last run saw it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Snapshot {
    pub edited: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Property id → `[hash, preview]`.
    pub props: BTreeMap<String, (String, Value)>,
}

/// What a routine's last successful catch-up committed.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SyncState {
    pub data_source: String,
    /// The latest `last_edited_time` seen.
    pub mark: String,
    /// When the committing run read Notion.
    pub synced_at: String,
    /// When the last full pass ran.
    pub full_pass_at: String,
    /// Pages edited at or before this were dropped by [`MAX_TRACKED`]; one
    /// seen again isn't new.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub floor: Option<String>,
    /// Tracked properties by id.
    pub schema: BTreeMap<String, Prop>,
    /// Pages by id.
    pub pages: BTreeMap<String, Snapshot>,
}

/// How a run compares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// No state yet: the window's pages are the baseline, and all show.
    Baseline,
    /// Pages edited since the mark, compared with their snapshots.
    Changes,
    /// [`Kind::Changes`] over a listing of every stored page, so pages
    /// that left show as gone.
    Full,
    /// A tracked property was renamed or retyped: a full pass that
    /// rebuilds each snapshot, without showing unchanged pages again.
    Rebuilt,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Baseline => "baseline",
            Self::Changes => "changes",
            Self::Full => "full",
            Self::Rebuilt => "rebuilt",
        }
    }

    /// Whether the listing covers every stored page.
    pub fn full(self) -> bool {
        !matches!(self, Self::Changes)
    }
}

/// A page from a listing, read for comparing.
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    pub id: String,
    pub edited: DateTime<Utc>,
    pub edited_text: String,
    pub title: String,
    pub url: Option<String>,
    /// Tracked property id → its plain value.
    pub props: BTreeMap<String, Value>,
    /// Archived or in the trash.
    pub removed: bool,
    /// The row as the node reports it (Phase 1's shape).
    pub row: Value,
}

/// A property whose value changed.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Change {
    pub id: String,
    pub property: String,
    pub old: Value,
    pub new: Value,
}

/// A stored page that left.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Gone {
    pub id: String,
    pub title: String,
    pub url: Option<String>,
    pub last_edited: String,
    pub reason: String,
}

/// What [`apply`] found.
#[derive(Debug, Clone, Default)]
pub struct Applied {
    pub next: SyncState,
    pub new: Vec<Seen>,
    pub changed: Vec<(Seen, Vec<Change>)>,
    pub gone: Vec<Gone>,
    /// Edited pages none of whose tracked properties changed.
    pub quiet: usize,
    /// Pages the cap left out of the state.
    pub dropped: usize,
}

pub fn parse_time(t: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(t)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

pub fn time_text(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// FNV-1a over a value's JSON: stable across runs and builds.
pub fn hash(v: &Value) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in v.to_string().bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// A value short enough to keep in a snapshot.
pub fn preview(v: &Value) -> Value {
    match v {
        Value::String(s) if s.chars().count() > PREVIEW_CHARS => {
            json!(format!(
                "{}…",
                s.chars().take(PREVIEW_CHARS).collect::<String>()
            ))
        }
        Value::Array(items) if items.len() > 10 => {
            let mut kept: Vec<Value> = items.iter().take(10).map(preview).collect();
            kept.push(json!(format!("+{} more", items.len() - 10)));
            Value::Array(kept)
        }
        Value::Array(items) => Value::Array(items.iter().map(preview).collect()),
        _ => v.clone(),
    }
}

fn snapshot(s: &Seen) -> Snapshot {
    Snapshot {
        edited: s.edited_text.clone(),
        title: s.title.clone(),
        url: s.url.clone(),
        props: s
            .props
            .iter()
            .map(|(id, v)| (id.clone(), (hash(v), preview(v))))
            .collect(),
    }
}

/// How the schema moved: tracked properties renamed or retyped, by id,
/// as "Status was renamed to Stage".
pub fn schema_changes(
    before: &BTreeMap<String, Prop>,
    now: &BTreeMap<String, Prop>,
) -> Vec<String> {
    let mut out = Vec::new();
    for (id, was) in before {
        let Some(is) = now.get(id) else { continue };
        if was.ty != is.ty {
            out.push(format!(
                "{} changed from {} to {}",
                is.name,
                type_name(&was.ty),
                type_name(&is.ty)
            ));
        } else if was.name != is.name {
            out.push(format!("{} was renamed to {}", was.name, is.name));
        }
    }
    out
}

fn type_name(ty: &str) -> String {
    ty.replace('_', " ")
}

/// What kind of pass a run makes, and why, given the last state.
pub fn kind_of(
    previous: Option<&SyncState>,
    schema: &BTreeMap<String, Prop>,
    now: DateTime<Utc>,
    window: Duration,
) -> (Kind, Option<String>) {
    let Some(p) = previous else {
        return (Kind::Baseline, None);
    };
    let moved = schema_changes(&p.schema, schema);
    if !moved.is_empty() {
        return (Kind::Rebuilt, Some(moved.join("; ")));
    }
    let synced = parse_time(&p.synced_at);
    if synced.is_none_or(|t| now - t > window) {
        return (
            Kind::Full,
            Some("the last sync was longer ago than the window".into()),
        );
    }
    if parse_time(&p.full_pass_at).is_none_or(|t| now - t >= FULL_PASS_EVERY) {
        return (
            Kind::Full,
            Some("the daily check for removed entries".into()),
        );
    }
    (Kind::Changes, None)
}

/// Where a run's listing starts.
pub fn since(
    kind: Kind,
    previous: Option<&SyncState>,
    window_start: DateTime<Utc>,
) -> DateTime<Utc> {
    let mark = previous
        .and_then(|p| parse_time(&p.mark))
        .map(|m| m - OVERLAP);
    match (kind, mark) {
        (Kind::Changes, Some(m)) => m,
        (Kind::Baseline, _) | (_, None) => window_start,
        (_, Some(m)) => m.min(window_start),
    }
}

/// Compares a complete listing with the last state. `truncated_at` is the
/// oldest edit read when the listing stopped at [`MAX_TRACKED`] pages:
/// stored pages older than that weren't listed, so they aren't gone.
pub fn apply(
    kind: Kind,
    previous: Option<&SyncState>,
    schema: &BTreeMap<String, Prop>,
    listing: Vec<Seen>,
    truncated_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    window_start: DateTime<Utc>,
) -> Applied {
    let empty = SyncState::default();
    let prev = previous.unwrap_or(&empty);
    // Properties whose values can't be compared with the snapshot: retyped
    // ones, and ones the last run didn't track.
    let comparable: BTreeSet<&String> = schema
        .iter()
        .filter(|(id, p)| prev.schema.get(*id).is_some_and(|was| was.ty == p.ty))
        .map(|(id, _)| id)
        .collect();
    let floor = prev.floor.as_deref().and_then(parse_time);
    let mut out = Applied::default();
    let mut pages = prev.pages.clone();
    let mut listed = BTreeSet::new();
    let mut mark = parse_time(&prev.mark);
    for s in listing {
        listed.insert(s.id.clone());
        if s.removed {
            if let Some(was) = pages.remove(&s.id) {
                out.gone
                    .push(gone(&s.id, &was, "archived or moved to the trash"));
            }
            continue;
        }
        mark = Some(mark.map_or(s.edited, |m| m.max(s.edited)));
        match prev.pages.get(&s.id) {
            _ if previous.is_none() => {
                pages.insert(s.id.clone(), snapshot(&s));
                out.new.push(s);
            }
            Some(was) => {
                let changes: Vec<Change> = s
                    .props
                    .iter()
                    .filter(|(id, _)| comparable.contains(id))
                    .filter_map(|(id, v)| {
                        let old = was.props.get(id);
                        if old.is_some_and(|(h, _)| *h == hash(v)) {
                            return None;
                        }
                        Some(Change {
                            id: id.clone(),
                            property: schema.get(id).map(|p| p.name.clone()).unwrap_or_default(),
                            old: old.map_or(Value::Null, |(_, p)| p.clone()),
                            new: preview(v),
                        })
                    })
                    .collect();
                pages.insert(s.id.clone(), snapshot(&s));
                if !changes.is_empty() {
                    out.changed.push((s, changes));
                } else if was.edited != s.edited_text {
                    out.quiet += 1;
                }
            }
            None => {
                let below_floor = floor.is_some_and(|f| s.edited <= f);
                pages.insert(s.id.clone(), snapshot(&s));
                if !below_floor {
                    out.new.push(s);
                }
            }
        }
    }
    if kind.full() && previous.is_some() {
        for (id, was) in &prev.pages {
            if listed.contains(id) {
                continue;
            }
            let edited = parse_time(&was.edited);
            let aged = edited.is_none_or(|e| e < window_start);
            let unlisted = truncated_at.is_some_and(|t| edited.is_none_or(|e| e < t));
            pages.remove(id);
            if !aged && !unlisted {
                out.gone.push(gone(
                    id,
                    was,
                    "no longer in the database (archived, trashed, moved or unshared)",
                ));
            }
        }
    }
    // Keep the window's pages, the latest edited, up to the cap.
    pages.retain(|_, p| parse_time(&p.edited).is_some_and(|e| e >= window_start));
    let mut next_floor = floor.filter(|f| *f >= window_start);
    if pages.len() > MAX_TRACKED {
        let mut by_edit: Vec<(String, String)> = pages
            .iter()
            .map(|(id, p)| (p.edited.clone(), id.clone()))
            .collect();
        by_edit.sort_by(|a, b| {
            parse_time(&b.0)
                .cmp(&parse_time(&a.0))
                .then_with(|| a.1.cmp(&b.1))
        });
        for (edited, id) in by_edit.into_iter().skip(MAX_TRACKED) {
            pages.remove(&id);
            out.dropped += 1;
            if let Some(e) = parse_time(&edited) {
                next_floor = Some(next_floor.map_or(e, |f| f.max(e)));
            }
        }
    }
    let by_edit_desc = |a: &Seen, b: &Seen| b.edited.cmp(&a.edited).then_with(|| a.id.cmp(&b.id));
    out.new.sort_by(by_edit_desc);
    out.changed.sort_by(|a, b| by_edit_desc(&a.0, &b.0));
    out.next = SyncState {
        data_source: prev.data_source.clone(),
        mark: time_text(mark.unwrap_or(window_start)),
        synced_at: time_text(now),
        full_pass_at: if kind.full() {
            time_text(now)
        } else {
            prev.full_pass_at.clone()
        },
        floor: next_floor.map(time_text),
        schema: schema.clone(),
        pages,
    };
    out
}

fn gone(id: &str, was: &Snapshot, reason: &str) -> Gone {
    Gone {
        id: id.to_string(),
        title: was.title.clone(),
        url: was.url.clone(),
        last_edited: was.edited.clone(),
        reason: reason.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(minutes_ago: i64) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-05T08:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
            - Duration::minutes(minutes_ago)
    }

    fn schema() -> BTreeMap<String, Prop> {
        BTreeMap::from([
            (
                "title".into(),
                Prop {
                    name: "Name".into(),
                    ty: "title".into(),
                },
            ),
            (
                "st".into(),
                Prop {
                    name: "Status".into(),
                    ty: "status".into(),
                },
            ),
        ])
    }

    fn seen(id: &str, title: &str, status: &str, minutes_ago: i64) -> Seen {
        let edited = at(minutes_ago);
        Seen {
            id: id.into(),
            edited,
            edited_text: time_text(edited),
            title: title.into(),
            url: None,
            props: BTreeMap::from([("title".into(), json!(title)), ("st".into(), json!(status))]),
            removed: false,
            row: json!({ "id": id, "title": title }),
        }
    }

    const WEEK: i64 = 60 * 24 * 7;

    fn first(listing: Vec<Seen>) -> SyncState {
        let a = apply(
            Kind::Baseline,
            None,
            &schema(),
            listing,
            None,
            at(0),
            at(WEEK),
        );
        assert!(a.changed.is_empty() && a.gone.is_empty());
        a.next
    }

    #[test]
    fn the_first_sync_shows_every_page_and_sets_the_mark() {
        let a = apply(
            Kind::Baseline,
            None,
            &schema(),
            vec![seen("a", "A", "New", 30), seen("b", "B", "Urgent", 5)],
            None,
            at(0),
            at(WEEK),
        );
        let ids: Vec<&str> = a.new.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["b", "a"]);
        assert_eq!(a.next.mark, time_text(at(5)));
        assert_eq!(a.next.full_pass_at, time_text(at(0)));
        assert_eq!(a.next.pages.len(), 2);
    }

    #[test]
    fn later_runs_show_new_pages_and_changed_properties_only() {
        let prev = first(vec![seen("a", "A", "New", 30), seen("b", "B", "New", 20)]);
        let mut body_only = seen("b", "B", "New", 2);
        body_only.edited_text = time_text(at(2));
        let a = apply(
            Kind::Changes,
            Some(&prev),
            &schema(),
            vec![
                seen("a", "A", "Urgent", 3),
                body_only,
                seen("c", "C", "New", 1),
            ],
            None,
            at(0),
            at(WEEK),
        );
        assert_eq!(a.new.len(), 1);
        assert_eq!(a.new[0].id, "c");
        assert_eq!(a.changed.len(), 1);
        let (page, changes) = &a.changed[0];
        assert_eq!(page.id, "a");
        assert_eq!(
            changes,
            &[Change {
                id: "st".into(),
                property: "Status".into(),
                old: json!("New"),
                new: json!("Urgent")
            }]
        );
        assert_eq!(a.quiet, 1);
        assert_eq!(a.next.mark, time_text(at(1)));
    }

    #[test]
    fn the_overlap_doesnt_show_an_edit_twice() {
        let prev = first(vec![seen("a", "A", "Urgent", 1)]);
        let start = since(Kind::Changes, Some(&prev), at(WEEK));
        assert_eq!(start, at(3));
        // The same edit comes back inside the overlap: nothing to show.
        let a = apply(
            Kind::Changes,
            Some(&prev),
            &schema(),
            vec![seen("a", "A", "Urgent", 1)],
            None,
            at(0),
            at(WEEK),
        );
        assert!(a.new.is_empty() && a.changed.is_empty() && a.quiet == 0);
        // A page edited in the mark's minute but listed late is still new.
        let a = apply(
            Kind::Changes,
            Some(&prev),
            &schema(),
            vec![seen("a", "A", "Urgent", 1), seen("late", "Late", "New", 2)],
            None,
            at(0),
            at(WEEK),
        );
        assert_eq!(a.new.len(), 1);
        assert_eq!(a.next.mark, time_text(at(1)));
    }

    #[test]
    fn a_full_pass_lists_missing_pages_as_gone_once() {
        let prev = first(vec![
            seen("a", "A", "New", 30),
            seen("b", "B", "New", 20),
            seen("old", "Old", "Done", WEEK - 10),
        ]);
        let a = apply(
            Kind::Full,
            Some(&prev),
            &schema(),
            vec![seen("a", "A", "New", 30)],
            None,
            at(0) + Duration::minutes(20),
            at(WEEK) + Duration::minutes(20),
        );
        // b left; old aged out of the window quietly.
        let gone: Vec<&str> = a.gone.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(gone, ["b"]);
        assert_eq!(a.next.pages.len(), 1);
        // A changes-only pass doesn't call anything gone.
        let b = apply(
            Kind::Changes,
            Some(&prev),
            &schema(),
            vec![],
            None,
            at(0),
            at(WEEK),
        );
        assert!(b.gone.is_empty());
        assert_eq!(b.next.pages.len(), 3);
        // Archived pages Notion still returns are gone at once.
        let mut archived = seen("b", "B", "New", 1);
        archived.removed = true;
        let c = apply(
            Kind::Changes,
            Some(&prev),
            &schema(),
            vec![archived],
            None,
            at(0),
            at(WEEK),
        );
        assert_eq!(c.gone.len(), 1);
        assert_eq!(c.gone[0].reason, "archived or moved to the trash");
    }

    #[test]
    fn full_passes_run_daily_after_a_long_gap_and_on_a_schema_change() {
        let prev = first(vec![seen("a", "A", "New", 30)]);
        let window = Duration::hours(24 * 7);
        assert_eq!(
            kind_of(Some(&prev), &schema(), at(0) + Duration::hours(1), window).0,
            Kind::Changes
        );
        assert_eq!(
            kind_of(Some(&prev), &schema(), at(0) + Duration::hours(25), window).0,
            Kind::Full
        );
        assert_eq!(
            kind_of(
                Some(&prev),
                &schema(),
                at(0) + Duration::hours(2),
                Duration::hours(1)
            )
            .0,
            Kind::Full
        );
        let mut renamed = schema();
        renamed.get_mut("st").unwrap().name = "Stage".into();
        let (k, why) = kind_of(Some(&prev), &renamed, at(0), window);
        assert_eq!(k, Kind::Rebuilt);
        assert_eq!(why.unwrap(), "Status was renamed to Stage");
        // A new property isn't a schema change.
        let mut more = schema();
        more.insert(
            "vo".into(),
            Prop {
                name: "Votes".into(),
                ty: "number".into(),
            },
        );
        assert_eq!(kind_of(Some(&prev), &more, at(0), window).0, Kind::Changes);
    }

    #[test]
    fn a_rename_or_retype_rebuilds_without_reshowing_unchanged_pages() {
        let prev = first(vec![seen("a", "A", "New", 30), seen("b", "B", "New", 20)]);
        let mut renamed = schema();
        renamed.get_mut("st").unwrap().name = "Stage".into();
        let a = apply(
            Kind::Rebuilt,
            Some(&prev),
            &renamed,
            vec![seen("a", "A", "New", 30), seen("b", "B", "Done", 10)],
            None,
            at(0),
            at(WEEK),
        );
        assert!(a.new.is_empty() && a.gone.is_empty());
        assert_eq!(a.changed.len(), 1);
        assert_eq!(a.changed[0].1[0].property, "Stage");
        assert_eq!(a.next.schema["st"].name, "Stage");
        // Retyped: values aren't compared, only re-snapshotted.
        let mut retyped = schema();
        retyped.get_mut("st").unwrap().ty = "select".into();
        let a = apply(
            Kind::Rebuilt,
            Some(&prev),
            &retyped,
            vec![seen("a", "A", "Planned", 30), seen("b", "B", "Done", 10)],
            None,
            at(0),
            at(WEEK),
        );
        assert!(a.new.is_empty() && a.changed.is_empty() && a.gone.is_empty());
        assert_eq!(a.next.pages["a"].props["st"].1, json!("Planned"));
    }

    #[test]
    fn the_state_keeps_at_most_five_thousand_pages_and_doesnt_reshow_dropped_ones() {
        let listing: Vec<Seen> = (0..MAX_TRACKED + 25)
            .map(|i| seen(&format!("p{i:05}"), "P", "New", 10 + i as i64))
            .collect();
        let a = apply(
            Kind::Baseline,
            None,
            &schema(),
            listing,
            None,
            at(0),
            at(WEEK * 2),
        );
        assert_eq!(a.next.pages.len(), MAX_TRACKED);
        assert_eq!(a.dropped, 25);
        // The latest edited stay.
        assert!(a.next.pages.contains_key("p00000"));
        assert!(
            !a.next
                .pages
                .contains_key(&format!("p{:05}", MAX_TRACKED + 24))
        );
        let floor = a.next.floor.clone().unwrap();
        assert_eq!(floor, time_text(at(10 + MAX_TRACKED as i64)));
        // A full pass sees a dropped page again: it isn't new, and a page
        // below the listing's cut-off isn't gone.
        let prev = a.next;
        let mut listing: Vec<Seen> = (0..MAX_TRACKED)
            .map(|i| seen(&format!("p{i:05}"), "P", "New", 10 + i as i64))
            .collect();
        listing.push(seen("p05001", "P", "New", 10 + 5001));
        let b = apply(
            Kind::Full,
            Some(&prev),
            &schema(),
            listing,
            Some(at(10 + 4990)),
            at(0),
            at(WEEK * 2),
        );
        assert!(b.new.is_empty(), "{:?}", b.new.len());
        assert!(b.gone.is_empty());
        assert_eq!(b.next.pages.len(), MAX_TRACKED);
    }

    #[test]
    fn snapshots_keep_a_hash_and_a_short_preview() {
        let long = "x".repeat(500);
        let s = seen("a", &long, "New", 1);
        let snap = snapshot(&s);
        let (h, p) = &snap.props["title"];
        assert_eq!(h, &hash(&json!(long)));
        assert_eq!(p.as_str().unwrap().chars().count(), PREVIEW_CHARS + 1);
        // State round-trips.
        let st = first(vec![s]);
        let back: SyncState = serde_json::from_value(serde_json::to_value(&st).unwrap()).unwrap();
        assert_eq!(back, st);
    }
}
