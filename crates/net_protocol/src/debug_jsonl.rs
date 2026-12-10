// SPDX-License-Identifier: MPL-2.0
//! Structured `lightyear_debug` JSONL desync logger emitting tick/role/hash traces under `logs/`.

use core::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use bevy::prelude::*;
use serde::Serialize;

/// Environment variable specifying an optional JSONL desync trace output file.
pub const CHOKEPRICE_DEBUG_JSONL_ENV: &str = "CHOKEPRICE_DEBUG_JSONL";

/// Role identifier emitted into each JSONL trace line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DesyncLogRole {
    Host,
    Client,
    HeadlessServer,
}

impl DesyncLogRole {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Client => "client",
            Self::HeadlessServer => "headless_server",
        }
    }
}

/// One JSONL record written per simulation tick for deterministic host-vs-client diffing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DesyncLogEntry {
    pub tick: u64,
    pub role: DesyncLogRole,
    pub peer_id: String,
    pub command_hash: Option<String>,
    pub state_hash: String,
}

/// Thread-safe JSONL writer stored as a Bevy resource on servers and clients.
#[derive(Resource)]
pub struct JsonlDesyncLogger {
    role: DesyncLogRole,
    peer_id: String,
    writer: Option<Mutex<BufWriter<File>>>,
}

impl JsonlDesyncLogger {
    /// Create a disabled logger that only forwards `lightyear_debug::sync` tracing events.
    pub fn disabled(role: DesyncLogRole, peer_id: impl Into<String>) -> Self {
        Self {
            role,
            peer_id: peer_id.into(),
            writer: None,
        }
    }

    /// Open (or create/truncate) a structured JSONL trace file under `path`.
    pub fn to_file(
        role: DesyncLogRole,
        peer_id: impl Into<String>,
        path: impl AsRef<Path>,
    ) -> io::Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(path)?;
        Ok(Self {
            role,
            peer_id: peer_id.into(),
            writer: Some(Mutex::new(BufWriter::new(file))),
        })
    }

    /// Resolve a logger from an explicit CLI path or `CHOKEPRICE_DEBUG_JSONL` environment variable.
    pub fn from_path_or_env(
        role: DesyncLogRole,
        peer_id: impl Into<String>,
        cli_path: Option<&Path>,
    ) -> io::Result<Self> {
        let peer_id = peer_id.into();
        if let Some(path) = cli_path {
            return Self::to_file(role, peer_id, path);
        }
        if let Some(env_path) = std::env::var_os(CHOKEPRICE_DEBUG_JSONL_ENV) {
            return Self::to_file(role, peer_id, PathBuf::from(env_path));
        }
        Ok(Self::disabled(role, peer_id))
    }

    /// Update the logged `role` when transitioning dynamically between Solo/Host and Join sessions.
    pub fn set_role(&mut self, role: DesyncLogRole) {
        self.role = role;
    }

    /// Update the logged `peer_id` label once assigned by the authoritative host.
    pub fn set_peer_id(&mut self, peer_id: impl Into<String>) {
        self.peer_id = peer_id.into();
    }

    /// Emit one structured `lightyear_debug::sync` tracing event and append a JSONL line if enabled.
    pub fn record(&self, tick: u64, command_hash: Option<[u8; 32]>, state_hash: [u8; 32]) {
        let cmd_hex = command_hash.as_ref().map(blake3_hex);
        let state_hex = blake3_hex(&state_hash);

        tracing::trace!(
            target: "lightyear_debug::sync",
            kind = "sim_tick",
            tick = tick,
            role = self.role.as_str(),
            peer_id = %self.peer_id,
            command_hash = ?cmd_hex,
            state_hash = %state_hex,
            "simulation tick digest"
        );

        let Some(writer_mutex) = &self.writer else {
            return;
        };

        let entry = DesyncLogEntry {
            tick,
            role: self.role,
            peer_id: self.peer_id.clone(),
            command_hash: cmd_hex,
            state_hash: state_hex,
        };

        if let Ok(mut writer) = writer_mutex.lock()
            && serde_json::to_writer(&mut *writer, &entry).is_ok()
        {
            let _ = writer.write_all(b"\n");
            let _ = writer.flush();
        }
    }
}

/// Format a 32-byte `blake3` digest as lowercase 64-char hex.
pub fn blake3_hex(digest: &[u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for byte in digest {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blake3_hex_formats_exact_64_chars() {
        let digest = *blake3::hash(b"chokeprice").as_bytes();
        let hex = blake3_hex(&digest);
        assert_eq!(hex.len(), 64);
        assert_eq!(hex, blake3::hash(b"chokeprice").to_hex().as_str());
    }

    #[test]
    fn jsonl_logger_writes_valid_single_line_records() {
        let dir =
            std::env::temp_dir().join(format!("chokeprice_jsonl_test_{}", std::process::id()));
        let path = dir.join("logs/test_sync.jsonl");
        let logger = JsonlDesyncLogger::to_file(DesyncLogRole::Client, "P2", &path)
            .expect("create test jsonl file");
        let cmd_hash = *blake3::hash(b"cmd").as_bytes();
        let state_hash = *blake3::hash(b"state").as_bytes();
        logger.record(50, Some(cmd_hash), state_hash);
        drop(logger);

        let contents = fs::read_to_string(&path).expect("read jsonl");
        let line = contents.lines().next().expect("line present");
        let parsed: serde_json::Value = serde_json::from_str(line).expect("valid json line");
        assert_eq!(parsed["tick"], 50);
        assert_eq!(parsed["role"], "client");
        assert_eq!(parsed["peer_id"], "P2");
        assert_eq!(parsed["command_hash"], blake3_hex(&cmd_hash));
        assert_eq!(parsed["state_hash"], blake3_hex(&state_hash));

        let _ = fs::remove_dir_all(&dir);
    }
}
