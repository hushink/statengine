//! A minimal in-process RESP server used by the Redis integration tests when
//! no external Redis is configured.
//!
//! It implements only the commands the adapter uses (`SET NX PX`, `GET`,
//! `DEL`, `PEXPIRE`, `INCR`, `HSET`, `HMGET`, `SCRIPT LOAD`, `EVALSHA`) and
//! evaluates the adapter's three Lua scripts by matching their source. This is
//! a test double, not a Redis implementation.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sha1_smol::Sha1;

/// Handle to a running fake Redis server.
pub struct FakeRedis {
    pub url: String,
}

impl FakeRedis {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake redis");
        let address = listener.local_addr().expect("fake redis address");
        let state = Arc::new(Mutex::new(State::default()));

        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let state = state.clone();
                std::thread::spawn(move || serve(stream, state));
            }
        });

        Self {
            url: format!("redis://{address}"),
        }
    }
}

#[derive(Default)]
struct State {
    values: HashMap<String, Entry>,
    hashes: HashMap<String, HashMap<String, String>>,
    scripts: HashMap<String, String>,
}

struct Entry {
    value: String,
    expires_at: Option<Instant>,
}

impl State {
    fn get(&mut self, key: &str) -> Option<String> {
        if self.values.get(key).is_some_and(|entry| {
            entry
                .expires_at
                .is_some_and(|deadline| deadline <= Instant::now())
        }) {
            self.values.remove(key);
        }
        self.values.get(key).map(|entry| entry.value.clone())
    }

    fn set(&mut self, key: &str, value: String, expires_at: Option<Instant>) {
        self.values
            .insert(key.to_string(), Entry { value, expires_at });
    }

    fn set_expiry(&mut self, key: &str, expires_at: Option<Instant>) {
        if let Some(entry) = self.values.get_mut(key) {
            entry.expires_at = expires_at;
        }
    }
}

enum Response {
    Simple(String),
    Error(String),
    Integer(i64),
    Bulk(Option<String>),
    Array(Vec<Response>),
}

fn serve(stream: TcpStream, state: Arc<Mutex<State>>) {
    let Ok(clone) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(clone);
    let mut writer = stream;

    while let Ok(Some(parts)) = read_command(&mut reader) {
        if parts.is_empty() {
            continue;
        }
        let response = {
            let mut state = state.lock().expect("fake redis mutex");
            execute(&mut state, &parts)
        };
        if write_response(&mut writer, &response).is_err() {
            break;
        }
    }
}

fn read_command(reader: &mut BufReader<TcpStream>) -> io::Result<Option<Vec<String>>> {
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    let trimmed = line.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() {
        return Ok(Some(Vec::new()));
    }

    let Some(rest) = trimmed.strip_prefix('*') else {
        return Ok(Some(
            trimmed.split_whitespace().map(str::to_string).collect(),
        ));
    };

    let count: usize = rest.parse().unwrap_or(0);
    let mut parts = Vec::with_capacity(count);
    for _ in 0..count {
        let mut length_line = String::new();
        reader.read_line(&mut length_line)?;
        let length_line = length_line.trim_end_matches(['\r', '\n']);
        let length: i64 = length_line
            .strip_prefix('$')
            .unwrap_or("0")
            .parse()
            .unwrap_or(0);
        if length < 0 {
            parts.push(String::new());
            continue;
        }
        let mut buffer = vec![0u8; length as usize];
        reader.read_exact(&mut buffer)?;
        let mut crlf = [0u8; 2];
        reader.read_exact(&mut crlf)?;
        parts.push(String::from_utf8_lossy(&buffer).into_owned());
    }
    Ok(Some(parts))
}

fn write_response(stream: &mut TcpStream, response: &Response) -> io::Result<()> {
    match response {
        Response::Simple(value) => write!(stream, "+{value}\r\n"),
        Response::Error(value) => write!(stream, "-{value}\r\n"),
        Response::Integer(value) => write!(stream, ":{value}\r\n"),
        Response::Bulk(None) => write!(stream, "$-1\r\n"),
        Response::Bulk(Some(value)) => write!(stream, "${}\r\n{value}\r\n", value.len()),
        Response::Array(items) => {
            write!(stream, "*{}\r\n", items.len())?;
            for item in items {
                write_response(stream, item)?;
            }
            Ok(())
        }
    }
}

