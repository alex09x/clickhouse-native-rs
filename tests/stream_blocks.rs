/*
 * clickhouse-native-rs — Asynchronous ClickHouse client for Rust over the native TCP protocol
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/clickhouse-native-rs
 * SPDX-License-Identifier: MIT
 */

//! `stream_blocks` and `stream` on empty and non-empty results.

#![cfg(feature = "tokio_io")]

use std::env;

use clickhouse_native_rs::{types::SqlType, Block, Pool};
use futures_util::TryStreamExt;

fn database_url() -> String {
    #[cfg(not(feature = "_tls"))]
    let default = "tcp://localhost:9000?compression=lz4&ping_timeout=2s&retry_timeout=3s";
    #[cfg(feature = "_tls")]
    let default = "tcp://localhost:9440?compression=lz4&ping_timeout=2s&retry_timeout=3s&secure=true&skip_verify=true";
    env::var("DATABASE_URL").unwrap_or_else(|_| default.into())
}

#[tokio::test]
async fn test_stream_blocks_of_an_empty_table_keeps_the_columns() {
    let pool = Pool::new(database_url());
    let mut client = pool.get_handle().await.unwrap();
    client
        .execute("DROP TABLE IF EXISTS stream_blocks_empty")
        .await
        .unwrap();
    client
        .execute("CREATE TABLE stream_blocks_empty (id UInt32, name String) ENGINE = Memory")
        .await
        .unwrap();

    let blocks: Vec<Block> = client
        .query("SELECT id, name FROM stream_blocks_empty")
        .stream_blocks()
        .try_collect()
        .await
        .unwrap();

    assert_eq!(blocks.len(), 1);
    let block = &blocks[0];
    assert_eq!(block.row_count(), 0);
    let columns: Vec<(&str, SqlType)> = block
        .columns()
        .iter()
        .map(|column| (column.name(), column.sql_type()))
        .collect();
    assert_eq!(
        columns,
        vec![("id", SqlType::UInt32), ("name", SqlType::String)]
    );

    let rows: Vec<_> = client
        .query("SELECT id, name FROM stream_blocks_empty")
        .stream()
        .try_collect()
        .await
        .unwrap();
    assert!(rows.is_empty());

    client
        .execute("DROP TABLE stream_blocks_empty")
        .await
        .unwrap();
}

#[tokio::test]
async fn test_stream_blocks_with_rows_has_no_extra_block() {
    let pool = Pool::new(database_url());
    let mut client = pool.get_handle().await.unwrap();

    let blocks: Vec<Block> = client
        .query("SELECT number FROM numbers(10)")
        .stream_blocks()
        .try_collect()
        .await
        .unwrap();

    assert!(blocks.iter().all(|block| block.row_count() > 0));
    let rows: usize = blocks.iter().map(Block::row_count).sum();
    assert_eq!(rows, 10);
}
