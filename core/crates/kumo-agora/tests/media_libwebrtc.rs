//! libwebrtc itself must accept every description the audience client synthesises: our
//! recvonly offer with the gateway's template answer, then the gateway's offers as presenters
//! publish, unpublish and sections get recycled (also across kinds, as Chrome does). Nothing
//! connects: the gateway's candidate is a local port nobody listens on.
#![cfg(feature = "media")]

use kumo_agora::caps::audience_capabilities;
use kumo_agora::sdp::{
    Kind, RemoteSdp, RemoteTransport, SsrcSpec, local_opus_stereo, local_transport,
};
use kumo_daily::call::MediaEngine;
use kumo_daily::media::{WebRtcEngine, track_kind};
use kumo_daily::room::IceConfig;
use kumo_daily::rtp::MediaKind;
use kumo_daily::transport::{PeerConnection, SdpType};
use serde_json::json;

async fn renegotiate(pc: &impl PeerConnection, remote: &RemoteSdp, audio_mid: Option<&str>) {
    pc.set_remote_description(SdpType::Offer, remote.to_sdp())
        .await
        .unwrap_or_else(|e| panic!("remote offer refused: {e}\n{}", remote.to_sdp()));
    let mut answer = pc.create_answer().await.unwrap();
    if let Some(mid) = audio_mid {
        answer = local_opus_stereo(&answer, Some(mid));
        let fmtp = answer
            .lines()
            .find(|l| l.starts_with("a=fmtp:111 "))
            .unwrap_or_default();
        assert!(
            fmtp.contains(";stereo=1") && fmtp.contains("sprop-stereo=1"),
            "{answer}"
        );
        assert_eq!(fmtp.matches("sprop-stereo").count(), 1, "{fmtp}");
    }
    pc.set_local_description(SdpType::Answer, answer)
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn libwebrtc_accepts_the_gateway_descriptions() {
    let engine = WebRtcEngine::new(tokio::runtime::Handle::current());
    let pc = engine
        .create_peer_connection(&IceConfig {
            ice_servers: vec![],
            ice_transport_policy: None,
            exp: None,
        })
        .unwrap();
    pc.add_recv_transceiver(MediaKind::Video).unwrap();
    pc.add_recv_transceiver(MediaKind::Audio).unwrap();
    let offer = pc.create_offer().await.unwrap();
    assert_eq!(offer.matches("a=recvonly").count(), 2, "{offer}");
    let transport = local_transport(&offer).unwrap();
    assert_eq!(
        transport["dtlsParameters"]["fingerprints"][0]["hashFunction"],
        "sha-256"
    );

    let caps = audience_capabilities(&offer).unwrap();
    let both = caps.sendrecv.clone().unwrap();
    let names: Vec<String> = both.video_codecs.iter().map(|c| c.name()).collect();
    println!("video codecs: {names:?}");
    assert!(names.contains(&"vp8".to_string()) && !names.contains(&"rtx".to_string()));
    assert!(both.audio_codecs.iter().any(|c| c.name() == "opus"));

    // A gateway that echoes our shared capabilities, as the real one is expected to.
    let fingerprint = vec!["AB"; 32].join(":");
    let ortc = json!({
        "iceParameters": {"iceUfrag": "gwufrag1", "icePwd": "gatewaypassword0123456789", "candidates": []},
        "dtlsParameters": {"fingerprints": [{"algorithm": "sha-256", "fingerprint": fingerprint}], "role": "server"},
        "rtpCapabilities": {"sendrecv": serde_json::to_value(&both).unwrap()},
        "cname": "gateway"
    });
    let t = RemoteTransport::from_ortc(&ortc, Some(("127.0.0.1", 9, None))).unwrap();
    let mut remote = RemoteSdp::new(t, &caps.merged().unwrap());

    pc.set_local_description(SdpType::Offer, local_opus_stereo(&offer, None))
        .await
        .unwrap();
    pc.set_remote_description(SdpType::Answer, remote.to_sdp())
        .await
        .unwrap_or_else(|e| panic!("template answer refused: {e}\n{}", remote.to_sdp()));

    let one = |ssrc| [SsrcSpec { ssrc, rtx: None }];
    // A camera presenter: video in mid 0, audio in mid 1.
    assert_eq!(remote.send(Kind::Video, &one(1001), "99", None), "0");
    renegotiate(&pc, &remote, None).await;
    assert_eq!(remote.send(Kind::Audio, &one(2001), "99", None), "1");
    renegotiate(&pc, &remote, Some("1")).await;
    assert_eq!(
        pc.remote_track("0").as_ref().map(track_kind),
        Some(MediaKind::Video)
    );
    assert_eq!(
        pc.remote_track("1").as_ref().map(track_kind),
        Some(MediaKind::Audio)
    );
    // A second presenter's video: a new section.
    assert_eq!(remote.send(Kind::Video, &one(1002), "100", None), "2");
    renegotiate(&pc, &remote, None).await;
    assert!(pc.remote_track("2").is_some());
    engine.remote_track_added(
        "agora:camera:100",
        "cam-video",
        pc.remote_track("2").unwrap(),
    );

    // Both unpublish their extra tracks: the sections close.
    remote.stop_sending(&["1".into(), "2".into()]);
    renegotiate(&pc, &remote, None).await;
    engine.remote_track_removed("agora:camera:100", "cam-video");
    // New tracks recycle the closed sections, the video one in the audio's old place.
    assert_eq!(remote.send(Kind::Video, &one(1003), "101", None), "3");
    renegotiate(&pc, &remote, None).await;
    assert_eq!(remote.send(Kind::Audio, &one(2003), "101", None), "4");
    renegotiate(&pc, &remote, Some("4")).await;
    assert_eq!(
        pc.remote_track("3").as_ref().map(track_kind),
        Some(MediaKind::Video)
    );
    assert_eq!(
        pc.remote_track("4").as_ref().map(track_kind),
        Some(MediaKind::Audio)
    );
    // And mid 0 losing its SSRC keeps it open.
    remote.stop_sending(&["0".into()]);
    renegotiate(&pc, &remote, None).await;
    pc.close();
}
