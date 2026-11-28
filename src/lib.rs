//! ## clickhouse-native-rs
//! Asynchronous [ClickHouse](https://clickhouse.com/) client for Rust over the native TCP protocol.
//!
//! This crate continues [clickhouse-rs](https://github.com/suharev7/clickhouse-rs)
//! by Mikhail Sukharev.
//!
//! ### Installation
//!
//! ```toml
//! [dependencies]
//! clickhouse-native-rs = "2"
//! ```
//!
//! ### Supported data types
//!
//! * Bool
//! * UInt8, UInt16, UInt32, UInt64, UInt128, UInt256, Int8, Int16, Int32, Int64, Int128, Int256
//! * Float32, Float64, BFloat16
//! * Decimal(P, S) with P up to 76 (Decimal32, Decimal64, Decimal128, Decimal256; from 39
//!   digits on, values are `types::Decimal256`)
//! * String, FixedString(N)
//! * Date, Date32, DateTime, DateTime64, Time, Time64(N)
//! * IntervalNanosecond … IntervalYear
//! * IPv4, IPv6, UUID
//! * Enum8, Enum16
//! * Nullable(T), Array(T), LowCardinality(T), Map(K, V), Tuple(T1, T2, ...) and named tuples
//! * Point, Ring, LineString, MultiLineString, Polygon, MultiPolygon, MultiPoint, read as
//!   their tuple and array forms: `Tuple(Float64, Float64)` for a point
//! * SimpleAggregateFunction(F, T)
//! * Variant(T1, T2, ...): a value of one of the types or NULL, read as an `Option` of
//!   the row's type; inserted from a column of one of the types (or a Nullable of
//!   one), or as read
//! * Dynamic, Dynamic(max_types=N): a value of any type or NULL, read as an `Option` of
//!   the row's type; inserted from a column of one type (or a Nullable of one), a
//!   Variant, or as read. Values past the limit of types (the server's shared variant)
//!   are not read
//! * JSON, JSON(...): an object of paths and values, read as `Value::Json` or as JSON text
//!   into a `String`; inserted from JSON texts, or as read. Paths past the limit of
//!   dynamic paths (the server's shared data) are not read
//!
//! ### Connection URL
//!
//! ```url
//! schema://user:password@host[:port]/database?param1=value1&...&paramN=valueN
//! ```
//!
//! parameters:
//!
//! - `compression` - Compression of the data the client sends (defaults to `none`). Possible choices:
//!     * `none`
//!     * `lz4`
//!     * `zstd`
//!
//!   With `lz4` or `zstd` the server compresses its replies too, using the method of its
//!   `network_compression_method` setting (ZSTD by default since ClickHouse 26.11); the client
//!   reads both. Add `network_compression_method=lz4` to the URL to ask for LZ4 replies.
//!
//!   `zstd` compresses at the level of the `network_zstd_compression_level` setting
//!   (`network_zstd_compression_level=1` in the URL) when it is an integer from 1 to 22,
//!   and at 3, the server default since ClickHouse 26.9, otherwise. The setting itself is sent
//!   to the server unchanged.
//!
//! - `connection_timeout` - Timeout for connection (defaults to `500 ms`)
//! - `query_timeout` - Timeout for `QueryResult::fetch_all` (defaults to `180 sec`);
//!   `stream` and `stream_blocks` are not limited by it.
//! - `insert_timeout` - Timeout for inserts (defaults to `180 sec`).
//! - `execute_timeout` - Timeout for execute (defaults to `180 sec`).
//! - `keepalive` - TCP keep alive timeout in milliseconds.
//! - `nodelay` - Whether to enable `TCP_NODELAY` (defaults to `true`).
//!
//! - `pool_min` - Lower bound of opened connections for `Pool` (defaults to `10`).
//! - `pool_max` - Upper bound of opened connections for `Pool` (defaults to `20`).
//!
//! - `ping_before_query` - Ping server every time before execute any query. (defaults to `true`).
//! - `send_retries` - Count of retry to send request to server. (defaults to `3`).
//! - `retry_timeout` - Amount of time to wait before next retry. (defaults to `5 sec`).
//! - `ping_timeout` - Timeout for ping (defaults to `500 ms`).
//!
//! - `alt_hosts` - Comma separated list of single address host for load-balancing.
//!
//! - `secure` - Use TLS (needs a `tls-*` feature).
//! - `skip_verify` - Do not verify the server certificate (needs a `tls-*` feature).
//!
//! Any other parameter is sent to the server as a query setting, for example
//! `readonly=1` or `max_threads=4`.
//!
//! example:
//! ```url
//! tcp://user:password@host:9000/clicks?compression=lz4&ping_timeout=42ms
//! ```
//!
//! ## Optional features
//!
//! Some functionality sits behind optional features to keep compile time down
//! for the most common use cases. The following features are available.
//!
//! - `tokio_io` *(enabled by default)* — I/O based on [Tokio](https://tokio.rs/).
//! - `async_std` — I/O based on [async-std](https://async.rs/) (doesn't work together with `tokio_io`).
//! - `tls-native-tls` — TLS support with native-tls (allowed only with `tokio_io`).
//! - `tls-rustls` — TLS support with rustls (allowed only with `tokio_io`).
//!
//! ### Example
//!
//! ```rust
//! # use std::env;
//! use clickhouse_native_rs::{Block, Pool, errors::Error};
//!
//! #[tokio::main]
//! async fn main() -> Result<(), Error> {
//!     let ddl = r"
//!         CREATE TABLE IF NOT EXISTS payment (
//!             customer_id  UInt32,
//!             amount       UInt32,
//!             account_name Nullable(FixedString(3))
//!         ) Engine=Memory";
//!
//!     let block = Block::new()
//!         .column("customer_id",  vec![1_u32,  3,  5,  7,  9])
//!         .column("amount",       vec![2_u32,  4,  6,  8, 10])
//!         .column("account_name", vec![Some("foo"), None, None, None, Some("bar")]);
//!
//!     # let database_url = env::var("DATABASE_URL").unwrap_or("tcp://localhost:9000?compression=lz4".into());
//!     let pool = Pool::new(database_url);
//!
//!     let mut client = pool.get_handle().await?;
//!     client.execute(ddl).await?;
//!     client.insert("payment", block).await?;
//!     let block = client.query("SELECT * FROM payment").fetch_all().await?;
//!
//!     for row in block.rows() {
//!         let id: u32             = row.get("customer_id")?;
//!         let amount: u32         = row.get("amount")?;
//!         let name: Option<&str>  = row.get("account_name")?;
//!         println!("Found payment {id}: {amount} {name:?}");
//!     }
//!     Ok(())
//! }
//! ```

