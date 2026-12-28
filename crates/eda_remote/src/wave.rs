//! Views a waveform that stays on the farm.

use crate::client::{RemoteBackend, RemoteError};
use eda_proto::v1;
use eda_wave::{Lane, Radix, Shape, View};
use tokio::sync::{Mutex, mpsc};
use tokio_stream::wrappers::ReceiverStream;
use tonic::Streaming;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteSignal {
    pub name: String,
    pub id: u32,
    pub width: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteScope {
    pub name: String,
    pub parent: Option<u32>,
    pub signals: Vec<RemoteSignal>,
}

/// An open waveform. Slices are requested over one long-lived stream, so panning does not pay for
/// a new call each time.
pub struct RemoteWave {
    pub unit_fs: u64,
    pub end: u64,
    pub scopes: Vec<RemoteScope>,
    wave_id: String,
    slices: Mutex<Slices>,
}

struct Slices {
    requests: mpsc::Sender<v1::WaveSliceRequest>,
    responses: Streaming<v1::WaveSlice>,
    next_tag: u64,
}

impl RemoteWave {
    pub async fn open(backend: &RemoteBackend, wave_id: &str) -> Result<Self, RemoteError> {
        let mut client = backend.client();
        let request = v1::OpenWaveRequest { wave_id: wave_id.into() };
        let description = client.open_wave(request).await?.into_inner();
        let (requests, outgoing) = mpsc::channel(4);
        let responses = client.stream_wave_slice(ReceiverStream::new(outgoing)).await?.into_inner();
        let signal = |signal: v1::Signal| RemoteSignal {
            name: signal.name,
            id: signal.id,
            width: signal.width,
        };
        let scope = |scope: v1::Scope| RemoteScope {
            name: scope.name,
            parent: scope.parent,
            signals: scope.signals.into_iter().map(signal).collect(),
        };
        Ok(Self {
            unit_fs: description.unit_fs,
            end: description.end,
            scopes: description.scopes.into_iter().map(scope).collect(),
            wave_id: wave_id.into(),
            slices: Mutex::new(Slices { requests, responses, next_tag: 1 }),
        })
    }

    /// The lanes for one frame, in the order of `signals`.
    pub async fn slice(
        &self,
        signals: &[u32],
        view: View,
        radix: Radix,
        min_label_px: u32,
    ) -> Result<Vec<Lane>, RemoteError> {
        let ended = || tonic::Status::unavailable("the farm closed the waveform");
        let mut slices = self.slices.lock().await;
        let tag = slices.next_tag;
        slices.next_tag += 1;
        let request = v1::WaveSliceRequest {
            wave_id: self.wave_id.clone(),
            signal_ids: signals.to_vec(),
            start: view.start,
            end: view.end,
            pixel_width: view.width,
            radix: wire_radix(radix).into(),
            min_label_px,
            tag,
        };
        slices.requests.send(request).await.map_err(|_| ended())?;
        loop {
            let slice = slices.responses.message().await?.ok_or_else(ended)?;
            // Left over from a request whose caller gave up waiting.
            if slice.tag == tag {
                return Ok(slice.lanes.iter().map(|lane| decode_lane(lane, view.width)).collect());
            }
        }
    }
}

fn wire_radix(radix: Radix) -> v1::Radix {
    match radix {
        Radix::Hex => v1::Radix::Hex,
        Radix::Binary => v1::Radix::Binary,
        Radix::Unsigned => v1::Radix::Unsigned,
        Radix::Signed => v1::Radix::Signed,
        Radix::Ascii => v1::Radix::Ascii,
    }
}

const SHAPES: [Shape; 8] = [
    Shape::Absent,
    Shape::Low,
    Shape::High,
    Shape::Unknown,
    Shape::HighZ,
    Shape::Bus,
    Shape::Event,
    Shape::Dense,
];
const LABEL: u8 = 1 << 5;

/// For the farm, and for testing the decoder against it.
pub fn encode_lane(lane: &Lane, signal_id: u32, radix: Radix, min_label_px: u32) -> v1::Lane {
    let mut wire = v1::Lane { signal_id, one_bit: lane.one_bit, ..v1::Lane::default() };
    let mut previous = 0;
    for (at, run) in lane.runs.iter().enumerate() {
        wire.x_delta.push(run.x - previous);
        previous = run.x;
        let shape = SHAPES.iter().position(|shape| *shape == run.shape).unwrap_or(0) as u8;
        // A one-bit value is told by its shape.
        let wide = !lane.one_bit && lane.end_of(at) - run.x >= min_label_px;
        let label = wide.then(|| lane.label(run, radix)).flatten();
        wire.runs.push(shape | run.edges.min(2) << 3 | if label.is_some() { LABEL } else { 0 });
        wire.labels.extend(label);
    }
    wire
}

pub fn decode_lane(wire: &v1::Lane, width: u32) -> Lane {
    let mut labels = wire.labels.iter();
    let mut x = 0;
    let runs = wire.x_delta.iter().zip(&wire.runs).map(|(delta, run)| {
        x += delta;
        let label = (run & LABEL != 0).then(|| labels.next().cloned()).flatten();
        (x, SHAPES[usize::from(run & 7)], run >> 3 & 3, label)
    });
    Lane::from_labels(runs.collect::<Vec<_>>(), width, wire.one_bit)
}
