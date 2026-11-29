//! A constrained reader for compiled Bicep templates. It resolves literals, `parameters`,
//! `variables`, `format`, `concat` and two-argument `resourceId`. Everything else stays unresolved
//! so that a rule depending on it is indeterminate. This is not an ARM interpreter.

use std::collections::BTreeMap;

use serde_json::Value;

const MAX_DEPTH: usize = 24;
const MAX_RESOURCES: usize = 100;
const MAX_TEXT: usize = 8 * 1024;
const MAX_STEPS: usize = 50_000;
const TEMPLATE_SCHEMA: &str =
    "https://schema.management.azure.com/schemas/2019-04-01/deploymentTemplate.json#";

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Null,
    Bool(bool),
    Number(String),
    Text(String),
    List(Vec<Node>),
    Object(BTreeMap<String, Node>),
    ResourceId { kind: String, name: String },
    Unresolved,
}

impl Node {
    /// ARM property names are case-insensitive, so keys are stored in lowercase. Two spellings of
    /// one name make the whole object unresolved.
    pub fn get(&self, key: &str) -> Option<&Node> {
        match self {
            Self::Object(fields) => fields.get(&key.to_ascii_lowercase()),
            Self::Unresolved => Some(self),
            _ => None,
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(value) => Some(value),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Resource {
    pub kind: String,
    pub name: String,
    pub location: Option<Node>,
    pub tags: Option<Node>,
    pub properties: Option<Node>,
}

impl Resource {
    pub fn is(&self, kind: &str) -> bool {
        self.kind.eq_ignore_ascii_case(kind)
    }

    /// The resource ID relative to its deployment scope, or `None` when the segments disagree.
    pub fn relative_id(&self) -> Option<String> {
        let mut parts = self.kind.split('/');
        let provider = parts.next()?;
        let types = parts.collect::<Vec<_>>();
        let names = self.name.split('/').collect::<Vec<_>>();
        let valid = |part: &&str| !part.is_empty() && !part.contains(['*', '?', '%', '\\']);
        if types.is_empty() || types.len() != names.len() || !names.iter().all(valid) {
            return None;
        }
        let path = types
            .iter()
            .zip(names)
            .map(|(kind, name)| format!("/{kind}/{name}"))
            .collect::<String>();
        Some(format!("/providers/{provider}{path}"))
    }
}

#[derive(Debug, Default)]
pub struct Graph {
    pub resources: Vec<Resource>,
    /// Location and reason for each construct the reader cannot evaluate.
    pub problems: Vec<(String, &'static str)>,
}

pub fn read(template: &Value, parameters: &Value) -> Graph {
    let mut graph = Graph::default();
    let values = parameters
        .get("parameters")
        .and_then(Value::as_object)
        .map(|fields| {
            fields
                .iter()
                .map(|(name, entry)| {
                    let value = entry
                        .as_object()
                        .filter(|entry| entry.len() == 1)
                        .and_then(|entry| entry.get("value"));
                    // Parameter files hold literals. Expressions in them are never evaluated.
                    (name.clone(), value.map_or(Node::Unresolved, literal))
                })
                .collect::<Vec<_>>()
        });
    match values {
        Some(values) => {
            if template.get("$schema").and_then(Value::as_str) != Some(TEMPLATE_SCHEMA) {
                graph.problem("", "unsupported template schema");
            }
            graph.template(template, values, "", 0);
        }
        None => graph.problem("", "missing parameter values"),
    }
    graph
}

fn literal(value: &Value) -> Node {
    convert(value, 0, &mut |text, _| {
        if text.starts_with('[') {
            Node::Unresolved
        } else {
            Node::Text(text.to_owned())
        }
    })
}

fn convert(value: &Value, depth: usize, text: &mut dyn FnMut(&str, usize) -> Node) -> Node {
    if depth > MAX_DEPTH {
        return Node::Unresolved;
    }
    match value {
        Value::Null => Node::Null,
        Value::Bool(value) => Node::Bool(*value),
        Value::Number(value) => Node::Number(value.to_string()),
        Value::String(value) => text(value, depth),
        Value::Array(items) => Node::List(
            items
                .iter()
                .map(|item| convert(item, depth + 1, text))
                .collect(),
        ),
        Value::Object(fields) => {
            let mut object = BTreeMap::new();
            for (key, value) in fields {
                let key = key.to_ascii_lowercase();
                // Property copy loops and computed names change which properties exist.
                if key.starts_with('[') || key == "copy" {
                    return Node::Unresolved;
                }
                let value = convert(value, depth + 1, text);
                if object.insert(key, value).is_some() {
                    return Node::Unresolved;
                }
            }
            Node::Object(object)
        }
    }
}

struct Scope<'a> {
    parameters: BTreeMap<String, Node>,
    variables: Option<&'a Value>,
    steps: usize,
}

impl Scope<'_> {
    fn resolve(&mut self, value: &Value, depth: usize) -> Node {
        self.steps += 1;
        if self.steps > MAX_STEPS {
            return Node::Unresolved;
        }
        convert(value, depth, &mut |text, depth| self.text(text, depth))
    }

    fn text(&mut self, value: &str, depth: usize) -> Node {
        self.steps += 1;
        if depth > MAX_DEPTH || self.steps > MAX_STEPS || value.len() > MAX_TEXT {
            return Node::Unresolved;
        }
        if let Some(escaped) = value.strip_prefix("[[") {
            return Node::Text(format!("[{escaped}"));
        }
        let Some(expression) = value
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        else {
            return Node::Text(value.to_owned());
        };
        let mut parser = Parser {
            rest: expression.trim_start(),
        };
        match parser.value(self, depth + 1) {
            Some(node) if parser.rest.trim().is_empty() => node,
            _ => Node::Unresolved,
        }
    }

    fn call(&mut self, name: &str, arguments: &[Node], depth: usize) -> Node {
        let texts = || arguments.iter().map(Node::text).collect::<Option<Vec<_>>>();
        match (name, arguments) {
            ("parameters", [Node::Text(name)]) => self
                .parameters
                .get(&name.to_ascii_lowercase())
                .cloned()
                .unwrap_or(Node::Unresolved),
            ("variables", [Node::Text(name)]) => self
                .variables
                .and_then(Value::as_object)
                .and_then(|fields| unique(fields, name))
                .map_or(Node::Unresolved, |value| self.resolve(value, depth + 1)),
            ("concat", [_, ..]) => {
                texts().map_or(Node::Unresolved, |parts| bounded(parts.concat()))
            }
            ("format", [_, ..]) => texts()
                .and_then(|parts| format_text(parts[0], &parts[1..]))
                .map_or(Node::Unresolved, bounded),
            ("resourceId", [Node::Text(kind), Node::Text(name)]) if kind.contains('/') => {
                Node::ResourceId {
                    kind: kind.clone(),
                    name: name.clone(),
                }
            }
            _ => Node::Unresolved,
        }
    }
}

fn bounded(value: String) -> Node {
    if value.len() > MAX_TEXT {
        Node::Unresolved
    } else {
        Node::Text(value)
    }
}

/// Supports plain `{n}` placeholders. Escaped braces and format specifiers stay unresolved.
fn format_text(pattern: &str, arguments: &[&str]) -> Option<String> {
    let mut output = String::new();
    let mut rest = pattern;
    while let Some((before, after)) = rest.split_once('{') {
        let (index, tail) = after.split_once('}')?;
        if before.contains('}') || !index.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        output.push_str(before);
        output.push_str(arguments.get(index.parse::<usize>().ok()?)?);
        if output.len() > MAX_TEXT {
            return None;
        }
        rest = tail;
    }
    if rest.contains('}') {
        return None;
    }
    output.push_str(rest);
    Some(output)
}

struct Parser<'a> {
    rest: &'a str,
}

impl Parser<'_> {
    fn value(&mut self, scope: &mut Scope<'_>, depth: usize) -> Option<Node> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.rest = self.rest.trim_start();
        if let Some(text) = self.rest.strip_prefix('\'') {
            return self.string(text);
        }
        let end = self
            .rest
            .find(|c: char| !c.is_ascii_alphanumeric())
            .filter(|end| *end > 0)?;
        let (name, rest) = self.rest.split_at(end);
        self.rest = rest.strip_prefix('(')?;
        let mut arguments = Vec::new();
        loop {
            self.rest = self.rest.trim_start();
            if let Some(rest) = self.rest.strip_prefix(')') {
                self.rest = rest;
                break;
            }
            arguments.push(self.value(scope, depth + 1)?);
            self.rest = self.rest.trim_start();
            if let Some(rest) = self.rest.strip_prefix(',') {
                self.rest = rest;
            } else if !self.rest.starts_with(')') {
                return None;
            }
        }
        // A property or index accessor after the call is unsupported.
        if self.rest.starts_with(['.', '[']) {
            return None;
        }
        Some(scope.call(name, &arguments, depth))
    }

