//! A miniature farm on this machine, reached over real TLS.

use eda_core::{CacheOutcome, EngineEvent, EventSink, UvmSeverity, Verdict};
use eda_manifest::{BuildGraph, FactsCache};
use eda_proto::v1::{self, eda_farm_server::EdaFarm, eda_farm_server::EdaFarmServer};
use eda_remote::{Auth, RemoteBackend, RemoteConfig, RemoteError, RemoteWave, encode_lane};
use eda_sim::{Backend, SimError, SimRequest};
use eda_wave::{Columns, Radix, SignalRef, View, WaveSource, sample};
use futures::Stream;
use std::collections::HashMap;
use std::fmt::Write;
use std::io::Read;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::{ReceiverStream, TcpListenerStream};
use tokio_util::sync::CancellationToken;
use tonic::codec::CompressionEncoding;
use tonic::transport::{Certificate, Identity, Server, ServerTlsConfig};
use tonic::{Request, Response, Status, Streaming};

const TOKEN: &str = "good-token";

type Reply<T> = Pin<Box<dyn Stream<Item = Result<T, Status>> + Send>>;

#[derive(Default)]
struct State {
    /// Content by hash, as the farm stores it.
    blobs: HashMap<Vec<u8>, Vec<u8>>,
    uploads: usize,
    bytes: usize,
    last_job: Option<v1::RegressionRequest>,
    job_dropped: bool,
    slice_bytes: Vec<usize>,
}

struct Farm {
    state: Arc<Mutex<State>>,
    wave: Option<Arc<WaveSource>>,
    /// Without client certificates every call needs the token.
    needs_token: bool,
}

impl Farm {
    fn admit<T>(&self, request: &Request<T>) -> Result<(), Status> {
        let token = request.metadata().get("authorization").and_then(|value| value.to_str().ok());
        if self.needs_token && token != Some(&format!("Bearer {TOKEN}")) {
            return Err(Status::unauthenticated("no valid token"));
        }
        Ok(())
    }
}

#[tonic::async_trait]
impl EdaFarm for Farm {
    async fn sync_workspace(
        &self,
        request: Request<v1::SyncRequest>,
    ) -> Result<Response<v1::SyncPlan>, Status> {
        self.admit(&request)?;
        let state = self.state.lock().unwrap();
        let hashes = request.into_inner().files.into_values();
        let missing = hashes.filter(|hash| !state.blobs.contains_key(hash)).collect();
        Ok(Response::new(v1::SyncPlan { sync_id: "sync-1".into(), missing }))
    }

    async fn upload_delta(
        &self,
        request: Request<Streaming<v1::DeltaChunk>>,
    ) -> Result<Response<v1::UploadResult>, Status> {
        self.admit(&request)?;
        let mut chunks = request.into_inner();
        let mut data = Vec::new();
        while let Some(chunk) = chunks.message().await? {
            data.extend_from_slice(&chunk.data);
        }
        let mut state = self.state.lock().unwrap();
        state.uploads += 1;
        state.bytes += data.len();
        let mut archive = tar::Archive::new(zstd::Decoder::new(data.as_slice())?);
        let mut files_received = 0;
        for entry in archive.entries()? {
            let mut entry = entry?;
            let name = entry.path()?.to_string_lossy().into_owned();
            let mut content = Vec::new();
            entry.read_to_end(&mut content)?;
            let hash = blake3::hash(&content);
            if hash.to_hex().as_str() != name {
                return Err(Status::data_loss("content does not match its name"));
            }
            state.blobs.insert(hash.as_bytes().to_vec(), content);
            files_received += 1;
        }
        Ok(Response::new(v1::UploadResult { files_received }))
    }

    type SubmitCompileStream = Reply<v1::JobEvent>;

    async fn submit_compile(
        &self,
        _request: Request<v1::CompileRequest>,
    ) -> Result<Response<Self::SubmitCompileStream>, Status> {
        Err(Status::unimplemented("not needed here"))
    }

    type RunRegressionStream = Reply<v1::JobEvent>;

