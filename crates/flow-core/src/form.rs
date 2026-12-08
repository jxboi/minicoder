//! Field keys shared by form parsing and Mini App save validation.

use serde_json::Value;

/// Keys the served page uses for itself (the access code, the honeypot);
/// a field can't take a name that starts with this.
pub const RESERVED_PREFIX: &str = "_mc_";

/// `Your name` → `your_name`: a field's key when only its label is set.
pub fn name_from_label(label: &str) -> String {
    let mut name = String::new();
    for c in label.trim().chars() {
        if c.is_alphanumeric() {
            name.extend(c.to_lowercase());
        } else if !name.ends_with('_') && !name.is_empty() {
            name.push('_');
        }
    }
    name.trim_end_matches('_').to_string()
}

/// Returns the answer key for a field that a guest form can use.
pub fn field_key(field: &Value) -> Option<String> {
    let name = field["name"].as_str().unwrap_or("").trim();
    let key = if name.is_empty() {
        name_from_label(field["label"].as_str().unwrap_or(""))
    } else {
        name.to_string()
    };
    (!key.is_empty() && !key.starts_with(RESERVED_PREFIX)).then_some(key)
}
