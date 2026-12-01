use prost_reflect::{
    DeserializeOptions, DynamicMessage, EnumDescriptor, FieldDescriptor, Kind, MessageDescriptor,
    OneofDescriptor, ReflectMessage, SerializeOptions,
};
use serde_json::{Map, Value};

const WELL_KNOWN: &str = "google.protobuf";
const ANSWER: &str = "Answer";
const INTERSECTIONS: [&str; 2] = ["virtax.machine.Described", "virtax.machine.Matching"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Union {
    Tagged,
    Plain,
}

pub fn to_json(message: &DynamicMessage) -> Result<Value, serde_json::Error> {
    let options = SerializeOptions::new()
        .stringify_64_bit_integers(false)
        .skip_default_fields(false);
    let canonical = message.serialize_with_options(serde_json::value::Serializer, &options)?;
    Ok(spec(&message.descriptor(), canonical))
}

pub fn answer_to_json(message: &DynamicMessage) -> Result<Value, serde_json::Error> {
    let descriptor = message.descriptor();
    let chosen = descriptor
        .name()
        .ends_with(ANSWER)
        .then(|| alone(&descriptor))
        .flatten()
        .filter(|oneof| union(oneof) == Union::Tagged)
        .and_then(|oneof| oneof.fields().find(|case| message.has_field(case)))
        .map(|case| message.get_field(&case));
    match chosen.as_deref() {
        Some(prost_reflect::Value::Message(inner)) => to_json(inner),
        _ => to_json(message),
    }
}

pub fn from_json(
    descriptor: MessageDescriptor,
    json: Value,
) -> Result<DynamicMessage, serde_json::Error> {
    let canonical = proto(&descriptor, json);
    DynamicMessage::deserialize_with_options(descriptor, canonical, &DeserializeOptions::new())
}

fn well_known(descriptor: &MessageDescriptor) -> bool {
    descriptor.package_name() == WELL_KNOWN
}

fn oneofs(descriptor: &MessageDescriptor) -> impl Iterator<Item = OneofDescriptor> {
    descriptor.oneofs().filter(|oneof| !oneof.is_synthetic())
}

pub fn lone_oneof(descriptor: &MessageDescriptor) -> Option<OneofDescriptor> {
    alone(descriptor)
}

fn alone(descriptor: &MessageDescriptor) -> Option<OneofDescriptor> {
    let mut oneofs = oneofs(descriptor);
    let oneof = oneofs.next()?;
    let only = oneofs.next().is_none()
        && descriptor
            .fields()
            .all(|field| field.containing_oneof().is_some_and(|of| of == oneof));
    only.then_some(oneof)
}

fn union(oneof: &OneofDescriptor) -> Union {
    let messages = oneof
        .fields()
        .all(|case| matches!(case.kind(), Kind::Message(message) if !well_known(&message)));
    if messages {
        Union::Tagged
    } else {
        Union::Plain
    }
}

fn wrapped(descriptor: &MessageDescriptor) -> Option<FieldDescriptor> {
    let mut fields = descriptor.fields();
    let field = fields.next()?;
    let wraps = fields.next().is_none()
        && field.containing_oneof().is_none()
        && field.name() == snake(descriptor.name());
    wraps.then_some(field)
}

fn intersection(field: &FieldDescriptor) -> Option<MessageDescriptor> {
    match field.kind() {
        Kind::Message(message)
            if !field.is_list() && INTERSECTIONS.contains(&message.full_name()) =>
        {
            Some(message)
        }
        _ => None,
    }
}

fn own(descriptor: &MessageDescriptor, key: &str) -> bool {
    descriptor.get_field_by_json_name(key).is_some()
}

fn spec(descriptor: &MessageDescriptor, json: Value) -> Value {
    if well_known(descriptor) {
        return json;
    }
    let Value::Object(mut fields) = json else {
        return json;
    };
    let mut written = Map::new();
    let lone = alone(descriptor);
    for oneof in oneofs(descriptor) {
        let Some(case) = oneof
            .fields()
            .find(|case| fields.contains_key(case.json_name()))
        else {
            continue;
        };
        let value = fields.remove(case.json_name()).unwrap_or(Value::Null);
        let value = spec_field(&case, value);
        match (union(&oneof), lone.as_ref() == Some(&oneof)) {
            (Union::Tagged, _) => {
                if let Value::Object(inner) = value {
                    flatten(&mut written, inner);
                }
                written.insert(camel(oneof.name()), kebab(case.name()).into());
            }
            (Union::Plain, true) => {
                written.insert(case.json_name().to_owned(), value);
            }
            (Union::Plain, false) => {
                let mut chosen = Map::new();
                chosen.insert(case.json_name().to_owned(), value);
                written.insert(camel(oneof.name()), Value::Object(chosen));
            }
        }
    }
    for (key, value) in fields {
        match descriptor.get_field_by_json_name(&key) {
            Some(field) if intersection(&field).is_some() => {
                if let Value::Object(inner) = spec_field(&field, value) {
                    flatten(&mut written, inner);
                }
            }
            Some(field) => {
                written.insert(key, spec_field(&field, value));
            }
            None => {
                written.insert(key, value);
            }
        }
    }
    Value::Object(written)
}

fn flatten(into: &mut Map<String, Value>, from: Map<String, Value>) {
    for (key, value) in from {
        into.entry(key).or_insert(value);
    }
}

fn spec_field(field: &FieldDescriptor, json: Value) -> Value {
    each(field, json, &spec_kind)
}

fn each(field: &FieldDescriptor, json: Value, convert: &dyn Fn(&Kind, Value) -> Value) -> Value {
    if field.is_map() {
        let Kind::Message(entry) = field.kind() else {
            return json;
        };
        let kind = entry.map_entry_value_field().kind();
        match json {
            Value::Object(entries) => Value::Object(
                entries
                    .into_iter()
                    .map(|(key, value)| (key, convert(&kind, value)))
                    .collect(),
            ),
            other => other,
        }
    } else if field.is_list() {
        let kind = field.kind();
        match json {
            Value::Array(values) => Value::Array(
                values
                    .into_iter()
                    .map(|value| convert(&kind, value))
                    .collect(),
            ),
            other => other,
        }
    } else {
        convert(&field.kind(), json)
    }
}

fn spec_kind(kind: &Kind, json: Value) -> Value {
    match kind {
        Kind::Message(message) => {
            let written = spec(message, json);
            match (wrapped(message), written) {
                (Some(inner), Value::Object(mut fields)) => {
                    fields.remove(inner.json_name()).unwrap_or(Value::Null)
                }
                (_, written) => written,
            }
        }
        Kind::Enum(described) => match json {
            Value::String(name) => Value::String(spec_enum(described, &name)),
            other => other,
        },
        Kind::Double
        | Kind::Float
        | Kind::Int32
        | Kind::Int64
        | Kind::Uint32
        | Kind::Uint64
        | Kind::Sint32
        | Kind::Sint64
        | Kind::Fixed32
        | Kind::Fixed64
        | Kind::Sfixed32
        | Kind::Sfixed64
        | Kind::Bool
        | Kind::String
        | Kind::Bytes => json,
    }
}

fn proto(descriptor: &MessageDescriptor, json: Value) -> Value {
    if well_known(descriptor) {
        return json;
    }
    let Value::Object(mut fields) = json else {
        return json;
    };
    let mut canonical = Map::new();
    for field in descriptor.fields() {
        let Some(part) = intersection(&field) else {
            continue;
        };
        let inner: Map<String, Value> = part
            .fields()
            .filter(|of| !own(descriptor, of.json_name()))
            .filter_map(|of| {
                fields
                    .remove(of.json_name())
                    .map(|value| (of.json_name().to_owned(), value))
            })
            .collect();
        if !inner.is_empty() {
            canonical.insert(
                field.json_name().to_owned(),
                proto_field(&field, Value::Object(inner)),
            );
        }
    }
    let lone = alone(descriptor);
    for oneof in oneofs(descriptor) {
        let tag = camel(oneof.name());
        match (union(&oneof), lone.as_ref() == Some(&oneof)) {
            (Union::Tagged, _) => {
                let Some(Value::String(chosen)) = fields.get(&tag) else {
                    continue;
                };
                let Some(case) = oneof.fields().find(|case| kebab(case.name()) == *chosen) else {
                    continue;
                };
                fields.remove(&tag);
                let keys: Vec<String> = fields
                    .keys()
                    .filter(|key| !own(descriptor, key))
                    .cloned()
                    .collect();
                let inner: Map<String, Value> = keys
                    .into_iter()
                    .filter_map(|key| fields.remove(&key).map(|value| (key, value)))
                    .collect();
                canonical.insert(
                    case.json_name().to_owned(),
                    proto_field(&case, Value::Object(inner)),
                );
            }
            (Union::Plain, true) => {}
            (Union::Plain, false) => {
                let Some(Value::Object(chosen)) = fields.remove(&tag) else {
                    continue;
                };
                for (key, value) in chosen {
                    let case = oneof.fields().find(|case| case.json_name() == key);
                    let value = match &case {
                        Some(case) => proto_field(case, value),
                        None => value,
                    };
                    canonical.insert(key, value);
                }
            }
        }
    }
    for (key, value) in fields {
        let value = match descriptor.get_field_by_json_name(&key) {
            Some(field) => proto_field(&field, value),
            None => value,
        };
        canonical.insert(key, value);
    }
    Value::Object(canonical)
}

fn proto_field(field: &FieldDescriptor, json: Value) -> Value {
    each(field, json, &proto_kind)
}

fn proto_kind(kind: &Kind, json: Value) -> Value {
    match kind {
        Kind::Message(message) => match wrapped(message) {
            Some(inner) => {
                let mut fields = Map::new();
                fields.insert(inner.json_name().to_owned(), proto_field(&inner, json));
                Value::Object(fields)
            }
            None => proto(message, json),
        },
        Kind::Enum(described) => match json {
            Value::String(name) => Value::String(proto_enum(described, &name)),
            other => other,
        },
        Kind::Double
        | Kind::Float
        | Kind::Int32
        | Kind::Int64
        | Kind::Uint32
        | Kind::Uint64
        | Kind::Sint32
        | Kind::Sint64
        | Kind::Fixed32
        | Kind::Fixed64
        | Kind::Sfixed32
        | Kind::Sfixed64
        | Kind::Bool
        | Kind::String
        | Kind::Bytes => json,
    }
}

fn proto_enum(described: &EnumDescriptor, name: &str) -> String {
    described
        .values()
        .find(|value| spec_enum(described, value.name()) == name)
        .map_or_else(|| name.to_owned(), |value| value.name().to_owned())
}

fn spec_enum(described: &EnumDescriptor, value: &str) -> String {
    let prefix = format!("{}_", snake(described.name()).to_uppercase());
    kebab(value.strip_prefix(prefix.as_str()).unwrap_or(value))
}

fn kebab(name: &str) -> String {
    name.to_lowercase().replace('_', "-")
}

fn camel(name: &str) -> String {
    let mut words = name.split('_');
    let mut spelled = words.next().unwrap_or_default().to_owned();
    for word in words {
        let mut letters = word.chars();
        if let Some(first) = letters.next() {
            spelled.push(first.to_ascii_uppercase());
            spelled.push_str(letters.as_str());
        }
    }
    spelled
}

fn snake(name: &str) -> String {
    let mut spelled = String::with_capacity(name.len() + 4);
    for (index, letter) in name.chars().enumerate() {
        if letter.is_ascii_uppercase() && index > 0 {
            spelled.push('_');
        }
        spelled.push(letter.to_ascii_lowercase());
    }
    spelled
}

pub fn case_from_json(
    outer: MessageDescriptor,
    case: &FieldDescriptor,
    json: Value,
) -> Result<DynamicMessage, serde_json::Error> {
    let mut canonical = Map::new();
    canonical.insert(case.json_name().to_owned(), proto_field(case, json));
    DynamicMessage::deserialize_with_options(
        outer,
        Value::Object(canonical),
        &DeserializeOptions::new(),
    )
}
