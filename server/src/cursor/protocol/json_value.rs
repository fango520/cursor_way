//! Common conversion for tool schemas, arguments and results on both Cursor transports.
use prost_types::value::Kind;
use serde_json::Value;

pub(crate) fn struct_json(value: &prost_types::Struct) -> Value {
    Value::Object(
        value
            .fields
            .iter()
            .map(|(key, value)| (key.clone(), prost_value(value)))
            .collect(),
    )
}

pub(crate) fn prost_value(value: &prost_types::Value) -> Value {
    match value.kind.as_ref() {
        None | Some(Kind::NullValue(_)) => Value::Null,
        // Struct stores every number as a double. Only recover integers where
        // adjacent integers remain distinguishable (e.g. a schema's minItems).
        Some(Kind::NumberValue(n)) if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 => {
            Value::from(*n as i64)
        }
        Some(Kind::NumberValue(n)) => Value::from(*n),
        Some(Kind::StringValue(text)) => Value::String(text.clone()),
        Some(Kind::BoolValue(flag)) => Value::Bool(*flag),
        Some(Kind::StructValue(fields)) => struct_json(fields),
        Some(Kind::ListValue(list)) => Value::Array(list.values.iter().map(prost_value).collect()),
    }
}
