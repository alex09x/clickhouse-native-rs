/*
 * clickhouse-native-rs — Asynchronous ClickHouse client for Rust over the native TCP protocol
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/clickhouse-native-rs
 * SPDX-License-Identifier: MIT
 */

//! The native protocol at the client's revision: what the server reads of
//! the client info, and the packets it sends besides data.

#![cfg(feature = "tokio_io")]

use std::{
    env,
    str::FromStr,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use clickhouse_native_rs::{errors::Error, types::Query, Block, ClientHandle, Options, Pool};

fn url() -> String {
    #[cfg(not(feature = "_tls"))]
    let default = "tcp://localhost:9000?compression=lz4&ping_timeout=2s&retry_timeout=3s";
    #[cfg(feature = "_tls")]
    let default = "tcp://localhost:9440?compression=lz4&ping_timeout=2s&retry_timeout=3s&secure=true&skip_verify=true";
    env::var("DATABASE_URL").unwrap_or_else(|_| default.into())
}

async fn client_with(options: Options) -> ClientHandle {
    Pool::new(options).get_handle().await.unwrap()
}

/// A marker no other query has, to find this one in the query log.
fn marker(name: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("{name}_{nanos}")
}

#[tokio::test]
async fn test_the_server_reads_the_client_info() {
    let mut client = client_with(Options::from_str(&url()).unwrap()).await;
    let marker = marker("client_info");
    client
        .query(format!("SELECT 1 AS {marker}"))
        .fetch_all()
        .await
        .unwrap();
    client.execute("SYSTEM FLUSH LOGS").await.unwrap();

    let block = client
        .query(format!(
            "SELECT client_revision, client_name, client_version_major, client_version_minor, \
             client_version_patch, toUInt8(interface) AS interface, is_initial_query, \
             distributed_depth, toUInt8(abs(dateDiff('second', initial_query_start_time, now())) < 600) AS recent \
             FROM system.query_log WHERE type = 'QueryFinish' AND query LIKE '%{marker}%' \
             AND query NOT LIKE '%query_log%'"
        ))
        .fetch_all()
        .await
        .unwrap();
    assert_eq!(block.row_count(), 1, "{block:?}");
    let revision: u32 = block.get(0, "client_revision").unwrap();
    assert_eq!(revision, 54492);
    let name: String = block.get(0, "client_name").unwrap();
    assert_eq!(name, "clickhouse-native-rs");
    let version: Vec<u32> = ["major", "minor", "patch"]
        .iter()
        .map(|part| {
            block
                .get(0, format!("client_version_{part}").as_str())
                .unwrap()
        })
        .collect();
    let expected: Vec<u32> = env!("CARGO_PKG_VERSION")
        .split('.')
        .map(|part| part.parse().unwrap())
        .collect();
    assert_eq!(version, expected, "the version of this release");
    let interface: u8 = block.get(0, "interface").unwrap();
    assert_eq!(interface, 1, "TCP");
    let initial: u8 = block.get(0, "is_initial_query").unwrap();
    assert_eq!(initial, 1);
    let depth: u64 = block.get(0, "distributed_depth").unwrap();
    assert_eq!(depth, 0);
    let recent: u8 = block.get(0, "recent").unwrap();
    assert_eq!(recent, 1, "the initial query start time");
}

#[tokio::test]
async fn test_kill_a_query_by_its_id() {
    // The id given to a query is its query_id on the server, so the query
    // shows under it in system.processes and KILL QUERY finds it by it.
    let pool = Pool::new(Options::from_str(&url()).unwrap());
    let mut client = pool.get_handle().await.unwrap();
    let mut killer = pool.get_handle().await.unwrap();
    let id = marker("kill_by_id");
    let query =
        Query::new("SELECT sleepEachRow(3) FROM numbers(20) SETTINGS max_block_size = 1").id(&id);
    let started = Instant::now();
    let running = tokio::spawn(async move { client.query(query).fetch_all().await });

    let processes =
        format!("SELECT query_id, initial_query_id FROM system.processes WHERE query_id = '{id}'");
    let mut block = killer.query(&processes).fetch_all().await.unwrap();
    for _ in 0..50 {
        if block.row_count() > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        block = killer.query(&processes).fetch_all().await.unwrap();
    }
    assert_eq!(
        block.row_count(),
        1,
        "the query runs under its id: {block:?}"
    );
    let initial: String = block.get(0, "initial_query_id").unwrap();
    assert_eq!(initial, id);

    let killed = killer
        .query(format!("KILL QUERY WHERE query_id = '{id}' SYNC"))
        .fetch_all()
        .await
        .unwrap();
    assert_eq!(killed.row_count(), 1, "{killed:?}");
    match running.await.unwrap() {
        Err(Error::Server(err)) => assert_eq!(err.code, 394, "{err}"), // QUERY_WAS_CANCELLED
        other => panic!("the query was not cancelled: {other:?}"),
    }
    assert!(started.elapsed() < Duration::from_secs(30));
}

#[tokio::test]
async fn test_logs_and_profile_events_between_data() {
    // The server sends its logs at this level, and profile events while a
    // query runs; the client reads past both.
    let options = Options::from_str(&url())
        .unwrap()
        .with_setting("send_logs_level", "trace", true);
    let mut client = client_with(options).await;

    let block = client
        .query("SELECT number, sleepEachRow(0.05) AS s FROM numbers(6) SETTINGS max_block_size = 1")
        .fetch_all()
        .await
        .unwrap();
    assert_eq!(block.row_count(), 6);
    let sum: u64 = client
        .query("SELECT sum(number) AS s FROM numbers(10000000)")
        .fetch_all()
        .await
        .unwrap()
        .get(0, "s")
        .unwrap();
    assert_eq!(sum, 49_999_995_000_000);

    // Inserts get profile events too.
    client
        .execute("DROP TABLE IF EXISTS protocol_insert")
        .await
        .unwrap();
    client
        .execute("CREATE TABLE protocol_insert (n UInt64, s String) ENGINE = Memory")
        .await
        .unwrap();
    let n: Vec<u64> = (0..100_000).collect();
    let s: Vec<String> = n.iter().map(|n| n.to_string()).collect();
    let block = Block::new().column("n", n).column("s", s);
    client.insert("protocol_insert", block).await.unwrap();
    let count: u64 = client
        .query("SELECT count() AS c FROM protocol_insert")
        .fetch_all()
        .await
        .unwrap()
        .get(0, "c")
        .unwrap();
    assert_eq!(count, 100_000);
    client.execute("DROP TABLE protocol_insert").await.unwrap();

    // The connection is still in step for the next query.
    client.ping().await.unwrap();
}