#![recursion_limit = "1024"]

#[cfg(all(feature = "tls-native-tls", feature = "tls-rustls"))]
compile_error!(
    "tls-native-tls and tls-rustls are mutually exclusive and cannot be enabled together"
);

use std::{fmt, future::Future, time::Duration};

use futures_util::{
    future, future::BoxFuture, future::FutureExt, stream, stream::BoxStream, StreamExt,
};
use log::{info, warn};

use crate::{
    binary::protocol,
    connecting_stream::ConnectingStream,
    errors::{DriverError, Error, Result},
    io::ClickhouseTransport,
    pool::PoolBinding,
    retry_guard::retry_guard,
    types::{
        block::{ChunkIterator, INSERT_BLOCK_SIZE},
        query_result::stream_blocks::BlockStream,
        Cmd, Context, IntoOptions, OptionsSource, Packet, Query, QueryResult, SqlType,
    },
};
pub use crate::{
    errors::ConnectionError,
    pool::Pool,
    types::{block::Block, Compression, Options, Simple},
};

mod binary;
mod client_info;
mod connecting_stream;
/// Error types.
pub mod errors;
mod io;
/// Pool types.
pub mod pool;
mod retry_guard;
/// Clickhouse types.
pub mod types;

/// This macro is a convenient way to pass row into a block.
///
/// ```rust
/// # use clickhouse_native_rs::{Block, row, errors::Error};
/// # fn make_block() -> Result<(), Error> {
///       let mut block = Block::new();
///       block.push(row!{customer_id: 1, amount: 2, account_name: "foo"})?;
///       block.push(row!{customer_id: 4, amount: 4, account_name: "bar"})?;
///       block.push(row!{customer_id: 5, amount: 5, account_name: "baz"})?;
/// #     assert_eq!(block.row_count(), 3);
/// #     Ok(())
/// # }
/// # make_block().unwrap()
/// ```
///
/// If a column name has special characters, you can use the alternative syntax
/// with `=>` to pass an expression as column name:
///
/// ```rust
/// # use clickhouse_native_rs::{Block, row, errors::Error};
/// # fn make_block() -> Result<(), Error> {
///       let mut block = Block::new();
///       block.push(row!{"customer.id" => 1, amount: 2, "account.name" => "foo"})?;
///       block.push(row!{"customer.id" => 4, amount: 4, "account.name" => "bar"})?;
///       block.push(row!{"customer.id" => 5, amount: 5, "account.name" => "baz"})?;
/// #     assert_eq!(block.row_count(), 3);
/// #     Ok(())
/// # }
/// # make_block().unwrap()
/// ```
///
/// You can also use `Vec<(String, Value)>` to construct a row and insert it into a block:
///
/// ```rust
/// # use clickhouse_native_rs::{Block, errors::Error, types::Value};
/// # fn make_block() -> Result<(), Error> {
///       let mut block = Block::new();
///       for i in 1..10 {
///           let mut row = Vec::new();
///           for j in 1..10 {
///               row.push((format!("#{}", j), Value::from(i * j)));
///           }
///           block.push(row)?;
///       }
///       assert_eq!(block.row_count(), 9);
/// #     println!("{:?}", block);
/// #     Ok(())
/// # }
/// # make_block().unwrap()
/// ```
#[macro_export]
macro_rules! row {
    () => { $crate::types::RNil };
    ( $i:ident, $($tail:tt)* ) => {
        row!( $($tail)* ).put(stringify!($i).into(), $i.into())
    };
    ( $i:ident ) => { row!($i: $i) };

    ( $k:ident: $v:expr ) => {
        $crate::types::RNil.put(stringify!($k).into(), $v.into())
    };

    ( $k:ident: $v:expr, $($tail:tt)* ) => {
        row!( $($tail)* ).put(stringify!($k).into(), $v.into())
    };

    ( $k:expr => $v:expr ) => {
        $crate::types::RNil.put($k.into(), $v.into())
    };

    ( $k:expr => $v:expr, $($tail:tt)* ) => {
        row!( $($tail)* ).put($k.into(), $v.into())
    };
}

