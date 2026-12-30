//! Analysis baselines and repeat sends must not change when a map's random
//! hash seed changes. Delegate scalar and packed encoding to prost and handle
//! only message containers that actually contain maps.
use prost::{
    Message,
    encoding::{WireType, encode_key, encode_varint},
};
use prost_reflect::{DynamicMessage, FieldDescriptor, Kind, ReflectMessage, Value};

pub(super) fn has_maps(message: &DynamicMessage) -> bool {
    fn contains(value: &Value) -> bool {
        match value {
            Value::Map(_) => true,
            Value::Message(sub) => has_maps(sub),
            Value::List(list) => list.iter().any(contains),
            _ => false,
        }
    }
    message.fields().any(|(_, value)| contains(value))
}

fn append(field: &FieldDescriptor, message: DynamicMessage, out: &mut Vec<u8>) {
    let number = field.number();
    let data = encode(message);
    if field.is_group() {
        encode_key(number, WireType::StartGroup, out);
        out.extend_from_slice(&data);
        encode_key(number, WireType::EndGroup, out);
    } else {
        encode_key(number, WireType::LengthDelimited, out);
        encode_varint(data.len() as u64, out);
        out.extend_from_slice(&data);
    }
}

pub(super) fn encode(mut message: DynamicMessage) -> Vec<u8> {
    if !has_maps(&message) {
        return message.encode_to_vec();
    }
    let mut out = Vec::with_capacity(message.encoded_len());
    let mut scalar = DynamicMessage::new(message.descriptor());
    for (field, value) in message.take_fields() {
        match (value, field.kind()) {
            (Value::Map(map), Kind::Message(entry)) => {
                let mut items = map.into_iter().collect::<Vec<_>>();
                items.sort_unstable_by(|a, b| a.0.cmp(&b.0));
                let key_field = entry.map_entry_key_field();
                let value_field = entry.map_entry_value_field();
                for (key, value) in items {
                    let mut item = DynamicMessage::new(entry.clone());
                    item.set_field(&key_field, key.into());
                    item.set_field(&value_field, value);
                    append(&field, item, &mut out);
                }
            }
            (Value::Message(sub), _) => append(&field, sub, &mut out),
            (Value::List(items), Kind::Message(_)) => {
                for item in items {
                    if let Value::Message(sub) = item {
                        append(&field, sub, &mut out);
                    }
                }
            }
            (value, _) => {
                scalar.set_field(&field, value);
                scalar.encode_raw(&mut out);
                scalar.clear();
            }
        }
    }
    // Keep extensions and unknown fields untouched.
    message.encode_raw(&mut out);
    out
}