    async fn run_regression(
        &self,
        request: Request<v1::RegressionRequest>,
    ) -> Result<Response<Self::RunRegressionStream>, Status> {
        self.admit(&request)?;
        let request = request.into_inner();
        let seeds = request.seeds.clone();
        let endless = request.plusargs.contains(&"+endless".to_owned());
        self.state.lock().unwrap().last_job = Some(request);
        let (sender, events) = tokio::sync::mpsc::channel(8);
        let state = self.state.clone();
        tokio::spawn(async move {
            for event in job(&seeds) {
                if sender.send(Ok(event)).await.is_err() {
                    return;
                }
                if endless {
                    sender.closed().await;
                    state.lock().unwrap().job_dropped = true;
                    return;
                }
            }
        });
        Ok(Response::new(Box::pin(ReceiverStream::new(events))))
    }

    async fn open_wave(
        &self,
        request: Request<v1::OpenWaveRequest>,
    ) -> Result<Response<v1::WaveDescription>, Status> {
        self.admit(&request)?;
        let wave = self.wave.as_ref().ok_or_else(|| Status::not_found("no such waveform"))?;
        let hierarchy = wave.hierarchy();
        let signals = hierarchy.all_vars().map(|var| {
            let var = &hierarchy[var];
            v1::Signal {
                name: var.name(hierarchy).into(),
                id: var.signal_ref().index() as u32,
                width: var.length(hierarchy).unwrap_or(0),
            }
        });
        let scope = v1::Scope { name: "top".into(), parent: None, signals: signals.collect() };
        Ok(Response::new(v1::WaveDescription {
            unit_fs: wave.unit_fs(),
            end: wave.end(),
            scopes: vec![scope],
        }))
    }

    type StreamWaveSliceStream = Reply<v1::WaveSlice>;

    async fn stream_wave_slice(
        &self,
        request: Request<Streaming<v1::WaveSliceRequest>>,
    ) -> Result<Response<Self::StreamWaveSliceStream>, Status> {
        self.admit(&request)?;
        let wave = self.wave.clone().ok_or_else(|| Status::not_found("no such waveform"))?;
        let state = self.state.clone();
        let slices = request.into_inner().map(move |request| {
            let request = request?;
            let ids: Vec<_> = request
                .signal_ids
                .iter()
                .filter_map(|id| SignalRef::from_index(*id as usize))
                .collect();
            wave.load(&ids);
            let signals: Vec<_> = ids.iter().filter_map(|id| wave.signal(*id)).collect();
            let view = View { start: request.start, end: request.end, width: request.pixel_width };
            let lanes = sample(&signals, &Columns::new(wave.times(), &view));
            let lanes = lanes.iter().zip(&request.signal_ids);
            let slice = v1::WaveSlice {
                tag: request.tag,
                lanes: lanes
                    .map(|(lane, id)| encode_lane(lane, *id, Radix::Hex, request.min_label_px))
                    .collect(),
            };
            let wire = prost::Message::encode_to_vec(&slice);
            let compressed = zstd::encode_all(wire.as_slice(), 3)?.len();
            state.lock().unwrap().slice_bytes.push(compressed);
            Ok(slice)
        });
        Ok(Response::new(Box::pin(slices)))
    }
}

/// What a farm reports for a regression in which seed 2 fails.
fn job(seeds: &[u32]) -> Vec<v1::JobEvent> {
    use v1::job_event::Event;
    let key = vec![7; 32];
    let mut events = vec![
        Event::BuildStarted(v1::BuildStarted {
            key: key.clone(),
            engine: v1::Engine::Commercial.into(),
        }),
        Event::Cache(v1::CacheResult { key: key.clone(), hit: true }),
        Event::Diagnostic(v1::Diagnostic {
            severity: v1::Severity::Warning.into(),
            code: Some("WIDTH".into()),
            message: "width mismatch".into(),
            location: Some(v1::Location { path: "ws/rtl/dut.sv".into(), line: 3, column: Some(9) }),
        }),
    ];
    let mut results = Vec::new();
    for (at, &seed) in seeds.iter().enumerate() {
        let failed = seed == 2;
        if failed {
            events.push(Event::Uvm(v1::UvmEvent {
                seed,
                severity: v1::Severity::Error.into(),
                location: Some(v1::Location { path: "ws/tb/tb.sv".into(), line: 12, column: None }),
                time_ps: 1500,
                component: "top.env".into(),
                context: None,
                id: "MISMATCH".into(),
                message: "wrong".into(),
            }));
        }
        let result = v1::SeedResult {
            seed,
            passed: !failed,
            reasons: if failed { vec!["1 UVM_ERROR".into()] } else { Vec::new() },
            uvm_errors: u32::from(failed),
            duration_ms: 250,
            wave_id: format!("wave-{seed}"),
            ..v1::SeedResult::default()
        };
        results.push(result.clone());
        events.push(Event::SeedFinished(v1::SeedFinished {
            result: Some(result),
            finished: at as u32 + 1,
            total: seeds.len() as u32,
        }));
    }
    events.push(Event::Summary(v1::RunSummary {
        run_id: "r-42".into(),
        engine: v1::Engine::Commercial.into(),
        key,
        cache_hit: true,
        seeds: results,
        build_ms: 0,
        total_ms: 900,
    }));
    events.into_iter().map(|event| v1::JobEvent { event: Some(event) }).collect()
}

