//! Generates an offline HTML page documenting a contract from its spec.
//!
//! The spec is untrusted input. The template escapes all text taken from it,
//! because askama escapes every expression in `.html` templates.

use std::fmt::Write;

use askama::Template;
use stellar_xdr::{
    ScSpecEntry, ScSpecEventParamLocationV0, ScSpecTypeDef, ScSpecUdtUnionCaseV0, StringM,
};

/// The sections of the page, in order, as (title, anchor prefix, item kind).
const SECTIONS: [(&str, &str, &str); 6] = [
    ("Functions", "fn", "Function"),
    ("Structs", "struct", "Struct"),
    ("Unions", "union", "Union"),
    ("Enums", "enum", "Enum"),
    ("Error Enums", "error", "Error Enum"),
    ("Events", "event", "Event"),
];

#[derive(Template)]
#[template(path = "contract_offline_docs.html")]
struct Page<'a> {
    name: &'a str,
    sections: Vec<Section>,
}

struct Section {
    title: &'static str,
    prefix: &'static str,
    kind: &'static str,
    items: Vec<Item>,
}

struct Item {
    section: usize,
    name: String,
    signature: String,
    doc: String,
    members_title: &'static str,
    members: Vec<Member>,
}

struct Member {
    label: String,
    doc: String,
}

/// Returns an HTML page documenting the contract named `name` with the spec
/// `entries`.
pub fn generate(name: &str, entries: &[ScSpecEntry]) -> Result<String, askama::Error> {
    let mut sections: Vec<Section> = SECTIONS
        .iter()
        .map(|&(title, prefix, kind)| Section {
            title,
            prefix,
            kind,
            items: Vec::new(),
        })
        .collect();
    for item in entries.iter().map(item) {
        sections[item.section].items.push(item);
    }
    sections.retain(|s| !s.items.is_empty());
    Page { name, sections }.render()
}

fn s<const N: u32>(s: &StringM<N>) -> String {
    s.to_utf8_string_lossy()
}

fn item(entry: &ScSpecEntry) -> Item {
    match entry {
        ScSpecEntry::FunctionV0(f) => {
            let inputs: Vec<Member> = f
                .inputs
                .iter()
                .map(|i| member(format!("{}: {}", s(&i.name), type_name(&i.type_)), &i.doc))
                .collect();
            let args: Vec<&str> = inputs.iter().map(|i| i.label.as_str()).collect();
            let output = f
                .outputs
                .first()
                .map(|o| format!(" -> {}", type_name(o)))
                .unwrap_or_default();
            let name = s(&f.name);
            Item {
                section: 0,
                signature: format!("fn {name}({}){output}", args.join(", ")),
                name,
                doc: s(&f.doc),
                members_title: "Arguments",
                members: inputs,
            }
        }
        ScSpecEntry::UdtStructV0(st) => {
            let fields = st
                .fields
                .iter()
                .map(|f| member(format!("{}: {}", s(&f.name), type_name(&f.type_)), &f.doc))
                .collect();
            block_item(1, "struct", &st.name, &st.doc, "Fields", fields, "")
        }
        ScSpecEntry::UdtUnionV0(u) => {
            let cases = u
                .cases
                .iter()
                .map(|c| match c {
                    ScSpecUdtUnionCaseV0::VoidV0(c) => member(s(&c.name), &c.doc),
                    ScSpecUdtUnionCaseV0::TupleV0(c) => {
                        let types: Vec<String> = c.type_.iter().map(type_name).collect();
                        member(format!("{}({})", s(&c.name), types.join(", ")), &c.doc)
                    }
                })
                .collect();
            block_item(2, "enum", &u.name, &u.doc, "Cases", cases, "")
        }
        ScSpecEntry::UdtEnumV0(e) => {
            let cases = e
                .cases
                .iter()
                .map(|c| member(format!("{} = {}", s(&c.name), c.value), &c.doc))
                .collect();
            block_item(3, "enum", &e.name, &e.doc, "Cases", cases, "")
        }
        ScSpecEntry::UdtErrorEnumV0(e) => {
            let cases = e
                .cases
                .iter()
                .map(|c| member(format!("{} = {}", s(&c.name), c.value), &c.doc))
                .collect();
            block_item(4, "enum", &e.name, &e.doc, "Cases", cases, "")
        }
        ScSpecEntry::EventV0(e) => {
            let params = e
                .params
                .iter()
                .map(|p| {
                    let topic = match p.location {
                        ScSpecEventParamLocationV0::TopicList => "#[topic] ",
                        ScSpecEventParamLocationV0::Data => "",
                    };
                    let label = format!("{topic}{}: {}", s(&p.name), type_name(&p.type_));
                    member(label, &p.doc)
                })
                .collect();
            let topics: Vec<String> = e
                .prefix_topics
                .iter()
                .map(|t| format!("{:?}", s(t)))
                .collect();
            let prefix = if topics.is_empty() {
                String::new()
            } else {
                format!("#[topics({})]\n", topics.join(", "))
            };
            block_item(5, "event", &e.name, &e.doc, "Params", params, &prefix)
        }
    }
}

