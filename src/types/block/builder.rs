use std::{borrow::Cow, marker};

use chrono_tz::Tz;
use either::Either;

use crate::{
    errors::{Error, FromSqlError, Result},
    types::{
        block::ColumnIdx,
        column::{
            date::{has_checked_leaf, leaves_fit},
            datetime64::DEFAULT_TZ,
            decimal::{check_decimal_push, may_hold_decimal},
            tuple::tuple_shape_fits,
            ArcColumnWrapper, ColumnData,
        },
        Column, ColumnType, SqlType, Value,
    },
    Block,
};

pub trait RowBuilder {
    fn apply<K: ColumnType>(self, block: &mut Block<K>) -> Result<()>;

    /// Checks the values of the row against `block` before any of them is
    /// pushed, so that a rejected row leaves no partial row.
    #[doc(hidden)]
    fn check<K: ColumnType>(&self, _block: &Block<K>) -> Result<()> {
        Ok(())
    }

    /// Pushes the values of a row that `check` accepted.
    #[doc(hidden)]
    fn apply_checked<K: ColumnType>(self, block: &mut Block<K>) -> Result<()>
    where
        Self: Sized,
    {
        self.apply(block)
    }
}

pub struct RNil;

pub struct RCons<T>
where
    T: RowBuilder,
{
    key: Cow<'static, str>,
    value: Value,
    tail: T,
}

impl RNil {
    pub fn put(self, key: Cow<'static, str>, value: Value) -> RCons<Self> {
        RCons {
            key,
            value,
            tail: RNil,
        }
    }
}

impl<T> RCons<T>
where
    T: RowBuilder,
{
    pub fn put(self, key: Cow<'static, str>, value: Value) -> RCons<Self> {
        RCons {
            key,
            value,
            tail: self,
        }
    }
}

impl RowBuilder for RNil {
    #[inline(always)]
    fn apply<K: ColumnType>(self, _block: &mut Block<K>) -> Result<()> {
        Ok(())
    }
}

impl<T> RowBuilder for RCons<T>
where
    T: RowBuilder,
{
    fn apply<K: ColumnType>(self, block: &mut Block<K>) -> Result<()> {
        self.check(block)?;
        self.apply_checked(block)
    }

    fn check<K: ColumnType>(&self, block: &Block<K>) -> Result<()> {
        check_param(&self.key, &self.value, block)?;
        self.tail.check(block)
    }

    #[inline(always)]
    fn apply_checked<K: ColumnType>(self, block: &mut Block<K>) -> Result<()> {
        put_param(self.key, self.value, block)?;
        self.tail.apply_checked(block)
    }
}

impl RowBuilder for Vec<(String, Value)> {
    fn apply<K: ColumnType>(self, block: &mut Block<K>) -> Result<()> {
        self.check(block)?;
        self.apply_checked(block)
    }

    fn apply_checked<K: ColumnType>(self, block: &mut Block<K>) -> Result<()> {
        for (k, v) in self {
            put_param(k.into(), v, block)?;
        }
        Ok(())
    }

    fn check<K: ColumnType>(&self, block: &Block<K>) -> Result<()> {
        for (k, v) in self {
            check_param(k, v, block)?;
        }
        Ok(())
    }
}

fn put_param<K: ColumnType>(
    key: Cow<'static, str>,
    value: Value,
    block: &mut Block<K>,
) -> Result<()> {
    let col_index = match key.as_ref().get_index(&block.columns) {
        Ok(col_index) => col_index,
        Err(Error::FromSql(FromSqlError::OutOfRange)) => {
            if block.row_count() <= 1 {
                let sql_type = From::from(value.clone());

                let timezone = extract_timezone(&value);

                let column = Column {
                    name: key.clone().into(),
                    data: <dyn ColumnData>::from_type::<ArcColumnWrapper>(
                        sql_type,
                        timezone,
                        block.capacity,
                    )?,
                    _marker: marker::PhantomData,
                };

                block.columns.push(column);
                return put_param(key, value, block);
            } else {
                return Err(Error::FromSql(FromSqlError::OutOfRange));
            }
        }
        Err(err) => return Err(err),
    };

    block.columns[col_index].push(value);
    Ok(())
}

