//! Compares the interface file with the Rust types. Reads just enough Varlink for that.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use crate::INTERFACE;
use crate::types::{
    Channel, Device, Direction, Gauge, Light, Look, NewValue, Orbit, Overlay, Panel, Role, Screen,
    Segment, Sensor, SensorRef, Setting, State, Stop, Zone,
};

#[derive(Debug, Clone, PartialEq)]
pub enum Type {
    Bool,
    Int,
    Float,
    Text,
    Named(String),
    Optional(Box<Type>),
    List(Box<Type>),
    Choice(Vec<String>),
    Struct(BTreeMap<String, Type>),
}

pub struct Method {
    pub input: Type,
    pub output: Type,
}

pub struct Interface {
    types: BTreeMap<String, Type>,
    pub methods: BTreeMap<String, Method>,
}

struct Tokens(std::vec::IntoIter<String>);

impl Tokens {
    fn new(text: &str) -> Self {
        let mut tokens = Vec::new();
        for line in text.lines() {
            let mut line = line.split('#').next().unwrap().to_string();
            for symbol in ["->", "[]", "?", "(", ")", ":", ","] {
                line = line.replace(symbol, &format!(" {symbol} "));
            }
            tokens.extend(line.split_whitespace().map(String::from));
        }
        Self(tokens.into_iter())
    }

    fn next(&mut self) -> String {
        self.0.next().expect("the interface file ends early")
    }

    fn expect(&mut self, token: &str) {
        assert_eq!(self.next(), token);
    }

    fn read_type(&mut self) -> Type {
        match self.next().as_str() {
            "bool" => Type::Bool,
            "int" => Type::Int,
            "float" => Type::Float,
            "string" => Type::Text,
            "?" => Type::Optional(self.read_type().into()),
            "[]" => Type::List(self.read_type().into()),
            "(" => self.read_fields(),
            name => Type::Named(name.into()),
        }
    }

    /// The rest of a struct or a choice, after its opening bracket.
    fn read_fields(&mut self) -> Type {
        let mut fields = BTreeMap::new();
        let mut choices = Vec::new();
        loop {
            let name = self.next();
            if name == ")" {
                break;
            }
            match self.next().as_str() {
                ":" => {
                    fields.insert(name, self.read_type());
                    if self.next() == ")" {
                        break;
                    }
                }
                end => {
                    choices.push(name);
                    if end == ")" {
                        break;
                    }
                }
            }
        }
        if choices.is_empty() {
            Type::Struct(fields)
        } else {
            Type::Choice(choices)
        }
    }
}

impl Interface {
    pub fn read() -> Self {
        let mut tokens = Tokens::new(INTERFACE);
        tokens.expect("interface");
        tokens.expect("dev.glint.Control");
        let mut types = BTreeMap::new();
        let mut methods = BTreeMap::new();
        while let Some(kind) = tokens.0.next() {
            let name = tokens.next();
            let first = tokens.read_type();
            match kind.as_str() {
                "type" => drop(types.insert(name, first)),
                "method" => {
                    tokens.expect("->");
                    let output = tokens.read_type();
                    let input = first;
                    methods.insert(name, Method { input, output });
                }
                "error" => {}
                other => panic!("unexpected `{other}`"),
            }
        }
        Self { types, methods }
    }

    /// A value with every optional field. Lists have two entries if they hold numbers, since those
    /// are pairs, else one.
    pub fn example(&self, of: &Type) -> Value {
        self.value(of, true)
    }

    fn value(&self, of: &Type, full: bool) -> Value {
        match of {
            Type::Bool => json!(true),
            Type::Int => json!(1),
            Type::Float => json!(0.5),
            Type::Text => json!("text"),
            Type::Named(name) => self.value(&self.types[name], full),
            Type::Optional(inner) => self.value(inner, full),
            Type::List(inner) if **inner == Type::Int => json!([1, 2]),
            Type::List(inner) => json!([self.value(inner, full)]),
            Type::Choice(names) => json!(names[0]),
            Type::Struct(fields) => fields
                .iter()
                .filter(|(_, inner)| full || !matches!(inner, Type::Optional(_)))
                .map(|(name, inner)| (name.clone(), self.value(inner, full)))
                .collect::<Map<_, _>>()
                .into(),
        }
    }

