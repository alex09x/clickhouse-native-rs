use chrono_tz::Tz;
use std::sync::Arc;

use crate::{
    binary::Encoder,
    errors::{Error, FromSqlError, Result},
    types::{column::list::List, SqlType, Value, ValueRef},
};

pub(crate) type ArcColumnData = Arc<dyn ColumnData + Send + Sync>;

pub(crate) type BoxColumnData = Box<dyn ColumnData + Send + Sync>;

pub trait LowCardinalityAccessor {
    fn get_string(&self, _index: usize) -> &[u8] {
        unimplemented!()
    }
}

pub trait ColumnData {
    fn sql_type(&self) -> SqlType;
    fn save(&self, encoder: &mut Encoder, start: usize, end: usize);
    fn len(&self) -> usize;
    fn push(&mut self, value: Value);
    fn at(&self, index: usize) -> ValueRef<'_>;

    fn clone_instance(&self) -> BoxColumnData;

    /// Writes the state prefixes of the column, before its data. Most columns
    /// have them by their type; a Dynamic one names its types there, and the
    /// columns that hold others ask them.
    fn save_prefix(&self, encoder: &mut Encoder) {
        super::state_prefix::write_state_prefix(encoder, &self.sql_type());
    }

    /// Hands out raw pointers to the storage of the node at `level` for the
    /// fast iterators. `expected` is the type the caller is about to read
    /// that storage as: the node that writes the pointers checks it against
    /// its own type and fails instead, so a mismatched type is an error, not
    /// a misread of memory.
    ///
    /// # Safety
    ///
    /// `pointers` must hold as many writable slots as the node that `level`
    /// and `props` reach fills, each of the kind it writes there (a pointer, a
    /// `usize` or a `NoBits`): the layout depends on that node and on the
    /// access (a numeric leaf writes its data and length, a concatenated
    /// column at level `0xff` one pointer to its chunks), which matching
    /// `expected` does not check. The pointers it writes must not be used
    /// after the column is dropped or changed.
    unsafe fn get_internal(
        &self,
        _pointers: &[*mut *const u8],
        _level: u8,
        _props: u32,
        _expected: &SqlType,
    ) -> Result<()> {
        Err(Error::FromSql(FromSqlError::UnsupportedOperation))
    }

    /// Like [`ColumnData::get_internal`], for nodes that fill a structure.
    ///
    /// # Safety
    ///
    /// `data` must point to a properly aligned, writable instance of the
    /// structure that the node reached through `level` and `props` fills: for
    /// a `LowCardinality` column, `LowCardinalityInternals` at level 1 (its
    /// keys) and its dictionary's structure at level 0 (`DateTimeInternals`
    /// for dates), with the same `expected` type for both. The pointers it
    /// writes must not be used after the column is dropped or changed.
    unsafe fn get_internals(
        &self,
        _data: *mut (),
        _level: u8,
        _props: u32,
        _expected: &SqlType,
    ) -> Result<()> {
        Err(Error::FromSql(FromSqlError::UnsupportedOperation))
    }

    fn cast_to(&self, _this: &ArcColumnData, _target: &SqlType) -> Option<ArcColumnData> {
        None
    }

    fn get_timezone(&self) -> Option<Tz>;

    fn get_low_cardinality_accessor(&self) -> Option<&dyn LowCardinalityAccessor> {
        None
    }

    /// The element columns of a tuple column.
    fn tuple_elements(&self) -> Option<&[ArcColumnData]> {
        None
    }

    /// The null map (1 for NULL) and the inner column of a nullable column.
    fn nullable_parts(&self) -> Option<(&[u8], &ArcColumnData)> {
        None
    }

    /// The offsets (where each row ends) and the elements of an array column.
    fn array_parts(&self) -> Option<(&List<u64>, &ArcColumnData)> {
        None
    }

    /// The offsets, the keys and the values of a map column.
    fn map_parts(&self) -> Option<(&List<u64>, &ArcColumnData, &ArcColumnData)> {
        None
    }

    /// Writes the picked rows of a LowCardinality column (slot 0 for `None`)
    /// and returns true; any other column writes nothing and returns false.
    fn save_low_cardinality_picks(&self, _encoder: &mut Encoder, _picks: &[Option<usize>]) -> bool {
        false
    }

    /// The values of a SimpleAggregateFunction column.
    fn simple_aggregate_inner(&self) -> Option<&ArcColumnData> {
        None
    }

    /// The typed and the dynamic paths of a JSON column, each in the order
    /// of the paths.
    #[allow(clippy::type_complexity)]
    fn json_parts(&self) -> Option<(&[(String, ArcColumnData)], &[(String, ArcColumnData)])> {
        None
    }

    /// A Dynamic column as one of another limit of types.
    fn with_dynamic_limit(&self, _limit: Option<usize>) -> Option<ArcColumnData> {
        None
    }

    /// The discriminators, the row of each row in its alternative and the
    /// alternatives of a Variant column.
    fn variant_parts(&self) -> Option<(&[u8], &[usize], &[ArcColumnData])> {
        None
    }
}

/// The column behind `column`, copied first when it is shared, so that a
/// push into a cloned block leaves the original alone.
pub(crate) fn make_mut(column: &mut ArcColumnData) -> &mut (dyn ColumnData + Send + Sync) {
    if Arc::get_mut(column).is_none() {
        *column = Arc::from(column.clone_instance());
    }
    Arc::get_mut(column).expect("a column that was just copied is not shared")
}

/// Checks in `get_internal` that the node handing out its storage has the
/// type the caller is about to read it as.
pub(crate) fn expect_type(own: SqlType, expected: &SqlType) -> Result<()> {
    if own == *expected {
        Ok(())
    } else {
        Err(Error::FromSql(FromSqlError::InvalidType {
            src: own.to_string(),
            dst: expected.to_string(),
        }))
    }
}

#[cfg(test)]
pub(crate) trait ColumnDataExt {
    fn append<T: Into<Value>>(&mut self, value: T);
}

#[cfg(test)]
impl<C: ColumnData> ColumnDataExt for C {
    fn append<T: Into<Value>>(&mut self, value: T) {
        self.push(value.into());
    }
}
