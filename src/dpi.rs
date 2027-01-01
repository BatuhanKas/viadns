use std::io;
use std::ops::Range;
use std::time::Duration;

use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::sleep;

const TLS_RECORD_HANDSHAKE: u8 = 0x16;
const TLS_HANDSHAKE_CLIENT_HELLO: u8 = 0x01;
const TLS_EXT_SERVER_NAME: u16 = 0x0000;
const TLS_SNI_HOST_NAME: u8 = 0x00;
const RECORD_HEADER_LEN: usize = 5;
const PAUSE: Duration = Duration::from_millis(300);
/// Reaches the home router but not the provider.
const SHORT_TTL: u32 = 1;

pub fn find_client_hello_sni(buf: &[u8]) -> Option<Range<usize>> {
    if buf.len() < 5 || buf[0] != TLS_RECORD_HANDSHAKE {
        return None;
    }

    let record_len = u16::from_be_bytes([buf[3], buf[4]]) as usize;
    let record_end = 5usize.checked_add(record_len)?.min(buf.len());
    let mut pos = 5;

    if pos + 4 > record_end || buf[pos] != TLS_HANDSHAKE_CLIENT_HELLO {
        return None;
    }
    // Skip handshake type (1) + length (3) + client version (2) + random (32).
    pos = pos.checked_add(4 + 2 + 32)?;
    if pos >= record_end {
        return None;
    }

    let session_id_len = buf[pos] as usize;
    pos = pos.checked_add(1 + session_id_len)?;
    if pos + 2 > record_end {
        return None;
    }

    let cipher_suites_len = u16::from_be_bytes([buf[pos], buf[pos + 1]]) as usize;
    pos = pos.checked_add(2 + cipher_suites_len)?;
    if pos >= record_end {
        return None;
    }

    let compression_len = buf[pos] as usize;
    pos = pos.checked_add(1 + compression_len)?;
    if pos + 2 > record_end {
        return None;
    }

    let exts_len = u16::from_be_bytes([buf[pos], buf[pos + 1]]) as usize;
    pos += 2;
    let exts_end = pos.checked_add(exts_len)?.min(record_end);

    while pos + 4 <= exts_end {
        let ext_type = u16::from_be_bytes([buf[pos], buf[pos + 1]]);
        let ext_len = u16::from_be_bytes([buf[pos + 2], buf[pos + 3]]) as usize;
        pos += 4;
        let ext_end = pos.checked_add(ext_len)?;
        if ext_end > exts_end {
            return None;
        }

        if ext_type == TLS_EXT_SERVER_NAME && ext_len >= 5 {
            let list_end = pos + 2 + u16::from_be_bytes([buf[pos], buf[pos + 1]]) as usize;
            let mut sni_pos = pos + 2;
            let limit = list_end.min(ext_end);
            while sni_pos + 3 <= limit {
                let name_type = buf[sni_pos];
                let name_len = u16::from_be_bytes([buf[sni_pos + 1], buf[sni_pos + 2]]) as usize;
                sni_pos += 3;
                let name_end = sni_pos.checked_add(name_len)?;
                if name_end > limit {
                    return None;
                }
                if name_type == TLS_SNI_HOST_NAME {
                    return Some(sni_pos..name_end);
                }
                sni_pos = name_end;
            }
        }

        pos = ext_end;
    }

    None
}

pub fn fragment_ranges(buf: &[u8], chunk_size: usize) -> Vec<Range<usize>> {
    if buf.is_empty() {
        return Vec::new();
    }

    let step = chunk_size.max(1);
    if let Some(sni) = find_client_hello_sni(buf) {
        let split_at = sni.start + (sni.len() / 2).max(1);
        let first_end = step.min(split_at);
        let mut ranges = Vec::new();
        if first_end < split_at {
            ranges.push(0..first_end);
            ranges.push(first_end..split_at);
        } else {
            ranges.push(0..split_at);
        }
        if split_at < buf.len() {
            ranges.push(split_at..buf.len());
        }
        return ranges;
    }

    let mut ranges = Vec::new();
    let mut pos = 0;
    while pos < buf.len() && ranges.len() < 3 {
        let end = (pos + step).min(buf.len());
        ranges.push(pos..end);
        pos = end;
    }
    if pos < buf.len() {
        ranges.push(pos..buf.len());
    }
    ranges
}

