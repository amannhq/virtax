use prost_reflect::{
    DeserializeOptions, DynamicMessage, EnumDescriptor, FieldDescriptor, Kind, MessageDescriptor,
    OneofDescriptor, ReflectMessage, SerializeOptions,
};
use serde_json::{Map, Value};

const WELL_KNOWN: &str = "google.protobuf";
const ANSWER: &str = "Answer";
const KIND: &str = "kind";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Union {
    Tagged,
    Plain,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Chosen {
    Value,
    Name,
    Keyed,
}

struct Nested {
    oneof: &'static str,
    tag: &'static str,
    kept: Option<&'static [&'static str]>,
    untagged: Option<&'static str>,
}

const KINDED: [&str; 3] = [
    "virtax.cluster.Control",
    "virtax.cluster.Ingress",
    "virtax.cluster.Worker",
];

const FLATTENED_TYPES: [&str; 2] = ["virtax.machine.Described", "virtax.machine.Matching"];

const FLATTENED_FIELDS: [&str; 8] = [
    "virtax.control.machine.CreateRequest.start",
    "virtax.cluster.Member.node",
    "virtax.control.inside.ExecStart.exec",
    "virtax.machine.Inside.run",
    "virtax.machine.Inside.environment",
    "virtax.machine.FromOci.size",
    "virtax.machine.FromOci.inside",
    "virtax.machine.FromEfi.size",
];

const VALUES: [(&str, &[(&str, Chosen)]); 6] = [
    (
        "virtax.control.access.MeAnswer.with",
        &[("session", Chosen::Name), ("key", Chosen::Value)],
    ),
    (
        "virtax.machine.PortOrRange.port_or_range",
        &[("port", Chosen::Value), ("ports", Chosen::Value)],
    ),
    (
        "virtax.machine.Egress.egress",
        &[("everything", Chosen::Value), ("rules", Chosen::Value)],
    ),
    (
        "virtax.machine.EnvValue.env_value",
        &[("value", Chosen::Value), ("secret", Chosen::Value)],
    ),
    (
        "virtax.control.disk.Credentials.password",
        &[("text", Chosen::Value), ("secret", Chosen::Value)],
    ),
    (
        "virtax.control.host.CertificateChoice.choice",
        &[("certificate", Chosen::Value), ("issuer", Chosen::Keyed)],
    ),
];

const WRAPPERS: [&str; 1] = ["virtax.machine.AddressBlocks"];

const NESTED: [Nested; 3] = [
    Nested {
        oneof: "virtax.cluster.Host.dns",
        tag: "by",
        kept: None,
        untagged: None,
    },
    Nested {
        oneof: "virtax.cluster.Certificate.source",
        tag: KIND,
        kept: None,
        untagged: None,
    },
    Nested {
        oneof: "virtax.machine.Start.from",
        tag: KIND,
        kept: Some(&["disk", "point"]),
        untagged: Some("point"),
    },
];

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

pub fn case_from_json(
    outer: MessageDescriptor,
    case: &FieldDescriptor,
    json: Value,
) -> Result<DynamicMessage, serde_json::Error> {
    DynamicMessage::deserialize_with_options(
        outer,
        keyed(case.json_name(), proto_field(case, json)),
        &DeserializeOptions::new(),
    )
}

pub fn lone_oneof(descriptor: &MessageDescriptor) -> Option<OneofDescriptor> {
    alone(descriptor)
}

fn well_known(descriptor: &MessageDescriptor) -> bool {
    descriptor.package_name() == WELL_KNOWN
}

fn kinded(descriptor: &MessageDescriptor) -> bool {
    KINDED.contains(&descriptor.full_name())
}

fn oneofs(descriptor: &MessageDescriptor) -> impl Iterator<Item = OneofDescriptor> {
    descriptor.oneofs().filter(|oneof| !oneof.is_synthetic())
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

fn values(oneof: &OneofDescriptor) -> Option<&'static [(&'static str, Chosen)]> {
    VALUES
        .iter()
        .find(|(name, _)| *name == oneof.full_name())
        .map(|(_, cases)| *cases)
}

