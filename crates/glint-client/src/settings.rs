//! Settings as a file: dots in names become tables, so `profile-1.dpi` is `dpi` in `[profile-1]`.

use serde_json::{Map, Value};

use crate::types::NewValue;

/// For [`flatten`], or to print it in any format. A name that is also a group of others stays whole.
pub fn tree<'a>(settings: impl IntoIterator<Item = (&'a str, &'a str)>) -> Map<String, Value> {
    let mut tree = Map::new();
    for (name, value) in settings {
        if !insert(&mut tree, name, value) {
            tree.insert(name.into(), value.into());
        }
    }
    tree
}

fn insert(tree: &mut Map<String, Value>, name: &str, value: &str) -> bool {
    let Some((group, rest)) = name.split_once('.') else {
        let free = !tree.contains_key(name);
        if free {
            tree.insert(name.into(), value.into());
        }
        return free;
    };
    let group = tree.entry(group).or_insert_with(|| Map::new().into());
    let group = group.as_object_mut();
    group.is_some_and(|group| insert(group, rest, value))
}

/// The names and values in a tree. The error is the name of something that is neither text nor a whole
/// number.
pub fn flatten(tree: Map<String, Value>) -> Result<Vec<NewValue>, String> {
    let mut values = Vec::new();
    for (name, value) in tree {
        match value {
            Value::Object(group) => {
                let inner = flatten(group).map_err(|inner| format!("{name}.{inner}"))?;
                values.extend(inner.into_iter().map(|inner| NewValue {
                    name: format!("{name}.{}", inner.name),
                    ..inner
                }));
            }
            Value::String(value) => values.push(NewValue { name, value }),
            Value::Number(number) if !number.is_f64() => values.push(NewValue {
                name,
                value: number.to_string(),
            }),
            _ => return Err(name),
        }
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn names_survive_the_way_through_a_file() {
        let settings = [
            ("a", "1"),
            ("p.b.c", "2"),
            ("p.b.d", "3"),
            ("p.e", "4"),
            ("a.f", "5"),
        ];
        let tree = tree(settings);
        let expected =
            json!({ "a": "1", "a.f": "5", "p": { "b": { "c": "2", "d": "3" }, "e": "4" } });
        assert_eq!(Value::from(tree.clone()), expected);
        let mut back: Vec<_> = flatten(tree).unwrap();
        back.sort_by(|a, b| a.value.cmp(&b.value));
        let back: Vec<_> = back.iter().map(|v| (&*v.name, &*v.value)).collect();
        assert_eq!(back, settings);
    }

    #[test]
    fn only_text_and_whole_numbers() {
        let read = |value: Value| flatten(value.as_object().unwrap().clone());
        assert_eq!(read(json!({ "a": 800 })).unwrap()[0].value, "800");
        assert_eq!(read(json!({ "a": { "b": true } })), Err("a.b".into()));
        assert_eq!(read(json!({ "a": 1.5 })), Err("a".into()));
    }
}
