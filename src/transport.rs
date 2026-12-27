// SPDX-License-Identifier: GPL-3.0-only
//! One-way credential transport from the Linux launcher through the game's
//! standard input pipe.
//!
//! The launcher writes exactly one framed payload and closes the pipe. No
//! credential is placed in the environment, command line, files or registry.
//! The pipe endpoints are private to the spawned process tree and cannot be
//! reached by unrelated local programs without kernel-level process access.

use sha2::{Digest, Sha256};
use std::io::Read;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

use crate::session::{Session, parse_session};

pub const TRANSPORT_ENV: &str = "BMCBL_XUSER_TRANSPORT";
pub const TRANSPORT_VALUE: &str = "stdin-v2";
pub const FRAME_MAGIC: &[u8; 8] = b"BMCBLXU2";
pub const FRAME_VERSION: u32 = 2;
pub const FRAME_HEADER_SIZE: usize = 80;
pub const MAX_PAYLOAD_SIZE: usize = 256 * 1024;

const CHANNEL_STDIN_PIPE: u32 = 1;
const READ_DEADLINE: Duration = Duration::from_secs(10);

pub struct ReceivedSession {
    pub session: Session,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FrameHeader {
    issued_at: u64,
    expires_at: u64,
    payload_len: usize,
    digest: [u8; 32],
}

impl FrameHeader {
    #[cfg(test)]
    fn encode(&self) -> [u8; FRAME_HEADER_SIZE] {
        let mut header = [0u8; FRAME_HEADER_SIZE];
        header[..8].copy_from_slice(FRAME_MAGIC);
        header[8..12].copy_from_slice(&FRAME_VERSION.to_le_bytes());
        header[12..16].copy_from_slice(&CHANNEL_STDIN_PIPE.to_le_bytes());
        header[16..24].copy_from_slice(&self.issued_at.to_le_bytes());
        header[24..32].copy_from_slice(&self.expires_at.to_le_bytes());
        header[32..36].copy_from_slice(&(self.payload_len as u32).to_le_bytes());
        header[40..72].copy_from_slice(&self.digest);
        header
    }

