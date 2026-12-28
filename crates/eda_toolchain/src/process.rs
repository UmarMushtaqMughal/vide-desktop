use crate::job::Job;
use eda_core::LogStream;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// A command with a fully specified environment.
#[derive(Clone, Debug)]
pub struct ToolCommand {
    program: PathBuf,
    arguments: Vec<OsString>,
    directory: PathBuf,
    environment: Vec<(OsString, OsString)>,
    /// What the process reads from its standard input.
    input: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitCause {
    Exited,
    TimedOut,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exit {
    pub cause: ExitCause,
    /// Negative for a Windows exception code such as 0xC0000005.
    pub code: i32,
}

impl Exit {
    pub fn success(&self) -> bool {
        self.cause == ExitCause::Exited && self.code == 0
    }
}

/// A line longer than this is delivered in pieces, so output without line breaks cannot exhaust
/// memory.
const LONGEST_LINE: usize = 1 << 20;

impl ToolCommand {
    pub(crate) fn new(
        program: impl Into<PathBuf>,
        directory: &Path,
        environment: Vec<(OsString, OsString)>,
    ) -> Self {
        Self {
            program: program.into(),
            arguments: Vec::new(),
            directory: directory.to_path_buf(),
            environment,
            input: None,
        }
    }

    pub fn arg(mut self, argument: impl Into<OsString>) -> Self {
        self.arguments.push(argument.into());
        self
    }

    pub fn args<A: Into<OsString>>(mut self, arguments: impl IntoIterator<Item = A>) -> Self {
        self.arguments.extend(arguments.into_iter().map(Into::into));
        self
    }

    /// Adds a variable to the scrubbed environment.
    pub fn env(mut self, name: &str, value: impl Into<OsString>) -> Self {
        self.environment.push((name.into(), value.into()));
        self
    }

    pub fn input(mut self, text: String) -> Self {
        self.input = Some(text);
        self
    }

    pub fn program(&self) -> &Path {
        &self.program
    }

    pub fn arguments(&self) -> &[OsString] {
        &self.arguments
    }

    /// Everything the process gets to see, for a host that starts it by itself, as an editor does
    /// with language servers.
    pub fn environment(&self) -> &[(OsString, OsString)] {
        &self.environment
    }

    /// The command as it could be typed, for logs.
    pub fn display(&self) -> String {
        let quote = |text: String| {
            if text.is_empty() || text.contains([' ', '"', '\t']) {
                format!("\"{}\"", text.replace('"', "\\\""))
            } else {
                text
            }
        };
        let program = eda_core::to_tool_string(&self.program);
        let arguments =
            self.arguments.iter().map(|argument| argument.to_string_lossy().into_owned());
        std::iter::once(program).chain(arguments).map(quote).collect::<Vec<_>>().join(" ")
    }

    /// Runs to completion and hands over each line as it arrives, in order within a stream.
    ///
    /// Cancelling, timing out or dropping the returned future ends the process and everything it
    /// started.
    pub async fn run(
        self,
        cancel: &CancellationToken,
        timeout: Option<Duration>,
        mut on_line: impl FnMut(LogStream, &str),
    ) -> io::Result<Exit> {
        let mut command = tokio::process::Command::new(&self.program);
        command
            .args(&self.arguments)
            .current_dir(&self.directory)
            .env_clear()
            .envs(self.environment.iter().map(|(name, value)| (name, value)))
            // `$stop` under vvp would otherwise wait for someone to type.
            .stdin(if self.input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        Job::prepare(&mut command);
        let job = Job::new()?;
        let mut child = command.spawn()?;
        job.adopt(&child)?;

        if let (Some(mut pipe), Some(text)) = (child.stdin.take(), self.input) {
            // A process that has read enough closes the pipe, which is not an error.
            tokio::spawn(async move { pipe.write_all(text.as_bytes()).await });
        }
        let (sender, mut lines) = mpsc::channel(1024);
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        tokio::spawn(read_lines(stdout, LogStream::Stdout, sender.clone()));
        tokio::spawn(read_lines(stderr, LogStream::Stderr, sender));

        let limit = async {
            match timeout {
                Some(timeout) => tokio::time::sleep(timeout).await,
                None => std::future::pending().await,
            }
        };
        tokio::pin!(limit);
        let mut cause = ExitCause::Exited;
        let status = loop {
            tokio::select! {
                Some((stream, line)) = lines.recv() => on_line(stream, &line),
                status = child.wait() => break status?,
                () = cancel.cancelled(), if cause == ExitCause::Exited => {
                    cause = ExitCause::Cancelled;
                    job.terminate();
                }
                () = &mut limit, if cause == ExitCause::Exited => {
                    cause = ExitCause::TimedOut;
                    job.terminate();
                }
            }
        };
        // A leftover grandchild would keep the pipes open and the loop below waiting.
        job.terminate();
        while let Some((stream, line)) = lines.recv().await {
            on_line(stream, &line);
        }
        Ok(Exit { cause, code: status.code().unwrap_or(-1) })
    }
}

async fn read_lines(
    mut pipe: impl AsyncRead + Unpin,
    stream: LogStream,
    lines: mpsc::Sender<(LogStream, String)>,
) {
    let mut buffer = Vec::with_capacity(16 * 1024);
    let mut scanned = 0;
    loop {
        while let Some(at) = buffer[scanned..].iter().position(|&byte| byte == b'\n') {
            let end = scanned + at;
            let line = decode(&buffer[..end]);
            buffer.drain(..=end);
            scanned = 0;
            if lines.send((stream, line)).await.is_err() {
                return;
            }
        }
        scanned = buffer.len();
        if buffer.len() >= LONGEST_LINE {
            let line = decode(&buffer);
            buffer.clear();
            scanned = 0;
            if lines.send((stream, line)).await.is_err() {
                return;
            }
        }
        match pipe.read_buf(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
    if !buffer.is_empty() {
        let _ = lines.send((stream, decode(&buffer))).await;
    }
}

fn decode(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim_end_matches('\r').to_owned()
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::time::Instant;

    fn cmd(script: &str, directory: &Path) -> ToolCommand {
        let system = std::env::var_os("SYSTEMROOT").unwrap();
        let system32 = Path::new(&system).join("System32");
        let environment = vec![
            ("SYSTEMROOT".into(), system.clone()),
            ("PATH".into(), system32.clone().into_os_string()),
        ];
        let command = ToolCommand::new(system32.join("cmd.exe"), directory, environment);
        script.split(' ').fold(command.arg("/c"), |command, word| command.arg(word))
    }

    async fn collect(command: ToolCommand) -> (Exit, Vec<(LogStream, String)>) {
        let mut lines = Vec::new();
        let exit = command
            .run(&CancellationToken::new(), None, |stream, line| lines.push((stream, line.into())))
            .await
            .unwrap();
        (exit, lines)
    }

    #[tokio::test]
    async fn output_exit_code_and_environment() {
        let dir = tempfile::tempdir().unwrap();
        let (exit, lines) = collect(cmd("echo one& echo two 1>&2& exit 7", dir.path())).await;
        assert_eq!(exit, Exit { cause: ExitCause::Exited, code: 7 });
        assert!(lines.contains(&(LogStream::Stdout, "one".into())), "{lines:?}");
        assert!(
            lines.iter().any(|(s, l)| *s == LogStream::Stderr && l.trim() == "two"),
            "{lines:?}"
        );

        let (_, lines) = collect(cmd("set", dir.path()).env("EXTRA", "1")).await;
        let names: Vec<_> = lines.iter().filter_map(|(_, line)| line.split('=').next()).collect();
        assert!(names.contains(&"EXTRA") && names.contains(&"PATH"), "{names:?}");
        for leaked in ["USERPROFILE", "USERNAME", "APPDATA", "CARGO_MANIFEST_DIR"] {
            assert!(!names.contains(&leaked), "{leaked} reached the child");
        }
    }

    #[tokio::test]
    async fn input_ends_where_the_text_does() {
        let dir = tempfile::tempdir().unwrap();
        let text = "a line\r\n".repeat(20_000);
        let (exit, lines) = collect(cmd("sort", dir.path()).input(text)).await;
        assert!(exit.success());
        assert_eq!(lines.len(), 20_000);
        assert!(lines.iter().all(|line| *line == (LogStream::Stdout, "a line".into())));
    }

    /// `cmd` starts another `cmd`, and that one writes the file after three seconds. The carets
    /// keep the outer shell from interpreting the redirection and the second command itself.
    const GRANDCHILD: &str =
        "cmd /c ping -n 4 127.0.0.1 ^>nul ^& echo survived ^> marker.txt& exit 0";

    #[tokio::test]
    async fn an_undisturbed_grandchild_writes_the_marker() {
        let dir = tempfile::tempdir().unwrap();
        let (exit, _) = collect(cmd(GRANDCHILD, dir.path())).await;
        assert!(exit.success());
        assert!(dir.path().join("marker.txt").exists());
    }

    #[tokio::test]
    async fn cancelling_ends_grandchildren() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancellationToken::new();
        let started = Instant::now();
        let trigger = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(700)).await;
            trigger.cancel();
        });
        let exit = cmd(GRANDCHILD, dir.path()).run(&cancel, None, |_, _| {}).await.unwrap();
        assert_eq!(exit.cause, ExitCause::Cancelled);
        assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(!dir.path().join("marker.txt").exists(), "the grandchild kept running");
    }

    #[tokio::test]
    async fn dropping_the_run_ends_grandchildren() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancellationToken::new();
        let run = cmd(GRANDCHILD, dir.path()).run(&cancel, None, |_, _| {});
        assert!(tokio::time::timeout(Duration::from_millis(700), run).await.is_err());
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(!dir.path().join("marker.txt").exists(), "the grandchild kept running");
    }

