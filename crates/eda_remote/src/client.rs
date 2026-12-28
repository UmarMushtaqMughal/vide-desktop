use crate::convert::{self, Incoming};
use crate::paths::VirtualPaths;
use eda_core::{CanonPath, EngineEvent, EventSink, RunSummary};
use eda_manifest::BuildGraph;
use eda_proto::v1::{self, eda_farm_client::EdaFarmClient};
use eda_sim::{Backend, LintReport, SimError, SimRequest};
use futures::FutureExt;
use futures::future::BoxFuture;
use std::collections::HashMap;
use std::io::{self, Write};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::sync::CancellationToken;
use tonic::codec::CompressionEncoding;
use tonic::metadata::{Ascii, MetadataValue};
use tonic::service::Interceptor;
use tonic::service::interceptor::InterceptedService;
use tonic::transport::{Certificate, Channel, ClientTlsConfig, Endpoint, Identity};
use tonic::{Request, Status};

/// Large enough for the bundled UVM library, small enough for HTTP/2 flow control.
const CHUNK: usize = 64 * 1024;

#[derive(Clone)]
pub enum Auth {
    /// PEM certificate and private key of this client.
    MutualTls { certificate: Vec<u8>, key: Vec<u8> },
    /// OIDC access token.
    Bearer(String),
}

