//! The reviewed inventory of tools. Each entry reads one API route, and nothing here can name another.

use platform_domain::{Environment, Slug};
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// The size limit of a manifest at the API.
const MAX_MANIFEST_BYTES: usize = 4 * 1024;
const SLUG: &str = "^[a-z0-9]+(-[a-z0-9]+)*$";
const UUID: &str = "^[0-9a-fA-F]{8}(-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}$";

#[derive(Clone, Copy)]
pub enum Kind {
    Slug,
    Uuid,
    Environment,
    /// An exclusive cursor that the previous page returned.
    Cursor,
    /// 1 to 50, the page size that the API accepts.
    Limit,
    Manifest,
}

pub struct Param {
    pub name: &'static str,
    pub kind: Kind,
    pub required: bool,
    pub description: &'static str,
}

pub struct Tool {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    /// The API permission that decides whether a call succeeds.
    pub permission: &'static str,
    pub method: &'static str,
    /// Parameters in braces fill the path. Every other parameter becomes a query parameter.
    pub path: &'static str,
    pub params: &'static [Param],
}

const NAME: Param = Param {
    name: "name",
    kind: Kind::Slug,
    required: true,
    description: "Workload name.",
};
const LIMIT: Param = optional("limit", Kind::Limit, "Page size from 1 to 50.");

const fn optional(name: &'static str, kind: Kind, description: &'static str) -> Param {
    Param {
        name,
        kind,
        required: false,
        description,
    }
}

const fn after(name: &'static str) -> Param {
    optional(
        name,
        Kind::Cursor,
        "Exclusive cursor from the previous page.",
    )
}

/// Sorted by name, so that a listing is deterministic.
pub const TOOLS: [Tool; 12] = [
    Tool {
        name: "get_execution",
        title: "Read execution status",
        description: "Reads the execution state of a workload's latest intent and its local desired state. Success describes local state and no Azure resource.",
        permission: "reader",
        method: "GET",
        path: "/v1/workloads/{name}/execution",
        params: &[NAME],
    },
    Tool {
        name: "get_job_attempts",
        title: "Read job attempts",
        description: "Lists the attempts of one execution job with their outcome and failure class.",
        permission: "reader",
        method: "GET",
        path: "/v1/jobs/{job_id}/attempts",
        params: &[
            Param {
                name: "job_id",
                kind: Kind::Uuid,
                required: true,
                description: "Execution job ID.",
            },
            after("after_generation"),
            LIMIT,
        ],
    },
    Tool {
        name: "get_manifest",
        title: "Read manifest",
        description: "Reads the recorded manifest of a workload and its stream version.",
        permission: "reader",
        method: "GET",
        path: "/v1/workloads/{name}/manifest",
        params: &[NAME],
    },
    Tool {
        name: "get_workload",
        title: "Read workload",
        description: "Reads a workload's name and owner.",
        permission: "reader",
        method: "GET",
        path: "/v1/workloads/{name}",
        params: &[NAME],
    },
    Tool {
        name: "list_dead_letters",
        title: "List dead letters",
        description: "Lists execution jobs that stopped and need an operator. It cannot requeue them.",
        permission: "operator",
        method: "GET",
        path: "/v1/jobs/dead-letter",
        params: &[
            optional(
                "after_id",
                Kind::Uuid,
                "Exclusive cursor from the previous page.",
            ),
            LIMIT,
        ],
    },
    Tool {
        name: "list_events",
        title: "List workload events",
        description: "Lists the immutable event history of a workload in version order.",
        permission: "reader",
        method: "GET",
        path: "/v1/workloads/{name}/events",
        params: &[NAME, after("after_version"), LIMIT],
    },
    Tool {
        name: "list_evidence",
        title: "List audit evidence",
        description: "Lists audit evidence of a workload with the source class of every record.",
        permission: "governance_reader",
        method: "GET",
        path: "/v1/workloads/{name}/evidence",
        params: &[NAME, after("after"), LIMIT],
    },
    Tool {
        name: "list_jobs",
        title: "List execution jobs",
        description: "Lists the execution jobs of a workload in version order.",
        permission: "reader",
        method: "GET",
        path: "/v1/workloads/{name}/jobs",
        params: &[NAME, after("after_version"), LIMIT],
    },
    Tool {
        name: "list_plans",
        title: "List infrastructure plans",
        description: "Lists the offline infrastructure plans of a workload. A plan describes intended resources and no deployment.",
        permission: "reader",
        method: "GET",
        path: "/v1/workloads/{name}/azure-plans",
        params: &[NAME, after("after"), LIMIT],
    },
    Tool {
        name: "list_policy_evaluations",
        title: "List governance findings",
        description: "Lists offline policy evaluations of a workload's plans with every finding. They say nothing about deployed resources.",
        permission: "governance_reader",
        method: "GET",
        path: "/v1/workloads/{name}/policy-evaluations",
        params: &[NAME, after("after"), LIMIT],
    },
    Tool {
        name: "list_workloads",
        title: "List workloads",
        description: "Lists workloads that the configured identity may read, in name order.",
        permission: "reader",
        method: "GET",
        path: "/v1/workload-catalog",
        params: &[
            optional(
                "after",
                Kind::Slug,
                "Exclusive cursor from the previous page.",
            ),
            optional("owner", Kind::Slug, "Only workloads of this team."),
            optional(
                "environment",
                Kind::Environment,
                "Only workloads of this environment.",
            ),
            LIMIT,
        ],
    },
    Tool {
        name: "validate_manifest",
        title: "Validate manifest",
        description: "Checks a YAML manifest against the platform schema. It records nothing and does not decide ownership, version or duplicate names.",
        permission: "reader",
        method: "POST",
        path: "/v1/workload-manifests/validation",
        params: &[Param {
            name: "manifest",
            kind: Kind::Manifest,
            required: true,
            description: "YAML document of at most 4096 bytes.",
        }],
    },
];

