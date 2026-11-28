/*
 * clickhouse-native-rs — Asynchronous ClickHouse client for Rust over the native TCP protocol
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/clickhouse-native-rs
 * SPDX-License-Identifier: MIT
 */

//! Decimal128: inserted, read back and compared, and read from values the
//! server computes.

#![cfg(feature = "tokio_io")]

use std::env;

use clickhouse_native_rs::{types::Decimal, Block, ClientHandle, Pool};
use futures_util::TryStreamExt;

async fn client() -> ClientHandle {
    #[cfg(not(feature = "_tls"))]
    let default = "tcp://localhost:9000?compression=lz4&ping_timeout=2s&retry_timeout=3s";
    #[cfg(feature = "_tls")]
    let default = "tcp://localhost:9440?compression=lz4&ping_timeout=2s&retry_timeout=3s&secure=true&skip_verify=true";
    let url = env::var("DATABASE_URL").unwrap_or_else(|_| default.into());
    Pool::new(url).get_handle().await.unwrap()
}

#[tokio::test]
async fn test_decimal128_round_trip() {
    let mut client = client().await;
    let values = [
        Decimal::new128(0, 10),
        Decimal::new128(1, 10),
        Decimal::new128(-1, 10),
        // The largest and smallest values of Decimal(38, 10).
        Decimal::new128(99_999_999_999_999_999_999_999_999_999_999_999_999, 10),
        Decimal::new128(-99_999_999_999_999_999_999_999_999_999_999_999_999, 10),
        Decimal::new128(12_345_678_901_234_567_890, 10),
    ];
    let nullable: Vec<Option<Decimal>> = values
        .iter()
        .enumerate()
        .map(|(i, v)| if i % 2 == 0 { Some(v.clone()) } else { None })
        .collect();
    // Decimal64 values written into a Decimal128 column of a finer scale.
    let narrow: Vec<Decimal> = (0..values.len() as i64)
        .map(|i| Decimal::new(-123_456 * i, 2))
        .collect();

    client
        .execute("DROP TABLE IF EXISTS decimal128_round_trip")
        .await
        .unwrap();
    client
        .execute(
            "CREATE TABLE decimal128_round_trip (
                id UInt32, d Decimal(38, 10), n Nullable(Decimal128(10)),
                narrow Decimal(38, 4)
            ) ENGINE = Memory",
        )
        .await
        .unwrap();
    let block = Block::new()
        .column("id", (0..values.len() as u32).collect::<Vec<_>>())
        .column("d", values.to_vec())
        .column("n", nullable.clone())
        .column("narrow", narrow.clone());
    client.insert("decimal128_round_trip", block).await.unwrap();

    let query = "SELECT id, d, n, narrow, toDecimalString(d, 10) AS text \
                 FROM decimal128_round_trip ORDER BY id";
    let block = client
        // toDecimalString keeps every fraction digit, as Display does.
        .query(query)
        .fetch_all()
        .await
        .unwrap();
    for (i, value) in values.iter().enumerate() {
        let d: Decimal = block.get(i, "d").unwrap();
        assert_eq!(d.internal128(), value.internal128(), "row {i}");
        assert_eq!(&d, value, "row {i}");
        let text: String = block.get(i, "text").unwrap();
        assert_eq!(d.to_string(), text, "row {i}: our text vs the server's");
        let n: Option<Decimal> = block.get(i, "n").unwrap();
        assert_eq!(
            n.map(|n| n.internal128()),
            nullable[i].as_ref().map(Decimal::internal128),
            "row {i}"
        );
        let wide: Decimal = block.get(i, "narrow").unwrap();
        assert_eq!(wide, narrow[i], "row {i}");
        assert_eq!(wide.scale(), 4, "row {i}");
    }

    // The column iterator reads the 16-byte values directly.
    let blocks: Vec<Block> = client
        .query(query)
        .stream_blocks()
        .try_collect()
        .await
        .unwrap();
    let iterated: Vec<Decimal> = blocks
        .iter()
        .flat_map(|b| b.get_column("d").unwrap().iter::<Decimal>().unwrap())
        .collect();
    assert_eq!(iterated, values);

    client
        .execute("DROP TABLE decimal128_round_trip")
        .await
        .unwrap();
}

#[tokio::test]
async fn test_decimal128_from_the_server() {
    let mut client = client().await;
    let block = client
        .query(
            "SELECT toDecimal128('-12345678901234567890.123456789', 9) AS d, \
             toDecimal128(0, 3) AS zero, \
             CAST(7, 'Decimal(20, 0)') AS integral",
        )
        .fetch_all()
        .await
        .unwrap();

    let d: Decimal = block.get(0, "d").unwrap();
    assert_eq!(d.to_string(), "-12345678901234567890.123456789");
    assert_eq!(d.internal128(), -12_345_678_901_234_567_890_123_456_789);
    let zero: Decimal = block.get(0, "zero").unwrap();
    assert_eq!(zero.to_string(), "0.000");
    let integral: Decimal = block.get(0, "integral").unwrap();
    assert_eq!(integral.to_string(), "7");

    let sum: Decimal = client
        .query("SELECT sum(toDecimal128(number, 2)) AS s FROM numbers(1000)")
        .fetch_all()
        .await
        .unwrap()
        .get(0, "s")
        .unwrap();
    assert_eq!(sum.internal128(), 499_500 * 100);
}

