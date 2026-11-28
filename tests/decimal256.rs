/*
 * clickhouse-native-rs — Asynchronous ClickHouse client for Rust over the native TCP protocol
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/clickhouse-native-rs
 * SPDX-License-Identifier: MIT
 */

//! Decimal256: decimals of 39 to 76 digits, read from the server, inserted
//! and cast to and from the narrower decimals.

#![cfg(feature = "tokio_io")]

use std::env;

use clickhouse_native_rs::{
    row,
    types::{Decimal, Decimal256},
    Block, ClientHandle, Pool,
};

async fn client() -> ClientHandle {
    #[cfg(not(feature = "_tls"))]
    let default = "tcp://localhost:9000?compression=lz4&ping_timeout=2s&retry_timeout=3s";
    #[cfg(feature = "_tls")]
    let default = "tcp://localhost:9440?compression=lz4&ping_timeout=2s&retry_timeout=3s&secure=true&skip_verify=true";
    let url = env::var("DATABASE_URL").unwrap_or_else(|_| default.into());
    Pool::new(url).get_handle().await.unwrap()
}

fn d256(text: &str) -> Decimal256 {
    text.parse().unwrap()
}

#[tokio::test]
async fn test_decimal256_from_the_server() {
    let mut client = client().await;
    let nines = "9".repeat(76);
    let block = client
        .query(format!(
            "SELECT toDecimal256('-123456789012345678901234567890123456789.0123456789', 10) AS d, \
             toDecimal256('{nines}', 0) AS largest, toDecimal256(0, 3) AS zero, \
             CAST(NULL, 'Nullable(Decimal256(5))') AS null, toUInt8(9) AS canary"
        ))
        .fetch_all()
        .await
        .unwrap();

    assert_eq!(
        block.get_column("d").unwrap().sql_type().to_string(),
        "Decimal(76, 10)"
    );
    let d: Decimal256 = block.get(0, "d").unwrap();
    assert_eq!(
        d.to_string(),
        "-123456789012345678901234567890123456789.0123456789"
    );
    let largest: Decimal256 = block.get(0, "largest").unwrap();
    assert_eq!(largest.to_string(), nines);
    let zero: Decimal256 = block.get(0, "zero").unwrap();
    assert_eq!(zero.to_string(), "0.000");
    let null: Option<Decimal256> = block.get(0, "null").unwrap();
    assert_eq!(null, None);
    let canary: u8 = block.get(0, "canary").unwrap();
    assert_eq!(canary, 9);
}

#[tokio::test]
async fn test_decimal256_round_trip() {
    let mut client = client().await;
    client
        .execute("DROP TABLE IF EXISTS decimal256_round_trip")
        .await
        .unwrap();
    client
        .execute(
            "CREATE TABLE decimal256_round_trip (
                id UInt32, d Decimal256(10), n Nullable(Decimal(50, 5)),
                wide Decimal(40, 2), narrow Decimal(18, 2)
            ) ENGINE = Memory",
        )
        .await
        .unwrap();

    // The largest and smallest values of Decimal256(10), and some between.
    let extreme = format!("{}.{}", "9".repeat(66), "9".repeat(10));
    let d = vec![
        d256(&extreme),
        d256(&format!("-{extreme}")),
        d256("0.0000000001"),
    ];
    let n = vec![
        Some(d256("12345678901234567890123456789012345678901234.56789")),
        None,
        Some(d256("-1.00000")),
    ];
    // Decimal values widen to Decimal(40, 2); Decimal256 values narrow to
    // Decimal(18, 2) when they fit.
    let wide = vec![
        Decimal::new(12_345, 2),
        Decimal::new(-1, 2),
        Decimal::new(0, 2),
    ];
    let narrow = vec![d256("123.45"), d256("-0.01"), d256("9999999999999999.99")];
    let block = Block::new()
        .column("id", vec![0_u32, 1, 2])
        .column("d", d.clone())
        .column("n", n.clone())
        .column("wide", wide.clone())
        .column("narrow", narrow.clone());
    client.insert("decimal256_round_trip", block).await.unwrap();

    let block = client
        .query("SELECT d, n, wide, narrow, toDecimalString(d, 10) AS text FROM decimal256_round_trip ORDER BY id")
        .fetch_all()
        .await
        .unwrap();
    for row in 0..3 {
        let read: Decimal256 = block.get(row, "d").unwrap();
        assert_eq!(read, d[row], "row {row}");
        let text: String = block.get(row, "text").unwrap();
        assert_eq!(
            read.to_string(),
            text,
            "row {row}: our text vs the server's"
        );
        let read: Option<Decimal256> = block.get(row, "n").unwrap();
        assert_eq!(read, n[row], "row {row}");
        let read: Decimal256 = block.get(row, "wide").unwrap();
        assert_eq!(read, Decimal256::from(wide[row].clone()), "row {row}");
        let read: Decimal = block.get(row, "narrow").unwrap();
        assert_eq!(read.to_string(), narrow[row].to_string(), "row {row}");
    }

    // Values with more digits than the target's precision.
    let failing = |n: Decimal256, narrow: Decimal256| {
        Block::new()
            .column("id", vec![3_u32])
            .column("d", vec![d256("1.0000000000")])
            .column("n", vec![Some(n)])
            .column("wide", vec![Decimal::new(1, 2)])
            .column("narrow", vec![narrow])
    };
    for (column, block) in [
        (
            "n",
            failing(d256(&format!("{}.5", "1".repeat(50))), d256("1.00")),
        ),
        (
            "narrow",
            failing(d256("1.00000"), d256("12345678901234567.89")),
        ),
    ] {
        let err = client
            .insert("decimal256_round_trip", block)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("does not fit"), "{column}: {err}");
    }

    // A row of Decimal256 values.
    let mut block = Block::new();
    block
        .push(row! {
            id: 4_u32,
            d: d256("2.5000000000"),
            wide: Decimal::new(4, 2),
            narrow: d256("5.00")
        })
        .unwrap();
    client.insert("decimal256_round_trip", block).await.unwrap();
    let block = client
        .query("SELECT d, narrow FROM decimal256_round_trip WHERE id = 4")
        .fetch_all()
        .await
        .unwrap();
    let read: Decimal256 = block.get(0, "d").unwrap();
    assert_eq!(read, d256("2.5"));
    let read: Decimal = block.get(0, "narrow").unwrap();
    assert_eq!(read.to_string(), "5.00");

    client
        .execute("DROP TABLE decimal256_round_trip")
        .await
        .unwrap();
}

