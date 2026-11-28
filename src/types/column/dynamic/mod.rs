/*
 * clickhouse-native-rs — Asynchronous ClickHouse client for Rust over the native TCP protocol
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/clickhouse-native-rs
 * SPDX-License-Identifier: MIT
 */

//! `Dynamic` columns (`SerializationDynamic`): a row holds a value of any
//! type, or NULL. A block's column names its types in its state prefix
//! (version 2 from revision 54473: the number of types and their names; 1
//! before, with the most types first), and its data is a Variant of those
//! types and `SharedVariant`, the values of types past the limit, each a
//! string of its type and value in binary, which are read into alternatives
//! of their types (`binary_value`).
//!
//! The types come in the prefix and the data needs them, so reading the
//! prefix gives the column a resolved type name, `Dynamic@N@Variant(...)`
//! (`N` the limit of `Dynamic(max_types=N)`, empty for none), by which its
//! data is loaded, gathered and walked.

mod column;

use std::borrow::Cow;

pub(crate) use self::column::{cast_to_dynamic, takes, DynamicColumnData};
use crate::{
    binary::{Encoder, ReadEx},
    errors::{DriverError, Error, Result},
    types::column::variant::{parse_variant_type, NULL_DISCRIMINATOR},
};

/// The name of the alternative of the values past the limit of types.
pub(crate) const SHARED_VARIANT: &str = "SharedVariant";

/// `SerializationDynamic::SerializationVersion`: with the most types first
/// (before revision 54473), and without.
const VERSION_V1: u64 = 1;
const VERSION_V2: u64 = 2;

/// The limit of a `Dynamic` or `Dynamic(max_types=N)` type name: `Some(None)`
/// for none.
pub(crate) fn parse_dynamic_type(source: &str) -> Option<Option<usize>> {
    if source == "Dynamic" {
        return Some(None);
    }
    let limit = source
        .strip_prefix("Dynamic(")?
        .strip_suffix(')')?
        .trim()
        .strip_prefix("max_types")?
        .trim()
        .strip_prefix('=')?
        .trim()
        .parse()
        .ok()?;
    Some(Some(limit))
}

/// The limit and the Variant of a resolved `Dynamic@N@Variant(...)`.
pub(crate) fn parse_resolved_dynamic(source: &str) -> Option<(Option<usize>, &str)> {
    let rest = source.strip_prefix("Dynamic@")?;
    let (limit, variant) = rest.split_once('@')?;
    let limit = if limit.is_empty() {
        None
    } else {
        Some(limit.parse().ok()?)
    };
    parse_variant_type(variant)?;
    Some((limit, variant))
}

/// Whether a type name may hold a Dynamic or a JSON, whose prefixes name
/// the types of their data.
pub(crate) fn has_dynamic(type_name: &str) -> bool {
    type_name.contains("Dynamic") || type_name.contains("JSON")
}

fn resolved_name(limit: Option<usize>, types: &[String]) -> String {
    let mut names: Vec<&str> = types.iter().map(String::as_str).collect();
    names.push(SHARED_VARIANT);
    names.sort_unstable();
    format!(
        "Dynamic@{}@Variant({})",
        limit_text(limit),
        names.join(", ")
    )
}

fn limit_text(limit: Option<usize>) -> String {
    limit.map(|limit| limit.to_string()).unwrap_or_default()
}

/// The resolved Dynamic of `limit` whose Variant is `variant`.
pub(crate) fn resolved(limit: Option<usize>, variant: &str) -> String {
    format!("Dynamic@{}@{variant}", limit_text(limit))
}

/// The name the server gives a type whose Dynamics are resolved: each
/// `Dynamic@N@Variant(...)` in it is `Dynamic(max_types=N)`, or `Dynamic`.
/// A resolved JSON is the name of its type.
/// Quoted names and values stay as they are.
pub(crate) fn unresolved(type_name: &str) -> Cow<'_, str> {
    if !type_name.contains("Dynamic@") && !type_name.contains("JSON@") {
        return Cow::Borrowed(type_name);
    }
    let mut name = String::with_capacity(type_name.len());
    let mut rest = type_name;
    let mut quote = None;
    while let Some(c) = rest.chars().next() {
        if quote.is_none() {
            if let Some((original, len)) = super::json::resolved_json_at(rest) {
                name.push_str(&original);
                rest = &rest[len..];
                continue;
            }
            if let Some(after) = rest.strip_prefix("Dynamic@") {
                let Some((limit, variant)) = after.split_once('@') else {
                    return Cow::Borrowed(type_name);
                };
                let Some(end) = parenthesized_end(variant) else {
                    return Cow::Borrowed(type_name);
                };
                if limit.is_empty() {
                    name.push_str("Dynamic");
                } else {
                    name.push_str(&format!("Dynamic(max_types={limit})"));
                }
                rest = &variant[end..];
                continue;
            }
        }
        let mut len = c.len_utf8();
        match quote {
            None if c == '\'' || c == '`' => quote = Some(c),
            Some(_) if c == '\\' => len += rest[len..].chars().next().map_or(0, char::len_utf8),
            Some(q) if c == q => quote = None,
            _ => {}
        }
        name.push_str(&rest[..len]);
        rest = &rest[len..];
    }
    Cow::Owned(name)
}

