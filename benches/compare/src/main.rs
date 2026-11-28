/*
 * clickhouse-native-rs — Asynchronous ClickHouse client for Rust over the native TCP protocol
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/clickhouse-native-rs
 * SPDX-License-Identifier: MIT
 */

//! INSERT and SELECT of the same trades table with four Rust ClickHouse
//! clients: clickhouse-native-rs, klickhouse and clickhouse-arrow over the
//! native protocol, and the clickhouse crate over HTTP.
//!
//! ```sh
//! NATIVE=host:9000 HTTP=http://host:8123 mitts run --release --locked
//! ```
//!
//! Every client inserts `ROWS` rows (default 500000) into a `Null` table,
//! from data already in the form it takes (columns, row structs or an Arrow
//! batch), and reads all rows of a `Memory` table filled once into the form
//! it gives. Each step runs `ITERATIONS` times (default 10); the report is
//! the median wall time, the process CPU time and the heap allocations of
//! that run. All of them compress with LZ4, the server too
//! (`network_compression_method = 'lz4'`), and insert synchronously
//! (`async_insert = 0`), so that an insert ends when the server has it.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    env,
    future::Future,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use arrow::{
    array::{Array, Date32Array, Int32Array, Int64Array, RecordBatch, StringArray},
    datatypes::{DataType, Field, Schema},
};
use chrono::NaiveDate;
use futures_util::StreamExt;

struct Counting;

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
static ALLOCATED_BYTES: AtomicU64 = AtomicU64::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        ALLOCATED_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        System.alloc(layout)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout)
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        ALLOCATED_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        System.alloc_zeroed(layout)
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        ALLOCATED_BYTES.fetch_add(new_size as u64, Ordering::Relaxed);
        System.realloc(ptr, layout, new_size)
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// CPU time of this process; not measured (zero) outside Unix.
#[cfg(not(unix))]
fn cpu_time() -> Duration {
    Duration::ZERO
}

#[cfg(unix)]
fn cpu_time() -> Duration {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    let usage = unsafe {
        libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr());
        usage.assume_init()
    };
    let to_duration = |t: libc::timeval| Duration::new(t.tv_sec as u64, t.tv_usec as u32 * 1000);
    to_duration(usage.ru_utime) + to_duration(usage.ru_stime)
}

struct Sample {
    wall: Duration,
    cpu: Duration,
    allocations: u64,
    bytes: u64,
}

async fn measure<Fut: Future<Output = ()>>(step: Fut) -> Sample {
    let allocations = ALLOCATIONS.load(Ordering::Relaxed);
    let bytes = ALLOCATED_BYTES.load(Ordering::Relaxed);
    let cpu = cpu_time();
    let wall = Instant::now();
    step.await;
    Sample {
        wall: wall.elapsed(),
        cpu: cpu_time() - cpu,
        allocations: ALLOCATIONS.load(Ordering::Relaxed) - allocations,
        bytes: ALLOCATED_BYTES.load(Ordering::Relaxed) - bytes,
    }
}

fn median(mut samples: Vec<Sample>) -> Sample {
    samples.sort_by_key(|s| s.wall);
    samples.swap_remove(samples.len() / 2)
}

fn row(client: &str, step: &str, sample: &Sample, rows: usize) {
    println!(
        "| {client} | {step} | {:.1} | {:.1} | {:.1} | {} | {:.1} |",
        sample.wall.as_secs_f64() * 1e3,
        sample.cpu.as_secs_f64() * 1e3,
        rows as f64 / sample.wall.as_secs_f64() / 1e6,
        sample.allocations,
        sample.bytes as f64 / (1 << 20) as f64,
    );
}

const SCHEMA: &str = "exchange Int32, symbol String, day Date, second Int32, \
                      side Int32, price Int64, amount Int64, trade_id Int32";

/// 2026-11-27, in days since 1970-01-01.
const DAY: i32 = 20_419;

fn symbol(i: usize) -> String {
    format!("SYM{}USDT", i % 500)
}

/// The rows of every client, as functions of the row number.
#[derive(Clone, Copy)]
struct Rows(usize);

impl Rows {
    fn exchange(i: usize) -> i32 {
        (i % 30) as i32
    }
    fn second(i: usize) -> i32 {
        (i % 86_400) as i32
    }
    fn side(i: usize) -> i32 {
        (i % 2) as i32
    }
    fn price(i: usize) -> i64 {
        1_000_000 + i as i64 * 7
    }
    fn amount(i: usize) -> i64 {
        i as i64 * 13 % 1_000_003
    }
}

mod native {
    use super::*;
    use clickhouse_native_rs::{types::Block, ClientHandle, Pool};