fn nested(oneof: &OneofDescriptor) -> Option<&'static Nested> {
    NESTED
        .iter()
        .find(|nested| nested.oneof == oneof.full_name())
}

fn chosen(cases: &[(&str, Chosen)], case: &FieldDescriptor) -> Chosen {
    cases
        .iter()
        .find(|(name, _)| *name == case.name())
        .map_or(Chosen::Value, |(_, chosen)| *chosen)
}

fn wrapped(descriptor: &MessageDescriptor) -> Option<FieldDescriptor> {
    let mut fields = descriptor.fields();
    let field = fields.next()?;
    let wraps = fields.next().is_none()
        && field.containing_oneof().is_none()
        && (field.name() == snake(descriptor.name()) || WRAPPERS.contains(&descriptor.full_name()));
    wraps.then_some(field)
}

fn flattened(field: &FieldDescriptor) -> Option<MessageDescriptor> {
    match field.kind() {
        Kind::Message(message)
            if !field.is_list()
                && (FLATTENED_TYPES.contains(&message.full_name())
                    || FLATTENED_FIELDS.contains(&field.full_name())) =>
        {
            Some(message)
        }
        _ => None,
    }
}

fn own(descriptor: &MessageDescriptor, key: &str) -> bool {
    descriptor.get_field_by_json_name(key).is_some()
}

fn in_oneof(field: &FieldDescriptor) -> bool {
    field
        .containing_oneof()
        .is_some_and(|oneof| !oneof.is_synthetic())
}