fn execute(state: &mut State, parts: &[String]) -> Response {
    let command = parts[0].to_ascii_uppercase();
    match command.as_str() {
        "PING" => Response::Simple("PONG".to_string()),
        "CLIENT" | "CONFIG" => Response::Simple("OK".to_string()),
        "SET" => set(state, parts),
        "GET" => Response::Bulk(parts.get(1).and_then(|key| state.get(key))),
        "DEL" => {
            let mut removed = 0;
            for key in &parts[1..] {
                if state.values.remove(key).is_some() {
                    removed += 1;
                }
            }
            Response::Integer(removed)
        }
        "PEXPIRE" => {
            let Some(key) = parts.get(1) else {
                return error("ERR wrong number of arguments");
            };
            let ttl: u64 = parts
                .get(2)
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            if state.get(key).is_some() {
                state.set_expiry(key, Some(Instant::now() + Duration::from_millis(ttl)));
                Response::Integer(1)
            } else {
                Response::Integer(0)
            }
        }
        "INCR" => {
            let Some(key) = parts.get(1) else {
                return error("ERR wrong number of arguments");
            };
            let current: i64 = state
                .get(key)
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            let next = current + 1;
            state.set(key, next.to_string(), None);
            Response::Integer(next)
        }
        "HSET" => {
            if parts.len() < 4 {
                return error("ERR wrong number of arguments");
            }
            let hash = state.hashes.entry(parts[1].clone()).or_default();
            let inserted = hash.insert(parts[2].clone(), parts[3].clone()).is_none();
            Response::Integer(if inserted { 1 } else { 0 })
        }
        "HMGET" => {
            let mut values = Vec::new();
            if let Some(hash) = state.hashes.get(&parts[1]) {
                for field in &parts[2..] {
                    values.push(Response::Bulk(hash.get(field).cloned()));
                }
            } else {
                for _ in &parts[2..] {
                    values.push(Response::Bulk(None));
                }
            }
            Response::Array(values)
        }
        "SCRIPT" => {
            if parts
                .get(1)
                .is_some_and(|sub| sub.eq_ignore_ascii_case("LOAD"))
            {
                let source = parts.get(2).cloned().unwrap_or_default();
                let sha = Sha1::from(source.as_bytes()).digest().to_string();
                state.scripts.insert(sha.clone(), source);
                Response::Bulk(Some(sha))
            } else {
                Response::Simple("OK".to_string())
            }
        }
        "EVAL" | "EVALSHA" => eval_command(state, parts),
        _ => error("ERR unknown command"),
    }
}

fn set(state: &mut State, parts: &[String]) -> Response {
    if parts.len() < 3 {
        return error("ERR wrong number of arguments");
    }
    let mut nx = false;
    let mut expiry = None;
    let mut index = 3;
    while index < parts.len() {
        match parts[index].to_ascii_uppercase().as_str() {
            "NX" => nx = true,
            "PX" => {
                index += 1;
                if let Some(millis) = parts.get(index).and_then(|value| value.parse::<u64>().ok()) {
                    expiry = Some(Instant::now() + Duration::from_millis(millis));
                }
            }
            _ => {}
        }
        index += 1;
    }

    if nx && state.get(&parts[1]).is_some() {
        return Response::Bulk(None);
    }
    state.set(&parts[1], parts[2].clone(), expiry);
    Response::Simple("OK".to_string())
}

fn eval_command(state: &mut State, parts: &[String]) -> Response {
    let command = parts[0].to_ascii_uppercase();
    let source = if command == "EVAL" {
        parts.get(1).cloned().unwrap_or_default()
    } else {
        match parts.get(1).and_then(|sha| state.scripts.get(sha)) {
            Some(source) => source.clone(),
            None => return error("NOSCRIPT No matching script. Please use EVAL."),
        }
    };
    let numkeys: usize = parts
        .get(2)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let keys_end = (3 + numkeys).min(parts.len());
    let keys = &parts[3..keys_end];
    let args = &parts[keys_end..];

    if source.contains("rev + 1") {
        return eval_save(state, keys, args);
    }
    if source.contains("PEXPIRE") {
        return eval_renew(state, keys, args);
    }
    if source.contains("DEL") {
        return eval_release(state, keys, args);
    }
    error("ERR unknown script")
}

fn eval_save(state: &mut State, keys: &[String], args: &[String]) -> Response {
    if keys.len() < 2 || args.len() < 2 {
        return error("ERR wrong number of arguments");
    }
    let revision: i64 = state
        .get(&keys[0])
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let expected: i64 = args[0].parse().unwrap_or(-1);
    if revision != expected {
        return Response::Array(vec![Response::Integer(0), Response::Integer(revision)]);
    }
    let next = revision + 1;
    state.set(&keys[0], next.to_string(), None);
    state.set(&keys[1], args[1].clone(), None);
    Response::Array(vec![Response::Integer(1), Response::Integer(next)])
}

fn eval_renew(state: &mut State, keys: &[String], args: &[String]) -> Response {
    if keys.is_empty() || args.len() < 2 {
        return error("ERR wrong number of arguments");
    }
    let ttl: u64 = args[1].parse().unwrap_or(0);
    if state.get(&keys[0]).as_deref() == Some(args[0].as_str()) {
        state.set_expiry(&keys[0], Some(Instant::now() + Duration::from_millis(ttl)));
        Response::Integer(1)
    } else {
        Response::Integer(0)
    }
}

fn eval_release(state: &mut State, keys: &[String], args: &[String]) -> Response {
    if keys.is_empty() || args.is_empty() {
        return error("ERR wrong number of arguments");
    }
    if state.get(&keys[0]).as_deref() == Some(args[0].as_str()) {
        state.values.remove(&keys[0]);
        Response::Integer(1)
    } else {
        Response::Integer(0)
    }
}

fn error(message: &str) -> Response {
    Response::Error(message.to_string())
}
