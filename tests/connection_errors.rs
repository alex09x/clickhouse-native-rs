/*
 * clickhouse-native-rs — Asynchronous ClickHouse client for Rust over the native TCP protocol
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/clickhouse-native-rs
 * SPDX-License-Identifier: MIT
 */

//! Connection failures that used to be unclear or to panic.
//!
//! Connecting to the server's HTTP interface by mistake gives an error that
//! says so; that test runs when `CLICKHOUSE_HTTP_URL` names that port, for example
//! `tcp://localhost:8123`. ClickHouse 26.11 answers the native handshake there
//! with "400 Bad Request" only after its 30-second receive timeout; 26.3 and 26.8
//! close the connection there without any reply, which gives a connection error.

#![cfg(feature = "tokio_io")]

use std::env;

use clickhouse_native_rs::Pool;

#[tokio::test]
async fn test_connecting_to_the_http_port_says_so() {
    let Some(url) = env::var("CLICKHOUSE_HTTP_URL")
        .ok()
        .filter(|url| !url.is_empty())
    else {
        eprintln!("CLICKHOUSE_HTTP_URL is not set; skipping");
        return;
    };

    let pool = Pool::new(format!("{url}?connection_timeout=45s"));
    let message = match pool.get_handle().await {
        Ok(_) => panic!("{url} accepted a native connection"),
        Err(err) => err.to_string(),
    };
    assert!(message.contains("answered over HTTP"), "{message}");
}

#[tokio::test]
async fn test_server_closing_before_hello_is_an_error() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            // Read the Hello, then close cleanly: the client sees the end of
            // the stream, not a reset.
            let mut hello = [0_u8; 1024];
            let _ = tokio::io::AsyncReadExt::read(&mut socket, &mut hello).await;
            let _ = tokio::io::AsyncWriteExt::shutdown(&mut socket).await;
        }
    });

    let pool = Pool::new(format!(
        "tcp://127.0.0.1:{port}?connection_timeout=5s&send_retries=0"
    ));
    pool.get_handle().await.unwrap_err();
}

#[tokio::test]
async fn test_server_closing_right_after_hello_is_an_error() {
    // Hello from a server at revision 54000: name, major, minor, revision.
    let mut hello = vec![0x00, 10];
    hello.extend_from_slice(b"ClickHouse");
    hello.extend_from_slice(&[26, 11, 0xF0, 0xA5, 0x03]);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 1024];
            let _ = tokio::io::AsyncReadExt::read(&mut socket, &mut request).await;
            let _ = tokio::io::AsyncWriteExt::write_all(&mut socket, &hello).await;
            let _ = tokio::io::AsyncWriteExt::shutdown(&mut socket).await;
        }
    });

    let pool = Pool::new(format!(
        "tcp://127.0.0.1:{port}?connection_timeout=5s&ping_timeout=5s&send_retries=0"
    ));
    // Either the handshake notices the closed connection, or the first request
    // on it fails; it must neither panic nor look like a working connection.
    let result = async {
        let mut handle = pool.get_handle().await?;
        handle.ping().await
    }
    .await;
    result.unwrap_err();
}

#[tokio::test]
async fn test_http_reply_followed_by_a_reset_is_reported_as_http() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 1024];
            let _ = tokio::io::AsyncReadExt::read(&mut socket, &mut request).await;
            let reply = b"HTTP/1.1 400 Bad Request\r\nConnection: Close\r\n\r\n";
            let _ = tokio::io::AsyncWriteExt::write_all(&mut socket, reply).await;
            // Closing with a zero linger time sends a reset instead of a FIN, and
            // with a zero time the close does not block the thread.
            #[allow(deprecated)]
            let _ = socket.set_linger(Some(std::time::Duration::ZERO));
            drop(socket);
        }
    });

    let pool = Pool::new(format!(
        "tcp://127.0.0.1:{port}?connection_timeout=5s&send_retries=0"
    ));
    let message = match pool.get_handle().await {
        Ok(_) => panic!("the fake server accepted a native connection"),
        Err(err) => err.to_string(),
    };
    assert!(message.contains("answered over HTTP"), "{message}");
}

#[tokio::test]
async fn test_server_that_requires_chunked_packets_is_an_error() {
    // Hello from a server at revision 54470 that sends and takes only
    // chunked packets: name, major, minor, revision, time zone, display name,
    // patch, framing, no password rules, nonce.
    let mut hello = vec![0x00, 10];
    hello.extend_from_slice(b"ClickHouse");
    hello.extend_from_slice(&[26, 11, 0xC6, 0xA9, 0x03]);
    for text in ["UTC", "server"] {
        hello.push(text.len() as u8);
        hello.extend_from_slice(text.as_bytes());
    }
    hello.push(1);
    for text in ["chunked", "chunked"] {
        hello.push(text.len() as u8);
        hello.extend_from_slice(text.as_bytes());
    }
    hello.push(0);
    hello.extend_from_slice(&[0; 8]);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 1024];
            let _ = tokio::io::AsyncReadExt::read(&mut socket, &mut request).await;
            let _ = tokio::io::AsyncWriteExt::write_all(&mut socket, &hello).await;
            // Keep the connection open: the client gives up, not the server.
            tokio::time::sleep(std::time::Duration::from_secs(10)).await;
        }
    });

    let pool = Pool::new(format!(
        "tcp://127.0.0.1:{port}?connection_timeout=5s&ping_timeout=5s&send_retries=0"
    ));
    let err = pool.get_handle().await.unwrap_err();
    assert!(err.to_string().contains("chunked"), "{err}");
}