#[macro_export]
macro_rules! try_opt {
    ($expr:expr) => {
        match $expr {
            Ok(val) => val,
            Err(err) => return Err(err),
        }
    };
}

#[doc(hidden)]
pub struct Client {
    _private: (),
}

/// Clickhouse client handle.
pub struct ClientHandle {
    inner: Option<ClickhouseTransport>,
    context: Context,
    pool: PoolBinding,
}

impl fmt::Debug for ClientHandle {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("ClientHandle")
            .field("server_info", &self.context.server_info)
            .finish()
    }
}

impl Client {
    #[deprecated(since = "0.1.4", note = "please use Pool to connect")]
    pub async fn connect(options: Options) -> Result<ClientHandle> {
        let source = options.into_options_src();
        Self::open(source, None).await
    }

    pub(crate) async fn open(source: OptionsSource, pool: Option<Pool>) -> Result<ClientHandle> {
        let options = try_opt!(source.get());
        let compress = options.compression.is_enabled();
        let timeout = options.connection_timeout;

        let context = Context {
            options: source.clone(),
            ..Context::default()
        };

        with_timeout(
            async move {
                let addr = match &pool {
                    None => &options.addr,
                    Some(p) => p.get_addr(),
                };

                info!("try to connect to {}", addr);
                if addr.port() == Some(8123) {
                    warn!("Port 8123 is the HTTP interface; this client speaks the native TCP protocol (port 9000 by default).");
                }
                let mut stream = ConnectingStream::new(addr, &options).await?;
                stream.set_nodelay(options.nodelay)?;
                stream.set_keepalive(options.keepalive)?;

                let transport = ClickhouseTransport::new(stream, compress, pool.clone());
                let mut handle = ClientHandle {
                    inner: Some(transport),
                    context,
                    pool: match pool {
                        None => PoolBinding::None,
                        Some(p) => PoolBinding::Detached(p),
                    },
                };

                handle.hello().await?;
                Ok(handle)
            },
            timeout,
        )
        .await
    }
}

