use super::column_data::expect_type;
use super::column_data::make_mut;
use std::sync::Arc;

use crate::{
    binary::{Encoder, ReadEx},
    errors::{Error, FromSqlError, Result},
    types::{
        column::{
            column_data::{ArcColumnData, BoxColumnData},
            ArcColumnWrapper, ColumnData,
        },
        SqlType, Value, ValueRef,
    },
};

use chrono_tz::Tz;
use either::Either;

pub(crate) struct NullableColumnData {
    pub(crate) inner: ArcColumnData,
    pub(crate) nulls: Vec<u8>,
}

impl NullableColumnData {
    pub(crate) fn load<R: ReadEx>(
        reader: &mut R,
        type_name: &str,
        size: usize,
        tz: Tz,
    ) -> Result<Self> {
        let mut nulls = vec![0; size];
        reader.read_bytes(nulls.as_mut())?;
        let inner =
            <dyn ColumnData>::load_data::<ArcColumnWrapper, _>(reader, type_name, size, tz)?;
        Ok(NullableColumnData { inner, nulls })
    }
}

impl ColumnData for NullableColumnData {
    fn save_prefix(&self, encoder: &mut Encoder) {
        self.inner.save_prefix(encoder);
    }

    fn sql_type(&self) -> SqlType {
        let inner_type = self.inner.sql_type();
        SqlType::Nullable(inner_type.into())
    }

    fn save(&self, encoder: &mut Encoder, start: usize, end: usize) {
        let nulls: &[u8] = self.nulls.as_ref();
        encoder.write_bytes(&nulls[start..end]);
        self.inner.save(encoder, start, end);
    }

    fn len(&self) -> usize {
        assert_eq!(self.nulls.len(), self.inner.len());
        self.inner.len()
    }

    fn push(&mut self, value: Value) {
        let inner_column = make_mut(&mut self.inner);

        if let Value::Nullable(e) = value {
            match e {
                Either::Left(_) => {
                    // The placeholder of the column it goes to: a NULL of another
                    // type, such as of another interval unit, would not fit.
                    let default_value = Value::default(inner_column.sql_type());
                    inner_column.push(default_value);
                    self.nulls.push(true as u8);
                }
                Either::Right(inner) => {
                    inner_column.push(*inner);
                    self.nulls.push(false as u8);
                }
            }
        } else {
            inner_column.push(value);
            self.nulls.push(false as u8);
        }
    }

    fn at(&self, index: usize) -> ValueRef<'_> {
        if self.nulls[index] == 1 {
            let sql_type = self.inner.sql_type();
            ValueRef::Nullable(Either::Left(sql_type.into()))
        } else {
            let inner_value = self.inner.at(index);
            ValueRef::Nullable(Either::Right(Box::new(inner_value)))
        }
    }

    fn clone_instance(&self) -> BoxColumnData {
        Box::new(Self {
            inner: self.inner.clone(),
            nulls: self.nulls.clone(),
        })
    }

    unsafe fn get_internal(
        &self,
        pointers: &[*mut *const u8],
        level: u8,
        props: u32,
        expected: &SqlType,
    ) -> Result<()> {
        let own = self.sql_type();
        if level == own.level() {
            expect_type(own, expected)?;
            *pointers[0] = self.nulls.as_ptr();
            *(pointers[1] as *mut usize) = self.len();
            Ok(())
        } else {
            self.inner.get_internal(pointers, level, props, expected)
        }
    }

    /// The structures are filled by the nodes below, as the dates of an array.
    unsafe fn get_internals(
        &self,
        data_ptr: *mut (),
        level: u8,
        props: u32,
        expected: &SqlType,
    ) -> Result<()> {
        if level == self.sql_type().level() {
            return Err(Error::FromSql(FromSqlError::UnsupportedOperation));
        }
        self.inner.get_internals(data_ptr, level, props, expected)
    }

    fn cast_to(&self, _this: &ArcColumnData, target: &SqlType) -> Option<ArcColumnData> {
        if let SqlType::Nullable(inner_target) = target {
            if let Some(inner) = self.inner.cast_to(&self.inner, inner_target) {
                return Some(Arc::new(NullableColumnData {
                    inner,
                    nulls: self.nulls.clone(),
                }));
            }
        }
        None
    }

    fn get_timezone(&self) -> Option<Tz> {
        self.inner.get_timezone()
    }

    fn nullable_parts(&self) -> Option<(&[u8], &ArcColumnData)> {
        Some((&self.nulls, &self.inner))
    }
}
