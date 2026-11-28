/*
 * clickhouse-native-rs — Asynchronous ClickHouse client for Rust over the native TCP protocol
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/clickhouse-native-rs
 * SPDX-License-Identifier: MIT
 */

//! The column of a Dynamic: a Variant of its types and `SharedVariant`, and
//! the casts of inserted columns into it.

use std::sync::Arc;

use chrono_tz::Tz;
use either::Either;

use super::{write_types, SHARED_VARIANT};
use crate::{
    binary::{Encoder, ReadEx},
    errors::{DriverError, Error, Result},
    types::{
        column::{
            binary_value::{read_dynamic_value, Typed, Types},
            column_data::{ArcColumnData, BoxColumnData, ColumnData},
            variant::{name_order, parse_variant_type, widened, VariantColumnData},
        },
        DateTimeType, SqlType, Value, ValueRef,
    },
};

pub(crate) struct DynamicColumnData {
    /// The values: a Variant of the types and `SharedVariant`, as strings.
    variant: VariantColumnData,
    limit: Option<usize>,
    /// The zone of the DateTime alternatives it makes.
    tz: Tz,
}

impl DynamicColumnData {
    /// Loads the data of a resolved Dynamic: its Variant, whose
    /// `SharedVariant` holds the values of the types past its limit, each a
    /// string of its type and value in binary. Those are put in alternatives
    /// of their types, so that the column holds none.
    pub(crate) fn load<R: ReadEx>(
        reader: &mut R,
        limit: Option<usize>,
        variant_type: &str,
        size: usize,
        tz: Tz,
    ) -> Result<Self> {
        let names = parse_variant_type(variant_type).ok_or_else(|| {
            Error::Driver(DriverError::Deserialize(
                format!("a Dynamic of {variant_type}").into(),
            ))
        })?;
        let load_type = |name| {
            if name == SHARED_VARIANT {
                "String"
            } else {
                name
            }
        };
        let mut variant =
            VariantColumnData::load_as(reader, names, size, tz, load_type, |_, _| Ok(()))?;
        if let Some(shared) = variant.alternative_of_name(SHARED_VARIANT) {
            if variant.alternative_rows(shared) > 0 {
                let mut types = Types::new(tz);
                variant =
                    variant.spread(shared, tz, |bytes| read_dynamic_value(bytes, &mut types))?;
            }
        }
        Ok(DynamicColumnData { variant, limit, tz })
    }

    /// Appends a value of the type named, or NULL for `None`; a type it has
    /// no alternative of becomes one.
    pub(crate) fn push_typed(&mut self, value: Typed) -> Result<()> {
        let Some((name, sql_type, value)) = value else {
            self.variant.push_null();
            return Ok(());
        };
        let index = match self.variant.alternative_of_name(&name) {
            Some(index) => index,
            None => self
                .variant
                .add_named_alternative(name, sql_type, self.tz)?,
        };
        self.variant.push_to(index, value);
        Ok(())
    }

    /// A column of no rows and no types yet.
    pub(crate) fn empty(limit: Option<usize>, tz: Tz, capacity: usize) -> Result<Self> {
        let alternatives = vec![(SHARED_VARIANT.to_owned(), &SqlType::String)];
        Ok(DynamicColumnData {
            variant: VariantColumnData::empty(&alternatives, tz, capacity)?,
            limit,
            tz,
        })
    }

    /// A Dynamic of `limit` whose rows are those of `column`, a column of
    /// one type (or a Nullable of it): that type is its one alternative.
    pub(crate) fn from_column(
        column: &ArcColumnData,
        limit: Option<usize>,
        tz: Tz,
    ) -> Result<Self> {
        let source = column.sql_type();
        let inner = match &source {
            SqlType::Nullable(inner) => inner,
            source => source,
        };
        let alternative = alternative_type(inner);
        let alternatives = [(alternative.to_string().into_owned(), alternative.into())];
        // The strings past the limit after the rows have their alternative, so
        // that strings do not go into it.
        let mut variant = VariantColumnData::from_column(column, &alternatives, tz)?;
        variant.add_alternative(SHARED_VARIANT.to_owned(), &SqlType::String, tz)?;
        Ok(DynamicColumnData { variant, limit, tz })
    }

    /// A Dynamic of `limit` whose rows are those of `column`, a Variant: its
    /// alternatives are the types.
    pub(crate) fn from_variant(
        column: &ArcColumnData,
        limit: Option<usize>,
        tz: Tz,
    ) -> Result<Self> {
        let SqlType::Variant(sources) = column.sql_type() else {
            return Err(Error::Other(
                format!("{} is not a Variant column", column.sql_type()).into(),
            ));
        };
        let mut alternatives = sources.clone();
        alternatives.push((SHARED_VARIANT.to_owned(), &SqlType::String));
        let variant = widened(column, &alternatives, tz)?;
        Ok(DynamicColumnData { variant, limit, tz })
    }

