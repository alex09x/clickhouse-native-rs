/*
 * clickhouse-native-rs — Asynchronous ClickHouse client for Rust over the native TCP protocol
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/clickhouse-native-rs
 * SPDX-License-Identifier: MIT
 */

//! The tests of Dynamic columns: loads, saves, pushes and casts.

use std::io::Cursor;

use super::*;
use crate::types::column::{
    dynamic::{parse_resolved_dynamic, read_structure, VERSION_V1, VERSION_V2},
    variant::NULL_DISCRIMINATOR,
    ArcColumnWrapper, ColumnFrom,
};

fn texts(column: &dyn ColumnData) -> Vec<String> {
    (0..column.len())
        .map(|row| Value::from(column.at(row)).to_string())
        .collect()
}

fn written(column: &dyn ColumnData) -> Vec<u8> {
    let mut encoder = Encoder::new();
    column.save_prefix(&mut encoder);
    column.save(&mut encoder, 0, column.len());
    encoder.get_buffer()
}

/// The prefix and data of a Dynamic of `types`, in the order of their
/// names, with `rows` of discriminators and `data` after them.
fn bytes(types: &[&str], discriminators: &[u8], data: impl FnOnce(&mut Encoder)) -> Vec<u8> {
    let mut encoder = Encoder::new();
    encoder.write(VERSION_V2);
    encoder.uvarint(types.len() as u64);
    for name in types {
        encoder.string(name);
    }
    encoder.write(0_u64);
    encoder.write_bytes(discriminators);
    data(&mut encoder);
    encoder.get_buffer()
}

#[test]
fn test_structure_load_and_save() {
    // Rows 7, NULL, 'a'; the server names the types as it has them, and
    // the discriminators are of Variant(SharedVariant, String, UInt64).
    let input = bytes(
        &["UInt64", "String"],
        &[2, NULL_DISCRIMINATOR, 1],
        |encoder| {
            encoder.string("a");
            encoder.write(7_u64);
        },
    );
    let mut cursor = Cursor::new(&input[..]);
    let resolved = read_structure(&mut cursor, None).unwrap();
    assert_eq!(resolved, "Dynamic@@Variant(SharedVariant, String, UInt64)");
    let mode: u64 = cursor.read_scalar().unwrap();
    assert_eq!(mode, 0);
    let (limit, variant_type) = parse_resolved_dynamic(&resolved).unwrap();
    let column = DynamicColumnData::load(&mut cursor, limit, variant_type, 3, Tz::UTC).unwrap();
    assert_eq!(cursor.position() as usize, input.len());
    assert_eq!(texts(&column), ["7", "NULL", "a"]);
    assert_eq!(column.sql_type().to_string(), "Dynamic");

    // Written back with the types in the order of their names.
    let expected = bytes(
        &["String", "UInt64"],
        &[2, NULL_DISCRIMINATOR, 1],
        |encoder| {
            encoder.string("a");
            encoder.write(7_u64);
        },
    );
    assert_eq!(written(&column), expected);
}

#[test]
fn test_values_in_the_shared_variant_take_their_types() {
    // Rows 5 (Int64, past the limit), 'u' (UInt8 alternative) and NULL in
    // the shared variant, of Variant(SharedVariant, UInt8).
    let mut shared = vec![0x0A_u8];
    shared.extend(5_i64.to_le_bytes());
    let mut encoder = Encoder::new();
    encoder.write_bytes(&[0, 1, 0]);
    encoder.byte_string(&shared);
    encoder.byte_string([0x00]);
    encoder.write(7_u8);
    let input = encoder.get_buffer();
    let column = DynamicColumnData::load(
        &mut Cursor::new(&input[..]),
        None,
        "Variant(SharedVariant, UInt8)",
        3,
        Tz::UTC,
    )
    .unwrap();
    assert_eq!(texts(&column), ["5", "7", "NULL"]);
    // Written back as a Dynamic of both types, the shared variant empty.
    let expected = bytes(
        &["Int64", "UInt8"],
        &[0, 2, NULL_DISCRIMINATOR],
        |encoder| {
            encoder.write(5_i64);
            encoder.write(7_u8);
        },
    );
    assert_eq!(written(&column), expected);

    // A value that is not one is an error.
    let mut encoder = Encoder::new();
    encoder.write_bytes(&[0]);
    encoder.string("\x0a\x05");
    let input = encoder.get_buffer();
    assert!(DynamicColumnData::load(
        &mut Cursor::new(&input[..]),
        None,
        "Variant(SharedVariant)",
        1,
        Tz::UTC,
    )
    .is_err());
}