#[tokio::test]
async fn test_nullable_decimal256_narrows_with_nulls() {
    let mut client = client().await;
    client
        .execute("DROP TABLE IF EXISTS decimal256_nulls")
        .await
        .unwrap();
    client
        .execute("CREATE TABLE decimal256_nulls (n Nullable(Decimal(18, 2))) ENGINE = Memory")
        .await
        .unwrap();
    // A NULL takes the narrower type of the table.
    let values = vec![Some(d256("1.25")), None, Some(d256("-3.50"))];
    let block = Block::new().column("n", values);
    client.insert("decimal256_nulls", block).await.unwrap();
    let block = client
        .query("SELECT n FROM decimal256_nulls")
        .fetch_all()
        .await
        .unwrap();
    let read: Vec<Option<String>> = (0..block.row_count())
        .map(|row| {
            block
                .get::<Option<Decimal>, _>(row, "n")
                .unwrap()
                .map(|d| d.to_string())
        })
        .collect();
    assert_eq!(read, vec![Some("1.25".into()), None, Some("-3.50".into())]);
    client.execute("DROP TABLE decimal256_nulls").await.unwrap();
}

#[tokio::test]
async fn test_decimal256_inside_arrays_and_nullables() {
    use std::sync::Arc;

    use clickhouse_native_rs::types::{SqlType, Value};

    let mut client = client().await;
    client
        .execute("DROP TABLE IF EXISTS decimal256_nested")
        .await
        .unwrap();
    client
        .execute(
            "CREATE TABLE decimal256_nested (
                n UInt32, a Array(Decimal(40, 2)), b Array(Decimal(18, 2)), p Nullable(Decimal256(2))
            ) ENGINE = Memory",
        )
        .await
        .unwrap();

    // Arrays of Decimal256 into Decimal(40, 2) and Decimal(18, 2), and plain
    // Decimal256 values into a nullable column.
    let array = |values: &[&str]| {
        Value::Array(
            SqlType::Decimal(76, 2).into(),
            Arc::new(values.iter().map(|v| Value::from(d256(v))).collect()),
        )
    };
    let mut block = Block::new();
    block
        .push(vec![
            ("n".to_string(), Value::UInt32(1)),
            ("a".to_string(), array(&["1.25", "-2.50"])),
            ("b".to_string(), array(&["3.75"])),
            ("p".to_string(), Value::from(d256("4.00"))),
        ])
        .unwrap();
    client.insert("decimal256_nested", block).await.unwrap();

    let block = client
        .query("SELECT toString(a) AS a, toString(b) AS b, p FROM decimal256_nested")
        .fetch_all()
        .await
        .unwrap();
    let a: String = block.get(0, "a").unwrap();
    assert_eq!(a, "[1.25,-2.5]");
    let b: String = block.get(0, "b").unwrap();
    assert_eq!(b, "[3.75]");
    let p: Option<Decimal256> = block.get(0, "p").unwrap();
    assert_eq!(p, Some(d256("4")));

    // An element that does not fit the narrower array is an error.
    let mut block = Block::new();
    block
        .push(vec![
            ("n".to_string(), Value::UInt32(2)),
            ("a".to_string(), array(&[])),
            ("b".to_string(), array(&["12345678901234567.89"])),
            ("p".to_string(), Value::from(d256("1.00"))),
        ])
        .unwrap();
    assert!(client.insert("decimal256_nested", block).await.is_err());

    client
        .execute("DROP TABLE decimal256_nested")
        .await
        .unwrap();
}
