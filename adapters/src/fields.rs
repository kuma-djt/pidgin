//! Field rules: what each source field is, where it goes, and what its missing, null, empty
//! and sentinel values mean. The table is the declaration; `adapters/fields/<id>.md` is
//! rendered from it and a test fails if the committed file drifts.

use std::fmt::Write;

/// Where a source field goes in the envelope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// A primitive, named as in the declaration format (`space.speed`, `identity.native_id`).
    Primitive(&'static str),
    /// Carried as-is in `payload.extensions` under its source pointer.
    Passthrough,
    /// Framing (a checksum, a length, a presence bitmap): rebuilt by the encoder from the
    /// rest of the unit, so it carries no data of its own.
    Framing,
}

/// What a special source value means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Means {
    /// The source says it does not know. The primitive is `{"$unknown": true}`.
    Unknown,
    /// The source did not send a value. The primitive is omitted.
    Absent,
    /// A real value that needs a note (a lower bound, a flag). Carried, never dropped.
    Value,
    /// Not valid for this field. The unit is quarantined with a reason.
    Rejected,
}

impl Means {
    fn as_str(self) -> &'static str {
        match self {
            Means::Unknown => "unknown",
            Means::Absent => "absent",
            Means::Value => "value",
            Means::Rejected => "quarantined",
        }
    }
}

/// One special value of a field: `missing` (the key or element is not there), `null`,
/// `empty`, or a literal source value such as `1023` or `"@@@@@@@"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Special {
    pub value: &'static str,
    pub means: Means,
    pub note: &'static str,
}

/// One source field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldRule {
    /// Source pointer. `*` stands for one array index or one repeated element.
    pub pointer: &'static str,
    pub target: Target,
    /// Plain words: what the field is, with its unit and resolution.
    pub meaning: &'static str,
    /// Every special value the field can hold. A field with none says so in `meaning`.
    pub specials: &'static [Special],
}

/// Shorthand for a special value.
pub const fn special(value: &'static str, means: Means, note: &'static str) -> Special {
    Special { value, means, note }
}

/// Does `pointer` (a concrete source pointer) match `pattern` (a rule pointer with `*`)?
pub fn matches(pattern: &str, pointer: &str) -> bool {
    let (mut p, mut q) = (pattern.split('/'), pointer.split('/'));
    loop {
        match (p.next(), q.next()) {
            (None, None) => return true,
            (Some("*"), Some(_)) => {}
            (Some(a), Some(b)) if a == b => {}
            _ => return false,
        }
    }
}

/// The rule for a concrete source pointer.
pub fn rule_for<'a>(rules: &'a [FieldRule], pointer: &str) -> Option<&'a FieldRule> {
    rules.iter().find(|r| matches(r.pointer, pointer))
}

/// What a special value of the field at `pattern` means, if it is one. Adapters call this
/// so the table, not a second copy in code, decides.
pub fn means(rules: &[FieldRule], pattern: &str, value: &str) -> Option<Means> {
    rules.iter().find(|r| r.pointer == pattern)?.specials.iter().find(|s| s.value == value).map(|s| s.means)
}

/// The Markdown table committed as `adapters/fields/<id>.md`.
pub fn render(id: &str, specs: &[crate::PublicSpec], rules: &[FieldRule]) -> String {
    let mut out = format!("# {id} field rules\n\n");
    out.push_str("Generated from the adapter's field table by `cargo test`; do not edit by hand.\n\n");
    out.push_str("Every source field, where it goes, and what its missing, null, empty and sentinel values mean. ");
    out.push_str(
        "`unknown` becomes `{\"$unknown\": true}`, `absent` omits the primitive, `value` is carried as a real value, ",
    );
    out.push_str("`quarantined` rejects the unit with a reason.\n\nPublic sources:\n\n");
    for s in specs {
        let _ = writeln!(out, "- [{}]({})", s.title, s.url);
    }
    out.push_str("\n| Source field | Goes to | Meaning | Special values |\n|---|---|---|---|\n");
    for r in rules {
        let target = match r.target {
            Target::Primitive(p) => format!("`{p}`"),
            Target::Passthrough => "extensions".to_owned(),
            Target::Framing => "framing (rebuilt)".to_owned(),
        };
        let specials = if r.specials.is_empty() {
            "none".to_owned()
        } else {
            r.specials
                .iter()
                .map(|s| format!("`{}`: {}. {}", s.value, s.means.as_str(), s.note))
                .collect::<Vec<_>>()
                .join("<br>")
        };
        let _ = writeln!(out, "| `{}` | {target} | {} | {} |", r.pointer, r.meaning, specials.replace('|', "\\|"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn star_matches_one_segment() {
        assert!(matches("/aircraft/*/lat", "/aircraft/12/lat"));
        assert!(!matches("/aircraft/*/lat", "/aircraft/12/lat/x"));
        assert!(!matches("/aircraft/*/lat", "/aircraft/lat"));
        assert!(matches("/sog", "/sog"));
    }
}
