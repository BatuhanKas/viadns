use std::ops::Range;

use tokio::io::{AsyncWrite, AsyncWriteExt};

const TLS_RECORD_HANDSHAKE: u8 = 0x16;
const TLS_HANDSHAKE_CLIENT_HELLO: u8 = 0x01;
const TLS_EXT_SERVER_NAME: u16 = 0x0000;
const TLS_SNI_HOST_NAME: u8 = 0x00;

/// Extracts the byte range of the first SNI hostname inside a TLS ClientHello record.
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

    // Skip session ID.
    let session_id_len = buf[pos] as usize;
    pos = pos.checked_add(1 + session_id_len)?;
    if pos + 2 > record_end {
        return None;
    }

    // Skip cipher suites.
    let cipher_suites_len = u16::from_be_bytes([buf[pos], buf[pos + 1]]) as usize;
    pos = pos.checked_add(2 + cipher_suites_len)?;
    if pos >= record_end {
        return None;
    }

    // Skip compression methods.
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

/// Computes split offsets that break the ClientHello inside its SNI hostname when present.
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

    // Fallback: split the TLS record header/body into small leading chunks.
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
    let sni = find_client_hello_sni(buf)?;
    if buf.len() < 5 || buf[0] != TLS_RECORD_HANDSHAKE {
        return None;
    }

    let declared_len = u16::from_be_bytes([buf[3], buf[4]]) as usize;
    let payload_end = 5usize.checked_add(declared_len)?;
    if payload_end > buf.len() {
        return None;
    }

    let split_at = sni.start + (sni.len() / 2).max(1);
    let first_payload = &buf[5..split_at];
    let second_payload = &buf[split_at..payload_end];
    if first_payload.is_empty() || second_payload.is_empty() {
        return None;
    }

    let mut out = Vec::with_capacity(buf.len() + 5);
    out.extend_from_slice(&buf[0..3]);
    out.extend_from_slice(&(first_payload.len() as u16).to_be_bytes());
    out.extend_from_slice(first_payload);

    out.extend_from_slice(&buf[0..3]);
    out.extend_from_slice(&(second_payload.len() as u16).to_be_bytes());
    out.extend_from_slice(second_payload);

    // Preserve any trailing bytes that arrived in the same read.
    out.extend_from_slice(&buf[payload_end..]);
    Some(out)
}

/// Writes a TLS ClientHello in separate TCP writes/flushes to evade naive SNI DPI.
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
mod tests {
    use super::*;

    fn build_client_hello(sni: &str) -> Vec<u8> {
        let name = sni.as_bytes();
        let sni_entry_len = 1 + 2 + name.len();
        let sni_ext_data_len = 2 + sni_entry_len;
        let exts_len = 4 + sni_ext_data_len;

        let mut body = Vec::new();
        body.extend_from_slice(&[0x03, 0x03]); // TLS 1.2 legacy version
        body.extend_from_slice(&[0u8; 32]); // random
        body.push(0); // session ID len
        body.extend_from_slice(&[0x00, 0x02, 0x13, 0x01]); // cipher suite
        body.extend_from_slice(&[0x01, 0x00]); // compression method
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
}