/// Splits a single TLS ClientHello record into two valid TLS records inside the SNI field.
/// This bypasses DPI boxes that reassemble TCP segments but inspect only the first TLS record.
pub fn split_tls_record(buf: &[u8]) -> Option<Vec<u8>> {
    Some(split_records(buf, &[sni_middle(buf)?])?.concat())
}

fn sni_middle(hello: &[u8]) -> Option<usize> {
    let sni = find_client_hello_sni(hello)?;
    Some(sni.start + (sni.len() / 2).max(1))
}

/// Cuts the payload of a complete TLS record at the given positions in `buf`.
fn split_records(buf: &[u8], cuts: &[usize]) -> Option<Vec<Vec<u8>>> {
    let payload_len = usize::from(u16::from_be_bytes([*buf.get(3)?, *buf.get(4)?]));
    let payload_end = RECORD_HEADER_LEN + payload_len;
    let mut records = Vec::with_capacity(cuts.len() + 1);
    let mut start = RECORD_HEADER_LEN;
    for &end in cuts.iter().chain([&payload_end]) {
        let payload = buf.get(start..end).filter(|part| !part.is_empty())?;
        let mut record = buf[..3].to_vec();
        record.extend_from_slice(&u16::try_from(payload.len()).ok()?.to_be_bytes());
        record.extend_from_slice(payload);
        records.push(record);
        start = end;
    }
    records.last_mut()?.extend_from_slice(&buf[payload_end..]);
    Some(records)
}

fn split_bytes(buf: &[u8], at: usize) -> Vec<Vec<u8>> {
    let (first, second) = buf.split_at(at);
    vec![first.to_vec(), second.to_vec()]
}

/// Writes the `Host` header of an unencrypted request as `hoSt`. Servers ignore the case of header
/// names, but networks that look for blocked sites often do not.
pub fn disguise_host_header(request: &mut [u8]) {
    const HEADER: &[u8] = b"\r\nhost:";
    let head_len = request
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .unwrap_or(request.len());
    let header = request[..head_len]
        .windows(HEADER.len())
        .position(|window| window.eq_ignore_ascii_case(HEADER));
    if let Some(start) = header {
        request[start + 2..start + 6].copy_from_slice(b"hoSt");
    }
}

/// A way to send the ClientHello. Providers inspect connections differently, so a method that
/// works on one may fail on another.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Method {
    #[default]
    Records,
    RecordsInTwoPackets,
    RecordsWithPause,
    TinyFirstRecord,
    ManyRecords,
    Packets,
    TinyFirstPacket,
    ReversedPackets,
    ReversedRecords,
    Plain,
}

impl Method {
    /// `Plain` comes last, because some networks block a server for a while after seeing the name.
    pub const ALL: [Self; 10] = [
        Self::Records,
        Self::RecordsInTwoPackets,
        Self::RecordsWithPause,
        Self::TinyFirstRecord,
        Self::ManyRecords,
        Self::Packets,
        Self::TinyFirstPacket,
        Self::ReversedPackets,
        Self::ReversedRecords,
        Self::Plain,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Records => "records (default)",
            Self::RecordsInTwoPackets => "records, two packets",
            Self::RecordsWithPause => "records, pause",
            Self::TinyFirstRecord => "tiny first record",
            Self::ManyRecords => "many records",
            Self::Packets => "packets",
            Self::TinyFirstPacket => "tiny first packet",
            Self::ReversedPackets => "reversed packets",
            Self::ReversedRecords => "reversed records",
            Self::Plain => "no method",
        }
    }

    /// The parts to send one after the other, or `None` if this is not a complete ClientHello.
    fn parts(self, hello: &[u8]) -> Option<Vec<Vec<u8>>> {
        let middle = sni_middle(hello)?;
        Some(match self {
            Self::Plain => vec![hello.to_vec()],
            Self::Records => vec![split_records(hello, &[middle])?.concat()],
            Self::RecordsInTwoPackets | Self::RecordsWithPause | Self::ReversedRecords => {
                split_records(hello, &[middle])?
            }
            Self::TinyFirstRecord => split_records(hello, &[RECORD_HEADER_LEN + 1])?,
            Self::ManyRecords => {
                let cuts: Vec<usize> = find_client_hello_sni(hello)?.step_by(2).collect();
                vec![split_records(hello, &cuts)?.concat()]
            }
            Self::Packets | Self::ReversedPackets => split_bytes(hello, middle),
            Self::TinyFirstPacket => split_bytes(hello, 1),
        })
    }

    pub async fn send(self, stream: &mut TcpStream, hello: &[u8]) -> io::Result<()> {
        let parts = self
            .parts(hello)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a ClientHello"))?;
        let has_pause = matches!(self, Self::RecordsWithPause | Self::TinyFirstPacket);
        if matches!(self, Self::ReversedPackets | Self::ReversedRecords) {
            return send_reversed(stream, &parts).await;
        }
        for (index, part) in parts.iter().enumerate() {
            if index > 0 && has_pause {
                sleep(PAUSE).await;
            }
            stream.write_all(part).await?;
        }
        Ok(())
    }
}

