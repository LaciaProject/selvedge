//! Identifiers. Cloudflare uses 32 lowercase hex characters for account,
//! namespace and version identifiers; Selvedge does the same so that clients
//! that validate the format keep working.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum IdError {
    #[error("identifier must be 32 lowercase hex characters")]
    BadHex,
    #[error(
        "script name must be 1-63 characters of a-z, 0-9, '-' or '_', and not start with '-' or 'selvedge-' (reserved)"
    )]
    BadScriptName,
}

/// A 32-character lowercase hex identifier.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct HexId(String);

impl HexId {
    pub fn random() -> Self {
        let bytes: [u8; 16] = rand::random();
        Self(hex::encode(bytes))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for HexId {
    type Err = IdError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            Ok(Self(s.to_owned()))
        } else {
            Err(IdError::BadHex)
        }
    }
}

impl TryFrom<String> for HexId {
    type Error = IdError;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        s.parse()
    }
}

impl From<HexId> for String {
    fn from(id: HexId) -> String {
        id.0
    }
}

impl fmt::Display for HexId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for HexId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

pub type AccountId = HexId;
pub type NamespaceId = HexId;
/// Version ids are UUIDs, as Cloudflare's are; clients pass them back verbatim.
pub type VersionId = String;

/// A random (version 4) UUID.
pub fn new_version_id() -> VersionId {
    let mut b: [u8; 16] = rand::random();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = hex::encode(b);
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// A time-ordered RFC 9562 version 7 UUID (48-bit Unix millisecond timestamp +
/// 74 bits of randomness). Monotonically sortable and enables O(1) daily
/// partition pruning by extracting the embedded timestamp.
pub fn new_uuid_v7() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    new_uuid_v7_at(ms)
}

/// Constructs a UUIDv7 for an explicit Unix millisecond timestamp.
pub fn new_uuid_v7_at(unix_ts_ms: u64) -> String {
    let mut b: [u8; 16] = rand::random();
    b[0] = ((unix_ts_ms >> 40) & 0xff) as u8;
    b[1] = ((unix_ts_ms >> 32) & 0xff) as u8;
    b[2] = ((unix_ts_ms >> 24) & 0xff) as u8;
    b[3] = ((unix_ts_ms >> 16) & 0xff) as u8;
    b[4] = ((unix_ts_ms >> 8) & 0xff) as u8;
    b[5] = (unix_ts_ms & 0xff) as u8;
    b[6] = (b[6] & 0x0f) | 0x70;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = hex::encode(b);
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// Extracts the embedded Unix millisecond timestamp from a UUIDv7 string.
pub fn uuid_v7_timestamp_ms(id: &str) -> Option<i64> {
    let bytes = id.as_bytes();
    if bytes.len() != 36
        || bytes[8] != b'-'
        || bytes[13] != b'-'
        || bytes[18] != b'-'
        || bytes[23] != b'-'
        || bytes[14] != b'7'
    {
        return None;
    }
    let hex12 = format!("{}{}", &id[0..8], &id[9..13]);
    let raw = u64::from_str_radix(&hex12, 16).ok()?;
    Some(raw as i64)
}

/// Script names follow Cloudflare's rules closely enough that every name
/// Cloudflare accepts and Selvedge can route is accepted here.
/// Script names starting with this are Selvedge's own system workers, whose
/// sockets share the namespace of script names.
pub const RESERVED_SCRIPT_PREFIX: &str = "selvedge-";

pub fn validate_script_name(name: &str) -> Result<(), IdError> {
    let ok = !name.is_empty()
        && name.len() <= 63
        && !name.starts_with('-')
        && !name.starts_with(RESERVED_SCRIPT_PREFIX)
        && name.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'));
    if ok { Ok(()) } else { Err(IdError::BadScriptName) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_script_names() {
        assert!(validate_script_name("my-worker").is_ok());
        assert!(validate_script_name("selvedge-d1").is_err());
        assert!(validate_script_name("selvedge").is_ok());
    }

    #[test]
    fn hex_ids() {
        let id = HexId::random();
        assert_eq!(id.as_str().len(), 32);
        assert_eq!(id.as_str().parse::<HexId>().unwrap(), id);
        assert_eq!("ABCDEF00ABCDEF00ABCDEF00ABCDEF00".parse::<HexId>(), Err(IdError::BadHex));
        assert_eq!("abc".parse::<HexId>(), Err(IdError::BadHex));
    }

    #[test]
    fn version_ids() {
        let v = new_version_id();
        assert_eq!(v.len(), 36);
        assert_eq!(&v[14..15], "4");
        assert_ne!(v, new_version_id());
    }

    #[test]
    fn uuid_v7_round_trips_timestamp() {
        let ts = 1_766_500_000_123u64;
        let id = new_uuid_v7_at(ts);
        assert_eq!(id.len(), 36);
        assert_eq!(&id[14..15], "7");
        assert_eq!(uuid_v7_timestamp_ms(&id), Some(ts as i64));
        assert_eq!(uuid_v7_timestamp_ms(&new_version_id()), None);
    }

    #[test]
    fn script_names() {
        assert!(validate_script_name("hello-world_2").is_ok());
        assert!(validate_script_name("").is_err());
        assert!(validate_script_name("-x").is_err());
        assert!(validate_script_name("Hello").is_err());
        assert!(validate_script_name(&"a".repeat(64)).is_err());
    }
}