    pub fn block(rows: Rows) -> Block {
        let n = rows.0;
        let day = NaiveDate::from_ymd_opt(2026, 11, 27).unwrap();
        Block::new()
            .column("exchange", (0..n).map(Rows::exchange).collect::<Vec<_>>())
            .column("symbol", (0..n).map(symbol).collect::<Vec<_>>())
            .column("day", vec![day; n])
            .column("second", (0..n).map(Rows::second).collect::<Vec<_>>())
            .column("side", (0..n).map(Rows::side).collect::<Vec<_>>())
            .column("price", (0..n).map(Rows::price).collect::<Vec<_>>())
            .column("amount", (0..n).map(Rows::amount).collect::<Vec<_>>())
            .column("trade_id", (0..n).map(|i| i as i32).collect::<Vec<_>>())
    }

    pub async fn client(native: &str) -> ClientHandle {
        Pool::new(format!(
            "tcp://{native}?compression=lz4&network_compression_method=lz4&async_insert=0"
        ))
        .get_handle()
        .await
        .unwrap()
    }

    pub async fn insert(client: &mut ClientHandle, block: Block) {
        client.insert("compare_null", block).await.unwrap();
    }

    pub async fn select(client: &mut ClientHandle, rows: usize) {
        let block = client
            .query("SELECT * FROM compare_trades")
            .fetch_all()
            .await
            .unwrap();
        assert_eq!(block.row_count(), rows);
    }
}

mod klick {
    use super::*;
    use klickhouse::{Client, ClientOptions, Date};

    #[derive(klickhouse::Row, Clone)]
    pub struct Trade {
        exchange: i32,
        symbol: String,
        day: Date,
        second: i32,
        side: i32,
        price: i64,
        amount: i64,
        trade_id: i32,
    }

    pub fn trades(rows: Rows) -> Vec<Trade> {
        (0..rows.0)
            .map(|i| Trade {
                exchange: Rows::exchange(i),
                symbol: symbol(i),
                day: Date(DAY as u16),
                second: Rows::second(i),
                side: Rows::side(i),
                price: Rows::price(i),
                amount: Rows::amount(i),
                trade_id: i as i32,
            })
            .collect()
    }

    pub async fn client(native: &str) -> Client {
        let mut options = ClientOptions::default();
        options
            .settings
            .insert("network_compression_method".into(), "lz4".into());
        options.settings.insert("async_insert".into(), "0".into());
        Client::connect(native, options).await.unwrap()
    }

    pub async fn insert(client: &Client, trades: Vec<Trade>) {
        client
            .insert_native_block("INSERT INTO compare_null FORMAT native", trades)
            .await
            .unwrap();
    }

    pub async fn select(client: &Client, rows: usize) {
        let trades = client
            .query_collect::<Trade>("SELECT * FROM compare_trades")
            .await
            .unwrap();
        assert_eq!(trades.len(), rows);
    }
}

mod arrow_client {
    use super::*;
    use clickhouse_arrow::prelude::*;

    pub fn batch(rows: Rows) -> RecordBatch {
        let n = rows.0;
        let schema = Schema::new(vec![
            Field::new("exchange", DataType::Int32, false),
            Field::new("symbol", DataType::Utf8, false),
            Field::new("day", DataType::Date32, false),
            Field::new("second", DataType::Int32, false),
            Field::new("side", DataType::Int32, false),
            Field::new("price", DataType::Int64, false),
            Field::new("amount", DataType::Int64, false),
            Field::new("trade_id", DataType::Int32, false),
        ]);
        let columns: Vec<Arc<dyn Array>> = vec![
            Arc::new(Int32Array::from_iter_values((0..n).map(Rows::exchange))),
            Arc::new(StringArray::from_iter_values((0..n).map(symbol))),
            Arc::new(Date32Array::from(vec![DAY; n])),
            Arc::new(Int32Array::from_iter_values((0..n).map(Rows::second))),
            Arc::new(Int32Array::from_iter_values((0..n).map(Rows::side))),
            Arc::new(Int64Array::from_iter_values((0..n).map(Rows::price))),
            Arc::new(Int64Array::from_iter_values((0..n).map(Rows::amount))),
            Arc::new(Int32Array::from_iter_values((0..n).map(|i| i as i32))),
        ];
        RecordBatch::try_new(Arc::new(schema), columns).unwrap()
    }

    pub async fn client(native: &str) -> Client<ArrowFormat> {
        Client::<ArrowFormat>::builder()
            .with_endpoint(native)
            .with_username("default")
            .with_compression(CompressionMethod::LZ4)
            .with_setting("network_compression_method", "lz4")
            .with_setting("async_insert", 0)
            .build::<ArrowFormat>()
            .await
            .unwrap()
    }

    pub async fn insert(client: &Client<ArrowFormat>, batch: RecordBatch) {
        let mut stream = client
            .insert("INSERT INTO compare_null FORMAT Native", batch, None)
            .await
            .unwrap();
        while let Some(result) = stream.next().await {
            result.unwrap();
        }
    }