impl ClientHandle {
    pub(crate) async fn hello(&mut self) -> Result<()> {
        let context = self.context.clone();
        info!("[hello] -> {:?}", context);

        let mut h = None;
        let mut info = None;
        let mut stream = self.get_inner()?.call(Cmd::Hello(context.clone()));

        while let Some(packet) = stream.next().await {
            match packet {
                // A Hello read from a connection the server has already
                // closed is no connection to work with.
                Ok(Packet::Hello(inner, _)) if inner.is_closed() => {
                    return Err(Error::Connection(ConnectionError::Broken))
                }
                Ok(Packet::Hello(inner, server_info)) => {
                    info!("[hello] <- {:?}", server_info);
                    h = Some(inner);
                    info = Some(server_info);
                }
                Ok(Packet::Exception(e)) => return Err(Error::Server(e)),
                Err(e) => return Err(Error::Io(e)),
                _ => return Err(Error::Driver(DriverError::UnexpectedPacket)),
            }
        }

        // A server that closes the connection without a Hello packet (for
        // example while it is still starting) leaves nothing to work with.
        match (h, info) {
            (Some(inner), Some(server_info)) => {
                // A server that knows the addendum waits for it before anything else.
                let revision = client_info::negotiated(server_info.revision);
                // This client frames packets the old way only.
                if server_info.chunked_send == "chunked" || server_info.chunked_recv == "chunked" {
                    return Err(Error::Other(
                        "the server requires chunked packets (proto_caps), which this client \
                         does not speak"
                            .into(),
                    ));
                }
                let inner = if revision >= protocol::DBMS_MIN_PROTOCOL_VERSION_WITH_ADDENDUM {
                    inner.send_only(Cmd::Addendum(revision)).await?
                } else {
                    inner
                };
                self.inner = Some(inner);
                self.context.server_info = server_info;
                Ok(())
            }
            _ => Err(Error::Connection(ConnectionError::Broken)),
        }
    }

    pub async fn ping(&mut self) -> Result<()> {
        let timeout = try_opt!(self.context.options.get()).ping_timeout;

        with_timeout(
            async move {
                //info!("[ping]");

                let mut h = None;

                let transport = self.get_inner()?.clear().await?;
                let mut stream = transport.call(Cmd::Ping);

                while let Some(packet) = stream.next().await {
                    match packet {
                        Ok(Packet::Pong(inner)) => {
                            //info!("[pong]");
                            h = Some(inner);
                        }
                        Ok(Packet::Exception(e)) => return Err(Error::Server(e)),
                        Err(e) => return Err(Error::Io(e)),
                        _ => return Err(Error::Driver(DriverError::UnexpectedPacket)),
                    }
                }

                // A Pong that arrived with the server closing the connection
                // does not prove it alive: report it, so the caller reconnects.
                match h {
                    Some(h) if !h.is_closed() => {
                        self.inner = Some(h);
                        Ok(())
                    }
                    _ => Err(Error::Connection(ConnectionError::Broken)),
                }
            },
            timeout,
        )
        .await
    }

    /// Executes Clickhouse `query` on Conn.
    pub fn query<Q>(&mut self, sql: Q) -> QueryResult<'_>
    where
        Query: From<Q>,
    {
        let query = Query::from(sql);
        QueryResult {
            client: self,
            query,
        }
    }

    /// Convenience method to prepare and execute a single SQL statement.
    pub async fn execute<Q>(&mut self, sql: Q) -> Result<()>
    where
        Query: From<Q>,
    {
        let transport = self.execute_(sql).await?;
        self.keep_transport(transport);
        Ok(())
    }

    async fn execute_<Q>(&mut self, sql: Q) -> Result<ClickhouseTransport>
    where
        Query: From<Q>,
    {
        let timeout = try_opt!(self.context.options.get())
            .execute_timeout
            .unwrap_or_else(|| Duration::from_secs(0));
        let context = self.context.clone();
        let query = Query::from(sql);
        with_timeout(
            async {
                self.wrap_future(move |c| {
                    info!("[execute query] {}", query.get_sql());

                    let transport = c.get_inner();

                    async move {
                        let transport = transport?;
                        let mut h = None;

                        let transport = transport.clear().await?;
                        let mut stream = transport.call(Cmd::SendQuery(query, context.clone()));

                        while let Some(packet) = stream.next().await {
                            match packet {
                                Ok(Packet::Eof(inner)) => h = Some(inner),
                                Ok(Packet::Block(_))
                                | Ok(Packet::ProfileInfo(_))
                                | Ok(Packet::Progress(_)) => (),
                                Ok(Packet::Exception(e)) => return Err(Error::Server(e)),
                                Err(e) => return Err(Error::Io(e)),
                                _ => return Err(Error::Driver(DriverError::UnexpectedPacket)),
                            }
                        }

                        // No end of stream: the server closed the connection.
                        h.ok_or(Error::Connection(ConnectionError::Broken))
                    }
                })
                .await
            },
            timeout,
        )
        .await
    }

