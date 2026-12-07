//! Pure safe-Rust MaxMind DB (`.mmdb` v2) reader for built-in gateway GeoIP
//! enrichment of `request.cf` and `AccessRule::Country` (RFC 0010).
//!
//! Supports official MaxMind GeoLite2-Country, GeoLite2-City, GeoLite2-ASN and
//! DB-IP `.mmdb` databases (IPv4 & IPv6, 24/28/32-bit search tree records)
//! with zero external crate dependencies.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail, ensure};

const METADATA_MARKER: &[u8] = b"\xab\xcd\xefMaxMind.com";
const DATA_SEPARATOR_LEN: usize = 16;
const MAX_DECODE_DEPTH: u8 = 16;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GeoInfo {
    pub country: Option<String>,
    pub continent: Option<String>,
    pub city: Option<String>,
    pub region: Option<String>,
    pub region_code: Option<String>,
    pub postal_code: Option<String>,
    pub timezone: Option<String>,
    pub latitude: Option<String>,
    pub longitude: Option<String>,
    pub asn: Option<i64>,
    pub as_organization: Option<String>,
}

impl GeoInfo {
    fn merge_from(&mut self, other: GeoInfo) {
        if self.country.is_none() {
            self.country = other.country;
        }
        if self.continent.is_none() {
            self.continent = other.continent;
        }
        if self.city.is_none() {
            self.city = other.city;
        }
        if self.region.is_none() {
            self.region = other.region;
        }
        if self.region_code.is_none() {
            self.region_code = other.region_code;
        }
        if self.postal_code.is_none() {
            self.postal_code = other.postal_code;
        }
        if self.timezone.is_none() {
            self.timezone = other.timezone;
        }
        if self.latitude.is_none() {
            self.latitude = other.latitude;
        }
        if self.longitude.is_none() {
            self.longitude = other.longitude;
        }
        if self.asn.is_none() {
            self.asn = other.asn;
        }
        if self.as_organization.is_none() {
            self.as_organization = other.as_organization;
        }
    }
}

/// Collection of one or more loaded `.mmdb` databases (e.g. City + ASN).
#[derive(Debug, Default)]
pub struct GeoIp {
    dbs: Vec<Mmdb>,
}

impl GeoIp {
    pub fn load_paths(paths: &[impl AsRef<Path>]) -> Result<Self> {
        let mut dbs = Vec::with_capacity(paths.len());
        for p in paths {
            let path = p.as_ref();
            let bytes =
                std::fs::read(path).with_context(|| format!("reading GeoIP database {}", path.display()))?;
            let db = Mmdb::from_bytes(bytes)
                .with_context(|| format!("parsing GeoIP database {}", path.display()))?;
            dbs.push(db);
        }
        Ok(Self { dbs })
    }

    pub fn is_empty(&self) -> bool {
        self.dbs.is_empty()
    }

    pub fn lookup(&self, ip: IpAddr) -> Option<GeoInfo> {
        if self.dbs.is_empty() {
            return None;
        }
        let mut merged = GeoInfo::default();
        let mut found = false;
        for db in &self.dbs {
            if let Some(info) = db.lookup(ip) {
                merged.merge_from(info);
                found = true;
            }
        }
        found.then_some(merged)
    }
}

#[derive(Debug)]
pub struct Mmdb {
    buf: Vec<u8>,
    node_count: u32,
    record_size: u16,
    ip_version: u16,
    tree_size: usize,
    data_offset: usize,
    ipv4_start_node: u32,
}

#[derive(Debug, Clone)]
enum Val {
    Str(String),
    Uint(u64),
    Int(i64),
    Float(f64),
    Ignored,
    Map(HashMap<String, Val>),
    Array(Vec<Val>),
}

