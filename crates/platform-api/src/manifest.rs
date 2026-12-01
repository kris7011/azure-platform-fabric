use std::{borrow::Cow, collections::BTreeMap};

use platform_domain::{Manifest, Slug, Workload};
use saphyr_parser::{Event, Parser, ScalarStyle, StrInput};

use crate::error::ErrorKind;

pub const API_VERSION: &str = "platform.fabric/v1";
pub const KIND: &str = "Workload";
const MAX_EVENTS: usize = 40;
const MAX_DEPTH: usize = 2;

type Mapping<'a> = BTreeMap<Cow<'a, str>, Node<'a>>;

/// Field values that have the manifest's structure and have not been validated as domain values.
#[derive(Debug, Eq, PartialEq)]
pub struct Fields {
    pub name: String,
    pub owner: String,
    pub environment: String,
}

impl Fields {
    pub fn validate(&self) -> Result<Manifest, ErrorKind> {
        Ok(Manifest {
            workload: Workload {
                name: Slug::parse(self.name.clone()).map_err(|_| ErrorKind::InvalidName)?,
                owner: Slug::parse(self.owner.clone()).map_err(|_| ErrorKind::InvalidOwner)?,
            },
            environment: self
                .environment
                .parse()
                .map_err(|_| ErrorKind::InvalidEnvironment)?,
        })
    }
}

enum Node<'a> {
    Text(Cow<'a, str>),
    Mapping(Mapping<'a>),
}

struct ManifestParser<'a> {
    parser: Parser<'a, StrInput<'a>>,
    remaining: usize,
}

impl<'a> ManifestParser<'a> {
    fn next(&mut self) -> Result<Event<'a>, ErrorKind> {
        if self.remaining == 0 {
            return Err(ErrorKind::InvalidYaml(
                "The manifest exceeds the limit of 40 YAML events.",
            ));
        }
        self.remaining -= 1;
        let (event, _) =
            self.parser
                .next_event()
                .and_then(Result::ok)
                .ok_or(ErrorKind::InvalidYaml(
                    "Provide one syntactically valid YAML document.",
                ))?;
        match event {
            Event::Alias(_)
            | Event::MappingStart(1.., _)
            | Event::MappingStart(_, Some(_))
            | Event::SequenceStart(1.., _)
            | Event::SequenceStart(_, Some(_))
            | Event::Scalar(_, _, 1.., _)
            | Event::Scalar(_, _, _, Some(_)) => Err(ErrorKind::InvalidYaml(
                "YAML aliases, anchors and explicit tags are unsupported.",
            )),
            _ => Ok(event),
        }
    }

    fn mapping(&mut self, depth: usize) -> Result<Mapping<'a>, ErrorKind> {
        if depth > MAX_DEPTH {
            return Err(ErrorKind::InvalidYaml(
                "The manifest allows at most two levels of mappings.",
            ));
        }
        let mut fields = BTreeMap::new();
        loop {
            let key = match self.next()? {
                Event::MappingEnd => return Ok(fields),
                Event::Scalar(
                    text,
                    ScalarStyle::Plain | ScalarStyle::SingleQuoted | ScalarStyle::DoubleQuoted,
                    _,
                    _,
                ) => text,
                _ => {
                    return Err(ErrorKind::InvalidYaml(
                        "Use scalar field names and mapping values as defined by the schema.",
                    ));
                }
            };
            if fields.contains_key(&key) {
                return Err(ErrorKind::InvalidYaml(
                    "Remove the duplicate YAML mapping key.",
                ));
            }
            let node = match self.next()? {
                Event::Scalar(ref text, ScalarStyle::Plain, _, _)
                    if matches!(text.as_ref(), "" | "~" | "null" | "Null" | "NULL") =>
                {
                    return Err(ErrorKind::InvalidYaml(
                        "Provide text for each manifest field. Quote literal null text.",
                    ));
                }
                Event::Scalar(
                    text,
                    ScalarStyle::Plain | ScalarStyle::SingleQuoted | ScalarStyle::DoubleQuoted,
                    _,
                    _,
                ) => Node::Text(text),
                Event::MappingStart(..) => Node::Mapping(self.mapping(depth + 1)?),
                _ => {
                    return Err(ErrorKind::InvalidYaml(
                        "Use plain or quoted text and mappings. Sequences and block scalars are unsupported.",
                    ));
                }
            };
            fields.insert(key, node);
        }
    }
}

fn text<'a>(
    fields: &mut Mapping<'a>,
    name: &str,
    error: &'static str,
) -> Result<Cow<'a, str>, ErrorKind> {
    match fields.remove(name) {
        Some(Node::Text(value)) if !value.is_empty() => Ok(value),
        _ => Err(ErrorKind::InvalidYaml(error)),
    }
}

pub fn parse(body: &[u8]) -> Result<Manifest, ErrorKind> {
    fields(body)?.validate()
}