/// The first part expires on the way and is sent again by the system, so an inspecting network
/// sees the parts in the wrong order while the server can still join them.
async fn send_reversed(stream: &mut TcpStream, parts: &[Vec<u8>]) -> io::Result<()> {
    let normal_ttl = stream.ttl()?;
    for (index, part) in parts.iter().enumerate() {
        stream.set_ttl(if index == 0 { SHORT_TTL } else { normal_ttl })?;
        stream.write_all(part).await?;
    }
    Ok(())
}

pub async fn write_fragmented<W: AsyncWrite + Unpin>(
    writer: &mut W,
    buf: &[u8],
    chunk_size: usize,
) -> std::io::Result<()> {
    if let Some(split_records) = split_tls_record(buf) {
        let first_len = 5 + u16::from_be_bytes([split_records[3], split_records[4]]) as usize;
        writer.write_all(&split_records[..first_len]).await?;
        writer.flush().await?;
        writer.write_all(&split_records[first_len..]).await?;
        writer.flush().await?;
        return Ok(());
    }

    for range in fragment_ranges(buf, chunk_size) {
        writer.write_all(&buf[range]).await?;
        writer.flush().await?;
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct DomainMatcher {
    bypass_all: bool,
    suffixes: Vec<String>,
}

impl DomainMatcher {
    pub fn new(bypass_all: bool, domains: Vec<String>) -> Self {
        let suffixes = domains
            .into_iter()
            .map(|d| d.trim().trim_start_matches('.').to_ascii_lowercase())
            .filter(|d| !d.is_empty())
            .collect();
        Self {
            bypass_all,
            suffixes,
        }
    }

    pub fn should_bypass(&self, host: &str) -> bool {
        if self.bypass_all {
            return true;
        }
        let normalized = host.trim_end_matches('.').to_ascii_lowercase();
        self.suffixes.iter().any(|suffix| {
            normalized == *suffix
                || (normalized.len() > suffix.len()
                    && normalized.ends_with(suffix)
                    && normalized.as_bytes()[normalized.len() - suffix.len() - 1] == b'.')
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn build_client_hello(sni: &str) -> Vec<u8> {
        let name = sni.as_bytes();
        let sni_entry_len = 1 + 2 + name.len();
        let sni_ext_data_len = 2 + sni_entry_len;
        let exts_len = 4 + sni_ext_data_len;

        let mut body = Vec::new();
        body.extend_from_slice(&[0x03, 0x03]);
        body.extend_from_slice(&[0u8; 32]);
        body.push(0);
        body.extend_from_slice(&[0x00, 0x02, 0x13, 0x01]);
        body.extend_from_slice(&[0x01, 0x00]);
        body.extend_from_slice(&(exts_len as u16).to_be_bytes());
        body.extend_from_slice(&TLS_EXT_SERVER_NAME.to_be_bytes());
        body.extend_from_slice(&(sni_ext_data_len as u16).to_be_bytes());
        body.extend_from_slice(&(sni_entry_len as u16).to_be_bytes());
        body.push(TLS_SNI_HOST_NAME);
        body.extend_from_slice(&(name.len() as u16).to_be_bytes());
        body.extend_from_slice(name);

        let handshake_len = body.len();
        let mut handshake = vec![
            TLS_HANDSHAKE_CLIENT_HELLO,
            ((handshake_len >> 16) & 0xff) as u8,
            ((handshake_len >> 8) & 0xff) as u8,
            (handshake_len & 0xff) as u8,
        ];
        handshake.extend_from_slice(&body);

        let mut record = vec![TLS_RECORD_HANDSHAKE, 0x03, 0x01];
        record.extend_from_slice(&(handshake.len() as u16).to_be_bytes());
        record.extend_from_slice(&handshake);
        record
    }

    #[test]
    fn finds_sni_in_client_hello() {
        let packet = build_client_hello("discord.com");
        let range = find_client_hello_sni(&packet).expect("SNI should be parsed");
        assert_eq!(&packet[range], b"discord.com");
    }

    #[test]
    fn ignores_non_tls_and_truncated_packets() {
        assert_eq!(find_client_hello_sni(b"GET / HTTP/1.1\r\n"), None);
        let packet = build_client_hello("discord.com");
        assert_eq!(find_client_hello_sni(&packet[..10]), None);
    }

    #[test]
    fn fragments_inside_sni_without_losing_bytes() {
        let packet = build_client_hello("discord.com");
        let sni = find_client_hello_sni(&packet).expect("SNI should exist");
        let ranges = fragment_ranges(&packet, 3);
        assert!(ranges.len() >= 2);
        assert!(ranges.iter().any(|r| r.end > sni.start && r.end < sni.end));

        let reassembled: Vec<u8> = ranges
            .into_iter()
            .flat_map(|r| packet[r].to_vec())
            .collect();
        assert_eq!(reassembled, packet);
    }

    #[test]
    fn splits_tls_record_layer_preserving_payload() {
        let packet = build_client_hello("discord.com");
        let split = split_tls_record(&packet).expect("TLS record should split");
        assert_eq!(split.len(), packet.len() + 5);
        assert_eq!(split[0], TLS_RECORD_HANDSHAKE);

        let first_len = u16::from_be_bytes([split[3], split[4]]) as usize;
        let second_start = 5 + first_len;
        assert_eq!(split[second_start], TLS_RECORD_HANDSHAKE);
        let second_len =
            u16::from_be_bytes([split[second_start + 3], split[second_start + 4]]) as usize;

        let mut reassembled = Vec::new();
        reassembled.extend_from_slice(&split[5..second_start]);
        reassembled.extend_from_slice(&split[second_start + 5..second_start + 5 + second_len]);
        assert_eq!(reassembled, &packet[5..]);
    }

    #[test]
    fn domain_matcher_handles_exact_and_subdomains() {
        let matcher = DomainMatcher::new(false, vec!["discord.com".to_string()]);
        assert!(matcher.should_bypass("discord.com"));
        assert!(matcher.should_bypass("gateway.discord.com"));
        assert!(matcher.should_bypass("CDN.DISCORD.COM."));
        assert!(!matcher.should_bypass("notdiscord.com"));
        assert!(!matcher.should_bypass("example.com"));
    }

    #[test]
    fn every_method_keeps_the_hello_intact() {
        let hello = build_client_hello("gateway.discord.gg");
        for method in Method::ALL {
            let sent = method.parts(&hello).unwrap().concat();
            let mut payload = Vec::new();
            let mut rest = sent.as_slice();
            while !rest.is_empty() {
                assert_eq!(rest[..3], hello[..3], "{method:?}");
                let len = usize::from(u16::from_be_bytes([rest[3], rest[4]]));
                payload.extend_from_slice(&rest[RECORD_HEADER_LEN..RECORD_HEADER_LEN + len]);
                rest = &rest[RECORD_HEADER_LEN + len..];
            }
            assert_eq!(payload, hello[RECORD_HEADER_LEN..], "{method:?}");
        }
    }

    #[test]
    fn hides_the_name_from_every_single_part() {
        let name = b"gateway.discord.gg";
        let hello = build_client_hello("gateway.discord.gg");
        let shows_name = |part: &Vec<u8>| part.windows(name.len()).any(|window| window == name);
        for method in Method::ALL {
            let visible = method.parts(&hello).unwrap().iter().any(shows_name);
            let keeps_name = matches!(
                method,
                Method::Plain | Method::TinyFirstRecord | Method::TinyFirstPacket
            );
            assert_eq!(visible, keeps_name, "{method:?}");
        }
        assert!(Method::Records.parts(b"GET / HTTP/1.1\r\n\r\n").is_none());
        assert!(Method::Records.parts(&hello[..hello.len() - 1]).is_none());
    }

    #[test]
    fn disguises_only_the_host_header() {
        let mut request =
            b"POST /Host: HTTP/1.1\r\nX-Host: a\r\nHost: b.com\r\n\r\n\r\nHost: c".to_vec();
        disguise_host_header(&mut request);
        assert_eq!(
            request,
            b"POST /Host: HTTP/1.1\r\nX-Host: a\r\nhoSt: b.com\r\n\r\n\r\nHost: c"
        );
        let mut other = b"SSH-2.0-x\r\n".to_vec();
        disguise_host_header(&mut other);
        assert_eq!(other, b"SSH-2.0-x\r\n");
    }
}