fn spec_keys(descriptor: &MessageDescriptor) -> Vec<String> {
    let mut keys = Vec::new();
    if kinded(descriptor) {
        keys.push(KIND.to_owned());
    }
    let lone = alone(descriptor);
    for oneof in oneofs(descriptor) {
        let tagged =
            values(&oneof).is_none() && nested(&oneof).is_none() && union(&oneof) == Union::Tagged;
        if tagged {
            keys.push(camel(oneof.name()));
            for case in oneof.fields() {
                if let Kind::Message(message) = case.kind() {
                    keys.extend(spec_keys(&message));
                }
            }
        } else if let Some(nested) = nested(&oneof) {
            keys.push(camel(oneof.name()));
            if let Some(kept) = nested.kept {
                for case in oneof.fields() {
                    if let Kind::Message(message) = case.kind() {
                        keys.extend(
                            spec_keys(&message)
                                .into_iter()
                                .filter(|key| !kept.contains(&key.as_str())),
                        );
                    }
                }
            }
        } else if lone.as_ref() == Some(&oneof) && values(&oneof).is_none() {
            keys.extend(oneof.fields().map(|case| case.json_name().to_owned()));
        } else {
            keys.push(camel(oneof.name()));
        }
    }
    for field in descriptor.fields().filter(|field| !in_oneof(field)) {
        match flattened(&field) {
            Some(part) => keys.extend(spec_keys(&part)),
            None => keys.push(field.json_name().to_owned()),
        }
    }
    keys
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
        let is_lone = lone.as_ref() == Some(&oneof);
        if let Some(cases) = values(&oneof) {
            let value = match chosen(cases, &case) {
                Chosen::Value => value,
                Chosen::Name => Value::String(kebab(case.name())),
                Chosen::Keyed => keyed(case.json_name(), value),
            };
            if is_lone {
                return value;
            }
            written.insert(camel(oneof.name()), value);
            continue;
        }
        if let Some(nested) = nested(&oneof) {
            let mut inner = Map::new();
            if nested.untagged != Some(case.name()) {
                inner.insert(nested.tag.to_owned(), kebab(case.name()).into());
            }
            if let Value::Object(parts) = value {
                for (key, part) in parts {
                    match nested.kept {
                        Some(kept) if !kept.contains(&key.as_str()) => {
                            written.entry(key).or_insert(part);
                        }
                        _ => {
                            inner.insert(key, part);
                        }
                    }
                }
            }
            written.insert(camel(oneof.name()), Value::Object(inner));
            continue;
        }
        match (union(&oneof), is_lone) {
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
                written.insert(camel(oneof.name()), keyed(case.json_name(), value));
            }
        }
    }
    for (key, value) in fields {
        match descriptor.get_field_by_json_name(&key) {
            Some(field) if flattened(&field).is_some() => {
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
    if kinded(descriptor) {
        written
            .entry(KIND)
            .or_insert_with(|| kebab(&snake(descriptor.name())).into());
    }
    Value::Object(written)
}

fn keyed(key: &str, value: Value) -> Value {
    let mut fields = Map::new();
    fields.insert(key.to_owned(), value);
    Value::Object(fields)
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
    if let Some(oneof) = alone(descriptor)
        && let Some(cases) = values(&oneof)
    {
        return proto_value(&oneof, cases, json).map_or_else(
            || Value::Object(Map::new()),
            |(key, value)| keyed(&key, value),
        );
    }
    let Value::Object(mut fields) = json else {
        return json;
    };
    if kinded(descriptor) {
        fields.remove(KIND);
    }
    let mut canonical = Map::new();
    for field in descriptor.fields() {
        let Some(part) = flattened(&field) else {
            continue;
        };
        let inner: Map<String, Value> = spec_keys(&part)
            .into_iter()
            .filter(|key| !own(descriptor, key))
            .filter_map(|key| fields.remove(&key).map(|value| (key, value)))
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
        let name = camel(oneof.name());
        if let Some(cases) = values(&oneof) {
            if let Some(value) = fields.remove(&name)
                && let Some((key, value)) = proto_value(&oneof, cases, value)
            {
                canonical.insert(key, value);
            }
            continue;
        }
        if let Some(nested) = nested(&oneof) {
            if let Some((key, value)) = proto_nested(descriptor, &oneof, nested, &mut fields) {
                canonical.insert(key, value);
            }
            continue;
        }
        match (union(&oneof), lone.as_ref() == Some(&oneof)) {
            (Union::Tagged, _) => {
                let Some(Value::String(tag)) = fields.get(&name) else {
                    continue;
                };
                let Some(case) = oneof.fields().find(|case| kebab(case.name()) == *tag) else {
                    continue;
                };
                fields.remove(&name);
                let inner = foreign(descriptor, &mut fields);
                canonical.insert(
                    case.json_name().to_owned(),
                    proto_field(&case, Value::Object(inner)),
                );
            }
            (Union::Plain, true) => {}
            (Union::Plain, false) => {
                let Some(Value::Object(chosen)) = fields.remove(&name) else {
                    continue;
                };
                for (key, value) in chosen {
                    let value = match oneof.fields().find(|case| case.json_name() == key) {
                        Some(case) => proto_field(&case, value),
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

fn foreign(descriptor: &MessageDescriptor, fields: &mut Map<String, Value>) -> Map<String, Value> {
    let keys: Vec<String> = fields
        .keys()
        .filter(|key| !own(descriptor, key))
        .cloned()
        .collect();
    keys.into_iter()
        .filter_map(|key| fields.remove(&key).map(|value| (key, value)))
        .collect()
}

fn proto_nested(
    descriptor: &MessageDescriptor,
    oneof: &OneofDescriptor,
    nested: &Nested,
    fields: &mut Map<String, Value>,
) -> Option<(String, Value)> {
    let Some(Value::Object(mut inner)) = fields.remove(&camel(oneof.name())) else {
        return None;
    };
    let case = match inner.remove(nested.tag) {
        Some(Value::String(tag)) => oneof.fields().find(|case| kebab(case.name()) == tag),
        _ => nested
            .untagged
            .and_then(|untagged| oneof.fields().find(|case| case.name() == untagged)),
    }?;
    if nested.kept.is_some() {
        inner.extend(foreign(descriptor, fields));
    }
    Some((
        case.json_name().to_owned(),
        proto_field(&case, Value::Object(inner)),
    ))
}

fn proto_value(
    oneof: &OneofDescriptor,
    cases: &[(&str, Chosen)],
    json: Value,
) -> Option<(String, Value)> {
    let named = oneof.fields().find(|case| {
        chosen(cases, case) == Chosen::Name && json == Value::String(kebab(case.name()))
    });
    if let Some(case) = named {
        return Some((case.json_name().to_owned(), Value::Bool(true)));
    }
    let keyed = oneof.fields().find(|case| {
        chosen(cases, case) == Chosen::Keyed
            && json
                .as_object()
                .is_some_and(|fields| fields.len() == 1 && fields.contains_key(case.json_name()))
    });
    if let Some(case) = keyed {
        let value = json
            .as_object()
            .and_then(|fields| fields.get(case.json_name()))
            .cloned()
            .unwrap_or_default();
        return Some((case.json_name().to_owned(), proto_field(&case, value)));
    }
    let fitting = oneof
        .fields()
        .find(|case| chosen(cases, case) == Chosen::Value && fits(case, &json))?;
    Some((fitting.json_name().to_owned(), proto_field(&fitting, json)))
}

fn fits(case: &FieldDescriptor, json: &Value) -> bool {
    match (case.kind(), json) {
        (Kind::Bool, Value::Bool(_))
        | (Kind::String | Kind::Bytes | Kind::Enum(_), Value::String(_))
        | (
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
            | Kind::Sfixed64,
            Value::Number(_),
        ) => true,
        (Kind::Message(message), Value::Array(_)) => {
            wrapped(&message).is_some_and(|inner| inner.is_list())
        }
        (Kind::Message(message), Value::Object(_)) => wrapped(&message).is_none(),
        _ => false,
    }
}

fn proto_field(field: &FieldDescriptor, json: Value) -> Value {
    each(field, json, &proto_kind)
}

fn proto_kind(kind: &Kind, json: Value) -> Value {
    match kind {
        Kind::Message(message) => match wrapped(message) {
            Some(inner) => keyed(inner.json_name(), proto_field(&inner, json)),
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

#[cfg(test)]
mod tests {
    use prost_reflect::DescriptorPool;

    use super::*;

    fn pool() -> DescriptorPool {
        DescriptorPool::decode(crate::api::DESCRIPTORS).expect("the control API is described")
    }

    fn oneof(pool: &DescriptorPool, full_name: &str) -> Option<OneofDescriptor> {
        let (message, name) = full_name.rsplit_once('.')?;
        pool.get_message_by_name(message)?
            .oneofs()
            .find(|oneof| oneof.name() == name)
    }

    #[test]
    fn every_exception_names_what_the_control_api_has() {
        let pool = pool();
        for message in KINDED
            .iter()
            .chain(FLATTENED_TYPES.iter())
            .chain(WRAPPERS.iter())
        {
            assert!(pool.get_message_by_name(message).is_some(), "{message}");
        }
        for field in FLATTENED_FIELDS {
            let (message, name) = field.rsplit_once('.').expect("a field has a message");
            let found = pool
                .get_message_by_name(message)
                .and_then(|message| message.get_field_by_name(name));
            assert!(found.is_some(), "{field}");
        }
        for (name, cases) in VALUES {
            let found = oneof(&pool, name).unwrap_or_else(|| panic!("{name}"));
            for (case, _) in cases {
                assert!(
                    found.fields().any(|field| field.name() == *case),
                    "{name}.{case}"
                );
            }
        }
        for nested in &NESTED {
            assert!(oneof(&pool, nested.oneof).is_some(), "{}", nested.oneof);
        }
    }
}