/// Checks syntax, structure, version and kind. `Fields::validate` applies the domain rules.
pub fn fields(body: &[u8]) -> Result<Fields, ErrorKind> {
    let source = std::str::from_utf8(body)
        .map_err(|_| ErrorKind::InvalidYaml("The manifest must be UTF-8."))?;
    let mut parser = ManifestParser {
        parser: Parser::new_from_str(source),
        remaining: MAX_EVENTS,
    };
    if parser.next()? != Event::StreamStart
        || !matches!(parser.next()?, Event::DocumentStart(_))
        || !matches!(parser.next()?, Event::MappingStart(..))
    {
        return Err(ErrorKind::InvalidYaml(
            "Provide one YAML document with a top-level mapping.",
        ));
    }
    let mut root = parser.mapping(1)?;
    if parser.next()? != Event::DocumentEnd || parser.next()? != Event::StreamEnd {
        return Err(ErrorKind::InvalidYaml("Provide exactly one YAML document."));
    }

    if text(&mut root, "apiVersion", "Provide apiVersion as text.")? != API_VERSION {
        return Err(ErrorKind::UnsupportedManifestVersion);
    }
    if text(&mut root, "kind", "Provide kind as text.")? != KIND {
        return Err(ErrorKind::UnsupportedManifestKind);
    }
    let Some(Node::Mapping(mut metadata)) = root.remove("metadata") else {
        return Err(ErrorKind::InvalidYaml(
            "Provide a metadata mapping with name and owner.",
        ));
    };
    let Some(Node::Mapping(mut spec)) = root.remove("spec") else {
        return Err(ErrorKind::InvalidYaml(
            "Provide a spec mapping with environment.",
        ));
    };
    let name = text(&mut metadata, "name", "Provide metadata.name as text.")?;
    let owner = text(&mut metadata, "owner", "Provide metadata.owner as text.")?;
    let environment = text(
        &mut spec,
        "environment",
        "Provide spec.environment as text.",
    )?;
    for (remaining, message) in [
        (
            root,
            "Only apiVersion, kind, metadata and spec are allowed at the top level.",
        ),
        (metadata, "Only name and owner are allowed in metadata."),
        (spec, "Only environment is allowed in spec."),
    ] {
        if !remaining.is_empty() {
            return Err(ErrorKind::InvalidYaml(message));
        }
    }
    Ok(Fields {
        name: name.into_owned(),
        owner: owner.into_owned(),
        environment: environment.into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID: &str = "apiVersion: platform.fabric/v1\nkind: Workload\nmetadata: {name: ledger, owner: platform}\nspec: {environment: staging}\n";

    #[test]
    fn parses_versioned_workloads() {
        let manifest = parse(VALID.as_bytes()).unwrap();
        assert_eq!(manifest.workload.name.as_str(), "ledger");
        assert_eq!(manifest.workload.owner.as_str(), "platform");
        assert_eq!(manifest.environment.as_str(), "staging");
    }

    #[test]
    fn rejects_invalid_documents_fields_and_duplicate_keys() {
        for input in [
            "[".into(),
            "".into(),
            format!("{VALID}---\nother: document"),
            VALID.replace("name: ledger, ", ""),
            VALID.replace("owner: platform", "owner: null"),
            VALID.replace("owner: platform", "owner: platform, secret: unknown"),
            VALID.replace(
                "environment: staging",
                "environment: staging, command: example",
            ),
            format!("{VALID}extra: unknown\n"),
            format!("{VALID}kind: Workload\n"),
            VALID.replace("owner: platform", "owner: platform, 'owner': second"),
            VALID.replace(
                "owner: platform",
                "owner: platform, \"\\u006fwner\": second",
            ),
        ] {
            assert!(
                matches!(parse(input.as_bytes()), Err(ErrorKind::InvalidYaml(_))),
                "{input}"
            );
        }
        assert!(matches!(parse(&[0xFF]), Err(ErrorKind::InvalidYaml(_))));
    }

    #[test]
    fn rejects_unsupported_versions_kinds_and_invalid_domain_values() {
        for (old, new, expected) in [
            (
                "fabric/v1",
                "fabric/v2",
                ErrorKind::UnsupportedManifestVersion,
            ),
            (
                "kind: Workload",
                "kind: Cluster",
                ErrorKind::UnsupportedManifestKind,
            ),
            ("name: ledger", "name: Ledger", ErrorKind::InvalidName),
            (
                "owner: platform",
                "owner: platform--team",
                ErrorKind::InvalidOwner,
            ),
            (
                "environment: staging",
                "environment: preview",
                ErrorKind::InvalidEnvironment,
            ),
        ] {
            assert_eq!(parse(VALID.replace(old, new).as_bytes()), Err(expected));
        }
    }

    #[test]
    fn bounds_structure_and_rejects_yaml_indirection() {
        let wide = (0..25)
            .map(|index| format!("extra-{index}: text\n"))
            .collect::<String>();
        assert_eq!(
            parse(format!("{VALID}{wide}").as_bytes()),
            Err(ErrorKind::InvalidYaml(
                "The manifest exceeds the limit of 40 YAML events."
            ))
        );
        assert_eq!(
            parse(b"root: {nested: {too: deep}}"),
            Err(ErrorKind::InvalidYaml(
                "The manifest allows at most two levels of mappings."
            ))
        );
        for input in [
            VALID.replace("ledger", "&name ledger"),
            VALID.replace("ledger", "*name"),
            VALID.replace("ledger", "!!str ledger"),
            VALID.replace("ledger", "! ledger"),
            VALID.replace("spec: {", "spec: !fabric {"),
            VALID.replace("ledger", "[ledger]"),
        ] {
            assert!(
                matches!(parse(input.as_bytes()), Err(ErrorKind::InvalidYaml(_))),
                "{input}"
            );
        }
    }
}