#[tokio::test]
async fn test_values_that_do_not_fit_are_an_error() {
    let mut client = client().await;
    let cases: Vec<(&str, &str, Block)> = vec![
        // 2^64 does not fit into the Int64 storage of Decimal(18, 0).
        (
            "decimal128_into_64",
            "Decimal(18, 0)",
            Block::new().column("v", vec![Decimal::new128(1 << 64, 0)]),
        ),
        (
            "decimal128_into_nullable_64",
            "Nullable(Decimal(18, 0))",
            Block::new().column("v", vec![None, Some(Decimal::new128(1 << 64, 0))]),
        ),
        // 1000 has more digits than Decimal(3, 0) holds, although it fits
        // the Int32 storage.
        (
            "decimal_precision",
            "Decimal(3, 0)",
            Block::new().column("v", vec![Decimal::new128(1000, 0)]),
        ),
        // 10^37 with two more fraction digits overflows an i128.
        (
            "decimal128_rescale_overflow",
            "Decimal(38, 2)",
            Block::new().column(
                "v",
                vec![Decimal::new128(
                    10_000_000_000_000_000_000_000_000_000_000_000_000,
                    0,
                )],
            ),
        ),
    ];
    for (table, column_type, block) in cases {
        client
            .execute(format!("DROP TABLE IF EXISTS {table}"))
            .await
            .unwrap();
        client
            .execute(format!(
                "CREATE TABLE {table} (v {column_type}) ENGINE = Memory"
            ))
            .await
            .unwrap();
        let err = client.insert(table, block).await.unwrap_err();
        assert!(
            err.to_string().contains("does not fit"),
            "{column_type}: {err}"
        );
        let rows: u64 = client
            .query(format!("SELECT count() AS n FROM {table}"))
            .fetch_all()
            .await
            .unwrap()
            .get(0, "n")
            .unwrap();
        assert_eq!(rows, 0, "{column_type}");
        client.execute(format!("DROP TABLE {table}")).await.unwrap();
    }
}

#[test]
fn test_push_rescales_to_the_column() {
    use clickhouse_native_rs::row;

    let mut block = Block::new();
    block.push(row! { d: Decimal::new(12_345, 2) }).unwrap();
    // A coarser value is stored at the column's scale of 2: 0.5 is 0.50.
    block.push(row! { d: Decimal::new(5, 1) }).unwrap();
    let d: Decimal = block.get(1, "d").unwrap();
    assert_eq!(d.to_string(), "0.50");

    // The column is Decimal(18, 2): 2^64 has more than 18 digits.
    let err = block
        .push(row! { d: Decimal::new128(1 << 64, 0) })
        .unwrap_err();
    assert!(err.to_string().contains("does not fit"), "{err}");
    assert_eq!(block.row_count(), 2);
}

#[test]
fn test_rejected_row_leaves_no_partial_row() {
    use clickhouse_native_rs::types::{SqlType, Value};
    use std::sync::Arc;

    let array = |values: Vec<Decimal>| {
        Value::Array(
            SqlType::Decimal(18, 2).into(),
            Arc::new(values.into_iter().map(Value::Decimal).collect()),
        )
    };
    let row = |id: u32, values: Vec<Decimal>| {
        vec![
            ("id".to_string(), Value::UInt32(id)),
            ("a".to_string(), array(values)),
        ]
    };

    let mut block = Block::new();
    block.push(row(1, vec![Decimal::new(1, 2)])).unwrap();
    // The second element of the array does not fit into Decimal(18, 2); the
    // row is rejected before its id is pushed.
    let err = block
        .push(row(
            2,
            vec![Decimal::new(2, 2), Decimal::new128(1 << 64, 0)],
        ))
        .unwrap_err();
    assert!(err.to_string().contains("does not fit"), "{err}");
    assert_eq!(block.row_count(), 1);
    let ids: Vec<u32> = block
        .get_column("id")
        .unwrap()
        .iter::<u32>()
        .unwrap()
        .copied()
        .collect();
    assert_eq!(ids, vec![1]);
    let arrays = block
        .get_column("a")
        .unwrap()
        .iter::<Vec<Decimal>>()
        .unwrap()
        .count();
    assert_eq!(arrays, 1);
}

#[test]
fn test_push_follows_the_column_storage() {
    use clickhouse_native_rs::{
        row,
        types::{SqlType, Value},
    };
    use std::sync::Arc;

    // A value is held to the column's storage, not to its precision, as a
    // column built from Vec<Decimal> is: i64::MAX fits Decimal(18, 0).
    let mut block = Block::new();
    block.push(row! { d: Decimal::new(i64::MAX, 0) }).unwrap();
    let d: Decimal = block.get(0, "d").unwrap();
    assert_eq!(d.internal128(), i128::from(i64::MAX));

    // A value that is not wrapped in Nullable goes into a nullable column.
    let mut block = Block::new()
        .column("id", vec![1_u32])
        .column("n", vec![Some(Decimal::new(1, 0))]);
    let err = block
        .push(row! { id: 2_u32, n: Decimal::new128(1 << 64, 0) })
        .unwrap_err();
    assert!(err.to_string().contains("does not fit"), "{err}");
    assert_eq!(block.row_count(), 1);

    // A new column takes the type its first value declares: the array says
    // Decimal(9, 0), which is stored as Int32.
    let array = Value::Array(
        SqlType::Decimal(9, 0).into(),
        Arc::new(vec![Value::Decimal(Decimal::new(10_000_000_000, 0))]),
    );
    let mut block = Block::new();
    let err = block
        .push(vec![
            ("id".to_string(), Value::UInt32(1)),
            ("a".to_string(), array),
        ])
        .unwrap_err();
    assert!(err.to_string().contains("does not fit"), "{err}");
    assert_eq!(block.row_count(), 0);
}