pub fn find(name: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|tool| tool.name == name)
}

#[derive(Debug, Eq, PartialEq)]
pub struct Target {
    pub path: String,
    pub body: Option<String>,
}

impl Tool {
    pub fn schema(&self) -> Map<String, Value> {
        let properties: Map<_, _> = self
            .params
            .iter()
            .map(|param| (param.name.to_owned(), param.schema()))
            .collect();
        let required: Vec<_> = self
            .params
            .iter()
            .filter(|param| param.required)
            .map(|param| param.name)
            .collect();
        let schema = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object",
            "properties": properties, "required": required, "additionalProperties": false,
        });
        match schema {
            Value::Object(schema) => schema,
            _ => unreachable!("the literal is an object"),
        }
    }

    /// Validates every argument before it becomes part of a request. Accepted values consist of
    /// letters, digits and hyphens, so none of them can change the path or the query.
    pub fn target(&self, arguments: &Map<String, Value>) -> Result<Target, String> {
        if let Some(name) = arguments
            .keys()
            .find(|name| !self.params.iter().any(|param| param.name == *name))
        {
            let name: String = name
                .chars()
                .filter(|character| character.is_ascii_alphanumeric() || *character == '_')
                .take(32)
                .collect();
            return Err(format!("Argument {name} is not supported by this tool."));
        }
        let mut path = self.path.to_owned();
        let mut query = Vec::new();
        let mut body = None;
        for param in self.params {
            let Some(value) = arguments.get(param.name) else {
                if param.required {
                    return Err(format!("Argument {} is required.", param.name));
                }
                continue;
            };
            let value = param
                .read(value)
                .ok_or_else(|| format!("Argument {} is invalid.", param.name))?;
            let placeholder = format!("{{{}}}", param.name);
            if matches!(param.kind, Kind::Manifest) {
                body = Some(value);
            } else if path.contains(&placeholder) {
                path = path.replace(&placeholder, &value);
            } else {
                query.push(format!("{}={value}", param.name));
            }
        }
        if !query.is_empty() {
            path = format!("{path}?{}", query.join("&"));
        }
        Ok(Target { path, body })
    }
}

impl Param {
    fn schema(&self) -> Value {
        let mut schema = match self.kind {
            Kind::Slug => json!({"type": "string", "pattern": SLUG, "maxLength": 63}),
            Kind::Uuid => json!({"type": "string", "pattern": UUID}),
            Kind::Environment => {
                json!({"type": "string", "enum": Environment::ALL.map(Environment::as_str)})
            }
            Kind::Cursor => json!({"type": "integer", "minimum": 0}),
            Kind::Limit => json!({"type": "integer", "minimum": 1, "maximum": 50}),
            Kind::Manifest => {
                json!({"type": "string", "minLength": 1, "maxLength": MAX_MANIFEST_BYTES})
            }
        };
        schema["description"] = json!(self.description);
        schema
    }