    fn string<'b>(&mut self, start: &'b str) -> Option<Node>
    where
        Self: 'b,
    {
        let mut output = String::new();
        let mut rest = start;
        loop {
            let (before, after) = rest.split_once('\'')?;
            output.push_str(before);
            match after.strip_prefix('\'') {
                Some(next) => {
                    output.push('\'');
                    rest = next;
                }
                None => {
                    let consumed = self.rest.len() - after.len();
                    self.rest = &self.rest[consumed..];
                    return Some(bounded(output));
                }
            }
        }
    }
}

/// Case-insensitive lookup that fails when two spellings of one name exist.
fn unique<'a>(fields: &'a serde_json::Map<String, Value>, name: &str) -> Option<&'a Value> {
    let mut matches = fields
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(name));
    let (_, value) = matches.next()?;
    matches.next().is_none().then_some(value)
}

fn only_known(fields: &serde_json::Map<String, Value>, known: &[&str]) -> bool {
    let mut seen = Vec::new();
    fields.keys().all(|key| {
        let key = key.to_ascii_lowercase();
        let valid =
            known.iter().any(|name| name.eq_ignore_ascii_case(&key)) && !seen.contains(&key);
        seen.push(key);
        valid
    })
}

impl Graph {
    fn problem(&mut self, pointer: &str, reason: &'static str) {
        if self.problems.len() < MAX_RESOURCES {
            let pointer = if pointer.is_empty() { "/" } else { pointer };
            self.problems.push((pointer.to_owned(), reason));
        }
    }