    /// The structure and the prefix of the Variant, as the server writes
    /// them at revision 54473 and later: the version, the number of types
    /// and their names, then the Variant's own prefix.
    pub(crate) fn save_structure(&self, encoder: &mut Encoder) {
        let alternatives = self.variant.alternatives();
        let types: Vec<&str> = name_order(alternatives)
            .into_iter()
            .map(|index| alternatives[index].0.as_str())
            .filter(|name| *name != SHARED_VARIANT)
            .collect();
        write_types(encoder, &types);
        self.variant.save_prefix(encoder);
    }
}

impl ColumnData for DynamicColumnData {
    fn sql_type(&self) -> SqlType {
        SqlType::Dynamic(self.limit)
    }

    fn save(&self, encoder: &mut Encoder, start: usize, end: usize) {
        self.variant.save(encoder, start, end);
    }

    fn save_prefix(&self, encoder: &mut Encoder) {
        self.save_structure(encoder);
    }

    fn len(&self) -> usize {
        self.variant.len()
    }

    /// A value of any type, or NULL: a type it has no alternative of yet
    /// becomes one (the strings past the limit are not of the type String).
    fn push(&mut self, value: Value) {
        let value = match value {
            Value::Nullable(Either::Left(_)) => return self.variant.push_null(),
            Value::Nullable(Either::Right(inner)) => *inner,
            value => value,
        };
        let sql_type = alternative_type(&SqlType::from(value.clone()));
        let index = match self.variant.alternative_of_type(&sql_type, SHARED_VARIANT) {
            Some(index) => index,
            None => {
                let name = sql_type.to_string().into_owned();
                match self.variant.add_alternative(name, sql_type.into(), self.tz) {
                    Ok(index) => index,
                    Err(e) => panic!("a Dynamic column takes no value of {value:?}: {e}"),
                }
            }
        };
        self.variant.push_to(index, value);
    }

    fn at(&self, index: usize) -> ValueRef<'_> {
        self.variant.at(index)
    }

    fn clone_instance(&self) -> BoxColumnData {
        Box::new(DynamicColumnData {
            variant: self.variant.clone_data(),
            limit: self.limit,
            tz: self.tz,
        })
    }

    fn get_timezone(&self) -> Option<Tz> {
        None
    }

    fn variant_parts(&self) -> Option<(&[u8], &[usize], &[ArcColumnData])> {
        self.variant.variant_parts()
    }

    fn with_dynamic_limit(&self, limit: Option<usize>) -> Option<ArcColumnData> {
        Some(Arc::new(DynamicColumnData {
            variant: self.variant.clone_data(),
            limit,
            tz: self.tz,
        }))
    }
}

/// Whether a Dynamic takes a column of `source` on insert: of one type, or a
/// Nullable of one, that a Variant can have as an alternative.
pub(crate) fn takes(source: &SqlType) -> bool {
    let inner = match source {
        SqlType::Nullable(inner) => *inner,
        source => source,
    };
    !matches!(
        inner,
        SqlType::Nullable(_)
            | SqlType::Variant(_)
            | SqlType::Dynamic(_)
            | SqlType::LowCardinality(SqlType::Nullable(_))
    )
}

/// The type values of `sql_type` have in a Dynamic: a chrono time is the
/// DateTime the server has, which checks the range of the times.
fn alternative_type(sql_type: &SqlType) -> SqlType {
    match sql_type {
        SqlType::DateTime(DateTimeType::Chrono) => SqlType::DateTime(DateTimeType::DateTime32),
        sql_type => sql_type.clone(),
    }
}

/// A Dynamic column of `limit` for `column` on insert: of one type or a
/// Nullable of one, a Variant, or a Dynamic of another limit.
pub(crate) fn cast_to_dynamic(
    column: &ArcColumnData,
    limit: Option<usize>,
    tz: Tz,
) -> Result<ArcColumnData> {
    match column.sql_type() {
        SqlType::Dynamic(_) => column.with_dynamic_limit(limit).ok_or_else(|| {
            Error::Other(format!("{} is not a Dynamic column", column.sql_type()).into())
        }),
        SqlType::Variant(_) => Ok(Arc::new(DynamicColumnData::from_variant(
            column, limit, tz,
        )?)),
        _ => Ok(Arc::new(DynamicColumnData::from_column(column, limit, tz)?)),
    }
}

#[cfg(test)]
mod tests;
