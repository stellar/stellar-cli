//! Generates an offchain HTML page documenting a contract from its spec.
//!
//! Each item's signature is the Rust that soroban-spec-rust generates for it,
//! and its docs are the spec's docs. The spec is untrusted input. The template
//! escapes all text taken from it, because askama escapes every expression in
//! `.html` templates.

use askama::Template;
use soroban_spec_tools::sanitize;
use stellar_xdr::{ScSpecEntry, ScSpecUdtUnionCaseV0, StringM};

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error("generating rust for the spec: {0}")]
    Generate(String),
    #[error("parsing the rust generated for the spec: {0}")]
    Parse(#[from] syn::Error),
    #[error("the rust generated for the spec does not match the spec")]
    Mismatch,
    #[error(transparent)]
    Template(#[from] askama::Error),
}

/// The sections of the page, in the order soroban-spec-rust generates their
/// items, as (title, anchor prefix, item kind).
const SECTIONS: [(&str, &str, &str); 6] = [
    ("Functions", "fn", "Function"),
    ("Structs", "struct", "Struct"),
    ("Unions", "union", "Union"),
    ("Enums", "enum", "Enum"),
    ("Error Enums", "error", "Error Enum"),
    ("Events", "event", "Event"),
];

#[derive(Template)]
#[template(path = "contract_offchain_docs.html")]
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

/// Returns the name of the docs file for the package named `package`.
pub fn file_name(package: &str) -> String {
    format!("{package}-docs.html")
}

/// Returns an HTML page documenting the contract named `name` with the spec
/// `entries`, built by a soroban-sdk of major version `sdk_major_version`.
pub fn generate(
    name: &str,
    entries: &[ScSpecEntry],
    sdk_major_version: Option<u32>,
) -> Result<String, Error> {
    // Errors name entries of the spec, so sanitize them before they are
    // printed, as the spec is untrusted input.
    let tokens = soroban_spec_rust::generate_without_file(entries, sdk_major_version)
        .map_err(|e| Error::Generate(sanitize(&e.to_string())))?;
    let file: syn::File = syn::parse2(tokens)?;

    // soroban-spec-rust generates a trait holding every function, followed by
    // the other items, each kind in turn, in spec order.
    let mut items = file.items.into_iter();
    let Some(syn::Item::Trait(contract)) = items.next() else {
        return Err(Error::Mismatch);
    };
    let fn_signatures = contract.items.iter().map(|f| {
        let mut t = contract.clone();
        t.attrs.clear();
        t.items = vec![f.clone()];
        // Keep only the function from inside the trait's braces.
        let code = rust(syn::Item::Trait(t));
        let lines: Vec<&str> = code.lines().collect();
        lines[1..lines.len() - 1]
            .iter()
            .map(|l| l.strip_prefix("    ").unwrap_or(l))
            .collect::<Vec<_>>()
            .join("\n")
    });
    let signatures: Vec<String> = fn_signatures.chain(items.map(rust)).collect();

    let ordered: Vec<(usize, &ScSpecEntry)> = (0..SECTIONS.len())
        .flat_map(|i| {
            entries
                .iter()
                .filter(move |e| section(e) == i)
                .map(move |e| (i, e))
        })
        .collect();
    if ordered.len() != signatures.len() {
        return Err(Error::Mismatch);
    }

    let mut sections: Vec<Section> = SECTIONS
        .iter()
        .map(|&(title, prefix, kind)| Section {
            title,
            prefix,
            kind,
            items: Vec::new(),
        })
        .collect();
    for ((i, entry), signature) in ordered.into_iter().zip(signatures) {
        sections[i].items.push(item(entry, signature));
    }
    sections.retain(|s| !s.items.is_empty());
    Ok(Page { name, sections }.render()?)
}

/// Formats an item as Rust, naming the SDK's items as a contract imports them.
fn rust(item: syn::Item) -> String {
    let file = syn::File {
        shebang: None,
        attrs: Vec::new(),
        items: vec![item],
    };
    prettyplease::unparse(&file)
        .replace("soroban_sdk::", "")
        .trim_end()
        .to_string()
}

fn section(entry: &ScSpecEntry) -> usize {
    match entry {
        ScSpecEntry::FunctionV0(_) => 0,
        ScSpecEntry::UdtStructV0(_) => 1,
        ScSpecEntry::UdtUnionV0(_) => 2,
        ScSpecEntry::UdtEnumV0(_) => 3,
        ScSpecEntry::UdtErrorEnumV0(_) => 4,
        ScSpecEntry::EventV0(_) => 5,
    }
}

fn s<const N: u32>(s: &StringM<N>) -> String {
    s.to_utf8_string_lossy()
}

fn member<const N: u32, const D: u32>(name: &StringM<N>, doc: &StringM<D>) -> Member {
    Member {
        label: s(name),
        doc: s(doc),
    }
}

fn item(entry: &ScSpecEntry, signature: String) -> Item {
    let (name, doc, members_title, members) = match entry {
        ScSpecEntry::FunctionV0(f) => (
            s(&f.name),
            s(&f.doc),
            "Arguments",
            f.inputs.iter().map(|i| member(&i.name, &i.doc)).collect(),
        ),
        ScSpecEntry::UdtStructV0(st) => (
            s(&st.name),
            s(&st.doc),
            "Fields",
            st.fields.iter().map(|f| member(&f.name, &f.doc)).collect(),
        ),
        ScSpecEntry::UdtUnionV0(u) => (
            s(&u.name),
            s(&u.doc),
            "Cases",
            u.cases
                .iter()
                .map(|c| match c {
                    ScSpecUdtUnionCaseV0::VoidV0(c) => member(&c.name, &c.doc),
                    ScSpecUdtUnionCaseV0::TupleV0(c) => member(&c.name, &c.doc),
                })
                .collect(),
        ),
        ScSpecEntry::UdtEnumV0(e) => (
            s(&e.name),
            s(&e.doc),
            "Cases",
            e.cases.iter().map(|c| member(&c.name, &c.doc)).collect(),
        ),
        ScSpecEntry::UdtErrorEnumV0(e) => (
            s(&e.name),
            s(&e.doc),
            "Cases",
            e.cases.iter().map(|c| member(&c.name, &c.doc)).collect(),
        ),
        ScSpecEntry::EventV0(e) => (
            s(&e.name),
            s(&e.doc),
            "Params",
            e.params.iter().map(|p| member(&p.name, &p.doc)).collect(),
        ),
    };
    Item {
        name,
        signature,
        doc,
        members_title,
        members,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stellar_xdr::{
        ScSpecEventDataFormat, ScSpecEventParamLocationV0, ScSpecEventParamV0, ScSpecEventV0,
        ScSpecFunctionInputV0, ScSpecFunctionV0, ScSpecTypeDef, ScSpecTypeVec, ScSpecUdtEnumCaseV0,
        ScSpecUdtEnumV0, ScSpecUdtErrorEnumCaseV0, ScSpecUdtErrorEnumV0, ScSpecUdtStructFieldV0,
        ScSpecUdtStructV0, ScSpecUdtUnionCaseTupleV0, ScSpecUdtUnionV0, VecM,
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
        let html = generate("my_contract", &entries(), None).unwrap();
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
            "fn add(env: Env, things: Vec&#60;u32&#62;) -&#62; u64;",
            "pub struct Point {\n    pub x: i32,\n}",
            "pub enum Shape {\n    Circle(u32),\n}",
            "pub enum Color {\n    Red = 1,\n}",
            "pub enum Error {\n    Overflow = 7,\n}",
            "pub struct Added {\n    pub sum: u64,\n}",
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
            name: sm("P"),
            fields: vec![ScSpecUdtStructFieldV0 {
                doc: sm("<b>field</b>"),
                name: sm("f"),
                type_: ScSpecTypeDef::I32,
            }]
            .try_into()
            .unwrap(),
        })];
        let html = generate("<img src=x onerror=\"alert(1)\">", &entries, None).unwrap();
        assert!(!html.contains("<script>"));
        assert!(!html.contains("<img"));
        assert!(!html.contains("<b>"));
        assert!(html.contains("&#60;script&#62;alert(&#39;doc&#39;)&#60;/script&#62; &#38;"));
        assert!(html.contains("&#60;img src=x onerror=&#34;alert(1)&#34;&#62;"));
        assert!(html.contains("&#60;b&#62;field&#60;/b&#62;"));
    }

    #[test]
    fn non_identifier_name_is_an_error() {
        let entries = vec![ScSpecEntry::UdtStructV0(ScSpecUdtStructV0 {
            doc: StringM::default(),
            lib: StringM::default(),
            name: sm("<b>"),
            fields: VecM::default(),
        })];
        let err = generate("c", &entries, None).unwrap_err();
        assert!(matches!(err, Error::Generate(_)), "{err}");
    }

    #[test]
    fn no_entries() {
        let html = generate("c", &[], None).unwrap();
        assert!(html.contains("The contract spec has no entries."));
    }
}
