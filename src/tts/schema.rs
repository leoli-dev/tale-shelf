use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OptionSchema {
    pub fields: Vec<Field>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub value: String,
    pub label: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub key: String,
    pub label: String,
    #[serde(rename = "type")]
    pub kind: FieldType,
    pub default: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_length: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<Choice>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldType {
    Number,
    Integer,
    Enum,
    Boolean,
    String,
}
#[derive(Debug, Serialize)]
pub struct FieldError {
    pub key: String,
    pub message: &'static str,
}
pub fn validate(
    schema: &OptionSchema,
    input: &Value,
) -> Result<Map<String, Value>, Vec<FieldError>> {
    let Some(input) = input.as_object() else {
        return Err(vec![FieldError {
            key: String::new(),
            message: "参数须为对象",
        }]);
    };
    let mut errors = Vec::new();
    let mut output = Map::new();
    for key in input.keys() {
        if !schema.fields.iter().any(|f| &f.key == key) {
            errors.push(FieldError {
                key: "options".into(),
                message: "未知参数",
            });
        }
    }
    for field in &schema.fields {
        // A null schema default means omit the key, never send a JSON null.
        let value = match input.get(&field.key) {
            Some(value) => value,
            None if field.default.is_null() => continue,
            None => &field.default,
        };
        let valid = match field.kind {
            // Optional wire integers must be exact JSON integers before any
            // f64 conversion can round a fractional value into range.
            // With arbitrary_precision, -0 parses as i64 but cannot be
            // recorded as u64. Require unsigned syntax for nonnegative ranges.
            FieldType::Integer
                if field.default.is_null()
                    && (!value.is_i64()
                        || (field.min.is_some_and(|min| min >= 0.0) && !value.is_u64())) =>
            {
                false
            }
            FieldType::Number | FieldType::Integer => value.as_f64().is_some_and(|n| {
                n.is_finite()
                    && (!matches!(field.kind, FieldType::Integer) || n.fract() == 0.0)
                    && field.min.is_none_or(|v| n >= v)
                    && field.max.is_none_or(|v| n <= v)
                    && field.step.is_none_or(|step| {
                        let ticks = (n - field.min.unwrap_or(0.0)) / step;
                        step.is_finite()
                            && step > 0.0
                            && ticks.is_finite()
                            && (ticks - ticks.round()).abs() <= 1e-8
                    })
            }),
            FieldType::Enum => value
                .as_str()
                .is_some_and(|v| field.choices.iter().any(|c| c.value == v)),
            FieldType::Boolean => value.is_boolean(),
            FieldType::String => value
                .as_str()
                .is_some_and(|v| field.max_length.is_none_or(|max| v.chars().count() <= max)),
        };
        if valid {
            output.insert(field.key.clone(), value.clone());
        } else {
            errors.push(FieldError {
                key: field.key.clone(),
                message: "参数类型或范围无效",
            });
        }
    }
    if errors.is_empty() {
        Ok(output)
    } else {
        Err(errors)
    }
}

// Catalog snapshots can predate the installed adapter. Read the current
// VoiceStudio contract even before the next administrator refresh. Stored
// defaults and preset/job selections remain separate and are never rewritten.
pub(crate) fn model(row: &sqlx::sqlite::SqliteRow) -> Result<OptionSchema, crate::http::ApiError> {
    use sqlx::Row;
    if row.get::<&str, _>("provider_kind") == "voicestudio" {
        Ok(super::adapters::voicestudio::options(row.get("model_key")))
    } else {
        serde_json::from_str(row.get("option_schema_json")).map_err(crate::library::internal)
    }
}

pub(crate) fn model_error(kind: &str, errors: Vec<FieldError>) -> crate::http::ApiError {
    if kind == "voicestudio" {
        crate::http::ApiError::new(
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_FAILED",
            super::adapters::voicestudio::parameter_message(&errors),
            crate::http::RequestId,
        )
        .with_field_errors(errors)
    } else {
        crate::library::invalid().with_field_errors(errors)
    }
}