    fn read(&self, value: &Value) -> Option<String> {
        match self.kind {
            Kind::Slug => Slug::parse(value.as_str()?.to_owned())
                .ok()
                .map(|slug| slug.to_string()),
            Kind::Uuid => {
                let text = value.as_str().filter(|text| text.len() == 36)?;
                let id = Uuid::try_parse(text).ok().filter(|id| !id.is_nil())?;
                Some(id.to_string())
            }
            Kind::Environment => {
                let environment: Environment = value.as_str()?.parse().ok()?;
                Some(environment.as_str().to_owned())
            }
            Kind::Cursor => value
                .as_i64()
                .filter(|number| *number >= 0)
                .map(|number| number.to_string()),
            Kind::Limit => value
                .as_i64()
                .filter(|number| (1..=50).contains(number))
                .map(|number| number.to_string()),
            Kind::Manifest => value
                .as_str()
                .filter(|text| !text.is_empty() && text.len() <= MAX_MANIFEST_BYTES)
                .map(str::to_owned),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(tool: &str, arguments: Value) -> Result<Target, String> {
        find(tool).unwrap().target(arguments.as_object().unwrap())
    }

    #[test]
    fn the_inventory_is_sorted_read_only_and_complete() {
        assert!(TOOLS.windows(2).all(|pair| pair[0].name < pair[1].name));
        for tool in &TOOLS {
            // Validation is the only POST, and the API records nothing for it.
            assert_eq!(tool.method == "POST", tool.name == "validate_manifest");
            assert!(tool.path.starts_with("/v1/"), "{}", tool.path);
            for part in tool.path.split('{').skip(1) {
                let name = part.split('}').next().unwrap();
                let param = tool.params.iter().find(|param| param.name == name);
                assert!(param.unwrap().required, "{name}");
            }
            let schema = tool.schema();
            assert_eq!(schema["additionalProperties"], false);
            assert_eq!(
                schema["properties"].as_object().unwrap().len(),
                tool.params.len()
            );
        }
    }

    #[test]
    fn the_document_lists_exactly_these_tools() {
        let document = include_str!("../../../docs/mcp.md");
        let section = document
            .split(
                "
## ",
            )
            .find(|part| part.starts_with("Tools"));
        let listed: Vec<_> = section
            .unwrap()
            .lines()
            .filter_map(|line| line.strip_prefix("| `"))
            .filter_map(|line| line.split_once("` | `"))
            .map(|(name, rest)| (name, rest.split('`').next().unwrap()))
            .collect();
        let expected: Vec<_> = TOOLS
            .iter()
            .map(|tool| (tool.name, tool.permission))
            .collect();
        assert_eq!(listed, expected);
    }

    #[test]
    fn arguments_fill_the_path_and_the_query() {
        assert_eq!(
            target(
                "list_jobs",
                json!({"name": "ledger", "after_version": 3, "limit": 10})
            ),
            Ok(Target {
                path: "/v1/workloads/ledger/jobs?after_version=3&limit=10".into(),
                body: None
            })
        );
        assert_eq!(
            target("validate_manifest", json!({"manifest": "a: b"})),
            Ok(Target {
                path: "/v1/workload-manifests/validation".into(),
                body: Some("a: b".into())
            })
        );
    }

    #[test]
    fn arguments_cannot_change_the_route() {
        for (tool, arguments) in [
            ("get_workload", json!({})),
            ("get_workload", json!({"name": "../audit/evidence"})),
            ("get_workload", json!({"name": "ledger/manifest"})),
            ("get_workload", json!({"name": "ledger?limit=1"})),
            ("get_workload", json!({"name": "Ledger"})),
            ("get_workload", json!({"name": 7})),
            ("get_workload", json!({"name": null})),
            (
                "get_workload",
                json!({"name": "ledger", "path": "/v1/session"}),
            ),
            (
                "get_workload",
                json!({"name": "ledger", "url": "http://example.com"}),
            ),
            ("list_jobs", json!({"name": "ledger", "limit": 0})),
            ("list_jobs", json!({"name": "ledger", "limit": 51})),
            ("list_jobs", json!({"name": "ledger", "limit": 1.5})),
            ("list_jobs", json!({"name": "ledger", "limit": "10"})),
            ("list_jobs", json!({"name": "ledger", "after_version": -1})),
            ("get_job_attempts", json!({"job_id": "dead-letter"})),
            (
                "get_job_attempts",
                json!({"job_id": "00000000-0000-0000-0000-000000000000"}),
            ),
            ("list_workloads", json!({"environment": "prod"})),
            ("validate_manifest", json!({"manifest": ""})),
            ("validate_manifest", json!({"manifest": "x".repeat(4097)})),
        ] {
            assert!(
                target(tool, arguments.clone()).is_err(),
                "{tool} {arguments}"
            );
        }
        assert!(find("sql").is_none() && find("shell").is_none());
    }
}