struct TestFarm {
    endpoint: String,
    authority: Vec<u8>,
    client: Auth,
    state: Arc<Mutex<State>>,
}

impl TestFarm {
    async fn start(mutual_tls: bool, wave: Option<Arc<WaveSource>>) -> Self {
        let mut authority = rcgen::CertificateParams::new(Vec::new()).unwrap();
        authority.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let authority_key = rcgen::KeyPair::generate().unwrap();
        let authority_pem = authority.self_signed(&authority_key).unwrap().pem();
        let issuer = rcgen::Issuer::new(authority, authority_key);
        let issue = |name: &str| {
            let key = rcgen::KeyPair::generate().unwrap();
            let certificate = rcgen::CertificateParams::new(vec![name.to_owned()])
                .unwrap()
                .signed_by(&key, &issuer)
                .unwrap();
            (certificate.pem(), key.serialize_pem())
        };
        let (certificate, key) = issue("localhost");
        let mut tls = ServerTlsConfig::new().identity(Identity::from_pem(certificate, key));
        if mutual_tls {
            tls = tls.client_ca_root(Certificate::from_pem(&authority_pem));
        }
        let (certificate, key) = issue("client");
        let client = if mutual_tls {
            Auth::MutualTls { certificate: certificate.into_bytes(), key: key.into_bytes() }
        } else {
            Auth::Bearer(TOKEN.into())
        };

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("https://localhost:{}", listener.local_addr().unwrap().port());
        let state = Arc::new(Mutex::new(State::default()));
        let farm = Farm { state: state.clone(), wave, needs_token: !mutual_tls };
        let service = EdaFarmServer::new(farm).send_compressed(CompressionEncoding::Zstd);
        let server = Server::builder().tls_config(tls).unwrap().add_service(service);
        tokio::spawn(server.serve_with_incoming(TcpListenerStream::new(listener)));
        Self { endpoint, authority: authority_pem.into_bytes(), client, state }
    }

    async fn connect(&self, auth: Auth) -> Result<RemoteBackend, RemoteError> {
        RemoteBackend::connect(RemoteConfig {
            endpoint: self.endpoint.clone(),
            auth,
            authority: Some(self.authority.clone()),
            domain: None,
        })
        .await
    }
}

fn workspace() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let write = |path: &str, text: &str| {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "ide.toml",
        "[project]\nname='x'\ntop='tb'\n[sources]\nrtl=['rtl/dut.sv']\ntb=['tb/tb.sv']\ninclude_dirs=['inc']\ndefines={W=8}\n[regression]\nseeds='1..3'\n[uvm]\nenabled=true\ntest='smoke'\n",
    );
    write("rtl/dut.sv", "`include \"a.svh\"\nmodule dut; endmodule\n");
    write("inc/a.svh", "// header\n");
    write("tb/tb.sv", &format!("module tb; endmodule\n{}", "// padding\n".repeat(20_000)));
    dir
}

