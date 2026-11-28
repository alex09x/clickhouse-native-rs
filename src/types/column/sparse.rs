/*
 * clickhouse-native-rs — Asynchronous ClickHouse client for Rust over the native TCP protocol
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/clickhouse-native-rs
 * SPDX-License-Identifier: MIT
 */

//! Sparse columns, which servers send to clients of revision 54465 and later
//! (`SerializationSparse`): a column of mostly default values comes as the
//! number of defaults before each other value, then those values alone. The
//! reader expands it into an ordinary column. A tuple may have sparse
//! elements (`SerializationInfoTuple`).

use std::{
    borrow::Cow,
    io::{self, Cursor},
    sync::Arc,
};

use chrono_tz::Tz;

use crate::{
    binary::{Encoder, ReadEx},
    errors::{DriverError, Error, Result},
    types::column::{
        column_data::{ArcColumnData, ColumnData},
        tuple::{parse_tuple_type, unescape_name, TupleColumnData, POINT},
        ArcColumnWrapper,
    },
};

/// Marks the last group of defaults (`END_OF_GRANULE_FLAG`).
const END_OF_GRANULE: u64 = 1 << 62;

/// The serialization kinds of a column, as the server writes them after its
/// custom flag: a byte for the column and, for a tuple, the kinds of each
/// element after it.
#[derive(Debug, PartialEq)]
pub(crate) struct Kinds {
    sparse: bool,
    elements: Vec<Kinds>,
}

impl Kinds {
    pub(crate) fn read<R: ReadEx>(reader: &mut R, type_name: &str) -> Result<Kinds> {
        let kind: u8 = reader.read_scalar()?;
        let sparse = match kind {
            0 => false,
            1 => true,
            _ => {
                return Err(deserialize_error(format!(
                    "serialization kind {kind} of {type_name} is not supported"
                )))
            }
        };
        let elements = match tuple_elements(type_name) {
            Some(elements) => elements
                .into_iter()
                .map(|(_, element)| Kinds::read(reader, element))
                .collect::<Result<_>>()?,
            None => Vec::new(),
        };
        Ok(Kinds { sparse, elements })
    }
}

/// The elements of a tuple type, a `Point` being `Tuple(Float64, Float64)`.
fn tuple_elements(type_name: &str) -> Option<Vec<(Option<&str>, &str)>> {
    parse_tuple_type(if type_name == "Point" {
        POINT
    } else {
        type_name
    })
}

fn deserialize_error(message: String) -> Error {
    Error::Driver(DriverError::Deserialize(Cow::Owned(message)))
}

/// Loads `size` rows of a column of `type_name` serialized as `kinds` say.
pub(crate) fn load<R: ReadEx>(
    reader: &mut R,
    type_name: &str,
    size: usize,
    tz: Tz,
    kinds: &Kinds,
) -> Result<ArcColumnData> {
    if kinds.sparse {
        let rows = read_offsets(reader, size)?;
        log::trace!(
            "[sparse] {type_name}: {} values among {size} rows",
            rows.len()
        );
        let values =
            <dyn ColumnData>::load_data::<ArcColumnWrapper, _>(reader, type_name, rows.len(), tz)?;
        return expand(&*values, &rows, size, type_name, tz);
    }
    match tuple_elements(type_name) {
        // Elements one after another, each as its kinds say.
        Some(elements) if elements.len() == kinds.elements.len() => {
            let mut columns = Vec::with_capacity(elements.len());
            let mut names = Vec::with_capacity(elements.len());
            for ((name, element), kinds) in elements.into_iter().zip(&kinds.elements) {
                columns.push(load(reader, element, size, tz, kinds)?);
                names.push(name.map(unescape_name));
            }
            Ok(Arc::new(TupleColumnData {
                elements: columns,
                names,
            }))
        }
        _ => <dyn ColumnData>::load_data::<ArcColumnWrapper, _>(reader, type_name, size, tz),
    }
}

/// The rows of the values of a sparse column of `size` rows: before each
/// value the number of defaults, and last the defaults that end the column.
fn read_offsets<R: ReadEx>(reader: &mut R, size: usize) -> Result<Vec<usize>> {
    let mut rows = Vec::new();
    let mut row = 0_usize;
    loop {
        let group = reader.read_uvarint()?;
        let defaults = usize::try_from(group & !END_OF_GRANULE).unwrap_or(usize::MAX);
        row = row.saturating_add(defaults);
        if group & END_OF_GRANULE != 0 {
            break;
        }
        if row >= size {
            return Err(deserialize_error(format!(
                "a sparse column of {size} rows has a value at row {row}"
            )));
        }
        rows.push(row);
        row += 1;
    }
    if row != size {
        return Err(deserialize_error(format!(
            "a sparse column of {size} rows ends at row {row}"
        )));
    }
    Ok(rows)
}