impl Val {
    fn as_str(&self) -> Option<&str> {
        match self {
            Val::Str(s) if !s.is_empty() => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_u64(&self) -> Option<u64> {
        match self {
            Val::Uint(n) => Some(*n),
            Val::Int(n) if *n >= 0 => Some(*n as u64),
            _ => None,
        }
    }

    fn as_f64(&self) -> Option<f64> {
        match self {
            Val::Float(f) => Some(*f),
            Val::Uint(n) => Some(*n as f64),
            Val::Int(n) => Some(*n as f64),
            _ => None,
        }
    }

    fn as_map(&self) -> Option<&HashMap<String, Val>> {
        match self {
            Val::Map(m) => Some(m),
            _ => None,
        }
    }

    fn as_array(&self) -> Option<&[Val]> {
        match self {
            Val::Array(a) => Some(a.as_slice()),
            _ => None,
        }
    }

    fn get(&self, key: &str) -> Option<&Val> {
        self.as_map()?.get(key)
    }
}

impl Mmdb {
    pub fn from_bytes(buf: Vec<u8>) -> Result<Self> {
        let search_start = buf.len().saturating_sub(128 * 1024);
        let tail = &buf[search_start..];
        let rel = tail
            .windows(METADATA_MARKER.len())
            .rposition(|w| w == METADATA_MARKER)
            .ok_or_else(|| anyhow!("MMDB metadata marker not found"))?;
        let meta_start = search_start + rel + METADATA_MARKER.len();
        let (meta_val, _) = decode_value(&buf[meta_start..], 0, 0)?;

        let node_count = meta_val
            .get("node_count")
            .and_then(Val::as_u64)
            .ok_or_else(|| anyhow!("MMDB metadata missing node_count"))? as u32;
        let record_size = meta_val
            .get("record_size")
            .and_then(Val::as_u64)
            .ok_or_else(|| anyhow!("MMDB metadata missing record_size"))? as u16;
        let ip_version = meta_val.get("ip_version").and_then(Val::as_u64).unwrap_or(6) as u16;

        ensure!(matches!(record_size, 24 | 28 | 32), "unsupported MMDB record_size {record_size}");
        ensure!(matches!(ip_version, 4 | 6), "unsupported MMDB ip_version {ip_version}");

        let node_byte_size = (record_size as usize * 2) / 8;
        let tree_size = node_byte_size
            .checked_mul(node_count as usize)
            .ok_or_else(|| anyhow!("MMDB tree_size overflow"))?;
        let data_offset = tree_size + DATA_SEPARATOR_LEN;
        ensure!(data_offset <= buf.len(), "MMDB truncated before data section");

        let mut db =
            Self { buf, node_count, record_size, ip_version, tree_size, data_offset, ipv4_start_node: 0 };
        if ip_version == 6 {
            let mut node = 0u32;
            for _ in 0..96 {
                if node >= node_count {
                    break;
                }
                node = db.read_node(node, false)?;
            }
            db.ipv4_start_node = node;
        }
        Ok(db)
    }

    fn read_node(&self, node: u32, right: bool) -> Result<u32> {
        let node_bytes = (self.record_size as usize * 2) / 8;
        let base = node as usize * node_bytes;
        ensure!(base + node_bytes <= self.tree_size, "MMDB node index out of bounds");
        let b = &self.buf[base..base + node_bytes];
        let val = match self.record_size {
            24 => {
                let off = if right { 3 } else { 0 };
                ((b[off] as u32) << 16) | ((b[off + 1] as u32) << 8) | (b[off + 2] as u32)
            }
            28 => {
                let mid = b[3] as u32;
                if right {
                    ((mid & 0x0f) << 24) | ((b[4] as u32) << 16) | ((b[5] as u32) << 8) | (b[6] as u32)
                } else {
                    ((mid >> 4) << 24) | ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | (b[2] as u32)
                }
            }
            32 => {
                let off = if right { 4 } else { 0 };
                u32::from_be_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
            }
            _ => bail!("unsupported record size"),
        };
        Ok(val)
    }

    pub fn lookup(&self, ip: IpAddr) -> Option<GeoInfo> {
        let (bits, start_node): (Vec<u8>, u32) = match ip {
            IpAddr::V4(v4) => (v4.octets().to_vec(), self.ipv4_start_node),
            IpAddr::V6(v6) => {
                if self.ip_version == 4 {
                    return None;
                }
                (v6.octets().to_vec(), 0)
            }
        };
        let mut node = start_node;
        for byte in bits {
            for shift in (0..8).rev() {
                if node >= self.node_count {
                    break;
                }
                let right = ((byte >> shift) & 1) != 0;
                node = self.read_node(node, right).ok()?;
            }
            if node >= self.node_count {
                break;
            }
        }
        if node <= self.node_count {
            return None;
        }
        let rel_off = (node - self.node_count).checked_sub(DATA_SEPARATOR_LEN as u32)? as usize;
        let data_section = self.buf.get(self.data_offset..)?;
        let (val, _) = decode_value(data_section, rel_off, 0).ok()?;
        Some(extract_geo_info(&val))
    }
}

fn decode_value(data: &[u8], offset: usize, depth: u8) -> Result<(Val, usize)> {
    ensure!(depth < MAX_DECODE_DEPTH, "MMDB decode nesting too deep");
    let ctrl = *data.get(offset).ok_or_else(|| anyhow!("MMDB unexpected EOF"))?;
    let mut cursor = offset + 1;
    let raw_type = ctrl >> 5;

    if raw_type == 1 {
        // Pointer
        let psize = (ctrl >> 3) & 0x03;
        let v = (ctrl & 0x07) as usize;
        let ptr = match psize {
            0 => {
                let b0 = *data.get(cursor).ok_or_else(|| anyhow!("MMDB EOF in pointer"))? as usize;
                cursor += 1;
                (v << 8) | b0
            }
            1 => {
                ensure!(cursor + 2 <= data.len(), "MMDB EOF in pointer");
                let n = ((v << 16) | ((data[cursor] as usize) << 8) | (data[cursor + 1] as usize)) + 2048;
                cursor += 2;
                n
            }
            2 => {
                ensure!(cursor + 3 <= data.len(), "MMDB EOF in pointer");
                let n = ((v << 24)
                    | ((data[cursor] as usize) << 16)
                    | ((data[cursor + 1] as usize) << 8)
                    | (data[cursor + 2] as usize))
                    + 526_336;
                cursor += 3;
                n
            }
            _ => {
                ensure!(cursor + 4 <= data.len(), "MMDB EOF in pointer");
                let n =
                    u32::from_be_bytes([data[cursor], data[cursor + 1], data[cursor + 2], data[cursor + 3]])
                        as usize;
                cursor += 4;
                n
            }
        };
        let (val, _) = decode_value(data, ptr, depth + 1)?;
        return Ok((val, cursor));
    }

    let dtype = if raw_type == 0 {
        let ext = *data.get(cursor).ok_or_else(|| anyhow!("MMDB EOF in extended type"))?;
        cursor += 1;
        7 + ext
    } else {
        raw_type
    };

    let size_flag = (ctrl & 0x1f) as usize;
    let size = if dtype == 14 {
        // Boolean encodes value directly in size bits.
        size_flag
    } else {
        match size_flag {
            0..=28 => size_flag,
            29 => {
                let b0 = *data.get(cursor).ok_or_else(|| anyhow!("MMDB EOF in size"))? as usize;
                cursor += 1;
                29 + b0
            }
            30 => {
                ensure!(cursor + 2 <= data.len(), "MMDB EOF in size");
                let n = 285 + u16::from_be_bytes([data[cursor], data[cursor + 1]]) as usize;
                cursor += 2;
                n
            }
            _ => {
                ensure!(cursor + 3 <= data.len(), "MMDB EOF in size");
                let n = 65_821
                    + (((data[cursor] as usize) << 16)
                        | ((data[cursor + 1] as usize) << 8)
                        | (data[cursor + 2] as usize));
                cursor += 3;
                n
            }
        }
    };

    match dtype {
        2 => {
            ensure!(cursor + size <= data.len(), "MMDB EOF in utf8_string");
            let s = String::from_utf8_lossy(&data[cursor..cursor + size]).into_owned();
            Ok((Val::Str(s), cursor + size))
        }
        3 => {
            ensure!(size == 8 && cursor + 8 <= data.len(), "MMDB invalid double");
            let f = f64::from_be_bytes(data[cursor..cursor + 8].try_into().unwrap());
            Ok((Val::Float(f), cursor + 8))
        }
        4 => {
            ensure!(cursor + size <= data.len(), "MMDB EOF in bytes");
            Ok((Val::Ignored, cursor + size))
        }
        5 | 6 | 9 | 10 => {
            ensure!(size <= 16 && cursor + size <= data.len(), "MMDB invalid uint");
            let mut n = 0u64;
            for &b in &data[cursor..cursor + size] {
                n = (n << 8) | (b as u64);
            }
            Ok((Val::Uint(n), cursor + size))
        }
        8 => {
            ensure!(size <= 4 && cursor + size <= data.len(), "MMDB invalid int32");
            let mut raw = [0u8; 4];
            raw[4 - size..].copy_from_slice(&data[cursor..cursor + size]);
            Ok((Val::Int(i32::from_be_bytes(raw) as i64), cursor + size))
        }
        7 => {
            let mut map = HashMap::with_capacity(size.min(64));
            for _ in 0..size {
                let (k, next) = decode_value(data, cursor, depth + 1)?;
                let (v, next2) = decode_value(data, next, depth + 1)?;
                cursor = next2;
                if let Val::Str(ks) = k {
                    map.insert(ks, v);
                }
            }
            Ok((Val::Map(map), cursor))
        }
        11 => {
            let mut arr = Vec::with_capacity(size.min(64));
            for _ in 0..size {
                let (v, next) = decode_value(data, cursor, depth + 1)?;
                cursor = next;
                arr.push(v);
            }
            Ok((Val::Array(arr), cursor))
        }
        14 => Ok((Val::Ignored, cursor)),
        15 => {
            ensure!(size == 4 && cursor + 4 <= data.len(), "MMDB invalid float");
            let f = f32::from_be_bytes(data[cursor..cursor + 4].try_into().unwrap()) as f64;
            Ok((Val::Float(f), cursor + 4))
        }
        other => bail!("unsupported MMDB data type {other}"),
    }
}

fn english_name(val: &Val) -> Option<String> {
    let names = val.get("names")?;
    names
        .get("en")
        .and_then(Val::as_str)
        .or_else(|| names.as_map()?.values().find_map(Val::as_str))
        .map(str::to_owned)
}

fn extract_geo_info(root: &Val) -> GeoInfo {
    let country = root
        .get("country")
        .and_then(|c| c.get("iso_code"))
        .and_then(Val::as_str)
        .or_else(|| root.get("registered_country").and_then(|c| c.get("iso_code")).and_then(Val::as_str))
        .map(|s| s.to_ascii_uppercase());
    let continent = root
        .get("continent")
        .and_then(|c| c.get("code"))
        .and_then(Val::as_str)
        .map(|s| s.to_ascii_uppercase());
    let city = root.get("city").and_then(english_name);
    let sub0 = root.get("subdivisions").and_then(Val::as_array).and_then(|a| a.first());
    let region = sub0.and_then(english_name);
    let region_code = sub0.and_then(|s| s.get("iso_code")).and_then(Val::as_str).map(str::to_owned);
    let postal_code = root.get("postal").and_then(|p| p.get("code")).and_then(Val::as_str).map(str::to_owned);
    let loc = root.get("location");
    let timezone = loc.and_then(|l| l.get("time_zone")).and_then(Val::as_str).map(str::to_owned);
    let latitude = loc.and_then(|l| l.get("latitude")).and_then(Val::as_f64).map(|f| format!("{f:.5}"));
    let longitude = loc.and_then(|l| l.get("longitude")).and_then(Val::as_f64).map(|f| format!("{f:.5}"));
    let asn = root.get("autonomous_system_number").and_then(Val::as_u64).map(|n| n as i64);
    let as_organization = root.get("autonomous_system_organization").and_then(Val::as_str).map(str::to_owned);

    GeoInfo {
        country,
        continent,
        city,
        region,
        region_code,
        postal_code,
        timezone,
        latitude,
        longitude,
        asn,
        as_organization,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc_str(out: &mut Vec<u8>, s: &str) {
        let b = s.as_bytes();
        if b.len() < 29 {
            out.push((2 << 5) | (b.len() as u8));
        } else {
            assert!(b.len() < 285);
            out.push((2 << 5) | 29);
            out.push((b.len() - 29) as u8);
        }
        out.extend_from_slice(b);
    }

    fn enc_u32(out: &mut Vec<u8>, n: u32) {
        let be = n.to_be_bytes();
        let skip = be.iter().take_while(|&&x| x == 0).count();
        let slice = &be[skip..];
        out.push((6 << 5) | (slice.len() as u8));
        out.extend_from_slice(slice);
    }

    fn enc_map_header(out: &mut Vec<u8>, len: usize) {
        assert!(len < 29);
        out.push((7 << 5) | (len as u8));
    }

    /// Builds a minimal valid 24-bit IPv4 MMDB where bit 0 == 0 maps to `left_data`
    /// and bit 0 == 1 maps to `right_data`.
    fn build_ipv4_mmdb(left_data: &[u8], right_data: &[u8]) -> Vec<u8> {
        let node_count = 1u32;
        let left_rec = node_count + DATA_SEPARATOR_LEN as u32;
        let right_rec = node_count + DATA_SEPARATOR_LEN as u32 + left_data.len() as u32;

        let mut buf = Vec::new();
        // Node 0: 24-bit left + 24-bit right
        buf.extend_from_slice(&left_rec.to_be_bytes()[1..4]);
        buf.extend_from_slice(&right_rec.to_be_bytes()[1..4]);
        // 16-byte separator
        buf.extend_from_slice(&[0u8; DATA_SEPARATOR_LEN]);
        // Data section
        buf.extend_from_slice(left_data);
        buf.extend_from_slice(right_data);
        // Metadata marker + map
        buf.extend_from_slice(METADATA_MARKER);
        enc_map_header(&mut buf, 3);
        enc_str(&mut buf, "node_count");
        enc_u32(&mut buf, node_count);
        enc_str(&mut buf, "record_size");
        enc_u32(&mut buf, 24);
        enc_str(&mut buf, "ip_version");
        enc_u32(&mut buf, 4);
        buf
    }

    #[test]
    fn parses_synthetic_city_and_asn_mmdbs_and_merges() {
        // Left half (0.0.0.0/1): US / San Francisco
        let mut city_us = Vec::new();
        enc_map_header(&mut city_us, 3);
        enc_str(&mut city_us, "country");
        enc_map_header(&mut city_us, 1);
        enc_str(&mut city_us, "iso_code");
        enc_str(&mut city_us, "US");
        enc_str(&mut city_us, "continent");
        enc_map_header(&mut city_us, 1);
        enc_str(&mut city_us, "code");
        enc_str(&mut city_us, "NA");
        enc_str(&mut city_us, "city");
        enc_map_header(&mut city_us, 1);
        enc_str(&mut city_us, "names");
        enc_map_header(&mut city_us, 1);
        enc_str(&mut city_us, "en");
        enc_str(&mut city_us, "San Francisco");

        // Right half (128.0.0.0/1): DE / Berlin
        let mut city_de = Vec::new();
        enc_map_header(&mut city_de, 1);
        enc_str(&mut city_de, "country");
        enc_map_header(&mut city_de, 1);
        enc_str(&mut city_de, "iso_code");
        enc_str(&mut city_de, "DE");

        let mut asn_left = Vec::new();
        enc_map_header(&mut asn_left, 2);
        enc_str(&mut asn_left, "autonomous_system_number");
        enc_u32(&mut asn_left, 13335);
        enc_str(&mut asn_left, "autonomous_system_organization");
        enc_str(&mut asn_left, "ExampleNet");

        let mut asn_right = Vec::new();
        enc_map_header(&mut asn_right, 1);
        enc_str(&mut asn_right, "autonomous_system_number");
        enc_u32(&mut asn_right, 64512);

        let geo = GeoIp {
            dbs: vec![
                Mmdb::from_bytes(build_ipv4_mmdb(&city_us, &city_de)).unwrap(),
                Mmdb::from_bytes(build_ipv4_mmdb(&asn_left, &asn_right)).unwrap(),
            ],
        };

        let us = geo.lookup("1.1.1.1".parse().unwrap()).unwrap();
        assert_eq!(us.country.as_deref(), Some("US"));
        assert_eq!(us.continent.as_deref(), Some("NA"));
        assert_eq!(us.city.as_deref(), Some("San Francisco"));
        assert_eq!(us.asn, Some(13335));
        assert_eq!(us.as_organization.as_deref(), Some("ExampleNet"));

        let de = geo.lookup("203.0.113.5".parse().unwrap()).unwrap();
        assert_eq!(de.country.as_deref(), Some("DE"));
        assert_eq!(de.asn, Some(64512));
    }
}
