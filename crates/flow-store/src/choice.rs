//! Settings that take one of a fixed set of values. Chat lists them in the
//! model's instructions and names them when the model picks one that doesn't
//! exist, so both come from the types and a new value shows up in both.
use serde::Serialize;
use ts_rs::TS;

/// A settings enum whose values Chat may offer.
pub trait Choice: Copy + Serialize + TS + 'static {
    /// Every value. A test checks this against the type itself.
    const ALL: &'static [Self];

    /// The value as the UI names it, such as `Refuse`.
    fn label(self) -> &'static str;

    /// The value as it is saved, such as `refuse`.
    fn wire(self) -> String {
        match serde_json::to_value(self) {
            Ok(serde_json::Value::String(s)) => s,
            other => panic!("a Choice saves as a string, not {other:?}"),
        }
    }
}

/// `tell|refuse`, for the model's instructions.
pub fn wires<T: Choice>() -> String {
    T::ALL
        .iter()
        .map(|c| c.wire())
        .collect::<Vec<_>>()
        .join("|")
}

/// `Tell them or Refuse`, for people.
pub fn labels<T: Choice>() -> String {
    let labels: Vec<_> = T::ALL.iter().map(|c| c.label()).collect();
    match labels.split_last() {
        Some((last, [])) => last.to_string(),
        Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
        None => String::new(),
    }
}

/// Fails when `T::ALL` misses a value the type has, read from the
/// TypeScript union the type exports (`"tell" | "refuse"`).
#[cfg(test)]
pub(crate) fn assert_complete<T: Choice>() {
    let union = T::inline(&ts_rs::Config::default());
    let mut declared: Vec<_> = union
        .split('|')
        .map(|v| v.trim().trim_matches('"').to_string())
        .collect();
    let mut listed: Vec<_> = T::ALL.iter().map(|c| c.wire()).collect();
    declared.sort();
    listed.sort();
    assert_eq!(
        listed,
        declared,
        "{}::ALL is missing a value",
        T::ident(&ts_rs::Config::default())
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{EventMode, WhenFull};
    use crate::mini_apps::ConfirmationStyle;

    #[test]
    fn every_choice_lists_every_value() {
        assert_complete::<EventMode>();
        assert_complete::<WhenFull>();
        assert_complete::<ConfirmationStyle>();
    }

    #[test]
    fn labels_read_as_a_sentence() {
        assert_eq!(labels::<WhenFull>(), "Tell them or Refuse");
        assert_eq!(wires::<WhenFull>(), "tell|refuse");
        assert_eq!(labels::<EventMode>(), "None, One event or Guest picks");
    }
}
