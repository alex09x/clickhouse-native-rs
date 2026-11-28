use super::column_data::expect_type;
use chrono_tz::Tz;
use either::Either;
use std::sync::Arc;

use crate::{
    binary::{Encoder, ReadEx},
    errors::{Error, Result},
    types::{
        column::{
            column_data::{ArcColumnData, BoxColumnData, ColumnData},
            decimal256::{cast_decimal_column, decimal256_value},
            list::List,
            nullable::NullableColumnData,
            util::extract_nulls_and_values,
            BoxColumnWrapper, ColumnFrom, ColumnWrapper, VectorColumnData,
        },
        decimal::{Decimal, NoBits},
        from_sql::FromSql,
        Column, ColumnType, SqlType, Value, ValueRef,
    },
};

pub(crate) struct DecimalColumnData {
    pub(crate) inner: Box<dyn ColumnData + Send + Sync>,
    pub(crate) precision: u8,
    pub(crate) scale: u8,
    pub(crate) nobits: NoBits,
}

pub(crate) struct DecimalAdapter<K: ColumnType> {
    pub(crate) column: Column<K>,
    pub(crate) precision: u8,
    pub(crate) scale: u8,
    pub(crate) nobits: NoBits,
}

pub(crate) struct NullableDecimalAdapter<K: ColumnType> {
    pub(crate) column: Column<K>,
    pub(crate) precision: u8,
    pub(crate) scale: u8,
    pub(crate) nobits: NoBits,
}

impl DecimalColumnData {
    pub(crate) fn load<T: ReadEx>(
        reader: &mut T,
        precision: u8,
        scale: u8,
        nobits: NoBits,
        size: usize,
        tz: Tz,
    ) -> Result<Self> {
        let type_name = match nobits {
            NoBits::N32 => "Int32",
            NoBits::N64 => "Int64",
            NoBits::N128 => "Int128",
        };
        let inner =
            <dyn ColumnData>::load_data::<BoxColumnWrapper, _>(reader, type_name, size, tz)?;

        Ok(DecimalColumnData {
            inner,
            precision,
            scale,
            nobits,
        })
    }
}

/// The precision and scale of a column of `values`, which must share one
/// scale. The precision is at least 18, so Decimal64 storage stays the default.
fn decimal_params<'a>(values: impl Iterator<Item = &'a Decimal>) -> (u8, u8) {
    let mut precision = 18;
    let mut opt_scale = None;
    for s in values {
        precision = std::cmp::max(precision, s.precision);
        match opt_scale {
            Some(old_scale) if old_scale != s.scale => panic!("scale != scale"),
            Some(_) => {}
            None => opt_scale = Some(s.scale),
        }
    }
    (precision, opt_scale.unwrap_or(4))
}

/// The column of `values`: Decimal64 storage up to precision 18, as before,
/// and Decimal128 storage when a value needs more.
fn decimal_column(
    values: impl Iterator<Item = i128>,
    precision: u8,
    scale: u8,
) -> DecimalColumnData {
    let (inner, nobits): (Box<dyn ColumnData + Send + Sync>, NoBits) = if precision <= 18 {
        // Values of precision 18 or less were made from an i64.
        let data = List::from_vec(values.map(|v| v as i64).collect());
        (Box::new(VectorColumnData { data }), NoBits::N64)
    } else {
        let data = List::from_vec(values.collect());
        (Box::new(VectorColumnData { data }), NoBits::N128)
    };
    DecimalColumnData {
        inner,
        precision,
        scale,
        nobits,
    }
}

impl ColumnFrom for Vec<Decimal> {
    fn column_from<W: ColumnWrapper>(source: Self) -> W::Wrapper {
        let (precision, scale) = decimal_params(source.iter());
        let values = source.iter().map(Decimal::internal128);
        W::wrap(decimal_column(values, precision, scale))
    }
}

impl ColumnFrom for Vec<Option<Decimal>> {
    fn column_from<W: ColumnWrapper>(source: Self) -> W::Wrapper {
        let (precision, scale) = decimal_params(source.iter().flatten());
        let nulls = source.iter().map(|v| u8::from(v.is_none())).collect();
        let values = source
            .iter()
            .map(|v| v.as_ref().map_or(0, Decimal::internal128));

        W::wrap(NullableColumnData {
            nulls,
            inner: Arc::new(decimal_column(values, precision, scale)),
        })
    }
}

fn does_not_fit(decimal: &dyn std::fmt::Display, column: &str, sql_type: &SqlType) -> Error {
    Error::Other(
        format!("the value {decimal} of column `{column}` does not fit into {sql_type}").into(),
    )
}