    /// Convenience method to insert block of data.
    pub async fn insert<Q, B>(&mut self, table: Q, block: B) -> Result<()>
    where
        Query: From<Q>,
        B: AsRef<Block>,
    {
        let query = Self::make_query(table, block.as_ref())?;
        let transport = self.insert_(query.clone(), block.as_ref()).await?;
        self.keep_transport(transport);
        Ok(())
    }

    async fn insert_(&mut self, query: Query, block: &Block) -> Result<ClickhouseTransport> {
        let timeout = try_opt!(self.context.options.get())
            .insert_timeout
            .unwrap_or_else(|| Duration::from_secs(0));

        let context = self.context.clone();

        with_timeout(
            async {
                self.wrap_future(move |c| {
                    //info!("[insert]     {}", query.get_sql());
                    let transport = c.get_inner();

                    async move {
                        let transport = transport?.clear().await?;
                        let (transport, dst_block) =
                            Self::send_insert_query_(transport, context.clone(), query.clone())
                                .await?;
                        let casted_block = block.cast_to(&dst_block)?;
                        let mut chunks = casted_block.chunks(INSERT_BLOCK_SIZE);
                        let transport =
                            Self::insert_block_(transport, context.clone(), chunks.next().unwrap())
                                .await?;
                        Self::insert_tail_(transport, context, query, chunks).await
                    }
                })
                .await
            },
            timeout,
        )
        .await
    }

    async fn insert_tail_(
        mut transport: ClickhouseTransport,
        context: Context,
        query: Query,
        chunks: ChunkIterator<Simple>,
    ) -> Result<ClickhouseTransport> {
        for chunk in chunks {
            let (transport_, _) =
                Self::send_insert_query_(transport, context.clone(), query.clone()).await?;
            transport = Self::insert_block_(transport_, context.clone(), chunk).await?;
        }
        Ok(transport)
    }

    async fn send_insert_query_(
        transport: ClickhouseTransport,
        context: Context,
        query: Query,
    ) -> Result<(ClickhouseTransport, Block)> {
        ensure_open(&transport)?;
        let stream = transport.call(Cmd::SendQuery(query, context));
        let (transport, b) = stream.read_block().await?;
        // The server answers an INSERT with a block that describes the table.
        let dst_block = match b {
            Some(block) => block,
            None if transport.is_closed() => {
                return Err(Error::Connection(ConnectionError::Broken))
            }
            None => return Err(Error::Driver(DriverError::UnexpectedPacket)),
        };
        Ok((transport, dst_block))
    }

    async fn insert_block_(
        transport: ClickhouseTransport,
        context: Context,
        block: Block,
    ) -> Result<ClickhouseTransport> {
        ensure_open(&transport)?;
        let send_cmd = Cmd::Union(
            Box::new(Cmd::SendData(block, context.clone())),
            Box::new(Cmd::SendData(Block::default(), context)),
        );
        let (transport, _) = transport.call(send_cmd).read_block().await?;
        Ok(transport)
    }

    fn make_query<Q>(table: Q, block: &Block) -> Result<Query>
    where
        Query: From<Q>,
    {
        let mut names: Vec<_> = Vec::with_capacity(block.as_ref().column_count());
        for column in block.as_ref().columns() {
            names.push(try_opt!(column_name_to_string(column.name())));
        }
        let fields = names.join(", ");
        Ok(Query::from(table).map_sql(|table| format!("INSERT INTO {table} ({fields}) VALUES")))
    }

    pub(crate) async fn wrap_future<T, R, F>(&mut self, f: F) -> Result<T>
    where
        F: FnOnce(&mut Self) -> R + Send,
        R: Future<Output = Result<T>>,
        T: 'static,
    {
        let ping_before_query = try_opt!(self.context.options.get()).ping_before_query;

        // Without a connection (the last one ended with an error) the check
        // opens a new one, also when no ping is wanted.
        if ping_before_query || self.inner.is_none() {
            self.check_connection().await?;
        }
        f(self).await
    }