/// The `values` at `rows` among the defaults of a column of `size` rows, as
/// the dense column of `type_name` the server would have sent: their bytes
/// and those of the default (zero bytes for every type that can be sparse),
/// read by the ordinary loader, so the column is the same in every way.
fn expand(
    values: &(dyn ColumnData + Send + Sync),
    rows: &[usize],
    size: usize,
    type_name: &str,
    tz: Tz,
) -> Result<ArcColumnData> {
    let default =
        <dyn ColumnData>::load_data::<ArcColumnWrapper, _>(&mut io::repeat(0), type_name, 1, tz)?;
    let mut encoder = Encoder::new();
    let mut next = rows.iter().enumerate().peekable();
    for row in 0..size {
        match next.peek() {
            Some(&(index, &value_row)) if value_row == row => {
                values.save(&mut encoder, index, index + 1);
                next.next();
            }
            _ => default.save(&mut encoder, 0, 1),
        }
    }
    let bytes = encoder.get_buffer();
    <dyn ColumnData>::load_data::<ArcColumnWrapper, _>(
        &mut Cursor::new(&bytes[..]),
        type_name,
        size,
        tz,
    )
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::types::Value;

    #[test]
    fn test_sparse_columns() {
        // Five rows: 0, 7, 0, 0, 9 of UInt32, and a tuple with a sparse second
        // element: (1, ''), (2, 'x'), (3, '').
        let mut encoder = Encoder::new();
        encoder.write(1_u8); // sparse
        encoder.uvarint(1); // one default, then a value
        encoder.uvarint(2); // two defaults, then a value
        encoder.uvarint(END_OF_GRANULE); // no defaults at the end
        encoder.write(7_u32);
        encoder.write(9_u32);
        encoder.write(0_u8); // the tuple is not sparse
        encoder.write(0_u8); // its first element is not
        encoder.write(1_u8); // its second element is
        for n in [1_u8, 2, 3] {
            encoder.write(n);
        }
        encoder.uvarint(1);
        encoder.uvarint(END_OF_GRANULE | 1);
        encoder.string("x");
        let bytes = encoder.get_buffer();
        let mut reader = Cursor::new(&bytes[..]);

        let kinds = Kinds::read(&mut reader, "UInt32").unwrap();
        let column = load(&mut reader, "UInt32", 5, Tz::UTC, &kinds).unwrap();
        let values: Vec<Value> = (0..5).map(|row| Value::from(column.at(row))).collect();
        let expected: Vec<Value> = [0_u32, 7, 0, 0, 9].into_iter().map(Value::from).collect();
        assert_eq!(values, expected);

        let tuple = "Tuple(UInt8, String)";
        let kinds = Kinds::read(&mut reader, tuple).unwrap();
        let column = load(&mut reader, tuple, 3, Tz::UTC, &kinds).unwrap();
        assert_eq!(column.sql_type().to_string(), tuple);
        let texts: Vec<String> = (0..3)
            .map(|row| Value::from(column.at(row)).to_string())
            .collect();
        assert_eq!(texts, ["(1, )", "(2, x)", "(3, )"]);
        assert_eq!(reader.position() as usize, bytes.len());

        // Offsets that do not cover the column are an error.
        let mut encoder = Encoder::new();
        encoder.uvarint(END_OF_GRANULE | 2);
        let bytes = encoder.get_buffer();
        assert!(read_offsets(&mut Cursor::new(&bytes[..]), 3).is_err());
        let mut encoder = Encoder::new();
        encoder.uvarint(5);
        let bytes = encoder.get_buffer();
        assert!(read_offsets(&mut Cursor::new(&bytes[..]), 3).is_err());
    }

    #[test]
    fn test_a_point_with_a_sparse_coordinate() {
        // Two Points, (0, 1.5) and (2.5, 3.5): x is sparse, y is not.
        let mut encoder = Encoder::new();
        encoder.write(0_u8); // the point
        encoder.write(1_u8); // x
        encoder.write(0_u8); // y
        encoder.uvarint(1);
        encoder.uvarint(END_OF_GRANULE);
        encoder.write(2.5_f64);
        encoder.write(1.5_f64);
        encoder.write(3.5_f64);
        let bytes = encoder.get_buffer();
        let mut reader = Cursor::new(&bytes[..]);
        let kinds = Kinds::read(&mut reader, "Point").unwrap();
        let column = load(&mut reader, "Point", 2, Tz::UTC, &kinds).unwrap();
        assert_eq!(reader.position() as usize, bytes.len());
        let texts: Vec<String> = (0..2)
            .map(|row| Value::from(column.at(row)).to_string())
            .collect();
        assert_eq!(texts, ["(0, 1.5)", "(2.5, 3.5)"]);
    }

    #[test]
    fn test_sparse_times_keep_their_type() {
        // Three rows of DateTime64(3, 'Europe/Berlin'): default, -1 tick, default;
        // and of DateTime('Europe/Berlin'): 5 s, default, default.
        let mut encoder = Encoder::new();
        encoder.uvarint(1);
        encoder.uvarint(END_OF_GRANULE | 1);
        encoder.write(-1_i64);
        encoder.uvarint(0);
        encoder.uvarint(END_OF_GRANULE | 2);
        encoder.write(5_u32);
        let bytes = encoder.get_buffer();
        let mut reader = Cursor::new(&bytes[..]);
        let sparse = Kinds {
            sparse: true,
            elements: Vec::new(),
        };
        for (type_name, expected) in [
            ("DateTime64(3, 'Europe/Berlin')", [0_i64, -1, 0]),
            ("DateTime('Europe/Berlin')", [5, 0, 0]),
        ] {
            let column = load(&mut reader, type_name, 3, Tz::UTC, &sparse).unwrap();
            let dense = <dyn ColumnData>::load_data::<ArcColumnWrapper, _>(
                &mut io::repeat(0),
                type_name,
                1,
                Tz::UTC,
            )
            .unwrap();
            assert_eq!(column.sql_type(), dense.sql_type(), "{type_name}");
            assert_eq!(column.get_timezone(), dense.get_timezone(), "{type_name}");
            let mut saved = Encoder::new();
            column.save(&mut saved, 0, 3);
            let mut wanted = Encoder::new();
            for ticks in expected {
                match type_name.starts_with("DateTime64") {
                    true => wanted.write(ticks),
                    false => wanted.write(ticks as u32),
                }
            }
            assert_eq!(saved.get_buffer(), wanted.get_buffer(), "{type_name}");
        }
    }
}