/// Checks that every value of a decimal `column` has at most `precision`
/// digits at `scale`, as the server requires of a value of that type, so
/// that the adapters below can write them without overflowing or truncating.
pub(crate) fn check_decimal_cast<K: ColumnType>(
    column: &Column<K>,
    sql_type: &SqlType,
    precision: u8,
    scale: u8,
) -> Result<()> {
    for index in 0..column.len() {
        let decimal = match column.at(index) {
            ValueRef::Decimal(decimal) => decimal,
            ValueRef::Nullable(Either::Right(inner)) => match *inner {
                ValueRef::Decimal(decimal) => decimal,
                _ => continue,
            },
            _ => continue,
        };
        if decimal.rescaled_within(precision, scale).is_none() {
            return Err(does_not_fit(&decimal, column.name(), sql_type));
        }
    }
    Ok(())
}

/// The value a decimal column of `precision` and `scale` stores for
/// `decimal`: brought to its scale, if that fits its integer storage. A
/// pushed value is not held to the precision, as a column built from
/// `Vec<Decimal>` is not.
fn pushed_value(decimal: &Decimal, precision: u8, scale: u8) -> Option<i128> {
    let nobits = NoBits::from_precision(precision)?;
    decimal.rescaled(scale).filter(|value| nobits.holds(*value))
}

/// The first decimal in `value` that a column of `sql_type` cannot store,
/// following the push rules of `Nullable`, `Array`, `Map` and
/// `SimpleAggregateFunction` columns.
fn misfit<'a>(sql_type: &SqlType, value: &'a Value) -> Option<&'a Value> {
    match (sql_type, value) {
        // A Decimal256 column takes both kinds of decimal.
        (SqlType::Decimal(precision, scale), Value::Decimal(_) | Value::Decimal256(_))
            if *precision > 38 =>
        {
            decimal256_value(value, *precision, *scale)
                .is_none()
                .then_some(value)
        }
        (SqlType::Decimal(precision, scale), Value::Decimal(decimal)) => {
            pushed_value(decimal, *precision, *scale)
                .is_none()
                .then_some(value)
        }
        // A narrower column takes a Decimal256 only through a cast on insert.
        (SqlType::Decimal(..), Value::Decimal256(_)) => Some(value),
        (SqlType::Nullable(inner), Value::Nullable(Either::Right(value))) => misfit(inner, value),
        (SqlType::Nullable(_), Value::Nullable(Either::Left(_))) => None,
        // A nullable column takes a value that is not wrapped in Nullable too.
        (SqlType::Nullable(inner), value) => misfit(inner, value),
        (SqlType::Array(inner), Value::Array(_, values)) => {
            values.iter().find_map(|value| misfit(inner, value))
        }
        (SqlType::Map(keys, values), Value::Map(_, _, entries)) => entries
            .iter()
            .find_map(|(key, value)| misfit(keys, key).or_else(|| misfit(values, value))),
        (SqlType::SimpleAggregateFunction(_, inner), value) => misfit(inner, value),
        (SqlType::Tuple(elements), Value::Tuple(values)) => elements
            .iter()
            .zip(values.iter())
            .find_map(|((_, element), value)| misfit(element, value)),
        _ => None,
    }
}

/// Whether a column of `sql_type` can hold a decimal.
fn has_decimal(sql_type: &SqlType) -> bool {
    match sql_type {
        SqlType::Decimal(..) => true,
        SqlType::Nullable(inner)
        | SqlType::Array(inner)
        | SqlType::SimpleAggregateFunction(_, inner) => has_decimal(inner),
        SqlType::Map(keys, values) => has_decimal(keys) || has_decimal(values),
        SqlType::Tuple(elements) => elements.iter().any(|(_, element)| has_decimal(element)),
        _ => false,
    }
}

/// Whether `value` can hold a decimal; only such values are checked, so
/// that a row of other values does not build its columns' types.
pub(crate) fn may_hold_decimal(value: &Value) -> bool {
    matches!(
        value,
        Value::Decimal(_)
            | Value::Decimal256(_)
            | Value::Nullable(Either::Right(_))
            | Value::Array(..)
            | Value::Map(..)
            | Value::Tuple(..)
    )
}

/// Checks that the decimals in a `value` pushed into column `column` of
/// `sql_type` can be stored there, so that a row builder returns an error
/// instead of panicking halfway through a row.
pub(crate) fn check_decimal_push(column: &str, sql_type: &SqlType, value: &Value) -> Result<()> {
    // An array of numbers is not walked through for nothing.
    if !has_decimal(sql_type) {
        return Ok(());
    }
    match misfit(sql_type, value) {
        Some(decimal) => Err(does_not_fit(decimal, column, sql_type)),
        None => Ok(()),
    }
}

impl ColumnData for DecimalColumnData {
    fn sql_type(&self) -> SqlType {
        SqlType::Decimal(self.precision, self.scale)
    }

    /// Inside an array or a map, a decimal widens into a Decimal256 one.
    fn cast_to(&self, _this: &ArcColumnData, target: &SqlType) -> Option<ArcColumnData> {
        match target {
            SqlType::Decimal(precision, _) if *precision > 38 => cast_decimal_column(self, target),
            _ => None,
        }
    }

    fn save(&self, encoder: &mut Encoder, start: usize, end: usize) {
        self.inner.save(encoder, start, end)
    }

    fn len(&self) -> usize {
        self.inner.len()
    }