    /// Whether the value is allowed by the type.
    pub fn check(&self, value: &Value, of: &Type) -> Result<(), String> {
        let fits = match of {
            Type::Bool => value.is_boolean(),
            Type::Int => value.is_i64(),
            Type::Float => value.is_number(),
            Type::Text => value.is_string(),
            Type::Named(name) => return self.check(value, &self.types[name]),
            Type::Optional(_) if value.is_null() => true,
            Type::Optional(inner) => return self.check(value, inner),
            Type::List(inner) => {
                let items = value.as_array().ok_or(format!("{value} is not a list"))?;
                return items.iter().try_for_each(|item| self.check(item, inner));
            }
            Type::Choice(names) => value.as_str().is_some_and(|v| names.iter().any(|n| n == v)),
            Type::Struct(fields) => {
                let object = value
                    .as_object()
                    .ok_or(format!("{value} is not an object"))?;
                if let Some(extra) = object.keys().find(|k| !fields.contains_key(*k)) {
                    return Err(format!("`{extra}` is not in the interface"));
                }
                return fields.iter().try_for_each(|(name, inner)| {
                    let value = object.get(name).unwrap_or(&Value::Null);
                    self.check(value, inner).map_err(|e| format!("{name}: {e}"))
                });
            }
        };
        fits.then_some(()).ok_or(format!("{value} is not {of:?}"))
    }

    /// Everything the interface allows can be read, and comes back the same.
    fn compare<T: Serialize + DeserializeOwned>(&self, name: &str) {
        for full in [true, false] {
            let value = self.value(&self.types[name], full);
            let read: T = serde_json::from_value(value.clone())
                .unwrap_or_else(|e| panic!("{name} from {value}: {e}"));
            let written = serde_json::to_value(read).unwrap();
            self.check(&written, &self.types[name])
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            if full {
                assert_eq!(written, value, "{name}");
            }
        }
    }

    /// The names that serde lists when it refuses an unknown one are those of the interface.
    fn compare_names<T: DeserializeOwned + std::fmt::Debug>(&self, name: &str) {
        let (unknown, names) = match &self.types[name] {
            Type::Struct(fields) => (json!({ "?": 0 }), fields.keys().cloned().collect()),
            Type::Choice(names) => (json!("?"), names.iter().cloned().collect()),
            other => panic!("{name} is {other:?}"),
        };
        assert_eq!(names_of::<T>(unknown), names, "{name}");
    }

    /// The same for a field that is a choice.
    fn compare_choice<T: DeserializeOwned + std::fmt::Debug>(&self, name: &str, field: &str) {
        let Type::Struct(fields) = &self.types[name] else {
            panic!("{name} is not a struct");
        };
        let mut choice = &fields[field];
        while let Type::Optional(inner) = choice {
            choice = inner;
        }
        let Type::Choice(names) = choice else {
            panic!("{name}.{field} is not a choice");
        };
        assert_eq!(names_of::<T>(json!("?")), names.iter().cloned().collect());
    }
}

/// Every name in backquotes after the first, which is the unknown one.
fn names_of<T: DeserializeOwned + std::fmt::Debug>(unknown: Value) -> BTreeSet<String> {
    let error = serde_json::from_value::<T>(unknown)
        .unwrap_err()
        .to_string();
    let names = error.split('`').skip(1).step_by(2).skip(1);
    names.map(String::from).collect()
}

#[test]
fn types_agree_with_the_interface() {
    let interface = Interface::read();
    interface.compare::<Zone>("Zone");
    interface.compare::<Channel>("Channel");
    interface.compare::<Sensor>("Sensor");
    interface.compare::<State>("State");
    interface.compare::<Device>("Device");
    interface.compare::<Segment>("Segment");
    interface.compare::<Stop>("Stop");
    interface.compare::<SensorRef>("SensorRef");
    interface.compare::<Light>("Light");
    interface.compare::<Screen>("Screen");
    interface.compare::<Orbit>("Orbit");
    interface.compare::<Gauge>("Gauge");
    interface.compare::<Panel>("Panel");
    interface.compare::<Overlay>("Overlay");
    interface.compare::<Look>("Look");
    interface.compare::<Setting>("Setting");
    interface.compare::<NewValue>("NewValue");
    assert_eq!(interface.types.len(), 17, "compare the new type too");

    interface.compare_names::<State>("State");
    interface.compare_names::<Segment>("Segment");
    interface.compare_names::<Stop>("Stop");
    interface.compare_names::<SensorRef>("SensorRef");
    interface.compare_names::<Light>("Light");
    interface.compare_names::<Screen>("Screen");
    interface.compare_names::<Panel>("Panel");
    interface.compare_names::<Look>("Look");
    interface.compare_names::<NewValue>("NewValue");

    interface.compare_choice::<Role>("Channel", "role");
    interface.compare_choice::<Direction>("Light", "direction");
}

#[test]
fn a_difference_is_found() {
    let interface = Interface::read();
    let zone = &interface.types["Zone"];
    for wrong in [
        json!({ "name": "a" }),
        json!({ "name": "a", "leds": 0.5 }),
        json!({ "name": "a", "leds": 1, "extra": null }),
    ] {
        assert!(interface.check(&wrong, zone).is_err(), "{wrong}");
    }
}