    #[tokio::test]
    async fn the_time_limit_is_reported_as_such() {
        let dir = tempfile::tempdir().unwrap();
        let limit = Some(Duration::from_millis(400));
        let exit = cmd("ping -n 20 127.0.0.1", dir.path())
            .run(&CancellationToken::new(), limit, |_, _| {})
            .await
            .unwrap();
        assert_eq!(exit.cause, ExitCause::TimedOut);
        assert!(!exit.success());
    }

    #[tokio::test]
    async fn a_leftover_background_process_does_not_block_the_result() {
        let dir = tempfile::tempdir().unwrap();
        let started = Instant::now();
        let (exit, _) = collect(cmd("start /b ping -n 20 127.0.0.1 & exit 0", dir.path())).await;
        assert!(exit.success());
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    }

    #[tokio::test]
    async fn lines_are_split_and_long_ones_bounded() {
        let (sender, mut receiver) = mpsc::channel(64);
        let mut input = b"a\r\nb\n\nc".to_vec();
        input.extend(std::iter::repeat_n(b'x', LONGEST_LINE + 10));
        read_lines(input.as_slice(), LogStream::Stdout, sender).await;
        let mut lengths = Vec::new();
        while let Some((_, line)) = receiver.recv().await {
            lengths.push(line.len());
        }
        assert_eq!(lengths[..3], [1, 1, 0]);
        assert!(lengths[3..].iter().all(|&length| length <= 2 * LONGEST_LINE));
        assert_eq!(lengths[3..].iter().sum::<usize>(), LONGEST_LINE + 11);
    }
}