    fn push(&mut self, value: Value) {
        if let Value::Decimal(decimal) = value {
            // Block::push checks this first and returns an error.
            let Some(internal) = pushed_value(&decimal, self.precision, self.scale) else {
                panic!("{decimal} does not fit into {}", self.sql_type());
            };
            // pushed_value checked that it fits the storage.
            match self.nobits {
                NoBits::N32 => self.inner.push(Value::Int32(internal as i32)),
                NoBits::N64 => self.inner.push(Value::Int64(internal as i64)),
                NoBits::N128 => self.inner.push(Value::Int128(internal)),
            }
        } else {
            panic!("value should be decimal ({value:?})");
        }
    }

    fn at(&self, index: usize) -> ValueRef<'_> {
        let underlying: i128 = match self.nobits {
            NoBits::N32 => i128::from(i32::from(self.inner.at(index))),
            NoBits::N64 => i128::from(i64::from(self.inner.at(index))),
            NoBits::N128 => i128::from(self.inner.at(index)),
        };

        ValueRef::Decimal(Decimal::from_raw(
            underlying,
            self.precision,
            self.scale,
            self.nobits,
        ))
    }

    fn clone_instance(&self) -> BoxColumnData {
        Box::new(Self {
            inner: self.inner.clone_instance(),
            precision: self.precision,
            scale: self.scale,
            nobits: self.nobits,
        })
    }

    unsafe fn get_internal(
        &self,
        pointers: &[*mut *const u8],
        level: u8,
        _props: u32,
        expected: &SqlType,
    ) -> Result<()> {
        expect_type(self.sql_type(), expected)?;
        assert_eq!(level, 0);
        self.inner
            .get_internal(pointers, 0, 0, &self.inner.sql_type())?;
        *(pointers[2] as *mut NoBits) = self.nobits;
        Ok(())
    }

    fn get_timezone(&self) -> Option<Tz> {
        None
    }
}

impl<K: ColumnType> ColumnData for DecimalAdapter<K> {
    fn sql_type(&self) -> SqlType {
        SqlType::Decimal(self.precision, self.scale)
    }

    fn save(&self, encoder: &mut Encoder, start: usize, end: usize) {
        for i in start..end {
            if let ValueRef::Decimal(decimal) = self.at(i) {
                match self.nobits {
                    NoBits::N32 => {
                        let internal: i32 = decimal.internal();
                        encoder.write(internal);
                    }
                    NoBits::N64 => {
                        let internal: i64 = decimal.internal();
                        encoder.write(internal);
                    }
                    NoBits::N128 => encoder.write(decimal.internal128()),
                }
            } else {
                panic!("should be decimal");
            }
        }
    }

    fn len(&self) -> usize {
        self.column.len()
    }

    fn push(&mut self, _: Value) {
        unimplemented!()
    }

    fn at(&self, index: usize) -> ValueRef<'_> {
        if let ValueRef::Decimal(decimal) = self.column.at(index) {
            let mut d = decimal.set_scale(self.scale);
            d.precision = self.precision;
            d.nobits = self.nobits;
            ValueRef::Decimal(d)
        } else {
            panic!("should be decimal");
        }
    }

    fn clone_instance(&self) -> BoxColumnData {
        unimplemented!()
    }

    fn get_timezone(&self) -> Option<Tz> {
        None
    }
}

impl<K: ColumnType> ColumnData for NullableDecimalAdapter<K> {
    fn sql_type(&self) -> SqlType {
        SqlType::Nullable(SqlType::Decimal(self.precision, self.scale).into())
    }

    fn save(&self, encoder: &mut Encoder, start: usize, end: usize) {
        let (nulls, values) = extract_nulls_and_values::<Decimal, Self>(self, start, end).unwrap();
        encoder.write_bytes(nulls.as_ref());

        for value in values {
            let underlying = value.map_or(0, |v| v.internal128());

            match self.nobits {
                NoBits::N32 => {
                    encoder.write(underlying as i32);
                }
                NoBits::N64 => {
                    encoder.write(underlying as i64);
                }
                NoBits::N128 => {
                    encoder.write(underlying);
                }
            }
        }
    }

    fn len(&self) -> usize {
        self.column.len()
    }

    fn push(&mut self, _: Value) {
        unimplemented!()
    }

    fn at(&self, index: usize) -> ValueRef<'_> {
        let value: Option<Decimal> = Option::from_sql(self.column.at(index)).unwrap();
        match value {
            None => ValueRef::Nullable(Either::Left(self.sql_type().into())),
            Some(mut v) => {
                v = v.set_scale(self.scale);
                v.precision = self.precision;
                v.nobits = self.nobits;
                let inner = ValueRef::Decimal(v);
                ValueRef::Nullable(Either::Right(Box::new(inner)))
            }
        }
    }

    fn clone_instance(&self) -> BoxColumnData {
        unimplemented!()
    }

    fn get_timezone(&self) -> Option<Tz> {
        self.column.data.get_timezone()
    }
}
