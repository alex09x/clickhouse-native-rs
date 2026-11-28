/*
 * clickhouse-native-rs — Asynchronous ClickHouse client for Rust over the native TCP protocol
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/clickhouse-native-rs
 * SPDX-License-Identifier: MIT
 */

//! Client-side cost of inserting and reading blocks shaped like market trade
//! tables: Int32, String, Date, Int32, Int32, Int64, Int64, Int32.
//!
//! ```sh
//! DATABASE_URL="tcp://host:9000?compression=lz4" mitts bench --bench trades
//! ```
//!
//! `ROWS` (default 500000) sets the rows per block and `ITERATIONS` (default
//! 10) how many times each step runs. INSERT goes to a `Null` table so the
//! server keeps nothing; SELECT reads a `Memory` table filled once. For every
//! step the report gives the median wall time, the client process CPU time
//! (user + system, from getrusage) and the heap allocations made by the client.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    env,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use chrono::NaiveDate;
use clickhouse_native_rs::{Block, Pool};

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

async fn measure<F, Fut>(step: F) -> Sample
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let allocations = ALLOCATIONS.load(Ordering::Relaxed);
    let bytes = ALLOCATED_BYTES.load(Ordering::Relaxed);
    let cpu = cpu_time();
    let wall = Instant::now();
    step().await;
    Sample {
        wall: wall.elapsed(),
        cpu: cpu_time() - cpu,
        allocations: ALLOCATIONS.load(Ordering::Relaxed) - allocations,
        bytes: ALLOCATED_BYTES.load(Ordering::Relaxed) - bytes,
    }
}

fn report(name: &str, rows: usize, mut samples: Vec<Sample>) {
    samples.sort_by_key(|s| s.wall);
    let median = &samples[samples.len() / 2];
    let rows_per_second = rows as f64 / median.wall.as_secs_f64();
    println!(
        "{name:<8} wall {:>8.2} ms  cpu {:>8.2} ms  {:>12.0} rows/s  {:>9} allocs  {:>8.1} MiB allocated",
        median.wall.as_secs_f64() * 1e3,
        median.cpu.as_secs_f64() * 1e3,
        rows_per_second,
        median.allocations,
        median.bytes as f64 / (1 << 20) as f64,
    );
}

struct Columns {
    exchange: Vec<i32>,
    symbol: Vec<String>,
    day: Vec<NaiveDate>,
    second: Vec<i32>,
    side: Vec<i32>,
    price: Vec<i64>,
    amount: Vec<i64>,
    trade_id: Vec<i32>,
}

fn columns(rows: usize) -> Columns {
    let day = NaiveDate::from_ymd_opt(2026, 11, 27).unwrap();
    let n = rows as i64;
    Columns {
        exchange: (0..rows as i32).map(|i| i % 30).collect(),
        symbol: (0..rows).map(|i| format!("SYM{}USDT", i % 500)).collect(),
        day: vec![day; rows],
        second: (0..rows as i32).map(|i| i % 86_400).collect(),
        side: (0..rows as i32).map(|i| i % 2).collect(),
        price: (0..n).map(|i| 1_000_000 + i * 7).collect(),
        amount: (0..n).map(|i| i * 13 % 1_000_003).collect(),
        trade_id: (0..rows as i32).collect(),
    }
}

fn block(c: Columns) -> Block {
    Block::new()
        .column("exchange", c.exchange)
        .column("symbol", c.symbol)
        .column("day", c.day)
        .column("second", c.second)
        .column("side", c.side)
        .column("price", c.price)
        .column("amount", c.amount)
        .column("trade_id", c.trade_id)
}

const SCHEMA: &str = "exchange Int32, symbol String, day Date, second Int32, \
                      side Int32, price Int64, amount Int64, trade_id Int32";

#[tokio::main]
async fn main() {
    // Test runs of all targets start this binary too; without a server there
    // is nothing to measure.
    let Ok(url) = env::var("DATABASE_URL") else {
        println!("trades: set DATABASE_URL to a test server to run the benchmark");
        return;
    };
    let rows: usize = env::var("ROWS").map_or(500_000, |v| v.parse().unwrap());
    let iterations: usize = env::var("ITERATIONS").map_or(10, |v| v.parse().unwrap());

    let pool = Pool::new(url.as_str());
    let mut client = pool.get_handle().await.unwrap();
    for (table, engine) in [("bench_trades_null", "Null"), ("bench_trades", "Memory")] {
        client
            .execute(format!("DROP TABLE IF EXISTS {table}"))
            .await
            .unwrap();
        client
            .execute(format!("CREATE TABLE {table} ({SCHEMA}) ENGINE = {engine}"))
            .await
            .unwrap();
    }
    client
        .insert("bench_trades", block(columns(rows)))
        .await
        .unwrap();

    println!("{rows} rows per block, median of {iterations} runs");

    let mut build = Vec::new();
    let mut insert = Vec::new();
    let mut select = Vec::new();
    for _ in 0..iterations {
        let mut source = Some(columns(rows));
        let mut built = None;
        build.push(
            measure(|| {
                built = Some(block(source.take().unwrap()));
                async {}
            })
            .await,
        );

        let mut pending = built;
        insert.push(
            measure(|| {
                let block = pending.take().unwrap();
                let client = &mut client;
                async move { client.insert("bench_trades_null", block).await.unwrap() }
            })
            .await,
        );

        select.push(
            measure(|| {
                let client = &mut client;
                async move {
                    let block = client
                        .query("SELECT * FROM bench_trades")
                        .fetch_all()
                        .await
                        .unwrap();
                    assert_eq!(block.row_count(), rows);
                }
            })
            .await,
        );
    }

    report("build", rows, build);
    report("insert", rows, insert);
    report("select", rows, select);

    for table in ["bench_trades_null", "bench_trades"] {
        client.execute(format!("DROP TABLE {table}")).await.unwrap();
    }
}