fn member<const N: u32>(label: String, doc: &StringM<N>) -> Member {
    Member { label, doc: s(doc) }
}

/// Returns an item whose signature is `prefix` followed by a
/// `kind Name { .. }` block with one member per line.
fn block_item<const N: u32, const D: u32>(
    section: usize,
    kind: &str,
    name: &StringM<N>,
    doc: &StringM<D>,
    members_title: &'static str,
    members: Vec<Member>,
    prefix: &str,
) -> Item {
    let name = s(name);
    let mut signature = format!("{prefix}{kind} {name} {{");
    if !members.is_empty() {
        signature.push('\n');
        for m in &members {
            let _ = writeln!(signature, "    {},", m.label);
        }
    }
    signature.push('}');
    Item {
        section,
        name,
        signature,
        doc: s(doc),
        members_title,
        members,
    }
}

fn type_name(t: &ScSpecTypeDef) -> String {
    match t {
        ScSpecTypeDef::Val => "Val".to_string(),
        ScSpecTypeDef::Bool => "bool".to_string(),
        ScSpecTypeDef::Void => "()".to_string(),
        ScSpecTypeDef::Error => "Error".to_string(),
        ScSpecTypeDef::U32 => "u32".to_string(),
        ScSpecTypeDef::I32 => "i32".to_string(),
        ScSpecTypeDef::U64 => "u64".to_string(),
        ScSpecTypeDef::I64 => "i64".to_string(),
        ScSpecTypeDef::Timepoint => "Timepoint".to_string(),
        ScSpecTypeDef::Duration => "Duration".to_string(),
        ScSpecTypeDef::U128 => "u128".to_string(),
        ScSpecTypeDef::I128 => "i128".to_string(),
        ScSpecTypeDef::U256 => "U256".to_string(),
        ScSpecTypeDef::I256 => "I256".to_string(),
        ScSpecTypeDef::Bytes => "Bytes".to_string(),
        ScSpecTypeDef::String => "String".to_string(),
        ScSpecTypeDef::Symbol => "Symbol".to_string(),
        ScSpecTypeDef::Address => "Address".to_string(),
        ScSpecTypeDef::MuxedAddress => "MuxedAddress".to_string(),
        ScSpecTypeDef::Option(o) => format!("Option<{}>", type_name(&o.value_type)),
        ScSpecTypeDef::Result(r) => format!(
            "Result<{}, {}>",
            type_name(&r.ok_type),
            type_name(&r.error_type)
        ),
        ScSpecTypeDef::Vec(v) => format!("Vec<{}>", type_name(&v.element_type)),
        ScSpecTypeDef::Map(m) => format!(
            "Map<{}, {}>",
            type_name(&m.key_type),
            type_name(&m.value_type)
        ),
        ScSpecTypeDef::Tuple(t) => {
            let types: Vec<String> = t.value_types.iter().map(type_name).collect();
            format!("({})", types.join(", "))
        }
        ScSpecTypeDef::BytesN(b) => format!("BytesN<{}>", b.n),
        ScSpecTypeDef::Udt(u) => s(&u.name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stellar_xdr::{
        ScSpecEventDataFormat, ScSpecEventParamV0, ScSpecEventV0, ScSpecFunctionInputV0,
        ScSpecFunctionV0, ScSpecTypeVec, ScSpecUdtEnumCaseV0, ScSpecUdtEnumV0,
        ScSpecUdtErrorEnumCaseV0, ScSpecUdtErrorEnumV0, ScSpecUdtStructFieldV0, ScSpecUdtStructV0,
        ScSpecUdtUnionCaseTupleV0, ScSpecUdtUnionV0,
    };

    fn sm<const N: u32>(v: &str) -> StringM<N> {
        v.to_string().try_into().unwrap()
    }

    fn entries() -> Vec<ScSpecEntry> {
        vec![
            ScSpecEntry::FunctionV0(ScSpecFunctionV0 {
                doc: sm("Adds things."),
                name: "add".try_into().unwrap(),
                inputs: vec![ScSpecFunctionInputV0 {
                    doc: sm("The things to add."),
                    name: "things".try_into().unwrap(),
                    type_: ScSpecTypeDef::Vec(Box::new(ScSpecTypeVec {
                        element_type: Box::new(ScSpecTypeDef::U32),
                    })),
                }]
                .try_into()
                .unwrap(),
                outputs: vec![ScSpecTypeDef::U64].try_into().unwrap(),
            }),
            ScSpecEntry::UdtStructV0(ScSpecUdtStructV0 {
                doc: sm("A point."),
                lib: StringM::default(),
                name: sm("Point"),
                fields: vec![ScSpecUdtStructFieldV0 {
                    doc: sm("The x coordinate."),
                    name: sm("x"),
                    type_: ScSpecTypeDef::I32,
                }]
                .try_into()
                .unwrap(),
            }),
            ScSpecEntry::UdtUnionV0(ScSpecUdtUnionV0 {
                doc: sm("A shape."),
                lib: StringM::default(),
                name: sm("Shape"),
                cases: vec![ScSpecUdtUnionCaseV0::TupleV0(ScSpecUdtUnionCaseTupleV0 {
                    doc: sm("A circle with a radius."),
                    name: sm("Circle"),
                    type_: vec![ScSpecTypeDef::U32].try_into().unwrap(),
                })]
                .try_into()
                .unwrap(),
            }),
            ScSpecEntry::UdtEnumV0(ScSpecUdtEnumV0 {
                doc: sm("A color."),
                lib: StringM::default(),
                name: sm("Color"),
                cases: vec![ScSpecUdtEnumCaseV0 {
                    doc: sm("The color red."),
                    name: sm("Red"),
                    value: 1,
                }]
                .try_into()
                .unwrap(),
            }),
            ScSpecEntry::UdtErrorEnumV0(ScSpecUdtErrorEnumV0 {
                doc: sm("An error."),
                lib: StringM::default(),
                name: sm("Error"),
                cases: vec![ScSpecUdtErrorEnumCaseV0 {
                    doc: sm("It overflowed."),
                    name: sm("Overflow"),
                    value: 7,
                }]
                .try_into()
                .unwrap(),
            }),
            ScSpecEntry::EventV0(ScSpecEventV0 {
                doc: sm("Something was added."),
                lib: StringM::default(),
                name: sm("Added"),
                prefix_topics: vec!["added".try_into().unwrap()].try_into().unwrap(),
                params: vec![ScSpecEventParamV0 {
                    doc: sm("The sum."),
                    name: sm("sum"),
                    type_: ScSpecTypeDef::U64,
                    location: ScSpecEventParamLocationV0::Data,
                }]
                .try_into()
                .unwrap(),
                data_format: ScSpecEventDataFormat::SingleValue,
            }),
        ]
    }

    #[test]
    fn docs_appear() {
        let html = generate("my_contract", &entries()).unwrap();
        for doc in [
            "Adds things.",
            "The things to add.",
            "A point.",
            "The x coordinate.",
            "A shape.",
            "A circle with a radius.",
            "A color.",
            "The color red.",
            "An error.",
            "It overflowed.",
            "Something was added.",
            "The sum.",
        ] {
            assert!(html.contains(doc), "missing doc {doc:?}");
        }
        for sig in [
            "fn add(things: Vec&#60;u32&#62;) -&#62; u64",
            "struct Point {\n    x: i32,\n}",
            "Circle(u32)",
            "Red = 1",
            "Overflow = 7",
            "#[topics(&#34;added&#34;)]\nevent Added {\n    sum: u64,\n}",
        ] {
            assert!(html.contains(sig), "missing signature {sig:?}");
        }
        for link in [
            "href=\"#fn.add\"",
            "href=\"#struct.Point\"",
            "href=\"#union.Shape\"",
            "href=\"#enum.Color\"",
            "href=\"#error.Error\"",
            "href=\"#event.Added\"",
        ] {
            assert!(html.contains(link), "missing sidebar link {link:?}");
        }
        assert!(html.contains("<title>my_contract - Contract Docs</title>"));
        assert!(!html.contains("{{"));
    }

    #[test]
    fn spec_text_is_escaped() {
        let entries = vec![ScSpecEntry::UdtStructV0(ScSpecUdtStructV0 {
            doc: sm("<script>alert('doc')</script> &"),
            lib: StringM::default(),
            name: sm("<img src=x onerror=\"alert(1)\">"),
            fields: vec![ScSpecUdtStructFieldV0 {
                doc: sm("<b>field</b>"),
                name: sm("f"),
                type_: ScSpecTypeDef::I32,
            }]
            .try_into()
            .unwrap(),
        })];
        let html = generate("<name>", &entries).unwrap();
        assert!(!html.contains("<script>"));
        assert!(!html.contains("<img"));
        assert!(!html.contains("<b>"));
        assert!(!html.contains("<name>"));
        assert!(html.contains("&#60;script&#62;alert(&#39;doc&#39;)&#60;/script&#62; &#38;"));
        assert!(html.contains("&#60;img src=x onerror=&#34;alert(1)&#34;&#62;"));
        assert!(html.contains("&#60;b&#62;field&#60;/b&#62;"));
    }

    #[test]
    fn no_entries() {
        let html = generate("c", &[]).unwrap();
        assert!(html.contains("The contract spec has no entries."));
    }
}
