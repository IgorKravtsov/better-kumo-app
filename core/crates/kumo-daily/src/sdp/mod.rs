//! A small SDP model shaped like sdp-transform's objects (the representation mediasoup-client
//! works on), with a parser for the attributes mediasoup-client reads from libwebrtc's local
//! descriptions and a writer that emits lines in sdp-transform's grammar order, so the remote
//! descriptions we build are byte-identical to mediasoup-client's.

pub mod remote;
pub mod utils;

use crate::rtp::{ParamValue, Parameters};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Origin {
    pub username: String,
    pub session_id: String,
    pub session_version: u64,
    pub net_type: String,
    pub ip_ver: u8,
    pub address: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Fingerprint {
    pub kind: String,
    pub hash: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Group {
    pub kind: String,
    pub mids: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SessionDescription {
    pub version: u32,
    pub origin: Origin,
    pub name: String,
    pub timing: (u64, u64),
    pub extmap_allow_mixed: Option<String>,
    pub setup: Option<String>,
    pub icelite: Option<String>,
    pub fingerprint: Option<Fingerprint>,
    pub ice_options: Option<String>,
    pub msid_semantic: Option<(String, String)>,
    pub groups: Vec<Group>,
    pub media: Vec<MediaDescription>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Rtpmap {
    pub payload: u8,
    pub codec: String,
    pub rate: Option<u32>,
    pub encoding: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Fmtp {
    pub payload: u8,
    pub config: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct RtcpFb {
    /// A payload type, or `*`.
    pub payload: String,
    pub kind: String,
    pub subtype: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Extmap {
    pub value: u8,
    pub direction: Option<String>,
    pub encrypt_uri: Option<String>,
    pub uri: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Msid {
    pub id: String,
    pub appdata: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Candidate {
    pub foundation: String,
    pub component: u32,
    pub transport: String,
    pub priority: u32,
    pub ip: String,
    pub port: u16,
    pub kind: String,
    pub tcptype: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Ssrc {
    pub id: u32,
    pub attribute: String,
    pub value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SsrcGroup {
    pub semantics: String,
    pub ssrcs: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Rid {
    pub id: String,
    pub direction: String,
    pub params: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Simulcast {
    pub dir1: String,
    pub list1: String,
    pub dir2: Option<String>,
    pub list2: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct MediaDescription {
    pub kind: String,
    pub port: u16,
    pub protocol: String,
    pub payloads: String,
    pub connection: Option<(u8, String)>,
    pub rtp: Vec<Rtpmap>,
    pub fmtp: Vec<Fmtp>,
    pub rtcp_fb: Option<Vec<RtcpFb>>,
    pub ext: Option<Vec<Extmap>>,
    pub extmap_allow_mixed: Option<String>,
    pub setup: Option<String>,
    pub mid: Option<String>,
    pub msid: Option<Vec<Msid>>,
    pub direction: Option<String>,
    pub ice_ufrag: Option<String>,
    pub ice_pwd: Option<String>,
    pub fingerprint: Option<Fingerprint>,
    pub candidates: Option<Vec<Candidate>>,
    pub end_of_candidates: Option<String>,
    pub ice_options: Option<String>,
    pub ssrcs: Option<Vec<Ssrc>>,
    pub ssrc_groups: Option<Vec<SsrcGroup>>,
    pub rtcp_mux: Option<String>,
    pub rtcp_rsize: Option<String>,
    pub rids: Option<Vec<Rid>>,
    pub simulcast: Option<Simulcast>,
    pub simulcast_03: Option<String>,
    pub sctp_port: Option<u16>,
    pub max_message_size: Option<u32>,
}

/// sdp-transform's `parseParams`: `a=1;b=x` → `{a: 1, b: "x"}`, keys in order.
pub fn parse_params(config: &str) -> Parameters {
    let mut out = Parameters::new();
    for expr in split_params(config) {
        match expr.split_once('=') {
            Some((k, v)) if !v.is_empty() => {
                out.insert(k.to_string(), ParamValue::from_sdp(v));
            }
            _ if expr.len() > 1 => {
                out.insert(expr.to_string(), ParamValue::Str(String::new()));
            }
            _ => {}
        }
    }
    out
}

fn split_params(s: &str) -> Vec<&str> {
    // `str.split(/;\s?/)`
    let mut parts = Vec::new();
    let mut rest = s;
    while let Some(i) = rest.find(';') {
        parts.push(&rest[..i]);
        rest = &rest[i + 1..];
        if let Some(c) = rest.chars().next()
            && c.is_whitespace()
        {
            rest = &rest[c.len_utf8()..];
        }
    }
    parts.push(rest);
    parts
}

/// `key=value;key=value` in insertion order, as mediasoup-client builds fmtp configs.
pub fn write_params(params: &Parameters) -> String {
    params
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(";")
}

fn word(s: &str) -> (&str, &str) {
    match s.find(char::is_whitespace) {
        Some(i) => (&s[..i], s[i..].trim_start_matches(' ')),
        None => (s, ""),
    }
}

/// Parses the subset of SDP mediasoup-client reads from local descriptions.
pub fn parse(sdp: &str) -> SessionDescription {
    let mut session = SessionDescription::default();
    let mut media: Option<MediaDescription> = None;
    for line in sdp.lines() {
        let line = line.trim_end_matches('\r');
        let Some((kind, content)) = line.split_once('=') else {
            continue;
        };
        if kind.len() != 1 {
            continue;
        }
        match kind {
            "v" => session.version = content.parse().unwrap_or_default(),
            "o" => {
                let parts: Vec<&str> = content.split(' ').collect();
                if parts.len() >= 6 {
                    session.origin = Origin {
                        username: parts[0].into(),
                        session_id: parts[1].into(),
                        session_version: parts[2].parse().unwrap_or_default(),
                        net_type: parts[3].into(),
                        ip_ver: parts[4].trim_start_matches("IP").parse().unwrap_or(4),
                        address: parts[5].into(),
                    };
                }
            }
            "s" => session.name = content.into(),
            "t" => {
                let (a, b) = word(content);
                session.timing = (a.parse().unwrap_or_default(), b.parse().unwrap_or_default());
            }
            "m" => {
                if let Some(m) = media.take() {
                    session.media.push(m);
                }
                let mut it = content.splitn(4, ' ');
                media = Some(MediaDescription {
                    kind: it.next().unwrap_or_default().into(),
                    port: it.next().and_then(|p| p.parse().ok()).unwrap_or_default(),
                    protocol: it.next().unwrap_or_default().into(),
                    payloads: it.next().unwrap_or_default().into(),
                    ..Default::default()
                });
            }
            "c" => {
                if let Some(m) = media.as_mut()
                    && let Some(rest) = content.strip_prefix("IN IP")
                {
                    let (ver, ip) = word(rest);
                    m.connection = Some((ver.parse().unwrap_or(4), ip.into()));
                }
            }
            "a" => match media.as_mut() {
                Some(m) => parse_media_attribute(m, content),
                None => parse_session_attribute(&mut session, content),
            },
            _ => {}
        }
    }
    if let Some(m) = media.take() {
        session.media.push(m);
    }
    session
}

fn parse_session_attribute(s: &mut SessionDescription, a: &str) {
    if a == "extmap-allow-mixed" {
        s.extmap_allow_mixed = Some(a.into());
    } else if let Some(v) = a.strip_prefix("setup:") {
        s.setup = Some(v.into());
    } else if let Some(v) = a.strip_prefix("fingerprint:") {
        let (kind, hash) = word(v);
        s.fingerprint = Some(Fingerprint {
            kind: kind.into(),
            hash: hash.into(),
        });
    } else if a == "ice-lite" {
        s.icelite = Some(a.into());
    } else if let Some(v) = a.strip_prefix("ice-options:") {
        s.ice_options = Some(v.into());
    } else if let Some(v) = a.strip_prefix("group:") {
        let (kind, mids) = word(v);
        s.groups.push(Group {
            kind: kind.into(),
            mids: mids.into(),
        });
    } else if let Some(v) = a.strip_prefix("msid-semantic:") {
        let (sem, token) = word(v.trim_start());
        s.msid_semantic = Some((sem.into(), token.into()));
    }
}

fn parse_media_attribute(m: &mut MediaDescription, a: &str) {
    if let Some(v) = a.strip_prefix("rtpmap:") {
        let (pt, rest) = word(v);
        let mut parts = rest.split('/');
        m.rtp.push(Rtpmap {
            payload: pt.parse().unwrap_or_default(),
            codec: parts.next().unwrap_or_default().into(),
            rate: parts.next().and_then(|r| r.parse().ok()),
            encoding: parts.next().and_then(|e| e.parse().ok()),
        });
    } else if let Some(v) = a.strip_prefix("fmtp:") {
        let (pt, config) = word(v);
        m.fmtp.push(Fmtp {
            payload: pt.parse().unwrap_or_default(),
            config: config.into(),
        });
    } else if let Some(v) = a.strip_prefix("rtcp-fb:") {
        let (pt, rest) = word(v);
        let (kind, sub) = word(rest);
        if kind == "trr-int" {
            return;
        }
        m.rtcp_fb.get_or_insert_with(Vec::new).push(RtcpFb {
            payload: pt.into(),
            kind: kind.into(),
            subtype: (!sub.is_empty()).then(|| word(sub).0.to_string()),
        });
    } else if let Some(v) = a.strip_prefix("extmap:") {
        let (id, rest) = word(v);
        let (value, direction) = match id.split_once('/') {
            Some((v, d)) => (v, Some(d.to_string())),
            None => (id, None),
        };
        let (first, rest) = word(rest);
        let (encrypt_uri, uri) = if first == "urn:ietf:params:rtp-hdrext:encrypt" {
            (Some(first.to_string()), word(rest).0)
        } else {
            (None, first)
        };
        m.ext.get_or_insert_with(Vec::new).push(Extmap {
            value: value.parse().unwrap_or_default(),
            direction,
            encrypt_uri,
            uri: uri.into(),
        });
    } else if a == "extmap-allow-mixed" {
        m.extmap_allow_mixed = Some(a.into());
    } else if let Some(v) = a.strip_prefix("setup:") {
        m.setup = Some(v.into());
    } else if let Some(v) = a.strip_prefix("mid:") {
        m.mid = Some(word(v).0.into());
    } else if let Some(v) = a.strip_prefix("msid:") {
        let (id, appdata) = word(v);
        m.msid.get_or_insert_with(Vec::new).push(Msid {
            id: id.into(),
            appdata: appdata.into(),
        });
    } else if matches!(a, "sendrecv" | "recvonly" | "sendonly" | "inactive") {
        m.direction = Some(a.into());
    } else if let Some(v) = a.strip_prefix("ice-ufrag:") {
        m.ice_ufrag = Some(v.into());
    } else if let Some(v) = a.strip_prefix("ice-pwd:") {
        m.ice_pwd = Some(v.into());
    } else if let Some(v) = a.strip_prefix("fingerprint:") {
        let (kind, hash) = word(v);
        m.fingerprint = Some(Fingerprint {
            kind: kind.into(),
            hash: hash.into(),
        });
    } else if let Some(v) = a.strip_prefix("ssrc-group:") {
        let (semantics, ssrcs) = word(v);
        m.ssrc_groups.get_or_insert_with(Vec::new).push(SsrcGroup {
            semantics: semantics.into(),
            ssrcs: ssrcs.into(),
        });
    } else if let Some(v) = a.strip_prefix("ssrc:") {
        let (id, rest) = word(v);
        let (attribute, value) = match rest.split_once(':') {
            Some((attr, value)) => (attr.to_string(), Some(value.to_string())),
            None => (rest.to_string(), None),
        };
        m.ssrcs.get_or_insert_with(Vec::new).push(Ssrc {
            id: id.parse().unwrap_or_default(),
            attribute,
            value,
        });
    } else if a == "rtcp-mux" {
        m.rtcp_mux = Some(a.into());
    } else if a == "rtcp-rsize" {
        m.rtcp_rsize = Some(a.into());
    } else if let Some(v) = a.strip_prefix("rid:") {
        let (id, rest) = word(v);
        let (direction, params) = word(rest);
        m.rids.get_or_insert_with(Vec::new).push(Rid {
            id: id.into(),
            direction: direction.into(),
            params: (!params.is_empty()).then(|| params.to_string()),
        });
    } else if let Some(v) = a.strip_prefix("simulcast:") {
        if v.starts_with(char::is_whitespace) {
            m.simulcast_03 = Some(v.trim_start().into());
        } else {
            let parts: Vec<&str> = v.split_whitespace().collect();
            m.simulcast = Some(Simulcast {
                dir1: parts.first().copied().unwrap_or_default().into(),
                list1: parts.get(1).copied().unwrap_or_default().into(),
                dir2: parts.get(2).map(|s| s.to_string()),
                list2: parts.get(3).map(|s| s.to_string()),
            });
        }
    } else if let Some(v) = a.strip_prefix("sctp-port:") {
        m.sctp_port = v.parse().ok();
    } else if let Some(v) = a.strip_prefix("max-message-size:") {
        m.max_message_size = v.parse().ok();
    }
}

/// Writes a description in sdp-transform's order (v o s t, session `a=` lines, then each
/// m-section's `c=` and `a=` lines in grammar order).
pub fn write(s: &SessionDescription) -> String {
    let mut out: Vec<String> = Vec::new();
    out.push(format!("v={}", s.version));
    let o = &s.origin;
    out.push(format!(
        "o={} {} {} {} IP{} {}",
        o.username, o.session_id, o.session_version, o.net_type, o.ip_ver, o.address
    ));
    out.push(format!("s={}", s.name));
    out.push(format!("t={} {}", s.timing.0, s.timing.1));
    if let Some(v) = &s.extmap_allow_mixed {
        out.push(format!("a={v}"));
    }
    if let Some(v) = &s.setup {
        out.push(format!("a=setup:{v}"));
    }
    if let Some(v) = &s.icelite {
        out.push(format!("a={v}"));
    }
    if let Some(f) = &s.fingerprint {
        out.push(format!("a=fingerprint:{} {}", f.kind, f.hash));
    }
    if let Some(v) = &s.ice_options {
        out.push(format!("a=ice-options:{v}"));
    }
    if let Some((sem, token)) = &s.msid_semantic {
        out.push(format!("a=msid-semantic: {sem} {token}"));
    }
    for g in &s.groups {
        out.push(format!("a=group:{} {}", g.kind, g.mids));
    }
    for m in &s.media {
        write_media(m, &mut out);
    }
    let mut sdp = out.join("\r\n");
    sdp.push_str("\r\n");
    sdp
}

fn write_media(m: &MediaDescription, out: &mut Vec<String>) {
    out.push(format!(
        "m={} {} {} {}",
        m.kind, m.port, m.protocol, m.payloads
    ));
    if let Some((ver, ip)) = &m.connection {
        out.push(format!("c=IN IP{ver} {ip}"));
    }
    for r in &m.rtp {
        out.push(match (r.rate, r.encoding) {
            (Some(rate), Some(enc)) => format!("a=rtpmap:{} {}/{rate}/{enc}", r.payload, r.codec),
            (Some(rate), None) => format!("a=rtpmap:{} {}/{rate}", r.payload, r.codec),
            _ => format!("a=rtpmap:{} {}", r.payload, r.codec),
        });
    }
    for f in &m.fmtp {
        out.push(format!("a=fmtp:{} {}", f.payload, f.config));
    }
    for fb in m.rtcp_fb.iter().flatten() {
        out.push(match &fb.subtype {
            Some(sub) => format!("a=rtcp-fb:{} {} {sub}", fb.payload, fb.kind),
            None => format!("a=rtcp-fb:{} {}", fb.payload, fb.kind),
        });
    }
    for e in m.ext.iter().flatten() {
        let mut line = format!("a=extmap:{}", e.value);
        if let Some(d) = &e.direction {
            line.push_str(&format!("/{d}"));
        }
        if let Some(enc) = &e.encrypt_uri {
            line.push_str(&format!(" {enc}"));
        }
        line.push_str(&format!(" {}", e.uri));
        out.push(line);
    }
    if let Some(v) = &m.extmap_allow_mixed {
        out.push(format!("a={v}"));
    }
    if let Some(v) = &m.setup {
        out.push(format!("a=setup:{v}"));
    }
    if let Some(v) = &m.mid {
        out.push(format!("a=mid:{v}"));
    }
    for ms in m.msid.iter().flatten() {
        out.push(format!("a=msid:{} {}", ms.id, ms.appdata));
    }
    if let Some(v) = &m.direction {
        out.push(format!("a={v}"));
    }
    if let Some(v) = &m.ice_ufrag {
        out.push(format!("a=ice-ufrag:{v}"));
    }
    if let Some(v) = &m.ice_pwd {
        out.push(format!("a=ice-pwd:{v}"));
    }
    if let Some(f) = &m.fingerprint {
        out.push(format!("a=fingerprint:{} {}", f.kind, f.hash));
    }
    for c in m.candidates.iter().flatten() {
        let mut line = format!(
            "a=candidate:{} {} {} {} {} {} typ {}",
            c.foundation, c.component, c.transport, c.priority, c.ip, c.port, c.kind
        );
        if let Some(t) = &c.tcptype {
            line.push_str(&format!(" tcptype {t}"));
        }
        out.push(line);
    }
    if let Some(v) = &m.end_of_candidates {
        out.push(format!("a={v}"));
    }
    if let Some(v) = &m.ice_options {
        out.push(format!("a=ice-options:{v}"));
    }
    for s in m.ssrcs.iter().flatten() {
        out.push(match &s.value {
            Some(v) => format!("a=ssrc:{} {}:{v}", s.id, s.attribute),
            None => format!("a=ssrc:{} {}", s.id, s.attribute),
        });
    }
    for g in m.ssrc_groups.iter().flatten() {
        out.push(format!("a=ssrc-group:{} {}", g.semantics, g.ssrcs));
    }
    if let Some(v) = &m.rtcp_mux {
        out.push(format!("a={v}"));
    }
    if let Some(v) = &m.rtcp_rsize {
        out.push(format!("a={v}"));
    }
    for r in m.rids.iter().flatten() {
        out.push(match &r.params {
            Some(p) => format!("a=rid:{} {} {p}", r.id, r.direction),
            None => format!("a=rid:{} {}", r.id, r.direction),
        });
    }
    if let Some(s) = &m.simulcast {
        let mut line = format!("a=simulcast:{} {}", s.dir1, s.list1);
        if let (Some(d), Some(l)) = (&s.dir2, &s.list2) {
            line.push_str(&format!(" {d} {l}"));
        }
        out.push(line);
    }
    if let Some(v) = &m.simulcast_03 {
        out.push(format!("a=simulcast: {v}"));
    }
    if let Some(v) = m.sctp_port {
        out.push(format!("a=sctp-port:{v}"));
    }
    if let Some(v) = m.max_message_size {
        out.push(format!("a=max-message-size:{v}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params_round_trip_in_order() {
        let p = parse_params("minptime=10;useinbandfec=1; profile-level-id=42e01f;x;yz");
        assert_eq!(
            write_params(&p),
            "minptime=10;useinbandfec=1;profile-level-id=42e01f;yz="
        );
        assert_eq!(p.get("useinbandfec"), Some(&ParamValue::Int(1)));
    }
}
