use prost_reflect::{
    DeserializeOptions, DynamicMessage, EnumDescriptor, FieldDescriptor, Kind, MessageDescriptor,
    ReflectMessage, SerializeOptions,
};
use serde_json::Value;

const WELL_KNOWN: &str = "google.protobuf";

#[derive(Clone, Copy)]
enum Way {
    ToSpec,
    ToProto,
}

pub fn to_json(message: &DynamicMessage) -> Result<Value, serde_json::Error> {
    let options = SerializeOptions::new()
        .stringify_64_bit_integers(false)
        .skip_default_fields(false);
    let mut json = message.serialize_with_options(serde_json::value::Serializer, &options)?;
    rename_fields(&message.descriptor(), &mut json, Way::ToSpec);
    Ok(json)
}

pub fn from_json(
    descriptor: MessageDescriptor,
    mut json: Value,
) -> Result<DynamicMessage, serde_json::Error> {
    rename_fields(&descriptor, &mut json, Way::ToProto);
    DynamicMessage::deserialize_with_options(descriptor, json, &DeserializeOptions::new())
}

fn rename_fields(descriptor: &MessageDescriptor, json: &mut Value, way: Way) {
    if descriptor.package_name() == WELL_KNOWN {
        return;
    }
    let Value::Object(fields) = json else {
        return;
    };
    for (name, value) in fields.iter_mut() {
        let field = descriptor
            .get_field_by_json_name(name)
            .or_else(|| descriptor.get_field_by_name(name));
        if let Some(field) = field {
            rename_field(&field, value, way);
        }
    }
}

fn rename_field(field: &FieldDescriptor, json: &mut Value, way: Way) {
    if field.is_map() {
        let Kind::Message(entry) = field.kind() else {
            return;
        };
        let kind = entry.map_entry_value_field().kind();
        if let Value::Object(entries) = json {
            entries
                .values_mut()
                .for_each(|value| rename_value(&kind, value, way));
        }
    } else if field.is_list() {
        if let Value::Array(values) = json {
            let kind = field.kind();
            values
                .iter_mut()
                .for_each(|value| rename_value(&kind, value, way));
        }
    } else {
        rename_value(&field.kind(), json, way);
    }
}

fn rename_value(kind: &Kind, json: &mut Value, way: Way) {
    match kind {
        Kind::Message(message) => rename_fields(message, json, way),
        Kind::Enum(described) => {
            if let Value::String(name) = json
                && let Some(renamed) = rename_enum(described, name, way)
            {
                *name = renamed;
            }
        }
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
        | Kind::Bytes => {}
    }
}

fn rename_enum(described: &EnumDescriptor, name: &str, way: Way) -> Option<String> {
    match way {
        Way::ToSpec => Some(spec_name(described, name)),
        Way::ToProto => described
            .values()
            .find(|value| spec_name(described, value.name()) == name)
            .map(|value| value.name().to_owned()),
    }
}

fn spec_name(described: &EnumDescriptor, value: &str) -> String {
    let prefix = format!("{}_", screaming(described.name()));
    let bare = value.strip_prefix(prefix.as_str()).unwrap_or(value);
    let mut words = bare.split('_').filter(|word| !word.is_empty());
    let mut spelled = words.next().map(str::to_lowercase).unwrap_or_default();
    for word in words {
        let mut letters = word.chars();
        if let Some(first) = letters.next() {
            spelled.push(first.to_ascii_uppercase());
            spelled.push_str(&letters.as_str().to_lowercase());
        }
    }
    spelled
}

fn screaming(name: &str) -> String {
    let mut spelled = String::with_capacity(name.len() + 4);
    for (index, letter) in name.chars().enumerate() {
        if letter.is_ascii_uppercase() && index > 0 {
            spelled.push('_');
        }
        spelled.push(letter.to_ascii_uppercase());
    }
    spelled
}