    fn template(
        &mut self,
        template: &Value,
        values: Vec<(String, Node)>,
        pointer: &str,
        depth: usize,
    ) {
        let Some(fields) = template.as_object() else {
            return self.problem(pointer, "template is not an object");
        };
        if depth > 4 {
            return self.problem(pointer, "nested deployments exceed the supported depth");
        }
        let known = [
            "$schema",
            "languageVersion",
            "contentVersion",
            "metadata",
            "parameters",
            "variables",
            "resources",
            "outputs",
        ];
        if !only_known(fields, &known) {
            self.problem(pointer, "unsupported template section");
        }
        let mut scope = Scope {
            parameters: BTreeMap::new(),
            variables: unique(fields, "variables"),
            steps: 0,
        };
        self.parameters(unique(fields, "parameters"), values, &mut scope, pointer);
        let language_two = template.get("languageVersion").and_then(Value::as_str) == Some("2.0");
        let resources: Vec<(String, &Value)> = match unique(fields, "resources") {
            Some(Value::Array(items)) => items
                .iter()
                .enumerate()
                .map(|(index, item)| (format!("{pointer}/resources/{index}"), item))
                .collect(),
            Some(Value::Object(items)) if language_two => items
                .iter()
                .map(|(name, item)| (format!("{pointer}/resources/{name}"), item))
                .collect(),
            _ => return self.problem(pointer, "unsupported resource collection"),
        };
        for (pointer, resource) in resources {
            if self.resources.len() >= MAX_RESOURCES {
                return self.problem(&pointer, "too many resources");
            }
            self.resource(resource, &mut scope, &pointer, depth, language_two);
        }
    }

    fn parameters(
        &mut self,
        declared: Option<&Value>,
        values: Vec<(String, Node)>,
        scope: &mut Scope<'_>,
        pointer: &str,
    ) {
        let empty = serde_json::Map::new();
        let declared = declared.and_then(Value::as_object).unwrap_or(&empty);
        for (name, value) in values {
            let key = name.to_ascii_lowercase();
            match unique(declared, &name) {
                Some(definition) if parameter_valid(definition, &value) => {
                    if scope.parameters.insert(key, value).is_some() {
                        self.problem(pointer, "duplicate parameter value");
                    }
                }
                Some(_) => {
                    scope.parameters.insert(key, Node::Unresolved);
                    self.problem(pointer, "parameter value violates its declaration");
                }
                None => self.problem(pointer, "undeclared parameter value"),
            }
        }
        for (name, definition) in declared {
            let key = name.to_ascii_lowercase();
            if scope.parameters.contains_key(&key) {
                continue;
            }
            let value = match definition.get("defaultValue") {
                Some(default) => scope.resolve(default, 0),
                None => {
                    self.problem(pointer, "missing parameter value");
                    Node::Unresolved
                }
            };
            scope.parameters.insert(key, value);
        }
    }