/// Checks a value against the column it goes to: an existing one, or the one
/// `put_param` makes from the value.
fn check_param<K: ColumnType>(key: &str, value: &Value, block: &Block<K>) -> Result<()> {
    let column = key
        .get_index(&block.columns)
        .ok()
        .map(|index| &block.columns[index]);
    let sql_type = match column {
        Some(column) => column.sql_type(),
        None => SqlType::from(value.clone()),
    };
    let invalid = |dst: &SqlType| {
        Err(Error::FromSql(FromSqlError::InvalidType {
            src: SqlType::from(value.clone()).to_string(),
            dst: dst.to_string(),
        }))
    };
    // A value no alternative of a Variant takes, at any depth, is an error,
    // not a panic: in the column it goes to, or the one made from it.
    if !crate::types::column::variant::variants_take(&sql_type, value) {
        return invalid(&sql_type);
    }
    // A JSON column takes objects, and one of texts texts too.
    if let Some(column) = column {
        if matches!(sql_type, SqlType::Json(_)) {
            let takes = match value {
                Value::Json(_) => true,
                Value::String(_) => column.data.json_parts().is_none(),
                _ => false,
            };
            if !takes {
                return invalid(&sql_type);
            }
        }
    }
    // A value that is not a tuple goes into a tuple column only as an error.
    if column.is_some_and(|column| column.is_tuple()) && !matches!(value, Value::Tuple(_)) {
        return invalid(&sql_type);
    }
    if !may_hold_decimal(value)
        && !matches!(
            value,
            Value::Date32(_) | Value::Time(_) | Value::Time64(..) | Value::Interval(..)
        )
    {
        return Ok(());
    }
    // A date that does not fit would wrap around in a Date column.
    if !tuple_shape_fits(&sql_type, value)
        || (has_checked_leaf(&sql_type) && !leaves_fit(&sql_type, value))
    {
        return invalid(&sql_type);
    }
    check_decimal_push(key, &sql_type, value)
}

fn extract_timezone(value: &Value) -> Tz {
    match value {
        Value::Date(_) => *DEFAULT_TZ,
        Value::DateTime(_, tz) => *tz,
        Value::Nullable(Either::Right(d)) => extract_timezone(d),
        Value::Array(_, data) => {
            if let Some(v) = data.first() {
                extract_timezone(v)
            } else {
                *DEFAULT_TZ
            }
        }
        _ => *DEFAULT_TZ,
    }
}

#[cfg(test)]
mod test {
    use chrono::prelude::*;
    use chrono_tz::Tz::{self, UTC};

    use crate::{
        row,
        types::{DateTimeType, Decimal, Simple, SqlType},
    };

    use super::*;

    #[test]
    fn test_push_row() {
        let date_value: NaiveDate = NaiveDate::from_ymd_opt(2016, 10, 22).unwrap();
        let date_time_value: DateTime<Tz> = UTC.with_ymd_and_hms(2014, 7, 8, 14, 0, 0).unwrap();

        let decimal = Decimal::of(2.0_f64, 4);

        let mut block = Block::<Simple>::new();
        block
            .push(row! {
                i8_field: 1_i8,
                i16_field: 1_i16,
                i32_field: 1_i32,
                i64_field: 1_i64,

                u8_field: 1_u8,
                u16_field: 1_u16,
                u32_field: 1_u32,
                u64_field: 1_u64,

                f32_field: 4.66_f32,
                f64_field: 2.71_f64,

                str_field: "text",
                opt_filed: Some("text"),
                nil_filed: Option::<&str>::None,

                date_field: date_value,
                date_time_field: date_time_value,

                decimal_field: decimal
            })
            .unwrap();

        assert_eq!(block.row_count(), 1);

        assert_eq!(block.columns[0].sql_type(), SqlType::Int8);
        assert_eq!(block.columns[1].sql_type(), SqlType::Int16);
        assert_eq!(block.columns[2].sql_type(), SqlType::Int32);
        assert_eq!(block.columns[3].sql_type(), SqlType::Int64);

        assert_eq!(block.columns[4].sql_type(), SqlType::UInt8);
        assert_eq!(block.columns[5].sql_type(), SqlType::UInt16);
        assert_eq!(block.columns[6].sql_type(), SqlType::UInt32);
        assert_eq!(block.columns[7].sql_type(), SqlType::UInt64);

        assert_eq!(block.columns[8].sql_type(), SqlType::Float32);
        assert_eq!(block.columns[9].sql_type(), SqlType::Float64);

        assert_eq!(block.columns[10].sql_type(), SqlType::String);
        assert_eq!(
            block.columns[11].sql_type(),
            SqlType::Nullable(SqlType::String.into())
        );
        assert_eq!(
            block.columns[12].sql_type(),
            SqlType::Nullable(SqlType::String.into())
        );

        assert_eq!(block.columns[13].sql_type(), SqlType::Date);
        assert_eq!(
            block.columns[14].sql_type(),
            SqlType::DateTime(DateTimeType::Chrono)
        );
        assert_eq!(block.columns[15].sql_type(), SqlType::Decimal(18, 4));
    }

    #[test]
    fn test_json_columns_take_objects() {
        let object =
            |n: u8| Value::Json(std::sync::Arc::new(vec![("n".to_owned(), Value::from(n))]));
        let mut block = Block::<Simple>::new();
        block.push(row! { j: object(1) }).unwrap();
        block.push(row! { j: object(2) }).unwrap();
        assert_eq!(block.columns[0].sql_type(), SqlType::Json("JSON".into()));
        // Anything else is an error, and the block keeps its rows.
        block.push(row! { j: "{}" }).unwrap_err();
        block.push(row! { j: 3_u8 }).unwrap_err();
        assert_eq!(block.row_count(), 2);
        let text: String = block.get(1, "j").unwrap();
        assert_eq!(text, r#"{"n":2}"#);
    }
}
