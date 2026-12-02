//! Firmware update over the pad's own connection (`OtaBegin`, `OtaChunk`,
//! `OtaEnd` in `protocol/opad.proto`).
//!
//! The pad writes the image to the app slot it is not running while it stays
//! a keyboard and plays its update animation, checks it, and restarts into it
//! on trial, exactly as after [`crate::flash::plan_app_update`]: the bootloader
//! rolls back unless the new image configures USB. Only for a pad whose
//! HelloAck says `ota_chunk_max`; any other is flashed through the ROM
//! bootloader ([`crate::flash`]).

use std::time::Duration;

use opad_protocol::proto::{self, host_to_device::Payload, OtaStage};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::sync::broadcast;

use crate::{DeviceError, DeviceEvent, DeviceManager};

/// `OtaBegin`: the pad erases the image's room first, a few seconds for 1 MB
const BEGIN_TIMEOUT: Duration = Duration::from_secs(30);
/// Pieces sent before the first of them is answered: the pad works on one
/// while the next is on its way, instead of waiting for each round trip
const IN_FLIGHT: usize = 2;
/// No answer to a piece for this long: it was lost on the way, so it is sent
/// again. A piece takes well under a second, with a 64 KB erase in front of it.
const RESEND_AFTER: Duration = Duration::from_secs(3);
/// Times in a row a piece may go again before the update is given up
const MAX_RETRIES: u32 = 5;
/// `OtaEnd`: the pad reads the whole image back to check it
const END_TIMEOUT: Duration = Duration::from_secs(30);
/// The biggest piece one frame carries, with room for the rest of the
/// message: a larger `ota_chunk_max` from the pad would not encode
pub const MAX_OTA_CHUNK: usize = opad_protocol::MAX_PAYLOAD_BYTES - 32;

/// What the update needs from the pad's connection: [`DeviceManager`], or a
/// test's stand-in
pub trait OtaLink {
    /// `HelloAck.ota_chunk_max` of the connected pad; 0 without one or
    /// without the feature
    fn ota_chunk_max(&self) -> u32;
    fn subscribe(&self) -> broadcast::Receiver<DeviceEvent>;
    fn send_ota(&self, payload: Payload) -> Result<(), DeviceError>;
}

impl OtaLink for DeviceManager {
    fn ota_chunk_max(&self) -> u32 {
        DeviceManager::ota_chunk_max(self)
    }
    fn subscribe(&self) -> broadcast::Receiver<DeviceEvent> {
        DeviceManager::subscribe(self)
    }
    fn send_ota(&self, payload: Payload) -> Result<(), DeviceError> {
        DeviceManager::send_ota(self, payload)
    }
}