    fn resource(
        &mut self,
        value: &Value,
        scope: &mut Scope<'_>,
        pointer: &str,
        depth: usize,
        language_two: bool,
    ) {
        let Some(fields) = value.as_object() else {
            return self.problem(pointer, "resource is not an object");
        };
        // A reference to an existing resource deploys nothing.
        if language_two && fields.get("existing") == Some(&Value::Bool(true)) {
            return;
        }
        let known = [
            "type",
            "apiVersion",
            "name",
            "location",
            "tags",
            "kind",
            "sku",
            "properties",
            "dependsOn",
            "metadata",
        ];
        if !only_known(fields, &known) {
            return self.problem(pointer, "unsupported resource construct");
        }
        let text = |scope: &mut Scope<'_>, key| {
            let node = unique(fields, key).map(|value| scope.resolve(value, 0));
            node.and_then(|node| node.text().map(str::to_owned))
        };
        let Some(kind) = fields
            .get("type")
            .and_then(Value::as_str)
            .filter(|kind| !kind.starts_with('['))
        else {
            return self.problem(pointer, "resource type is not a literal");
        };
        if kind.eq_ignore_ascii_case("Microsoft.Resources/deployments") {
            return self.nested(unique(fields, "properties"), scope, pointer, depth);
        }
        let Some(name) = text(scope, "name") else {
            return self.problem(pointer, "resource name cannot be resolved");
        };
        let mut node = |key| unique(fields, key).map(|value| scope.resolve(value, 0));
        let resource = Resource {
            kind: kind.to_owned(),
            name,
            location: node("location"),
            tags: node("tags"),
            properties: node("properties"),
        };
        let Some(id) = resource.relative_id() else {
            return self.problem(pointer, "resource name does not match its type");
        };
        let duplicate = |other: &Resource| {
            other
                .relative_id()
                .is_some_and(|other| other.eq_ignore_ascii_case(&id))
        };
        if self.resources.iter().any(duplicate) {
            return self.problem(pointer, "duplicate resource identity");
        }
        self.resources.push(resource);
    }

    fn nested(
        &mut self,
        properties: Option<&Value>,
        scope: &mut Scope<'_>,
        pointer: &str,
        depth: usize,
    ) {
        let Some(properties) = properties.and_then(Value::as_object) else {
            return self.problem(pointer, "nested deployment has no inline properties");
        };
        let known = [
            "expressionEvaluationOptions",
            "mode",
            "parameters",
            "template",
        ];
        let inner = properties
            .get("expressionEvaluationOptions")
            .and_then(|options| options.get("scope"))
            .and_then(Value::as_str)
            == Some("inner");
        let incremental = properties.get("mode").and_then(Value::as_str) == Some("Incremental");
        let template = properties.get("template");
        let (true, true, true, Some(template)) =
            (only_known(properties, &known), inner, incremental, template)
        else {
            return self.problem(pointer, "unsupported nested deployment");
        };
        let empty = serde_json::Map::new();
        let arguments = match properties.get("parameters") {
            None => &empty,
            Some(Value::Object(fields)) => fields,
            Some(_) => return self.problem(pointer, "unsupported nested deployment parameters"),
        };
        let values = arguments
            .iter()
            .map(|(name, entry)| {
                let value = entry
                    .as_object()
                    .filter(|entry| entry.len() == 1)
                    .and_then(|entry| entry.get("value"));
                let node = value.map_or(Node::Unresolved, |value| scope.resolve(value, 0));
                (name.clone(), node)
            })
            .collect();
        let pointer = format!("{pointer}/properties/template");
        self.template(template, values, &pointer, depth + 1);
    }
}

