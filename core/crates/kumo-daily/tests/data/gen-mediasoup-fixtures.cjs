// Records what mediasoup-client 3.21.0 (the version inside daily-js 0.92.2's call machine)
// produces for the inputs in mediasoup-inputs.json, driving its real Device, Transport and
// Chrome111 handler against a scripted RTCPeerConnection. The Rust port is tested against the
// output (mediasoup-expected.json).
//
//   mkdir /tmp/ms && cd /tmp/ms && npm i mediasoup-client@3.21.0
//   node gen-mediasoup-fixtures.cjs /tmp/ms/node_modules > mediasoup-expected.json
const path = require('path');
const fs = require('fs');
const modules = process.argv[2];
const req = (m) => require(path.join(modules, m));
const input = JSON.parse(fs.readFileSync(path.join(__dirname, 'mediasoup-inputs.json'), 'utf8'));

const offers = [];
const answers = [];
const remoteSdps = [];
let nextTrack = 0;

class FakeMediaStream { constructor() { this.id = 'stream-0'; } }
class FakePc {
  constructor() { this.transceivers = []; this.localDescription = null; this.connectionState = 'new'; }
  addEventListener() {}
  removeEventListener() {}
  close() {}
  getConfiguration() { return {}; }
  setConfiguration() {}
  getTransceivers() { return this.transceivers; }
  addTransceiver(trackOrKind, init) {
    const t = { mid: null, direction: init.direction, sender: { track: typeof trackOrKind === 'string' ? null : trackOrKind, replaceTrack: async () => {}, getParameters: () => ({ encodings: [] }), setParameters: async () => {} }, receiver: { track: null }, stop() {} };
    this.transceivers.push(t);
    return t;
  }
  async createOffer() { return { type: 'offer', sdp: offers.shift() }; }
  async createAnswer() { return { type: 'answer', sdp: answers.shift() }; }
  async setLocalDescription(desc) {
    this.localDescription = desc;
    if (desc.type === 'offer') {
      const mids = [...desc.sdp.matchAll(/a=mid:(\S+)/g)].map((m) => m[1]);
      this.transceivers.forEach((t, i) => { if (t.mid === null) t.mid = mids[i]; });
    }
  }
  async setRemoteDescription(desc) {
    remoteSdps.push(desc.sdp);
    if (desc.type === 'offer') {
      const sections = desc.sdp.split('\r\nm=').slice(1);
      for (const s of sections) {
        const mid = /a=mid:(\S+)/.exec(s)[1];
        const kind = s.split(' ')[0];
        if (!this.transceivers.find((t) => t.mid === mid)) {
          this.transceivers.push({ mid, direction: 'recvonly', receiver: { track: { id: `recv-${nextTrack++}`, kind, enabled: true, readyState: 'live', addEventListener() {}, removeEventListener() {}, stop() {} } }, stop() {} });
        }
      }
    }
  }
}
global.RTCPeerConnection = FakePc;
global.MediaStream = FakeMediaStream;

const { Device } = req('mediasoup-client/lib/Device.js');
const { Chrome111 } = req('mediasoup-client/lib/handlers/Chrome111.js');

const track = (kind, id) => ({ kind, id, readyState: 'live', enabled: true, addEventListener() {}, removeEventListener() {}, stop() {}, clone() { return this; } });

(async () => {
  const out = {};
  const device = new Device({ handlerFactory: Chrome111.createFactory() });
  offers.push(input.nativeOffer.replace(/a=sendonly/g, 'a=recvonly'), input.nativeOffer);
  await device.load({ routerRtpCapabilities: input.routerRtpCapabilities });
  out.recvRtpCapabilities = device.rtpCapabilities;
  out.sendRtpCapabilities = device.sendRtpCapabilities;
  out.canProduceAudio = device.canProduce('audio');
  out.canProduceVideo = device.canProduce('video');

  // Send transport: microphone then camera.
  const sendTransport = device.createSendTransport(input.transport);
  out.sendConnect = [];
  out.produced = [];
  sendTransport.on('connect', ({ dtlsParameters }, cb) => { out.sendConnect.push(dtlsParameters); cb(); });
  sendTransport.on('produce', ({ kind, rtpParameters, appData }, cb) => { out.produced.push({ kind, rtpParameters, appData }); cb({ id: `producer-${kind}` }); });
  offers.push(input.sendOfferAudio);
  await sendTransport.produce({ track: track('audio', 'track-mic'), codecOptions: input.audioCodecOptions, appData: { mediaTag: 'cam-audio' }, stopTracks: false });
  offers.push(input.sendOfferVideo);
  await sendTransport.produce({ track: track('video', 'track-cam'), codecOptions: input.videoCodecOptions, appData: { mediaTag: 'cam-video' }, stopTracks: false, zeroRtpOnPause: true });
  out.sendRemoteSdps = remoteSdps.splice(0);
  // A simulcast camera with Kumospace's three layers (its `daily_simulcast` defaults), as
  // daily-js hands them to produce().
  offers.push(input.sendOfferVideoSimulcast);
  await sendTransport.produce({ track: track('video', 'track-cam-simulcast'), encodings: JSON.parse(JSON.stringify(input.cameraEncodings)), codecOptions: input.videoCodecOptions, appData: { mediaTag: 'cam-video' }, stopTracks: false, zeroRtpOnPause: true });
  out.sendRemoteSdpsSimulcast = remoteSdps.splice(0);

  // Recv transport: an audio consumer, then a video consumer (which adds the probator).
  const recvTransport = device.createRecvTransport(input.transport);
  out.recvConnect = [];
  recvTransport.on('connect', ({ dtlsParameters }, cb) => { out.recvConnect.push(dtlsParameters); cb(); });
  answers.push(...input.recvAnswers);
  const ca = await recvTransport.consume({ ...input.consumerAudio, appData: { peerId: 'peer-a', mediaTag: 'cam-audio' } });
  const cv = await recvTransport.consume({ ...input.consumerVideo, appData: { peerId: 'peer-a', mediaTag: 'cam-video' } });
  await new Promise((r) => setTimeout(r, 50));
  out.consumerLocalIds = [ca.localId, cv.localId];
  out.recvRemoteSdps = remoteSdps.splice(0);
  out.recvLocalAnswers = recvTransport._handler._pc.localDescription ? [recvTransport._handler._pc.localDescription.sdp] : [];
  // Pause, then close the audio consumer.
  answers.push(input.recvAnswers[2], input.recvAnswers[2]);
  ca.pause();
  await new Promise((r) => setTimeout(r, 50));
  ca.close();
  await new Promise((r) => setTimeout(r, 50));
  out.recvRemoteSdpsAfterPauseClose = remoteSdps.splice(0);
  process.stdout.write(JSON.stringify(out, null, 1) + '\n');
})().catch((e) => { console.error(e); process.exit(1); });
