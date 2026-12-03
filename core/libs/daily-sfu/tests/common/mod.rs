//! A scripted PeerConnection: offers and answers come from queues (the last one repeats),
//! mids are assigned like a browser would, remote descriptions are recorded.
#![allow(dead_code)]

use std::collections::VecDeque;
use std::sync::Mutex;

use webrtc_engine::sdp;
use webrtc_engine::{Direction, PeerConnection, Result, RtpEncodingParameters, SdpType};

pub fn data(name: &str) -> serde_json::Value {
    let path = format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[derive(Default)]
pub struct Script {
    pub offers: VecDeque<String>,
    pub answers: VecDeque<String>,
    pub remote: Vec<String>,
    pub local: Option<String>,
    pub transceivers: Vec<Option<String>>,
    /// Packets per stats read: every read adds 100 received and this many lost.
    pub loss_per_read: Option<i64>,
    pub reads: u64,
    /// Where `remove_sender` is noted, if anywhere.
    pub log: Option<std::sync::Arc<Mutex<Vec<String>>>>,
    /// Answers the last remote offer in kind, whatever it holds (receiving video too).
    pub echo_answers: bool,
}

#[derive(Default)]
pub struct FakePc(pub Mutex<Script>);

impl PeerConnection for FakePc {
    type Track = ();
    type RemoteTrack = String;

    fn add_send_transceiver(
        &self,
        _: &(),
        _: &str,
        _: Option<&[RtpEncodingParameters]>,
    ) -> Result<usize> {
        let mut s = self.0.lock().unwrap();
        s.transceivers.push(None);
        Ok(s.transceivers.len() - 1)
    }
    async fn create_offer(&self) -> Result<String> {
        let mut s = self.0.lock().unwrap();
        let next = if s.offers.len() > 1 {
            s.offers.pop_front()
        } else {
            s.offers.front().cloned()
        };
        Ok(next.expect("scripted offer"))
    }
    async fn create_answer(&self) -> Result<String> {
        let mut s = self.0.lock().unwrap();
        if s.echo_answers
            && let Some(offer) = s.remote.last()
        {
            return Ok(offer.replace("a=sendonly", "a=recvonly"));
        }
        let next = if s.answers.len() > 1 {
            s.answers.pop_front()
        } else {
            s.answers.front().cloned()
        };
        Ok(next.expect("scripted answer"))
    }
    async fn set_local_description(&self, kind: SdpType, sdp: String) -> Result<()> {
        let mut s = self.0.lock().unwrap();
        if kind == SdpType::Offer {
            let mids: Vec<String> = sdp::parse(&sdp)
                .media
                .iter()
                .filter_map(|m| m.mid.clone())
                .collect();
            for (i, t) in s.transceivers.iter_mut().enumerate() {
                if t.is_none() {
                    *t = mids.get(i).cloned();
                }
            }
        }
        s.local = Some(sdp);
        Ok(())
    }
    async fn set_remote_description(&self, kind: SdpType, sdp: String) -> Result<()> {
        let mut s = self.0.lock().unwrap();
        if kind == SdpType::Offer {
            for m in sdp::parse(&sdp).media {
                if !s.transceivers.contains(&m.mid) {
                    s.transceivers.push(m.mid);
                }
            }
        }
        s.remote.push(sdp);
        Ok(())
    }
    fn local_description(&self) -> Option<String> {
        self.0.lock().unwrap().local.clone()
    }
    fn transceiver_mid(&self, index: usize) -> Option<String> {
        self.0
            .lock()
            .unwrap()
            .transceivers
            .get(index)
            .cloned()
            .flatten()
    }
    fn remote_track(&self, mid: &str) -> Option<String> {
        Some(format!("track-{mid}"))
    }
    fn set_direction(&self, _: &str, _: Direction) -> Result<()> {
        Ok(())
    }
    fn remove_sender(&self, mid: &str) -> Result<()> {
        if let Some(log) = &self.0.lock().unwrap().log {
            log.lock().unwrap().push(format!("remove sender {mid}"));
        }
        Ok(())
    }
    fn stop_transceiver(&self, _: &str) -> Result<()> {
        Ok(())
    }
    fn close(&self) {}
    async fn packet_counts(&self) -> Option<webrtc_engine::PacketCounts> {
        let mut s = self.0.lock().unwrap();
        let loss = s.loss_per_read?;
        s.reads += 1;
        Some(webrtc_engine::PacketCounts {
            received: 100 * s.reads,
            lost: loss * s.reads as i64,
            ..Default::default()
        })
    }
}

/// Three simulcast layers (low→high), as a room's simulcast settings give them; the same as
/// `cameraEncodings` in `data/mediasoup-inputs.json`.
pub fn simulcast_layers() -> Vec<RtpEncodingParameters> {
    [
        (90_000, 3.0, 15.0),
        (340_000, 2.0, 24.0),
        (680_000, 1.0, 30.0),
    ]
    .into_iter()
    .map(|(bitrate, down, fps)| RtpEncodingParameters {
        max_bitrate: Some(bitrate),
        scale_resolution_down_by: Some(down),
        max_framerate: Some(fps),
        ..Default::default()
    })
    .collect()
}