#[derive(Clone)]
pub struct RemoteConfig {
    /// `https://host:port`.
    pub endpoint: String,
    pub auth: Auth,
    /// PEM certificate of a private authority. The system's are used when absent.
    pub authority: Option<Vec<u8>>,
    /// Name in the server's certificate, if it differs from the host in `endpoint`.
    pub domain: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum RemoteError {
    #[error("the farm address must start with https://, credentials are never sent unencrypted")]
    Insecure,
    #[error("the token contains characters that are not allowed in a header")]
    Token,
    #[error("cannot connect to {0}: {1}")]
    Connect(String, String),
    #[error("the farm refused the request: {0}")]
    Status(#[from] Status),
    #[error("cannot read a source file: {0}")]
    Io(#[from] io::Error),
}

impl From<RemoteError> for SimError {
    fn from(error: RemoteError) -> Self {
        Self::Remote(error.to_string())
    }
}

/// Adds the bearer token, if there is one, to every call.
#[derive(Clone)]
pub(crate) struct Authorize(Option<MetadataValue<Ascii>>);

impl Interceptor for Authorize {
    fn call(&mut self, mut request: Request<()>) -> Result<Request<()>, Status> {
        if let Some(token) = &self.0 {
            request.metadata_mut().insert("authorization", token.clone());
        }
        Ok(request)
    }
}

pub(crate) type Client = EdaFarmClient<InterceptedService<Channel, Authorize>>;

#[derive(Clone)]
pub struct RemoteBackend {
    client: Client,
    host: String,
}

/// How much a synchronisation had to transfer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncReport {
    pub sync_id: String,
    pub files: usize,
    pub uploaded: usize,
    pub bytes_sent: u64,
}

impl RemoteBackend {
    pub async fn connect(config: RemoteConfig) -> Result<Self, RemoteError> {
        if !config.endpoint.starts_with("https://") {
            return Err(RemoteError::Insecure);
        }
        let failed = |error: &dyn std::error::Error| {
            // tonic's own message is only "transport error"; the reason is further down.
            let mut text = error.to_string();
            let mut source = error.source();
            while let Some(inner) = source {
                text = format!("{text}: {inner}");
                source = inner.source();
            }
            RemoteError::Connect(config.endpoint.clone(), text)
        };
        let mut tls = match config.authority {
            Some(authority) => {
                ClientTlsConfig::new().ca_certificate(Certificate::from_pem(authority))
            }
            None => ClientTlsConfig::new().with_native_roots(),
        };
        if let Some(domain) = &config.domain {
            tls = tls.domain_name(domain);
        }
        let token = match config.auth {
            Auth::MutualTls { certificate, key } => {
                tls = tls.identity(Identity::from_pem(certificate, key));
                None
            }
            Auth::Bearer(token) => {
                let mut value: MetadataValue<Ascii> =
                    format!("Bearer {token}").parse().map_err(|_| RemoteError::Token)?;
                value.set_sensitive(true);
                Some(value)
            }
        };
        let channel = Endpoint::from_shared(config.endpoint.clone())
            .and_then(|endpoint| endpoint.tls_config(tls))
            .map_err(|error| failed(&error))?
            .connect_timeout(Duration::from_secs(10))
            .http2_keep_alive_interval(Duration::from_secs(30))
            .keep_alive_while_idle(true)
            .connect()
            .await
            .map_err(|error| failed(&error))?;
        let client = EdaFarmClient::with_interceptor(channel, Authorize(token))
            .accept_compressed(CompressionEncoding::Zstd)
            .max_decoding_message_size(64 << 20);
        let host = config.endpoint.trim_start_matches("https://").to_owned();
        Ok(Self { client, host })
    }

    pub(crate) fn client(&self) -> Client {
        self.client.clone()
    }

    /// Makes the farm hold every file of the configuration and uploads only what it lacks.
    pub async fn sync(&self, graph: &BuildGraph) -> Result<SyncReport, RemoteError> {
        let paths = VirtualPaths::new(graph);
        let mut by_hash: HashMap<[u8; 32], CanonPath> = HashMap::new();
        let mut files = HashMap::new();
        for (name, path) in paths.files(graph) {
            let hash = *blake3::hash(&std::fs::read(&path)?).as_bytes();
            by_hash.insert(hash, path);
            files.insert(name, hash.to_vec());
        }
        let count = files.len();
        // Stable for this workspace and meaningless to anyone else.
        let workspace_id = blake3::hash(graph.root.to_tool().as_bytes()).to_hex().to_string();
        let mut client = self.client();
        let request = v1::SyncRequest { workspace_id, files };
        let plan = client.sync_workspace(request).await?.into_inner();

        let missing: Vec<_> = plan
            .missing
            .iter()
            .filter_map(|hash| {
                let hash: [u8; 32] = hash.as_slice().try_into().ok()?;
                Some((hash, by_hash.get(&hash)?.clone()))
            })
            .collect();
        let uploaded = missing.len();
        let mut bytes_sent = 0;
        if uploaded > 0 {
            let (sender, chunks) = mpsc::channel(8);
            let sync_id = plan.sync_id.clone();
            let pack = tokio::task::spawn_blocking(move || pack(missing, sync_id, sender));
            let upload = client.upload_delta(ReceiverStream::new(chunks)).await;
            // An error while packing explains a failed upload better than the upload does.
            bytes_sent = pack.await.map_err(io::Error::other)??;
            upload?;
        }
        Ok(SyncReport { sync_id: plan.sync_id, files: count, uploaded, bytes_sent })
    }

    async fn regression(
        &self,
        graph: &BuildGraph,
        request: SimRequest,
        sink: &EventSink,
        cancel: &CancellationToken,
    ) -> Result<Arc<RunSummary>, SimError> {
        let sync = tokio::select! {
            sync = self.sync(graph) => sync?,
            () = cancel.cancelled() => return Err(SimError::Cancelled),
        };
        let manifest = &graph.manifest;
        let engine = request.engine.unwrap_or(manifest.sim.engine);
        let paths = VirtualPaths::new(graph);
        let mut seeds = request.seeds;
        if seeds.is_empty() {
            seeds.extend(manifest.regression.seeds.0.first());
        }
        let test = request.test.or_else(|| manifest.uvm.test.clone());
        let plusargs = graph.plusargs.iter().chain(&manifest.sim.plusargs).cloned();
        let regression = v1::RegressionRequest {
            compile: Some(v1::CompileRequest {
                sync_id: sync.sync_id,
                design: Some(convert::design(graph, &paths, engine)),
                engine: convert::engine(engine).into(),
            }),
            seeds,
            jobs: request.jobs as u32,
            test: test.clone().unwrap_or_default(),
            verbosity: request.verbosity.unwrap_or_else(|| manifest.uvm.verbosity.clone()),
            plusargs: plusargs.chain(request.plusargs).collect(),
            timeout_secs: manifest.sim.timeout_secs,
        };
        let failed = |status: Status| SimError::from(RemoteError::from(status));
        let mut events =
            self.client().run_regression(regression).await.map_err(failed)?.into_inner();
        loop {
            let message = tokio::select! {
                message = events.message() => message.map_err(failed)?,
                // Dropping the stream tells the farm to stop the job.
                () = cancel.cancelled() => return Err(SimError::Cancelled),
            };
            let Some(message) = message else {
                return Err(SimError::Remote("the farm ended the job without a result".into()));
            };
            match message.event.map(|event| convert::event(event, &paths)) {
                None => {}
                Some(Incoming::Events(events)) => events.into_iter().for_each(|event| sink(event)),
                Some(Incoming::Failed(message)) => return Err(SimError::Remote(message)),
                Some(Incoming::Summary(summary)) => {
                    let summary = Arc::new(RunSummary { test, ..(*summary).clone() });
                    sink(EngineEvent::Done(summary.clone()));
                    return Ok(summary);
                }
            }
        }
    }
}

impl Backend for RemoteBackend {
    fn name(&self) -> String {
        format!("farm {}", self.host)
    }

    /// Checking takes less time locally than a round trip, so the editor uses the local tools.
    fn lint(
        &self,
        _graph: Arc<BuildGraph>,
        _sink: EventSink,
        _cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<LintReport, SimError>> {
        async { Err(SimError::Unsupported("sources are checked locally, not on the farm".into())) }
            .boxed()
    }

    fn simulate(
        &self,
        graph: Arc<BuildGraph>,
        request: SimRequest,
        sink: EventSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<Arc<RunSummary>, SimError>> {
        async move { self.regression(&graph, request, &sink, &cancel).await }.boxed()
    }
}

/// Writes the archive into the upload as it is produced, so its size does not matter.
fn pack(
    files: Vec<([u8; 32], CanonPath)>,
    sync_id: String,
    sender: mpsc::Sender<v1::DeltaChunk>,
) -> io::Result<u64> {
    let chunks = ChunkWriter { sender, sync_id, buffer: Vec::with_capacity(CHUNK), sent: 0 };
    let mut archive = tar::Builder::new(zstd::Encoder::new(chunks, 3)?);
    for (hash, path) in files {
        let content = std::fs::read(&path)?;
        // The file may have been saved again since it was announced. The farm would reject it.
        if *blake3::hash(&content).as_bytes() != hash {
            return Err(io::Error::other(format!("{path} changed during the upload")));
        }
        let mut header = tar::Header::new_ustar();
        header.set_size(content.len() as u64);
        header.set_mode(0o444);
        let name = blake3::Hash::from(hash).to_hex();
        archive.append_data(&mut header, name.as_str(), content.as_slice())?;
    }
    let mut chunks = archive.into_inner()?.finish()?;
    chunks.flush()?;
    Ok(chunks.sent)
}

struct ChunkWriter {
    sender: mpsc::Sender<v1::DeltaChunk>,
    sync_id: String,
    buffer: Vec<u8>,
    sent: u64,
}

impl Write for ChunkWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buffer.extend_from_slice(data);
        if self.buffer.len() >= CHUNK {
            self.flush()?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        self.sent += self.buffer.len() as u64;
        let data = std::mem::replace(&mut self.buffer, Vec::with_capacity(CHUNK)).into();
        let chunk = v1::DeltaChunk { sync_id: std::mem::take(&mut self.sync_id), data };
        let closed = |_| io::Error::new(io::ErrorKind::BrokenPipe, "the farm ended the upload");
        self.sender.blocking_send(chunk).map_err(closed)
    }
}