    pub async fn select(client: &Client<ArrowFormat>, rows: usize) {
        let batches = client
            .query("SELECT * FROM compare_trades", None)
            .await
            .unwrap()
            .collect::<Vec<_>>()
            .await;
        let read: usize = batches.into_iter().map(|b| b.unwrap().num_rows()).sum();
        assert_eq!(read, rows);
    }
}

mod http {
    use super::*;
    use clickhouse::{Client, Compression, Row};
    use serde::{Deserialize, Serialize};

    #[derive(Row, Serialize, Deserialize, Clone)]
    pub struct Trade {
        exchange: i32,
        symbol: String,
        day: u16,
        second: i32,
        side: i32,
        price: i64,
        amount: i64,
        trade_id: i32,
    }

    pub fn trades(rows: Rows) -> Vec<Trade> {
        (0..rows.0)
            .map(|i| Trade {
                exchange: Rows::exchange(i),
                symbol: symbol(i),
                day: DAY as u16,
                second: Rows::second(i),
                side: Rows::side(i),
                price: Rows::price(i),
                amount: Rows::amount(i),
                trade_id: i as i32,
            })
            .collect()
    }

    pub fn client(url: &str) -> Client {
        Client::default()
            .with_url(url)
            .with_compression(Compression::Lz4)
            .with_setting("async_insert", "0")
    }

    pub async fn insert(client: &Client, trades: Vec<Trade>) {
        let mut insert = client.insert::<Trade>("compare_null").await.unwrap();
        for trade in &trades {
            insert.write(trade).await.unwrap();
        }
        insert.end().await.unwrap();
    }

    pub async fn select(client: &Client, rows: usize) {
        let trades = client
            .query("SELECT * FROM compare_trades")
            .fetch_all::<Trade>()
            .await
            .unwrap();
        assert_eq!(trades.len(), rows);
    }
}

#[tokio::main]
async fn main() {
    let native = env::var("NATIVE").unwrap_or_else(|_| "localhost:9000".into());
    let url = env::var("HTTP").unwrap_or_else(|_| "http://localhost:8123".into());
    let rows: usize = env::var("ROWS").map_or(500_000, |v| v.parse().unwrap());
    let iterations: usize = env::var("ITERATIONS").map_or(10, |v| v.parse().unwrap());
    let rows_of = Rows(rows);

    let mut setup = native::client(&native).await;
    for (table, engine) in [("compare_null", "Null"), ("compare_trades", "Memory")] {
        setup
            .execute(format!("DROP TABLE IF EXISTS {table}"))
            .await
            .unwrap();
        setup
            .execute(format!("CREATE TABLE {table} ({SCHEMA}) ENGINE = {engine}"))
            .await
            .unwrap();
    }
    setup
        .insert("compare_trades", native::block(rows_of))
        .await
        .unwrap();

    println!("{rows} rows, median of {iterations} runs\n");
    println!("| client | step | wall, ms | CPU, ms | M rows/s | allocations | MiB allocated |");
    println!("|---|---|---|---|---|---|---|");

    let mut client = native::client(&native).await;
    let (mut insert, mut select) = (Vec::new(), Vec::new());
    for _ in 0..iterations {
        let block = native::block(rows_of);
        insert.push(measure(native::insert(&mut client, block)).await);
        select.push(measure(native::select(&mut client, rows)).await);
    }
    row("clickhouse-native-rs", "INSERT", &median(insert), rows);
    row("clickhouse-native-rs", "SELECT", &median(select), rows);

    let client = klick::client(&native).await;
    let (mut insert, mut select) = (Vec::new(), Vec::new());
    for _ in 0..iterations {
        let trades = klick::trades(rows_of);
        insert.push(measure(klick::insert(&client, trades)).await);
        select.push(measure(klick::select(&client, rows)).await);
    }
    row("klickhouse", "INSERT", &median(insert), rows);
    row("klickhouse", "SELECT", &median(select), rows);

    let client = arrow_client::client(&native).await;
    let (mut insert, mut select) = (Vec::new(), Vec::new());
    for _ in 0..iterations {
        let batch = arrow_client::batch(rows_of);
        insert.push(measure(arrow_client::insert(&client, batch)).await);
        select.push(measure(arrow_client::select(&client, rows)).await);
    }
    row("clickhouse-arrow", "INSERT", &median(insert), rows);
    row("clickhouse-arrow", "SELECT", &median(select), rows);

    let client = http::client(&url);
    let (mut insert, mut select) = (Vec::new(), Vec::new());
    for _ in 0..iterations {
        let trades = http::trades(rows_of);
        insert.push(measure(http::insert(&client, trades)).await);
        select.push(measure(http::select(&client, rows)).await);
    }
    row("clickhouse (HTTP)", "INSERT", &median(insert), rows);
    row("clickhouse (HTTP)", "SELECT", &median(select), rows);

    for table in ["compare_null", "compare_trades"] {
        setup.execute(format!("DROP TABLE {table}")).await.unwrap();
    }
}