#[derive(Debug, Error)]
pub enum OtaError {
    #[error("The pad does not take firmware over USB; flash it through the ROM bootloader")]
    Unsupported,
    #[error("The pad refused the update: {0}")]
    Refused(String),
    #[error("The pad stopped answering during the update ({0})")]
    NoAnswer(&'static str),
    #[error("The pad went away during the update")]
    Disconnected,
    #[error(transparent)]
    Device(#[from] DeviceError),
}

/// What [`update_over_usb`] reports as it goes: bytes written, of all of them
pub type Progress<'a> = &'a (dyn Fn(usize, usize) + Sync);

/// Send `image` to the connected pad and have it restart into it. On `Ok`
/// the pad has verified the image and is restarting; the caller waits for it
/// to come back and checks what it runs. On `Err` the pad keeps running the
/// image it had (it gave up, or was told to).
pub async fn update_over_usb<L: OtaLink + ?Sized>(
    dm: &L,
    image: &[u8],
    progress: Progress<'_>,
) -> Result<(), OtaError> {
    let chunk = (dm.ota_chunk_max() as usize).min(MAX_OTA_CHUNK);
    if chunk == 0 {
        return Err(OtaError::Unsupported);
    }
    let mut events = dm.subscribe();
    let result = run(dm, &mut events, image, chunk, progress).await;
    if result.is_err() {
        // A pad still in the middle of it would otherwise wait 10 s to give up
        let _ = dm.send_ota(Payload::OtaAbort(true));
    }
    result
}

async fn run<L: OtaLink + ?Sized>(
    dm: &L,
    events: &mut broadcast::Receiver<DeviceEvent>,
    image: &[u8],
    chunk: usize,
    progress: Progress<'_>,
) -> Result<(), OtaError> {
    let sha256 = Sha256::digest(image).to_vec();
    send(
        dm,
        Payload::OtaBegin(proto::OtaBegin {
            image_size: image.len() as u32,
            sha256,
        }),
    )
    .await?;
    expect(events, OtaStage::Ready, None, BEGIN_TIMEOUT, "start").await?;

    // The pad answers each piece, in order, with what it has written so far.
    // A piece lost on the way (a frame that failed its CRC) makes it answer
    // the next one with RESEND, or, with every piece in flight lost, nothing:
    // either way the pieces go again from what it has.
    let total = image.len() as u32;
    let mut acked: u32 = 0;
    let mut next: u32 = 0;
    let mut in_flight = 0;
    let mut retries = 0;
    progress(0, image.len());
    while acked < total {
        while in_flight < IN_FLIGHT && next < total {
            let end = (next as usize + chunk).min(image.len());
            send(
                dm,
                Payload::OtaChunk(proto::OtaChunk {
                    offset: next,
                    data: image[next as usize..end].to_vec(),
                }),
            )
            .await?;
            next = end as u32;
            in_flight += 1;
        }
        match next_status(events, RESEND_AFTER).await? {
            Some(st) if st.stage == OtaStage::Written as i32 => {
                if st.written > acked {
                    acked = st.written;
                    retries = 0;
                    progress(acked as usize, image.len());
                }
                // Counted from what is written rather than one per answer,
                // so a lost answer does not shrink the window for good
                in_flight = (next.saturating_sub(acked) as usize).div_ceil(chunk);
            }
            Some(st) if st.stage == OtaStage::Resend as i32 => {
                acked = acked.max(st.written);
                next = st.written;
                in_flight = 0;
                retries += 1;
            }
            Some(st) if st.stage == OtaStage::Error as i32 => {
                return Err(OtaError::Refused(st.message));
            }
            Some(_) => {}
            None => {
                next = acked;
                in_flight = 0;
                retries += 1;
            }
        }
        if retries > MAX_RETRIES {
            return Err(OtaError::NoAnswer("write"));
        }
    }

    send(dm, Payload::OtaEnd(proto::OtaEnd {})).await?;
    expect(events, OtaStage::Done, None, END_TIMEOUT, "check").await
}

/// The command queue to the pad can be briefly full
async fn send<L: OtaLink + ?Sized>(dm: &L, payload: Payload) -> Result<(), OtaError> {
    for _ in 0..50 {
        match dm.send_ota(payload.clone()) {
            Err(DeviceError::Busy) => tokio::time::sleep(Duration::from_millis(10)).await,
            other => return Ok(other?),
        }
    }
    Err(OtaError::Device(DeviceError::Busy))
}

/// The pad's next OtaStatus, or None after `timeout`
async fn next_status(
    events: &mut broadcast::Receiver<DeviceEvent>,
    timeout: Duration,
) -> Result<Option<proto::OtaStatus>, OtaError> {
    let wait = async {
        loop {
            match events.recv().await {
                Ok(DeviceEvent::OtaStatus(st)) => return Ok(st),
                Ok(DeviceEvent::Disconnected) | Err(broadcast::error::RecvError::Closed) => {
                    return Err(OtaError::Disconnected)
                }
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
            }
        }
    };
    match tokio::time::timeout(timeout, wait).await {
        Ok(Ok(st)) => Ok(Some(st)),
        Ok(Err(e)) => Err(e),
        Err(_) => Ok(None),
    }
}

async fn expect(
    events: &mut broadcast::Receiver<DeviceEvent>,
    stage: OtaStage,
    written: Option<u32>,
    timeout: Duration,
    step: &'static str,
) -> Result<(), OtaError> {
    let wait = async {
        loop {
            match events.recv().await {
                Ok(DeviceEvent::OtaStatus(st)) => {
                    if st.stage == OtaStage::Error as i32 {
                        return Err(OtaError::Refused(st.message));
                    }
                    if st.stage == stage as i32 && written.is_none_or(|w| w == st.written) {
                        return Ok(());
                    }
                }
                Ok(DeviceEvent::Disconnected) | Err(broadcast::error::RecvError::Closed) => {
                    return Err(OtaError::Disconnected)
                }
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
            }
        }
    };
    tokio::time::timeout(timeout, wait)
        .await
        .unwrap_or(Err(OtaError::NoAnswer(step)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::sync::Mutex;

    /// A pad that answers each OTA message at once, as the firmware does,
    /// and can be told to lose a piece or an answer once
    struct MockPad {
        chunk_max: u32,
        events: broadcast::Sender<DeviceEvent>,
        state: Mutex<PadState>,
    }

    #[derive(Default)]
    struct PadState {
        written: u32,
        /// Chunk offsets lost on the way, once each
        lose_chunk: HashSet<u32>,
        /// WRITTEN answers (by `written`) lost on the way, once each
        lose_answer: HashSet<u32>,
        /// Refuse the piece at this offset
        refuse_at: Option<u32>,
        chunks_sent: Vec<(u32, usize)>,
        aborted: bool,
    }

    impl MockPad {
        fn new(chunk_max: u32) -> Self {
            Self {
                chunk_max,
                events: broadcast::channel(256).0,
                state: Mutex::new(PadState::default()),
            }
        }

        fn status(&self, stage: OtaStage, written: u32) {
            let _ = self.events.send(DeviceEvent::OtaStatus(proto::OtaStatus {
                stage: stage as i32,
                written,
                message: "the pad says no".into(),
            }));
        }
    }

    impl OtaLink for MockPad {
        fn ota_chunk_max(&self) -> u32 {
            self.chunk_max
        }

        fn subscribe(&self) -> broadcast::Receiver<DeviceEvent> {
            self.events.subscribe()
        }

        fn send_ota(&self, payload: Payload) -> Result<(), DeviceError> {
            let mut st = self.state.lock().unwrap();
            match payload {
                Payload::OtaBegin(_) => self.status(OtaStage::Ready, 0),
                Payload::OtaChunk(c) => {
                    st.chunks_sent.push((c.offset, c.data.len()));
                    if st.lose_chunk.remove(&c.offset) {
                        return Ok(());
                    }
                    if st.refuse_at == Some(c.offset) {
                        self.status(OtaStage::Error, st.written);
                    } else if c.offset != st.written {
                        self.status(OtaStage::Resend, st.written);
                    } else {
                        st.written += c.data.len() as u32;
                        let written = st.written;
                        if !st.lose_answer.remove(&written) {
                            self.status(OtaStage::Written, written);
                        }
                    }
                }
                Payload::OtaEnd(_) => self.status(OtaStage::Done, st.written),
                Payload::OtaAbort(_) => st.aborted = true,
                _ => {}
            }
            Ok(())
        }
    }

    const CHUNK: u32 = 100;

    fn image() -> Vec<u8> {
        (0..1000u32).map(|i| i as u8).collect()
    }

    async fn update(pad: &MockPad) -> Result<(), OtaError> {
        update_over_usb(pad, &image(), &|_, _| {}).await
    }

    fn offsets(pad: &MockPad) -> Vec<u32> {
        pad.state
            .lock()
            .unwrap()
            .chunks_sent
            .iter()
            .map(|c| c.0)
            .collect()
    }

    #[tokio::test(start_paused = true)]
    async fn pieces_go_once_each_in_order() {
        let pad = MockPad::new(CHUNK);
        update(&pad).await.unwrap();
        assert_eq!(
            offsets(&pad),
            (0..10).map(|i| i * CHUNK).collect::<Vec<_>>()
        );
        assert_eq!(pad.state.lock().unwrap().written, 1000);
    }

    #[tokio::test(start_paused = true)]
    async fn a_lost_piece_is_sent_again_on_resend() {
        let pad = MockPad::new(CHUNK);
        pad.state.lock().unwrap().lose_chunk.insert(0);
        let started = tokio::time::Instant::now();
        update(&pad).await.unwrap();
        // The next piece made the pad answer RESEND(0): no timeout needed
        assert!(started.elapsed() < RESEND_AFTER);
        assert_eq!(offsets(&pad)[..3], [0, CHUNK, 0]);
        assert_eq!(pad.state.lock().unwrap().written, 1000);
    }

    #[tokio::test(start_paused = true)]
    async fn every_piece_in_flight_lost_is_sent_again_after_the_timeout() {
        let pad = MockPad::new(CHUNK);
        pad.state.lock().unwrap().lose_chunk.extend([0, CHUNK]);
        let started = tokio::time::Instant::now();
        update(&pad).await.unwrap();
        assert!(started.elapsed() >= RESEND_AFTER);
        assert_eq!(offsets(&pad)[..3], [0, CHUNK, 0]);
        assert_eq!(pad.state.lock().unwrap().written, 1000);
    }

    #[tokio::test(start_paused = true)]
    async fn a_lost_answer_costs_neither_a_resend_nor_a_timeout() {
        let pad = MockPad::new(CHUNK);
        pad.state.lock().unwrap().lose_answer.insert(CHUNK);
        let started = tokio::time::Instant::now();
        update(&pad).await.unwrap();
        assert!(started.elapsed() < RESEND_AFTER);
        assert_eq!(
            offsets(&pad),
            (0..10).map(|i| i * CHUNK).collect::<Vec<_>>()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_refusal_mid_way_ends_it_and_tells_the_pad_to_stop() {
        let pad = MockPad::new(CHUNK);
        pad.state.lock().unwrap().refuse_at = Some(3 * CHUNK);
        let got = update(&pad).await;
        assert!(matches!(got, Err(OtaError::Refused(_))), "{got:?}");
        assert!(pad.state.lock().unwrap().aborted);
    }

    /// A chunk size the pad reports past what one frame carries would make
    /// every piece fail to encode
    #[tokio::test(start_paused = true)]
    async fn pieces_fit_in_one_frame_whatever_the_pad_says() {
        let pad = MockPad::new(u32::MAX);
        let image = vec![0u8; 3 * MAX_OTA_CHUNK + 5];
        update_over_usb(&pad, &image, &|_, _| {}).await.unwrap();
        let sent = pad.state.lock().unwrap().chunks_sent.clone();
        assert!(
            sent.iter().all(|&(_, len)| len <= MAX_OTA_CHUNK),
            "{sent:?}"
        );
        assert_eq!(sent.len(), 4);
    }

    #[tokio::test(start_paused = true)]
    async fn a_pad_without_ota_is_not_sent_anything() {
        let pad = MockPad::new(0);
        assert!(matches!(update(&pad).await, Err(OtaError::Unsupported)));
        assert!(offsets(&pad).is_empty());
    }
}