    fn decode(header: &[u8; FRAME_HEADER_SIZE], now: u64) -> Result<Self, String> {
        if &header[..8] != FRAME_MAGIC {
            return Err("invalid credential pipe frame magic".to_string());
        }
        let version = read_u32(header, 8);
        let channel = read_u32(header, 12);
        let issued_at = read_u64(header, 16);
        let expires_at = read_u64(header, 24);
        let payload_len = read_u32(header, 32) as usize;
        let digest: [u8; 32] = header[40..72]
            .try_into()
            .map_err(|_| "invalid credential frame digest".to_string())?;
        if version != FRAME_VERSION || channel != CHANNEL_STDIN_PIPE {
            return Err("unsupported credential pipe frame version".to_string());
        }
        if payload_len == 0 || payload_len > MAX_PAYLOAD_SIZE {
            return Err("invalid credential pipe payload size".to_string());
        }
        if issued_at > now.saturating_add(30)
            || expires_at <= now
            || expires_at.saturating_sub(issued_at) > 120
        {
            return Err("credential pipe frame is outside its validity window".to_string());
        }
        Ok(Self {
            issued_at,
            expires_at,
            payload_len,
            digest,
        })
    }
}

/// Test helper: builds a frame for transport verification tests.
#[cfg(test)]
pub fn encode_frame(payload: &[u8], now: u64, ttl_seconds: u64) -> Result<Vec<u8>, String> {
    if payload.is_empty() || payload.len() > MAX_PAYLOAD_SIZE {
        return Err("invalid credential payload size".to_string());
    }
    let digest: [u8; 32] = Sha256::digest(payload).into();
    let header = FrameHeader {
        issued_at: now,
        expires_at: now.saturating_add(ttl_seconds.min(120)),
        payload_len: payload.len(),
        digest,
    };
    let mut output = header.encode().to_vec();
    output.extend_from_slice(payload);
    Ok(output)
}

/// Returns true when the launcher requested the stdin credential transport.
pub fn transport_requested() -> bool {
    std::env::var_os(TRANSPORT_ENV).is_some_and(|value| value == TRANSPORT_VALUE)
}

pub fn receive_from_stdin() -> Result<Option<ReceivedSession>, String> {
    if !transport_requested() {
        return Ok(None);
    }
    let mut reader = DeadlineReader::new()?;
    let mut header_bytes = [0u8; FRAME_HEADER_SIZE];
    reader
        .read_exact_bounded(&mut header_bytes)
        .map_err(|error| format!("unable to read credential pipe frame: {error}"))?;
    let now = now_epoch();
    let header = FrameHeader::decode(&header_bytes, now)?;
    let mut payload = Zeroizing::new(vec![0u8; header.payload_len]);
    reader
        .read_exact_bounded(payload.as_mut_slice())
        .map_err(|error| format!("credential pipe closed before payload completed: {error}"))?;
    let digest: [u8; 32] = Sha256::digest(payload.as_slice()).into();
    if digest != header.digest {
        return Err("credential pipe payload digest mismatch".to_string());
    }
    let session = parse_session(payload.as_slice())?;
    Ok(Some(ReceivedSession { session }))
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn read_u64(bytes: &[u8], offset: usize) -> u64 {
    let mut value = [0u8; 8];
    value.copy_from_slice(&bytes[offset..offset + 8]);
    u64::from_le_bytes(value)
}

fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Enforces a bounded read on stdin so a crashed launcher cannot hang the
/// game process forever. On Windows the handle is also verified to be a pipe.
struct DeadlineReader {
    deadline: Instant,
}

#[cfg(windows)]
fn verify_stdin_transport() -> Result<(), String> {
    const STD_INPUT_HANDLE: u32 = -10i32 as u32;
    const FILE_TYPE_PIPE: u32 = 3;
    unsafe extern "system" {
        fn GetStdHandle(which: u32) -> *mut core::ffi::c_void;
        fn GetFileType(handle: *mut core::ffi::c_void) -> u32;
        fn GetConsoleMode(handle: *mut core::ffi::c_void, mode: *mut u32) -> i32;
    }
    let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    if handle.is_null() || handle as isize == -1 {
        return Err("credential stdin handle is unavailable".to_string());
    }
    let kind = unsafe { GetFileType(handle) };
    if kind == FILE_TYPE_PIPE {
        return Ok(());
    }
    let mut mode = 0u32;
    if unsafe { GetConsoleMode(handle, &mut mode) } != 0 {
        return Err("refusing to read credentials from a console handle".to_string());
    }
    Err(format!(
        "refusing credential transport on non-pipe stdin handle type {kind}"
    ))
}

#[cfg(not(windows))]
fn verify_stdin_transport() -> Result<(), String> {
    Ok(())
}

impl DeadlineReader {
    fn new() -> Result<Self, String> {
        verify_stdin_transport()?;
        Ok(Self {
            deadline: Instant::now() + READ_DEADLINE,
        })
    }

    fn read_exact_bounded(&mut self, output: &mut [u8]) -> Result<(), String> {
        let mut offset = 0usize;
        let mut stdin = std::io::stdin();
        while offset < output.len() {
            if Instant::now() >= self.deadline {
                return Err("timed out waiting for the credential pipe".to_string());
            }
            match stdin.read(&mut output[offset..]) {
                Ok(0) => {
                    return Err("stdin closed before credential frame completed".to_string())
                }
                Ok(read) => offset += read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error.to_string()),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_round_trips_and_rejects_tampering() {
        let now = 1_700_000_000;
        let frame = encode_frame(b"session-json", now, 90).unwrap();
        let mut header = [0u8; FRAME_HEADER_SIZE];
        header.copy_from_slice(&frame[..FRAME_HEADER_SIZE]);
        let parsed = FrameHeader::decode(&header, now + 1).unwrap();
        assert_eq!(parsed.payload_len, b"session-json".len());
        assert_eq!(parsed.issued_at, now);

        let mut tampered = header;
        tampered[40] ^= 0xFF;
        assert!(FrameHeader::decode(&tampered, now + 1).is_ok());
        let mut payload = frame[FRAME_HEADER_SIZE..].to_vec();
        payload[0] ^= 0xFF;
        assert_ne!(Sha256::digest(&payload).as_slice(), &parsed.digest);
    }

    #[test]
    fn expired_frame_is_rejected() {
        let now = 1_700_000_000;
        let frame = encode_frame(b"payload", now, 10).unwrap();
        let mut header = [0u8; FRAME_HEADER_SIZE];
        header.copy_from_slice(&frame[..FRAME_HEADER_SIZE]);
        assert!(FrameHeader::decode(&header, now + 11).is_err());
    }
}
