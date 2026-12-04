//! JSON serialization that is safe to print to a terminal.
//!
//! `serde_json` escapes C0 controls (U+0000..U+001F) but writes C1 controls
//! (U+0080..U+009F) raw. Several terminals execute those as CSI/OSC/ST, so
//! chain-derived strings could rewrite or hide output. These functions emit
//! the same JSON with C1 controls escaped as `\u00XX`, which decodes back to
//! the exact same value.

use std::io;

use serde::Serialize;
use serde_json::ser::{CompactFormatter, Formatter, PrettyFormatter};

/// Like [`serde_json::to_string`], with C1 controls escaped.
///
/// # Errors
/// If `value` fails to serialize.
pub fn to_string<T: ?Sized + Serialize>(value: &T) -> serde_json::Result<String> {
    serialize(value, CompactFormatter)
}

/// Like [`serde_json::to_string_pretty`], with C1 controls escaped.
///
/// # Errors
/// If `value` fails to serialize.
pub fn to_string_pretty<T: ?Sized + Serialize>(value: &T) -> serde_json::Result<String> {
    serialize(value, PrettyFormatter::new())
}

/// Like `Value::to_string`, with C1 controls escaped.
#[must_use]
pub fn value_to_string(value: &serde_json::Value) -> String {
    to_string(value).expect("serializing a serde_json::Value cannot fail")
}

fn serialize<T: ?Sized + Serialize, F: Formatter>(
    value: &T,
    formatter: F,
) -> serde_json::Result<String> {
    let mut buf = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, EscapeC1(formatter));
    value.serialize(&mut ser)?;
    Ok(String::from_utf8(buf).expect("serde_json emits valid UTF-8"))
}

struct EscapeC1<F>(F);

impl<F: Formatter> Formatter for EscapeC1<F> {
    fn write_string_fragment<W: ?Sized + io::Write>(
        &mut self,
        writer: &mut W,
        fragment: &str,
    ) -> io::Result<()> {
        let mut start = 0;
        for (i, c) in fragment.char_indices() {
            if ('\u{80}'..='\u{9f}').contains(&c) {
                self.0.write_string_fragment(writer, &fragment[start..i])?;
                write!(writer, "\\u{:04x}", c as u32)?;
                start = i + c.len_utf8();
            }
        }
        self.0.write_string_fragment(writer, &fragment[start..])
    }

    fn begin_array<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.0.begin_array(writer)
    }

    fn end_array<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.0.end_array(writer)
    }

    fn begin_array_value<W: ?Sized + io::Write>(
        &mut self,
        writer: &mut W,
        first: bool,
    ) -> io::Result<()> {
        self.0.begin_array_value(writer, first)
    }

    fn end_array_value<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.0.end_array_value(writer)
    }

    fn begin_object<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.0.begin_object(writer)
    }

    fn end_object<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.0.end_object(writer)
    }

    fn begin_object_key<W: ?Sized + io::Write>(
        &mut self,
        writer: &mut W,
        first: bool,
    ) -> io::Result<()> {
        self.0.begin_object_key(writer, first)
    }

    fn begin_object_value<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.0.begin_object_value(writer)
    }

    fn end_object_value<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.0.end_object_value(writer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::assert_no_control_chars;
    use serde_json::{json, Value};

    fn evil() -> Value {
        json!({
            "na\u{9b}me": "\u{9b}1A\u{9d}52;c;QQ==\u{9c}café",
            "list": ["\u{80}", "\u{9f}x", "\x1b[31m"],
        })
    }

    #[test]
    fn escapes_c1_and_round_trips() {
        for out in [
            to_string(&evil()).unwrap(),
            to_string_pretty(&evil()).unwrap(),
        ] {
            assert_no_control_chars(&out);
            assert!(out.contains(r"\u009b1A\u009d52;c;QQ==\u009ccafé"));
            assert_eq!(serde_json::from_str::<Value>(&out).unwrap(), evil());
        }
    }

    #[test]
    #[allow(clippy::disallowed_methods)]
    fn matches_serde_json_without_c1() {
        let v = json!({"a": [1, "b", {"c": null}], "d": "café\n"});
        assert_eq!(to_string(&v).unwrap(), serde_json::to_string(&v).unwrap());
        assert_eq!(
            to_string_pretty(&v).unwrap(),
            serde_json::to_string_pretty(&v).unwrap()
        );
    }
}