#[test]
fn test_pushed_values_make_their_types() {
    let mut column = DynamicColumnData::empty(None, Tz::UTC, 3).unwrap();
    column.push(Value::from(5_u64));
    column.push(Value::from("x"));
    column.push(Value::Nullable(Either::Left(SqlType::String.into())));
    column.push(Value::from(6_u64));
    assert_eq!(texts(&column), ["5", "x", "NULL", "6"]);
    let expected = bytes(
        &["String", "UInt64"],
        &[2, 1, NULL_DISCRIMINATOR, 2],
        |encoder| {
            encoder.string("x");
            encoder.write(5_u64);
            encoder.write(6_u64);
        },
    );
    assert_eq!(written(&column), expected);

    // No values are no types, and no data.
    let empty = DynamicColumnData::empty(Some(2), Tz::UTC, 0).unwrap();
    assert_eq!(written(&empty), bytes(&[], &[], |_| {}));
    let mut prefix = Encoder::new();
    crate::types::column::state_prefix::write_state_prefix(&mut prefix, &SqlType::Dynamic(None));
    assert_eq!(prefix.get_buffer(), bytes(&[], &[], |_| {}));
}

#[test]
fn test_casts_on_insert() {
    assert!(takes(&SqlType::UInt32));
    assert!(takes(&SqlType::Nullable(&SqlType::String)));
    assert!(takes(&SqlType::LowCardinality(&SqlType::String)));
    assert!(!takes(&SqlType::LowCardinality(&SqlType::Nullable(
        &SqlType::String
    ))));
    assert!(!takes(&SqlType::Dynamic(None)));

    let numbers: ArcColumnData =
        <Vec<u32> as ColumnFrom>::column_from::<ArcColumnWrapper>(vec![1, 2]);
    let column = cast_to_dynamic(&numbers, Some(3), Tz::UTC).unwrap();
    assert_eq!(column.sql_type().to_string(), "Dynamic(max_types=3)");
    assert_eq!(texts(&*column), ["1", "2"]);
    let expected = bytes(&["UInt32"], &[1, 1], |encoder| {
        encoder.write(1_u32);
        encoder.write(2_u32);
    });
    assert_eq!(written(&*column), expected);

    // Of another limit, as it is.
    let other = cast_to_dynamic(&column, None, Tz::UTC).unwrap();
    assert_eq!(other.sql_type().to_string(), "Dynamic");
    assert_eq!(written(&*other), expected);

    // Strings are not those past the limit.
    let strings: ArcColumnData =
        <Vec<&str> as ColumnFrom>::column_from::<ArcColumnWrapper>(vec!["a"]);
    let column = cast_to_dynamic(&strings, None, Tz::UTC).unwrap();
    let expected = bytes(&["String"], &[1], |encoder| encoder.string("a"));
    assert_eq!(written(&*column), expected);

    // A Variant's alternatives are the types.
    let alternatives = vec![
        ("String".to_owned(), &SqlType::String),
        ("UInt32".to_owned(), &SqlType::UInt32),
    ];
    let mut variant = VariantColumnData::empty(&alternatives, Tz::UTC, 2).unwrap();
    variant.push(Value::from("s"));
    variant.push(Value::from(9_u32));
    let variant: ArcColumnData = Arc::new(variant);
    let column = cast_to_dynamic(&variant, None, Tz::UTC).unwrap();
    assert_eq!(texts(&*column), ["s", "9"]);
    let expected = bytes(&["String", "UInt32"], &[1, 2], |encoder| {
        encoder.string("s");
        encoder.write(9_u32);
    });
    assert_eq!(written(&*column), expected);
}

#[test]
fn test_nested_structures() {
    // A Dynamic of Array(Dynamic): the inner structure is in the prefix
    // of the outer one's Variant, after its mode.
    let mut encoder = Encoder::new();
    encoder.write(VERSION_V2);
    encoder.uvarint(1);
    encoder.string("Array(Dynamic)");
    encoder.write(0_u64);
    encoder.write(VERSION_V2);
    encoder.uvarint(1);
    encoder.string("Int8");
    encoder.write(0_u64);
    // One row, the array [5].
    encoder.write_bytes(&[0]);
    encoder.write(1_u64);
    encoder.write_bytes(&[0]);
    encoder.write(5_i8);
    let input = encoder.get_buffer();
    let mut cursor = Cursor::new(&input[..]);
    let resolved = crate::types::column::state_prefix::read_state_prefix(&mut cursor, "Dynamic")
        .unwrap()
        .into_owned();
    assert_eq!(
        resolved,
        "Dynamic@@Variant(Array(Dynamic@@Variant(Int8, SharedVariant)), SharedVariant)"
    );
    let column =
        <dyn ColumnData>::load_data::<ArcColumnWrapper, _>(&mut cursor, &resolved, 1, Tz::UTC)
            .unwrap();
    assert_eq!(cursor.position() as usize, input.len());
    assert_eq!(texts(&*column), ["[5]"]);
    // Written back the same, the inner type by its server name.
    assert_eq!(written(&*column), input);
}

#[test]
fn test_the_first_version_to_old_servers() {
    let mut column = DynamicColumnData::empty(None, Tz::UTC, 1).unwrap();
    column.push(Value::from(1_u8));
    let mut encoder = Encoder::new();
    encoder.set_dynamic_v1(true);
    column.save_prefix(&mut encoder);
    let mut expected = Encoder::new();
    expected.write(VERSION_V1);
    expected.uvarint(1);
    expected.uvarint(1);
    expected.string("UInt8");
    expected.write(0_u64);
    assert_eq!(encoder.get_buffer(), expected.get_buffer());
}