    pub(crate) fn wrap_stream<'a, F>(&'a mut self, f: F) -> BoxStream<'a, Result<Block>>
    where
        F: (FnOnce(&'a mut Self) -> Result<BlockStream<'a>>) + Send + 'static,
    {
        let ping_before_query = match self.context.options.get() {
            Ok(val) => val.ping_before_query,
            Err(err) => return Box::pin(stream::once(future::err(err))),
        };

        if ping_before_query || self.inner.is_none() {
            let fut: BoxFuture<'a, BoxStream<'a, Result<Block>>> = Box::pin(async move {
                let inner: BoxStream<'a, Result<Block>> = match self.check_connection().await {
                    Ok(_) => match f(self) {
                        Ok(s) => Box::pin(s),
                        Err(err) => Box::pin(stream::once(future::err(err))),
                    },
                    Err(err) => Box::pin(stream::once(future::err(err))),
                };
                inner
            });

            Box::pin(fut.flatten_stream())
        } else {
            match f(self) {
                Ok(s) => Box::pin(s),
                Err(err) => Box::pin(stream::once(future::err(err))),
            }
        }
    }

    /// Check connection and try to reconnect if necessary.
    pub async fn check_connection(&mut self) -> Result<()> {
        self.pool.detach();

        let source = self.context.options.clone();
        let pool = self.pool.clone();

        let (send_retries, retry_timeout) = {
            let options = try_opt!(source.get());
            (options.send_retries, options.retry_timeout)
        };

        retry_guard(self, &source, pool.into(), send_retries, retry_timeout).await?;

        if !self.pool.is_attached() && self.pool.is_some() {
            self.pool.attach();
        }

        Ok(())
    }

    /// Keeps the transport for the next command, unless the server has already
    /// closed the connection: the command it carried is complete, but the
    /// next one would fail, so let `check_connection` open a new one instead.
    pub(crate) fn keep_transport(&mut self, transport: ClickhouseTransport) {
        if !transport.is_closed() {
            self.inner = Some(transport);
        }
    }

    pub(crate) fn set_inside(&self, value: bool) {
        if let Some(ref inner) = self.inner {
            inner.set_inside(value);
        } else {
            unreachable!()
        }
    }

    fn get_inner(&mut self) -> Result<ClickhouseTransport> {
        self.inner
            .take()
            .ok_or(Error::Connection(ConnectionError::Broken))
    }
}

/// Refuses to send a command on a connection the server has already closed.
fn ensure_open(transport: &ClickhouseTransport) -> Result<()> {
    if transport.is_closed() {
        return Err(Error::Connection(ConnectionError::Broken));
    }
    Ok(())
}

fn column_name_to_string(name: &str) -> Result<String> {
    if name.chars().all(|ch| ch.is_numeric()) {
        return Ok(name.to_string());
    }

    if name.chars().any(|ch| ch == '`') {
        let err = format!("Column name {name:?} shouldn't contains backticks.");
        return Err(Error::Other(err.into()));
    }

    Ok(format!("`{name}`"))
}

#[cfg(feature = "async_std")]
async fn with_timeout<F, T>(future: F, duration: Duration) -> F::Output
where
    F: Future<Output = Result<T>>,
{
    use async_std::io;
    use futures_util::future::TryFutureExt;

    io::timeout(duration, future.map_err(Into::into))
        .map_err(Into::into)
        .await
}

#[cfg(not(feature = "async_std"))]
async fn with_timeout<F, T>(future: F, timeout: Duration) -> F::Output
where
    F: Future<Output = Result<T>>,
{
    tokio::time::timeout(timeout, future).await?
}

#[cfg(test)]
pub(crate) mod test_misc {
    use crate::*;
    use std::env;

    use lazy_static::lazy_static;

    lazy_static! {
        pub static ref DATABASE_URL: String = env::var("DATABASE_URL").unwrap_or_else(|_| {
            "tcp://localhost:9000?compression=lz4&ping_timeout=1s&retry_timeout=2s".into()
        });
    }

    #[test]
    fn test_column_name_to_string() {
        assert_eq!(column_name_to_string("id").unwrap(), "`id`");
        assert_eq!(column_name_to_string("234").unwrap(), "234");
        assert_eq!(column_name_to_string("ns:attr").unwrap(), "`ns:attr`");
        assert!(column_name_to_string("`").is_err());
    }
}
