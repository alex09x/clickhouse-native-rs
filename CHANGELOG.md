# Changelog

## 2.25.1 — 2026-12-18

- A query given an id with `Query::id` now runs under that id on the server
  (#79). The client sent the id only as the initial query id in the client
  info and left the query id empty, so the server ran the query under an id
  of its own: `system.processes` and `system.query_log` did not show the
  given id, and `KILL QUERY WHERE query_id = '...'` could not find the
  query. As with clickhouse-client, the server now refuses a query whose id
  another running query already has (code 216).

## 2.25.0 — 2026-12-04

- The client introduces itself to the server as `clickhouse-native-rs`,
  with the version of the release (#77). It sent `Rust SQLDriver` 1.1, the
  name and version the original crate hardcoded, and 0 as its patch
  version, so `system.query_log` showed the same `client_name` and
  `client_version` 1.1.0 for every release of this crate and for the
  original. A query that looks for `client_name = 'Rust SQLDriver'` in the
  server's logs needs the new name.

## 2.24.2 — 2026-12-04

- Logs and `Debug` output no longer show the password from the connection
  URL (#75). Opening a connection logged
  `try to connect to tcp://user:password@host:9000` at INFO, and the
  `[hello]` line after it printed the same URL, as did `{:?}` of `Options`.
  The password now shows as `***`, in `alt_hosts` too, and an address given
  to `Options::new` is shown without its query, which can hold more
  passwords. The user name and the host stay. The error for an `alt_hosts`
  value that does not parse shows `***` in place of a value that names a
  user.

## 2.24.1 — 2026-11-29

- The crate page on docs.rs is the README, so the two no longer drift
  apart, and its first paragraph is now a sentence: docs.rs and search
  engines took the old leading heading, the crate name alone, as its
  description. docs.rs builds the documentation with `tls-rustls`, so the
  TLS options and types are on it.
- The README tells what the client offers and why to choose it, and names
  its maintainer. It maps each ClickHouse type to the Rust types it is read
  and inserted as, and adds examples of streaming, query parameters, Dynamic
  and JSON, compiled as doc tests. It says what moving from clickhouse-rs
  takes beyond the rename, what the defaults of `compression` and
  `ping_before_query` cost, how `alt_hosts` picks a host, and that
  async-std is deprecated upstream. Its links work from docs.rs and
  crates.io too.
- The Performance section says what its numbers measure (memory is the
  total allocated, not the peak) and how the clients' forms differ, and
  `benches/compare/results/2026-11-28.md` holds the raw output of both runs.
- CITATION.cff names both authors and the original crate. The package
  description names clickhouse-rs, and its categories include
  `asynchronous`.

## 2.24.0 — 2026-11-28

- A compressed SELECT reply keeps its block buffer from one block to the
  next (#41). The frames of a block were decompressed into a buffer made
  anew for each block, which grew from nothing to the block's size: a copy
  and fresh pages at every doubling, 63 of the 110 MiB a 500,000-row
  SELECT allocated, and more time than the decompression itself (15 of
  20 ms). The buffer is now cleared and kept, up to 64 MiB, and let go
  after 16 blocks in a row that use less than a quarter of it, or after an
  error. A connection that goes back to the pool keeps neither it nor its
  input buffer when they are larger than 4 MiB. benches/trades.rs on 26.11 with LZ4: 49-54 ms, 31-39 ms of client
  CPU and 110.5 MiB before; 39-40 ms, 21-24 ms and 47.5 MiB after. Against
  the other clients (README, Performance): 35-38 ms and 48 MiB, where
  clickhouse-arrow takes 34-35 ms and 71 MiB.

## 2.23.0 — 2026-11-28

- The values past the limits of Dynamic and JSON columns are read (#71).
  The server keeps the values of a Dynamic's types past `max_types` in its
  shared variant, and a JSON's paths past `max_dynamic_paths` in its shared
  data, each value as its type in binary (`encodeDataType`) and then the
  value in its binary form; a block with them was an error until now.
  - The types are decoded with the names the server gives them, and the
    values as the client's columns hold them: numbers, Bool, strings,
    FixedString, dates and times with their zones and precisions, enums,
    decimals, UUID, IPv4/IPv6, Array, Tuple, Map, Nullable, LowCardinality,
    Variant, Dynamic, JSON and the geo types.
  - A Dynamic's values go into alternatives of their types, and a JSON's
    shared paths become dynamic paths of their own; written back, they are
    ordinary types and paths, and the server applies its limits again.
  - On the wire: the shared variant's strings follow the column's layout (a
    size stream from revision 54492), while the shared data's paths and
    values come after their lengths at every revision.
  - The column's own types keep their columns as they came; only the
    shared rows go into new alternatives. A Dynamic holds at most 254 types
    once they are spread, and a block may spread at most 2^26 rows of JSON
    paths; past either the block is an error. A Variant value inside a
    shared value goes into the alternative of its value's type.

## 2.22.1 — 2026-11-28

- The package holds `benches/trades.rs` again (#69). Since 1.3.0 the
  manifest declares the `trades` bench while the package left out every
  file under `benches/`, so the published `Cargo.toml` named a target
  that was not there, and docs.rs failed to prepare every version from
  1.3.0 on ("uncategorized prepare error"). Only `benches/compare/`, a
  workspace of its own, stays out.

## 2.22.0 — 2026-11-28

- `JSON` and `JSON(...)` columns (#39), `SqlType::Json`, `Value::Json` and
  `ValueRef::Json`:
  - A row is an object of paths (`a.b` for `{"a": {"b": ...}}`) and their
    values: the typed paths of the type with theirs, and the dynamic paths
    that have one. It is read as `Value::Json` (or `ValueRef::Json`), or as
    JSON text into a `String` (an array of JSON objects into a
    `Vec<String>`): paths nested into objects, numbers and booleans as they
    are, NULL as `null`, other values as the strings the client shows.
  - A block read from the server is written back with the types of its
    values; a column of JSON texts (strings) is inserted into a JSON column,
    which the server parses; `Value::Json` objects can be pushed into a JSON
    column (a path given twice takes its first value), anything else is an
    error of `Block::push`.
  - JSONs in arrays, maps, tuples and in the types of a Dynamic (the server
    keeps an array of objects as `Array(JSON(...))` in a Dynamic path) are
    read and written too. Replicated (JOIN) results and blocks that arrive
    in parts handle JSON columns.
  - With `output_format_native_write_json_as_string` the server sends a
    string per row; it is read as the string.
  - The Native form: in the state prefix, the structure version (2 from
    revision 54473, 0 before, 1 for text), the number of dynamic paths and
    their names, then the prefixes of the typed paths, of the dynamic paths
    (each a Dynamic) and of the shared data; the data is that of each path,
    then the shared data.
  - Not read, and an error that says so: the paths past the limit of
    dynamic paths, which the server keeps with their values in binary in
    the shared data, and the flattened structure.
- `FromSql` for `Value`: any value as it is.
- A Dynamic's values past its limit of types are refused before their
  bytes are read.

## 2.21.0 — 2026-11-28

- `Dynamic` and `Dynamic(max_types=N)` columns (#38), `SqlType::Dynamic`:
  - A row holds a value of any type, or NULL. It is read as an `Option` of
    the row's type, as a Variant row is; a row of another type is a
    conversion error. Dynamics in arrays, maps and tuples are read too.
  - A block read from the server is written back with the types of its
    values. A column of one type (or a Nullable of one), a Variant (its
    alternatives become the types) or a Dynamic of another limit is
    inserted into a Dynamic column.
  - Replicated (JOIN) and other gathered Dynamic columns are picked type by
    type, and a Dynamic block that arrives in parts is walked like any
    other.
  - The Native form: in the state prefix, the structure version (2 from
    revision 54473, 1 before), the number of types and their names; then the
    data of a Variant of those types and `SharedVariant`, whose discriminators
    follow the order of the names.
  - A Dynamic in a type of a Dynamic or an alternative of a Variant
    (`Array(Dynamic)`) has its structure in the prefix of the outer one; it is
    read and written too, and the type keeps the name the server gave it.
  - Inserts go with structure version 1 to servers before revision 54473;
    names in a structure that are not one type each are an error.
  - Not read, and an error that says so: the values past the limit of
    types, which the server keeps in the shared variant with their types in
    binary, and the flattened structure of
    `output_format_native_use_flattened_dynamic_and_json_serialization`.
- A column writes its own state prefixes (a Dynamic's names its types), and
  reading the prefixes gives the type its data is read by.

## 2.20.0 — 2026-11-28

- An insert of more than 1,048,576 rows with an Array or Map column sent the
  rows after the first chunk wrong (#64). An insert goes in chunks of that
  many rows, and an Array or Map column saved a range of rows with offsets
  counted from the first row of the block and with every element before the
  range too. A range is now saved as a block of its rows: offsets counted
  from its first row, and its elements (keys and values) only. A Variant
  with an Array alternative needs this as well.

## 2.19.0 — 2026-11-28

- `Variant(T1, T2, ...)` columns (#37), `SqlType::Variant`:
  - A row holds a value of one of the types, or NULL. It is read as an
    `Option` of the row's type; a row of another type is a conversion error.
  - A column of one of the types, or a Nullable of one, is inserted into a
    Variant column; a block read from the server is written back as it came,
    also into a Variant with more alternatives.
  - Replicated (JOIN) and other gathered Variant columns are picked
    alternative by alternative.
  - Each alternative keeps the name the server gave it (a `Point` is read as
    a tuple, a `DateTime('UTC')` as a `DateTime`), and a Variant is written
    with those names in their order: the server reads it in that order and
    converts between Variants only when they have the same alternatives.
  - The Native form: the discriminators' mode (one per row) in the state
    prefix, a discriminator per row (255 for NULL), then the rows of each
    alternative in the order of the type name.
- The Performance section of the README compares this client with
  klickhouse, clickhouse-arrow and the HTTP clickhouse crate (#42).

## 2.18.0 — 2026-11-28

- A Data, Totals or Extremes packet that arrives in parts is no longer
  parsed again from its first byte on every read (#7, #41). What has come is
  kept: every compressed frame is decompressed once, and the block is parsed
  once, when a walk over its bytes, which builds no column, finds it whole.
  The walk knows every layout the reader does, sparse and replicated
  columns among them; for anything else, or anything the reader would
  reject, the reader tries as before. A block that cannot be read ends the
  connection instead of being read again.
- String columns from servers before 54492 are read into one buffer grown as
  the strings come, instead of chunks zero-filled at 80 bytes a row.
- The SELECT of `benches/trades.rs` (500,000 rows of eight columns; wall
  time and bytes allocated, median of ten runs) against ClickHouse 26.11
  and 26.3. Before, both numbers depended on how many parts the reply came
  in; now the allocations hardly do.

  | server, compression | 2.17.0 | 2.18.0 (three benchmark runs) |
  |---|---|---|
  | 26.11, LZ4 | 96 ms, 231 MiB | 50-62 ms, 111 MiB |
  | 26.3, LZ4 | 173 ms, 845 MiB | 42-50 ms, 111-131 MiB |
  | 26.11, none | 166 ms, 1008 MiB | 48-53 ms, 48 MiB |
  | 26.3, none | 252 ms, 2448 MiB | 43-50 ms, 48 MiB |

## 2.17.0 — 2026-11-28

- The client speaks protocol revision 54492 (was 54491; part of #54). From
  it the server sends, and expects in inserts, every String column (also
  inside Nullable, Array, Map, Tuple and SimpleAggregateFunction, and the
  values of sparse and replicated columns) as the end offsets of its rows,
  then all its bytes (`WITH_SIZE_STREAM`). A LowCardinality dictionary keeps
  a length before each string. Older servers get the old layout.
- Such a String column is read into one buffer of its exact size instead
  of zero-filled chunks sized by a guess of 80 bytes a row (part of #41).
  Strings are written in one pass, each value taken once.

## 2.16.0 — 2026-11-28

- The client speaks protocol revision 54491 (was 54483; part of #54).
  - The server answers an insert's data with progress (54484), which the
    insert now reads past; at this revision every insert would have failed
    with "unexpected packet" without it.
  - The client info carries no client agent (54485), the flag of a query the
    server runs for itself (54486, false) and no current roles (54488).
  - The interserver secret of TablesStatus (54487), the HTTP handler (54490)
    and the state of `quantileDeterministic` (54491) change nothing this
    client sends or reads.

## 2.15.0 — 2026-11-28

- The client speaks protocol revision 54483 (was 54481; part of #54).
  - Replicated columns (54482): the server sends the results of `JOIN`,
    `ARRAY JOIN` and the captures of lambdas (`arrayMap`) as an index per row
    into the distinct rows (`enable_lazy_columns_replication`, on by
    default), also over a sparse column; the reader picks the rows into an
    ordinary column, by the bytes of flat types and the parts of Nullable,
    Array, Map (duplicate keys kept), Tuple, LowCardinality (its dictionary
    kept), SimpleAggregateFunction and the geo types.
  - Sparse Nullable columns (54483, MergeTree's
    `nullable_serialization_version = 'allow_sparse'`): the values are of
    the inner type, and the rows between them are NULL.

## 2.14.0 — 2026-11-28

- The client speaks protocol revision 54481 (was 54480; part of #54). On a
  compressed connection the server now compresses Log and ProfileEvents
  blocks and the TableColumns packet (the table's name and columns, which
  every INSERT gets) like data blocks, and the client reads them so.

## 2.13.0 — 2026-11-28

- The reader no longer trusts the lengths and varints the server sends
  (#55). A string longer than 1 MiB grows as its bytes arrive instead of
  allocating its declared length at once, so a corrupt length waits for
  data (or fails) instead of panicking with a capacity overflow or
  aborting; `skip_string` allocates nothing. A varint longer than ten bytes
  is an `Overflow` error instead of a shift by 70 bits.

## 2.12.0 — 2026-11-28

- The client speaks protocol revision 54480 (was 54470; #36).
  - The Hello reply's parallel replicas version (54471, right after the
    revision), server settings (54474), query plan version (54477) and
    cluster function version (54479) are read; the addendum says this
    client takes no part in the parallel replicas protocol.
  - The Query packet carries no externally granted roles (54472), the query
    and line numbers of a script (54475) and no JWT (54476).
  - Every block's `BlockInfo` has the out-of-order buckets of an aggregation
    (54480), which are read past.
  - Dynamic and JSON v2 (54473) wait for those types; BLOB columns (54478)
    go only to secondary queries from another server.

## 2.11.0 — 2026-11-28

- The client speaks protocol revision 54470 (was 54459; #35).
  - Sparse columns (54465): MergeTree keeps a column of mostly defaults
    sparse, and the server sends it so; the reader expands it, also for the
    elements of a tuple or a `Point`. An unknown serialization kind is a
    clear error.
  - The Hello reply's chunked framing, password complexity rules and nonce
    are read; the addendum declines chunked framing, and a server that
    requires it is a clear error instead of a stuck handshake.
  - Progress carries the total bytes (54463) and the server's elapsed time
    (54460), ProfileInfo the rows before aggregation (54469), and the
    `TimezoneUpdate` packet (54464) is read past.
  - SSH authentication (54466), the read-only check of tables (54467) and
    the system keywords table (54468) change nothing this client sends.
- A `DateTime64` before 1970 with a fraction of a second (-1 ms, say) no
  longer panics with "No such local time" when read: the seconds and
  nanoseconds are split counting forward from the second before. A
  `DateTime64` column read from the server can be written again (its `save`
  was not implemented).
- Writing a range of a `String` column (as inserting a block in parts does)
  costs only that range; it skipped from the start of the column each time.

## 2.10.0 — 2026-11-28

- A query after a server error on the same handle no longer panics (#50). A
  `SELECT` the server answered with an exception, before or after some
  data, left the handle detached from its pool, and the next query panicked
  in `PoolBinding::detach` ("entered unreachable code"). The handle now goes
  back to its pool and the next query opens a new connection at once, as
  after an error of `execute`; the same when the server closes the
  connection in the middle of a result. With `ping_before_query=false` a
  handle without a connection opens one before the query too, instead of
  failing (and, for `query`, being left detached).

## 2.9.0 — 2026-11-28

- Query parameters (#34): `Query::param(name, value)` binds the value of a
  `{name:Type}` placeholder, for `query` and `execute`. The value goes in the
  Query packet as the text the server parses for `Type` (the escaped text of
  TabSeparated; arrays, maps and tuples with quoted elements), never spliced
  into the SQL. Numbers, strings, dates and times (instants as seconds since
  the epoch), UUIDs, IP addresses, decimals, enums, NULL, arrays, maps and
  tuples are written. A server of protocol revision below 54459 gets no
  query with parameters: the client returns an error instead.
- `Query`'s `Debug` shows the names of its parameters, not their values, and
  the transport's trace log shows how many bytes it writes instead of the
  bytes, which held the password of the Hello.
- A command that cannot be encoded (a parameter without a name, for instance)
  ends its stream after the error instead of leaving a later poll waiting for
  a reply to a command that was never sent.

## 2.8.0 — 2026-11-28

- The client speaks protocol revision 54459 (was 54429; #33). The Query
  packet carries the client info fields of that revision (initial query
  start time, distributed depth, no trace context, parallel replicas), the
  interserver secret slot and an empty list of query parameters; the client sends the addendum (quota key) after the server's
  Hello; each column of a data block carries the custom serialization flag.
- Log packets (with `send_logs_level`) and ProfileEvents packets, which
  servers send to clients of this revision while a query runs, are read and
  dropped instead of failing as unknown packets.
- Every revision check uses the revision both sides speak (the lower of the
  client's and the server's), so a server older than the client gets the
  format it knows. Before, the checks used the server's revision.

## 2.7.0 — 2026-11-28

- Interval columns (`IntervalSecond`, `IntervalDay` and the rest, from
  nanoseconds to years) are read and written, also `Nullable` and in arrays
  (#40), so results of `INTERVAL` expressions no longer fail.
  `SqlType::Interval(kind)`, `Value::Interval(count, kind)` and the same in
  `ValueRef`, and `types::Interval { count, kind }` to read and insert. A column
  has one unit: `Block::push` refuses an interval of another unit, and a
  `Vec<Interval>` of different units panics, as a count of months is not a
  count of seconds; a column of only NULLs takes the table's unit.
  `LowCardinality` intervals are read and written too. The value prints as
  the server does, the count alone.
- A NULL pushed into a nullable column gets the placeholder of that column,
  not of the NULL's own type, which could be another interval unit.

## 2.6.0 — 2026-11-28

- `BFloat16` columns are read and written, also `Nullable` and in arrays, and
  iterated with `iter::<BFloat16>()` (#32). `types::BFloat16` keeps the 16
  bits ClickHouse stores, converts from `f32` as ClickHouse does (dropping the
  lower 16 bits) and to `f32` exactly, and compares and prints as an `f32`.

## 2.5.0 — 2026-11-28

- `Time` (seconds) and `Time64(N)` (ticks with `N` fraction digits) columns are
  read and written, also `Nullable` and in arrays, into and from
  `chrono::Duration`: negative and past 24 hours as the server allows them
  (#31). Inserted durations make a `Time64(9)` column, which goes into
  `Time` and `Time64(N)` columns of the table when every value converts
  without losing a digit; a value that does not is an error ("does not
  fit"), also from `Block::push`. Plain durations go into `Nullable` time columns too. `Value::Time` and `Value::Time64` print as
  the server does (`-12:34:56`, `100:00:00.123456`).
  Durations past the 292 years of nanoseconds are kept in whole seconds
  (`Time64(0)`) instead of panicking; arrays of `LowCardinality(Time)` read
  into `Vec<Duration>`.

## 2.4.0 — 2026-11-28

- `Decimal256(S)` and `Decimal(P, S)` with a precision from 39 to 76 are read
  and written, plain and `Nullable` (#30). Their values are the new
  `types::Decimal256`: an `Int256` with a precision and a scale, parsed from
  and printed as decimal text, compared and hashed by value, convertible to
  `f64` and from `Decimal`. `Decimal` keeps up to 38 digits, so `ValueRef`
  stays 32 bytes; `ValueRef::Decimal256` borrows the value from the column.
- `Vec<Decimal256>`, `Vec<Option<Decimal256>>` and `row!` values are inserted.
  A cast with a Decimal256 on either side goes value by value: `Decimal`
  values widen into Decimal256 columns, Decimal256 values narrow into
  `Decimal(P, S)` up to 38 digits when they fit, and a value with more
  digits than the target holds is an error ("does not fit").
  The same casts apply inside arrays and maps, and plain values go into
  `Nullable` Decimal256 columns.

## 2.3.0 — 2026-11-28

- `Date32` columns (days from 1900-01-01 to 2299-12-31) are read and written,
  also `Nullable`, in arrays and as `LowCardinality`, into and from
  `chrono::NaiveDate`, and through `iter::<NaiveDate>()` (#29).
- Inserted `NaiveDate`s make a `Date32` column when one of them is outside
  the range of `Date` (1970-01-01 to 2149-06-06), and a `Date` column
  otherwise, as before; a `Date` column widens to a `Date32` one on insert,
  and a `Date32` column goes into a `Date` one only when every date fits.
  Such dates used to wrap around silently. A `NaiveDate` value in a row is
  `Value::Date32` in the same case.
  A `Map` whose keys or values only widen keeps the other side as it is
  (`Map(Date, Date)` goes into `Map(Date, Date32)`).
  `Block::push` rejects such a date for a `Date` column, also inside
  `Nullable`, `Array`, `Map`, `Tuple` and `LowCardinality`, and a `Date32` day
  chrono cannot hold.
- `iter::<Vec<NaiveDate>>()` and `iter::<Option<NaiveDate>>()` read arrays
  and nullables of `Date` and `Date32`; they failed with "unsupported
  operation".
- `iter::<NaiveDate>()` turns days into dates without the server's time
  zone: on a server west of UTC it returned the day before.
- A `LowCardinality` key outside its dictionary, or a key count other than
  the row count, is an error when the column is read; the fast iterators
  indexed the dictionary with the keys unchecked.

## 2.2.0 — 2026-11-28

- `Tuple(T1, T2, ...)` and named `Tuple(a T1, b T2)` columns are read and
  written, also inside `Array` and `Map`, with `Nullable` and
  `LowCardinality` elements (#28). They read into Rust tuples of up to 12
  elements (`block.get::<(u8, String), _>`, `Vec<(A, B)>` from arrays,
  `HashMap<K, (A, B)>` from maps), and `Vec<(A, B)>` and `row!` values
  `(a, b)` are inserted. Each element is cast to the table's element type
  as a column would be, so an unnamed tuple goes into a named one and a
  decimal that does not fit is an error. Named tuples keep their element
  names in `SqlType::Tuple`.
- The geo types `Point`, `Ring`, `LineString`, `MultiLineString`,
  `Polygon`, `MultiPolygon` and `MultiPoint` are read as their tuple and
  array forms: `(f64, f64)` for a point, `Vec<(f64, f64)>` for a ring or a
  line, `Vec<Vec<(f64, f64)>>` for a polygon and `Vec<Vec<Vec<(f64, f64)>>>`
  for a multipolygon.
- Inserting strings into `IPv4` or `IPv6` columns (also tuple elements) is an
  error for a string that is not an address; it panicked.
- Pushing a row into a clone of a `Block` copies the shared columns of
  `Array`, `Map`, `Nullable`, `LowCardinality`, `SimpleAggregateFunction` and
  `Tuple` columns first; it panicked.
- `Value` and `ValueRef` hash for every type (`Map` keys and tuple elements
  of dates, UUIDs and others panicked with "not implemented"), floats,
  booleans and addresses by their value; `ValueRef` compares booleans,
  addresses and UUIDs by value. A `Decimal` hashes by its value without trailing
  fraction zeros, as it compares (`2.0` and `2.00` hashed differently).
  `Value` compares maps, and `DateTime64` values by their ticks (it
  overflowed for dates after 2262).

## 2.1.0 — 2026-11-28

- The fast column iterators check the type they read a column as against
  the column itself: calling the public `Iterable::iter` or
  `iter_with_props` with a type that does not match the column is an
  error. It used to read the column's memory as that type, past its end for
  wider types or for a null map read as array offsets (#26; upstream
  #223, #224). The node that hands out its storage does the check, so it
  also covers nested `Nullable`, `Array` and `Map` columns.
- Columns, strings to skip and the transport buffer are read into
  initialised memory; `Read::read` was given uninitialised buffers.
- Iterating a column of a `Block<Complex>` no longer extends the lifetime of
  a temporary column with `transmute`: the chunks are kept as columns, and
  the complex `Iterable` borrows the column for as long as its iterator
  lives. A type the chunks cannot be read as is an error of `iter()` instead
  of a panic in `next()`.
- `iter::<HashMap<Vec<K>, V>>()` reads `Map` columns with array keys from the
  key arrays, and `FixedString` keys from the key column; it read the map's
  own offsets as the keys' offsets, and the bytes of `FixedString` keys from
  the values. Keys of `Nullable` elements keep their route to the key column
  too.
- A `Map` type passed for a column that is not a map is an error instead of
  an arithmetic overflow.
- A `LowCardinality` column read as its dictionary type (`Date` for
  `LowCardinality(Date)`) through `Iterable` is an error; it returned the
  dictionary entries instead of the rows.
- The transport reads at most 256 KiB at a time into zeroed memory.
- `Int256` and `UInt256` are `#[repr(transparent)]` over their 32 bytes,
  which their columns rely on.

## 2.0.0 — 2026-11-28

Breaking:

- `Value`, `ValueRef` and `SqlType` are `#[non_exhaustive]`: a `match` on
  them needs a `_ =>` arm. New column types now come in minor versions
  without breaking such code again.
- They have the new variants `Int256`/`UInt256`; `ValueRef` borrows these
  values (`ValueRef::Int256(&Int256)`), so it stays 32 bytes large.

Added:

- `Int256` and `UInt256` columns, plain, `Nullable` and in arrays, and
  through `iter::<Int256>()` (#24). The types `types::Int256` and
  `types::UInt256` keep the 32 little-endian bytes ClickHouse uses; they
  convert from every primitive integer, to `i128`/`u128` when the value fits
  (`Int256Error::OutOfRange` otherwise), to and from decimal text, and to and
  from bytes (`to_le_bytes`, `from_le_bytes`) for arithmetic in a big
  integer crate. They are ordered and hashable.

## 1.9.0 — 2026-11-28

- `Decimal128(S)` and `Decimal(P, S)` with a precision from 19 to 38 are read
  and written, plain and `Nullable`, and through `iter::<Decimal>()`; they
  failed as an unsupported type before (#22). `Decimal::new128` creates such a
  value from an `i128`, and `Decimal::internal128` returns it; `internal()`
  still returns `i32` or `i64`. `Decimal` values of a smaller precision can
  be inserted into a Decimal128 column.
- Inserting decimals into a column of another decimal type is an error
  ("does not fit into Decimal(18, 0)") when a value has more digits than
  that type's precision once brought to its scale, instead of a wrapped or
  truncated value.
- A decimal pushed into a `Block` row is brought to the column's scale (`0.5`
  into a column of scale 2 is `0.50`; it was stored as `0.05`). A value that
  does not fit the column's storage then, also inside `Nullable`, `Array`,
  `Map` and `SimpleAggregateFunction`, makes `Block::push` reject the whole
  row with an error instead of panicking halfway through it.
- `Decimal::new128` panics on a value of more than 38 digits.
- `Display` of a `Decimal` prints negative values between -1 and 0 with their
  sign (`-0.05` instead of `0.-5`) and a scale of 0 without a trailing dot
  (`7` instead of `7.`).

## 1.8.0 — 2026-11-28

- `LowCardinality(Nullable(T))` columns are read and written. Reading them
  desynchronised the stream ("unsupported compression method 0x78"), and
  inserting `Option` values into them failed (#20).
- `LowCardinality` inside `Array` and `Map` is read and written correctly.
  Its key version comes before the array offsets in the Native format; it was
  read after them ("Invalid low cardinality version"), and `Map` worked only
  while the map had exactly one entry.
- `Vec<String>`, `Vec<&str>`, dates and numbers can be read from arrays of
  `LowCardinality(T)`, and `Array(T)` values can be inserted into
  `Array(LowCardinality(T))`. Values that do not fit a `LowCardinality`
  column are an error instead of a panic.

## 1.7.0 — 2026-11-28

- Connecting to the server's HTTP port by mistake fails with "the server
  answered over HTTP ... connect to the server's native port" instead of
  "Unknown packet 0x48" when the HTTP reply arrives within the connection
  timeout. ClickHouse 26.11 sends that reply only after its 30-second
  receive timeout (26.3 and 26.8 close the connection there without any
  reply), so with the default 500 ms the handshake still times out (and
  port 8123 logs a warning) (#18).
- A server that closes the connection without sending Hello, or right after
  it, gives a connection error instead of a panic or a dead connection.
  `execute` and `insert` no longer panic when the server closes the
  connection before answering; they return `ConnectionError::Broken`.
- Packets that arrive right before the server closes or resets the
  connection, such as a final exception, are no longer dropped; a read error
  is reported after them.

## 1.6.0 — 2026-11-28

- `QueryResult::stream_blocks` on a result without rows returns the block
  that describes the columns (zero rows) instead of nothing, so the column
  names and types of an empty result are known. Blocks without rows after
  the first one are no longer returned by `stream_blocks` (#14).

## 1.5.0 — 2026-11-28

- Large INSERTs over TLS no longer hang at random. The client wrote the
  whole command but never flushed the connection; a TLS stream could keep
  the last encrypted records in its buffer while the client waited for the
  reply. The connection is now flushed after each batch of commands (#16).

## 1.4.0 — 2026-11-28

- ZSTD compresses at the level of the `network_zstd_compression_level`
  setting of the connection (for example `network_zstd_compression_level=1`
  in the URL), and at 3 when it is not set: the server default since
  ClickHouse 26.9. Releases 1.2.0 and 1.3.0 always used level 1.

## 1.3.0 — 2026-11-28

- Building a block from a `Vec` of numbers takes the vector as the column's
  storage instead of copying it element by element.
- `Vec<&str>` columns go into the string pool directly, without a `String`
  per element first.
- A string pool built from a vector is one chunk of exactly the strings'
  total length, filled with one copy per string.
- `benches/trades.rs` measures inserting and reading blocks shaped like
  market trade tables: wall time, client CPU time and heap allocations.

On 500,000 rows next to the server, building the block takes 14.1 ms and
17.1 MiB instead of 16.1 ms and 65.8 MiB with clickhouse-rs 1.36.0 (#9, #10).

## 1.2.0 — 2026-11-28

- ZSTD: replies compressed with ZSTD (the default of ClickHouse 26.11) are
  read, and `compression=zstd` makes the client send ZSTD (#5, #6).
- New `Compression` enum and `Options::compression`.
- Outgoing data is framed in pieces of at most 1 MiB before compression.
- Incoming frames are checked against the limits of ClickHouse's
  `CompressionInfo.h` before anything is allocated; malformed frames are
  errors instead of panics.

## 1.1.0 — 2026-11-27

First release under the name `clickhouse-native-rs`, continuing
[clickhouse-rs](https://github.com/suharev7/clickhouse-rs) by Mikhail Sukharev.

- The crate is imported as `clickhouse_native_rs`; the API is the same.
- Builds cleanly with current Rust and clippy for every feature set.
- `LowCardinality` columns no longer build a `*const dyn` value with a null
  vtable.
- `Certificate::from_pem` returns an error for bad input or input without a
  certificate.
- CI against ClickHouse 26.3, 26.8 and 26.11, plain and over TLS.