/// Unresolved values pass here because the rules that use them become indeterminate.
fn parameter_valid(definition: &Value, value: &Node) -> bool {
    let kind = definition.get("type").and_then(Value::as_str).unwrap_or("");
    let length = |name: &str| definition.get(name).and_then(Value::as_u64);
    match value {
        Node::Unresolved => true,
        Node::ResourceId { .. } => kind == "string",
        Node::Text(text) => {
            let size = text.encode_utf16().count() as u64;
            let allowed = definition
                .get("allowedValues")
                .and_then(Value::as_array)
                .is_none_or(|values| values.iter().any(|allowed| allowed == text.as_str()));
            kind == "string"
                && allowed
                && length("minLength").is_none_or(|limit| size >= limit)
                && length("maxLength").is_none_or(|limit| size <= limit)
        }
        Node::Object(_) => kind == "object",
        Node::List(_) => kind == "array",
        Node::Bool(_) => kind == "bool",
        Node::Number(_) => kind == "int",
        Node::Null => false,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn resolve(text: &str) -> Node {
        let variables = json!({"greeting": "[format('{0}-{1}', parameters('name'), 'x')]",
            "loop": "[variables('loop')]", "Twice": 1, "twice": 2});
        let mut scope = Scope {
            parameters: BTreeMap::from([("name".into(), Node::Text("ledger".into()))]),
            variables: Some(&variables),
            steps: 0,
        };
        scope.text(text, 0)
    }

    #[test]
    fn resolves_only_the_supported_expression_subset() {
        for (input, expected) in [
            ("plain", "plain"),
            ("[[escaped]", "[escaped]"),
            ("[parameters('name')]", "ledger"),
            ("[parameters('NAME')]", "ledger"),
            ("[variables('greeting')]", "ledger-x"),
            (
                "[format('{0}/{1}', format('pe-{0}', parameters('name')), 'blob')]",
                "pe-ledger/blob",
            ),
            ("[concat('it''s ', parameters('name'))]", "it's ledger"),
        ] {
            assert_eq!(resolve(input), Node::Text(expected.into()), "{input}");
        }
        assert_eq!(
            resolve("[resourceId('Microsoft.Storage/storageAccounts', parameters('name'))]"),
            Node::ResourceId {
                kind: "Microsoft.Storage/storageAccounts".into(),
                name: "ledger".into()
            }
        );
        for input in [
            "[parameters('missing')]",
            "[variables('loop')]",
            "[variables('twice')]",
            "[toLower('A')]",
            "[if(true(), 'a', 'b')]",
            "[Parameters('name')]",
            "[parameters('name').property]",
            "[environment().suffixes.storage]",
            "[parameters('name')] trailing]",
            "[format('{0:D}', 'x')]",
            "[format('{{0}}', 'x')]",
            "[format('{2}', 'x')]",
            "[format('{', 'x')]",
            "['unterminated]",
            "[parameters('name'),]",
            "[]",
        ] {
            assert_eq!(resolve(input), Node::Unresolved, "{input}");
        }
        let deep = format!("[{}'x'{}]", "concat(".repeat(60), ")".repeat(60));
        assert_eq!(resolve(&deep), Node::Unresolved);
    }

    fn template(resource: Value) -> Value {
        json!({"$schema": TEMPLATE_SCHEMA, "languageVersion": "2.0",
            "parameters": {"location": {"type": "string", "allowedValues": ["westeurope"]}},
            "resources": {"account": resource}})
    }

    fn graph(template: &Value, location: Value) -> Graph {
        read(
            template,
            &json!({"parameters": {"location": {"value": location}}}),
        )
    }

    fn account() -> Value {
        json!({"type": "Microsoft.Storage/storageAccounts", "apiVersion": "2023-05-01",
            "name": "stledger", "location": "[parameters('location')]", "properties": {}})
    }

    #[test]
    fn unsupported_template_constructs_become_problems() {
        let valid = graph(&template(account()), json!("westeurope"));
        assert!(valid.problems.is_empty());
        assert_eq!(valid.resources.len(), 1);
        assert_eq!(
            valid.resources[0].relative_id().unwrap(),
            "/providers/Microsoft.Storage/storageAccounts/stledger"
        );
        for (field, value) in [
            ("condition", json!(false)),
            ("copy", json!({"name": "loop", "count": 2})),
            ("scope", json!("/")),
            ("resourceGroup", json!("other")),
            ("subscriptionId", json!("other")),
            ("resources", json!([])),
            ("type", json!("[parameters('location')]")),
            ("name", json!("[reference('x').name]")),
            ("name", json!("a/b")),
            ("name", json!("*")),
            ("NAME", json!("other")),
            ("existing", json!("true")),
        ] {
            let mut resource = account();
            resource[field] = value;
            let result = graph(&template(resource), json!("westeurope"));
            assert!(!result.problems.is_empty(), "{field}");
            assert!(result.resources.is_empty(), "{field}");
        }
        for (field, value) in [
            ("functions", json!([])),
            ("$schema", json!("https://example.invalid")),
            ("resources", json!("none")),
        ] {
            let mut changed = template(account());
            changed[field] = value;
            assert!(
                !graph(&changed, json!("westeurope")).problems.is_empty(),
                "{field}"
            );
        }
        for location in [json!("eastus"), json!(1), json!(null)] {
            assert!(!graph(&template(account()), location).problems.is_empty());
        }
        let undeclared = json!({"parameters": {"other": {"value": 1}}});
        assert_eq!(read(&template(account()), &undeclared).problems.len(), 2);
        assert!(!read(&template(account()), &json!({})).problems.is_empty());
        let reference = json!({"parameters": {"location": {"reference": {"secretName": "x"}}}});
        let unresolved = read(&template(account()), &reference);
        assert_eq!(unresolved.resources[0].location, Some(Node::Unresolved));
    }

    #[test]
    fn nested_deployments_require_inline_inner_scope_templates() {
        let nested = json!({"type": "Microsoft.Resources/deployments", "apiVersion": "2025-04-01",
            "name": "[uniqueString('x')]", "properties": {
                "expressionEvaluationOptions": {"scope": "inner"}, "mode": "Incremental",
                "parameters": {"location": {"value": "[parameters('location')]"}},
                "template": template(account())}});
        let result = graph(&template(nested.clone()), json!("westeurope"));
        assert!(result.problems.is_empty(), "{:?}", result.problems);
        assert_eq!(
            result.resources[0].location,
            Some(Node::Text("westeurope".into()))
        );
        for (path, value) in [
            (
                "/properties/expressionEvaluationOptions/scope",
                json!("outer"),
            ),
            ("/properties/mode", json!("Complete")),
            ("/properties/template", json!(null)),
            ("/properties/parameters", json!([])),
        ] {
            let mut changed = nested.clone();
            *changed.pointer_mut(path).unwrap() = value;
            let result = graph(&template(changed), json!("westeurope"));
            assert!(!result.problems.is_empty(), "{path}");
        }
        let mut linked = nested.clone();
        linked["properties"]["templateLink"] = json!({"uri": "https://example.invalid"});
        assert!(
            !graph(&template(linked), json!("westeurope"))
                .problems
                .is_empty()
        );
        let mut deep = nested;
        for _ in 0..6 {
            let mut outer = deep.clone();
            outer["properties"]["template"] = template(deep);
            deep = outer;
        }
        assert!(
            !graph(&template(deep), json!("westeurope"))
                .problems
                .is_empty()
        );
        let mut items = serde_json::Map::new();
        for index in 0..=MAX_RESOURCES {
            let mut resource = account();
            resource["name"] = json!(format!("st{index}"));
            items.insert(format!("r{index}"), resource);
        }
        let mut large = template(account());
        large["resources"] = Value::Object(items);
        assert!(!graph(&large, json!("westeurope")).problems.is_empty());
    }

    #[test]
    fn ambiguous_property_names_and_copy_loops_stay_unresolved() {
        for properties in [
            json!({"publicNetworkAccess": "Disabled", "PublicNetworkAccess": "Enabled"}),
            json!({"copy": [{"name": "x", "count": 1, "input": 1}]}),
            json!({"[parameters('location')]": true}),
        ] {
            let mut resource = account();
            resource["properties"] = properties;
            let result = graph(&template(resource), json!("westeurope"));
            let properties = result.resources[0].properties.clone().unwrap();
            assert_eq!(properties, Node::Unresolved);
            assert_eq!(
                properties.get("publicNetworkAccess"),
                Some(&Node::Unresolved)
            );
        }
    }
}
