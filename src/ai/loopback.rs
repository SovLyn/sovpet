// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Test-only transport. Keep the real worker, cancellation and HTTP reader,
//! but never consult the developer's configuration or credential store.

use std::{
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    thread,
    time::Instant,
};

use anyhow::Context;

use super::*;

pub(crate) fn request(port: u16, message: String) -> Receiver<String> {
    spawn_request(move || prepare_local(port, &message, Some("dummy")))
}

pub(super) fn prepare_local(
    port: u16,
    message: &str,
    key: Option<&str>,
) -> Result<(Client, Request), &'static str> {
    let (client, mut request) = prepare(message, key.map(String::from), client_builder())?;
    *request.url_mut() = format!("http://127.0.0.1:{port}/chat/completions")
        .parse()
        .unwrap();
    Ok((client, request))
}

pub(crate) fn listen() -> TcpListener {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    listener
}

pub(crate) fn accept(listener: &TcpListener, expected: &str) -> anyhow::Result<TcpStream> {
    // A regression that prevents the worker from starting must not hang the test.
    let start = Instant::now();
    let mut stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                anyhow::ensure!(
                    start.elapsed() < Duration::from_secs(3),
                    "no loopback request"
                );
                thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(e.into()),
        }
    };
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let mut reader = BufReader::new(&mut stream);
    let mut length = None;
    for line in reader.by_ref().lines() {
        let line = line?;
        if line.is_empty() {
            break;
        }
        if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length: ") {
            length = Some(n.parse::<usize>()?);
        }
    }
    let length = length.context("missing content length")?;
    anyhow::ensure!(length <= RESPONSE_LIMIT);
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    let data = serde_json::from_slice::<Value>(&body)?;
    anyhow::ensure!(
        data["messages"]
            == json!([
                {"role": "system", "content": DEFAULT_SYSTEM_PROMPT},
                {"role": "user", "content": expected},
            ])
    );
    Ok(stream)
}

pub(crate) fn respond(mut stream: TcpStream, status: u16, body: &str) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status} Test\r\nConnection: close\r\nLocation: /other\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

pub(crate) fn disconnected(mut stream: TcpStream) -> bool {
    match stream.read(&mut [0; 1]) {
        Ok(0) => true,
        Err(e) => e.kind() == ErrorKind::ConnectionReset,
        _ => false,
    }
}
