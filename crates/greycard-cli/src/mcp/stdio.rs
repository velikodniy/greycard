//! Keep MCP pipe errors visible and let the CLI exit even if the host stops reading.

use std::fs::File;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use anyhow::{Context as _, Result, bail};
use rmcp::ServiceExt;
use rmcp::service::QuitReason;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{Semaphore, mpsc};

use super::Server;

pub(crate) fn run() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let develop = Arc::new(Semaphore::new(1));
    let result = runtime.block_on(serve_stdio(Server::new(develop.clone())));

    // A cancelled handler can leave a blocking develop running. Wait for its file and
    // buffers to be released and hold the permit so no more develops can start.
    let _permit = runtime.block_on(develop.acquire());
    // Tokio cannot interrupt a blocking read from stdin or write to stdout. Do not
    // wait for those operations, including after the SDK's bounded drain on EOF.
    runtime.shutdown_background();
    result
}

async fn serve_stdio(server: Server) -> Result<()> {
    // A blocked write must not hold the global stdout lock: the model runtime's
    // exit path flushes stdout after this command returns.
    let output = clone_stdout().context("MCP opening stdout")?;
    serve(
        server,
        tokio::io::stdin(),
        tokio::fs::File::from_std(output),
    )
    .await
}

#[cfg(unix)]
fn clone_stdout() -> io::Result<File> {
    use std::os::fd::AsFd;
    io::stdout().as_fd().try_clone_to_owned().map(File::from)
}

#[cfg(windows)]
fn clone_stdout() -> io::Result<File> {
    use std::os::windows::io::AsHandle;
    io::stdout()
        .as_handle()
        .try_clone_to_owned()
        .map(File::from)
}

struct Pipe<T> {
    inner: T,
    failures: mpsc::Sender<anyhow::Error>,
}

async fn serve(
    server: Server,
    input: impl AsyncRead + Send + Unpin + 'static,
    output: impl AsyncWrite + Send + Unpin + 'static,
) -> Result<()> {
    // The SDK treats read failures as EOF and logs failed response writes without
    // terminating. Report the first pipe failure, including during the handshake.
    let (failures, mut errors) = mpsc::channel(1);
    let reader = Pipe {
        inner: input,
        failures: failures.clone(),
    };
    let writer = Pipe {
        inner: output,
        failures,
    };
    let service = async {
        let service = server.serve((reader, writer)).await?;
        match service.waiting().await? {
            QuitReason::Closed | QuitReason::Cancelled => Ok(()),
            QuitReason::JoinError(e) => Err(e.into()),
            reason => bail!("MCP service stopped: {reason:?}"),
        }
    };
    tokio::select! {
        // Dropping the service cancels its requests. The pipe error can also
        // finish the handshake or service in the same poll.
        Some(error) = errors.recv() => Err(error),
        result = service => errors.try_recv().map_or(result, Err),
    }
}

impl<T> Pipe<T> {
    fn report(&self, operation: &str, error: io::Error) -> io::Error {
        let _ = self
            .failures
            .try_send(anyhow::anyhow!("MCP {operation}: {error}"));
        error
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Pipe<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner)
            .poll_read(cx, buf)
            .map_err(|e| self.report("reading stdin", e))
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Pipe<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let written = Pin::new(&mut self.inner).poll_write(cx, buf);
        let written = match written {
            Poll::Ready(Ok(0)) if !buf.is_empty() => {
                Poll::Ready(Err(io::ErrorKind::WriteZero.into()))
            }
            other => other,
        };
        written.map_err(|e| self.report("writing stdout", e))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner)
            .poll_flush(cx)
            .map_err(|e| self.report("flushing stdout", e))
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner)
            .poll_shutdown(cx)
            .map_err(|e| self.report("closing stdout", e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FailingReader;

    impl AsyncRead for FailingReader {
        fn poll_read(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            _: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Poll::Ready(Err(io::Error::new(
                io::ErrorKind::IsADirectory,
                "directory",
            )))
        }
    }

    #[test]
    fn a_read_error_is_reported_as_a_pipe_failure() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let error = runtime
            .block_on(serve(
                Server::new(Arc::new(Semaphore::new(1))),
                FailingReader,
                tokio::io::sink(),
            ))
            .unwrap_err();
        assert!(error.to_string().contains("MCP reading stdin"), "{error}");
    }
}