/// The end of `Name(...)` at the start of `text`, quoted parentheses aside.
pub(crate) fn parenthesized_end(text: &str) -> Option<usize> {
    let mut depth = 0_usize;
    let mut quote = None;
    let mut escaped = false;
    for (pos, c) in text.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '`' => quote = Some(c),
            '(' => depth += 1,
            ')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(pos + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// The prefix of a Dynamic column with no types: its structure of none, and
/// the prefix of a Variant of `SharedVariant` alone.
pub(crate) fn write_empty_structure(encoder: &mut Encoder) {
    write_types(encoder, &[]);
    encoder.write(crate::types::column::variant::BASIC_DISCRIMINATORS);
}

/// The structure of a Dynamic of `types`: version 2 with their number and
/// names, or for servers before revision 54473 version 1, whose limit of
/// types is their number too, as the server writes it.
fn write_types(encoder: &mut Encoder, types: &[&str]) {
    if encoder.dynamic_v1() {
        encoder.write(VERSION_V1);
        encoder.uvarint(types.len() as u64);
    } else {
        encoder.write(VERSION_V2);
    }
    encoder.uvarint(types.len() as u64);
    for name in types {
        encoder.string(name);
    }
}

/// Reads the structure of a Dynamic column of `limit` from its state
/// prefix, and gives its resolved type name; the prefix of its Variant comes
/// after it.
pub(crate) fn read_structure<R: ReadEx>(reader: &mut R, limit: Option<usize>) -> Result<String> {
    let version: u64 = reader.read_scalar()?;
    match version {
        VERSION_V1 => {
            reader.read_uvarint()?;
        }
        VERSION_V2 => {}
        _ => {
            return Err(Error::Driver(DriverError::Deserialize(
                format!("Dynamic structure of version {version} is not supported").into(),
            )))
        }
    }
    let count = reader.read_uvarint()?;
    if count >= u64::from(NULL_DISCRIMINATOR) {
        return Err(Error::Driver(DriverError::Deserialize(
            format!("a Dynamic column of {count} types").into(),
        )));
    }
    let types = (0..count)
        .map(|_| reader.read_string())
        .collect::<Result<Vec<_>>>()?;
    // Each name one type of the Variant, and none of them its shared one or
    // one resolved already.
    let resolved = resolved_name(limit, &types);
    let alternatives = parse_resolved_dynamic(&resolved)
        .and_then(|(_, variant)| parse_variant_type(variant))
        .map_or(0, |alternatives| alternatives.len());
    if alternatives != types.len() + 1
        || types.iter().any(|name| {
            name.is_empty()
                || name == SHARED_VARIANT
                || name.contains("Dynamic@")
                || name.contains("JSON@")
        })
    {
        return Err(Error::Driver(DriverError::Deserialize(
            format!("a Dynamic column of the types {types:?}").into(),
        )));
    }
    Ok(resolved)
}

#[cfg(test)]
mod test {
    use std::io::Cursor;

    use super::*;
    use crate::types::SqlType;

    #[test]
    fn test_type_names() {
        assert_eq!(parse_dynamic_type("Dynamic"), Some(None));
        assert_eq!(parse_dynamic_type("Dynamic(max_types=10)"), Some(Some(10)));
        assert_eq!(parse_dynamic_type("Dynamic(max_types = 3)"), Some(Some(3)));
        assert_eq!(parse_dynamic_type("Variant(String)"), None);
        let resolved = resolved_name(Some(4), &["UInt64".into(), "String".into()]);
        assert_eq!(resolved, "Dynamic@4@Variant(SharedVariant, String, UInt64)");
        assert_eq!(
            parse_resolved_dynamic(&resolved),
            Some((Some(4), "Variant(SharedVariant, String, UInt64)"))
        );
        assert_eq!(
            parse_resolved_dynamic("Dynamic@@Variant(SharedVariant)"),
            Some((None, "Variant(SharedVariant)"))
        );
        assert_eq!(SqlType::Dynamic(None).to_string(), "Dynamic");
        assert_eq!(
            SqlType::Dynamic(Some(4)).to_string(),
            "Dynamic(max_types=4)"
        );
    }

    #[test]
    fn test_the_first_revision_of_the_structure() {
        // Version 1 has the most types before their number.
        let mut encoder = Encoder::new();
        encoder.write(VERSION_V1);
        encoder.uvarint(32);
        encoder.uvarint(1);
        encoder.string("Int8");
        let input = encoder.get_buffer();
        let resolved = read_structure(&mut Cursor::new(&input[..]), Some(2)).unwrap();
        assert_eq!(resolved, "Dynamic@2@Variant(Int8, SharedVariant)");

        let mut encoder = Encoder::new();
        encoder.write(3_u64);
        let input = encoder.get_buffer();
        let err = read_structure(&mut Cursor::new(&input[..]), None).unwrap_err();
        assert!(err.to_string().contains("version 3"), "{err}");
    }

    #[test]
    fn test_names_with_dynamics_resolved_and_not() {
        let resolved = "Array(Dynamic@3@Variant(SharedVariant, String)), \
                        Enum8('Dynamic@x' = 1), `Dynamic@` Dynamic@@Variant(SharedVariant)";
        assert_eq!(
            unresolved(resolved),
            "Array(Dynamic(max_types=3)), Enum8('Dynamic@x' = 1), `Dynamic@` Dynamic"
        );
        assert!(matches!(unresolved("Array(Dynamic)"), Cow::Borrowed(_)));
    }

    #[test]
    fn test_names_that_are_not_types_are_an_error() {
        for names in [
            &["UInt8, String"][..],
            &["SharedVariant"],
            &[""],
            &["A(", "B"],
        ] {
            let mut encoder = Encoder::new();
            encoder.write(VERSION_V2);
            encoder.uvarint(names.len() as u64);
            for name in names {
                encoder.string(name);
            }
            let input = encoder.get_buffer();
            let err = read_structure(&mut Cursor::new(&input[..]), None).unwrap_err();
            assert!(
                err.to_string().contains("Dynamic column of the types"),
                "{err}"
            );
        }
    }
}