fn resolve(dir: &tempfile::TempDir) -> Arc<BuildGraph> {
    let path = dir.path().join("ide.toml");
    Arc::new(BuildGraph::resolve(&path, None, &FactsCache::default()).unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn only_missing_content_is_uploaded() {
    let farm = TestFarm::start(true, None).await;
    let backend = farm.connect(farm.client.clone()).await.unwrap();
    let dir = workspace();

    let first = backend.sync(&resolve(&dir)).await.unwrap();
    assert_eq!((first.files, first.uploaded), (3, 3));
    assert!(first.bytes_sent < 2_000, "220 kB of comments compress well: {}", first.bytes_sent);
    let second = backend.sync(&resolve(&dir)).await.unwrap();
    assert_eq!((second.files, second.uploaded, second.bytes_sent), (3, 0, 0));
    assert_eq!(farm.state.lock().unwrap().uploads, 1, "nothing missing, no call");

    std::fs::write(dir.path().join("inc/a.svh"), "// changed\n").unwrap();
    assert_eq!(backend.sync(&resolve(&dir)).await.unwrap().uploaded, 1);
    // A moved file has the same content and costs nothing.
    std::fs::create_dir(dir.path().join("core")).unwrap();
    std::fs::rename(dir.path().join("rtl/dut.sv"), dir.path().join("core/dut.sv")).unwrap();
    let text = std::fs::read_to_string(dir.path().join("ide.toml")).unwrap();
    std::fs::write(dir.path().join("ide.toml"), text.replace("rtl/dut.sv", "core/dut.sv")).unwrap();
    assert_eq!(backend.sync(&resolve(&dir)).await.unwrap().uploaded, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_regression_reports_like_a_local_one() {
    let farm = TestFarm::start(false, None).await;
    let backend = farm.connect(farm.client.clone()).await.unwrap();
    let dir = workspace();
    let graph = resolve(&dir);
    let events: Arc<Mutex<Vec<EngineEvent>>> = Arc::default();
    let log = events.clone();
    let sink: EventSink = Arc::new(move |event| log.lock().unwrap().push(event));
    let request = SimRequest { seeds: vec![1, 2, 3], ..SimRequest::default() };
    let summary =
        backend.simulate(graph.clone(), request, sink, CancellationToken::new()).await.unwrap();

    assert_eq!((summary.passed(), summary.failed()), (2, 1));
    assert_eq!((summary.cache, summary.test.as_deref()), (CacheOutcome::Hit, Some("smoke")));
    let events = events.lock().unwrap();
    let local = |path: &str| graph.root.as_path().join(path).to_string_lossy().replace('\\', "/");
    let diagnostic = events.iter().find_map(|event| match event {
        EngineEvent::Diagnostic(diagnostic) => diagnostic.location.clone(),
        _ => None,
    });
    assert_eq!(diagnostic.unwrap().file, local("rtl/dut.sv"));
    let uvm = events.iter().find_map(|event| match event {
        EngineEvent::Uvm { seed: 2, event } => Some(event.clone()),
        _ => None,
    });
    let uvm = uvm.unwrap();
    assert_eq!((uvm.severity, uvm.time_ps, uvm.line), (UvmSeverity::Error, 1500, Some(12)));
    assert_eq!(uvm.file.unwrap(), local("tb/tb.sv"));
    let failed = summary.seeds.iter().find(|seed| !seed.verdict.passed()).unwrap();
    let Verdict::Fail(reasons) = &failed.verdict else { unreachable!() };
    assert_eq!(reasons[0].to_string(), "1 UVM_ERROR");
    assert!(matches!(events.last(), Some(EngineEvent::Done(_))));

    let job = farm.state.lock().unwrap().last_job.clone().unwrap();
    let design = job.compile.unwrap().design.unwrap();
    let sources: Vec<_> = design.sources.iter().map(|source| source.path.as_str()).collect();
    assert_eq!(sources, ["ws/rtl/dut.sv", "ws/tb/tb.sv"]);
    assert_eq!(design.incdirs, ["ws/inc"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_closes_the_job() {
    let farm = TestFarm::start(false, None).await;
    let backend = farm.connect(farm.client.clone()).await.unwrap();
    let dir = workspace();
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    let sink: EventSink = Arc::new(move |_| trigger.cancel());
    let request = SimRequest { plusargs: vec!["+endless".into()], ..SimRequest::default() };
    let result = backend.simulate(resolve(&dir), request, sink, cancel).await;
    assert!(matches!(result, Err(SimError::Cancelled)));
    for _ in 0..50 {
        if farm.state.lock().unwrap().job_dropped {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the farm never learned that the job was cancelled");
}

#[tokio::test(flavor = "multi_thread")]
async fn strangers_are_refused() {
    let dir = workspace();
    let graph = resolve(&dir);

    let farm = TestFarm::start(false, None).await;
    let backend = farm.connect(Auth::Bearer("stolen".into())).await.unwrap();
    let error = backend.sync(&graph).await.unwrap_err().to_string();
    assert!(error.contains("no valid token"), "{error}");

    // A farm that wants a certificate gets a token instead.
    let farm = TestFarm::start(true, None).await;
    let refused = match farm.connect(Auth::Bearer(TOKEN.into())).await {
        Ok(backend) => backend.sync(&graph).await.is_err(),
        Err(_) => true,
    };
    assert!(refused, "a connection without a client certificate was accepted");

    // A server with a certificate from someone else.
    let impostor = TestFarm::start(false, None).await;
    let config = RemoteConfig {
        endpoint: impostor.endpoint.clone(),
        auth: Auth::Bearer(TOKEN.into()),
        authority: Some(farm.authority.clone()),
        domain: None,
    };
    assert!(RemoteBackend::connect(config.clone()).await.is_err());
    let plain = RemoteConfig { endpoint: "http://localhost:1".into(), ..config };
    assert!(matches!(RemoteBackend::connect(plain).await, Err(RemoteError::Insecure)));
}

fn busy_wave() -> (tempfile::TempDir, Arc<WaveSource>) {
    let mut vcd = String::from("$timescale 1ps $end\n$scope module top $end\n");
    for signal in 0..40 {
        let width = if signal % 2 == 0 { 1 } else { 32 };
        writeln!(vcd, "$var wire {width} s{signal} sig{signal} $end").unwrap();
    }
    vcd += "$upscope $end\n$enddefinitions $end\n";
    let mut state = 3u64;
    for time in 0..30_000u64 {
        writeln!(vcd, "#{}", time * 10).unwrap();
        for signal in 0..40u64 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            if (state >> 40).is_multiple_of(2 + signal * signal) {
                let value = state >> 32;
                match signal % 2 {
                    0 => writeln!(vcd, "{}s{signal}", value & 1).unwrap(),
                    _ => writeln!(vcd, "b{:b} s{signal}", value & 0xFFFF_FFFF).unwrap(),
                }
            }
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("w.vcd");
    std::fs::write(&path, vcd).unwrap();
    (dir, Arc::new(WaveSource::open(&path, usize::MAX).unwrap()))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_view_equals_a_local_one_and_is_small() {
    let (_dir, wave) = busy_wave();
    let farm = TestFarm::start(true, Some(wave.clone())).await;
    let backend = farm.connect(farm.client.clone()).await.unwrap();
    let remote = RemoteWave::open(&backend, "wave-1").await.unwrap();
    assert_eq!((remote.end, remote.unit_fs), (wave.end(), 1_000));
    let ids: Vec<u32> = remote.scopes[0].signals.iter().map(|signal| signal.id).collect();
    assert_eq!(ids.len(), 40);

    for (start, end) in [(0, wave.end()), (40_000, 90_000), (100_000, 101_000), (5, 45)] {
        let view = View::new(start, end, 1600);
        let lanes = remote.slice(&ids, view, Radix::Hex, 70).await.unwrap();
        let refs: Vec<_> =
            ids.iter().map(|id| SignalRef::from_index(*id as usize).unwrap()).collect();
        let signals: Vec<_> = refs.iter().map(|id| wave.signal(*id).unwrap()).collect();
        let expected = sample(&signals, &Columns::new(wave.times(), &view));
        for (lane, expected) in lanes.iter().zip(&expected) {
            let shape = |lane: &eda_wave::Lane| {
                lane.runs.iter().map(|run| (run.x, run.shape, run.edges)).collect::<Vec<_>>()
            };
            assert_eq!(shape(lane), shape(expected));
            for (at, run) in lane.runs.iter().enumerate() {
                if !lane.one_bit && lane.end_of(at) - run.x >= 70 {
                    let wanted = expected.label(&expected.runs[at], Radix::Hex);
                    assert_eq!(lane.label(run, Radix::Hex), wanted);
                }
            }
        }
    }
    let sizes = farm.state.lock().unwrap().slice_bytes.clone();
    println!("compressed slices: {sizes:?} bytes");
    assert!(sizes.iter().all(|size| *size < 50_000), "{sizes:?}");
}
